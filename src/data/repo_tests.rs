// SPDX-License-Identifier: GPL-3.0-only
//! Answers that get lost on the way: a memo or attachment never ends up on the server twice, equal ones
//! made on purpose or elsewhere stay apart, and nothing is overwritten. The server is a small Memos 0.26
//! stand-in in this process.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

use serde_json::{Value, json};

use super::*;
use crate::api::v1::MemosV1;

#[derive(Default)]
struct Srv {
    memos: Vec<Value>,
    files: Vec<Value>,
    next: i64,
    /// How many "create memo" requests to store without an answer, and how many to drop unstored.
    lose_memo: usize,
    drop_memo: usize,
    lose_file: usize,
    /// "Change memo" requests that are done without an answer.
    lose_patch: usize,
    patches: usize,
    fail_look: bool,
    /// Refuses every change of a memo; how often a file was asked for.
    refuse_patch: bool,
    file_looks: usize,
    /// Up to Memos 0.25: the ids the app sends are ignored.
    old: bool,
    creates: usize,
    /// An id in use that nobody is shown, and a memo that arrives just before the next "create".
    hidden: String,
    late: Option<(String, String)>,
    refused: usize,
    /// The list comes back empty, though the memos are there; a sign-in page answers every delete.
    empty_list: bool,
    page: bool,
    /// The server can't be reached: every request stays without an answer.
    away: bool,
    /// Deleting a file it doesn't have is an error, as on a real server.
    strict: bool,
    /// A proxy before the server that knows no such address.
    proxy: Option<Value>,
}
type S = Arc<Mutex<Srv>>;

fn time(s: i64) -> String {
    gtk::glib::DateTime::from_unix_utc(s).unwrap().format("%Y-%m-%dT%H:%M:%SZ").unwrap().to_string()
}

/// A memo as the server keeps it. Every change gives it another update time.
fn row(g: &mut Srv, id: &str, text: &str, visibility: &str) -> Value {
    g.next += 1;
    let at = time(now_ms() / 1000 + g.next);
    json!({"name": format!("memos/{id}"), "creator": "users/1", "content": text, "visibility": visibility, "pinned": false, "state": "NORMAL", "createTime": at, "updateTime": at, "attachments": []})
}

fn serve(c: TcpStream, s: &S) -> Option<()> {
    let mut r = BufReader::new(c.try_clone().ok()?);
    let mut first = String::new();
    r.read_line(&mut first).ok()?;
    let (mut len, mut chunked) = (0usize, false);
    loop {
        let mut l = String::new();
        r.read_line(&mut l).ok()?;
        let l = l.trim().to_ascii_lowercase();
        if l.is_empty() {
            break;
        }
        if let Some(n) = l.strip_prefix("content-length:") {
            len = n.trim().parse().ok()?;
        }
        chunked |= l.starts_with("transfer-encoding:") && l.contains("chunked");
    }
    let mut body = vec![0; len];
    if chunked {
        body.clear();
        loop {
            let mut l = String::new();
            r.read_line(&mut l).ok()?;
            let n = usize::from_str_radix(l.trim(), 16).ok()?;
            let mut b = vec![0; n + 2];
            r.read_exact(&mut b).ok()?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&b[..n]);
        }
    } else {
        r.read_exact(&mut body).ok()?;
    }
    let mut w = first.split_whitespace();
    let (method, path) = (w.next()?.to_string(), w.next()?.to_string());
    let (path, query) = path.split_once('?').unwrap_or((&path, ""));
    let js: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let mut g = s.lock().unwrap();
    if g.away {
        return None;
    }
    let (mut code, mut lost) = (200, false);
    let missing = json!({"code": 5, "message": "memo not found"});
    let own_id = |g: &mut Srv, key: &str| {
        g.next += 1;
        let sent = query.split('&').find_map(|q| q.strip_prefix(key)).map(str::to_string);
        assert!(sent.as_ref().is_some_and(|i| i.len() == 32 && i.bytes().all(|b| b.is_ascii_alphanumeric())), "{query}");
        sent.filter(|_| !g.old).unwrap_or(format!("srv{}", g.next))
    };
    let rest = path.strip_prefix("/api/v1/").unwrap_or(path);
    g.file_looks += usize::from(method == "GET" && rest.starts_with("attachments/"));
    let out = match (method.as_str(), rest) {
        ("GET", "instance/profile") => json!({"version": "0.26.0"}),
        ("GET", "auth/me") => json!({"user": {"name": "users/1", "username": "alice", "role": "USER"}}),
        ("GET", "memos") if g.empty_list => json!({}),
        ("DELETE", _) if g.page => {
            let mut c = c;
            return write!(c, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 20\r\nConnection: close\r\n\r\n<html>Sign in</html>").ok();
        }
        ("GET", "memos") => {
            let state = if query.contains("ARCHIVED") { "ARCHIVED" } else { "NORMAL" };
            json!({"memos": g.memos.iter().filter(|m| m["state"] == state).collect::<Vec<_>>()})
        }
        ("POST", "memos") => {
            g.creates += 1;
            if g.drop_memo > 0 {
                g.drop_memo -= 1;
                return None;
            }
            if let Some((id, text)) = g.late.take() {
                let m = row(&mut g, &id, &text, "PRIVATE");
                g.memos.push(m);
            }
            let id = own_id(&mut g, "memoId=");
            if id == g.hidden || g.memos.iter().any(|m| m["name"] == format!("memos/{id}")) {
                code = 409;
                g.refused += 1;
                json!({"code": 6, "message": "memo already exists"})
            } else {
                let mut m = row(&mut g, &id, js["content"].as_str()?, js["visibility"].as_str()?);
                m["createTime"] = js["createTime"].clone();
                m["attachments"] = js["attachments"].as_array()?.iter().filter_map(|a| g.files.iter().find(|f| f["name"] == a["name"]).cloned()).collect();
                g.memos.push(m.clone());
                lost = g.lose_memo > 0;
                g.lose_memo = g.lose_memo.saturating_sub(1);
                m
            }
        }
        ("POST", "attachments") => {
            let id = own_id(&mut g, "attachmentId=");
            let f = json!({"name": format!("attachments/{id}"), "filename": js["filename"], "type": js["type"], "size": "5", "createTime": time(now_ms() / 1000)});
            g.files.push(f.clone());
            lost = g.lose_file > 0;
            g.lose_file = g.lose_file.saturating_sub(1);
            f
        }
        ("GET", p) if g.proxy.is_some() && p.starts_with("memos/") => {
            code = 404;
            g.proxy.clone()?
        }
        ("GET", p) if g.fail_look && (p.starts_with("memos/") || p.starts_with("attachments/")) => {
            code = 500;
            json!({"message": "busy"})
        }
        ("GET", p) => match g.memos.iter().chain(&g.files).find(|m| m["name"] == p) {
            Some(m) => m.clone(),
            None => {
                code = 404;
                missing
            }
        },
        // A file it doesn't have: "not found" from Memos 0.27 on, an internal error on 0.25 and 0.26.
        ("PATCH", _) if g.refuse_patch => {
            code = 400;
            json!({"code": 3, "message": "content too long"})
        }
        ("PATCH", _) if js["attachments"].as_array().is_some_and(|a| a.iter().any(|a| !g.files.iter().any(|f| f["name"] == a["name"]))) => {
            g.refused += 1;
            code = if g.old { 500 } else { 404 };
            json!({"code": if g.old { 13 } else { 5 }, "message": "failed to set memo attachments: attachment not found"})
        }
        ("PATCH", p) => {
            g.next += 1;
            let at = time(now_ms() / 1000 + g.next);
            let files = g.files.clone();
            let m = g.memos.iter_mut().find(|m| m["name"] == p)?;
            for k in ["content", "visibility", "state", "pinned", "createTime"] {
                if !js[k].is_null() {
                    m[k] = js[k].clone();
                }
            }
            if let Some(a) = js["attachments"].as_array() {
                m["attachments"] = a.iter().filter_map(|a| files.iter().find(|f| f["name"] == a["name"]).cloned()).collect();
            }
            m["updateTime"] = json!(at);
            let m = m.clone();
            g.patches += 1;
            lost = g.lose_patch > 0;
            g.lose_patch = g.lose_patch.saturating_sub(1);
            m
        }
        ("DELETE", p) if g.strict && !g.memos.iter().chain(&g.files).any(|m| m["name"] == p) => {
            code = 500;
            json!({"code": 13, "message": "failed to delete attachment"})
        }
        ("DELETE", p) => {
            g.memos.retain(|m| m["name"] != p);
            g.files.retain(|f| f["name"] != p);
            json!({})
        }
        _ => {
            code = 404;
            missing
        }
    };
    if lost {
        return None;
    }
    let b = out.to_string();
    let mut c = c;
    write!(c, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len()).ok()
}

