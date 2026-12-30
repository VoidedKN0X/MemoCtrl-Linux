// SPDX-License-Identifier: GPL-3.0-only
//! Saved Memos accounts and the active one (SessionManager.kt). Account details are plain JSON in
//! ~/.config/memoctrl; access tokens live in the keyring (oo7), and with the app lock on they are also
//! sealed with the lock's key (see [`crate::data::lock`]).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use serde::{Deserialize, Serialize};

use crate::api::{self, ApiError, Remote, User, Visibility};
use crate::data::guard::Secret;
use crate::data::{db, files, lock, prefs, repo::Repo};
use crate::i18n::{f, t};

/// Which generation of the Memos API a server speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerApi {
    V0,
    V1,
    /// No server at all: "Use without a server".
    #[serde(rename = "LOCAL")]
    Local,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Account {
    /// Server address without a trailing slash, e.g. "https://memos.example.com".
    pub host: String,
    pub api: ServerApi,
    /// "users/1" on newer servers, "1" on Memos 0.21.
    pub remote_identifier: String,
    pub username: String,
    pub display_name: String,
    /// Optional name you gave the account when signing in.
    pub label: String,
    pub start_date_epoch_second: i64,
    pub default_visibility: Visibility,
    pub avatar_url: Option<String>,
    pub server_version: Option<String>,
    /// Server versions newer than the app knows that you chose to sync with anyway.
    pub accepted_versions: Vec<String>,
    /// Set when the app made the token itself (password sign-in), so signing out can revoke it.
    pub token_id: Option<String>,
    /// A random number of the last sign-in: with it a refused token is known again (refused.rs).
    pub sign_in: String,
}

impl Default for Account {
    fn default() -> Self {
        Account {
            host: String::new(),
            api: ServerApi::V1,
            remote_identifier: String::new(),
            username: String::new(),
            display_name: String::new(),
            label: String::new(),
            start_date_epoch_second: 0,
            default_visibility: Visibility::Private,
            avatar_url: None,
            server_version: None,
            accepted_versions: vec![],
            token_id: None,
            sign_in: String::new(),
        }
    }
}

impl Account {
    pub fn key(&self) -> String {
        format!("memos:{}:{}", self.host, self.remote_identifier)
    }
    pub fn is_local(&self) -> bool {
        self.api == ServerApi::Local
    }
    pub fn server_name(&self) -> String {
        if self.is_local() {
            return t("On this phone").into();
        }
        reqwest::Url::parse(&self.host).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or(self.host.clone())
    }
    pub fn is_encrypted(&self) -> bool {
        self.is_local() || self.host.to_lowercase().starts_with("https://")
    }
    pub fn title(&self) -> String {
        // Its stored name is in the language the app had when it was made.
        if self.is_local() && self.label.trim().is_empty() {
            return self.server_name();
        }
        for s in [&self.label, &self.display_name, &self.username] {
            if !s.trim().is_empty() {
                return s.trim().to_string();
            }
        }
        self.server_name()
    }
    pub fn to_user(&self) -> User {
        User {
            identifier: self.remote_identifier.clone(),
            name: if self.display_name.trim().is_empty() { self.username.clone() } else { self.display_name.clone() },
            start_date: if self.start_date_epoch_second > 0 { self.start_date_epoch_second * 1000 } else { crate::util::now_ms() },
            default_visibility: self.default_visibility,
            avatar_url: self.avatar_url.clone(),
        }
    }
}

/// The signed-in account, with its token (in memory only) and its memos.
pub struct Session {
    pub account: Account,
    pub token: String,
    pub repo: Arc<Repo>,
}

