// SPDX-License-Identifier: GPL-3.0-only
//! Memos 0.27 and newer (MemosV1.kt): api/v1 with resource names ("memos/abc"), and the same API on
//! "api/…" from Memos 26.10 on.

use std::collections::HashMap;
use std::sync::Mutex;

use base64::Engine;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::*;
use crate::i18n::t;
use crate::util::{parse_rfc3339, to_rfc3339, to_rfc3339_ms};

const PAGE_SIZE: usize = 200;
/// Comments, reactions and relations of one memo are read up to this many.
const MAX_LISTED: usize = 1000;
/// The reactions Memos offers when the server's own list can't be read.
pub const DEFAULT_REACTIONS: [&str; 8] = ["👍", "👎", "❤️", "🎉", "😄", "😕", "😢", "😡"];
const VERSIONED_ROOT: &str = "api/v1";
const UNVERSIONED_ROOT: &str = "api";

/// Where each server's API was found since the app started: true for "api/…", false for "api/v1/…".
static ROUTES: Mutex<Option<HashMap<String, bool>>> = Mutex::new(None);
/// One check for the API's root at a time.
static ROUTES_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn route(host: &str) -> Option<bool> {
    ROUTES.lock().unwrap().as_ref().and_then(|m| m.get(host).copied())
}
fn set_route(host: &str, unversioned: bool) {
    ROUTES.lock().unwrap().get_or_insert_with(HashMap::new).insert(host.to_string(), unversioned);
}
fn set_route_if_absent(host: &str, unversioned: bool) {
    ROUTES.lock().unwrap().get_or_insert_with(HashMap::new).entry(host.to_string()).or_insert(unversioned);
}

/// Forgets where [host]'s API was found, so it is looked up again (signing in to a server).
pub fn forget_routes(host: &str) {
    if let Some(m) = ROUTES.lock().unwrap().as_mut() {
        m.remove(host);
    }
}

/// Whether a Memos [version] has the API on "api/…" (26.10 and newer) instead of "api/v1/…".
pub fn unversioned_since(version: Option<&str>) -> Option<bool> {
    let v = version?.trim().trim_start_matches('v');
    let mut parts = v.split(['.', '-', '+']);
    let major: i64 = parts.next()?.parse().ok()?;
    let minor: i64 = parts.next()?.parse().ok()?;
    Some(major > 26 || (major == 26 && minor >= 10))
}

#[derive(Deserialize, Default, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct V1User {
    pub name: String,
    pub username: String,
    pub display_name: Option<String>,
    pub avatar_url: Option<String>,
    pub create_time: Option<String>,
    /// "ADMIN" (or "HOST" on older servers) for administrators.
    pub role: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct V1CurrentUser {
    user: Option<V1User>,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default, rename_all = "camelCase")]
struct V1Attachment {
    name: Option<String>,
    create_time: Option<String>,
    filename: Option<String>,
    external_link: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct V1Memo {
    name: String,
    state: Option<String>,
    creator: Option<String>,
    create_time: Option<String>,
    update_time: Option<String>,
    content: Option<String>,
    visibility: Option<String>,
    pinned: Option<bool>,
    attachments: Option<Vec<V1Attachment>>,
    location: Option<Location>,
    parent: Option<String>,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default, rename_all = "camelCase")]
struct V1Reaction {
    name: Option<String>,
    creator: Option<String>,
    reaction_type: Option<String>,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct V1RelationMemo {
    name: Option<String>,
    snippet: Option<String>,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default, rename_all = "camelCase")]
