// SPDX-License-Identifier: GPL-3.0-only
//! The memos and attachments kept on the phone, for every signed-in account (MemoDatabase.kt). Held in
//! memory and written to ~/.local/share/memoctrl/memos.json a moment after every change (and when the
//! app quits), so the app works offline. Every change bumps [revision] and tells the window.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use super::intact::{self, State};
use super::sealed;
use crate::api::{Location, Visibility};

/// A memo kept on the phone. Every change is saved here first and synced to the server after.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MemoEntity {
    pub identifier: String,
    pub remote_id: Option<String>,
    pub account_key: String,
    pub content: String,
    pub date: i64,
    pub visibility: Visibility,
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub needs_sync: bool,
    #[serde(default)]
    pub is_deleted: bool,
    pub last_modified: i64,
    #[serde(default)]
    pub last_synced_at: Option<i64>,
    #[serde(default)]
    pub location: Option<Location>,
    /// Filled in when read with its attachments; never stored with the memo.
    #[serde(skip)]
    pub resources: Vec<ResourceEntity>,
}

/// An attachment kept on the phone: a server file, a local copy of one, or a file not uploaded yet.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ResourceEntity {
    pub identifier: String,
    pub remote_id: Option<String>,
    pub account_key: String,
    pub date: i64,
    pub filename: String,
    /// Server address, or a file:// address while it isn't uploaded.
    pub uri: String,
    /// A copy of the file on the phone, when there is one.
    #[serde(default)]
    pub local_uri: Option<String>,
    #[serde(default)]
    pub mime_type: Option<String>,
    #[serde(default)]
    pub memo_id: Option<String>,
}

impl ResourceEntity {
    pub fn is_image(&self) -> bool {
        self.mime_type.as_deref().map(|m| m.starts_with("image/")).unwrap_or(false)
    }
    pub fn is_audio(&self) -> bool {
        self.mime_type.as_deref().map(|m| m.starts_with("audio/")).unwrap_or(false)
            || ["m4a", "mp3", "ogg", "oga", "opus", "wav", "aac", "flac", "amr", "3gp"].contains(&self.filename.rsplit('.').next().unwrap_or("").to_lowercase().as_str())
    }
    /// Where to load it from: the local copy when there is one.
    pub fn display_uri(&self) -> &str {
        self.local_uri.as_deref().unwrap_or(&self.uri)
    }
}

/// A memo or attachment that was sent to the server without knowing yet whether it arrived. Kept
/// until the answer is known, so that it's looked up before it's sent again.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Sent {
    /// The id the app chose for it on the server: only what carries it can be this one.
    pub id: String,
    /// Of a memo: hashes of what was sent (text, visibility and attachments), one for every attempt that differed.
    #[serde(default)]
    pub texts: Vec<String>,
    /// The server said that this id is in use.
    #[serde(default)]
    pub taken: bool,
}

/// What the server can have of a memo with changes waiting here.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct OnServer {
    /// Marks ([mark]) of the text it had before the change here, and of every text sent since without an answer.
    pub texts: Vec<String>,
    /// Attachments of the server that were taken out here: a change on another device doesn't bring them back.
    pub removed: Vec<String>,
}

/// An attachment that was taken out here and that the server still has to delete.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PendingDelete {
    pub account_key: String,
    /// The id is the one it was sent with when no answer came: the server may have it.
    #[serde(default)]
    pub sent: bool,
}

const MAX_TEXTS: usize = 100;

impl OnServer {
    fn sending(&mut self, text: &str) {
        let m = mark(text);
        if !self.texts.contains(&m) {
            self.texts.push(m);
        }
        // (The first one stays: that is what it had.)
        if self.texts.len() > MAX_TEXTS {
            self.texts.remove(1);
        }
    }

    /// The server answered with [text]; [sent] is what was known when it was asked.
    fn answered(&mut self, text: &str, sent: &OnServer) {
        self.texts = vec![mark(text)];
        self.removed.retain(|r| !sent.removed.contains(r));
    }
}

