// SPDX-License-Identifier: GPL-3.0-only
//! The app's settings and drafts (AppSettings.kt): JSON files in ~/.config/memoctrl and
//! ~/.local/share/memoctrl.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::api::Location;
use crate::data::intact::{self, State};
use crate::data::lock;

/// Lock again after this many seconds away; -1 only when the app restarts.
pub const LOCK_TIMEOUTS: [i64; 6] = [0, 60, 300, 900, 3600, -1];
/// Background sync every this many minutes; 0 is off.
pub const SYNC_INTERVALS: [u32; 5] = [0, 15, 30, 60, 360];
pub const EDIT_GESTURES: [&str; 4] = ["NONE", "SINGLE", "DOUBLE", "LONG"];

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Prefs {
    /// "system", "light", "dark" or "black".
    pub theme: String,
    /// "Colour from wallpaper" (on by default since Ctrl Island): the tones come from the phone's
    /// accent colour instead of MemoCtrl's pink. A new key, so the old switch (off by default
    /// before) doesn't carry over.
    pub wallpaper_colour: bool,
    /// Solid panels instead of glass.
    pub reduce_transparency: bool,
    /// How a memo in a list opens in the editor, besides its menu: NONE, SINGLE, DOUBLE or LONG.
    pub edit_gesture: String,
    /// Save every change as you type, and sync it in the background.
    pub autosave: bool,
    pub search_includes_archived: bool,
    /// Whether the lock is on is in lock.json since 1.0.20 (lockstate.rs). Written here as well, for an
    /// older version that may be installed again. None: these settings don't say.
    pub app_lock: Option<bool>,
    pub app_lock_fingerprint: bool,
    pub lock_timeout: i64,
    /// Load pictures that memos link from other websites. Off: they show as a link instead.
    pub external_images: bool,
    /// Kept for settings files from Android; Phosh can't hide windows from screenshots or the app switcher.
    pub hide_screenshots: bool,
    pub hide_recents: bool,
    /// Periodic background sync in minutes, 0 = off.
    pub sync_interval: u32,
    pub sync_wifi_only: bool,
    pub sync_charging: bool,
    pub sync_failure_notice: bool,
    /// Stay connected to the server while the app is open, and sync as soon as something changes there.
    pub live_updates: bool,
    /// Ask the server for the title and description of links in a memo you open.
    pub link_previews: bool,
    /// Draw the Places map on OpenStreetMap's map pictures.
    pub map_tiles: bool,
    /// Offered in other apps' Open with and Share for text and pictures (data/openwith.rs).
    pub open_with: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            theme: "system".into(),
            wallpaper_colour: true,
            reduce_transparency: false,
            edit_gesture: "NONE".into(),
            autosave: false,
            search_includes_archived: false,
            app_lock: None,
            app_lock_fingerprint: false,
            lock_timeout: 0,
            external_images: false,
            hide_screenshots: false,
            hide_recents: false,
            sync_interval: 0,
            sync_wifi_only: false,
            sync_charging: false,
            sync_failure_notice: false,
            live_updates: true,
            link_previews: true,
            map_tiles: false,
            open_with: false,
        }
    }
}

fn path() -> PathBuf {
    gtk::glib::user_config_dir().join("memoctrl").join("settings.json")
}

pub fn load() -> Prefs {
    let mut p: Prefs = intact::load(&path());
    if !LOCK_TIMEOUTS.contains(&p.lock_timeout) {
        p.lock_timeout = 0;
    }
    if !SYNC_INTERVALS.contains(&p.sync_interval) {
        p.sync_interval = 0;
    }
    if !EDIT_GESTURES.contains(&p.edit_gesture.as_str()) {
        p.edit_gesture = "NONE".into();
    }
    p
}

/// The app lock's switch as versions before 1.0.20 kept it here, and how the settings were found.
pub fn lock_switch() -> (bool, State) {
    let (p, state) = intact::load_checked::<Prefs>(&path());
    match p.app_lock {
        Some(on) => (on, state),
        None => (false, if state.suspect() { state } else { State::Missing }),
    }
}

/// Settings that could only partly be read are written again (the file as it was is kept, intact.rs).
pub fn repair() {
    if lock_switch().1 == State::Damaged {
        update(|_| {});
    }
}

pub fn save(p: &Prefs) {
    // While it isn't known whether the lock is on, the switch can't be written either.
    if lock::asking() {
        return;
    }
    let p = Prefs { app_lock: Some(lock::enabled()), ..p.clone() };
    crate::saved::json(&p, |b| intact::write(&path(), b));
    crate::bg::settings_changed();
}

pub fn update(f: impl FnOnce(&mut Prefs)) -> Prefs {
    let mut p = load();
    f(&mut p);
    save(&p);
    p
}

/// Runs MemoCtrl at login with --background while it does its own background sync.
pub fn set_autostart(on: bool) {
    if crate::test_mode() {
        return; // a test instance never starts at login
    }
    let dir = gtk::glib::user_config_dir().join("autostart");
    let file = dir.join("com.vknxworks.MemoCtrl.Background.desktop");
    if !on {
        let _ = std::fs::remove_file(file);
        return;
    }
    let exe = crate::exe_path();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(
        file,
        format!("[Desktop Entry]\nType=Application\nName=MemoCtrl (background sync)\nComment=Syncs your memos with your Memos server\nExec={exe} --background\nIcon=com.vknxworks.MemoCtrl\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n"),
    );
}

// ---------- Drafts ----------

/// An unsent new memo, kept per account until it's posted or thrown away.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Draft {
    pub content: String,
    pub location: Option<Location>,
    /// The text of the memo these changes were made in (not for a new memo).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// What was added to it (ids).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.content.is_empty() && self.location.is_none() && self.files.is_empty()
    }
    /// Both in one: nothing of either is lost.
    pub fn and(self, other: Draft) -> Draft {
        let content = [self.content, other.content].into_iter().filter(|c| !c.trim().is_empty()).collect::<Vec<_>>().join("\n\n");
        Draft { content, location: self.location.or(other.location), from: self.from, files: self.files.into_iter().chain(other.files).collect() }
    }
}

fn drafts_path() -> PathBuf {
    // (In unit tests a folder of its own for each run: a file left there makes the next run ask the keyring for a lock.)
    #[cfg(test)]
    return std::env::temp_dir().join(format!("memoctrl-unit-{}", std::process::id())).join("drafts.json");
    #[cfg(not(test))]
    gtk::glib::user_data_dir().join("memoctrl").join("drafts.json")
}

fn drafts() -> HashMap<String, Draft> {
    intact::load(&drafts_path())
}

fn save_drafts(d: &HashMap<String, Draft>) {
    crate::saved::json(d, |b| intact::write(&drafts_path(), b));
}

pub fn edit_key(account: &str, memo: &str) -> String {
    format!("{account}|edit:{memo}")
}

/// [key] is an account key, or [edit_key] for unsaved changes to an existing memo.
pub fn draft(key: &str) -> Draft {
    drafts().remove(&crate::util::short_hash(key)).unwrap_or_default()
}

pub fn save_draft(key: &str, d: &Draft) {
    let mut all = drafts();
    if d.is_empty() {
        all.remove(&crate::util::short_hash(key));
    } else {
        all.insert(crate::util::short_hash(key), d.clone());
    }
    save_drafts(&all);
}

pub fn clear_draft(key: &str) {
    let mut all = drafts();
    if all.remove(&crate::util::short_hash(key)).is_some() {
        save_drafts(&all);
    }
}