struct V1Relation {
    memo: Option<V1RelationMemo>,
    related_memo: Option<V1RelationMemo>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct V1ListMemos {
    memos: Vec<V1Memo>,
    next_page_token: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct V1ListReactions {
    reactions: Vec<V1Reaction>,
    next_page_token: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct V1ListRelations {
    relations: Vec<V1Relation>,
    next_page_token: Option<String>,
}

#[derive(Deserialize, Serialize, Default, Clone)]
#[serde(default)]
struct V1View {
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    title: Option<String>,
    filter: Option<String>,
}

/// Memos 0.31 calls them "memoViews", 0.27 to 0.30 "shortcuts".
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct V1ListViews {
    memo_views: Option<Vec<V1View>>,
    shortcuts: Option<Vec<V1View>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct V1Profile {
    pub version: String,
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.filter(|x| !x.is_empty())
}

pub struct MemosV1 {
    pub host: String,
    base: reqwest::Url,
    token: Option<String>,
    /// "users/1"; empty while signing in, before the user is known.
    user_name: String,
    hint_unversioned: Option<bool>,
    admin: tokio::sync::Mutex<Option<bool>>,
    reactions: Mutex<Option<Vec<String>>>,
    views_segment: Mutex<Option<&'static str>>,
    has_link_previews: Mutex<bool>,
}

fn id_of(name: &str) -> &str {
    let n = name.split('|').next().unwrap_or(name);
    n.rsplit('/').next().unwrap_or(n)
}
fn name_of(identifier: &str) -> &str {
    identifier.split('|').next().unwrap_or(identifier)
}

impl MemosV1 {
    pub fn new(host: &str, token: Option<String>, user_name: &str, version_hint: Option<String>) -> Self {
        let views = match version_hint.as_deref() {
            None => None,
            Some(v) if unversioned_since(Some(v)) == Some(true) => Some("views"),
            Some(v) => {
                let mut p = v.trim().trim_start_matches('v').split(['.', '-', '+']);
                match (p.next().and_then(|x| x.parse::<i64>().ok()), p.next().and_then(|x| x.parse::<i64>().ok())) {
                    (Some(major), Some(minor)) => Some(if major > 0 || minor >= 31 { "views" } else { "shortcuts" }),
                    _ => None,
                }
            }
        };
        MemosV1 {
            host: host.to_string(),
            base: reqwest::Url::parse(host).unwrap_or_else(|_| reqwest::Url::parse("https://invalid.invalid").unwrap()),
            token: token.filter(|t| !t.trim().is_empty()),
            user_name: user_name.to_string(),
            hint_unversioned: unversioned_since(version_hint.as_deref()),
            admin: tokio::sync::Mutex::new(None),
            reactions: Mutex::new(None),
            views_segment: Mutex::new(views),
            has_link_previews: Mutex::new(true),
        }
    }

    fn url(&self, path: &str) -> reqwest::Url {
        let mut u = self.base.clone();
        {
            let mut seg = u.path_segments_mut().expect("base URL");
            seg.pop_if_empty();
            for p in path.trim_matches('/').split('/') {
                if !p.is_empty() {
                    seg.push(p);
                }
            }
        }
        u
    }

    fn root(&self) -> &'static str {
        if route(&self.host) == Some(true) { UNVERSIONED_ROOT } else { VERSIONED_ROOT }
    }

    fn api(&self, path: &str) -> reqwest::Url {
        self.url(&format!("{}/{}", self.root(), path.trim_matches('/')))
    }

    fn req(&self, method: reqwest::Method, url: reqwest::Url) -> reqwest::RequestBuilder {
        let r = http().request(method, url).header("Accept", "application/json");
        match &self.token {
            Some(t) => r.bearer_auth(t),
            None => r,
        }
    }
    fn get(&self, url: reqwest::Url) -> reqwest::RequestBuilder {
        self.req(reqwest::Method::GET, url)
    }

    async fn probe_profile(&self, root: &str) -> Result<V1Profile> {
        let p: V1Profile = fetch_json(http().get(self.url(&format!("{root}/instance/profile"))).header("Accept", "application/json")).await?;
        if p.version.trim().is_empty() {
            return Err(ApiError::api(t("Unexpected answer from the server. Is this a Memos server?")));
        }
        Ok(p)
    }

    async fn determine_routes(&self, unversioned_first: bool) -> Result<()> {
        let (first, second) = if unversioned_first { (UNVERSIONED_ROOT, VERSIONED_ROOT) } else { (VERSIONED_ROOT, UNVERSIONED_ROOT) };
        match self.probe_profile(first).await {
            Ok(_) => {
                set_route(&self.host, unversioned_first);
                return Ok(());
            }
            Err(e) => {
                let s = e.status();
                if !(s == 404 || s == 410 || (s == 0 && matches!(e, ApiError::Api { .. }))) {
                    return Err(e);
                }
            }
        }
        self.probe_profile(second).await?;
        set_route(&self.host, !unversioned_first);
        Ok(())
    }

    async fn ensure_routes(&self, is_profile: bool) {
        if route(&self.host).is_some() || self.hint_unversioned == Some(false) || (self.hint_unversioned.is_none() && is_profile) {
            return;
        }
        let _g = ROUTES_LOCK.lock().await;
        if route(&self.host).is_some() {
            return;
        }
        let _ = self.determine_routes(self.hint_unversioned == Some(true)).await;
    }

    /// Runs a request after the API's root is settled, moving to the other root once when this one is gone.
    async fn routed<T, F, Fut>(&self, is_profile: bool, call: F) -> Result<T>
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        self.ensure_routes(is_profile).await;
        let was_unversioned = route(&self.host) == Some(true);
        match call().await {
            Ok(v) => return Ok(v),
            Err(e) => {
                let gone = e.status() == 410 && !was_unversioned;
                let missing = is_profile && (e.status() == 404 || e.status() == 410);
                if !gone && !missing {
                    return Err(e);
                }
                if (route(&self.host) == Some(true)) == was_unversioned {
                    let other = if was_unversioned { VERSIONED_ROOT } else { UNVERSIONED_ROOT };
                    if self.probe_profile(other).await.is_err() {
                        return Err(e);
                    }
                    set_route(&self.host, !was_unversioned);
                }
            }
        }
        call().await
    }

    fn file_url(&self, a: &V1Attachment) -> String {
        if let Some(l) = a.external_link.as_deref().filter(|l| is_web(l)) {
            return l.to_string();
        }
        let mut u = self.base.clone();
        {
            let mut seg = u.path_segments_mut().expect("base URL");
            seg.pop_if_empty();
            seg.push("file");
            for p in a.name.as_deref().unwrap_or("").split('/') {
                if !p.is_empty() {
                    seg.push(p);
                }
            }
            seg.push(a.filename.as_deref().unwrap_or(""));
        }
        u.to_string()
    }

    fn convert_attachment(&self, a: &V1Attachment) -> Option<RemoteResource> {
        Some(RemoteResource {
            remote_id: a.name.clone()?,
            date: a.create_time.as_deref().and_then(parse_rfc3339).unwrap_or_else(crate::util::now_ms),
            filename: a.filename.clone().unwrap_or_default(),
            uri: self.file_url(a),
            mime_type: a.kind.clone(),
        })
    }

    fn convert(&self, m: V1Memo) -> RemoteMemo {
        RemoteMemo {
            remote_id: m.name.clone(),
            content: m.content.unwrap_or_default(),
            date: m.create_time.as_deref().and_then(parse_rfc3339).unwrap_or_else(crate::util::now_ms),
            pinned: m.pinned.unwrap_or(false),
            visibility: Visibility::from_api(m.visibility.as_deref()),
            resources: m.attachments.unwrap_or_default().iter().filter_map(|a| self.convert_attachment(a)).collect(),
            archived: m.state.as_deref() == Some("ARCHIVED"),
            updated_at: m.update_time.as_deref().and_then(parse_rfc3339),
            location: m.location,
            creator: None,
            creator_id: m.creator,
            parent: non_empty(m.parent),
        }
    }

    fn convert_reaction(r: &V1Reaction) -> Option<RemoteReaction> {
        let kind = r.reaction_type.clone().filter(|x| !x.trim().is_empty())?;
        Some(RemoteReaction { name: r.name.clone().unwrap_or_default(), creator: r.creator.clone().unwrap_or_default(), kind })
    }

    fn convert_relation(r: &V1Relation) -> Option<RemoteRelation> {
        let memo = r.memo.as_ref()?.name.clone().filter(|x| !x.is_empty())?;
        let related = r.related_memo.as_ref()?.name.clone().filter(|x| !x.is_empty())?;
        Some(RemoteRelation {
            memo,
            memo_snippet: r.memo.as_ref().and_then(|m| m.snippet.clone()).unwrap_or_default(),
            related,
            related_snippet: r.related_memo.as_ref().and_then(|m| m.snippet.clone()).unwrap_or_default(),
            comment: r.kind.as_deref() == Some("COMMENT"),
        })
    }

    pub async fn profile(&self) -> Result<V1Profile> {
        let p: V1Profile = self.routed(true, || fetch_json(self.get(self.api("instance/profile")))).await?;
        if !p.version.trim().is_empty() {
            set_route_if_absent(&self.host, false);
        }
        Ok(p)
    }

    pub async fn server_version(&self) -> Result<String> {
        Ok(self.profile().await?.version.trim().to_string())
    }

    pub async fn me(&self) -> Result<V1User> {
        let r: V1CurrentUser = self.routed(false, || fetch_json(self.get(self.api("auth/me")))).await?;
        r.user.ok_or(ApiError::Api { message: t("Not signed in").into(), status: 401, generic: false })
    }

    pub async fn current_user(&self) -> Result<User> {
        let user = self.me().await?;
        #[derive(Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct General {
            memo_visibility: Option<String>,
        }
        #[derive(Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct Setting {
            general_setting: Option<General>,
        }
        let vis = self
            .routed(false, || fetch_json::<Setting>(self.get(self.api(&format!("users/{}/settings/GENERAL", id_of(&user.name))))))
            .await
            .ok()
            .and_then(|s| s.general_setting)
            .and_then(|g| g.memo_visibility);
        Ok(User {
            identifier: user.name.clone(),
            name: user.display_name.clone().filter(|d| !d.trim().is_empty()).unwrap_or(user.username.clone()),
            start_date: user.create_time.as_deref().and_then(parse_rfc3339).unwrap_or_else(crate::util::now_ms),
            default_visibility: Visibility::from_api(vis.as_deref()),
            avatar_url: user.avatar_url.clone(),
        })
    }