fn start() -> (S, Arc<Repo>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", l.local_addr().unwrap());
    let s: S = Arc::default();
    let s2 = s.clone();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let _ = serve(c, &s2);
        }
    });
    crate::api::allow_cleartext(&url);
    let repo = Repo::new(Remote::V1(Arc::new(MemosV1::new(&url, Some("t".into()), "users/1", Some("0.26.0".into())))), format!("memos:{url}:1"), User::default());
    (s, repo)
}

/// A memo written while offline: nothing is sent before the first sync.
fn note(r: &Arc<Repo>, text: &str) -> String {
    let now = now_ms();
    let id = uuid();
    db::insert_memo(&MemoEntity {
        identifier: id.clone(),
        remote_id: None,
        account_key: r.account_key.clone(),
        content: text.into(),
        date: now - 3_600_000,
        visibility: Visibility::Private,
        pinned: false,
        archived: false,
        needs_sync: true,
        is_deleted: false,
        last_modified: now,
        last_synced_at: None,
        location: None,
        resources: vec![],
    });
    id
}
fn edit(r: &Arc<Repo>, id: &str, f: impl FnOnce(&mut MemoEntity)) {
    let old = db::get_memo(id, &r.account_key).unwrap();
    let mut m = old.clone();
    f(&mut m);
    m.needs_sync = true;
    m.last_modified = next_last_modified(&old);
    db::insert_memo(&m);
}
fn sync(r: &Arc<Repo>) -> bool {
    crate::rt::rt().block_on(r.sync()).is_ok()
}
fn texts(s: &S) -> Vec<String> {
    let mut v: Vec<String> = s.lock().unwrap().memos.iter().map(|m| m["content"].as_str().unwrap().to_string()).collect();
    v.sort();
    v
}
fn here(r: &Arc<Repo>) -> Vec<String> {
    let mut v: Vec<String> = db::all_for_sync(&r.account_key).into_iter().filter(|m| !m.is_deleted).map(|m| m.content).collect();
    v.sort();
    v
}

fn saved(r: Result<Saved, String>) -> Option<bool> {
    r.ok().map(|s| s.second)
}
/// Another device changes the first memo on the server.
fn elsewhere(s: &S, f: impl FnOnce(&mut Value)) {
    let mut g = s.lock().unwrap();
    g.next += 100;
    let at = time(now_ms() / 1000 + g.next);
    f(&mut g.memos[0]);
    g.memos[0]["updateTime"] = json!(at);
}

fn push(r: &Arc<Repo>, id: &str) -> bool {
    crate::rt::rt().block_on(r.push_local_memo(id, false, true))
}

#[test]
fn a_lost_answer_makes_no_second_memo() {
    let (s, r) = start();
    note(&r, "Buy bread");
    s.lock().unwrap().lose_memo = 1;
    assert!(!sync(&r));
    assert!(sync(&r));
    assert_eq!((texts(&s), here(&r)), (vec!["Buy bread".to_string()], vec!["Buy bread".to_string()]));
    assert_eq!(r.status().unsynced, 0);
    assert!(sync(&r) && texts(&s).len() == 1);
}

#[test]
fn an_edit_after_the_lost_answer_updates_the_same_memo() {
    let (s, r) = start();
    let id = note(&r, "Buy bread");
    s.lock().unwrap().lose_memo = 1;
    assert!(!sync(&r));
    edit(&r, &id, |m| {
        m.content = "Buy bread and milk".into();
        m.pinned = true;
    });
    // Autosave pushes the memo by itself, without a sync.
    assert!(push(&r, &id));
    assert_eq!(texts(&s), ["Buy bread and milk"]);
    assert!(sync(&r));
    assert_eq!((texts(&s).len(), here(&r).len()), (1, 1));
    assert_eq!(s.lock().unwrap().memos[0]["pinned"], true);
}

#[test]
fn equal_notes_made_on_purpose_stay_two() {
    let (s, r) = start();
    note(&r, "Water the plants");
    note(&r, "Water the plants");
    s.lock().unwrap().lose_memo = 2;
    assert!(!sync(&r));
    assert!(sync(&r));
    assert_eq!((texts(&s).len(), here(&r).len()), (2, 2));
    // One answer lost, the other request never arrived.
    note(&r, "Feed the cat");
    note(&r, "Feed the cat");
    s.lock().unwrap().lose_memo = 1;
    assert!(!sync(&r));
    s.lock().unwrap().drop_memo = 1;
    sync(&r);
    assert!(sync(&r));
    assert_eq!((texts(&s).len(), here(&r).len()), (4, 4));
}

