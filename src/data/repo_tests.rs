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
    fail_look: bool,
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
    let (mut code, mut lost) = (200, false);
    let missing = json!({"code": 5, "message": "memo not found"});
    let own_id = |g: &mut Srv, key: &str| {
        g.next += 1;
        let sent = query.split('&').find_map(|q| q.strip_prefix(key)).map(str::to_string);
        assert!(sent.as_ref().is_some_and(|i| i.len() == 32 && i.bytes().all(|b| b.is_ascii_alphanumeric())), "{query}");
        sent.filter(|_| !g.old).unwrap_or(format!("srv{}", g.next))
    };
    let rest = path.strip_prefix("/api/v1/").unwrap_or(path);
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
            m.clone()
        }
        ("DELETE", p) => {
            g.memos.retain(|m| m["name"] != p);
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

fn push(r: &Arc<Repo>, id: &str) -> bool {
    crate::rt::rt().block_on(r.push_local_memo(id, false))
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
        for m in &before {
            assert!(g.memos.contains(m), "{m}");
        }
        assert_eq!(g.memos.len(), 4, "the change is a memo of its own");
    }
    let mut t = here(&r);
    t.sort();
    assert_eq!(t, ["Changed", "Changed here", "Plain", "Untouched"]);
    assert_eq!(db::memo_resources(&untouched, &r.account_key).len(), 1);
    // From now on a change goes there as always.
    edit(&r, &untouched, |m| (m.content, m.needs_sync) = ("Changed later".into(), true));
    assert!(sync(&r));
    assert_eq!(s.lock().unwrap().memos.len(), 4);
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

/// Changed here (with a photo that isn't sent yet) and on the server: two memos, each with files of its own.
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
    let copy = db::all_for_sync(&r.account_key).into_iter().find(|m| m.content == "Garden, here").unwrap();
    let files = db::memo_resources(&copy.identifier, &r.account_key);
    assert!(files.len() == 1 && existing_local_file(&files[0]).is_some());
    // The other one goes: the photo stays with the copy.
    r.delete_memo(&id);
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
    assert_eq!(r.update_seen(&id, new("Garden, here"), &seen, true), Ok(true));
    assert_eq!(here(&r), ["Garden, here", "Garden, there"]);
    // The next keystroke goes on from its own text.
    let own = Seen { content: "Garden, here".into(), files: vec![] };
    assert_eq!(r.update_seen(&id, new("Garden, here."), &own, true), Ok(false));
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
    let s = Seen { content: "a\nb".into(), files: vec![] };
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
    assert_eq!(r.update_seen(&id, e.clone(), &seen, true), Ok(false));
    let there = db::memo_resources(&id, &r.account_key);
    assert_eq!(there.len(), 1);
    // Attached in the editor (it knows that one) and taken out again: gone, the other device's stays.
    file(&r, &id);
    let own = db::memo_resources(&id, &r.account_key).into_iter().find(|x| x.identifier != there[0].identifier).unwrap();
    let seen = Seen { files: vec![own.identifier.clone()], ..seen };
    assert_eq!(r.update_seen(&id, e, &seen, true), Ok(false));
    let left: Vec<String> = db::memo_resources(&id, &r.account_key).into_iter().map(|x| x.identifier).collect();
    assert_eq!(left, [there[0].identifier.clone()]);
    assert!(existing_local_file(&own).is_none());
}