    async fn page(&self, page_size: usize, token: Option<&str>, state: Option<&str>, filter: Option<&str>) -> Result<V1ListMemos> {
        self.routed(false, || {
            let mut u = self.api("memos");
            {
                let mut q = u.query_pairs_mut();
                q.append_pair("pageSize", &page_size.to_string());
                if let Some(tk) = token.filter(|t| !t.is_empty()) {
                    q.append_pair("pageToken", tk);
                }
                if let Some(s) = state {
                    q.append_pair("state", s);
                }
                if let Some(f) = filter {
                    q.append_pair("filter", f);
                }
            }
            fetch_json(self.get(u))
        })
        .await
    }

    pub async fn list_all(&self, archived: bool) -> Result<Vec<RemoteMemo>> {
        let mut out = vec![];
        let mut token: Option<String> = None;
        let filter = format!("creator == \"{}\"", self.user_name);
        loop {
            let p = self.page(PAGE_SIZE, token.as_deref(), Some(if archived { "ARCHIVED" } else { "NORMAL" }), Some(&filter)).await?;
            out.extend(p.memos.into_iter().map(|m| self.convert(m)));
            token = non_empty(p.next_page_token);
            if token.is_none() {
                break;
            }
        }
        Ok(out)
    }

    async fn user(&self, name: &str) -> Option<V1User> {
        self.routed(false, || fetch_json::<V1User>(self.get(self.api(&format!("users/{}", id_of(name)))))).await.ok()
    }