/// The same for the same text. Line ends and the space around it don't count: a server may change those by itself.
pub fn mark(text: &str) -> String {
    crate::util::short_hash(text.replace("\r\n", "\n").trim())
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Store {
    memos: HashMap<String, MemoEntity>,
    resources: HashMap<String, ResourceEntity>,
    /// By the memo's or attachment's own id on the phone. (1.0.19 kept something else under "sent",
    /// without an id: those are read as not known, and never matched by their text.)
    #[serde(rename = "sent_ids")]
    sent: HashMap<String, Sent>,
    /// By the memo's own id, while it has changes that wait.
    on_server: HashMap<String, OnServer>,
    /// Changed memos of which attachments may be missing here, because not everything in the file could be
    /// read. They don't take away what the server has: its attachments stay.
    doubt: std::collections::HashSet<String>,
    /// By the server's id of the attachment, or the id it was sent with.
    to_delete: HashMap<String, PendingDelete>,
}

/// The memos in the (opened) file at [path]. What can't be read costs only itself, and a copy is kept.
fn parse(path: &std::path::Path, bytes: &[u8]) -> (Store, State) {
    let (mut s, state) = intact::parse::<Store>(path, bytes);
    if state.suspect() {
        s.doubt = changed_memos(&s).map(|m| m.identifier.clone()).collect();
    }
    (s, state)
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);
static REVISION: AtomicU64 = AtomicU64::new(0);
static DIRTY: AtomicBool = AtomicBool::new(false);
static HELD: AtomicBool = AtomicBool::new(false);
static SAVER: OnceLock<std::sync::mpsc::Sender<()>> = OnceLock::new();

fn path() -> PathBuf {
    // Unit tests never touch the memos of whoever runs them.
    #[cfg(test)]
    let base = std::env::temp_dir().join(format!("memoctrl-unit-{}", std::process::id()));
    #[cfg(not(test))]
    let base = gtk::glib::user_data_dir();
    base.join("memoctrl").join("memos.json")
}

/// Whether the memos on disk can be read (reads them; not for the main thread). False: they're sealed
/// and the keyring didn't answer, so no account may open yet: what you'd write then couldn't be kept.
pub fn readable() -> bool {
    with(|_| ());
    STORE.lock().unwrap().is_some()
}

fn with<T>(f: impl FnOnce(&mut Store) -> T) -> T {
    let mut g = STORE.lock().unwrap();
    if g.is_none() {
        // Sealed at rest ([sealed]); a file from before 1.0.8 is read as it is and sealed in place.
        *g = Some(match sealed::read(&path()) {
            sealed::Read::Data(b) => match parse(&path(), &b) {
                // No copy could be made: nothing is written over the file.
                (_, State::Untouchable) => return f(&mut Store::default()),
                (s, state) => {
                    DIRTY.fetch_or(state == State::Damaged, Ordering::SeqCst);
                    s
                }
            },
            sealed::Read::Missing => Store::default(),
            // Not remembered: read again next time, and nothing is written over the file ([flush]).
            sealed::Read::Locked => return f(&mut Store::default()),
        });
    }
    f(g.as_mut().unwrap())
}

fn changed(announce: bool) {
    DIRTY.store(true, Ordering::SeqCst);
    REVISION.fetch_add(1, Ordering::SeqCst);
    let saver = SAVER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        std::thread::Builder::new()
            .name("memoctrl-save".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    // Changes that come in a burst (a sync, autosave) are written once.
                    std::thread::sleep(std::time::Duration::from_millis(400));
                    while rx.try_recv().is_ok() {}
                    flush();
                }
            })
            .expect("save thread");
        tx
    });
    let _ = saver.send(());
    if announce && !HELD.load(Ordering::SeqCst) {
        announce_now();
    }
}

fn announce_now() {
    crate::events::send(crate::events::Event::Db);
}

