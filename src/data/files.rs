// SPDX-License-Identifier: GPL-3.0-only
//! Attachment files kept on the phone, in a private folder per account (FileStorage.kt).
//! Addresses are file:// URIs, like on Android.

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    gtk::glib::user_data_dir().join("memoctrl").join("attachments")
}

fn account_dir(account: &str) -> PathBuf {
    let d = root().join(crate::util::short_hash(account));
    let _ = std::fs::create_dir_all(&d);
    d
}

/// A file name that can't leave its folder or hide control characters.
pub fn safe_name(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if c == '/' || c == '\\' || c == ':' || (c as u32) < 32 || c == '\u{7f}' { '_' } else { c }).collect();
    let cleaned = cleaned.trim().trim_start_matches('.').to_string();
    let short: String = cleaned.chars().take(120).collect();
    if short.trim().is_empty() { "file".into() } else { short }
}

pub fn file_uri(p: &Path) -> String {
    gtk::glib::filename_to_uri(p, None).map(|s| s.to_string()).unwrap_or_else(|_| format!("file://{}", p.display()))
}

/// The path of a file:// address, None for anything else.
pub fn path_of(uri: &str) -> Option<PathBuf> {
    if !uri.starts_with("file://") {
        return None;
    }
    gtk::glib::filename_from_uri(uri).ok().map(|(p, _)| p)
}

/// Copies [src] into [account]'s folder as [filename] and returns its file:// address.
pub fn save_file(account: &str, src: &Path, filename: &str) -> std::io::Result<String> {
    let target = account_dir(account).join(safe_name(filename));
    std::fs::copy(src, &target)?;
    Ok(file_uri(&target))
}

pub fn save_bytes(account: &str, bytes: &[u8], filename: &str) -> std::io::Result<String> {
    let target = account_dir(account).join(safe_name(filename));
    std::fs::write(&target, bytes)?;
    Ok(file_uri(&target))
}

/// Whether [p] is inside the attachments folder, i.e. a file MemoCtrl wrote itself.
pub fn is_own_file(p: &Path) -> bool {
    match (p.canonicalize(), root().canonicalize()) {
        (Ok(a), Ok(r)) => a.starts_with(r),
        _ => false,
    }
}

/// Deletes a file MemoCtrl wrote. Anything outside the attachments folder is left alone.
pub fn delete_file(uri: &str) {
    if let Some(p) = path_of(uri) {
        if is_own_file(&p) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// The file of an address, when it's one of MemoCtrl's own files and still there.
pub fn own_existing(uri: &str) -> Option<PathBuf> {
    let p = path_of(uri)?;
    (is_own_file(&p) && p.is_file()).then_some(p)
}

/// Copies one of MemoCtrl's files into [account]'s folder and returns the copy's address (or [uri]
/// itself when it isn't one, or couldn't be copied). The original stays.
pub fn copy_to_account(uri: &str, account: &str) -> String {
    let Some(p) = own_existing(uri) else { return uri.to_string() };
    let Some(name) = p.file_name() else { return uri.to_string() };
    let target = account_dir(account).join(name);
    if target.canonicalize().ok() == p.canonicalize().ok() {
        return uri.to_string();
    }
    match std::fs::copy(&p, &target) {
        Ok(_) => file_uri(&target),
        Err(_) => uri.to_string(),
    }
}

pub fn delete_account_files(account: &str) {
    let _ = std::fs::remove_dir_all(root().join(crate::util::short_hash(account)));
}

/// Deletes [account]'s files except the ones [keep] still point to.
pub fn delete_account_files_except(account: &str, keep: &[String]) {
    let dir = root().join(crate::util::short_hash(account));
    let kept: std::collections::HashSet<PathBuf> = keep.iter().filter_map(|u| path_of(u)).filter_map(|p| p.canonicalize().ok()).collect();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let p = e.path();
            if !p.canonicalize().map(|c| kept.contains(&c)).unwrap_or(false) {
                let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            }
        }
    }
    let _ = std::fs::remove_dir(&dir);
}

/// The app's cache folder (downloads for opening, photos, unpacked imports).
pub fn cache_dir(name: &str) -> PathBuf {
    let d = gtk::glib::user_cache_dir().join("memoctrl").join(name);
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Files older than a day in "open" and "camera", and every unpacked import or export, are removed.
pub fn clean_cache() {
    let cutoff = std::time::SystemTime::now() - std::time::Duration::from_secs(24 * 3600);
    for name in ["open", "camera"] {
        if let Ok(rd) = std::fs::read_dir(cache_dir(name)) {
            for e in rd.flatten() {
                if e.metadata().and_then(|m| m.modified()).map(|t| t < cutoff).unwrap_or(false) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
    if let Ok(rd) = std::fs::read_dir(gtk::glib::user_cache_dir().join("memoctrl")) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.starts_with("import-") || n.starts_with("export-") {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

/// A MIME type from a file name, for files picked or imported.
pub fn mime_for(name: &str) -> Option<String> {
    let ext = name.rsplit('.').next().unwrap_or("").to_lowercase();
    let m = match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "aac" => "audio/aac",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "zip" => "application/zip",
        "json" => "application/json",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        _ => return gtk::gio::content_type_guess(Some(name), None::<&[u8]>).0.to_string().split(';').next().and_then(|ct| gtk::gio::content_type_get_mime_type(ct).map(|m| m.to_string())).filter(|m| m != "application/octet-stream"),
    };
    Some(m.into())
}
