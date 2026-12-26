// SPDX-License-Identifier: GPL-3.0-only
pub mod accounts;
pub mod away;
pub mod backup;
pub mod certs;
pub mod db;
pub mod files;
#[cfg(test)]
pub mod fake_keyring;
pub mod fprint;
pub mod guard;
// (Shared files: each app uses the part it needs.)
#[allow(dead_code)]
pub mod intact;
pub mod later;
pub mod lock;
#[allow(dead_code)]
pub mod lockstate;
pub mod markdown;
pub mod memozip;
pub mod prefs;
pub mod reset;
pub mod save_as;
pub mod repo;
pub mod sealed;
pub mod ziptasks;
pub mod openwith;

/// Nobody is signed in any more: what was kept of files that couldn't be read goes too.
pub fn forget_unreadable() {
    db::flush();
    for d in [gtk::glib::user_config_dir(), gtk::glib::user_data_dir()] {
        let d = d.join("memoctrl");
        // (1.0.19 and earlier kept the memos under this name.)
        let _ = std::fs::remove_file(d.join("memos.json.unreadable"));
        intact::forget(&d);
    }
}
