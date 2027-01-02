// SPDX-License-Identifier: GPL-3.0-only
//! Talking to Memos servers (MemosRemote.kt, Http.kt, CleartextPolicy.kt, RedirectGuard.kt): the
//! models, the errors, the HTTP client with its safety rules, and one client per API generation.

pub mod models;
pub mod v0;
pub mod v1;

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, RwLock};

use serde::de::DeserializeOwned;

use crate::i18n::{f, t};
pub use models::*;

// ---------- Errors ----------

#[derive(Clone, Debug)]
pub enum ApiError {
    /// A real answer from the server that isn't a success: a wrong token, a missing memo, a rejected change.
    Api { message: String, status: u16, generic: bool },
    /// The saved access token no longer works. The user has to sign in again.
    TokenInvalid,
    UnknownHost,
    Refused,
    Timeout,
    Tls(String),
    Network(String),
    /// Anything else, with its message.
    Other(String),
}

/// A new id in the form Memos takes: letters and digits, at most 32.
pub fn new_id() -> String {
    crate::util::uuid().replace('-', "")
}

/// What was looked up by id: "not found" is an answer too, when it is Memos' own (not a page of a proxy).
fn found<T>(r: Result<T>) -> Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(ApiError::Api { status: 404, generic: false, .. }) => Ok(None),
        Err(e) => Err(e),
    }
}

