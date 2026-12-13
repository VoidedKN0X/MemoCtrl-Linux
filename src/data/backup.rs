// SPDX-License-Identifier: GPL-3.0-only
//! MemoCtrl's settings as a JSON file the user keeps (SettingsBackup.kt). Only settings: no account,
//! server address, access token, PIN, client certificate or memo. The app lock and its timing are left
//! out on purpose; "Hide in screenshots" and "Hide in recent apps" can only be turned on by a file.
//! The same format as the Android app, so a file moves between the two.

use serde::{Deserialize, Serialize};

use crate::data::prefs::{self, Prefs};

pub const FORMAT: &str = "memoctrl-settings";
pub const VERSION: i64 = 1;
pub const MAX_BYTES: usize = 256 * 1024;

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct BackupSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edit_gesture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub autosave: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search_includes_archived: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_images: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hide_screenshots: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hide_recents: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync_interval: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync_wifi_only: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync_charging: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_updates: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_previews: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map_tiles: Option<bool>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct Backup {
    pub format: String,
    pub version: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    pub settings: BackupSettings,
}

impl Default for Backup {
    fn default() -> Self {
        Backup { format: FORMAT.into(), version: VERSION, app_version: None, created_at: None, settings: BackupSettings::default() }
    }
}

/// The interval names the Android app writes.
pub fn interval_name(minutes: u32) -> &'static str {
    match minutes {
        15 => "MINUTES_15",
        30 => "MINUTES_30",
        60 => "HOUR_1",
        360 => "HOURS_6",
        _ => "OFF",
    }
}

fn interval_minutes(name: &str) -> Option<u32> {
    Some(match name {
        "OFF" => 0,
        "MINUTES_15" => 15,
        "MINUTES_30" => 30,
        "HOUR_1" => 60,
        "HOURS_6" => 360,
        _ => return None,
    })
}

pub fn export(p: &Prefs) -> String {
    let b = Backup {
        app_version: Some(concat!(env!("CARGO_PKG_VERSION"), " (Linux)").into()),
        created_at: Some(crate::util::to_rfc3339(crate::util::now_ms())),
        settings: BackupSettings {
            edit_gesture: Some(p.edit_gesture.clone()),
            autosave: Some(p.autosave),
            search_includes_archived: Some(p.search_includes_archived),
            external_images: Some(p.external_images),
            hide_screenshots: Some(p.hide_screenshots),
            hide_recents: Some(p.hide_recents),
            sync_interval: Some(interval_name(p.sync_interval).into()),
            sync_wifi_only: Some(p.sync_wifi_only),
            sync_charging: Some(p.sync_charging),
            live_updates: Some(p.live_updates),
            link_previews: Some(p.link_previews),
            map_tiles: Some(p.map_tiles),
        },
        ..Default::default()
    };
    serde_json::to_string_pretty(&b).unwrap_or_default()
}

pub enum ParseError {
    NotValid,
    TooNew,
}

pub fn parse(text: &str) -> Result<Backup, ParseError> {
    let b: Backup = serde_json::from_str(text).map_err(|_| ParseError::NotValid)?;
    if b.format != FORMAT {
        return Err(ParseError::NotValid);
    }
    if b.version > VERSION {
        return Err(ParseError::TooNew);
    }
    Ok(b)
}

/// [current] with the settings from [b] applied. Values the app doesn't know are skipped.
pub fn apply(current: &Prefs, b: &BackupSettings) -> Prefs {
    let mut p = current.clone();
    if let Some(g) = b.edit_gesture.as_deref().filter(|g| prefs::EDIT_GESTURES.contains(g)) {
        p.edit_gesture = g.into();
    }
    if let Some(v) = b.autosave {
        p.autosave = v;
    }
    if let Some(v) = b.search_includes_archived {
        p.search_includes_archived = v;
    }
    if let Some(v) = b.external_images {
        p.external_images = v;
    }
    // Privacy switches are only ever turned on by a file.
    p.hide_screenshots = current.hide_screenshots || b.hide_screenshots == Some(true);
    p.hide_recents = current.hide_recents || b.hide_recents == Some(true);
    if let Some(m) = b.sync_interval.as_deref().and_then(interval_minutes) {
        p.sync_interval = m;
    }
    if let Some(v) = b.sync_wifi_only {
        p.sync_wifi_only = v;
    }
    if let Some(v) = b.sync_charging {
        p.sync_charging = v;
    }
    if let Some(v) = b.live_updates {
        p.live_updates = v;
    }
    if let Some(v) = b.link_previews {
        p.link_previews = v;
    }
    if let Some(v) = b.map_tiles {
        p.map_tiles = v;
    }
    p
}

/// A changed setting for the confirmation: which one, its value now and after.
pub enum Value {
    Bool(bool),
    Gesture(String),
    Interval(u32),
}

pub fn changes(current: &Prefs, b: &BackupSettings) -> Vec<(&'static str, Value, Value)> {
    let after = apply(current, b);
    let mut out = vec![];
    if current.edit_gesture != after.edit_gesture {
        out.push(("editGesture", Value::Gesture(current.edit_gesture.clone()), Value::Gesture(after.edit_gesture.clone())));
    }
    let bools: [(&str, bool, bool); 10] = [
        ("autosave", current.autosave, after.autosave),
        ("searchIncludesArchived", current.search_includes_archived, after.search_includes_archived),
        ("externalImages", current.external_images, after.external_images),
        ("hideScreenshots", current.hide_screenshots, after.hide_screenshots),
        ("hideRecents", current.hide_recents, after.hide_recents),
        ("syncWifiOnly", current.sync_wifi_only, after.sync_wifi_only),
        ("syncCharging", current.sync_charging, after.sync_charging),
        ("liveUpdates", current.live_updates, after.live_updates),
        ("linkPreviews", current.link_previews, after.link_previews),
        ("mapTiles", current.map_tiles, after.map_tiles),
    ];
    for (k, a, z) in bools {
        if a != z {
            out.push((k, Value::Bool(a), Value::Bool(z)));
        }
        if k == "hideRecents" && current.sync_interval != after.sync_interval {
            out.push(("syncInterval", Value::Interval(current.sync_interval), Value::Interval(after.sync_interval)));
        }
    }
    out
}