impl Session {
    pub fn remote(&self) -> &Remote {
        &self.repo.remote
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    accounts: Vec<Account>,
    active: Option<String>,
}

static STORE: RwLock<Option<Stored>> = RwLock::new(None);
static ACTIVE: RwLock<Option<Arc<Session>>> = RwLock::new(None);
static READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static TOKENS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
static OP: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn path() -> PathBuf {
    gtk::glib::user_config_dir().join("memoctrl").join("accounts.json")
}

fn with<T>(f: impl FnOnce(&mut Stored) -> T) -> T {
    let mut g = STORE.write().unwrap();
    if g.is_none() {
        *g = Some(crate::data::intact::load(&path()));
    }
    f(g.as_mut().unwrap())
}

fn persist(list: Vec<Account>, active: Option<String>) {
    with(|s| *s = Stored { accounts: list, active });
    crate::saved::tell(with(|s| write(s)).then_some(()).ok_or(()));
    crate::events::send(crate::events::Event::Session);
}

fn write(s: &Stored) -> bool {
    serde_json::to_vec_pretty(s).is_ok_and(|j| crate::data::intact::write(&path(), &j).is_ok())
}

/// As [persist], but only when it is on the disk as well; else (its storage is full) nothing changes.
#[must_use]
fn persist_for_sure(accounts: Vec<Account>, active: Option<String>) -> bool {
    let new = Stored { accounts, active };
    let ok = with(|s| {
        let ok = write(&new);
        if ok {
            *s = new;
        }
        ok
    });
    crate::events::send(crate::events::Event::Session);
    ok
}

pub fn accounts() -> Vec<Account> {
    with(|s| s.accounts.clone())
}

fn active_key() -> Option<String> {
    with(|s| s.active.clone())
}

/// The signed-in session (None while locked, or when there's no account).
pub fn active() -> Option<Arc<Session>> {
    ACTIVE.read().unwrap().clone()
}

/// Whether the saved accounts have been opened (false while the app lock keeps the logins sealed).
pub fn ready() -> bool {
    READY.load(std::sync::atomic::Ordering::SeqCst)
}

fn set_active(s: Option<Arc<Session>>) {
    if let Some(old) = ACTIVE.write().unwrap().take() {
        old.repo.close();
    }
    *ACTIVE.write().unwrap() = s;
    crate::events::send(crate::events::Event::Session);
}

// ---------- Tokens in the keyring ----------

/// The keyring didn't answer when the active account was opened: whether its token is there isn't
/// known. Never shown as signed out; it's asked again by itself ([activate]).
static SILENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static RETRYING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static AGAIN: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// The keyring answers, and holds no token (any more) for the account that was open: said on the sign-in page.
static GONE: Mutex<Option<Account>> = Mutex::new(None);

pub fn gone() -> Option<Account> {
    GONE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn silent() -> bool {
    SILENT.load(std::sync::atomic::Ordering::SeqCst)
}

/// "Try again", or MemoCtrl came back in front.
pub fn try_now() {
    if silent() {
        crate::data::guard::ask_again();
        AGAIN.notify_one();
    }
}

async fn ask(key: &str, what: Secret) -> Result<Option<Vec<u8>>, ()> {
    #[cfg(test)]
    return super::fake_keyring::ask("token", key, what);
    #[cfg(not(test))]
    crate::data::guard::keyring_of(crate::app_id(), "token", Some(("account", key)), what).await
}

/// What's stored for an account: the token, or a sealed one ("vault1:…"). Err: the keyring didn't answer.
async fn stored_token(key: &str) -> Result<Option<String>, ()> {
    Ok(ask(key, Secret::Get).await?.and_then(|b| String::from_utf8(b).ok()))
}

async fn write_token(key: &str, value: &str) -> bool {
    ask(key, Secret::Put { label: "MemoCtrl access token".into(), value: value.as_bytes().to_vec() }).await.is_ok()
}

/// False: the keyring didn't answer. The login is still in it, and goes as soon as it does ([delete_left]).
async fn delete_token(key: &str) -> bool {
    TOKENS.lock().unwrap().get_or_insert_with(HashMap::new).remove(key);
    // (Written down first: the keyring can take long, and the app be closed meanwhile.)
    set_left(key, true);
    let gone = ask(key, Secret::Delete).await.is_ok();
    if gone {
        set_left(key, false);
    }
    gone
}

/// Accounts that were signed out while their login couldn't be deleted from the keyring.
fn left_path() -> PathBuf {
    path().with_file_name("logins-to-delete.json")
}

fn left() -> Vec<String> {
    crate::data::intact::load(&left_path())
}

fn set_left(key: &str, on: bool) {
    let mut l = left();
    if l.iter().any(|k| k == key) == on {
        return;
    }
    l.retain(|k| k != key);
    if on {
        l.push(key.into());
    }
    if let Ok(j) = serde_json::to_vec(&l) {
        let _ = crate::data::intact::write(&left_path(), &j);
    }
}

/// One try for what is left. True when nothing is.
async fn delete_left() -> bool {
    let signed_in = |k: &str| accounts().iter().any(|a| a.key() == k);
    for k in left() {
        {
            // (Not held while the keyring is asked, which can take long: nobody waits for this.)
            let _g = OP.lock().await;
            // Signed in again since: that login is in use.
            if signed_in(&k) {
                set_left(&k, false);
                continue;
            }
        }
        if ask(&k, Secret::Delete).await.is_err() {
            return false;
        }
        let _g = OP.lock().await;
        set_left(&k, false);
        // Signed in while the keyring was asked, and the new login may have gone with it.
        let new = TOKENS.lock().unwrap().as_ref().and_then(|m| m.get(&k).cloned());
        if let Some(t) = new.filter(|_| signed_in(&k))
            && matches!(stored_token(&k).await, Ok(None))
        {
            let _ = store_token(&k, &t).await;
        }
    }
    true
}

/// Tries until the keyring took it, ever less often.
fn delete_later() {
    static WAITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    use std::sync::atomic::Ordering::SeqCst;
    if cfg!(test) || WAITING.swap(true, SeqCst) {
        return;
    }
    tokio::spawn(async {
        let mut wait = 20;
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
            WAITING.store(false, SeqCst);
            if delete_left().await || WAITING.swap(true, SeqCst) {
                return;
            }
            wait = (wait * 2).min(600);
        }
    });
}

/// The token of [key]; Ok(None) when there is none, or while the app lock keeps it sealed. Err: the
/// keyring didn't answer.
async fn token_of(key: &str) -> Result<Option<String>, ()> {
    if let Some(t) = TOKENS.lock().unwrap().as_ref().and_then(|m| m.get(key).cloned()) {
        return Ok(Some(t));
    }
    let Some(stored) = stored_token(key).await? else { return Ok(None) };
    let plain = if lock::is_sealed(&stored) { lock::open(&stored) } else { Some(stored) };
    if let Some(p) = &plain {
        TOKENS.lock().unwrap().get_or_insert_with(HashMap::new).insert(key.to_string(), p.clone());
    }
    Ok(plain)
}

/// Saves a token: sealed with the app lock's key too when the lock is on.
async fn store_token(key: &str, token: &str) -> Result<(), ApiError> {
    loop {
        let sealed = lock::seal_now();
        let value = if sealed { lock::seal(token).ok_or_else(|| ApiError::api(t("Unlock MemoCtrl first.")))? } else { token.to_string() };
        if !write_token(key, &value).await {
            return Err(ApiError::Other(t("Couldn't save your login in the keyring.").into()));
        }
        // (The app lock went on or off while the keyring was asked: once more, the way it is now.)
        if sealed == lock::seal_now() {
            break;
        }
    }
    set_left(key, false);
    TOKENS.lock().unwrap().get_or_insert_with(HashMap::new).insert(key.to_string(), token.to_string());
    Ok(())
}

/// Test hook: CTRL_TEST_GAP=30 goes on saving a login for that many seconds from the PIN on that turns the lock off, and says
/// each time whether it is sealed.
#[cfg(feature = "testhooks")]
pub fn test_gap() {
    let Some(n) = std::env::var("CTRL_TEST_GAP").ok().and_then(|v| v.parse::<u32>().ok()) else { return };
    let Some(key) = accounts().iter().find(|a| !a.is_local()).map(|a| a.key()) else { return };
    let Some(token) = TOKENS.lock().unwrap().as_ref().and_then(|m| m.get(&key).cloned()) else { return };
    tokio::spawn(async move {
        for i in 0..n * 2 {
            let saved = store_token(&key, &token).await.is_ok();
            println!("TEST gap {i}: lock on {}, open {}, saved {saved}, login sealed {:?}", lock::enabled(), lock::is_open(), stored_token(&key).await.map(|t| t.map(|t| lock::is_sealed(&t))));
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    });
}

/// Seals or unseals every saved token to match [seal] (only while unlocked). False when one of them
/// couldn't be read or written: that one is still as it was, so the lock must not go.
#[must_use]
pub async fn apply_sealing(seal: bool) -> bool {
    let mut all = true;
    for a in accounts().into_iter().filter(|a| !a.is_local()) {
        let key = a.key();
        let stored = match stored_token(&key).await {
            Ok(Some(s)) => s,
            Ok(None) => continue,
            Err(()) => {
                all = false;
                continue;
            }
        };
        let sealed = lock::is_sealed(&stored);
        if sealed == seal {
            continue;
        }
        let plain = if sealed {
            match lock::open(&stored) {
                Some(p) => p,
                // Sealed by a lock that is gone: nothing opens it any more, also not this one.
                None => {
                    all &= lock::is_open();
                    continue;
                }
            }
        } else {
            stored
        };
        let value = if seal { lock::seal(&plain) } else { Some(plain) };
        all &= match value {
            Some(v) => write_token(&key, &v).await && stored_token(&key).await == Ok(Some(v)),
            None => false,
        };
    }
    all
}

// ---------- Opening and closing ----------

fn client_for(api: ServerApi, host: &str, token: Option<String>, user_name: &str, version: Option<String>) -> Remote {
    match api {
        ServerApi::V0 => Remote::V0(api::v0::MemosV0::new(host, token)),
        ServerApi::V1 => Remote::V1(Arc::new(api::v1::MemosV1::new(host, token, user_name, version))),
        ServerApi::Local => Remote::Local,
    }
}

/// [work], which asks the keyring. After two seconds without an answer the window says so.
async fn said<T>(work: impl Future<Output = T>) -> T {
    tokio::pin!(work);
    tokio::select! {
        r = &mut work => return r,
        _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
    }
    if active().is_none() && !SILENT.swap(true, std::sync::atomic::Ordering::SeqCst) {
        crate::events::send(crate::events::Event::Session);
    }
    work.await
}

async fn activate(acc: &Account, known_token: Option<String>) {
    // The memos are sealed with a key from the keyring: without it nothing opens (also without a server).
    if !said(tokio::task::spawn_blocking(db::readable)).await.unwrap_or(false) {
        wait_for_keyring();
        set_active(None);
        return;
    }
    let token = if acc.is_local() { Some(String::new()) } else if known_token.is_some() { known_token } else {
        match said(token_of(&acc.key())).await {
            Ok(t) => t,
            Err(()) => {
                wait_for_keyring();
                set_active(None);
                return;
            }
        }
    };
    SILENT.store(false, std::sync::atomic::Ordering::SeqCst);
    // (While the app lock is shut there is a sealed one, which isn't gone.)
    *GONE.lock().unwrap_or_else(|e| e.into_inner()) = (token.is_none() && (!lock::enabled() || lock::is_open())).then(|| acc.clone());
    let Some(token) = token else {
        set_active(None);
        return;
    };
    if !acc.is_local() {
        // Reconnects always use the saved address and scheme.
        api::allow_cleartext(&acc.host);
        api::saved_token(&acc.host, &token, &acc.key(), &acc.sign_in);
    }
    let remote = client_for(acc.api, &acc.host, Some(token.clone()), &acc.remote_identifier, acc.server_version.clone());
    let repo = Repo::new(remote, acc.key(), acc.to_user());
    set_active(Some(Arc::new(Session { account: acc.clone(), token, repo })));
}

/// Asks the keyring again after 5 seconds, then ever less often (up to once a minute), until it answers.
fn wait_for_keyring() {
    use std::sync::atomic::Ordering::SeqCst;
    SILENT.store(true, SeqCst);
    if RETRYING.swap(true, SeqCst) {
        return;
    }
    tokio::spawn(async {
        let mut wait = 5;
        while silent() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(wait), AGAIN.notified()).await;
            wait = (wait * 2).min(60);
            let _g = OP.lock().await;
            if active().is_some() || (lock::enabled() && !lock::is_open()) {
                // Signed in meanwhile, or locked: unlocking opens the account.
                SILENT.store(false, SeqCst);
            } else {
                activate_saved().await;
            }
        }
        RETRYING.store(false, SeqCst);
        crate::events::send(crate::events::Event::Session);
    });
}

