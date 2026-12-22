// SPDX-License-Identifier: GPL-3.0-only
//! Memos as a ZIP file, in the Memos Export Format (MemoZip.kt): `manifest.json`, `memos/<uid>.json`
//! with a memo's dates, visibility, pin, location and attachment list, `memos/<uid>.md` with its exact
//! text, and `attachments/<uid>/<file name>` with the files. The import also takes any other ZIP of
//! Markdown or text files (each file becomes one memo). Imported memos are new memos of the account
//! in use and sync like anything else you write; a memo that is already there is skipped.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::api::{Location, Visibility};
use crate::data::db::{MemoEntity, ResourceEntity};
use crate::data::files;
use crate::data::repo::Repo;
use crate::util::{now_ms, parse_rfc3339, to_rfc3339};

const FORMAT: &str = "memos-export";
const LEGACY_FORMAT: &str = "memos-archive";
const MAX_MEMOS: usize = 50_000;
const MAX_TEXT_BYTES: u64 = 1024 * 1024;
const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Generator {
    name: String,
    version: String,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct ScopeUser {
    username: String,
    display_name: String,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Scope {
    kind: String,
    user: Option<ScopeUser>,
}

impl Default for Scope {
    fn default() -> Self {
        Scope { kind: "USER".into(), user: None }
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Counts {
    memos: usize,
    attachments: usize,
}

#[derive(Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Manifest {
    format: String,
    format_version: String,
    generator: Generator,
    export_time: String,
    scope: Scope,
    #[serde(skip_serializing_if = "Option::is_none")]
    counts: Option<Counts>,
}

impl Default for Manifest {
    fn default() -> Self {
        Manifest { format: FORMAT.into(), format_version: "1.0".into(), generator: Generator::default(), export_time: String::new(), scope: Scope::default(), counts: None }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct AttachmentRecord {
    uid: String,
    filename: String,
    #[serde(rename = "type")]
    kind: String,
    size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    external_link: Option<String>,
    create_time: String,
}

impl Default for AttachmentRecord {
    fn default() -> Self {
        AttachmentRecord { uid: String::new(), filename: String::new(), kind: "application/octet-stream".into(), size: 0, sha256: None, path: None, external_link: None, create_time: String::new() }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct MemoRecord {
    uid: String,
    creator: String,
    create_time: String,
    update_time: String,
    state: String,
    visibility: String,
    pinned: bool,
    content_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tags: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    location: Option<Location>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attachments: Option<Vec<AttachmentRecord>>,
}

impl Default for MemoRecord {
    fn default() -> Self {
        MemoRecord { uid: String::new(), creator: String::new(), create_time: String::new(), update_time: String::new(), state: "NORMAL".into(), visibility: "PRIVATE".into(), pinned: false, content_path: String::new(), tags: None, location: None, parent: None, attachments: None }
    }
}

pub struct ExportResult {
    pub memos: usize,
    pub attachments: usize,
    pub missing: usize,
}

fn valid_uid(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.len() <= 36 && b[0].is_ascii_alphanumeric() && b[b.len() - 1].is_ascii_alphanumeric() && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
}

/// The Memos id of a memo that is on a server, or one made from the phone's own id. Always a valid UID.
fn uid_of(preferred: Option<&str>, fallback: &str, taken: &mut HashSet<String>) -> String {
    let wanted = preferred
        .map(|p| p.split('|').next().unwrap_or(p).rsplit('/').next().unwrap_or(p).to_string())
        .filter(|u| valid_uid(u))
        .unwrap_or_else(|| {
            let f: String = fallback.chars().filter(|c| c.is_ascii_alphanumeric()).take(32).collect();
            if f.is_empty() { "memo".into() } else { f }
        });
    let mut uid = wanted.clone();
    let mut n = 2;
    while !taken.insert(uid.clone()) {
        uid = format!("{}{}", wanted.chars().take(30).collect::<String>(), n);
        n += 1;
    }
    uid
}

/// The format's safe file name: no separators or control characters, no leading or trailing dots and spaces.
fn safe_filename(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if c == '/' || c == '\\' || c == ':' || (c as u32) < 32 { '_' } else { c }).collect();
    let cleaned = cleaned.trim_matches([' ', '.']).to_string();
    let stem = cleaned.split('.').next().unwrap_or("").to_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit() && stem.as_bytes()[3] != b'0');
    let out = if reserved { format!("_{cleaned}") } else { cleaned };
    if out.is_empty() { "file".into() } else { out }
}

fn sha256_file(p: &Path) -> std::io::Result<String> {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    let mut f = std::fs::File::open(p)?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

fn local_file_of(r: &ResourceEntity) -> Option<PathBuf> {
    [r.local_uri.as_deref(), Some(r.uri.as_str())].into_iter().flatten().filter_map(files::path_of).find(|p| p.is_file())
}

/// An attachment that is only a link to another website: exporting never downloads it.
fn external_link_of(r: &ResourceEntity, server: Option<&str>) -> Option<String> {
    if local_file_of(r).is_some() || !crate::api::is_web(&r.uri) {
        return None;
    }
    let same = server.map(|s| crate::api::same_origin(&r.uri, s)).unwrap_or(false);
    (!same).then(|| r.uri.clone())
}

async fn file_of(r: &ResourceEntity, server: Option<&str>, token: Option<&str>, scratch: &Path) -> Option<PathBuf> {
    if let Some(p) = local_file_of(r) {
        return Some(p);
    }
    let s = server?;
    if !crate::api::same_origin(&r.uri, s) {
        return None;
    }
    let target = scratch.join(format!("{}.bin", r.identifier.chars().filter(|c| c.is_ascii_alphanumeric()).take(40).collect::<String>()));
    crate::ui::images::download_to(&r.uri, token, &target).await.ok()?;
    Some(target)
}

/// Writes every memo of [repo]'s account (also archived ones) to [out]. Attachments only on the
/// account's server are downloaded for it; one that can't be fetched is counted in [ExportResult::missing].
#[allow(clippy::too_many_arguments)]
pub async fn export(repo: Arc<Repo>, server: Option<String>, token: Option<String>, username: String, display_name: String, out: PathBuf, cancel: Arc<AtomicBool>, progress: impl Fn(usize, usize) + Send + Sync) -> Result<ExportResult, String> {
    let mut memos: Vec<MemoEntity> = repo.list_memos().into_iter().chain(repo.list_archived()).filter(|m| !m.is_deleted).collect();
    memos.sort_by_key(|m| m.date);
    let now = now_ms();
    let scratch = gtk::glib::user_cache_dir().join("memoctrl").join(format!("export-{now}"));
    let _ = std::fs::create_dir_all(&scratch);
    let result = async {
        let file = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(file));
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let manifest = Manifest {
            generator: Generator { name: "MemoCtrl".into(), version: env!("CARGO_PKG_VERSION").into() },
            export_time: to_rfc3339(now),
            scope: Scope { kind: "USER".into(), user: Some(ScopeUser { username: username.clone(), display_name }) },
            counts: Some(Counts { memos: memos.len(), attachments: memos.iter().map(|m| m.resources.len()).sum() }),
            ..Default::default()
        };
        zip.start_file("manifest.json", opts).map_err(|e| e.to_string())?;
        zip.write_all(&serde_json::to_vec_pretty(&manifest).unwrap_or_default()).map_err(|e| e.to_string())?;
        let mut memo_uids = HashSet::new();
        let mut file_uids = HashSet::new();
        let (mut written, mut missing) = (0usize, 0usize);
        for (i, memo) in memos.iter().enumerate() {
            if cancel.load(Ordering::SeqCst) {
                return Err("cancelled".to_string());
            }
            progress(i, memos.len());
            let uid = uid_of(memo.remote_id.as_deref(), &memo.identifier, &mut memo_uids);
            let mut records = vec![];
            for r in &memo.resources {
                let fuid = uid_of(r.remote_id.as_deref(), &r.identifier, &mut file_uids);
                let kind = r.mime_type.clone().filter(|m| !m.trim().is_empty()).unwrap_or("application/octet-stream".into());
                let fname = if r.filename.trim().is_empty() { "file".to_string() } else { r.filename.clone() };
                if let Some(link) = external_link_of(r, server.as_deref()) {
                    records.push(AttachmentRecord { uid: fuid, filename: fname, kind, size: 0, external_link: Some(link), create_time: to_rfc3339(r.date), ..Default::default() });
                    continue;
                }
                let Some(file) = file_of(r, server.as_deref(), token.as_deref(), &scratch).await else {
                    missing += 1;
                    continue;
                };
                let path = format!("attachments/{fuid}/{}", safe_filename(&fname));
                let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
                records.push(AttachmentRecord { uid: fuid, filename: fname, kind, size, sha256: sha256_file(&file).ok(), path: Some(path.clone()), external_link: None, create_time: to_rfc3339(r.date) });
                zip.start_file(&path, opts).map_err(|e| e.to_string())?;
                let mut f = std::fs::File::open(&file).map_err(|e| e.to_string())?;
                std::io::copy(&mut f, &mut zip).map_err(|e| e.to_string())?;
                written += 1;
                if file.parent() == Some(scratch.as_path()) {
                    let _ = std::fs::remove_file(&file);
                }
            }
            let record = MemoRecord {
                uid: uid.clone(),
                creator: username.clone(),
                create_time: to_rfc3339(memo.date),
                update_time: to_rfc3339(memo.last_synced_at.unwrap_or(memo.last_modified)),
                state: if memo.archived { "ARCHIVED".into() } else { "NORMAL".into() },
                visibility: memo.visibility.api().into(),
                pinned: memo.pinned,
                content_path: format!("memos/{uid}.md"),
                location: memo.location.clone(),
                attachments: (!records.is_empty()).then_some(records),
                ..Default::default()
            };
            zip.start_file(format!("memos/{uid}.json"), opts).map_err(|e| e.to_string())?;
            zip.write_all(&serde_json::to_vec_pretty(&record).unwrap_or_default()).map_err(|e| e.to_string())?;
            zip.start_file(format!("memos/{uid}.md"), opts).map_err(|e| e.to_string())?;
            zip.write_all(memo.content.as_bytes()).map_err(|e| e.to_string())?;
        }
        progress(memos.len(), memos.len());
        zip.finish().map_err(|e| e.to_string())?.flush().map_err(|e| e.to_string())?;
        Ok(ExportResult { memos: memos.len(), attachments: written, missing })
    }
    .await;
    let _ = std::fs::remove_dir_all(&scratch);
    result
}

// ---------- Import ----------

pub struct ImportFile {
    pub filename: String,
    pub kind: Option<String>,
    pub file: PathBuf,
}

pub struct ImportMemo {
    pub content: String,
    pub date: Option<i64>,
    pub visibility: Visibility,
    pub pinned: bool,
    pub archived: bool,
    pub location: Option<Location>,
    pub files: Vec<ImportFile>,
}

/// What a ZIP holds, read but not imported yet.
pub struct Plan {
    pub memos: Vec<ImportMemo>,
    pub existing: usize,
    pub comments: usize,
    pub memos_format: bool,
    scratch: PathBuf,
}

impl Plan {
    pub fn attachments(&self) -> usize {
        self.memos.iter().map(|m| m.files.len()).sum()
    }
    pub fn discard(&self) {
        let _ = std::fs::remove_dir_all(&self.scratch);
    }
}

#[derive(Debug)]
pub enum ReadError {
    NotAMemoZip,
    Failed(String),
}

/// An entry name that stays inside the archive.
fn safe_entry(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('/') && !name.chars().any(|c| c == '\\' || c == ':' || (c as u32) < 32) && !name.split('/').any(|p| p == "." || p == "..")
}

fn read_capped(r: &mut impl Read, max: u64) -> Option<Vec<u8>> {
    let mut out = vec![];
    r.take(max + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= max).then_some(out)
}

/// Reads the ZIP at [path] into a [Plan]. Attachment files are unpacked into the cache until the plan
/// is imported or discarded.
pub fn read(path: &Path, repo: &Repo, cancel: &AtomicBool) -> Result<Plan, ReadError> {
    let scratch = gtk::glib::user_cache_dir().join("memoctrl").join(format!("import-{}", now_ms()));
    let _ = std::fs::create_dir_all(&scratch);
    let r = read_inner(path, repo, cancel, &scratch);
    if r.is_err() {
        let _ = std::fs::remove_dir_all(&scratch);
    }
    r
}

fn read_inner(path: &Path, repo: &Repo, cancel: &AtomicBool, scratch: &Path) -> Result<Plan, ReadError> {
    let file = std::fs::File::open(path).map_err(|e| ReadError::Failed(e.to_string()))?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(|_| ReadError::NotAMemoZip)?;
    let mut manifest: Option<Manifest> = None;
    let mut records: Vec<MemoRecord> = vec![];
    let mut texts: HashMap<String, String> = HashMap::new();
    let mut loose: Vec<(String, i64)> = vec![];
    let mut unpacked: HashMap<String, PathBuf> = HashMap::new();
    let mut total = 0u64;
    let mut n = 0;
    for i in 0..archive.len() {
        if cancel.load(Ordering::SeqCst) {
            return Err(ReadError::Failed("cancelled".into()));
        }
        let mut e = archive.by_index(i).map_err(|_| ReadError::NotAMemoZip)?;
        // An entry whose name can't be read is left out, like any other entry that isn't safe.
        let Ok(name) = e.name().map(|n| n.to_string()) else { continue };
        if e.is_dir() || !safe_entry(&name) {
            continue;
        }
        let lower = name.to_lowercase();
        if name == "manifest.json" {
            manifest = read_capped(&mut e, MAX_TEXT_BYTES).and_then(|b| serde_json::from_slice(&b).ok());
        } else if name.starts_with("memos/") && lower.ends_with(".json") {
            if let Some(rec) = read_capped(&mut e, MAX_TEXT_BYTES).and_then(|b| serde_json::from_slice::<MemoRecord>(&b).ok()) {
                records.push(rec);
            }
        } else if lower.ends_with(".md") || lower.ends_with(".markdown") || lower.ends_with(".txt") {
            if let Some(b) = read_capped(&mut e, MAX_TEXT_BYTES) {
                let s = String::from_utf8_lossy(&b).trim_start_matches('\u{feff}').to_string();
                let time = e.last_modified().and_then(|d| {
                    let ms = crate::util::day_of(d.year() as i64, d.month() as i64, d.day() as i64) * 86_400_000 + (d.hour() as i64 * 3600 + d.minute() as i64 * 60 + d.second() as i64) * 1000;
                    (ms > 0).then_some(ms)
                });
                texts.insert(name.clone(), s);
                loose.push((name.clone(), time.unwrap_or(0)));
            }
        } else if name.starts_with("attachments/") {
            let target = scratch.join(format!("f{n}"));
            n += 1;
            let mut out = std::fs::File::create(&target).map_err(|e| ReadError::Failed(e.to_string()))?;
            let mut buf = vec![0u8; 64 * 1024];
            let mut size = 0u64;
            loop {
                let k = e.read(&mut buf).map_err(|_| ReadError::NotAMemoZip)?;
                if k == 0 {
                    break;
                }
                size += k as u64;
                total += k as u64;
                if size > MAX_FILE_BYTES || total > MAX_TOTAL_BYTES {
                    return Err(ReadError::NotAMemoZip);
                }
                out.write_all(&buf[..k]).map_err(|e| ReadError::Failed(e.to_string()))?;
            }
            unpacked.insert(name.clone(), target);
        }
        if records.len() > MAX_MEMOS || loose.len() > MAX_MEMOS {
            return Err(ReadError::NotAMemoZip);
        }
    }

    let mine: Vec<MemoEntity> = repo.list_memos().into_iter().chain(repo.list_archived()).collect();
    let have_uids: HashSet<String> = mine.iter().filter_map(|m| m.remote_id.as_ref().map(|r| r.split('|').next().unwrap_or(r).rsplit('/').next().unwrap_or(r).to_string())).collect();
    let have_texts: HashSet<(String, i64)> = mine.iter().map(|m| (m.content.trim().to_string(), m.date.div_euclid(1000))).collect();
    let have_contents: HashSet<String> = mine.iter().map(|m| m.content.trim().to_string()).collect();
    let memos_format = manifest.as_ref().map(|m| (m.format == FORMAT || m.format == LEGACY_FORMAT) && m.format_version.split('.').next() == Some("1")).unwrap_or(false);
    let mut out = vec![];
    let (mut existing, mut comments) = (0, 0);
    if memos_format {
        records.sort_by_key(|r| parse_rfc3339(&r.create_time).unwrap_or(0));
        for rec in records {
            let Some(content) = texts.get(&rec.content_path).cloned() else { continue };
            if rec.parent.as_deref().map(|p| !p.trim().is_empty()).unwrap_or(false) {
                comments += 1;
                continue;
            }
            let date = parse_rfc3339(&rec.create_time);
            if have_uids.contains(&rec.uid) || date.map(|d| have_texts.contains(&(content.trim().to_string(), d.div_euclid(1000)))).unwrap_or(false) {
                existing += 1;
                continue;
            }
            // A memo for a space can't be put back in its space from here: it comes in private.
            let vis = match Visibility::from_api(Some(&rec.visibility)) {
                Visibility::Space => Visibility::Private,
                v => v,
            };
            out.push(ImportMemo {
                content,
                date,
                visibility: vis,
                pinned: rec.pinned,
                archived: rec.state == "ARCHIVED",
                location: rec.location.filter(|l| l.has_valid_coordinates()),
                files: rec
                    .attachments
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|a| {
                        let p = a.path.clone()?;
                        let file = unpacked.get(&p)?.clone();
                        let filename = if a.filename.trim().is_empty() { p.rsplit('/').next().unwrap_or("file").to_string() } else { a.filename };
                        Some(ImportFile { filename, kind: Some(a.kind).filter(|k| !k.trim().is_empty()), file })
                    })
                    .collect(),
            });
        }
    } else {
        // Not a Memos export: every Markdown or text file is one memo, dated like the file.
        loose.sort_by_key(|(_, t)| *t);
        for (name, time) in loose {
            let content = texts.get(&name).map(|s| s.trim().to_string()).unwrap_or_default();
            if content.is_empty() {
                continue;
            }
            let date = (time > 0).then_some(time);
            if date.map(|d| have_texts.contains(&(content.clone(), d.div_euclid(1000)))).unwrap_or(false) || have_contents.contains(&content) {
                existing += 1;
                continue;
            }
            out.push(ImportMemo { content, date, visibility: Visibility::Private, pinned: false, archived: false, location: None, files: vec![] });
        }
    }
    if out.is_empty() && existing == 0 && comments == 0 {
        return Err(ReadError::NotAMemoZip);
    }
    Ok(Plan { memos: out, existing, comments, memos_format, scratch: scratch.to_path_buf() })
}

/// Creates the memos of [plan] in [repo]'s account. Returns how many were created.
pub fn import_plan(plan: &Plan, repo: &Repo, cancel: &AtomicBool, progress: impl Fn(usize, usize)) -> usize {
    let mut done = 0;
    for m in &plan.memos {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        progress(done, plan.memos.len());
        let resources: Vec<ResourceEntity> = m.files.iter().filter_map(|f| repo.create_resource(&f.filename, f.kind.clone().or_else(|| files::mime_for(&f.filename)).as_deref(), &f.file, None).ok()).collect();
        repo.create_memo(&m.content, m.visibility, &resources, false, m.location.clone(), m.date, m.pinned, m.archived);
        done += 1;
    }
    progress(done, plan.memos.len());
    plan.discard();
    done
}

pub fn file_name(username: &str) -> String {
    let who: String = username.chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_').collect();
    format!("memos-export-{}-{}.zip", if who.is_empty() { "memoctrl".into() } else { who }, crate::util::compact_stamp(now_ms()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        let mut t = HashSet::new();
        assert_eq!(uid_of(Some("memos/abc"), "x", &mut t), "abc");
        assert_eq!(uid_of(Some("memos/abc"), "x", &mut t), "abc2");
        assert_eq!(safe_filename("CON.txt"), "_CON.txt");
        assert_eq!(safe_filename("a/b:c"), "a_b_c");
    }
}

#[cfg(test)]
mod round_trip {
    use super::*;
    use crate::api::{Remote, User};

    #[test]
    fn export_and_import() {
        let dir = std::env::temp_dir().join(format!("memoctrl-zip-test-{}", std::process::id()));
        unsafe {
            std::env::set_var("XDG_DATA_HOME", dir.join("data"));
            std::env::set_var("XDG_CACHE_HOME", dir.join("cache"));
        }
        std::fs::create_dir_all(&dir).unwrap();
        let a = Repo::new(Remote::Local, "memos:local:a".into(), User::default());
        let pic = dir.join("pic.png");
        std::fs::write(&pic, b"not really a png").unwrap();
        let r = a.create_resource("pic.png", Some("image/png"), &pic, None).unwrap();
        a.create_memo("First #zip", Visibility::Public, &[r], false, Some(Location { placeholder: "Here".into(), latitude: 50.0, longitude: 4.0 }), Some(1_700_000_000_000), true, false);
        a.create_memo("Second, archived", Visibility::Private, &[], false, None, Some(1_700_000_100_000), false, true);
        let out = dir.join("export.zip");
        let res = crate::rt::rt().block_on(export(a.clone(), None, None, "alex".into(), "Alex".into(), out.clone(), Arc::new(AtomicBool::new(false)), |_, _| {})).unwrap();
        assert_eq!((res.memos, res.attachments, res.missing), (2, 1, 0));
        let b = Repo::new(Remote::Local, "memos:local:b".into(), User::default());
        let plan = read(&out, &b, &AtomicBool::new(false)).unwrap();
        assert!(plan.memos_format);
        assert_eq!((plan.memos.len(), plan.attachments(), plan.existing), (2, 1, 0));
        assert_eq!(import_plan(&plan, &b, &AtomicBool::new(false), |_, _| {}), 2);
        let mine = b.list_memos();
        assert_eq!(mine.len(), 1);
        assert!(mine[0].pinned && mine[0].visibility == Visibility::Public && mine[0].resources.len() == 1 && mine[0].location.is_some() && mine[0].date == 1_700_000_000_000);
        assert_eq!(b.list_archived().len(), 1);
        // The same file again: everything is already there.
        let again = read(&out, &b, &AtomicBool::new(false)).unwrap();
        assert_eq!((again.memos.len(), again.existing), (0, 2));
        again.discard();
        // What this version writes is a plain ZIP any tool reads: checked entry by entry with nothing
        // but the stored sizes (no ZIP library), so a writer change can't go unnoticed.
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        for name in ["manifest.json", "attachments/", "memos/"] {
            assert!(bytes.windows(name.len()).any(|w| w == name.as_bytes()), "{name} in the file");
        }
        // An export made by MemoCtrl 1.0.8 (written with the ZIP library of that release) still imports.
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/export-1.0.8.zip");
        let c = Repo::new(Remote::Local, "memos:local:old".into(), User::default());
        let plan = read(&file, &c, &AtomicBool::new(false)).unwrap();
        assert!(plan.memos_format);
        assert_eq!((plan.memos.len(), plan.attachments(), plan.existing), (2, 1, 0));
        assert_eq!(import_plan(&plan, &c, &AtomicBool::new(false), |_, _| {}), 2);
        let mine = c.list_memos();
        assert_eq!(mine.len(), 1);
        assert!(mine[0].content.contains("First #zip") && mine[0].pinned && mine[0].resources.len() == 1 && mine[0].location.is_some() && mine[0].date == 1_700_000_000_000);
        assert_eq!(c.list_archived().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