/// The file is encrypted when it's still an ordinary one and the keyring answers. False: not yet.
pub fn seal_now() -> bool {
    match super::intact::bytes(&path()) {
        Ok(Some(b)) if !b.is_empty() && !sealed::is_sealed(&b) => {}
        _ => return true,
    }
    if !sealed::has_key() || !readable() {
        return false;
    }
    DIRTY.store(true, Ordering::SeqCst);
    flush();
    !DIRTY.load(Ordering::SeqCst)
}

/// Writes the memos to disk now, if anything changed.
pub fn flush() {
    // (One at a time: an older state is never written over a newer one.)
    static WRITING: Mutex<()> = Mutex::new(());
    let _g = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    if !DIRTY.swap(false, Ordering::SeqCst) {
        return;
    }
    let bytes = {
        let g = STORE.lock().unwrap();
        match g.as_ref() {
            Some(s) => serde_json::to_vec(s).unwrap_or_default(),
            None => return,
        }
    };
    if !crate::saved::tell(sealed::write(&path(), &bytes)) {
        DIRTY.store(true, Ordering::SeqCst);
    }
}

/// While a sync merges many memos, the lists aren't reloaded for each one ([release] reloads them once).
pub fn hold() {
    HELD.store(true, Ordering::SeqCst);
}

pub fn release() {
    HELD.store(false, Ordering::SeqCst);
    announce_now();
}

fn sorted_timeline(mut v: Vec<MemoEntity>) -> Vec<MemoEntity> {
    v.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.date.cmp(&a.date)).then_with(|| a.identifier.cmp(&b.identifier)));
    v
}

/// The timeline: not archived, not deleted, pinned first, newest first.
pub fn all_memos(account: &str) -> Vec<MemoEntity> {
    sorted_timeline(with(|s| s.memos.values().filter(|m| m.account_key == account && !m.archived && !m.is_deleted).cloned().collect()))
}

pub fn archived_memos(account: &str) -> Vec<MemoEntity> {
    let mut v: Vec<MemoEntity> = with(|s| s.memos.values().filter(|m| m.account_key == account && m.archived && !m.is_deleted).cloned().collect());
    v.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| a.identifier.cmp(&b.identifier)));
    v
}

pub fn all_for_sync(account: &str) -> Vec<MemoEntity> {
    with(|s| s.memos.values().filter(|m| m.account_key == account).cloned().collect())
}

pub fn count_unsynced(account: &str) -> usize {
    with(|s| s.memos.values().filter(|m| m.account_key == account && m.needs_sync).count())
}

pub fn get_memo(id: &str, account: &str) -> Option<MemoEntity> {
    with(|s| s.memos.get(id).filter(|m| m.account_key == account).cloned())
}

pub fn get_memo_by_remote(remote_id: &str, account: &str) -> Option<MemoEntity> {
    with(|s| s.memos.values().find(|m| m.account_key == account && m.remote_id.as_deref() == Some(remote_id)).cloned())
}

pub fn insert_memo(memo: &MemoEntity) {
    with(|s| put(s, memo));
    changed(true);
}

/// Every memo is written here: the first change since it was in step with the server remembers what the server has.
fn put(s: &mut Store, memo: &MemoEntity) {
    let id = &memo.identifier;
    match s.memos.get(id) {
        _ if !memo.needs_sync => {
            s.on_server.remove(id);
        }
        Some(old) if !old.needs_sync && old.remote_id.is_some() => {
            s.on_server.insert(id.clone(), OnServer { texts: vec![mark(&old.content)], removed: vec![] });
        }
        _ => {}
    }
    s.memos.insert(id.clone(), MemoEntity { resources: vec![], ..memo.clone() });
}

fn unchanged(s: &Store, memo: &MemoEntity, expected: i64) -> bool {
    s.memos.get(&memo.identifier).is_some_and(|cur| cur.account_key == memo.account_key && cur.last_modified == expected)
}

/// What the server can have of this memo, None when that isn't known.
pub fn on_server(id: &str) -> Option<OnServer> {
    with(|s| s.on_server.get(id).cloned())
}