async fn activate_saved() {
    let list = accounts();
    let key = active_key();
    let acc = list.iter().find(|a| Some(a.key()) == key).or(list.first()).cloned();
    match acc {
        Some(a) => activate(&a, None).await,
        None => {
            SILENT.store(false, std::sync::atomic::Ordering::SeqCst);
            set_active(None)
        }
    }
}

/// At start: opens the saved account, unless the app lock keeps its login sealed until unlocking.
pub async fn load() {
    if !left().is_empty() {
        delete_later();
    }
    let _g = OP.lock().await;
    if lock::enabled() && !lock::is_open() {
        READY.store(false, std::sync::atomic::Ordering::SeqCst);
        crate::events::send(crate::events::Event::Session);
        return;
    }
    activate_saved().await;
    READY.store(true, std::sync::atomic::Ordering::SeqCst);
    crate::events::send(crate::events::Event::Session);
}

/// The app locked: forget the session and its token until the next unlock.
pub fn on_locked() {
    if !lock::enabled() {
        return;
    }
    READY.store(false, std::sync::atomic::Ordering::SeqCst);
    *TOKENS.lock().unwrap() = None;
    set_active(None);
}

/// The app unlocked: decrypt the login and open the session again.
pub async fn on_unlocked() {
    let _g = OP.lock().await;
    if lock::enabled() && lock::is_open() {
        // (One the keyring doesn't give now is sealed at the next unlock.)
        let _ = apply_sealing(true).await;
    }
    if active().is_none() {
        activate_saved().await;
    }
    READY.store(true, std::sync::atomic::Ordering::SeqCst);
    crate::events::send(crate::events::Event::Session);
}

