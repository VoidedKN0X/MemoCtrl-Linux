// SPDX-License-Identifier: GPL-3.0-only
//! Encryption at rest: the memo store (memos.json) is sealed with AES-256-GCM under the app's
//! data key, 32 random bytes kept in the keyring:
//!
//!     "MEMOCTRL-REST1" | IV (12) | ciphertext + tag (16)
//!
//! - A file that doesn't start with that marker is an ordinary file from before (or from a time
//!   without a keyring): it still reads, and is sealed in place as soon as the keyring answers,
//!   after checking that the sealed copy opens again.
//! - Without a keyring, files are written as before (private to you, mode 0600).
//! - A sealed file is never written over while it can't be opened: when the keyring can't be
//!   reached, [read] says [Read::Locked] and the caller writes nothing; when the keyring answers
//!   but its key doesn't open the file (the key is gone, or the file is damaged), the file is moved
//!   aside as `<name>.unreadable` and a new one starts.
//! - Every write goes through a temporary file, a sync and a rename.

use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use rand::RngCore;

pub const MAGIC: &[u8] = b"MEMOCTRL-REST1";
const IV: usize = 12;
const TAG: usize = 16;

/// What [read] found.
#[derive(Debug, PartialEq)]
pub enum Read {
    /// No file (or one that couldn't be opened, now moved aside).
    Missing,
    Data(Vec<u8>),
    /// Sealed, and the keyring can't be reached right now: nothing may be written in its place.
    Locked,
}

pub fn is_sealed(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

pub fn seal(key: &[u8; 32], plain: &[u8]) -> Vec<u8> {
    let cipher = aes_gcm::Aes256Gcm::new_from_slice(key).expect("key length");
    let mut iv = [0u8; IV];
    rand::thread_rng().fill_bytes(&mut iv);
    let nonce = aes_gcm::Nonce::try_from(&iv[..]).expect("nonce");
    let mut out = MAGIC.to_vec();
    out.extend(iv);
    out.extend(cipher.encrypt(&nonce, Payload { msg: plain, aad: MAGIC }).expect("encrypt"));
    out
}

/// None for a wrong key or a damaged file.
pub fn open(key: &[u8; 32], sealed: &[u8]) -> Option<Vec<u8>> {
    let body = sealed.strip_prefix(MAGIC)?;
    if body.len() < IV + TAG {
        return None;
    }
    let cipher = aes_gcm::Aes256Gcm::new_from_slice(key).ok()?;
    let nonce = aes_gcm::Nonce::try_from(&body[..IV]).ok()?;
    cipher.decrypt(&nonce, Payload { msg: &body[IV..], aad: MAGIC }).ok()
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    path.with_file_name(format!("{}{suffix}", path.file_name().and_then(|n| n.to_str()).unwrap_or("file")))
}

/// Replaces [path] in one step with [bytes], readable only by you.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    if let Some(d) = path.parent() {
        if !d.exists() {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d)?;
        }
    }
    let tmp = sibling(path, ".tmp");
    let r = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        // A leftover from an older version keeps its mode on open: make it private too.
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// Reads [path]. An ordinary file is sealed in place when the keyring answers (the move from
/// earlier versions); see the rules at the top for a sealed file that can't be opened.
pub fn read(path: &Path) -> Read {
    let Ok(bytes) = std::fs::read(path) else { return Read::Missing };
    if !is_sealed(&bytes) {
        if !bytes.is_empty() {
            if let Some(k) = key() {
                let sealed = seal(&k, &bytes);
                // Only a copy that opens again takes the ordinary file's place.
                if open(&k, &sealed).as_deref() == Some(&bytes[..]) {
                    let _ = write_atomic(path, &sealed);
                }
            }
        }
        return Read::Data(bytes);
    }
    // A key means the keyring was reached: a file it can't open is lost (the key was replaced, or
    // the file is damaged).
    let Some(k) = key() else { return Read::Locked };
    match open(&k, &bytes) {
        Some(plain) => Read::Data(plain),
        None => {
            let mut aside = sibling(path, ".unreadable");
            if aside.exists() {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                aside = sibling(path, &format!(".unreadable.{now}"));
            }
            if std::fs::rename(path, &aside).is_ok() { Read::Missing } else { Read::Locked }
        }
    }
}

/// Replaces [path] with [plain], sealed (as it is without a keyring). Callers don't call this after
/// [Read::Locked].
pub fn write(path: &Path, plain: &[u8]) -> std::io::Result<()> {
    match key() {
        Some(k) => write_atomic(path, &seal(&k, plain)),
        None => write_atomic(path, plain),
    }
}

// ---------- The data key ----------

#[cfg(test)]
thread_local! {
    /// The data key of the test that runs on this thread (None: no keyring). Unit tests never
    /// touch a real keyring.
    pub static TEST_KEY: std::cell::Cell<Option<[u8; 32]>> = const { std::cell::Cell::new(Some([7u8; 32])) };
}