    /// Names of the people who wrote [memos], looked up once each.
    async fn with_creators(&self, memos: Vec<V1Memo>) -> Vec<RemoteMemo> {
        let mut creators: Vec<String> = memos.iter().filter_map(|m| m.creator.clone()).collect();
        creators.sort();
        creators.dedup();
        let found = futures_util::future::join_all(creators.iter().map(|c| self.user(c))).await;
        let users: HashMap<String, V1User> = found.into_iter().flatten().map(|u| (u.name.clone(), u)).collect();
        memos
            .into_iter()
            .map(|m| {
                let creator = m.creator.as_ref().and_then(|c| users.get(c)).map(|u| User {
                    identifier: u.name.clone(),
                    name: u.display_name.clone().filter(|d| !d.trim().is_empty()).unwrap_or(u.username.clone()),
                    start_date: u.create_time.as_deref().and_then(parse_rfc3339).unwrap_or(0),
                    ..Default::default()
                });
                let mut r = self.convert(m);
                r.creator = creator;
                r
            })
            .collect()
    }

    pub async fn list_explore(&self, page_size: usize, token: Option<String>) -> Result<(Vec<RemoteMemo>, Option<String>)> {
        let p = self.page(page_size, token.as_deref(), None, Some("visibility in [\"PUBLIC\", \"PROTECTED\"]")).await?;
        let next = non_empty(p.next_page_token);
        Ok((self.with_creators(p.memos).await, next))
    }

    pub async fn create_memo(&self, content: &str, visibility: Visibility, resources: &[String], created_at: Option<i64>, location: Option<Location>) -> Result<RemoteMemo> {
        let mut body = json!({
            "content": content,
            "visibility": visibility.api(),
            "attachments": resources.iter().map(|r| json!({"name": name_of(r)})).collect::<Vec<_>>(),
        });
        if let Some(c) = created_at {
            body["createTime"] = json!(to_rfc3339(c));
        }
        if let Some(l) = location {
            body["location"] = serde_json::to_value(l).unwrap_or_default();
        }
        let m: V1Memo = self.routed(false, || fetch_json(self.req(reqwest::Method::POST, self.api("memos")).json(&body))).await?;
        Ok(self.convert(m))
    }

    pub async fn update_memo(&self, remote_id: &str, change: MemoChange) -> Result<RemoteMemo> {
        let mut body = serde_json::Map::new();
        let mut mask = vec![];
        if let Some(c) = &change.content {
            body.insert("content".into(), json!(c));
            mask.push("content");
        }
        if let Some(v) = change.visibility {
            body.insert("visibility".into(), json!(v.api()));
            mask.push("visibility");
        }
        if let Some(a) = change.archived {
            body.insert("state".into(), json!(if a { "ARCHIVED" } else { "NORMAL" }));
            mask.push("state");
        }
        if let Some(p) = change.pinned {
            body.insert("pinned".into(), json!(p));
            mask.push("pinned");
        }
        body.insert("updateTime".into(), json!(to_rfc3339_ms(crate::util::now_ms())));
        mask.push("update_time");
        if let Some(r) = &change.resources {
            body.insert("attachments".into(), json!(r.iter().map(|x| json!({"name": name_of(x)})).collect::<Vec<_>>()));
            mask.push("attachments");
        }
        if let Some(loc) = &change.location {
            if let Some(l) = loc {
                body.insert("location".into(), serde_json::to_value(l).unwrap_or_default());
            }
            mask.push("location");
        }
        let body = serde_json::Value::Object(body);
        let mask = mask.join(",");
        let m: V1Memo = self
            .routed(false, || {
                let mut u = self.api(&format!("memos/{}", id_of(remote_id)));
                u.query_pairs_mut().append_pair("updateMask", &mask);
                fetch_json(self.req(reqwest::Method::PATCH, u).json(&body))
            })
            .await?;
        Ok(self.convert(m))
    }

