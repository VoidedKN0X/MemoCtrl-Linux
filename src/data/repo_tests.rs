// SPDX-License-Identifier: GPL-3.0-only
//! Answers that get lost on the way: a memo or attachment never ends up on the server twice, and two
//! equal ones made on purpose stay two. The server is a small Memos 0.21 stand-in in this process.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

use serde_json::{Value, json};

use super::*;
use crate::api::v0::MemosV0;

#[derive(Default)]
struct Srv {
    memos: Vec<Value>,
    files: Vec<Value>,
    next: i64,
    /// How many "create memo" requests to store without an answer, and how many to drop unstored.
    lose_memo: usize,
    drop_memo: usize,
    lose_file: usize,
    fail_list: bool,
    /// The server gives a new memo the time it arrives, whatever the app sends.
    own_time: bool,
    /// Its clock runs this far ahead (seconds).
    ahead: i64,
    no_date: bool,
    creates: usize,
}
type S = Arc<Mutex<Srv>>;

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
    let js: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let mut g = s.lock().unwrap();
    let now = now_ms() / 1000 + g.ahead;
    let (mut code, mut lost) = (200, false);
    let out = match (method.as_str(), path.as_str()) {
        ("GET", "/api/v1/user/me") => json!({"id": 1, "createdTs": 1, "username": "alice", "userSettingList": []}),
        ("GET", p) if p.starts_with("/api/v1/memo?") => {
            if g.fail_list {
                code = 500;
            }
            let row = if p.contains("ARCHIVED") { "ARCHIVED" } else { "NORMAL" };
            json!(g.memos.iter().filter(|m| m["rowStatus"] == row).collect::<Vec<_>>())
        }
        ("GET", "/api/v1/resource") => json!(g.files),
        ("POST", "/api/v1/memo") => {
            g.creates += 1;
            if g.drop_memo > 0 {
                g.drop_memo -= 1;
                return None;
            }
            g.next += 1;
            let at = if g.own_time { now } else { js["createdTs"].as_i64().unwrap_or(now) };
            let files: Vec<Value> = g.files.iter().filter(|f| js["resourceIdList"].as_array().is_some_and(|a| a.contains(&f["id"]))).cloned().collect();
            let m = json!({"id": g.next, "createdTs": at, "updatedTs": now, "creatorId": 1, "content": js["content"], "pinned": false, "rowStatus": "NORMAL", "visibility": js["visibility"], "resourceList": files});
            g.memos.push(m.clone());
            lost = g.lose_memo > 0;
            g.lose_memo = g.lose_memo.saturating_sub(1);
            m
        }
        ("PATCH", p) => {
            let id: i64 = p.rsplit('/').next()?.parse().ok()?;
            let files: Vec<Value> = g.files.iter().filter(|f| js["resourceIdList"].as_array().is_some_and(|a| a.contains(&f["id"]))).cloned().collect();
            let m = g.memos.iter_mut().find(|m| m["id"] == id)?;
            for k in ["content", "visibility", "rowStatus"] {
                if !js[k].is_null() {
                    m[k] = js[k].clone();
                }
            }
            if !js["resourceIdList"].is_null() {
                m["resourceList"] = json!(files);
            }
            m["updatedTs"] = json!(now);
            m.clone()
        }
        ("POST", p) if p.ends_with("/organizer") => {
            let id: i64 = p.split('/').nth(4)?.parse().ok()?;
            let m = g.memos.iter_mut().find(|m| m["id"] == id)?;
            m["pinned"] = js["pinned"].clone();
            m.clone()
        }
        ("POST", "/api/v1/resource/blob") => {
            g.next += 1;
            let f = json!({"id": g.next, "createdTs": now, "filename": "a.txt", "type": "text/plain", "size": 5});
            g.files.push(f.clone());
            lost = g.lose_file > 0;
            g.lose_file = g.lose_file.saturating_sub(1);
            f
        }
        ("DELETE", p) => {
            let id: i64 = p.rsplit('/').next()?.parse().ok()?;
            g.memos.retain(|m| m["id"] != id);
            json!(true)
        }
        _ => {
            code = 404;
            json!({"message": "not found"})
        }
    };
    if lost {
        return None;
    }
    let date = if g.no_date { String::new() } else { format!("Date: {}\r\n", gtk::glib::DateTime::from_unix_utc(now).unwrap().format("%a, %d %b %Y %H:%M:%S GMT").unwrap()) };
    let b = out.to_string();
    let mut c = c;
    write!(c, "HTTP/1.1 {code} X\r\n{date}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len()).ok()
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
    let repo = Repo::new(Remote::V0(MemosV0::new(&url, Some("t".into()))), format!("memos:{url}:1"), User::default());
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

#[test]
fn a_lost_answer_makes_no_second_memo() {
    for own_time in [false, true] {
        let (s, r) = start();
        s.lock().unwrap().own_time = own_time;
        note(&r, "Buy bread");
        s.lock().unwrap().lose_memo = 1;
        assert!(!sync(&r));
        assert!(sync(&r));
        assert_eq!((texts(&s), here(&r)), (vec!["Buy bread".to_string()], vec!["Buy bread".to_string()]), "own time {own_time}");
        assert_eq!(r.status().unsynced, 0);
        assert!(sync(&r) && texts(&s).len() == 1);
    }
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
    assert!(crate::rt::rt().block_on(r.push_local_memo(&id, false)));
    assert_eq!(texts(&s), ["Buy bread and milk"]);
    assert!(sync(&r));
    assert_eq!((texts(&s).len(), here(&r).len()), (1, 1));
    assert_eq!(s.lock().unwrap().memos[0]["pinned"], true);
}

#[test]
fn equal_notes_made_on_purpose_stay_two() {
    let (s, r) = start();
    s.lock().unwrap().own_time = true;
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

#[test]
fn an_older_or_other_memo_is_not_taken_for_it() {
    let (s, r) = start();
    let old = json!({"id": 900, "createdTs": now_ms() / 1000 - 90_000, "updatedTs": 1, "creatorId": 1, "content": "Buy bread", "pinned": false, "rowStatus": "NORMAL", "visibility": "PRIVATE", "resourceList": []});
    note(&r, "Buy bread");
    s.lock().unwrap().drop_memo = 1;
    assert!(!sync(&r));
    // Written on another device: long ago, and just now but public.
    let mut public = old.clone();
    public["id"] = json!(901);
    public["createdTs"] = json!(now_ms() / 1000);
    public["visibility"] = json!("PUBLIC");
    s.lock().unwrap().memos.extend([old, public]);
    assert!(sync(&r));
    assert_eq!((texts(&s).len(), here(&r).len()), (3, 3));
}

#[test]
fn an_unanswered_look_up_creates_nothing() {
    let (s, r) = start();
    let id = note(&r, "Buy bread");
    s.lock().unwrap().lose_memo = 1;
    assert!(!sync(&r));
    s.lock().unwrap().fail_list = true;
    assert!(!crate::rt::rt().block_on(r.push_local_memo(&id, false)));
    assert_eq!(s.lock().unwrap().creates, 1);
    s.lock().unwrap().fail_list = false;
    assert!(sync(&r));
    assert_eq!((texts(&s).len(), here(&r).len()), (1, 1));
}

#[test]
fn a_server_with_another_clock() {
    let (s, r) = start();
    {
        let mut g = s.lock().unwrap();
        g.own_time = true;
        g.ahead = 86_400;
    }
    note(&r, "Buy bread");
    s.lock().unwrap().lose_memo = 1;
    assert!(!sync(&r));
    assert!(sync(&r));
    assert_eq!((texts(&s).len(), here(&r).len()), (1, 1));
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
        (g.memos.len(), g.files.len(), g.memos[0]["resourceList"].as_array().unwrap().len())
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
