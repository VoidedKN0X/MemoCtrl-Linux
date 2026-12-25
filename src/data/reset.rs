// SPDX-License-Identifier: GPL-3.0-only
//! "Forgot PIN?": everything behind the lock goes first, the app lock last.
//!
//! That a reset has started is written down first, in a file that survives MemoCtrl being killed, and
//! MemoCtrl starts again: nothing of the old run (open connections, copies in memory) can write anything
//! back. The erasing happens at that start, before a window shows, and is done again at the next one
//! if it was cut off. The lock is only taken off when everything is gone. Only MemoCtrl's own files and
//! keyring items are touched.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::data::{accounts, certs, guard, lock};

const MARKER: &str = "reset-started";
/// The lock's own files (intact.rs): they go last.
const KEEP: [&str; 5] = ["lock.json", "lock.json.copy", "lock.json.tries", "lock.json.writer", MARKER];
/// The last try left something behind (the lock screen says so).
static FAILED: AtomicBool = AtomicBool::new(false);

/// Where the lock's own state is.
fn dir() -> PathBuf {
    gtk::glib::user_data_dir().join("memoctrl")
}

/// Makes a new or removed file in [dir] survive a power cut.
fn sync_dir(dir: &Path) {
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
}

/// Test builds: CTRL_TEST_RESET_KILL=<step> ends the app at that step, with no chance to tidy up.
fn test_kill(step: &str) {
    if crate::hook!("CTRL_TEST_RESET_KILL").as_deref() == Ok(step) {
        std::process::abort();
    }
}

/// This program, also while an update is replacing its file.
fn exe() -> String {
    let own = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    own.strip_suffix(" (deleted)").map(str::to_string).unwrap_or(own)
}

/// Writes down that everything has to go, and starts MemoCtrl again to do it. Only returns when that
/// didn't work; nothing has been erased then.
pub fn start() {
    if guard::write_private(&dir().join(MARKER), b"1").is_err() {
        return;
    }
    sync_dir(&dir());
    test_kill("started");
    use std::os::unix::process::CommandExt;
    let _ = std::process::Command::new(exe()).exec();
    let _ = std::fs::remove_file(dir().join(MARKER));
}

/// The right PIN (or finger) was given after all: what's left stays.
pub fn cancel() {
    let m = dir().join(MARKER);
    if m.exists() {
        let _ = std::fs::remove_file(m);
    }
    FAILED.store(false, Ordering::SeqCst);
}

pub fn failed() -> bool {
    FAILED.load(Ordering::SeqCst)
}

/// At the start, before anything else: finishes a reset that was started. Without one, nothing.
pub fn finish() {
    if !dir().join(MARKER).exists() {
        return;
    }
    if !crate::rt::rt().block_on(erase()) {
        FAILED.store(true, Ordering::SeqCst);
        return;
    }
    test_kill("erased");
    if !crate::rt::rt().block_on(lock::reset()) {
        FAILED.store(true, Ordering::SeqCst);
        return;
    }
    super::forget_unreadable();
    test_kill("unlocked");
    let _ = std::fs::remove_file(dir().join(MARKER));
    sync_dir(&dir());
}

/// Deletes what is in [dir] except [keep]. True when nothing else is left.
fn empty(dir: &Path, keep: &[&str]) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return !dir.exists() };
    let mut ok = true;
    for e in rd.flatten() {
        if keep.iter().any(|k| e.file_name() == *k) {
            continue;
        }
        // (A link is removed itself, not what it points to.)
        let r = if e.file_type().is_ok_and(|t| t.is_dir()) { std::fs::remove_dir_all(e.path()) } else { std::fs::remove_file(e.path()) };
        ok &= r.is_ok();
    }
    sync_dir(dir);
    ok
}

/// Deletes every keyring item of this [kind] of ours, also one whose account is already gone from the
/// list. True when the keyring answered and has none left: only then may the lock go.
async fn forget_items(kind: &str) -> bool {
    use crate::data::guard::{Secret, keyring};
    keyring(crate::app_id(), kind, Secret::Delete).await.is_ok() && matches!(keyring(crate::app_id(), kind, Secret::Get).await, Ok(None))
}

/// The accounts and their sign-in, the client certificate, memos, pictures and drafts. The settings stay.
async fn erase() -> bool {
    // (The keyring first: the list of accounts is still there when this is cut off.)
    if !(forget_items("token").await & forget_items("client-certificate").await) {
        return false;
    }
    accounts::forget_all().await;
    certs::clear().await;
    empty(&dir(), &KEEP) & empty(&gtk::glib::user_config_dir().join("memoctrl"), &["settings.json"]) & empty(&gtk::glib::user_cache_dir().join("memoctrl"), &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empties_but_keeps() {
        let d = std::env::temp_dir().join(format!("memoctrl-reset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("own/art")).unwrap();
        std::fs::create_dir_all(d.join("other")).unwrap();
        for f in ["own/lock.json", "own/art/a.bin", "own/x.json", "other/kept.txt"] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        std::os::unix::fs::symlink(d.join("other"), d.join("own/link")).unwrap();
        assert!(empty(&d.join("own"), &["lock.json"]));
        assert_eq!(std::fs::read_dir(d.join("own")).unwrap().count(), 1);
        assert!(d.join("other/kept.txt").exists(), "what a link points to stays");
        assert!(empty(&d.join("not-there"), &[]));
        let _ = std::fs::remove_dir_all(&d);
    }
}