/// These were taken out of the memo here.
pub fn taken_out(memo_id: &str, remote_ids: impl IntoIterator<Item = String>) {
    with(|s| {
        if s.memos.get(memo_id).is_some_and(|m| m.needs_sync) {
            let there = s.on_server.entry(memo_id.into()).or_default();
            for r in remote_ids {
                if !there.removed.contains(&r) {
                    there.removed.push(r);
                }
            }
        }
    });
    changed(false);
}

/// About to be sent: the answer can get lost although the server has it.
pub fn sending(id: &str, text: &str) -> OnServer {
    let there = with(|s| {
        let there = s.on_server.entry(id.into()).or_default();
        there.sending(text);
        there.clone()
    });
    changed(false);
    there
}

pub fn answered(id: &str, text: &str, sent: &OnServer) {
    with(|s| {
        if s.memos.contains_key(id) {
            s.on_server.entry(id.into()).or_default().answered(text, sent);
        }
    });
    changed(false);
}

/// Changed here and on the server: [memo] (what is here), the [second] memo with the server's text, and the
/// server's [files] that aren't in the memo yet and weren't taken out here, all in one write. [there]: the server's
/// text. False, and nothing written, when the memo was written since ([expected]).
pub fn keep_both(memo: &MemoEntity, second: Option<&MemoEntity>, files: Vec<ResourceEntity>, there: &str, expected: i64) -> bool {
    let ok = with(|s| {
        if !unchanged(s, memo, expected) {
            return false;
        }
        put(s, memo);
        if let Some(x) = second {
            put(s, x);
        }
        let id = &memo.identifier;
        let known = s.on_server.entry(id.clone()).or_default();
        known.texts = vec![mark(there)];
        let removed = known.removed.clone();
        for f in files {
            let here = s.resources.values().any(|r| r.memo_id.as_ref() == Some(id) && r.remote_id == f.remote_id);
            if !here && !f.remote_id.as_ref().is_some_and(|r| removed.contains(r)) {
                s.resources.insert(f.identifier.clone(), f);
            }
        }
        true
    });
    if ok {
        changed(true);
    }
    ok
}

/// Writes [memo] only if its stored row still has [expected] as lastModified (nothing wrote it since
/// the caller read it). False, and nothing written, otherwise or when the row is gone.
pub fn insert_memo_if_unchanged(memo: &MemoEntity, expected: i64) -> bool {
    insert_two_if_unchanged(memo, None, expected)
}

/// The same, with a [second] new memo in the same write: never the one without the other.
pub fn insert_two_if_unchanged(memo: &MemoEntity, second: Option<&MemoEntity>, expected: i64) -> bool {
    let ok = with(|s| {
        let ok = unchanged(s, memo, expected);
        if ok {
            put(s, memo);
            if let Some(x) = second {
                put(s, x);
            }
        }
        ok
    });
    if ok {
        changed(true);
    }
    ok
}

/// Removes a memo and its attachments' rows.
pub fn delete_memo(id: &str) {
    with(|s| {
        s.memos.remove(id);
        s.resources.retain(|_, r| r.memo_id.as_deref() != Some(id));
        forget_gone(s);
    });
    changed(true);
}

fn forget_gone(s: &mut Store) {
    let Store { memos, resources, sent, on_server, doubt, .. } = s;
    on_server.retain(|id, _| memos.contains_key(id));
    doubt.retain(|id| memos.contains_key(id));
    sent.retain(|id, _| memos.contains_key(id) || resources.contains_key(id));
}

pub fn sent(id: &str) -> Option<Sent> {
    with(|s| s.sent.get(id).cloned())
}

/// About to be sent: returns the id to send it with, the same one as at an earlier attempt.
pub fn record_sent(id: &str, text: &str) -> String {
    let own = with(|s| {
        let x = s.sent.entry(id.into()).or_insert_with(|| Sent { id: crate::api::new_id(), ..Default::default() });
        if !text.is_empty() && !x.texts.iter().any(|t| t == text) {
            x.texts.push(text.into());
        }
        x.id.clone()
    });
    changed(false);
    own
}