impl ApiError {
    /// The server certainly didn't do what was asked: it refused, or never got the request. Any other
    /// error (no answer, a broken connection, a proxy's 502) leaves that open.
    pub fn surely_not_done(&self) -> bool {
        match self {
            ApiError::Api { status, .. } => (400..500).contains(status) && *status != 408,
            ApiError::TokenInvalid | ApiError::UnknownHost | ApiError::Refused => true,
            _ => false,
        }
    }
    pub fn api(message: impl Into<String>) -> Self {
        ApiError::Api { message: message.into(), status: 0, generic: false }
    }
    pub fn status(&self) -> u16 {
        match self {
            ApiError::Api { status, .. } => *status,
            _ => 0,
        }
    }
    /// The server's own answer to a memo naming a file it doesn't have: "not found" from Memos 0.27 on, an
    /// internal error on 0.25 and 0.26. Others look the same, so the files are asked for one by one.
    pub fn may_name_a_gone_file(&self) -> bool {
        matches!(self, ApiError::Api { status: 400 | 404 | 500, generic: false, .. })
    }
    pub fn is_unauthorized(&self) -> bool {
        matches!(self.status(), 401 | 403)
    }
    /// The text shown to the user (friendlyMessage in Loaders.kt).
    pub fn message(&self) -> String {
        match self {
            ApiError::Api { message, .. } => if message.is_empty() { t("Server error").into() } else { message.clone() },
            ApiError::TokenInvalid => t("Your access token no longer works. Create a new one in Memos (Settings > Access tokens) and sign in again.").into(),
            ApiError::UnknownHost => t("Can't reach the server - check the address and your connection").into(),
            ApiError::Refused => t("Connection refused - is the server running?").into(),
            ApiError::Timeout => t("The server took too long to respond").into(),
            ApiError::Tls(d) => f("Secure connection failed: {detail}", &[("detail", &if d.is_empty() { t("certificate problem").to_string() } else { d.clone() })]),
            ApiError::Network(m) => if m.is_empty() { t("Network error").into() } else { m.clone() },
            ApiError::Other(m) => if m.is_empty() { t("Something went wrong").into() } else { m.clone() },
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, fm: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(fm, "{}", self.message())
    }
}

pub type Result<T> = std::result::Result<T, ApiError>;

fn chain_text(e: &(dyn std::error::Error + 'static)) -> String {
    let mut out = e.to_string();
    let mut cur = e.source();
    while let Some(s) = cur {
        out.push_str(": ");
        out.push_str(&s.to_string());
        cur = s.source();
    }
    out
}

/// What a failed request means, from reqwest's error and everything it wraps.
pub fn from_reqwest(e: reqwest::Error) -> ApiError {
    let text = chain_text(&e);
    if e.is_redirect() {
        // The redirect policy's own message (a blocked HTTP hop or another server).
        let msg = text.split(": ").find(|p| p.starts_with(REFUSED_MARK)).map(|p| p.trim_start_matches(REFUSED_MARK).to_string());
        return ApiError::Network(msg.unwrap_or(text));
    }
    if e.is_timeout() {
        return ApiError::Timeout;
    }
    let lower = text.to_lowercase();
    if is_tls_text(&lower) {
        let detail = text.rsplit(": ").next().unwrap_or("").to_string();
        return ApiError::Tls(detail);
    }
    if lower.contains("dns error") || lower.contains("failed to lookup") || lower.contains("name or service not known") || lower.contains("no address associated") {
        return ApiError::UnknownHost;
    }
    if lower.contains("connection refused") {
        return ApiError::Refused;
    }
    if e.is_connect() {
        return ApiError::Network(t("Network error").into());
    }
    if e.is_decode() {
        return ApiError::api(t("Unexpected answer from the server. Is this a Memos server?"));
    }
    ApiError::Network(crate::plain::cause(&text))
}

fn is_tls_text(lower: &str) -> bool {
    lower.contains("certificate") || lower.contains("invalidcertificate") || lower.contains("tls") || lower.contains("handshake") || lower.contains("unknownissuer")
}

// ---------- Plain HTTP and redirects ----------

const REFUSED_MARK: &str = "memoctrl-refused:";
static CLEARTEXT: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn origin(u: &reqwest::Url) -> String {
    format!("{}:{}", u.host_str().unwrap_or("").to_lowercase(), u.port_or_known_default().unwrap_or(0))
}

/// Allows plain HTTP to the server at [base] (an http:// address the user typed or confirmed).
pub fn allow_cleartext(base: &str) {
    if let Ok(u) = reqwest::Url::parse(base) {
        if u.scheme() == "http" {
            CLEARTEXT.lock().unwrap().get_or_insert_with(HashSet::new).insert(origin(&u));
        }
    }
}

pub fn cleartext_allowed(u: &reqwest::Url) -> bool {
    u.scheme() == "https" || CLEARTEXT.lock().unwrap().as_ref().map(|s| s.contains(&origin(u))).unwrap_or(false)
}

fn same_server(hop: &reqwest::Url, original: &reqwest::Url) -> bool {
    if !hop.host_str().unwrap_or("").eq_ignore_ascii_case(original.host_str().unwrap_or("")) {
        return false;
    }
    if hop.scheme() == original.scheme() {
        return hop.port_or_known_default() == original.port_or_known_default();
    }
    original.scheme() == "http" && hop.scheme() == "https"
}

/// [url] is on [host]'s own server (same scheme, host and port).
pub fn same_origin(url: &str, host: &str) -> bool {
    match (reqwest::Url::parse(url), reqwest::Url::parse(host)) {
        (Ok(a), Ok(b)) => a.scheme() == b.scheme() && a.host_str().map(|h| h.to_lowercase()) == b.host_str().map(|h| h.to_lowercase()) && a.port_or_known_default() == b.port_or_known_default(),
        _ => false,
    }
}

// ---------- The HTTP clients ----------

/// The client certificate (PEM: key and certificate chain) every server connection offers, if any.
static CLIENT_CERT: RwLock<Option<String>> = RwLock::new(None);
static CLIENTS: RwLock<Option<Clients>> = RwLock::new(None);

#[derive(Clone)]
struct Clients {
    api: reqwest::Client,
    changes: reqwest::Client,
    files: reqwest::Client,
}

#[derive(Clone, Copy, PartialEq)]
enum For {
    Api,
    /// Everything that isn't a GET.
    Changes,
    Files,
}

pub fn set_client_certificate(pem: Option<String>) {
    *CLIENT_CERT.write().unwrap() = pem;
    *CLIENTS.write().unwrap() = None;
}

fn build(what: For) -> reqwest::Client {
    let mut b = reqwest::Client::builder()
        // (No Referer: after a redirect it would give the full address here to the other server.)
        .referer(false)
        .use_rustls_tls()
        .user_agent(concat!("MemoCtrl/", env!("CARGO_PKG_VERSION"), " (Linux)"))
        .connect_timeout(std::time::Duration::from_secs(15))
        .read_timeout(std::time::Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::custom(move |a| {
            if a.previous().len() > 10 {
                return a.error(format!("{REFUSED_MARK}{}", t("Network error")));
            }
            let original = a.previous()[0].clone();
            let hop = a.url().clone();
            let host = hop.host_str().unwrap_or("").to_string();
            if hop.scheme() != "https" && !(cleartext_allowed(&hop) && cleartext_allowed(&original)) {
                return a.error(format!("{REFUSED_MARK}{}", f("Blocked an unencrypted (HTTP) connection to {host}", &[("host", &host)])));
            }
            // API calls (with the token, and memos as their body) never go on to another server.
            if what != For::Files && !same_server(&hop, &original) {
                return a.error(format!("{REFUSED_MARK}{}", f("Refused to send this request on to another server ({host})", &[("host", &host)])));
            }
            // After 301, 302 or 303 a change goes on as a GET: its "200 OK" would only say that the page is there.
            if what == For::Changes && !matches!(a.status().as_u16(), 307 | 308) {
                return a.error(format!("{REFUSED_MARK}{}", f("The server sent this change on to another address ({host}), so it wasn't carried out. Check the server address in MemoCtrl.", &[("host", &host)])));
            }
            a.follow()
        }));
    if let Some(pem) = CLIENT_CERT.read().unwrap().clone() {
        if let Ok(id) = reqwest::Identity::from_pem(pem.as_bytes()) {
            b = b.identity(id);
        }
    }
    b.build().expect("HTTP client")
}

fn clients() -> Clients {
    if let Some(c) = CLIENTS.read().unwrap().clone() {
        return c;
    }
    let c = Clients { api: build(For::Api), changes: build(For::Changes), files: build(For::Files) };
    *CLIENTS.write().unwrap() = Some(c.clone());
    c
}

/// For requests to the Memos API. ([fetch_with_headers] sends the changes with a client of their own.)
pub fn http() -> reqwest::Client {
    clients().api
}

/// For pictures and files (GET only; a redirect to another server never carries the token).
pub fn http_files() -> reqwest::Client {
    clients().files
}

/// Refuses plain HTTP to an address the user didn't choose.
pub fn check_cleartext(url: &reqwest::Url) -> Result<()> {
    if cleartext_allowed(url) {
        Ok(())
    } else {
        Err(ApiError::Network(f("Blocked an unencrypted (HTTP) connection to {host}", &[("host", &url.host_str().unwrap_or(""))])))
    }
}

#[derive(serde::Deserialize, Default)]
struct ErrorBody {
    message: Option<String>,
    error: Option<String>,
    code: Option<serde_json::Value>,
}

impl ErrorBody {
    /// Memos says that what was asked for isn't there: code 5, and what it is ("memo not found"). For an address
    /// it doesn't know it says a bare "Not Found", with the same code; something before the server has no code.
    fn says_not_found(&self) -> bool {
        let code = match &self.code {
            Some(serde_json::Value::Number(n)) => n.as_i64() == Some(5),
            Some(serde_json::Value::String(s)) => s == "5" || s == "not_found",
            _ => false,
        };
        code && self.message.as_deref().is_some_and(|m| !m.trim().is_empty() && !m.trim().eq_ignore_ascii_case("not found"))
    }
    /// Memos itself doesn't take the token: code 16, or in the oldest versions, without a code, a message about it.
    fn says_refused(&self) -> bool {
        match &self.code {
            Some(serde_json::Value::Number(n)) => n.as_i64() == Some(16),
            Some(serde_json::Value::String(s)) => s == "16" || s == "unauthenticated",
            Some(_) => false,
            None => self.message.as_deref().is_some_and(|m| m.to_lowercase().contains("access token")),
        }
    }
}

// ---------- A refused token ----------

#[derive(Default)]
struct Known {
    /// Memos refused them: not sent again by a timer or a page, until [ask_again], a new sign-in or a new start.
    /// (What stands before a server may block an address after a few tries.)
    refused: HashSet<u64>,
    /// The server really took them.
    taken: HashSet<u64>,
    /// Those of saved accounts: the account and the number of its sign-in, as refused.rs keeps them.
    saved: HashMap<u64, (String, String)>,
}

static KNOWN: std::sync::LazyLock<Mutex<Known>> = std::sync::LazyLock::new(Default::default);
static FIRST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn known() -> std::sync::MutexGuard<'static, Known> {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The person wants it tried again: a pull, the sync button, "Retry", a sign-in.
pub fn ask_again() {
    let mut k = known();
    k.refused.clear();
    for (account, _) in k.saved.values() {
        crate::refused::forget(account);
    }
}

/// A window shows: every token may go out once more.
pub fn start_anew() {
    known().refused.clear();
    crate::refused::start_anew();
}

/// [token] is the one of a saved account: a refusal of it is known to the next process too (NtfyCtrl starts one for
/// each sync). [sign_in] is a random number of that sign-in, never something made of the token.
pub fn saved_token(host: &str, token: &str, account: &str, sign_in: &str) {
    if let Ok(u) = reqwest::Url::parse(host) {
        let mut k = known();
        k.saved.retain(|_, (a, _)| a != account);
        k.saved.insert(mark_of(&u, format!("Bearer {token}").as_bytes()), (account.into(), sign_in.into()));
    }
}

/// Whether Memos refused this saved token before, and nobody has asked for it anew.
pub fn is_refused(host: &str, token: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(host) else { return false };
    let (k, m) = (known(), mark_of(&u, format!("Bearer {token}").as_bytes()));
    k.refused.contains(&m) || k.saved.get(&m).is_some_and(|(a, n)| crate::refused::is(a, n))
}

/// Which token goes to which server; nothing for a request without one.
fn mark(req: &reqwest::Request) -> Option<u64> {
    Some(mark_of(req.url(), req.headers().get(reqwest::header::AUTHORIZATION)?.as_bytes()))
}

fn mark_of(url: &reqwest::Url, authorization: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (origin(url), authorization).hash(&mut h);
    h.finish()
}

/// An error answer of the server, with its own message when it sent one.
fn failed(status: reqwest::StatusCode, text: &str) -> ApiError {
    let b = serde_json::from_str::<ErrorBody>(text).unwrap_or_default();
    let generic = status.as_u16() == 404 && !b.says_not_found();
    if let Some(m) = b.message.or(b.error).filter(|m| !m.trim().is_empty()) {
        return ApiError::Api { message: m, status: status.as_u16(), generic };
    }
    let reason = status.canonical_reason().map(|r| format!(" ({r})")).unwrap_or_default();
    ApiError::Api { message: f("Server answered {code}{reason}", &[("code", &status.as_u16()), ("reason", &reason)]), status: status.as_u16(), generic: true }
}

/// An answer to a request whose token was taken.
fn took(status: u16) -> bool {
    !matches!(status, 401 | 403) && status < 500
}

/// Every request with a token goes through here. One that Memos refused isn't sent again by itself, and until the
/// server has taken it once, one request goes ahead of the others.
pub async fn sent(client: &reqwest::Client, req: reqwest::Request) -> Result<reqwest::Response> {
    let Some(m) = mark(&req) else { return client.execute(req).await.map_err(from_reqwest) };
    let mut first = None;
    if !known().taken.contains(&m) {
        // (Not longer than this for one that gets no answer.)
        first = tokio::time::timeout(std::time::Duration::from_secs(10), FIRST.lock()).await.ok();
        if known().taken.contains(&m) {
            first = None;
        }
    }
    let saved = known().saved.get(&m).cloned();
    if known().refused.contains(&m) || saved.as_ref().is_some_and(|(a, n)| crate::refused::is(a, n)) {
        return Err(ApiError::Api { message: ApiError::TokenInvalid.message(), status: 401, generic: false });
    }
    let mut refused = false;
    let answer = match client.execute(req).await {
        Ok(resp) if resp.status() == reqwest::StatusCode::UNAUTHORIZED => {
            let text = resp.text().await.unwrap_or_default();
            refused = serde_json::from_str::<ErrorBody>(&text).is_ok_and(|b| b.says_refused());
            Err(failed(reqwest::StatusCode::UNAUTHORIZED, &text))
        }
        r => r.map_err(from_reqwest),
    };
    // (No answer, or one of something in between, doesn't say whether the token is good.)
    let took = answer.as_ref().is_ok_and(|r| took(r.status().as_u16()));
    // (A 401 of a proxy or a VPN in between isn't the token: it goes on trying.)
    let mut k = known();
    drop(first);
    if refused {
        k.refused.insert(m);
        k.taken.remove(&m);
        if let Some((a, n)) = &saved {
            crate::refused::remember(a, n);
        }
    } else {
        if let Some((a, _)) = saved.filter(|_| answer.as_ref().is_ok_and(|r| r.status().is_success())) {
            crate::refused::forget(&a);
        }
        if took {
            k.taken.insert(m);
        }
    }
    answer
}

/// Runs [req] and returns the answer's text and headers. Error answers become [ApiError::Api] with
/// the server's own message when it sent one.
pub async fn fetch_with_headers(req: reqwest::RequestBuilder) -> Result<(String, reqwest::header::HeaderMap)> {
    let req = req.build().map_err(from_reqwest)?;
    check_cleartext(req.url())?;
    let c = clients();
    let client = if matches!(*req.method(), reqwest::Method::GET | reqwest::Method::HEAD) { c.api } else { c.changes };
    let resp = sent(&client, req).await?;
    let status = resp.status();
    let headers = resp.headers().clone();
    let text = resp.text().await.map_err(from_reqwest)?;
    if !status.is_success() {
        return Err(failed(status, &text));
    }
    Ok((text, headers))
}

pub async fn fetch_text(req: reqwest::RequestBuilder) -> Result<String> {
    Ok(fetch_with_headers(req).await?.0)
}

/// For a change whose answer says nothing else, such as a delete. Memos answers with JSON ("{}", "true") or
/// nothing; a web page (a sign-in page before the server) isn't a change that was done.
pub async fn fetch_done(req: reqwest::RequestBuilder) -> Result<()> {
    fetch_json::<serde_json::Value>(req).await.map(|_| ())
}

pub async fn fetch_json<T: DeserializeOwned>(req: reqwest::RequestBuilder) -> Result<T> {
    let text = fetch_text(req).await?;
    let body = if text.trim().is_empty() { "{}" } else { text.as_str() };
    serde_json::from_str(body).map_err(|_| ApiError::api(t("Unexpected answer from the server. Is this a Memos server?")))
}

/// A web address ("https://…"), never a file: or content: address that would point at the phone.
pub fn is_web(link: &str) -> bool {
    let l = link.to_ascii_lowercase();
    l.starts_with("https://") || l.starts_with("http://")
}

// ---------- One client per API generation ----------

/// The client for one account's server: Memos 0.25 and newer, Memos 0.21, or none ("Use without a server").
#[derive(Clone)]
pub enum Remote {
    V0(v0::MemosV0),
    V1(std::sync::Arc<v1::MemosV1>),
    Local,
}

pub const LOCAL_HOST: &str = "local";

fn none<T>() -> Result<T> {
    Err(ApiError::api(t("This needs a Memos server.")))
}

fn too_old<T>() -> Result<T> {
    Err(ApiError::api(t("This needs Memos 0.25 or newer on your server.")))
}

impl Remote {
    pub fn host(&self) -> String {
        match self {
            Remote::V0(r) => r.host.clone(),
            Remote::V1(r) => r.host.clone(),
            Remote::Local => LOCAL_HOST.into(),
        }
    }
    pub fn is_local(&self) -> bool {
        matches!(self, Remote::Local)
    }
    /// Whether memos can carry a location on this server.
    pub fn supports_location(&self) -> bool {
        !matches!(self, Remote::V0(_))
    }
    /// Comments, reactions, links between memos, saved views and live updates exist on this server.
    pub fn supports_social(&self) -> bool {
        matches!(self, Remote::V1(_))
    }
    pub async fn server_version(&self) -> Result<String> {
        match self {
            Remote::V0(r) => r.server_version().await,
            Remote::V1(r) => r.server_version().await,
            Remote::Local => Ok(String::new()),
        }
    }
    pub async fn current_user(&self) -> Result<User> {
        match self {
            Remote::V0(r) => r.current_user().await,
            Remote::V1(r) => r.current_user().await,
            Remote::Local => none(),
        }
    }
    pub async fn list_memos(&self) -> Result<Vec<RemoteMemo>> {
        match self {
            Remote::V0(r) => r.list(false).await,
            Remote::V1(r) => r.list_all(false).await,
            Remote::Local => Ok(vec![]),
        }
    }
    pub async fn list_archived_memos(&self) -> Result<Vec<RemoteMemo>> {
        match self {
            Remote::V0(r) => r.list(true).await,
            Remote::V1(r) => r.list_all(true).await,
            Remote::Local => Ok(vec![]),
        }
    }
    pub async fn list_explore(&self, page_size: usize, token: Option<String>) -> Result<(Vec<RemoteMemo>, Option<String>)> {
        match self {
            Remote::V0(r) => r.list_explore(page_size, token).await,
            Remote::V1(r) => r.list_explore(page_size, token).await,
            Remote::Local => none(),
        }
    }
    /// The memo or attachment made under the app's own [id] (see create_memo), None when there is none.
    /// Memos before 0.22 only hands out ids of its own.
    pub async fn made_memo(&self, id: &str) -> Result<Option<RemoteMemo>> {
        match self {
            Remote::V1(r) => found(r.made_memo(id).await),
            _ => Ok(None),
        }
    }
    /// A memo as the server has it now, None when it isn't there any more.
    pub async fn find_memo(&self, remote_id: &str) -> Result<Option<RemoteMemo>> {
        match self {
            Remote::V0(r) => found(r.find_memo(remote_id).await),
            Remote::V1(r) => found(r.find_memo(remote_id).await),
            Remote::Local => Ok(None),
        }
    }
    /// Whether a memo that the list left out is on the server all the same: only one that isn't may go here too.
    /// (Memos before 0.22 sends its whole list at once, or an error.)
    pub async fn still_there(&self, remote_id: &str) -> Result<bool> {
        match self {
            Remote::V1(r) => found(r.is_listed(remote_id).await).map(|l| l.unwrap_or(false)),
            _ => Ok(false),
        }
    }
    pub async fn made_file(&self, id: &str) -> Result<Option<RemoteResource>> {
        match self {
            Remote::V1(r) => found(r.made_file(id).await),
            _ => Ok(None),
        }
    }
    /// Whether a file that was on the server isn't there any more, as the server itself says. (Memos before
    /// 0.22 isn't asked, there it goes on as before.)
    pub async fn file_is_gone(&self, remote_id: &str) -> Result<bool> {
        match self {
            Remote::V1(r) => found(r.made_file(v1::id_of(remote_id)).await).map(|f| f.is_none()),
            _ => Ok(false),
        }
    }
    /// [id] becomes the memo's id on the server, which refuses a second one with it (409). Servers up to
    /// Memos 0.25 don't know it and choose their own.
    pub async fn create_memo(&self, id: &str, content: &str, visibility: Visibility, resources: &[String], created_at: Option<i64>, location: Option<Location>) -> Result<RemoteMemo> {
        match self {
            Remote::V0(r) => r.create_memo(content, visibility, resources, created_at).await,
            Remote::V1(r) => r.create_memo(id, content, visibility, resources, created_at, location).await,
            Remote::Local => none(),
        }
    }
    pub async fn update_memo(&self, remote_id: &str, change: MemoChange) -> Result<RemoteMemo> {
        match self {
            Remote::V0(r) => r.update_memo(remote_id, change).await,
            Remote::V1(r) => r.update_memo(remote_id, change).await,
            Remote::Local => none(),
        }
    }
    pub async fn delete_memo(&self, remote_id: &str) -> Result<()> {
        match self {
            Remote::V0(r) => r.delete_memo(remote_id).await,
            Remote::V1(r) => r.delete_memo(remote_id).await,
            Remote::Local => none(),
        }
    }
    pub async fn create_resource(&self, id: &str, filename: &str, mime: Option<&str>, path: &std::path::Path, memo_remote_id: Option<&str>) -> Result<RemoteResource> {
        match self {
            Remote::V0(r) => r.create_resource(filename, mime, path).await,
            Remote::V1(r) => r.create_resource(id, filename, mime, path, memo_remote_id).await,
            Remote::Local => none(),
        }
    }
    pub async fn delete_resource(&self, remote_id: &str) -> Result<()> {
        match self {
            Remote::V0(r) => r.delete_resource(remote_id).await,
            Remote::V1(r) => r.delete_resource(remote_id).await,
            Remote::Local => none(),
        }
    }
    /// Address of a memo on the server's own website, to share.
    pub fn memo_url(&self, remote_id: &str) -> String {
        match self {
            Remote::V0(r) => r.memo_url(remote_id),
            Remote::V1(r) => r.memo_url(remote_id),
            Remote::Local => String::new(),
        }
    }
    pub async fn create_token_with_password(&self, username: &str, password: &str, description: &str) -> Result<IssuedToken> {
        match self {
            Remote::V0(r) => r.create_token_with_password(username, password, description).await,
            Remote::V1(r) => r.create_token_with_password(username, password, description).await,
            Remote::Local => none(),
        }
    }
    pub async fn revoke_token(&self, token_id: &str) -> Result<()> {
        match self {
            Remote::V0(r) => r.revoke_token(token_id).await,
            Remote::V1(r) => r.revoke_token(token_id).await,
            Remote::Local => Ok(()),
        }
    }
    /// Renames a tag with one request where the server can (Memos 0.21). False when it can't.
    pub async fn rename_tag(&self, old: &str, new: &str) -> Result<bool> {
        match self {
            Remote::V0(r) => r.rename_tag(old, new).await,
            _ => Ok(false),
        }
    }
    pub async fn delete_tag(&self, tag: &str) -> Result<()> {
        match self {
            Remote::V0(r) => r.delete_tag(tag).await,
            _ => Ok(()),
        }
    }

    // ---------- Only on Memos 0.25 and newer ----------

    fn v1(&self) -> Result<&v1::MemosV1> {
        match self {
            Remote::V1(r) => Ok(r),
            Remote::Local => none(),
            Remote::V0(_) => too_old(),
        }
    }
    pub async fn get_memo(&self, remote_id: &str) -> Result<RemoteMemo> {
        self.v1()?.get_memo(remote_id).await
    }
    pub async fn is_admin(&self) -> bool {
        match self {
            Remote::V1(r) => r.is_admin().await,
            _ => false,
        }
    }
    pub async fn list_comments(&self, id: &str) -> Result<Vec<RemoteMemo>> {
        self.v1()?.list_comments(id).await
    }
    pub async fn create_comment(&self, id: &str, content: &str, visibility: Visibility) -> Result<RemoteMemo> {
        self.v1()?.create_comment(id, content, visibility).await
    }
    pub async fn list_reactions(&self, id: &str) -> Result<Vec<RemoteReaction>> {
        self.v1()?.list_reactions(id).await
    }
    pub async fn add_reaction(&self, id: &str, kind: &str) -> Result<RemoteReaction> {
        self.v1()?.add_reaction(id, kind).await
    }
    pub async fn delete_reaction(&self, name: &str) -> Result<()> {
        self.v1()?.delete_reaction(name).await
    }
    pub async fn reaction_choices(&self) -> Vec<String> {
        match self {
            Remote::V1(r) => r.reaction_choices().await,
            _ => vec![],
        }
    }
    pub async fn list_relations(&self, id: &str) -> Result<Vec<RemoteRelation>> {
        self.v1()?.list_relations(id).await
    }
    pub async fn change_reference(&self, id: &str, related: &str, on: bool) -> Result<()> {
        self.v1()?.change_reference(id, related, on).await
    }
    pub async fn list_views(&self) -> Result<Vec<SavedView>> {
        self.v1()?.list_views().await
    }
    pub async fn create_view(&self, title: &str, filter: &str) -> Result<SavedView> {
        self.v1()?.create_view(title, filter).await
    }
    pub async fn update_view(&self, name: &str, title: &str, filter: &str) -> Result<SavedView> {
        self.v1()?.update_view(name, title, filter).await
    }
    pub async fn delete_view(&self, name: &str) -> Result<()> {
        self.v1()?.delete_view(name).await
    }
    pub async fn list_memos_by_filter(&self, filter: &str, page_size: usize, token: Option<String>) -> Result<(Vec<RemoteMemo>, Option<String>)> {
        self.v1()?.list_memos_by_filter(filter, page_size, token).await
    }
    /// The server's look-up of a link (Memos 0.29 and newer); None when it can't.
    pub async fn link_preview(&self, url: &str) -> Result<Option<LinkPreview>> {
        match self {
            Remote::V1(r) => r.link_preview(url).await,
            _ => Ok(None),
        }
    }
    /// Stays connected and calls [on_change] for every event; returns when the server closes the stream.
    pub async fn watch_changes(&self, on_connected: impl Fn() + Send, on_change: impl Fn() + Send) -> Result<()> {
        self.v1()?.watch_changes(on_connected, on_change).await
    }
}

/// Against a running Memos server: `MEMOS_TEST_URL=http://127.0.0.1:5230 MEMOS_TEST_USER=… MEMOS_TEST_PASS=… cargo test live -- --ignored`
#[cfg(test)]
mod live {
    use super::*;

    #[test]
    #[ignore]
    fn live_v1() {
        let url = std::env::var("MEMOS_TEST_URL").expect("MEMOS_TEST_URL");
        let user = std::env::var("MEMOS_TEST_USER").expect("MEMOS_TEST_USER");
        let pass = std::env::var("MEMOS_TEST_PASS").expect("MEMOS_TEST_PASS");
        allow_cleartext(&url);
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let anon = v1::MemosV1::new(&url, None, "", None);
            let v = anon.server_version().await.expect("version");
            println!("version {v}");
            let issued = anon.create_token_with_password(&user, &pass, "MemoCtrl test").await.expect("token");
            println!("token id {:?}", issued.id);
            let me = v1::MemosV1::new(&url, Some(issued.token.clone()), "", None).me().await.expect("me");
            let c = std::sync::Arc::new(v1::MemosV1::new(&url, Some(issued.token.clone()), &me.name, Some(v.clone())));
            let r = Remote::V1(c.clone());
            let u = r.current_user().await.expect("user");
            println!("user {} {:?}", u.name, u.default_visibility);
            let tmp = std::env::temp_dir().join("memoctrl-test.txt");
            std::fs::write(&tmp, b"hello attachment").unwrap();
            let att = r.create_resource(&new_id(), "hello.txt", Some("text/plain"), &tmp, None).await.expect("attachment");
            println!("attachment {} {}", att.remote_id, att.uri);
            let m = r.create_memo(&new_id(), "Hello #test from **MemoCtrl**\n- [ ] task", Visibility::Protected, &[att.remote_id.clone()], Some(1_700_000_000_000), Some(Location { placeholder: "Gent".into(), latitude: 51.05, longitude: 3.72 })).await.expect("create");
            println!("memo {} date {} res {}", m.remote_id, m.date, m.resources.len());
            assert_eq!(m.resources.len(), 1);
            assert_eq!(m.date, 1_700_000_000_000);
            assert!(m.location.is_some());
            let up = r.update_memo(&m.remote_id, MemoChange { content: Some("Changed #test".into()), pinned: Some(true), archived: Some(false), location: Some(None), visibility: Some(Visibility::Public), resources: Some(vec![att.remote_id.clone()]) }).await.expect("update");
            assert!(up.pinned && up.location.is_none() && up.content == "Changed #test");
            let list = r.list_memos().await.expect("list");
            assert!(list.iter().any(|x| x.remote_id == m.remote_id && x.date == 1_700_000_000_000));
            let other = r.create_memo(&new_id(), "Second", Visibility::Private, &[], None, None).await.expect("second");
            r.change_reference(&m.remote_id, &other.remote_id, true).await.expect("refs");
            let rel = r.list_relations(&m.remote_id).await.expect("relations");
            println!("relations {}", rel.len());
            assert_eq!(rel.len(), 1);
            let cm = r.create_comment(&m.remote_id, "A comment", Visibility::Public).await.expect("comment");
            println!("comment {} by {:?}", cm.remote_id, cm.creator.as_ref().map(|u| u.name.clone()));
            assert_eq!(r.list_comments(&m.remote_id).await.expect("comments").len(), 1);
            // A comment is never one of the memos.
            assert!(r.list_memos().await.expect("list").iter().all(|x| x.content != "A comment"));
            let choices = r.reaction_choices().await;
            println!("reactions offered {:?}", choices);
            let re = r.add_reaction(&m.remote_id, &choices[0]).await.expect("react");
            println!("reaction {}", re.name);
            assert_eq!(r.list_reactions(&m.remote_id).await.expect("reactions").len(), 1);
            r.delete_reaction(&re.name).await.expect("unreact");
            let g = r.get_memo(&m.remote_id).await.expect("get");
            assert_eq!(g.content, "Changed #test");
            let ex = r.list_explore(20, None).await.expect("explore");
            println!("explore {}", ex.0.len());
            let view = r.create_view("Pinned", "pinned == true").await.expect("view");
            println!("view {}", view.name);
            let vs = r.list_views().await.expect("views");
            assert!(vs.iter().any(|x| x.name == view.name));
            let byf = r.list_memos_by_filter("pinned == true", 20, None).await.expect("filter");
            assert!(byf.0.iter().any(|x| x.remote_id == m.remote_id));
            r.update_view(&view.name, "Pinned memos", "pinned == true").await.expect("view update");
            r.delete_view(&view.name).await.expect("view delete");
            let lp = r.link_preview("https://example.com").await;
            println!("preview {:?}", lp.map(|p| p.map(|p| p.title)));
            r.update_memo(&m.remote_id, MemoChange { archived: Some(true), ..Default::default() }).await.expect("archive");
            let arch = r.list_archived_memos().await.expect("archived");
            assert!(arch.iter().any(|x| x.remote_id == m.remote_id && x.archived));
            // Live updates: connect, then a change elsewhere comes in as an event.
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let r2 = r.clone();
            let h = tokio::spawn(async move {
                let tx2 = tx.clone();
                let _ = r2.watch_changes(move || { let _ = tx.send("connected"); }, move || { let _ = tx2.send("event"); }).await;
            });
            // Memos 0.27 and newer have the stream; on an older server the app must stop asking.
            let stream = crate::data::accounts::parse_version(&v).is_some_and(|v| v >= [0, 27, 0]);
            assert_eq!(tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await.ok().flatten(), stream.then_some("connected"));
            r.delete_memo(&other.remote_id).await.expect("delete");
            let ev = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await.ok().flatten();
            println!("live event {:?}", ev);
            h.abort();
            r.delete_memo(&m.remote_id).await.expect("delete");
            r.delete_resource(&att.remote_id).await.ok();
            if let Some(id) = issued.id {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                // Memos 0.26 to 0.29 often keep it: then that is what must be said.
                let revoked = r.revoke_token(&id).await;
                println!("revoked: {revoked:?}");
                assert_eq!(revoked.is_ok(), r.current_user().await.is_err());
            }
        });
    }
}