/// The first attempt never arrives, and the very same is written on another device at that moment. What is
/// typed here next must not end up in that one.
#[test]
fn an_equal_memo_from_elsewhere_is_left_alone() {
    for by_sync in [false, true] {
        let (s, r) = start();
        let id = note(&r, "Wi-Fi");
        s.lock().unwrap().drop_memo = 1;
        assert!(!sync(&r));
        {
            let mut g = s.lock().unwrap();
            let m = row(&mut g, "elsewhere", "Wi-Fi", "PRIVATE");
            g.memos.push(m);
        }
        edit(&r, &id, |m| m.content = "Wi-Fi of the neighbours".into());
        assert!(if by_sync { sync(&r) } else { push(&r, &id) });
        assert_eq!(texts(&s), ["Wi-Fi", "Wi-Fi of the neighbours"]);
        assert!(sync(&r));
        assert_eq!(here(&r), ["Wi-Fi", "Wi-Fi of the neighbours"]);
    }
}

/// It arrived, and was changed there before the phone knew: a conflict like any other, both stay.
#[test]
fn changed_on_the_server_before_it_was_known() {
    for (by_sync, edited) in [(false, true), (true, true), (true, false), (false, false)] {
        let (s, r) = start();
        let id = note(&r, "List");
        s.lock().unwrap().lose_memo = 1;
        assert!(!sync(&r));
        {
            let mut g = s.lock().unwrap();
            g.memos[0]["content"] = json!("List: eggs");
            g.memos[0]["updateTime"] = json!(time(now_ms() / 1000 + 99));
        }
        if edited {
            edit(&r, &id, |m| m.content = "List: flour".into());
        }
        assert!(if by_sync { sync(&r) } else { push(&r, &id) });
        assert!(sync(&r));
        let both = ["List", if edited { "List: flour" } else { "List" }][1];
        let mut want = vec![both.to_string(), "List: eggs".to_string()];
        want.sort();
        assert_eq!((texts(&s), here(&r)), (want.clone(), want), "sync {by_sync}, edited {edited}");
        assert_eq!(r.status().unsynced, 0);
    }
}

#[test]
fn an_unanswered_look_up_creates_nothing() {
    let (s, r) = start();
    let id = note(&r, "Buy bread");
    s.lock().unwrap().lose_memo = 1;
    assert!(!sync(&r));
    s.lock().unwrap().fail_look = true;
    assert!(!push(&r, &id));
    assert_eq!(s.lock().unwrap().creates, 1);
    s.lock().unwrap().fail_look = false;
    assert!(sync(&r));
    assert_eq!((texts(&s).len(), here(&r).len()), (1, 1));
}

/// The first attempt is only slow: it lands between the look-up and the second attempt, which the server
/// refuses with "already exists". That isn't "wasn't done": it's looked up at the next one.
#[test]
fn already_exists() {
    let (s, r) = start();
    let id = note(&r, "Buy bread");
    s.lock().unwrap().drop_memo = 1;
    assert!(!push(&r, &id));
    let own = db::sent(&id).unwrap().id;
    s.lock().unwrap().late = Some((own.clone(), "Buy bread".into()));
    assert!(!push(&r, &id));
    assert_eq!((s.lock().unwrap().refused, db::sent(&id).unwrap().id == own), (1, true));
    assert!(push(&r, &id) && sync(&r));
    assert_eq!((texts(&s), here(&r).len()), (vec!["Buy bread".to_string()], 1));
    assert_eq!(s.lock().unwrap().memos[0]["name"], format!("memos/{own}"));
}

/// In use by something that can't be seen: the memo still gets there, under a new id.
#[test]
fn an_id_that_is_in_use() {
    let (s, r) = start();
    let id = note(&r, "Buy bread");
    s.lock().unwrap().drop_memo = 1;
    assert!(!push(&r, &id));
    s.lock().unwrap().hidden = db::sent(&id).unwrap().id;
    assert!(!push(&r, &id));
    assert_eq!(s.lock().unwrap().refused, 1);
    assert!(push(&r, &id));
    assert_eq!((texts(&s), r.status().unsynced), (vec!["Buy bread".to_string()], 0));
}

/// Up to Memos 0.25 the server has ids of its own: sent again, and at worst there are two.
#[test]
fn an_older_server_keeps_everything() {
    let (s, r) = start();
    s.lock().unwrap().old = true;
    let id = note(&r, "Buy bread");
    s.lock().unwrap().lose_memo = 1;
    assert!(!push(&r, &id));
    edit(&r, &id, |m| m.content = "Buy bread and milk".into());
    assert!(push(&r, &id));
    assert!(sync(&r));
    assert_eq!((texts(&s), here(&r).len()), (vec!["Buy bread".to_string(), "Buy bread and milk".to_string()], 2));
}

/// A file next to a memo, as if it had been picked while offline.
fn file(r: &Arc<Repo>, memo: &str) {
    let id = uuid();
    let f = std::env::temp_dir().join(format!("memoctrl-lost-{id}.txt"));
    std::fs::write(&f, b"hello").unwrap();
    let uri = files::save_file(&r.account_key, &f, &format!("{id}_a.txt")).unwrap();
    let _ = std::fs::remove_file(&f);
    db::insert_resource(&ResourceEntity { identifier: id, remote_id: None, account_key: r.account_key.clone(), date: now_ms(), filename: "a.txt".into(), uri: uri.clone(), local_uri: Some(uri), mime_type: Some("text/plain".into()), memo_id: Some(memo.into()) });
}

#[test]
fn an_attachment_whose_answer_got_lost() {
    // Of a new memo: first the file's answer gets lost, then the memo's.
    let (s, r) = start();
    let id = note(&r, "With a file");
    file(&r, &id);
    s.lock().unwrap().lose_file = 1;
    s.lock().unwrap().lose_memo = 1;
    assert!(!sync(&r) && !sync(&r) && sync(&r));
    let count = |s: &S| {
        let g = s.lock().unwrap();
        (g.memos.len(), g.files.len(), g.memos[0]["attachments"].as_array().unwrap().len())
    };
    assert_eq!(count(&s), (1, 1, 1));
    assert_eq!((here(&r).len(), db::memo_resources(&id, &r.account_key).len()), (1, 1));
    // One more of the same name and size on purpose, on the memo that is there now.
    file(&r, &id);
    edit(&r, &id, |_| {});
    s.lock().unwrap().lose_file = 1;
    assert!(!sync(&r) && sync(&r));
    assert_eq!(count(&s), (1, 2, 2));
    assert_eq!((here(&r).len(), db::memo_resources(&id, &r.account_key).len()), (1, 2));
    assert_eq!(r.status().unsynced, 0);
}

#[test]
fn deleted_before_the_answer_was_known() {
    let (s, r) = start();
    let id = note(&r, "Buy bread");
    s.lock().unwrap().lose_memo = 1;
    assert!(!sync(&r));
    edit(&r, &id, |m| m.is_deleted = true);
    assert!(sync(&r));
    // In doubt nothing goes from the server: it's a memo again, once.
    assert_eq!((texts(&s).len(), here(&r).len()), (1, 1));
}