/// "Forgot PIN?": deletes every account and what's kept for it on the phone. Tokens can't be revoked.
pub async fn forget_all() {
    let _g = OP.lock().await;
    set_active(None);
    let keys: Vec<String> = accounts().iter().map(|a| a.key()).collect();
    persist(vec![], None);
    for k in keys {
        delete_token(&k).await;
        db::delete_account(&k);
        files::delete_account_files(&k);
        prefs::clear_draft(&k);
    }
    *TOKENS.lock().unwrap() = None;
    READY.store(true, std::sync::atomic::Ordering::SeqCst);
    crate::events::send(crate::events::Event::Session);
}

// ---------- Signing in ----------

/// How the user signs in: a username and password (the app then makes its own token), or a token.
pub enum Credentials {
    Password(String, String),
    Token(String),
}

pub enum SignInError {
    Failed(ApiError),
    /// HTTPS couldn't be reached for an address typed without a scheme; the UI asks before using this http:// address.
    HttpFallback(String),
    /// The server runs a Memos version newer than the app was made for. The user can continue anyway.
    Newer(String),
}

impl From<ApiError> for SignInError {
    fn from(e: ApiError) -> Self {
        SignInError::Failed(e)
    }
}

pub fn supported_text() -> &'static str {
    t("Memos 0.21 and Memos 0.25 to 26.11")
}