#[cfg(test)]
fn key() -> Option<[u8; 32]> {
    TEST_KEY.with(|k| k.get())
}

/// The data key, made the first time it's needed. None when the keyring can't be reached; that
/// isn't asked again for half a minute, so a keyring that doesn't answer can't stall every read.
#[cfg(not(test))]
fn key() -> Option<[u8; 32]> {
    use std::time::{Duration, Instant};
    static STATE: std::sync::Mutex<(Option<[u8; 32]>, Option<Instant>)> = std::sync::Mutex::new((None, None));
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if s.0.is_some() {
        return s.0;
    }
    if s.1.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
        return None;
    }
    s.0 = fetch_key();
    s.1 = s.0.is_none().then(Instant::now);
    s.0
}

/// From the keyring (item "data-key" of this app id), made and stored the first time.
#[cfg(not(test))]
fn fetch_key() -> Option<[u8; 32]> {
    use base64::Engine;
    use std::collections::HashMap;
    let fut = async move {
        let attrs: HashMap<&str, String> = HashMap::from([("application", crate::app_id().to_string()), ("kind", "data-key".to_string())]);
        let kr = crate::keyring_open().await?;
        // Looked up; only a keyring that answered "nothing there" gets a new key.
        let items = tokio::time::timeout(crate::KEYRING_WAIT, kr.search_items(&attrs)).await.ok()?.ok()?;
        if let Some(item) = items.first() {
            let s = item.secret().await.ok()?;
            let b = base64::engine::general_purpose::STANDARD.decode(s.as_bytes()).ok()?;
            return <[u8; 32]>::try_from(&b[..]).ok();
        }
        let mut k = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut k);
        let v = base64::engine::general_purpose::STANDARD.encode(k);
        kr.create_item("MemoCtrl data-key", &attrs, v.into_bytes(), true).await.ok()?;
        Some(k)
    };
    // A runtime of its own on a thread of its own: this is called from the main thread and from
    // workers, and the shared runtime may have every worker waiting.
    std::thread::spawn(move || tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?.block_on(fut)).join().ok()?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("memoctrl-sealed-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn round_trip() {
        let p = dir("rt").join("memos.json");
        assert_eq!(read(&p), Read::Missing);
        write(&p, b"{\"memos\":\"private\"}").unwrap();
        let disk = std::fs::read(&p).unwrap();
        assert!(is_sealed(&disk) && !disk.windows(7).any(|w| w == b"private"));
        assert_eq!(read(&p), Read::Data(b"{\"memos\":\"private\"}".to_vec()));
    }

    #[test]
    fn an_ordinary_file_from_before_is_read_and_sealed_in_place() {
        let p = dir("old").join("memos.json");
        std::fs::write(&p, b"{\"memos\":{\"a\":\"my note\"}}").unwrap();
        assert_eq!(read(&p), Read::Data(b"{\"memos\":{\"a\":\"my note\"}}".to_vec()));
        let disk = std::fs::read(&p).unwrap();
        assert!(is_sealed(&disk) && !disk.windows(7).any(|w| w == b"my note"));
        assert_eq!(read(&p), Read::Data(b"{\"memos\":{\"a\":\"my note\"}}".to_vec()));
    }

    #[test]
    fn without_a_keyring_nothing_is_lost() {
        let d = dir("nokey");
        let p = d.join("memos.json");
        // An ordinary file stays as it is and reads.
        std::fs::write(&p, b"plain").unwrap();
        TEST_KEY.with(|k| k.set(None));
        assert_eq!(read(&p), Read::Data(b"plain".to_vec()));
        assert_eq!(std::fs::read(&p).unwrap(), b"plain");
        // A sealed file can't be read then, and is left alone.
        TEST_KEY.with(|k| k.set(Some([7; 32])));
        write(&p, b"kept").unwrap();
        let sealed = std::fs::read(&p).unwrap();
        TEST_KEY.with(|k| k.set(None));
        assert_eq!(read(&p), Read::Locked);
        assert_eq!(std::fs::read(&p).unwrap(), sealed);
        TEST_KEY.with(|k| k.set(Some([7; 32])));
        assert_eq!(read(&p), Read::Data(b"kept".to_vec()));
    }

    #[test]
    fn a_file_the_key_cannot_open_is_set_aside_not_deleted() {
        let d = dir("wrong");
        let p = d.join("memos.json");
        write(&p, b"old key").unwrap();
        let sealed = std::fs::read(&p).unwrap();
        TEST_KEY.with(|k| k.set(Some([8; 32])));
        assert_eq!(read(&p), Read::Missing);
        assert_eq!(std::fs::read(d.join("memos.json.unreadable")).unwrap(), sealed);
        TEST_KEY.with(|k| k.set(Some([7; 32])));
    }
}