/// Rows of memos.json that couldn't be read are gone on the phone only: nothing on the server is deleted or
/// written over because of them.
#[test]
fn a_sync_after_rows_were_lost() {
    let (s, r) = start();
    let (untouched, changed, edited_elsewhere) = (note(&r, "Untouched"), note(&r, "Changed"), note(&r, "Plain"));
    for id in [&untouched, &changed] {
        file(&r, id);
    }
    assert!(sync(&r));
    let before = s.lock().unwrap().memos.clone();
    assert_eq!(before.iter().filter(|m| m["attachments"].as_array().unwrap().len() == 1).count(), 2);
    edit(&r, &changed, |m| (m.content, m.needs_sync) = ("Changed here".into(), true));
    // Lost: one memo's row, and the attachments of the others.
    db::lose(&r.account_key, |m| m == edited_elsewhere, |r| r.memo_id.as_deref() == Some(&changed) || r.memo_id.as_deref() == Some(&untouched));
    // The change can't go to the server by itself: that would take the attachment away there.
    assert!(push(&r, &changed));
    assert_eq!(s.lock().unwrap().memos, before);
    for _ in 0..2 {
        assert!(sync(&r));
        let g = s.lock().unwrap();
        for m in before.iter().filter(|m| m["content"] != "Changed") {
            assert!(g.memos.contains(m), "{m}");
        }
        // Its attachment is still there, though it wasn't known here any more.
        let m = g.memos.iter().find(|m| m["content"] == "Changed here").unwrap();
        assert_eq!((g.memos.len(), m["attachments"].as_array().unwrap().len()), (3, 1));
    }
    assert_eq!(here(&r), ["Changed here", "Plain", "Untouched"]);
    assert_eq!(db::memo_resources(&changed, &r.account_key).len(), 1);
    assert_eq!(db::memo_resources(&untouched, &r.account_key).len(), 1);
    // From now on a change goes there as always.
    edit(&r, &untouched, |m| (m.content, m.needs_sync) = ("Changed later".into(), true));
    assert!(sync(&r));
    assert_eq!(s.lock().unwrap().memos.len(), 3);
}

/// Every memo is gone here only when the server says so itself.
#[test]
fn an_empty_list_deletes_nothing() {
    let (s, r) = start();
    let id = note(&r, "Buy bread");
    note(&r, "Call the plumber");
    assert!(sync(&r));
    s.lock().unwrap().empty_list = true;
    assert!(sync(&r));
    assert_eq!(here(&r), ["Buy bread", "Call the plumber"]);
    // Changed here meanwhile: no second memo on the server.
    edit(&r, &id, |m| m.content = "Buy milk".into());
    let creates = s.lock().unwrap().creates;
    assert!(sync(&r) && s.lock().unwrap().creates == creates);
    // It can't be asked: they stay too, and it's told.
    s.lock().unwrap().fail_look = true;
    assert!(!sync(&r) && here(&r).len() == 2);
    {
        let mut g = s.lock().unwrap();
        (g.empty_list, g.fail_look) = (false, false);
    }
    assert!(sync(&r));
    assert_eq!(texts(&s), ["Buy milk", "Call the plumber"]);
    // Deleted elsewhere: gone here as well.
    s.lock().unwrap().memos.remove(0);
    assert!(sync(&r) && here(&r).len() == 1);
}

#[test]
fn a_sign_in_page_is_not_a_delete() {
    let (s, r) = start();
    let id = note(&r, "Buy bread");
    assert!(sync(&r));
    s.lock().unwrap().page = true;
    edit(&r, &id, |m| m.is_deleted = true);
    assert!(!push(&r, &id) && !sync(&r));
    assert!(db::get_memo(&id, &r.account_key).is_some_and(|m| m.is_deleted && m.needs_sync));
    s.lock().unwrap().page = false;
    assert!(sync(&r));
    assert!(texts(&s).is_empty() && db::get_memo(&id, &r.account_key).is_none());
}

#[test]
fn only_memos_own_not_found_counts() {
    let (s, r) = start();
    note(&r, "Buy bread");
    assert!(sync(&r));
    s.lock().unwrap().empty_list = true;
    // A page, a proxy's own words, and the web gateway of Memos for an address it doesn't know.
    let bare = |code: Value| json!({"code": code, "message": "Not Found"});
    for said in [json!("<html>Not Found</html>"), json!({"message": "Not Found"}), json!({"message": "memo not found"}), json!({"code": 404, "message": "no such page"}), json!({"code": 5}), bare(json!(5)), bare(json!("not_found"))] {
        s.lock().unwrap().proxy = Some(said.clone());
        assert!(!sync(&r) && here(&r) == ["Buy bread"], "{said}");
    }
    s.lock().unwrap().proxy = Some(json!({"code": 5, "message": "memo not found"}));
    assert!(sync(&r) && here(&r).is_empty());
}

/// The lock came on over changes in a memo that is deleted elsewhere before it's opened again.
#[test]
fn changes_kept_aside_outlive_their_memo() {
    let (s, r) = start();
    let id = note(&r, "Buy bread");
    assert!(sync(&r));
    let key = prefs::edit_key(&r.account_key, &id);
    prefs::save_draft(&key, &prefs::Draft { content: "Buy bread and milk".into(), ..Default::default() });
    s.lock().unwrap().memos.clear();
    assert!(sync(&r));
    assert_eq!(here(&r), ["Buy bread and milk"]);
    assert!(prefs::draft(&key).content.is_empty());
    assert!(sync(&r));
    assert_eq!((texts(&s), here(&r)), (vec!["Buy bread and milk".to_string()], vec!["Buy bread and milk".to_string()]));
}

