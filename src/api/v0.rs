// SPDX-License-Identifier: GPL-3.0-only
//! Memos 0.21 (MemosV0.kt): the older api/v1 with numeric ids.

use serde::Deserialize;
use serde_json::json;

use super::*;
use crate::i18n::t;

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct V0Setting {
    key: String,
    value: String,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct V0User {
    pub id: i64,
    pub created_ts: i64,
    pub username: Option<String>,
    pub nickname: Option<String>,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    user_setting_list: Option<Vec<V0Setting>>,
}

impl V0User {
    pub fn default_visibility(&self) -> Visibility {
        let raw = self.user_setting_list.as_ref().and_then(|l| l.iter().find(|s| s.key == "memo-visibility")).map(|s| s.value.trim_matches('"').to_string());
        match raw.as_deref() {
            Some("PUBLIC") => Visibility::Public,
            Some("PROTECTED") => Visibility::Protected,
            _ => Visibility::Private,
        }
    }
}

#[derive(Deserialize, Default, Clone)]
#[serde(default, rename_all = "camelCase")]
struct V0Resource {
    id: i64,
    created_ts: i64,
    filename: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    external_link: Option<String>,
    public_id: Option<String>,
    name: Option<String>,
    uid: Option<String>,
    size: Option<u64>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct V0Memo {
    id: i64,
    created_ts: i64,
    updated_ts: i64,
    creator_id: i64,
    creator_name: Option<String>,
    content: String,
    pinned: bool,
    row_status: Option<String>,
    visibility: Option<String>,
    resource_list: Option<Vec<V0Resource>>,
}

#[derive(Clone)]
pub struct MemosV0 {
    pub host: String,
    base: reqwest::Url,
    token: Option<String>,
}

impl MemosV0 {
    pub fn new(host: &str, token: Option<String>) -> Self {
        MemosV0 { host: host.into(), base: reqwest::Url::parse(host).unwrap_or_else(|_| reqwest::Url::parse("https://invalid.invalid").unwrap()), token: token.filter(|t| !t.trim().is_empty()) }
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

    fn req(&self, method: reqwest::Method, url: reqwest::Url) -> reqwest::RequestBuilder {
        let r = http().request(method, url).header("Accept", "application/json");
        match &self.token {
            Some(t) => r.bearer_auth(t),
            None => r,
        }
    }

    fn file_url(&self, r: &V0Resource) -> String {
        if let Some(l) = r.external_link.as_deref().filter(|l| is_web(l)) {
            return l.to_string();
        }
        let tail = if let Some(u) = r.uid.as_deref().filter(|x| !x.is_empty()) {
            vec![u.to_string()]
        } else if let Some(n) = r.name.as_deref().filter(|x| !x.is_empty()) {
            vec![n.to_string()]
        } else if let Some(p) = r.public_id.as_deref().filter(|x| !x.is_empty()) {
            vec![r.id.to_string(), p.to_string()]
        } else {
            vec![r.id.to_string(), r.filename.clone()]
        };
        let mut u = self.base.clone();
        {
            let mut seg = u.path_segments_mut().expect("base URL");
            seg.pop_if_empty();
            seg.push("o");
            seg.push("r");
            for p in tail {
                seg.push(&p);
            }
        }
        u.to_string()
    }

    fn convert_resource(&self, r: &V0Resource) -> RemoteResource {
        RemoteResource { remote_id: r.id.to_string(), date: r.created_ts * 1000, filename: r.filename.clone(), uri: self.file_url(r), mime_type: r.kind.clone() }
    }

    fn convert(&self, m: V0Memo) -> RemoteMemo {
        RemoteMemo {
            remote_id: m.id.to_string(),
            content: m.content,
            date: m.created_ts * 1000,
            pinned: m.pinned,
            visibility: Visibility::from_api(m.visibility.as_deref()),
            resources: m.resource_list.unwrap_or_default().iter().map(|r| self.convert_resource(r)).collect(),
            archived: m.row_status.as_deref() == Some("ARCHIVED"),
            updated_at: Some(m.updated_ts * 1000),
            location: None,
            creator: m.creator_name.map(|n| User { identifier: m.creator_id.to_string(), name: n, ..Default::default() }),
            creator_id: (m.creator_id > 0).then(|| m.creator_id.to_string()),
            parent: None,
        }
    }

    pub async fn server_version(&self) -> Result<String> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Profile {
            version: String,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Status {
            profile: Option<Profile>,
        }
        let s: Status = fetch_json(self.req(reqwest::Method::GET, self.url("api/v1/status"))).await?;
        Ok(s.profile.map(|p| p.version).unwrap_or_default().trim().to_string())
    }

    pub async fn me(&self) -> Result<V0User> {
        fetch_json(self.req(reqwest::Method::GET, self.url("api/v1/user/me"))).await
    }

    pub async fn current_user(&self) -> Result<User> {
        let u = self.me().await?;
        let name = [u.nickname.clone(), u.name.clone()].into_iter().flatten().find(|x| !x.trim().is_empty()).unwrap_or(u.username.clone().unwrap_or_default());
        Ok(User { identifier: u.id.to_string(), name, start_date: u.created_ts * 1000, default_visibility: u.default_visibility(), avatar_url: u.avatar_url.clone() })
    }

    pub async fn list(&self, archived: bool) -> Result<Vec<RemoteMemo>> {
        let mut u = self.url("api/v1/memo");
        u.query_pairs_mut().append_pair("rowStatus", if archived { "ARCHIVED" } else { "NORMAL" });
        let list: Vec<V0Memo> = fetch_json(self.req(reqwest::Method::GET, u)).await?;
        Ok(list.into_iter().map(|m| self.convert(m)).collect())
    }

    pub async fn list_explore(&self, page_size: usize, token: Option<String>) -> Result<(Vec<RemoteMemo>, Option<String>)> {
        let offset: usize = token.and_then(|t| t.parse().ok()).unwrap_or(0);
        let mut u = self.url("api/v1/memo/all");
        u.query_pairs_mut().append_pair("limit", &page_size.to_string()).append_pair("offset", &offset.to_string());
        let list: Vec<V0Memo> = fetch_json(self.req(reqwest::Method::GET, u)).await?;
        let memos: Vec<RemoteMemo> = list.into_iter().map(|m| self.convert(m)).collect();
        let next = (memos.len() >= page_size).then(|| (offset + page_size).to_string());
        Ok((memos, next))
    }

    pub async fn create_memo(&self, content: &str, visibility: Visibility, resources: &[String], created_at: Option<i64>) -> Result<RemoteMemo> {
        let mut body = json!({
            "content": content,
            "visibility": visibility.api(),
            "resourceIdList": resources.iter().filter_map(|r| r.parse::<i64>().ok()).collect::<Vec<_>>(),
        });
        if let Some(c) = created_at {
            body["createdTs"] = json!(c / 1000);
        }
        let m: V0Memo = fetch_json(self.req(reqwest::Method::POST, self.url("api/v1/memo")).json(&body)).await?;
        Ok(self.convert(m))
    }

    pub async fn update_memo(&self, remote_id: &str, change: MemoChange) -> Result<RemoteMemo> {
        let id: i64 = remote_id.parse().map_err(|_| ApiError::api(t("Unknown memo")))?;
        let mut result = None;
        if let Some(p) = change.pinned {
            let m: V0Memo = fetch_json(self.req(reqwest::Method::POST, self.url(&format!("api/v1/memo/{id}/organizer"))).json(&json!({"pinned": p}))).await?;
            result = Some(self.convert(m));
        }
        if change.content.is_some() || change.visibility.is_some() || change.resources.is_some() || change.archived.is_some() {
            let mut body = serde_json::Map::new();
            body.insert("id".into(), json!(id));
            if let Some(c) = &change.content {
                body.insert("content".into(), json!(c));
            }
            if let Some(v) = change.visibility {
                body.insert("visibility".into(), json!(v.api()));
            }
            if let Some(r) = &change.resources {
                body.insert("resourceIdList".into(), json!(r.iter().filter_map(|x| x.parse::<i64>().ok()).collect::<Vec<_>>()));
            }
            if let Some(a) = change.archived {
                body.insert("rowStatus".into(), json!(if a { "ARCHIVED" } else { "NORMAL" }));
            }
            let m: V0Memo = fetch_json(self.req(reqwest::Method::PATCH, self.url(&format!("api/v1/memo/{id}"))).json(&serde_json::Value::Object(body))).await?;
            result = Some(self.convert(m));
        }
        result.ok_or_else(|| ApiError::api(t("Nothing to change")))
    }

    pub async fn delete_memo(&self, remote_id: &str) -> Result<()> {
        fetch_text(self.req(reqwest::Method::DELETE, self.url(&format!("api/v1/memo/{remote_id}")))).await?;
        Ok(())
    }

    /// A multipart upload, streamed from the file.
    pub async fn create_resource(&self, filename: &str, mime: Option<&str>, path: &std::path::Path) -> Result<RemoteResource> {
        let boundary = format!("memoctrl{}", crate::util::uuid().replace('-', ""));
        let safe = filename.replace(['"', '\r', '\n'], "_");
        let head = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{safe}\"\r\nContent-Type: {}\r\n\r\n", mime.unwrap_or("application/octet-stream"));
        let tail = format!("\r\n--{boundary}--\r\n");
        let len = tokio::fs::metadata(path).await.map(|m| m.len()).map_err(|e| ApiError::Other(e.to_string()))?;
        let file = tokio::fs::File::open(path).await.map_err(|e| ApiError::Other(e.to_string()))?;
        let file_stream = tokio_util_stream(file);
        let stream = futures_util::stream::iter(vec![Ok::<Vec<u8>, std::io::Error>(head.clone().into_bytes())]).chain(file_stream).chain(futures_util::stream::iter(vec![Ok(tail.clone().into_bytes())]));
        let total = head.len() as u64 + len + tail.len() as u64;
        let r: V0Resource = fetch_json(
            self.req(reqwest::Method::POST, self.url("api/v1/resource/blob"))
                .header("Content-Type", format!("multipart/form-data; boundary={boundary}"))
                .header("Content-Length", total)
                .body(reqwest::Body::wrap_stream(stream)),
        )
        .await?;
        Ok(self.convert_resource(&r))
    }

    /// Every attachment on the server. Memos 0.21 doesn't say which memo one belongs to: the memos do.
    pub async fn list_files(&self) -> Result<Vec<RemoteFile>> {
        let list: Vec<V0Resource> = fetch_json(self.req(reqwest::Method::GET, self.url("api/v1/resource"))).await?;
        let mut memos = self.list(false).await?;
        memos.extend(self.list(true).await?);
        Ok(list
            .iter()
            .map(|r| {
                let resource = self.convert_resource(r);
                let memo = memos.iter().find(|m| m.resources.iter().any(|x| x.remote_id == resource.remote_id)).map(|m| m.remote_id.clone());
                RemoteFile { resource, size: r.size, memo }
            })
            .collect())
    }

    pub async fn delete_resource(&self, remote_id: &str) -> Result<()> {
        fetch_text(self.req(reqwest::Method::DELETE, self.url(&format!("api/v1/resource/{remote_id}")))).await?;
        Ok(())
    }

    pub fn memo_url(&self, remote_id: &str) -> String {
        self.url(&format!("m/{remote_id}")).to_string()
    }

    pub async fn create_token_with_password(&self, username: &str, password: &str, description: &str) -> Result<IssuedToken> {
        // Memos 0.21 answers a password sign-in with a session cookie.
        let (body, headers) = fetch_with_headers(http().post(self.url("api/v1/auth/signin")).header("Accept", "application/json").json(&json!({"username": username, "password": password, "remember": false}))).await?;
        let session = headers
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find_map(|c| {
                let first = c.split(';').next()?;
                let (n, v) = first.split_once('=')?;
                (n.trim() == "memos.access-token" && !v.trim().is_empty()).then(|| v.trim().to_string())
            })
            .ok_or_else(|| ApiError::api(t("The server didn't sign you in.")))?;
        let user: V0User = serde_json::from_str(&body).map_err(|_| ApiError::api(t("Unexpected answer from the server. Is this a Memos server?")))?;
        #[derive(Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct Tok {
            access_token: String,
        }
        #[derive(Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct Created {
            access_token: Option<Tok>,
        }
        let c: Created = fetch_json(http().post(self.url(&format!("api/v2/users/{}/access_tokens", user.id))).bearer_auth(&session).header("Accept", "application/json").json(&json!({"description": description}))).await?;
        let token = c.access_token.map(|a| a.access_token).filter(|x| !x.trim().is_empty()).ok_or_else(|| ApiError::api(t("The server didn't make an access token.")))?;
        Ok(IssuedToken { token, id: Some(format!("users/{}", user.id)) })
    }

    /// Memos 0.21 has a tag service that rewrites every memo of the user with one request.
    pub async fn rename_tag(&self, old: &str, new: &str) -> Result<bool> {
        let user = self.me().await?;
        let mut u = self.url("api/v2/tags:rename");
        u.query_pairs_mut().append_pair("user", &format!("users/{}", user.id)).append_pair("oldName", old).append_pair("newName", new);
        fetch_text(self.req(reqwest::Method::PATCH, u).json(&json!({}))).await?;
        Ok(true)
    }

    pub async fn delete_tag(&self, tag: &str) -> Result<()> {
        fetch_text(self.req(reqwest::Method::POST, self.url("api/v1/tag/delete")).json(&json!({"name": tag}))).await?;
        Ok(())
    }

    pub async fn revoke_token(&self, token_id: &str) -> Result<()> {
        let Some(token) = self.token.clone() else { return Ok(()) };
        fetch_text(self.req(reqwest::Method::DELETE, self.url(&format!("api/v2/{token_id}/access_tokens/{token}")))).await?;
        Ok(())
    }
}

use futures_util::StreamExt;

/// A file as a stream of pieces.
fn tokio_util_stream(file: tokio::fs::File) -> impl futures_util::Stream<Item = std::io::Result<Vec<u8>>> + Send + 'static {
    use tokio::io::AsyncReadExt;
    futures_util::stream::unfold(Some(file), |f| async move {
        let mut f = f?;
        let mut buf = vec![0u8; 64 * 1024];
        match f.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok(buf), Some(f)))
            }
            Err(e) => Some((Err(e), None)),
        }
    })
}