#[derive(PartialEq)]
pub enum Verdict {
    Supported,
    TooOld,
    Newer,
}

/// "v0.31.0" or "26.10-rc.1" to [0, 31, 0] / [26, 10, 0]; None when it isn't a version.
pub fn parse_version(v: &str) -> Option<[i64; 3]> {
    let parts: Vec<&str> = v.trim().trim_start_matches('v').split(['.', '-', '+']).take(3).collect();
    let mut out = [0i64; 3];
    for (i, p) in parts.iter().enumerate() {
        out[i] = p.parse().ok()?;
    }
    Some(out)
}

pub fn verdict(api: ServerApi, version: &str) -> Verdict {
    if version.trim().is_empty() {
        return Verdict::TooOld;
    }
    let v = parse_version(version);
    match api {
        ServerApi::V0 => match v {
            Some(v) if v < [0, 21, 0] => Verdict::TooOld,
            _ => Verdict::Supported,
        },
        ServerApi::V1 => match v {
            None => Verdict::Newer,
            Some(v) if v < [0, 25, 0] => Verdict::TooOld,
            // Every release of 26.11, not a later month.
            Some([major, minor, _]) if (major, minor) > (26, 11) => Verdict::Newer,
            _ => Verdict::Supported,
        },
        ServerApi::Local => Verdict::Supported,
    }
}

/// Which Memos API and version the server at [host] runs.
async fn detect(host: &str) -> Result<(ServerApi, String), ApiError> {
    // Memos 0.21 answers on api/v1/status; newer servers don't have it.
    match api::v0::MemosV0::new(host, None).server_version().await {
        Ok(v) if !v.is_empty() => return Ok((ServerApi::V0, v)),
        Err(e) if !matches!(e, ApiError::Api { .. }) => return Err(e),
        _ => {}
    }
    api::v1::forget_routes(host);
    let v = api::v1::MemosV1::new(host, None, "", None).server_version().await?;
    if !v.is_empty() {
        return Ok((ServerApi::V1, v));
    }
    Err(ApiError::api(t("This doesn't look like a Memos server.")))
}

fn normalize(address: &str) -> Result<(String, bool), ApiError> {
    let raw = address.trim().trim_end_matches('/');
    let lower = raw.to_lowercase();
    let explicit = lower.starts_with("http://") || lower.starts_with("https://");
    let url = if explicit { raw.to_string() } else { format!("https://{raw}") };
    let parsed = reqwest::Url::parse(&url).map_err(|_| ApiError::api(t("That isn't a valid server address.")))?;
    if parsed.host_str().map(|h| h.is_empty()).unwrap_or(true) {
        return Err(ApiError::api(t("That isn't a valid server address.")));
    }
    Ok((parsed.to_string().trim_end_matches('/').to_string(), explicit))
}

fn device_name() -> String {
    std::fs::read_to_string("/proc/device-tree/model").map(|s| s.trim_matches(char::from(0)).trim().to_string()).ok().filter(|s| !s.is_empty()).or_else(|| std::fs::read_to_string("/etc/hostname").ok().map(|s| s.trim().to_string())).unwrap_or_else(|| "Linux".into())
}