    pub async fn delete_memo(&self, remote_id: &str) -> Result<()> {
        self.routed(false, || fetch_text(self.req(reqwest::Method::DELETE, self.api(&format!("memos/{}", id_of(remote_id)))))).await?;
        Ok(())
    }

    /// The JSON body Memos expects for a new attachment, `{"filename", "type", "content": base64, "memo"}`,
    /// streamed straight from the file so large attachments never sit in memory as one string.
    pub async fn create_resource(&self, filename: &str, mime: Option<&str>, path: &std::path::Path, memo_remote_id: Option<&str>) -> Result<RemoteResource> {
        let prefix = format!("{{\"filename\":{},\"type\":{},\"content\":\"", json!(filename), json!(mime.unwrap_or("application/octet-stream")));
        let suffix = match memo_remote_id {
            Some(m) => format!("\",\"memo\":{}}}", json!(name_of(m))),
            None => "\"}".to_string(),
        };
        let len = tokio::fs::metadata(path).await.map(|m| m.len()).map_err(|e| ApiError::Other(e.to_string()))?;
        let total = prefix.len() as u64 + len.div_ceil(3) * 4 + suffix.len() as u64;
        let a: V1Attachment = self
            .routed(false, || {
                let path = path.to_path_buf();
                let (prefix, suffix) = (prefix.clone(), suffix.clone());
                let stream = async_stream(path, prefix, suffix);
                let body = reqwest::Body::wrap_stream(stream);
                fetch_json(self.req(reqwest::Method::POST, self.api("attachments")).header("Content-Type", "application/json; charset=utf-8").header("Content-Length", total).body(body))
            })
            .await?;
        self.convert_attachment(&a).ok_or_else(|| ApiError::api(t("The server sent an attachment without a name, so MemoCtrl can't show it.")))
    }

    pub async fn delete_resource(&self, remote_id: &str) -> Result<()> {
        self.routed(false, || fetch_text(self.req(reqwest::Method::DELETE, self.api(&format!("attachments/{}", id_of(remote_id)))))).await?;
        Ok(())
    }

    pub fn memo_url(&self, remote_id: &str) -> String {
        self.url(name_of(remote_id)).to_string()
    }

