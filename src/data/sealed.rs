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
//!   but its key doesn't open the file (the key is gone, or the file is damaged), a copy of the file
//!   is kept (intact.rs) and a new one starts; not in the run that had to make the key.

use std::path::Path;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use rand::RngCore;

use super::intact::{self, State};

pub const MAGIC: &[u8] = b"MEMOCTRL-REST1";
const IV: usize = 12;
const TAG: usize = 16;

/// What [read] found.
#[derive(Debug, PartialEq)]
pub enum Read {
    /// No file (or one that couldn't be opened: a copy of it is kept).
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

/// Reads [path]. An ordinary file is sealed in place when the keyring answers (the move from
/// earlier versions); see the rules at the top for a sealed file that can't be opened.
pub fn read(path: &Path) -> Read {
    let bytes = match intact::bytes(path) {
        Ok(Some(b)) => b,
        Ok(None) => return Read::Missing,
        // It's there, but can't be read right now: no reason to start a new one over it.
        Err(_) => return Read::Locked,
    };
    // (A key made only now opens nothing from before: the keyring may be another one than before. This run
    // leaves the file alone then.)
    let lost = || if !new_key() && intact::damaged(path) == State::Damaged { Read::Missing } else { Read::Locked };
    if bytes.is_empty() {
        return lost();
    }
    if !is_sealed(&bytes) {
        let k = key();
        if k.is_none() {
            super::later::later(super::db::seal_now);
        }
        if let Some(k) = k {
            let sealed = seal(&k, &bytes);
            // Only a copy that opens again takes the ordinary file's place.
            if open(&k, &sealed).as_deref() == Some(&bytes[..]) {
                let _ = intact::write(path, &sealed);
            }
        }
        return Read::Data(bytes);
    }
    // A key means the keyring was reached: a file it can't open is lost (the key was replaced, or
    // the file is damaged).
    let Some(k) = key() else { return Read::Locked };
    match open(&k, &bytes) {
        Some(plain) => Read::Data(plain),
        None => lost(),
    }
}

/// The keyring gives the data key (now).
pub fn has_key() -> bool {
    key().is_some()
}

/// Replaces [path] with [plain], sealed (as it is without a keyring). Callers don't call this after
/// [Read::Locked].
pub fn write(path: &Path, plain: &[u8]) -> std::io::Result<()> {
    match key() {
        Some(k) => intact::write(path, &seal(&k, plain)),
        None => {
            super::later::later(super::db::seal_now);
            intact::write(path, plain)
        }
    }
}

// ---------- The data key ----------

#[cfg(test)]
thread_local! {
    /// The data key of the test that runs on this thread (None: no keyring). Unit tests never
    /// touch a real keyring.
    pub static TEST_KEY: std::cell::Cell<Option<[u8; 32]>> = const { std::cell::Cell::new(Some([7u8; 32])) };
}

/// The data key was made in this run.
#[cfg(not(test))]
static MADE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(not(test))]
fn new_key() -> bool {
    MADE.load(std::sync::atomic::Ordering::SeqCst)
}

#[cfg(test)]
thread_local! {
    static TEST_MADE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn new_key() -> bool {
    TEST_MADE.with(|m| m.get())
}

#[cfg(test)]
fn key() -> Option<[u8; 32]> {
    TEST_KEY.with(|k| k.get())
}

/// The data key, made the first time it's needed. None when the keyring can't be reached; that
/// isn't asked again for five seconds, so a keyring that doesn't answer can't stall every read.
#[cfg(not(test))]
fn key() -> Option<[u8; 32]> {
    use std::time::{Duration, Instant};
    static STATE: std::sync::Mutex<(Option<[u8; 32]>, Option<Instant>)> = std::sync::Mutex::new((None, None));
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if s.0.is_some() {
        return s.0;
    }
    if s.1.is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
        return None;
    }
    s.0 = fetch_key();
    s.1 = s.0.is_none().then(Instant::now);
    s.0
}

/// From the keyring (item "data-key" of this app id), made and stored the first time.
#[cfg(not(test))]
fn fetch_key() -> Option<[u8; 32]> {
    use crate::data::guard::{Secret, keyring};
    use base64::Engine;
    let read = |b: Vec<u8>| <[u8; 32]>::try_from(&base64::engine::general_purpose::STANDARD.decode(b).ok()?[..]).ok();
    let fut = async move {
        // Looked up; only a keyring that answered "nothing there" gets a new key, and never in the
        // place of one that is there after all.
        if let Some(b) = keyring(crate::app_id(), "data-key", Secret::GetKey).await.ok()? {
            return read(b);
        }
        let mut k = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut k);
        let value = base64::engine::general_purpose::STANDARD.encode(k).into_bytes();
        keyring(crate::app_id(), "data-key", Secret::PutNew { label: "MemoCtrl data-key".into(), value }).await.ok()?;
        MADE.store(true, std::sync::atomic::Ordering::SeqCst);
        // Only a key that reads back is used.
        read(keyring(crate::app_id(), "data-key", Secret::GetKey).await.ok()??)
    };
    // A runtime of its own on a thread of its own: this is called from the main thread and from
    // workers, and the shared runtime may have every worker waiting.
    std::thread::spawn(move || tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?.block_on(fut)).join().ok()?
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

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
    fn a_file_the_key_cannot_open_is_kept() {
        let d = dir("wrong");
        let p = d.join("memos.json");
        write(&p, b"old key").unwrap();
        let sealed = std::fs::read(&p).unwrap();
        TEST_KEY.with(|k| k.set(Some([8; 32])));
        // A key made just now: the right one may still be there tomorrow.
        TEST_MADE.with(|m| m.set(true));
        assert_eq!(read(&p), Read::Locked);
        assert!(intact::complete(&p) && std::fs::read(&p).unwrap() == sealed);
        TEST_MADE.with(|m| m.set(false));
        assert_eq!(read(&p), Read::Missing);
        let copy = std::fs::read_dir(&d).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with("memos.json.unreadable-")).unwrap();
        assert_eq!(std::fs::read(copy.path()).unwrap(), sealed);
        assert!(!intact::complete(&p));
        TEST_KEY.with(|k| k.set(Some([7; 32])));
    }
}