/// Checks the server and the login, then saves and switches to the account.
pub async fn sign_in(address: &str, creds: Credentials, label: &str, allow_newer: bool) -> Result<Account, SignInError> {
    let (host, explicit) = normalize(address)?;
    // Somebody signs in: asked anew, also with a token that was refused before.
    api::ask_again();
    // A new server over plain HTTP only on your own network or VPN.
    if crate::nethost::public_plain_http(&host) {
        return Err(ApiError::api(t(crate::nethost::REFUSED).to_string()).into());
    }
    // Only reached for an http:// address the user typed or confirmed.
    api::allow_cleartext(&host);
    let (server_api, version) = match detect(&host).await {
        Ok(v) => v,
        Err(e @ ApiError::Api { .. }) => return Err(e.into()),
        Err(e @ ApiError::UnknownHost) => return Err(e.into()),
        Err(ApiError::Tls(d)) => {
            // TLS and certificate failures never lead to HTTP: something answered on the HTTPS port.
            if explicit {
                return Err(ApiError::Tls(d).into());
            }
            return Err(ApiError::api(f("Secure connection failed: {detail}. If your server only supports plain HTTP, type http:// in front of the address.", &[("detail", &if d.is_empty() { t("TLS error").to_string() } else { d })])).into());
        }
        Err(e) => {
            let http = format!("http://{}", host.trim_start_matches("https://"));
            // Plain HTTP is only offered for an address on your own network or VPN.
            if explicit || crate::nethost::public_plain_http(&http) {
                return Err(e.into());
            }
            return Err(SignInError::HttpFallback(http));
        }
    };
    match verdict(server_api, &version) {
        Verdict::TooOld => return Err(ApiError::api(f("This server runs Memos {version}. MemoCtrl works with {supported}.", &[("version", &if version.is_empty() { t("(unknown)").to_string() } else { version.clone() }), ("supported", &supported_text())])).into()),
        Verdict::Newer if !allow_newer => return Err(SignInError::Newer(version)),
        _ => {}
    }
    let mut token_id = None;
    let token = match creds {
        Credentials::Token(tk) => tk.trim().to_string(),
        Credentials::Password(user, pw) => {
            let desc = f("MemoCtrl on {maker} {model}", &[("maker", &device_name()), ("model", &"(Linux)")]);
            match client_for(server_api, &host, None, "", None).create_token_with_password(user.trim(), &pw, desc.trim()).await {
                Ok(issued) => {
                    token_id = issued.id;
                    issued.token
                }
                Err(e) if e.is_unauthorized() => {
                    let msg = match &e {
                        ApiError::Api { message, generic: false, .. } if !message.trim().is_empty() => message.clone(),
                        _ => t("Wrong username or password.").to_string(),
                    };
                    return Err(ApiError::Api { message: msg, status: e.status(), generic: false }.into());
                }
                Err(e) => return Err(e.into()),
            }
        }
    };
    let built: Result<Account, ApiError> = async {
        match server_api {
            ServerApi::V1 => {
                let me = api::v1::MemosV1::new(&host, Some(token.clone()), "", None).me().await?;
                let user = api::v1::MemosV1::new(&host, Some(token.clone()), &me.name, None).current_user().await?;
                Ok(Account {
                    host: host.clone(),
                    api: server_api,
                    remote_identifier: me.name.clone(),
                    username: me.username.clone(),
                    display_name: user.name,
                    label: label.trim().into(),
                    start_date_epoch_second: me.create_time.as_deref().and_then(crate::util::parse_rfc3339).map(|m| m / 1000).unwrap_or(0),
                    default_visibility: user.default_visibility,
                    avatar_url: me.avatar_url.clone(),
                    server_version: Some(version.clone()),
                    accepted_versions: if allow_newer { vec![version.clone()] } else { vec![] },
                    token_id: token_id.clone(),
                    sign_in: crate::util::uuid(),
                })
            }
            ServerApi::V0 => {
                let me = api::v0::MemosV0::new(&host, Some(token.clone())).me().await?;
                Ok(Account {
                    host: host.clone(),
                    api: server_api,
                    remote_identifier: me.id.to_string(),
                    username: me.username.clone().or(me.name.clone()).unwrap_or_default(),
                    display_name: me.nickname.clone().or(me.name.clone()).unwrap_or_default(),
                    label: label.trim().into(),
                    start_date_epoch_second: me.created_ts,
                    default_visibility: me.default_visibility(),
                    avatar_url: me.avatar_url.clone(),
                    server_version: Some(version.clone()),
                    accepted_versions: vec![],
                    token_id: token_id.clone(),
                    sign_in: crate::util::uuid(),
                })
            }
            ServerApi::Local => Err(ApiError::api(t("This doesn't look like a Memos server."))),
        }
    }
    .await;
    let account = match built {
        Ok(a) => a,
        Err(e) if e.is_unauthorized() => return Err(ApiError::Api { message: t("The server didn't accept this access token.").into(), status: e.status(), generic: false }.into()),
        Err(e) => return Err(e.into()),
    };
    let _g = OP.lock().await;
    store_token(&account.key(), &token).await?;
    let existing = accounts().into_iter().find(|a| a.key() == account.key());
    let mut merged = account.clone();
    let mut accepted = existing.map(|e| e.accepted_versions).unwrap_or_default();
    for v in account.accepted_versions {
        if !accepted.contains(&v) {
            accepted.push(v);
        }
    }
    merged.accepted_versions = accepted;
    let mut list: Vec<Account> = accounts().into_iter().filter(|a| a.key() != merged.key()).collect();
    list.push(merged.clone());
    persist(list, Some(merged.key()));
    activate(&merged, Some(token)).await;
    READY.store(true, std::sync::atomic::Ordering::SeqCst);
    Ok(merged)
}