    pub async fn create_token_with_password(&self, username: &str, password: &str, description: &str) -> Result<IssuedToken> {
        #[derive(Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct SignIn {
            user: Option<V1User>,
            access_token: Option<String>,
        }
        let body = json!({"passwordCredentials": {"username": username, "password": password}});
        let s: SignIn = self.routed(false, || fetch_json(http().post(self.api("auth/signin")).header("Accept", "application/json").json(&body))).await?;
        let session = s.access_token.filter(|x| !x.trim().is_empty()).ok_or_else(|| ApiError::api(t("The server didn't sign you in.")))?;
        let user = s.user.ok_or_else(|| ApiError::api(t("The server didn't sign you in.")))?;
        #[derive(Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct Info {
            name: Option<String>,
        }
        #[derive(Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct Created {
            personal_access_token: Option<Info>,
            token: Option<String>,
        }
        let body = json!({"description": description, "expiresInDays": 0});
        let created: Result<Created> = self
            .routed(false, || {
                let u = self.url(&format!("{}/{}/personalAccessTokens", self.root(), user.name));
                fetch_json(http().post(u).bearer_auth(&session).header("Accept", "application/json").json(&body))
            })
            .await;
        // The short sign-in session isn't needed anymore: the app uses its own token from now on.
        let _ = self.routed(false, || fetch_text(http().post(self.api("auth/signout")).bearer_auth(&session).json(&json!({})))).await;
        let c = created?;
        let token = c.token.filter(|x| !x.trim().is_empty()).ok_or_else(|| ApiError::api(t("The server didn't make an access token.")))?;
        Ok(IssuedToken { token, id: c.personal_access_token.and_then(|i| i.name) })
    }

    pub async fn revoke_token(&self, token_id: &str) -> Result<()> {
        self.routed(false, || fetch_text(self.req(reqwest::Method::DELETE, self.url(&format!("{}/{}", self.root(), token_id))))).await?;
        Ok(())
    }

    // ---------- Comments, reactions, links between memos, saved views, link previews, live updates ----------

    pub async fn is_admin(&self) -> bool {
        let mut g = self.admin.lock().await;
        if let Some(a) = *g {
            return a;
        }
        match self.me().await {
            Ok(u) => {
                let r = u.role.unwrap_or_default();
                let a = r == "ADMIN" || r == "HOST";
                *g = Some(a);
                a
            }
            Err(_) => false,
        }
    }

    pub async fn reaction_choices(&self) -> Vec<String> {
        if let Some(r) = self.reactions.lock().unwrap().clone() {
            return r;
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Related {
            reactions: Option<Vec<String>>,
        }
        #[derive(Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct Setting {
            memo_related_setting: Option<Related>,
        }
        let from_server: Vec<String> = self
            .routed(false, || fetch_json::<Setting>(self.get(self.api("instance/settings/MEMO_RELATED"))))
            .await
            .ok()
            .and_then(|s| s.memo_related_setting)
            .and_then(|r| r.reactions)
            .unwrap_or_default()
            .into_iter()
            .filter(|r| !r.trim().is_empty())
            .collect();
        if from_server.is_empty() {
            return DEFAULT_REACTIONS.iter().map(|s| s.to_string()).collect();
        }
        *self.reactions.lock().unwrap() = Some(from_server.clone());
        from_server
    }

    pub async fn get_memo(&self, remote_id: &str) -> Result<RemoteMemo> {
        let m: V1Memo = self.routed(false, || fetch_json(self.get(self.api(&format!("memos/{}", id_of(remote_id)))))).await?;
        Ok(self.with_creators(vec![m]).await.remove(0))
    }

    pub async fn list_comments(&self, id: &str) -> Result<Vec<RemoteMemo>> {
        let mut out = vec![];
        let mut token: Option<String> = None;
        loop {
            let p: V1ListMemos = self
                .routed(false, || {
                    let mut u = self.api(&format!("memos/{}/comments", id_of(id)));
                    {
                        let mut q = u.query_pairs_mut();
                        q.append_pair("pageSize", "100");
                        if let Some(tk) = &token {
                            q.append_pair("pageToken", tk);
                        }
                    }
                    fetch_json(self.get(u))
                })
                .await?;
            out.extend(p.memos);
            token = non_empty(p.next_page_token);
            if token.is_none() || out.len() >= MAX_LISTED {
                break;
            }
        }
        let mut list = self.with_creators(out).await;
        list.sort_by_key(|m| m.date);
        Ok(list)
    }

    pub async fn create_comment(&self, id: &str, content: &str, visibility: Visibility) -> Result<RemoteMemo> {
        let body = json!({"content": content, "visibility": visibility.api()});
        let m: V1Memo = self.routed(false, || fetch_json(self.req(reqwest::Method::POST, self.api(&format!("memos/{}/comments", id_of(id)))).json(&body))).await?;
        Ok(self.with_creators(vec![m]).await.remove(0))
    }

    pub async fn list_reactions(&self, id: &str) -> Result<Vec<RemoteReaction>> {
        let mut out = vec![];
        let mut token: Option<String> = None;
        loop {
            let p: V1ListReactions = self
                .routed(false, || {
                    let mut u = self.api(&format!("memos/{}/reactions", id_of(id)));
                    {
                        let mut q = u.query_pairs_mut();
                        q.append_pair("pageSize", "200");
                        if let Some(tk) = &token {
                            q.append_pair("pageToken", tk);
                        }
                    }
                    fetch_json(self.get(u))
                })
                .await?;
            out.extend(p.reactions.iter().filter_map(Self::convert_reaction));
            token = non_empty(p.next_page_token);
            if token.is_none() || out.len() >= MAX_LISTED {
                break;
            }
        }
        Ok(out)
    }

    pub async fn add_reaction(&self, id: &str, kind: &str) -> Result<RemoteReaction> {
        let body = json!({"reaction": {"contentId": format!("memos/{}", id_of(id)), "reactionType": kind}});
        let r: V1Reaction = self.routed(false, || fetch_json(self.req(reqwest::Method::POST, self.api(&format!("memos/{}/reactions", id_of(id)))).json(&body))).await?;
        Ok(Self::convert_reaction(&r).unwrap_or(RemoteReaction { name: r.name.clone().unwrap_or_default(), creator: self.user_name.clone(), kind: kind.to_string() }))
    }

    pub async fn delete_reaction(&self, name: &str) -> Result<()> {
        // "memos/abc/reactions/12": only a name of that shape is ever put in the address.
        let p: Vec<&str> = name.split('/').collect();
        if p.len() != 4 || p[0] != "memos" || p[2] != "reactions" || p.iter().any(|x| x.trim().is_empty()) {
            return Err(ApiError::api(t("Unexpected answer from the server. Is this a Memos server?")));
        }
        self.routed(false, || fetch_text(self.req(reqwest::Method::DELETE, self.api(&format!("memos/{}/reactions/{}", p[1], p[3]))))).await?;
        Ok(())
    }

    pub async fn list_relations(&self, id: &str) -> Result<Vec<RemoteRelation>> {
        let mut out = vec![];
        let mut token: Option<String> = None;
        loop {
            let p: V1ListRelations = self
                .routed(false, || {
                    let mut u = self.api(&format!("memos/{}/relations", id_of(id)));
                    {
                        let mut q = u.query_pairs_mut();
                        q.append_pair("pageSize", "200");
                        if let Some(tk) = &token {
                            q.append_pair("pageToken", tk);
                        }
                    }
                    fetch_json(self.get(u))
                })
                .await?;
            out.extend(p.relations.iter().filter_map(Self::convert_relation));
            token = non_empty(p.next_page_token);
            if token.is_none() || out.len() >= MAX_LISTED {
                break;
            }
        }
        Ok(out)
    }

    pub async fn set_references(&self, id: &str, related: &[String]) -> Result<()> {
        let me = format!("memos/{}", id_of(id));
        let body = json!({"relations": related.iter().map(|r| json!({"memo": {"name": me}, "relatedMemo": {"name": format!("memos/{}", id_of(r))}, "type": "REFERENCE"})).collect::<Vec<_>>()});
        self.routed(false, || fetch_text(self.req(reqwest::Method::PATCH, self.api(&format!("memos/{}/relations", id_of(id)))).json(&body))).await?;
        Ok(())
    }

    fn user_path(&self) -> String {
        format!("users/{}", id_of(&self.user_name))
    }

    /// "views" on Memos 0.31 and newer, "shortcuts" on 0.27 to 0.30; tried in that order when unknown.
    async fn with_views<T, F, Fut>(&self, call: F) -> Result<T>
    where
        F: Fn(&'static str) -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        let known = *self.views_segment.lock().unwrap();
        if let Some(s) = known {
            return call(s).await;
        }
        match call("views").await {
            Ok(v) => {
                *self.views_segment.lock().unwrap() = Some("views");
                Ok(v)
            }
            Err(e) if matches!(e.status(), 404 | 405 | 501) => {
                let v = call("shortcuts").await?;
                *self.views_segment.lock().unwrap() = Some("shortcuts");
                Ok(v)
            }
            Err(e) => Err(e),
        }
    }

    fn convert_view(v: V1View) -> Option<SavedView> {
        let name = v.name.filter(|n| !n.trim().is_empty())?;
        Some(SavedView { name, title: v.title.unwrap_or_default(), filter: v.filter.unwrap_or_default() })
    }

    fn view_address(name: &str) -> Result<(String, String)> {
        let p: Vec<&str> = name.split('/').collect();
        if p.len() != 4 || p[0] != "users" || (p[2] != "views" && p[2] != "shortcuts") || p.iter().any(|x| x.trim().is_empty()) {
            return Err(ApiError::api(t("Unexpected answer from the server. Is this a Memos server?")));
        }
        Ok((format!("users/{}/{}", p[1], p[2]), p[3].to_string()))
    }

    pub async fn list_views(&self) -> Result<Vec<SavedView>> {
        self.with_views(|seg| async move {
            let l: V1ListViews = self.routed(false, || fetch_json(self.get(self.api(&format!("{}/{seg}", self.user_path()))))).await?;
            Ok(l.memo_views.or(l.shortcuts).unwrap_or_default().into_iter().filter_map(Self::convert_view).collect())
        })
        .await
    }

    pub async fn create_view(&self, title: &str, filter: &str) -> Result<SavedView> {
        let body = json!({"title": title, "filter": filter});
        self.with_views(|seg| {
            let body = body.clone();
            async move {
                let v: V1View = self.routed(false, || fetch_json(self.req(reqwest::Method::POST, self.api(&format!("{}/{seg}", self.user_path()))).json(&body))).await?;
                Self::convert_view(v).ok_or_else(|| ApiError::api(t("Unexpected answer from the server. Is this a Memos server?")))
            }
        })
        .await
    }

    pub async fn update_view(&self, name: &str, title: &str, filter: &str) -> Result<SavedView> {
        let (path, id) = Self::view_address(name)?;
        let body = json!({"name": name, "title": title, "filter": filter});
        let v: V1View = self
            .routed(false, || {
                let mut u = self.api(&format!("{path}/{id}"));
                u.query_pairs_mut().append_pair("updateMask", "title,filter");
                fetch_json(self.req(reqwest::Method::PATCH, u).json(&body))
            })
            .await?;
        Ok(Self::convert_view(v).unwrap_or(SavedView { name: name.into(), title: title.into(), filter: filter.into() }))
    }

    pub async fn delete_view(&self, name: &str) -> Result<()> {
        let (path, id) = Self::view_address(name)?;
        self.routed(false, || fetch_text(self.req(reqwest::Method::DELETE, self.api(&format!("{path}/{id}"))))).await?;
        Ok(())
    }

    pub async fn list_memos_by_filter(&self, filter: &str, page_size: usize, token: Option<String>) -> Result<(Vec<RemoteMemo>, Option<String>)> {
        let own = format!("creator == \"{}\"", self.user_name);
        let f = if filter.trim().is_empty() { own } else { format!("{own} && ({filter})") };
        let p = self.page(page_size, token.as_deref(), Some("NORMAL"), Some(&f)).await?;
        let next = non_empty(p.next_page_token);
        Ok((p.memos.into_iter().map(|m| self.convert(m)).collect(), next))
    }

    /// None when the server has nothing to show; Err when it couldn't be asked (offline).
    pub async fn link_preview(&self, url: &str) -> Result<Option<LinkPreview>> {
        if !*self.has_link_previews.lock().unwrap() {
            return Ok(None);
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Meta {
            title: Option<String>,
            description: Option<String>,
            image: Option<String>,
        }
        let r: Result<Meta> = self
            .routed(false, || {
                let mut u = self.api("memos/-/linkMetadata");
                u.query_pairs_mut().append_pair("url", url);
                fetch_json(self.get(u))
            })
            .await;
        let m = match r {
            Ok(m) => m,
            Err(e @ ApiError::Api { .. }) => {
                if matches!(e.status(), 404 | 405 | 501) {
                    *self.has_link_previews.lock().unwrap() = false;
                }
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        let title = m.title.unwrap_or_default().trim().to_string();
        let description = m.description.unwrap_or_default().trim().to_string();
        if title.is_empty() && description.is_empty() {
            return Ok(None);
        }
        Ok(Some(LinkPreview { url: url.into(), title, description, image: m.image.unwrap_or_default().trim().to_string() }))
    }

    pub async fn watch_changes(&self, on_connected: impl Fn() + Send, on_change: impl Fn() + Send) -> Result<()> {
        self.ensure_routes(false).await;
        let req = self.get(self.api("sse")).header("Accept", "text/event-stream").build().map_err(from_reqwest)?;
        check_cleartext(req.url())?;
        // A client without the read timeout: the stream stays open and silent between events.
        let resp = http().execute(req).await.map_err(from_reqwest)?;
        if !resp.status().is_success() {
            let s = resp.status().as_u16();
            return Err(ApiError::Api { message: crate::i18n::f("Server answered {code}{reason}", &[("code", &s), ("reason", &"")]), status: s, generic: true });
        }
        let ct = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        if !ct.starts_with("text/event-stream") {
            return Err(ApiError::api(t("This needs Memos 0.27 or newer on your server.")));
        }
        on_connected();
        let mut stream = resp.bytes_stream();
        let mut buf: Vec<u8> = vec![];
        loop {
            // The server pings every 30 seconds; 90 seconds of silence means the connection is gone.
            let next = tokio::time::timeout(std::time::Duration::from_secs(90), stream.next()).await;
            let chunk = match next {
                Err(_) => return Err(ApiError::Timeout),
                Ok(None) => return Ok(()),
                Ok(Some(Err(e))) => return Err(from_reqwest(e)),
                Ok(Some(Ok(c))) => c,
            };
            buf.extend_from_slice(&chunk);
            while let Some(i) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=i).collect();
                if line.starts_with(b"data:") {
                    on_change();
                }
            }
        }
    }

}