fn until(what: &str, f: impl Fn() -> bool) {
    let started = std::time::Instant::now();
    while !f() {
        assert!(started.elapsed().as_secs() < 60, "{what}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// A draft keeps its files; posted, each is on the server once, and thrown away, none is.
#[test]
fn a_draft_keeps_its_files() {
    let (s, r) = start();
    let f = std::env::temp_dir().join(format!("memoctrl-draft-{}.ogg", uuid()));
    std::fs::write(&f, b"OggS").unwrap();
    let add = |name: &str| r.create_resource(name, Some("audio/ogg"), &f, None).unwrap().identifier;
    let on_server = || s.lock().unwrap().files.len();
    let files = vec![add("One.ogg"), add("Two.ogg")];
    prefs::save_draft(&r.account_key, &prefs::Draft { content: "Bread".into(), files: files.clone(), ..Default::default() });
    // Opened again: both are there, and posted they go along.
    let d = prefs::draft(&r.account_key);
    let again = r.draft_files(&d.files);
    assert_eq!(again.iter().map(|x| x.identifier.clone()).collect::<Vec<_>>(), files);
    let m = r.create_memo(&d.content, Visibility::Private, &again, false, None, None, false, false);
    prefs::clear_draft(&r.account_key);
    until("posted", || r.get_memo(&m.identifier).is_some_and(|m| !m.needs_sync));
    assert!(sync(&r));
    {
        let g = s.lock().unwrap();
        assert_eq!((g.files.len(), g.memos.len(), g.memos[0]["attachments"].as_array().unwrap().len()), (2, 1, 2));
    }
    // In a memo now: no draft's any more.
    assert!(r.draft_files(&files).is_empty());
    // Thrown away once it's on the server, and while it's still going there.
    let third = add("Three.ogg");
    until("uploaded", || db::get_resource(&third, &r.account_key).unwrap().remote_id.is_some());
    assert_eq!(on_server(), 3);
    r.delete_resource(&third);
    until("deleted", || on_server() == 2);
    for _ in 0..20 {
        r.delete_resource(&add("Four.ogg"));
    }
    assert!(sync(&r));
    until("none left", || on_server() == 2 && !r.status().syncing);
    // Sent, but the answer got lost.
    s.lock().unwrap().lose_file = 1;
    let fifth = add("Five.ogg");
    until("lost", || s.lock().unwrap().lose_file == 0 && !r.status().syncing);
    assert_eq!((on_server(), db::get_resource(&fifth, &r.account_key).unwrap().remote_id), (3, None));
    r.delete_resource(&fifth);
    until("deleted too", || on_server() == 2);
    let _ = std::fs::remove_file(&f);
}

/// The server gives whole seconds: files of the same one don't change places each time.
#[test]
fn files_of_the_same_second_keep_their_order() {
    let (_s, r) = start();
    let id = note(&r, "Walk");
    for n in [3, 1, 5, 2, 4] {
        db::insert_resource(&ResourceEntity { identifier: uuid(), remote_id: None, account_key: r.account_key.clone(), date: 1000, filename: format!("{n}.jpg"), uri: String::new(), local_uri: None, mime_type: None, memo_id: Some(id.clone()) });
    }
    let names: Vec<String> = db::memo_resources(&id, &r.account_key).into_iter().map(|x| x.filename).collect();
    assert_eq!(names, ["1.jpg", "2.jpg", "3.jpg", "4.jpg", "5.jpg"]);
}

#[test]
fn two_drafts_become_one() {
    let d = |c: &str, files: &[&str]| prefs::Draft { content: c.into(), files: files.iter().map(|x| x.to_string()).collect(), ..Default::default() };
    assert_eq!(d("a", &["1"]).and(d("b", &["2"])), d("a\n\nb", &["1", "2"]));
    assert_eq!(d("", &["1"]).and(d("b", &[])), d("b", &["1"]));
    assert_eq!(d("", &[]).and(d("b", &["2"])), d("b", &["2"]));
}

/// The same with a file that was added to it: it goes along.
#[test]
fn a_file_kept_aside_outlives_its_memo() {
    let (s, r) = start();
    let id = note(&r, "Buy bread");
    assert!(sync(&r));
    let f = std::env::temp_dir().join(format!("memoctrl-aside-{}.ogg", uuid()));
    std::fs::write(&f, b"OggS").unwrap();
    // One is on the server already (the upload starts as soon as a file is added), one perhaps not yet.
    let first = r.create_resource("Voice.ogg", Some("audio/ogg"), &f, None).unwrap().identifier;
    let started = std::time::Instant::now();
    while db::get_resource(&first, &r.account_key).unwrap().remote_id.is_none() {
        assert!(started.elapsed().as_secs() < 60);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let second = r.create_resource("List.ogg", Some("audio/ogg"), &f, None).unwrap().identifier;
    let _ = std::fs::remove_file(&f);
    let key = prefs::edit_key(&r.account_key, &id);
    let d = prefs::Draft { content: "Buy bread and milk".into(), files: vec![first.clone(), second.clone()], ..Default::default() };
    prefs::save_draft(&key, &d);
    assert_eq!(prefs::draft(&key), d);
    s.lock().unwrap().memos.clear();
    assert!(sync(&r));
    assert_eq!(here(&r), ["Buy bread and milk"]);
    for x in [first, second] {
        let new = db::get_resource(&x, &r.account_key).and_then(|x| x.memo_id).unwrap();
        assert_eq!(r.get_memo(&new).unwrap().content, "Buy bread and milk");
    }
    // A memo that is only a file.
    let id = note(&r, "");
    assert!(sync(&r));
    std::fs::write(&f, b"OggS").unwrap();
    let third = r.create_resource("Third.ogg", Some("audio/ogg"), &f, None).unwrap().identifier;
    let _ = std::fs::remove_file(&f);
    prefs::save_draft(&prefs::edit_key(&r.account_key, &id), &prefs::Draft { files: vec![third.clone()], ..Default::default() });
    s.lock().unwrap().memos.clear();
    assert!(sync(&r));
    assert!(db::get_resource(&third, &r.account_key).unwrap().memo_id.is_some_and(|m| m != id));
    // Only a file, no text: that is no empty draft.
    prefs::save_draft(&key, &prefs::Draft { files: vec!["x".into()], ..Default::default() });
    assert!(!prefs::draft(&key).is_empty());
    prefs::clear_draft(&key);
    assert!(prefs::draft(&key).is_empty());
}

/// A photo added to a memo that is deleted elsewhere before it's uploaded: it isn't on the server, so the memo
/// is sent as a new one, with it.
#[test]
fn a_file_not_yet_uploaded_keeps_its_memo() {
    let (s, r) = start();
    let id = note(&r, "Garden");
    assert!(sync(&r));
    s.lock().unwrap().memos.clear();
    let f = std::env::temp_dir().join(format!("memoctrl-photo-{}.txt", uuid()));
    std::fs::write(&f, b"hello").unwrap();
    // (As the editor adds it: also with autosave off.)
    let a = r.create_resource("a.txt", Some("text/plain"), &f, Some(&id)).unwrap();
    let _ = std::fs::remove_file(&f);
    assert!(db::get_memo(&id, &r.account_key).unwrap().needs_sync);
    assert!(sync(&r));
    assert!(existing_local_file(&db::get_resource(&a.identifier, &r.account_key).unwrap()).is_some());
    let g = s.lock().unwrap();
    assert_eq!((g.memos.len(), g.files.len(), g.memos[0]["attachments"].as_array().unwrap().len()), (1, 1, 1));
}

/// The memo was deleted elsewhere, and Memos deletes its files with it: changed here, both are there again.
#[test]
fn a_photo_that_went_with_its_memo_goes_up_again() {
    // 0: the file went too; 1: it is still there; 2: the server didn't say; 3: it went, and no copy is here.
    for case in 0..4 {
        let (s, r) = start();
        let id = note(&r, "Holiday");
        file(&r, &id);
        assert!(sync(&r));
        let old = db::memo_resources(&id, &r.account_key)[0].clone();
        edit(&r, &id, |m| m.content = "Holiday, day two".into());
        {
            let mut g = s.lock().unwrap();
            g.memos.clear();
            if case != 1 {
                g.files.clear();
            }
        }
        if case == 2 {
            // Nothing is sent and nothing lost here; the next sync finishes it.
            s.lock().unwrap().fail_look = true;
            assert!(!sync(&r));
            assert!(s.lock().unwrap().memos.is_empty());
            assert!(existing_local_file(&db::memo_resources(&id, &r.account_key)[0]).is_some());
            s.lock().unwrap().fail_look = false;
        }
        if case == 3 {
            delete_local_file(&old);
        }
        assert!(sync(&r) && sync(&r), "{case}");
        assert_eq!(here(&r), ["Holiday, day two"], "{case}");
        let files = db::memo_resources(&id, &r.account_key);
        let g = s.lock().unwrap();
        let there = g.memos[0]["attachments"].as_array().unwrap().len();
        let n = usize::from(case != 3);
        assert_eq!((g.memos.len(), g.files.len(), there, files.len()), (1, n, n, n), "{case}");
        assert!(files.iter().all(|f| existing_local_file(f).is_some()), "{case}");
        assert_eq!(files.first().is_some_and(|f| f.remote_id == old.remote_id), case == 1, "{case}");
    }
}

/// The memo is still there and only one of its two files is gone: the server refuses the change that names it.
#[test]
fn a_photo_gone_from_a_memo_that_is_still_there() {
    // With a copy here (Memos 0.27 on, then 0.25), without one, and a server that doesn't say which it is.
    for (old, copy, silent) in [(false, true, false), (true, true, false), (false, false, false), (false, true, true)] {
        let (s, r) = start();
        s.lock().unwrap().old = old;
        let id = note(&r, "Holiday");
        file(&r, &id);
        file(&r, &id);
        assert!(sync(&r));
        let gone = db::memo_resources(&id, &r.account_key)[0].clone();
        {
            let mut g = s.lock().unwrap();
            let name = json!(gone.remote_id.clone().unwrap());
            g.files.retain(|f| f["name"] != name);
            g.memos[0]["attachments"].as_array_mut().unwrap().retain(|f| f["name"] != name);
        }
        if !copy {
            delete_local_file(&gone);
        }
        edit(&r, &id, |m| m.content = "Holiday, day two".into());
        if silent {
            // Nothing is lost here meanwhile, and it goes on by itself once the server answers.
            s.lock().unwrap().fail_look = true;
            assert!(!sync(&r));
            assert_eq!(db::memo_resources(&id, &r.account_key).len(), 2);
            assert_eq!(texts(&s), ["Holiday"]);
            s.lock().unwrap().fail_look = false;
        }
        assert!(sync(&r) && sync(&r), "{old} {copy}");
        assert_eq!((texts(&s), here(&r)), (vec!["Holiday, day two".to_string()], vec!["Holiday, day two".to_string()]));
        let files = db::memo_resources(&id, &r.account_key);
        let g = s.lock().unwrap();
        let n = if copy { 2 } else { 1 };
        assert_eq!((g.files.len(), g.memos[0]["attachments"].as_array().unwrap().len(), files.len()), (n, n, n), "{old} {copy}");
        assert_eq!(files.iter().filter(|f| existing_local_file(f).is_some()).count(), n);
        assert_eq!(g.refused, if silent { 2 } else { 1 }, "asked once");
    }
}

/// Refused for another reason: the files are asked for once, not at every sync.
#[test]
fn a_refusal_about_something_else_asks_once() {
    let (s, r) = start();
    let id = note(&r, "Holiday");
    file(&r, &id);
    assert!(sync(&r));
    edit(&r, &id, |m| m.content = "Holiday, day two".into());
    s.lock().unwrap().refuse_patch = true;
    assert!(!sync(&r));
    let looks = s.lock().unwrap().file_looks;
    assert!(!sync(&r) && !sync(&r));
    assert_eq!((looks, s.lock().unwrap().file_looks), (1, 1));
    assert_eq!(db::memo_resources(&id, &r.account_key).len(), 1);
    s.lock().unwrap().refuse_patch = false;
    assert!(sync(&r));
    assert_eq!(texts(&s), ["Holiday, day two"]);
}

/// Changed here (with a photo that isn't sent yet) and on the server: two memos, and what is here stays in the memo with its files.
#[test]
fn a_conflict_keeps_the_photo_that_was_not_sent() {
    let (s, r) = start();
    let id = note(&r, "Garden");
    assert!(sync(&r));
    file(&r, &id);
    edit(&r, &id, |m| m.content = "Garden, here".into());
    {
        let mut g = s.lock().unwrap();
        g.next += 100;
        let at = time(now_ms() / 1000 + g.next);
        (g.memos[0]["content"], g.memos[0]["updateTime"]) = (json!("Garden, there"), json!(at));
    }
    assert!(sync(&r));
    assert_eq!(here(&r), ["Garden, here", "Garden, there"]);
    assert_eq!(db::get_memo(&id, &r.account_key).unwrap().content, "Garden, here");
    let files = db::memo_resources(&id, &r.account_key);
    assert!(files.len() == 1 && existing_local_file(&files[0]).is_some());
    // The other one goes: the photo stays.
    let other = db::all_for_sync(&r.account_key).into_iter().find(|m| m.content == "Garden, there").unwrap();
    r.delete_memo(&other.identifier);
    assert!(sync(&r) && existing_local_file(&files[0]).is_some());
    let g = s.lock().unwrap();
    assert_eq!((g.memos.len(), g.memos[0]["attachments"].as_array().unwrap().len()), (1, 1));
}

/// The editor started from an older text: what another device wrote meanwhile becomes a second memo, once.
#[test]
fn a_text_written_elsewhere_meanwhile_is_not_overwritten() {
    let (s, r) = start();
    let id = note(&r, "Garden");
    assert!(sync(&r));
    let seen = Seen::of(&r.get_memo(&id).unwrap());
    {
        let mut g = s.lock().unwrap();
        g.next += 100;
        let at = time(now_ms() / 1000 + g.next);
        (g.memos[0]["content"], g.memos[0]["updateTime"]) = (json!("Garden, there"), json!(at));
    }
    assert!(sync(&r));
    assert_eq!(here(&r), ["Garden, there"]);
    let new = |t: &str| MemoEdit { content: Some(t.into()), ..Default::default() };
    assert_eq!(saved(r.update_seen(&id, new("Garden, here"), &seen, true)), Some(true));
    assert_eq!(here(&r), ["Garden, here", "Garden, there"]);
    // The next keystroke goes on from its own text.
    let own = Seen { content: "Garden, here".into(), files: vec![], visibility: None };
    assert_eq!(saved(r.update_seen(&id, new("Garden, here."), &own, true)), Some(false));
    assert!(sync(&r));
    let mut there: Vec<String> = s.lock().unwrap().memos.iter().map(|m| m["content"].as_str().unwrap().to_string()).collect();
    there.sort();
    assert_eq!(there, ["Garden, here.", "Garden, there"]);
    // Gone meanwhile: the editor keeps the text as a new memo itself.
    r.delete_memo(&id);
    assert!(sync(&r));
    assert!(r.update_seen(&id, new("x"), &own, true).is_err());
}

#[test]
fn only_another_text_counts_as_overtaken() {
    let s = Seen { content: "a\nb".into(), files: vec![], visibility: None };
    assert!(!s.overtaken("a\r\nb\n", "new") && !s.overtaken("new ", "new") && !s.overtaken(" ", "new"));
    assert!(s.overtaken("a\nc", "new"));
}

/// A file another device added to the memo stays when the editor, which didn't know it, saves.
#[test]
fn a_file_added_elsewhere_stays() {
    let (_s, r) = start();
    let id = note(&r, "Garden");
    file(&r, &id);
    let seen = Seen::of(&r.get_memo(&id).unwrap());
    file(&r, &id);
    let e = MemoEdit { content: Some("Garden".into()), resources: Some(vec![]), ..Default::default() };
    assert_eq!(saved(r.update_seen(&id, e.clone(), &seen, true)), Some(false));
    let there = db::memo_resources(&id, &r.account_key);
    assert_eq!(there.len(), 1);
    // Attached in the editor (it knows that one) and taken out again: gone, the other device's stays.
    file(&r, &id);
    let own = db::memo_resources(&id, &r.account_key).into_iter().find(|x| x.identifier != there[0].identifier).unwrap();
    let seen = Seen { files: vec![own.identifier.clone()], ..seen };
    assert_eq!(saved(r.update_seen(&id, e, &seen, true)), Some(false));
    let left: Vec<String> = db::memo_resources(&id, &r.account_key).into_iter().map(|x| x.identifier).collect();
    assert_eq!(left, [there[0].identifier.clone()]);
    assert!(existing_local_file(&own).is_none());
}

/// Autosave on this phone, a change on another device in between: the push asks the server first, also without a sync.
#[test]
fn a_push_by_itself_overwrites_nothing() {
    let (s, r) = start();
    let id = note(&r, "Garden");
    assert!(sync(&r));
    elsewhere(&s, |m| m["content"] = json!("Garden, there"));
    edit(&r, &id, |m| m.content = "Garden, here".into());
    // No answer: nothing is sent.
    s.lock().unwrap().fail_look = true;
    assert!(!push(&r, &id) && texts(&s) == ["Garden, there"]);
    s.lock().unwrap().fail_look = false;
    assert!(push(&r, &id));
    assert_eq!(texts(&s), ["Garden, here", "Garden, there"]);
    // What is here stayed in the memo, here and there.
    assert_eq!(db::get_memo(&id, &r.account_key).unwrap().content, "Garden, here");
    assert_eq!(s.lock().unwrap().memos[0]["content"], "Garden, here");
    assert!(sync(&r));
    assert_eq!((texts(&s).len(), here(&r).len(), r.status().unsynced), (2, 2, 0));
}

/// The server has the text from here although its answer got lost, once or several times.
#[test]
fn a_change_whose_answer_got_lost_makes_no_second_memo() {
    for by_sync in [false, true] {
        let (s, r) = start();
        let id = note(&r, "Before");
        assert!(sync(&r));
        for t in ["X", "X and"] {
            edit(&r, &id, |m| m.content = t.into());
            s.lock().unwrap().lose_patch = 1;
            assert!(!if by_sync { sync(&r) } else { push(&r, &id) });
        }
        assert_eq!(texts(&s), ["X and"]);
        edit(&r, &id, |m| m.content = "X and Y".into());
        assert!(if by_sync { sync(&r) } else { push(&r, &id) });
        assert_eq!((texts(&s), here(&r)), (vec!["X and Y".to_string()], vec!["X and Y".to_string()]));
        // Written elsewhere after that: a second memo, once.
        elsewhere(&s, |m| m["content"] = json!("X"));
        edit(&r, &id, |m| m.content = "X and Y and Z".into());
        assert!(if by_sync { sync(&r) } else { push(&r, &id) });
        assert!(sync(&r));
        assert_eq!((texts(&s), here(&r)), (vec!["X".to_string(), "X and Y and Z".to_string()], vec!["X".to_string(), "X and Y and Z".to_string()]));
    }
}

/// A new memo whose answer got lost, and only who can see it was changed there since.
#[test]
fn a_new_memo_whose_answer_got_lost_makes_no_second_one_of_its_own_text() {
    let (s, r) = start();
    let id = note(&r, "List");
    s.lock().unwrap().lose_memo = 1;
    assert!(!sync(&r));
    elsewhere(&s, |m| m["visibility"] = json!("PUBLIC"));
    edit(&r, &id, |m| m.content = "List: flour".into());
    assert!(sync(&r));
    assert_eq!((texts(&s), here(&r)), (vec!["List: flour".to_string()], vec!["List: flour".to_string()]));
    assert_eq!(s.lock().unwrap().memos[0]["visibility"], "PRIVATE");
}

#[test]
fn the_stricter_visibility_counts() {
    use Visibility::*;
    let (s, r) = start();
    let id = note(&r, "Garden");
    edit(&r, &id, |m| m.visibility = Public);
    assert!(sync(&r));
    // Made private elsewhere, the text changed here.
    elsewhere(&s, |m| m["visibility"] = json!("PRIVATE"));
    edit(&r, &id, |m| m.content = "Garden, here".into());
    assert!(sync(&r));
    assert_eq!((texts(&s), db::get_memo(&id, &r.account_key).unwrap().visibility), (vec!["Garden, here".to_string()], Private));
    assert_eq!(s.lock().unwrap().memos[0]["visibility"], "PRIVATE");
    assert!([(Public, Private), (Private, Public)].iter().all(|(a, b)| stricter(*a, *b) == Private) && stricter(Protected, Space) == Space);
    // An editor that still shows the old choice doesn't undo it; one made in it counts, and of two the stricter one.
    let seen = |v| Seen { content: String::new(), files: vec![], visibility: v };
    assert_eq!(seen(Some(Public)).visibility(Public, Private), Private);
    assert_eq!(seen(Some(Public)).visibility(Protected, Public), Protected);
    assert_eq!(seen(Some(Public)).visibility(Protected, Private), Private);
    assert_eq!(seen(None).visibility(Public, Private), Public);
}

/// Attachments in a conflict: what another device added stays, what was taken out here doesn't come back.
#[test]
fn attachments_of_both_sides_in_a_conflict() {
    let (s, r) = start();
    let id = note(&r, "Garden");
    file(&r, &id);
    file(&r, &id);
    assert!(sync(&r));
    let out = db::memo_resources(&id, &r.account_key)[0].clone();
    let seen = Seen::of(&r.get_memo(&id).unwrap());
    let left: Vec<ResourceEntity> = seen_files(&r, &id).into_iter().filter(|x| x.identifier != out.identifier).collect();
    {
        let f = json!({"name": "attachments/fromthere", "filename": "b.txt", "type": "text/plain", "size": "5", "createTime": time(now_ms() / 1000)});
        s.lock().unwrap().files.push(f.clone());
        elsewhere(&s, |m| {
            m["attachments"].as_array_mut().unwrap().push(f);
            m["content"] = json!("Garden, there");
        });
    }
    assert!(r.update_seen(&id, MemoEdit { content: Some("Garden, here".into()), resources: Some(left), ..Default::default() }, &seen, true).is_ok());
    assert!(sync(&r));
    let names: Vec<String> = db::memo_resources(&id, &r.account_key).into_iter().filter_map(|x| x.remote_id).collect();
    assert!(names.len() == 2 && names.contains(&"attachments/fromthere".to_string()) && !names.contains(out.remote_id.as_ref().unwrap()), "{names:?}");
    let g = s.lock().unwrap();
    let of = |t: &str| g.memos.iter().find(|m| m["content"] == t).unwrap()["attachments"].as_array().unwrap().len();
    assert_eq!((g.memos.len(), of("Garden, here"), of("Garden, there")), (2, 2, 0));
}
fn seen_files(r: &Arc<Repo>, id: &str) -> Vec<ResourceEntity> {
    db::memo_resources(id, &r.account_key)
}

/// Deleted here and written on elsewhere: it comes back. After a push of its own whose answer got lost it doesn't.
#[test]
fn deleted_here_and_changed_there() {
    let (s, r) = start();
    let id = note(&r, "Garden");
    assert!(sync(&r));
    edit(&r, &id, |m| m.content = "Garden, here".into());
    s.lock().unwrap().lose_patch = 1;
    assert!(!push(&r, &id));
    edit(&r, &id, |m| m.is_deleted = true);
    assert!(push(&r, &id));
    assert!(texts(&s).is_empty() && here(&r).is_empty());
    let id = note(&r, "Garden");
    assert!(sync(&r));
    elsewhere(&s, |m| m["content"] = json!("Garden, there"));
    edit(&r, &id, |m| m.is_deleted = true);
    assert!(push(&r, &id));
    assert_eq!((texts(&s), here(&r)), (vec!["Garden, there".to_string()], vec!["Garden, there".to_string()]));
}

#[test]
fn the_first_known_text_stays_however_often_it_is_tried() {
    let (_s, r) = start();
    let id = note(&r, "Before");
    edit(&r, &id, |m| m.remote_id = Some("memos/x".into()));
    let mut m = db::get_memo(&id, &r.account_key).unwrap();
    m.needs_sync = false;
    db::insert_memo(&m);
    assert_eq!(db::on_server(&id), None);
    edit(&r, &id, |m| m.content = "new".into());
    for n in 0..500 {
        db::sending(&id, &format!("text {n}"));
    }
    let known = db::on_server(&id).unwrap();
    assert_eq!(known.texts.len(), 100);
    assert!(!loses_text("Before\r\n", "new", Some(&known)) && !loses_text("text 499", "new", Some(&known)) && !loses_text(" ", "new", None));
    assert!(loses_text("elsewhere", "new", Some(&known)) && loses_text("elsewhere", "new", None));
    // A file taken out while the answer was on its way stays out.
    db::taken_out(&id, ["a".to_string()]);
    let sent = db::sending(&id, "new");
    db::taken_out(&id, ["b".to_string()]);
    db::answered(&id, "new", &sent);
    assert_eq!(db::on_server(&id).unwrap(), db::OnServer { texts: vec![db::mark("new")], removed: vec!["b".into()] });
}

/// Taken out while the server can't be reached: it's deleted there at the next sync, with an id of the server as
/// well as after a lost answer.
#[test]
fn a_file_taken_out_without_the_server_goes_there_later() {
    let files = |s: &S| s.lock().unwrap().files.len();
    let (s, r) = start();
    s.lock().unwrap().strict = true;
    let id = note(&r, "With files");
    file(&r, &id);
    file(&r, &id);
    edit(&r, &id, |_| {});
    assert!(sync(&r));
    assert_eq!(files(&s), 2);
    s.lock().unwrap().away = true;
    let out = db::memo_resources(&id, &r.account_key)[0].identifier.clone();
    r.delete_resource(&out);
    until("the first try", || r.status().error.is_some() && !r.status().syncing);
    assert_eq!((files(&s), db::to_delete(&r.account_key).len()), (2, 1));
    s.lock().unwrap().away = false;
    assert!(sync(&r));
    assert_eq!((files(&s), db::to_delete(&r.account_key).len()), (1, 0));
    assert_eq!(s.lock().unwrap().memos[0]["attachments"].as_array().unwrap().len(), 1);

    // Sent without an answer, and taken out before that was known.
    file(&r, &id);
    edit(&r, &id, |_| {});
    s.lock().unwrap().lose_file = 1;
    assert!(!sync(&r));
    assert_eq!(files(&s), 2);
    s.lock().unwrap().away = true;
    let out = db::memo_resources(&id, &r.account_key).into_iter().find(|x| x.remote_id.is_none()).unwrap();
    assert!(db::take_out(&out, true));
    assert!(!sync(&r));
    assert_eq!(db::to_delete(&r.account_key).iter().map(|d| d.1).collect::<Vec<_>>(), [true]);
    s.lock().unwrap().away = false;
    assert!(sync(&r));
    assert_eq!((files(&s), db::to_delete(&r.account_key).len()), (1, 0));

    // One that the server doesn't have any more is done; one that is in use here stays; another account's wait.
    let used = db::memo_resources(&id, &r.account_key)[0].remote_id.clone().unwrap();
    db::must_delete("attachments/gone", &r.account_key);
    db::must_delete(&used, &r.account_key);
    db::must_delete("attachments/other", "memos:other:1");
    assert!(sync(&r));
    assert_eq!((files(&s), db::to_delete(&r.account_key).len(), db::to_delete("memos:other:1").len()), (1, 0, 1));
    db::delete_account("memos:other:1");
    assert!(db::to_delete("memos:other:1").is_empty());
}