pub fn sent_is_taken(id: &str) {
    with(|s| {
        if let Some(x) = s.sent.get_mut(id) {
            x.taken = true;
        }
    });
    changed(false);
}

/// Whether attachments of this changed memo may be missing here.
pub fn in_doubt(id: &str) -> bool {
    with(|s| s.doubt.contains(id))
}

/// It has been dealt with.
pub fn no_doubt(id: &str) {
    if with(|s| s.doubt.remove(id)) {
        changed(false);
    }
}

/// The number of a "without a server" account whose memos are here while no account has it any more
/// (the list of accounts couldn't be read).
pub fn local_account_without_owner(known: &[String]) -> Option<String> {
    let start = format!("memos:{}:", crate::api::LOCAL_HOST);
    with(|s| s.memos.values().map(|m| &m.account_key).find(|k| k.starts_with(&start) && !known.contains(k)).map(|k| k[start.len()..].to_string()))
}

/// For tests: these rows of [account] couldn't be read.
#[cfg(test)]
pub fn lose(account: &str, memo: impl Fn(&str) -> bool, file: impl Fn(&ResourceEntity) -> bool) {
    with(|s| {
        s.memos.retain(|id, _| !memo(id));
        s.resources.retain(|_, r| !file(r));
        let d = changed_memos(s).filter(|m| m.account_key == account).map(|m| m.identifier.clone()).collect::<Vec<_>>();
        s.doubt.extend(d);
    });
}

fn changed_memos(s: &Store) -> impl Iterator<Item = &MemoEntity> {
    s.memos.values().filter(|m| m.needs_sync && m.remote_id.is_some() && !m.is_deleted)
}

pub fn forget_sent(id: &str) {
    if with(|s| s.sent.remove(id)).is_some() {
        changed(false);
    }
}

/// Gives every memo and attachment of [from] to [to] as new, not yet uploaded ones. [move_file] copies
/// an attachment's file and returns the copy's address. Returns how many memos moved.
pub fn move_account(from: &str, to: &str, move_file: impl Fn(&str) -> String) -> usize {
    let (memos, resources) = with(|s| {
        (
            s.memos.values().filter(|m| m.account_key == from).cloned().collect::<Vec<_>>(),
            s.resources.values().filter(|r| r.account_key == from).cloned().collect::<Vec<_>>(),
        )
    });
    let deleted: std::collections::HashSet<String> = memos.iter().filter(|m| m.is_deleted).map(|m| m.identifier.clone()).collect();
    let moved: Vec<ResourceEntity> = resources
        .into_iter()
        .filter(|r| r.memo_id.as_ref().map(|m| !deleted.contains(m)).unwrap_or(true))
        .map(|r| {
            let local = r.local_uri.as_deref().map(&move_file);
            let uri = if Some(&r.uri) == r.local_uri.as_ref() && local.is_some() { local.clone().unwrap() } else { move_file(&r.uri) };
            ResourceEntity { account_key: to.into(), remote_id: None, uri, local_uri: local, ..r }
        })
        .collect();
    let count = with(|s| {
        let mut n = 0;
        for m in &memos {
            if m.is_deleted {
                s.memos.remove(&m.identifier);
                s.resources.retain(|_, r| r.memo_id.as_deref() != Some(&m.identifier));
                continue;
            }
            let mut c = m.clone();
            c.account_key = to.into();
            c.remote_id = None;
            c.needs_sync = true;
            c.last_synced_at = None;
            s.sent.remove(&c.identifier);
            s.on_server.remove(&c.identifier);
            s.memos.insert(c.identifier.clone(), c);
            n += 1;
        }
        for r in &moved {
            s.sent.remove(&r.identifier);
            s.resources.insert(r.identifier.clone(), r.clone());
        }
        n
    });
    changed(true);
    count
}

pub fn delete_account(account: &str) {
    with(|s| {
        s.resources.retain(|_, r| r.account_key != account);
        s.memos.retain(|_, m| m.account_key != account);
        s.to_delete.retain(|_, d| d.account_key != account);
        forget_gone(s);
    });
    changed(true);
}