/// The attachment body: [prefix], the file as base64 in pieces, [suffix].
fn async_stream(path: std::path::PathBuf, prefix: String, suffix: String) -> impl futures_util::Stream<Item = std::io::Result<Vec<u8>>> + Send + 'static {
    use tokio::io::AsyncReadExt;
    enum St {
        Start(std::path::PathBuf),
        Reading(tokio::fs::File),
        End,
        Done,
    }
    futures_util::stream::unfold((St::Start(path), prefix, suffix), |(st, prefix, suffix)| async move {
        match st {
            St::Start(p) => match tokio::fs::File::open(&p).await {
                Ok(f) => Some((Ok(prefix.clone().into_bytes()), (St::Reading(f), prefix, suffix))),
                Err(e) => Some((Err(e), (St::Done, prefix, suffix))),
            },
            St::Reading(mut f) => {
                // A multiple of 3, so the pieces join into one base64 text.
                let mut buf = vec![0u8; 3 * 16 * 1024];
                let mut n = 0;
                while n < buf.len() {
                    match f.read(&mut buf[n..]).await {
                        Ok(0) => break,
                        Ok(k) => n += k,
                        Err(e) => return Some((Err(e), (St::Done, prefix, suffix))),
                    }
                }
                if n == 0 {
                    return Some((Ok(suffix.clone().into_bytes()), (St::End, prefix, suffix)));
                }
                let enc = base64::engine::general_purpose::STANDARD.encode(&buf[..n]).into_bytes();
                let next = if n < buf.len() { St::End } else { St::Reading(f) };
                let out = if n < buf.len() {
                    let mut v = enc;
                    v.extend_from_slice(suffix.as_bytes());
                    v
                } else {
                    enc
                };
                Some((Ok(out), (next, prefix, suffix)))
            }
            St::End | St::Done => None,
        }
    })
}