/// "Use without a server": switches to the local-only account, making it the first time.
pub async fn use_without_server() -> Account {
    let _g = OP.lock().await;
    if let Some(existing) = accounts().into_iter().find(|a| a.is_local()) {
        persist(accounts(), Some(existing.key()));
        activate(&existing, None).await;
        READY.store(true, std::sync::atomic::Ordering::SeqCst);
        return existing;
    }
    let account = Account {
        host: api::LOCAL_HOST.into(),
        api: ServerApi::Local,
        // (Memos from before, when the list of accounts couldn't be read, are there again.)
        remote_identifier: db::local_account_without_owner(&accounts().iter().map(|a| a.key()).collect::<Vec<_>>()).unwrap_or_else(crate::util::uuid),
        display_name: t("On this phone").into(),
        start_date_epoch_second: crate::util::now_ms() / 1000,
        ..Default::default()
    };
    let mut list = accounts();
    list.push(account.clone());
    persist(list, Some(account.key()));
    activate(&account, None).await;
    READY.store(true, std::sync::atomic::Ordering::SeqCst);
    account
}

/// "Move memos to a server": every memo of the local-only account becomes a new memo of [target]
/// waiting to be uploaded; the local-only account goes. Returns how many memos moved.
pub async fn move_local_memos(local_key: &str, target_key: &str) -> usize {
    let _g = OP.lock().await;
    let list = accounts();
    let Some(local) = list.iter().find(|a| a.key() == local_key && a.is_local()).cloned() else { return 0 };
    let Some(target) = list.iter().find(|a| a.key() == target_key && !a.is_local()).cloned() else { return 0 };
    let was_active = active().map(|s| s.account.key() == local.key()).unwrap_or(false);
    if was_active {
        set_active(None);
    }
    let tk = target.key();
    let moved = db::move_account(&local.key(), &tk, |u| files::copy_to_account(u, &tk));
    // An unposted memo goes along as the server account's draft, unless that one has a draft already.
    let d = prefs::draft(&local.key());
    if (!d.content.is_empty() || d.location.is_some()) && prefs::draft(&tk).content.is_empty() {
        prefs::save_draft(&tk, &d);
    }
    prefs::clear_draft(&local.key());
    let still: Vec<String> = db::all_resources(&tk).into_iter().flat_map(|r| [Some(r.uri), r.local_uri]).flatten().collect();
    files::delete_account_files_except(&local.key(), &still);
    persist(accounts().into_iter().filter(|a| a.key() != local.key()).collect(), Some(tk.clone()));
    activate(&target, None).await;
    moved
}

pub async fn switch_to(key: &str) {
    let _g = OP.lock().await;
    let Some(acc) = accounts().into_iter().find(|a| a.key() == key) else { return };
    persist(accounts(), Some(key.into()));
    activate(&acc, None).await;
}

/// Signs out of [key] and deletes everything kept on the phone for it: on the phone first, also on the disk
/// (Err when that isn't possible: then nothing changed), or the sign-in would be back at the next start.
/// A token the app made at password sign-in is then revoked on the server too (when it can be reached).
/// Gives what has to be said: the login is still in the keyring, and the server's or MemoCtrl's words when the
/// token may still work there.
pub async fn sign_out(key: &str) -> Result<Vec<String>, ()> {
    let _g = OP.lock().await;
    let gone = accounts().into_iter().find(|a| a.key() == key);
    let token = match &gone {
        Some(a) if a.token_id.is_some() => token_of(key).await.ok().flatten(),
        _ => None,
    };
    let remaining: Vec<Account> = accounts().into_iter().filter(|a| a.key() != key).collect();
    let was_active = active().map(|s| s.account.key() == key).unwrap_or(false);
    let next = if was_active { remaining.first().cloned() } else { active().map(|s| s.account.clone()) };
    if !persist_for_sure(remaining, next.as_ref().map(|a| a.key())) {
        return Err(());
    }
    if was_active {
        set_active(None);
        if let Some(n) = &next {
            activate(n, None).await;
        }
    }
    let mut say = vec![];
    if !delete_token(key).await && !gone.as_ref().is_some_and(|a| a.is_local()) {
        delete_later();
        say.push(t("The keyring didn't answer, so your login is still in it. MemoCtrl deletes it as soon as the keyring answers.").to_string());
    }
    db::delete_account(key);
    files::delete_account_files(key);
    prefs::clear_draft(key);
    if accounts().is_empty() {
        crate::data::forget_unreadable();
    }
    if let Some((acc, token)) = gone.zip(token)
        && let Some(id) = acc.token_id.clone()
    {
        let c = client_for(acc.api, &acc.host, Some(token), &acc.remote_identifier, acc.server_version.clone());
        if let Ok(Err(e @ ApiError::Api { .. })) = tokio::time::timeout(std::time::Duration::from_secs(5), c.revoke_token(&id)).await
            && e.status() == 0
        {
            say.push(e.to_string());
        }
    }
    Ok(say)
}