/// Files added in the same second keep one order too.
fn by_date(a: &ResourceEntity, b: &ResourceEntity) -> std::cmp::Ordering {
    a.date.cmp(&b.date).then_with(|| a.filename.cmp(&b.filename)).then_with(|| a.identifier.cmp(&b.identifier))
}

pub fn memo_resources(memo_id: &str, account: &str) -> Vec<ResourceEntity> {
    let mut v: Vec<ResourceEntity> = with(|s| s.resources.values().filter(|r| r.account_key == account && r.memo_id.as_deref() == Some(memo_id)).cloned().collect());
    v.sort_by(by_date);
    v
}

pub fn resources_by_memo(account: &str) -> HashMap<String, Vec<ResourceEntity>> {
    let mut out: HashMap<String, Vec<ResourceEntity>> = HashMap::new();
    with(|s| {
        for r in s.resources.values().filter(|r| r.account_key == account) {
            if let Some(m) = &r.memo_id {
                out.entry(m.clone()).or_default().push(r.clone());
            }
        }
    });
    for v in out.values_mut() {
        v.sort_by(by_date);
    }
    out
}

pub fn all_resources(account: &str) -> Vec<ResourceEntity> {
    let mut v: Vec<ResourceEntity> = with(|s| s.resources.values().filter(|r| r.account_key == account).cloned().collect());
    v.sort_by(|a, b| by_date(b, a));
    v
}

pub fn get_resource(id: &str, account: &str) -> Option<ResourceEntity> {
    with(|s| s.resources.get(id).filter(|r| r.account_key == account).cloned())
}

pub fn insert_resource(r: &ResourceEntity) {
    with(|s| {
        s.resources.insert(r.identifier.clone(), r.clone());
    });
    changed(true);
}

/// Links an attachment to a memo, keeping server details stored since the editor read it.
pub fn attach_resource(r: &ResourceEntity, memo_id: &str, account: &str) {
    let mut cur = get_resource(&r.identifier, account).unwrap_or_else(|| r.clone());
    cur.account_key = account.into();
    cur.memo_id = Some(memo_id.into());
    insert_resource(&cur);
}

/// Records that an attachment reached the server. None when it was removed while uploading.
pub fn record_upload(id: &str, account: &str, remote_id: &str, uri: &str) -> Option<ResourceEntity> {
    let mut cur = get_resource(id, account)?;
    cur.local_uri = cur.local_uri.clone().or(Some(cur.uri.clone()));
    cur.remote_id = Some(remote_id.into());
    cur.uri = uri.into();
    insert_resource(&cur);
    Some(cur)
}

pub fn delete_resource(id: &str) {
    with(|s| {
        s.resources.remove(id);
        s.sent.remove(id);
    });
    changed(true);
}

/// Removes an attachment that was taken out here, and remembers in the same write that the server has to delete it
/// too. False when the server can't have it. [known]: also one whose id on the server is known.
pub fn take_out(r: &ResourceEntity, known: bool) -> bool {
    let waits = with(|s| {
        let row = s.resources.remove(&r.identifier);
        let sent = s.sent.remove(&r.identifier);
        // (What was stored since [r] was read counts.)
        let remote_id = row.and_then(|x| x.remote_id).or_else(|| r.remote_id.clone());
        let (id, sent) = match (remote_id, sent) {
            (Some(id), _) if known => (id, false),
            (None, Some(x)) => (x.id, true),
            _ => return false,
        };
        s.to_delete.insert(id, PendingDelete { account_key: r.account_key.clone(), sent });
        true
    });
    changed(true);
    waits
}

pub fn must_delete(remote_id: &str, account: &str) {
    with(|s| s.to_delete.insert(remote_id.into(), PendingDelete { account_key: account.into(), sent: false }));
    changed(false);
}

