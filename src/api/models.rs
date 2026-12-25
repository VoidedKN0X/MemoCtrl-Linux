// SPDX-License-Identifier: GPL-3.0-only
//! What memos, attachments and users look like (Models.kt).

use serde::{Deserialize, Serialize};

/// Who can see a memo. SPACE only exists on newer servers and is kept as-is when a memo already has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Visibility {
    #[default]
    #[serde(rename = "PRIVATE")]
    Private,
    #[serde(rename = "PROTECTED")]
    Protected,
    #[serde(rename = "PUBLIC")]
    Public,
    #[serde(rename = "SPACE")]
    Space,
}

impl Visibility {
    pub fn api(self) -> &'static str {
        match self {
            Visibility::Private => "PRIVATE",
            Visibility::Protected => "PROTECTED",
            Visibility::Public => "PUBLIC",
            Visibility::Space => "SPACE",
        }
    }
    pub fn from_api(s: Option<&str>) -> Self {
        match s.unwrap_or("") {
            "PROTECTED" => Visibility::Protected,
            "PUBLIC" => Visibility::Public,
            "SPACE" => Visibility::Space,
            _ => Visibility::Private,
        }
    }
}

/// Matches the location metadata in the Memos API.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Location {
    pub placeholder: String,
    pub latitude: f64,
    pub longitude: f64,
}

impl Location {
    pub fn has_valid_coordinates(&self) -> bool {
        self.latitude.is_finite() && self.longitude.is_finite() && (-90.0..=90.0).contains(&self.latitude) && (-180.0..=180.0).contains(&self.longitude)
    }
    pub fn coordinates_text(&self) -> String {
        format!("{:.6}°, {:.6}°", self.latitude, self.longitude)
    }
    pub fn display_text(&self) -> String {
        let p = self.placeholder.trim();
        if p.is_empty() { self.coordinates_text() } else { p.to_string() }
    }
    /// What the user typed; None unless both coordinates are numbers in range.
    pub fn from_input(placeholder: &str, latitude: &str, longitude: &str) -> Option<Location> {
        let parse = |s: &str| s.trim().replace(',', ".").replace('−', "-").parse::<f64>().ok();
        let l = Location { placeholder: placeholder.trim().to_string(), latitude: parse(latitude)?, longitude: parse(longitude)? };
        l.has_valid_coordinates().then_some(l)
    }
}

#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct User {
    pub identifier: String,
    pub name: String,
    pub start_date: i64,
    pub default_visibility: Visibility,
    pub avatar_url: Option<String>,
}

/// A memo as the server returned it.
#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct RemoteMemo {
    pub remote_id: String,
    pub content: String,
    pub date: i64,
    pub pinned: bool,
    pub visibility: Visibility,
    pub resources: Vec<RemoteResource>,
    pub archived: bool,
    pub updated_at: Option<i64>,
    pub location: Option<Location>,
    pub creator: Option<User>,
    /// Who wrote it, the way the server names users ("users/1", or "1" on Memos 0.21).
    pub creator_id: Option<String>,
    /// The memo this one is a comment on, when it is one.
    pub parent: Option<String>,
}

/// One reaction on a memo: who reacted ("users/1") with which emoji. [name] deletes it.
#[derive(Clone, Debug)]
pub struct RemoteReaction {
    pub name: String,
    pub creator: String,
    pub kind: String,
}

/// A link between two memos: [comment] links are made by the server when someone comments.
#[derive(Clone, Debug)]
pub struct RemoteRelation {
    pub memo: String,
    pub memo_snippet: String,
    pub related: String,
    pub related_snippet: String,
    pub comment: bool,
}

/// A saved view on the server: a name for a filter (a "shortcut" on Memos 0.25 to 0.30).
#[derive(Clone, Debug)]
pub struct SavedView {
    pub name: String,
    pub title: String,
    pub filter: String,
}

/// What the server found out about a link.
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct LinkPreview {
    pub url: String,
    pub title: String,
    pub description: String,
    pub image: String,
}

/// An attachment as the server returned it.
#[derive(Clone, Debug, Default)]
pub struct RemoteResource {
    pub remote_id: String,
    pub date: i64,
    pub filename: String,
    pub uri: String,
    pub mime_type: Option<String>,
}

/// A file in the server's own list of attachments.
#[derive(Clone, Debug)]
pub struct RemoteFile {
    pub resource: RemoteResource,
    pub size: Option<u64>,
    /// The memo it belongs to, when it has one.
    pub memo: Option<String>,
}

/// An access token the server made for the app. [id] is what revokes it later.
#[derive(Clone, Debug)]
pub struct IssuedToken {
    pub token: String,
    pub id: Option<String>,
}

/// What to change in a memo on the server; None leaves a field alone. `location: Some(None)` removes it.
#[derive(Clone, Debug, Default)]
pub struct MemoChange {
    pub content: Option<String>,
    pub resources: Option<Vec<String>>,
    pub visibility: Option<Visibility>,
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
    pub location: Option<Option<Location>>,
}