fn replace_account(updated: Account) {
    let list: Vec<Account> = accounts().into_iter().map(|a| if a.key() == updated.key() { updated.clone() } else { a }).collect();
    persist(list, active_key());
    let cur = active();
    if let Some(s) = cur {
        if s.account.key() == updated.key() && s.account != updated {
            *ACTIVE.write().unwrap() = Some(Arc::new(Session { account: updated, token: s.token.clone(), repo: s.repo.clone() }));
            crate::events::send(crate::events::Event::Session);
        }
    }
}

/// Remembers that the user chose to sync with a server version newer than the app knows.
pub fn accept_version(version: &str) {
    if let Some(s) = active() {
        let mut a = s.account.clone();
        if !a.accepted_versions.iter().any(|v| v == version) {
            a.accepted_versions.push(version.into());
        }
        replace_account(a);
    }
}

/// Keeps the saved account's name, default visibility and picture in step with the server.
pub fn on_user_synced(key: &str, user: &User) {
    let Some(acc) = accounts().into_iter().find(|a| a.key() == key) else { return };
    let mut u = acc.clone();
    u.display_name = user.name.clone();
    u.default_visibility = user.default_visibility;
    u.avatar_url = user.avatar_url.clone();
    u.start_date_epoch_second = user.start_date / 1000;
    if u != acc {
        replace_account(u);
    }
}

/// What the version check before a sync decided.
pub enum SyncCheck {
    Allowed,
    /// No sync. The message is None for automatic syncs, which stay quiet.
    Blocked(Option<String>),
    NeedsConfirmation(String, String),
}

/// Whether syncing is safe with the server's current version. Automatic syncs never ask.
pub async fn check_sync(automatic: bool, allow_version: Option<&str>) -> SyncCheck {
    let Some(s) = active() else { return SyncCheck::Blocked(None) };
    if s.account.is_local() {
        return SyncCheck::Allowed;
    }
    let version = match s.remote().server_version().await {
        Ok(v) => v,
        Err(_) => return if automatic { SyncCheck::Blocked(None) } else { SyncCheck::Allowed },
    };
    if Some(&version) != s.account.server_version.as_ref() {
        let mut a = s.account.clone();
        a.server_version = Some(version.clone());
        replace_account(a);
    }
    match verdict(s.account.api, &version) {
        Verdict::Supported => SyncCheck::Allowed,
        Verdict::TooOld => SyncCheck::Blocked((!automatic).then(|| f("This server runs Memos {version}. MemoCtrl works with {supported}.", &[("version", &version), ("supported", &supported_text())]))),
        Verdict::Newer => {
            if s.account.accepted_versions.contains(&version) || Some(version.as_str()) == allow_version {
                SyncCheck::Allowed
            } else if automatic {
                SyncCheck::Blocked(None)
            } else {
                let msg = f("Your server runs Memos {version}, newer than MemoCtrl was made for ({supported}). Syncing anyway could mix up changes that haven't synced yet. Check the release notes first.", &[("version", &version), ("supported", &supported_text())]);
                SyncCheck::NeedsConfirmation(version, msg)
            }
        }
    }
}

/// A quiet sync (start-up, coming back to the app, live updates, background). Errors go to the sync status.
pub fn sync_in_background() {
    let Some(s) = active() else { return };
    if s.account.is_local() {
        return;
    }
    crate::rt::rt().spawn(async move {
        if matches!(check_sync(true, None).await, SyncCheck::Allowed) {
            let _ = s.repo.sync().await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::fake_keyring::with;

    #[tokio::test]
    async fn a_silent_keyring_is_not_signed_out() {
        assert_eq!(token_of("test:alice").await, Ok(None));
        assert!(write_token("test:alice", "token-1").await);
        with(|k| (k.silent, k.writes) = (true, 0));
        assert_eq!(token_of("test:alice").await, Err(()));
        assert!(!write_token("test:alice", "token-2").await);
        // It answers again: the same token, and nothing was written or remembered meanwhile.
        with(|k| k.silent = false);
        assert_eq!(token_of("test:alice").await, Ok(Some("token-1".into())));
        assert_eq!(with(|k| k.writes), 0);
    }

    #[tokio::test]
    async fn a_login_left_in_a_silent_keyring_goes_later() {
        for k in ["test:bob", "test:carol"] {
            assert!(write_token(k, "token-1").await);
        }
        with(|k| k.silent = true);
        assert!(!delete_token("test:bob").await && !delete_token("test:carol").await);
        assert!(!delete_left().await);
        with(|k| k.silent = false);
        assert_eq!(left(), ["test:bob", "test:carol"]);
        // Carol signs in again: the new login isn't one to delete.
        assert!(store_token("test:carol", "token-2").await.is_ok());
        assert!(delete_left().await && left().is_empty());
        assert_eq!(stored_token("test:bob").await, Ok(None));
        assert_eq!(stored_token("test:carol").await, Ok(Some("token-2".into())));
    }
}