/// The attachments that were taken out here and that the server still has to delete: (id, sent).
pub fn to_delete(account: &str) -> Vec<(String, bool)> {
    let mut v: Vec<(String, bool)> = with(|s| s.to_delete.iter().filter(|(_, d)| d.account_key == account).map(|(id, d)| (id.clone(), d.sent)).collect());
    v.sort();
    v
}

pub fn deleted(id: &str) {
    if with(|s| s.to_delete.remove(id)).is_some() {
        changed(false);
    }
}

/// Whether an attachment here is this one on the server.
pub fn is_used(remote_id: &str, account: &str) -> bool {
    with(|s| s.resources.values().any(|r| r.account_key == account && r.remote_id.as_deref() == Some(remote_id)))
}

#[cfg(test)]
mod reading {
    use super::*;

    /// A store as a version wrote it, from today's own rows with that version's extra part.
    fn file(sent: Option<serde_json::Value>) -> Vec<u8> {
        let mut s = Store::default();
        for (id, text) in [("m1", "waiting"), ("m2", "with a file")] {
            s.memos.insert(id.into(), MemoEntity { identifier: id.into(), remote_id: None, account_key: "a".into(), content: text.into(), date: 1, visibility: Visibility::Private, pinned: false, archived: false, needs_sync: true, is_deleted: false, last_modified: 5, last_synced_at: None, location: None, resources: vec![] });
        }
        s.resources.insert("r1".into(), ResourceEntity { identifier: "r1".into(), remote_id: None, account_key: "a".into(), date: 1, filename: "a.txt".into(), uri: "file:///a".into(), local_uri: None, mime_type: None, memo_id: Some("m2".into()) });
        let mut v = serde_json::to_value(&s).unwrap();
        v.as_object_mut().unwrap().remove("sent_ids");
        if let Some(x) = sent {
            v["sent"] = x;
        }
        serde_json::to_vec(&v).unwrap()
    }

    #[test]
    fn files_of_earlier_versions() {
        // 1.0.19: a memo and an attachment sent without an answer.
        let old = serde_json::json!({
            "m1": {"first": 1, "last": 2, "text": "0a", "visibility": "PRIVATE", "date": 1, "files": []},
            "r1": {"first": 1, "last": 2, "text": "", "visibility": "PRIVATE", "date": 0, "files": []},
        });
        for b in [file(None), file(Some(old))] {
            let (s, state) = parse(std::path::Path::new("/nowhere/memos.json"), &b);
            assert_eq!(state, State::Good);
            assert_eq!((s.memos.len(), s.resources.len(), s.sent.len()), (2, 1, 0));
            assert!(s.memos.values().all(|m| m.needs_sync && m.remote_id.is_none()));
            assert_eq!(s.resources["r1"].memo_id.as_deref(), Some("m2"));
        }
    }

    #[test]
    fn one_row_that_cannot_be_read_costs_only_itself() {
        let mut v: serde_json::Value = serde_json::from_slice(&file(None)).unwrap();
        v["memos"]["m1"]["date"] = serde_json::json!("tomorrow");
        v["resources"]["r1"]["filename"] = serde_json::json!(5);
        v["memos"]["m2"]["remote_id"] = serde_json::json!("memos/x");
        let d = std::env::temp_dir().join(format!("memoctrl-rows-{}", crate::util::uuid()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("memos.json");
        let b = serde_json::to_vec(&v).unwrap();
        std::fs::write(&p, &b).unwrap();
        let (s, state) = parse(&p, &b);
        assert_eq!((state, s.memos.len(), s.resources.len()), (State::Damaged, 1, 0));
        // Its attachment is lost here: it doesn't replace what the server has.
        assert!(s.doubt.contains("m2") && !intact::complete(&p));
        // Cut off halfway: nothing to read, and the file is kept too.
        let half = &b[..b.len() / 2];
        std::fs::write(&p, half).unwrap();
        assert_eq!(parse(&p, half).0.memos.len(), 0);
        assert_eq!(std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".unreadable-")).count(), 2);
        // Something is there that can't be read as a file: not "missing".
        std::fs::remove_file(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        assert_eq!(sealed::read(&p), sealed::Read::Locked);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