#[cfg(test)]
mod redirect_tests {
    use super::*;
    use std::sync::Arc;

    /// A server on this computer that sends "/old" on to "/new" with [status], and says yes there; and the requests it got.
    fn moved(status: u16) -> (String, Arc<Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (at, seen) = (l.local_addr().unwrap(), Arc::new(Mutex::new(vec![])));
        let log = seen.clone();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let mut b = [0u8; 4096];
                let n = c.read(&mut b).unwrap_or(0);
                let line = String::from_utf8_lossy(&b[..n]).lines().next().unwrap_or("").replace(" HTTP/1.1", "");
                let head = if line.ends_with("/old") { format!("{status} Moved\r\nLocation: /new") } else { "200 OK".into() };
                log.lock().unwrap().push(line);
                let _ = write!(c, "HTTP/1.1 {head}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        });
        let base = format!("http://{at}");
        allow_cleartext(&base);
        (base, seen)
    }

    #[tokio::test]
    async fn a_change_that_would_go_on_as_a_get_isnt_done() {
        use reqwest::Method;
        for status in [301, 302, 303] {
            for m in [Method::DELETE, Method::POST, Method::PUT, Method::PATCH] {
                let (base, seen) = moved(status);
                let e = fetch_text(http().request(m.clone(), format!("{base}/old"))).await.unwrap_err();
                assert!(matches!(&e, ApiError::Network(t) if t.contains("(127.0.0.1), so it wasn't carried out")), "{status} {m}: {e:?}");
                // Sent once, and nothing went on.
                assert_eq!(*seen.lock().unwrap(), [format!("{m} /old")]);
            }
        }
        // With 307 and 308 the change itself goes on, and what is only read may always go on.
        for (status, m) in [(307, Method::DELETE), (308, Method::DELETE), (302, Method::GET)] {
            let (base, seen) = moved(status);
            assert!(fetch_text(http().request(m.clone(), format!("{base}/old"))).await.is_ok());
            assert_eq!(*seen.lock().unwrap(), [format!("{m} /old"), format!("{m} /new")]);
        }
    }

    /// A server that gives [said] with [status] to every request, and what it was asked.
    fn answers(status: u16, said: &'static str) -> (String, std::sync::Arc<Mutex<usize>>) {
        answers_at(std::net::TcpListener::bind("127.0.0.1:0").unwrap(), status, said)
    }

    fn answers_at(l: std::net::TcpListener, status: u16, said: &'static str) -> (String, std::sync::Arc<Mutex<usize>>) {
        use std::io::{Read, Write};
        let base = format!("http://{}", l.local_addr().unwrap());
        let count = std::sync::Arc::new(Mutex::new(0));
        let n = count.clone();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let _ = c.read(&mut [0u8; 4096]);
                *n.lock().unwrap() += 1;
                let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{said}", said.len());
            }
        });
        allow_cleartext(&base);
        (base, count)
    }

    #[tokio::test]
    async fn a_refused_token_is_sent_once() {
        let ask = |base: &str, token: &str| fetch_text(http().get(format!("{base}/api/v1/auth/me")).bearer_auth(token));
        for said in [r#"{"code":16,"message":"user not authenticated","details":[]}"#, r#"{"message":"Invalid or expired access token"}"#] {
            let (base, count) = answers(401, said);
            // Several at once, as at a start: one goes ahead, and the others aren't sent.
            let r = futures_util::join!(ask(&base, "old"), ask(&base, "old"), ask(&base, "old"));
            for e in [r.0, r.1, r.2, ask(&base, "old").await] {
                assert!(e.unwrap_err().is_unauthorized());
            }
            assert_eq!(*count.lock().unwrap(), 1, "{said}");
            // Another token, and a request without one, go out.
            assert!(ask(&base, "new").await.is_err() && fetch_text(http().get(&base)).await.is_err());
            assert_eq!(*count.lock().unwrap(), 3);
            // Asked for by a tap: once more.
            ask_again();
            assert!(ask(&base, "old").await.is_err() && ask(&base, "old").await.is_err());
            assert_eq!(*count.lock().unwrap(), 4);
        }
        // The token of a saved account: the next process knows it too, until somebody signs in or asks again.
        let (base, count) = answers(401, r#"{"code":16,"message":"user not authenticated"}"#);
        let next_process = || known().refused.clear();
        saved_token(&base, "old", "memos:test:users/1", "one");
        assert!(ask(&base, "old").await.is_err() && is_refused(&base, "old"));
        next_process();
        assert!(ask(&base, "old").await.unwrap_err().is_unauthorized());
        assert_eq!(*count.lock().unwrap(), 1);
        saved_token(&base, "old", "memos:test:users/1", "two");
        assert!(!is_refused(&base, "old") && ask(&base, "old").await.is_err());
        next_process();
        ask_again();
        assert!(ask(&base, "old").await.is_err());
        assert_eq!(*count.lock().unwrap(), 3);
        // At first there is no connection, and then the token is refused: still one request.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let base = format!("http://{closed}");
        allow_cleartext(&base);
        assert!(matches!(ask(&base, "old").await, Err(ApiError::Refused)));
        let count = answers_at(std::net::TcpListener::bind(closed).unwrap(), 401, r#"{"code":16,"message":"user not authenticated"}"#).1;
        let r = futures_util::join!(ask(&base, "old"), ask(&base, "old"), ask(&base, "old"));
        assert!(r.0.is_err() && r.1.is_err() && r.2.is_err());
        assert_eq!(*count.lock().unwrap(), 1);
        // What stands in between isn't Memos: it goes on trying.
        for (status, said) in [(401, "<html>Sign in</html>"), (401, ""), (401, r#"{"message":"Unauthorized"}"#), (403, r#"{"code":7,"message":"permission denied"}"#), (502, r#"{"code":16,"message":"x"}"#)] {
            let (base, count) = answers(status, said);
            assert!(ask(&base, "old").await.is_err() && ask(&base, "old").await.is_err());
            assert_eq!(*count.lock().unwrap(), 2, "{status} {said}");
        }
    }
}
