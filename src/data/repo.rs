// SPDX-License-Identifier: GPL-3.0-only
//! Offline-first memos for one account (SyncingRepository.kt). Every change is written to the phone
//! first and pushed to the server right after (or a moment later while autosave is typing); a full sync
//! pulls the server's memos and merges both sides. When both sides changed the same memo, the server's
//! version wins and yours is kept as a new memo, so nothing is lost.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::api::{ApiError, Location, MemoChange, Remote, RemoteMemo, RemoteResource, User, Visibility};
use crate::data::db::{self, MemoEntity, ResourceEntity};
use crate::data::{files, markdown, prefs};
use crate::events::{send, Event};
use crate::i18n::t;
use crate::util::{now_ms, uuid};

const MAX_RECONCILE_ATTEMPTS: usize = 5;
const SYNC_BATCH_SIZE: usize = 50;
const DEFERRED_PUSH_MS: u64 = 2000;

#[derive(Clone, Default, Debug)]
pub struct SyncStatus {
    pub syncing: bool,
    pub unsynced: usize,
    pub error: Option<String>,
}

/// What to change in a memo on the phone. `location: Some(None)` removes it.
#[derive(Default, Clone)]
pub struct MemoEdit {
    pub content: Option<String>,
    pub resources: Option<Vec<ResourceEntity>>,
    pub visibility: Option<Visibility>,
    pub pinned: Option<bool>,
    pub location: Option<Option<Location>>,
}

/// A memo as whoever changes it last saw it: its text, and the ids of its files.
#[derive(Clone, Debug)]
pub struct Seen {
    pub content: String,
    pub files: Vec<String>,
    /// Who can see it; None when that isn't being changed.
    pub visibility: Option<Visibility>,
}

/// What a save made of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Saved {
    /// Another device's text became a second memo.
    pub second: bool,
    /// Who can see the memo now.
    pub visibility: Visibility,
}

/// Whether the text of [theirs], the server's version of a memo that was changed here to [here], has to become a memo of
/// its own. Not when it is one the server got from here, or had before the change here.
fn loses_text(theirs: &str, here: &str, before: Option<&db::OnServer>) -> bool {
    let m = db::mark(theirs);
    !theirs.trim().is_empty() && m != db::mark(here) && !before.is_some_and(|b| b.texts.contains(&m))
}

/// The one that fewer people can see.
fn stricter(a: Visibility, b: Visibility) -> Visibility {
    let n = |v: &Visibility| match v {
        Visibility::Private => 0,
        Visibility::Space => 1,
        Visibility::Protected => 2,
        Visibility::Public => 3,
    };
    std::cmp::min_by_key(a, b, n)
}

impl Seen {
    pub fn of(m: &MemoEntity) -> Seen {
        Seen { content: m.content.clone(), files: m.resources.iter().map(|r| r.identifier.clone()).collect(), visibility: Some(m.visibility) }
    }

    /// Who can see it when [new] is saved here and it is [now] by now: a choice that wasn't touched here doesn't undo
    /// another device's.
    fn visibility(&self, new: Visibility, now: Visibility) -> Visibility {
        match self.visibility {
            Some(seen) if now != seen => if new == seen { now } else { stricter(new, now) },
            _ => new,
        }
    }

    /// Another device wrote something else in it since: not just the line ends or the space around it, which a
    /// server may change by itself.
    fn overtaken(&self, now: &str, new: &str) -> bool {
        let plain = |s: &str| s.replace("\r\n", "\n").trim().to_string();
        let now = plain(now);
        !now.is_empty() && now != plain(&self.content) && now != plain(new)
    }
}

pub struct Repo {
    pub remote: Remote,
    pub account_key: String,
    user: Mutex<User>,
    op: tokio::sync::Mutex<()>,
    status: Mutex<SyncStatus>,
    pending_error: Mutex<Option<String>>,
    deferred: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    closed: AtomicBool,
    /// A second memo was made of another device's text, and that isn't told yet.
    second: AtomicBool,
    /// Memos (as last changed) whose files the server was asked for after it refused them.
    asked_files: Mutex<HashSet<(String, i64)>>,
    me: Mutex<std::sync::Weak<Repo>>,
}

enum ServerStep {
    DeleteOnServer,
    Push,
    Conflict,
}

impl Repo {
    pub fn new(remote: Remote, account_key: String, user: User) -> Arc<Repo> {
        let r = Arc::new(Repo {
            remote,
            account_key,
            user: Mutex::new(user),
            op: tokio::sync::Mutex::new(()),
            status: Mutex::new(SyncStatus::default()),
            pending_error: Mutex::new(None),
            deferred: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
            second: AtomicBool::new(false),
            asked_files: Mutex::default(),
            me: Mutex::new(std::sync::Weak::new()),
        });
        *r.me.lock().unwrap() = Arc::downgrade(&r);
        r.refresh_unsynced();
        r
    }

    fn arc(&self) -> Option<Arc<Repo>> {
        self.me.lock().unwrap().upgrade()
    }

    /// A local-only account ("Use without a server"): memos only live on the phone and nothing syncs.
    pub fn is_local(&self) -> bool {
        self.remote.is_local()
    }

    fn pending(&self) -> bool {
        !self.is_local()
    }

    pub fn status(&self) -> SyncStatus {
        self.status.lock().unwrap().clone()
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        for (_, h) in self.deferred.lock().unwrap().drain() {
            h.abort();
        }
    }

    // ---------- Reading ----------

    fn with_resources(&self, mut memos: Vec<MemoEntity>) -> Vec<MemoEntity> {
        if memos.is_empty() {
            return memos;
        }
        let mut by = db::resources_by_memo(&self.account_key);
        for m in memos.iter_mut() {
            m.resources = by.remove(&m.identifier).unwrap_or_default();
        }
        memos
    }

    /// The timeline (with attachments): pinned first, newest first.
    pub fn list_memos(&self) -> Vec<MemoEntity> {
        self.with_resources(db::all_memos(&self.account_key))
    }

    pub fn list_archived(&self) -> Vec<MemoEntity> {
        self.with_resources(db::archived_memos(&self.account_key))
    }

    pub fn get_memo(&self, id: &str) -> Option<MemoEntity> {
        let mut m = db::get_memo(id, &self.account_key)?;
        m.resources = db::memo_resources(id, &self.account_key);
        Some(m)
    }

    pub fn list_tags(&self) -> Vec<String> {
        let mut set: Vec<String> = db::all_memos(&self.account_key).iter().flat_map(|m| markdown::extract_tags(&m.content)).filter(|t| !t.trim().is_empty()).collect();
        set.sort();
        set.dedup();
        set
    }

    pub fn list_resources(&self) -> Vec<ResourceEntity> {
        db::all_resources(&self.account_key)
    }

    fn memos_with_tag(&self, tag: &str) -> Vec<MemoEntity> {
        db::all_for_sync(&self.account_key).into_iter().filter(|m| !m.is_deleted && markdown::has_tag(&m.content, tag)).collect()
    }

    /// How many memos renaming or deleting [tag] would change.
    pub fn count_memos_with_tag(&self, tag: &str) -> usize {
        self.memos_with_tag(tag).len()
    }

    // ---------- Tags ----------

    /// Renames [old] to [new] (and its sub-tags), or removes it from every memo when [new] is None.
    /// Memos 0.21 renames with one request when it can be used; otherwise every memo is rewritten here
    /// and synced like any edit, so it works offline too. Returns how many memos changed.
    pub async fn rename_tag(&self, old: &str, new: Option<&str>) -> usize {
        let affected = self.memos_with_tag(old);
        if affected.is_empty() {
            return 0;
        }
        let sub = format!("{old}/");
        let has_sub = affected.iter().any(|m| markdown::extract_tags(&m.content).iter().any(|t| t.starts_with(&sub)));
        if let Some(n) = new {
            if !self.is_local() && affected.iter().all(|m| !m.needs_sync) && !has_sub {
                let ok = {
                    let _g = self.op.lock().await;
                    self.remote.rename_tag(old, n).await.unwrap_or(false)
                };
                if ok {
                    let _ = self.sync().await;
                    return affected.len();
                }
            }
        }
        let mut changed = 0;
        for m in &affected {
            if self.rewrite_tag_in(&m.identifier, old, new) {
                changed += 1;
            }
        }
        if new.is_none() && !self.is_local() {
            // Memos 0.21 also keeps a list of tags; take it off there too.
            if let Some(me) = self.arc() {
                let tag = old.to_string();
                crate::rt::rt().spawn(async move {
                    let _g = me.op.lock().await;
                    let _ = me.remote.delete_tag(&tag).await;
                });
            }
        }
        changed
    }

    fn rewrite_tag_in(&self, id: &str, old: &str, new: Option<&str>) -> bool {
        loop {
            let Some(existing) = db::get_memo(id, &self.account_key) else { return false };
            if existing.is_deleted {
                return false;
            }
            let content = markdown::rewrite_tag(&existing.content, old, new);
            if content == existing.content {
                return false;
            }
            let mut u = existing.clone();
            u.content = content;
            u.needs_sync = self.pending();
            u.last_modified = next_last_modified(&existing);
            if db::insert_memo_if_unchanged(&u, existing.last_modified) {
                break;
            }
        }
        self.refresh_unsynced();
        self.enqueue_push_memo(id);
        true
    }

    // ---------- Writing ----------

    #[allow(clippy::too_many_arguments)]
    pub fn create_memo(&self, content: &str, visibility: Visibility, resources: &[ResourceEntity], defer: bool, location: Option<Location>, date: Option<i64>, pinned: bool, archived: bool) -> MemoEntity {
        let now = now_ms();
        let memo = MemoEntity {
            identifier: uuid(),
            remote_id: None,
            account_key: self.account_key.clone(),
            content: content.into(),
            date: date.unwrap_or(now),
            visibility,
            pinned,
            archived,
            needs_sync: self.pending(),
            is_deleted: false,
            last_modified: now,
            last_synced_at: None,
            location,
            resources: vec![],
        };
        db::insert_memo(&memo);
        for r in resources {
            db::attach_resource(r, &memo.identifier, &self.account_key);
        }
        self.refresh_unsynced();
        if defer {
            self.schedule_deferred(&memo.identifier);
        } else {
            self.enqueue_push_memo(&memo.identifier);
        }
        self.get_memo(&memo.identifier).unwrap_or(memo)
    }

    /// [update_memo] for a new text that was written from what is in [seen]. What another device wrote in the memo
    /// since isn't lost: that text becomes a memo of its own, and files that came with it stay.
    pub fn update_seen(&self, id: &str, mut e: MemoEdit, seen: &Seen, defer: bool) -> Result<Saved, String> {
        if let Some(res) = &mut e.resources {
            res.extend(db::memo_resources(id, &self.account_key).into_iter().filter(|r| !seen.files.contains(&r.identifier) && !res.iter().any(|x| x.identifier == r.identifier)).collect::<Vec<_>>());
        }
        let (memo, second) = self.update(id, e, Some(seen), defer)?;
        if let Some(m) = &second {
            self.enqueue_push_memo(m);
        }
        Ok(Saved { second: second.is_some(), visibility: memo.visibility })
    }

    pub fn update_memo(&self, id: &str, e: MemoEdit, defer: bool) -> Result<MemoEntity, String> {
        self.update(id, e, None, defer).map(|r| r.0)
    }

    /// The memo as it is now, and the id of the second one with the text that would have been lost ([update_seen]).
    fn update(&self, id: &str, e: MemoEdit, seen: Option<&Seen>, defer: bool) -> Result<(MemoEntity, Option<String>), String> {
        // Compare-and-set, so a push landing between the read and the write isn't overwritten.
        let second = loop {
            let existing = db::get_memo(id, &self.account_key).ok_or_else(|| t("This memo no longer exists").to_string())?;
            let mut u = existing.clone();
            if let Some(c) = &e.content {
                u.content = c.clone();
            }
            if let Some(l) = &e.location {
                u.location = l.clone();
            }
            if let Some(v) = e.visibility {
                u.visibility = seen.map_or(v, |s| s.visibility(v, existing.visibility));
            }
            if let Some(p) = e.pinned {
                u.pinned = p;
            }
            u.needs_sync = self.pending();
            u.is_deleted = false;
            u.last_modified = next_last_modified(&existing);
            // (Its files stay with the first one.)
            let second = seen.filter(|s| s.overtaken(&existing.content, &u.content)).map(|_| MemoEntity {
                identifier: uuid(),
                remote_id: None,
                pinned: false,
                needs_sync: self.pending(),
                last_modified: now_ms(),
                last_synced_at: None,
                resources: vec![],
                ..existing.clone()
            });
            if db::insert_two_if_unchanged(&u, second.as_ref(), existing.last_modified) {
                break second.map(|m| m.identifier);
            }
        };
        if let Some(res) = &e.resources {
            let keep: HashSet<&str> = res.iter().map(|r| r.identifier.as_str()).collect();
            let out: Vec<ResourceEntity> = db::memo_resources(id, &self.account_key).into_iter().filter(|r| !keep.contains(r.identifier.as_str())).collect();
            db::taken_out(id, out.iter().filter_map(|r| r.remote_id.clone()));
            // (What the server has of this memo goes when it gets the memo without it.)
            let mut sent = false;
            for r in out {
                sent |= db::take_out(&r, false);
                delete_local_file(&r);
            }
            for r in res {
                db::attach_resource(r, id, &self.account_key);
            }
            if sent {
                self.enqueue_deletes();
            }
        }
        self.refresh_unsynced();
        if defer {
            self.schedule_deferred(id);
        } else {
            self.enqueue_push_memo(id);
        }
        self.get_memo(id).map(|m| (m, second)).ok_or_else(|| t("This memo no longer exists").to_string())
    }

    pub async fn flush_pending_push(&self, id: &str) {
        if let Some(h) = self.deferred.lock().unwrap().remove(id) {
            h.abort();
        }
        if db::get_memo(id, &self.account_key).map(|m| m.needs_sync).unwrap_or(false) {
            self.enqueue_push_memo(id);
        }
    }

    pub fn delete_memo(&self, id: &str) {
        let Some(memo) = db::get_memo(id, &self.account_key) else { return };
        if let Some(h) = self.deferred.lock().unwrap().remove(id) {
            h.abort();
        }
        if self.is_local() {
            // Nothing to tell a server: gone for good straight away, with its files.
            self.permanently_delete(id);
            return;
        }
        let mut m = memo.clone();
        m.is_deleted = true;
        m.needs_sync = true;
        m.last_modified = next_last_modified(&memo);
        db::insert_memo(&m);
        self.refresh_unsynced();
        self.enqueue_push_memo(id);
    }

    pub fn archive_memo(&self, id: &str) {
        self.set_archived(id, true)
    }

    pub fn restore_memo(&self, id: &str) {
        self.set_archived(id, false)
    }

    fn set_archived(&self, id: &str, archived: bool) {
        let Some(memo) = db::get_memo(id, &self.account_key) else { return };
        let mut m = memo.clone();
        m.archived = archived;
        m.needs_sync = self.pending();
        m.last_modified = next_last_modified(&memo);
        db::insert_memo(&m);
        self.refresh_unsynced();
        self.enqueue_push_memo(id);
    }

    /// Keeps a copy of a picked file on the phone and uploads it with its memo (or right away if it has none).
    pub fn create_resource(&self, filename: &str, mime: Option<&str>, src: &std::path::Path, memo_id: Option<&str>) -> std::io::Result<ResourceEntity> {
        let id = uuid();
        let uri = files::save_file(&self.account_key, src, &format!("{id}_{filename}"))?;
        let r = ResourceEntity {
            identifier: id,
            remote_id: None,
            account_key: self.account_key.clone(),
            date: now_ms(),
            filename: filename.into(),
            uri: uri.clone(),
            local_uri: Some(uri),
            mime_type: mime.map(str::to_string),
            memo_id: memo_id.filter(|m| db::get_memo(m, &self.account_key).is_some()).map(str::to_string),
        };
        // (The memo first: a sync that is putting the server's version in its place notices that, see [apply_remote].)
        if let Some(memo) = r.memo_id.as_ref().and_then(|mid| db::get_memo(mid, &self.account_key)) {
            let mut m = memo.clone();
            m.needs_sync = self.pending();
            m.last_modified = next_last_modified(&memo);
            db::insert_memo(&m);
        }
        db::insert_resource(&r);
        if let Some(mid) = &r.memo_id {
            self.enqueue_push_memo(mid);
        } else {
            self.enqueue_push_resource(&r.identifier);
        }
        self.refresh_unsynced();
        Ok(r)
    }

    pub fn delete_resource(&self, id: &str) {
        let Some(r) = db::get_resource(id, &self.account_key) else { return };
        let waits = db::take_out(&r, true);
        delete_local_file(&r);
        if let Some(mid) = r.memo_id.as_deref().filter(|m| !m.is_empty()) {
            if let Some(memo) = db::get_memo(mid, &self.account_key) {
                let mut m = memo.clone();
                m.needs_sync = self.pending();
                m.last_modified = next_last_modified(&memo);
                db::insert_memo(&m);
                db::taken_out(mid, r.remote_id.clone());
            }
        }
        if waits {
            self.enqueue_deletes();
        }
        if let Some(mid) = r.memo_id.as_deref().filter(|m| !m.is_empty()) {
            self.enqueue_push_memo(mid);
        }
        self.refresh_unsynced();
    }

    /// Keeps a downloaded server file as the attachment's copy on the phone, so it opens offline next time.
    pub fn cache_resource_file(&self, id: &str, downloaded: &std::path::Path) -> Option<ResourceEntity> {
        let r = db::get_resource(id, &self.account_key)?;
        if existing_local_file(&r).is_some() {
            return Some(r);
        }
        let canonical = files::save_file(&self.account_key, downloaded, &format!("{}_{}", r.identifier, r.filename)).ok()?;
        if let Some(old) = r.local_uri.as_deref().filter(|u| *u != canonical) {
            files::delete_file(old);
        }
        let mut u = r.clone();
        if r.remote_id.is_none() && r.uri.starts_with("file://") {
            u.uri = canonical.clone();
        }
        u.local_uri = Some(canonical);
        db::insert_resource(&u);
        Some(u)
    }

    // ---------- Sync ----------

    /// Pulls everything from the server and pushes what changed here. Err when it didn't fully work.
    pub async fn sync(&self) -> Result<(), ApiError> {
        if self.is_local() {
            return Ok(());
        }
        let _g = self.op.lock().await;
        self.set_syncing(true);
        *self.pending_error.lock().unwrap() = None;
        let r = self.sync_internal().await;
        match &r {
            Ok(_) => self.set_error(None),
            Err(e) => self.set_error(Some(e.message())),
        }
        self.refresh_unsynced();
        self.set_syncing(false);
        self.tell_second();
        r
    }

    /// Once for everything a sync or a push did.
    fn tell_second(&self) {
        if self.second.swap(false, Ordering::SeqCst) {
            send(Event::Second);
        }
    }

    async fn sync_internal(&self) -> Result<(), ApiError> {
        let user = match self.remote.current_user().await {
            Ok(u) => u,
            // (Not the page of a proxy or a VPN in between: that says nothing about the token.)
            Err(ApiError::Api { status: 401 | 403, generic: false, .. }) => return Err(ApiError::TokenInvalid),
            Err(e) => return Err(e),
        };
        *self.user.lock().unwrap() = user.clone();
        crate::data::accounts::on_user_synced(&self.account_key, &user);
        // (When that fails again it was said before, and the memos sync all the same.)
        if !self.delete_taken_out().await {
            self.consume_error();
        }

        let (normal, archived) = futures_util::join!(self.remote.list_memos(), self.remote.list_archived_memos());
        let mut remote_memos = normal?;
        remote_memos.extend(archived?);
        let mut remote_ids: HashSet<String> = HashSet::new();
        for m in &remote_memos {
            if m.remote_id.is_empty() {
                return Err(ApiError::api(t("The server sent a memo without an id")));
            }
            remote_ids.insert(m.remote_id.clone());
        }

        self.link_lost(&remote_memos);
        let mut first_error: Option<String> = None;
        let local_by_remote: HashMap<String, MemoEntity> = db::all_for_sync(&self.account_key).into_iter().filter_map(|m| m.remote_id.clone().map(|r| (r, m))).collect();

        db::hold();
        for group in remote_memos.chunks(SYNC_BATCH_SIZE) {
            let mut waiting: Vec<&RemoteMemo> = vec![];
            for rm in group {
                if self.merge_locally(rm, &local_by_remote).is_some() {
                    waiting.push(rm);
                }
            }
            if waiting.is_empty() {
                continue;
            }
            db::release();
            for rm in waiting {
                if self.closed.load(Ordering::SeqCst) {
                    return Ok(());
                }
                // Decided again right before the request: autosave keeps writing during a sync.
                let Some((local, step)) = self.merge_locally(rm, &local_by_remote) else { continue };
                let ok = match step {
                    ServerStep::DeleteOnServer => {
                        let ok = self.try_remote(self.remote.delete_memo(&rm.remote_id).await);
                        if ok {
                            self.permanently_delete(&local.identifier);
                        }
                        ok
                    }
                    ServerStep::Push => self.push_local_memo(&local.identifier, false, false).await,
                    ServerStep::Conflict => self.keep_both(&local.identifier, rm).await,
                };
                if !ok && first_error.is_none() {
                    first_error = Some(self.consume_error().unwrap_or_else(|| t("Some memos couldn't be synced").into()));
                }
            }
            db::hold();
        }
        db::release();

        let mut asked_in_vain = false;
        for snapshot in db::all_for_sync(&self.account_key) {
            if let Some(rid) = &snapshot.remote_id {
                if remote_ids.contains(rid) || !local_by_remote.contains_key(rid) {
                    continue;
                }
            } else if !snapshot.is_deleted && !snapshot.needs_sync {
                continue;
            }
            let Some(local) = db::get_memo(&snapshot.identifier, &self.account_key) else { continue };
            if let Some(rid) = &local.remote_id {
                if remote_ids.contains(rid) || !local_by_remote.contains_key(rid) {
                    continue;
                }
                // It was on the server before. That it isn't anymore, the server says itself: a list that came
                // back empty or cut off looks the same.
                if asked_in_vain {
                    continue;
                }
                match self.remote.still_there(rid).await {
                    Ok(false) => {}
                    Ok(true) => continue,
                    r => {
                        asked_in_vain = true;
                        self.try_remote(r);
                        let e = self.consume_error();
                        first_error = first_error.or(e);
                        continue;
                    }
                }
                // (Written on while the server was asked.)
                let Some(local) = db::get_memo(&snapshot.identifier, &self.account_key) else { continue };
                if local.is_deleted || !local.needs_sync {
                    self.keep_draft(&local);
                    self.permanently_delete(&local.identifier);
                } else if !self.push_local_memo(&local.identifier, true, false).await && first_error.is_none() {
                    first_error = Some(self.consume_error().unwrap_or_else(|| t("Some memos couldn't be synced").into()));
                }
                continue;
            }
            if local.is_deleted {
                self.permanently_delete(&local.identifier);
            } else if local.needs_sync && !self.push_local_memo(&local.identifier, true, false).await && first_error.is_none() {
                first_error = Some(self.consume_error().unwrap_or_else(|| t("Some memos couldn't be synced").into()));
            }
        }
        match first_error {
            Some(e) => Err(ApiError::api(e)),
            None => Ok(()),
        }
    }

    /// Merges one memo from the server with the phone's copy as far as that needs no request. None when
    /// that was all, or what has to be done with the server (nothing is written in that case).
    fn merge_locally(&self, rm: &RemoteMemo, local_by_remote: &HashMap<String, MemoEntity>) -> Option<(MemoEntity, ServerStep)> {
        let local = local_by_remote.get(&rm.remote_id).and_then(|l| db::get_memo(&l.identifier, &self.account_key));
        let Some(local) = local else {
            self.apply_remote(rm, None, false, None);
            return None;
        };
        if local.is_deleted {
            if !local.needs_sync || has_remote_changed(&local, rm) || !self.equivalent(&local, rm) {
                self.apply_remote(rm, Some(&local.identifier), false, Some(local.last_modified));
                return None;
            }
            return Some((local, ServerStep::DeleteOnServer));
        }
        if self.equivalent(&local, rm) {
            self.mark_synced(&local, rm);
            return None;
        }
        if !local.needs_sync {
            self.apply_remote(rm, Some(&local.identifier), false, Some(local.last_modified));
            return None;
        }
        Some((local.clone(), if !has_remote_changed(&local, rm) && !db::in_doubt(&local.identifier) { ServerStep::Push } else { ServerStep::Conflict }))
    }

    fn try_remote<T>(&self, r: Result<T, ApiError>) -> bool {
        match r {
            Ok(_) => true,
            Err(e) => {
                let mut g = self.pending_error.lock().unwrap();
                if g.is_none() {
                    *g = Some(e.message());
                }
                false
            }
        }
    }

    fn consume_error(&self) -> Option<String> {
        self.pending_error.lock().unwrap().take()
    }

    /// [ask]: the server's list wasn't read just now, so another device may have changed the memo since the last sync;
    /// the server is asked for it first.
    async fn push_local_memo(&self, id: &str, force_create: bool, ask: bool) -> bool {
        *self.pending_error.lock().unwrap() = None;
        let Some(local) = db::get_memo(id, &self.account_key) else { return true };
        if db::in_doubt(id) && !local.is_deleted {
            // Only a full sync, which sees what the server has.
            return true;
        }
        if let Some(rid) = local.remote_id.as_ref().filter(|_| ask && !force_create) {
            match self.remote.find_memo(rid).await {
                Ok(Some(there)) if has_remote_changed(&local, &there) => {
                    if !local.is_deleted {
                        return Box::pin(self.keep_both(id, &there)).await;
                    }
                    // Deleted here, written on there: it comes back with the new text, as in a sync.
                    if loses_text(&there.content, &local.content, db::on_server(id).as_ref()) {
                        self.apply_remote(&there, Some(id), false, Some(local.last_modified));
                        return true;
                    }
                }
                Ok(_) => {}
                Err(e) => return self.try_remote::<()>(Err(e)),
            }
        }
        if local.is_deleted {
            if let Some(rid) = &local.remote_id {
                if !self.try_remote(self.remote.delete_memo(rid).await) {
                    return false;
                }
            }
            self.permanently_delete(&local.identifier);
            return true;
        }
        // Sent before without an answer: it may be on the server already.
        let (mut local, mut force_create) = (local, force_create);
        if let Some(sent) = db::sent(id).filter(|_| local.remote_id.is_none()) {
            match self.remote.made_memo(&sent.id).await {
                Ok(Some(rm)) => {
                    let ours = self.link(&local, &sent, &rm);
                    let Some(l) = db::get_memo(id, &self.account_key) else { return true };
                    if !ours && l.remote_id.is_some() {
                        // Changed there since: both stay.
                        return Box::pin(self.keep_both(id, &rm)).await;
                    }
                    force_create &= l.remote_id.is_none();
                    local = l;
                }
                // The id is in use, but not by a memo we can see: a new one.
                Ok(None) if sent.taken => db::forget_sent(id),
                Ok(None) => {}
                Err(e) => return self.try_remote::<()>(Err(e)),
            }
        }
        let (ids, failed) = self.ensure_uploaded_resources(&local, force_create).await;
        if failed > 0 {
            let mut g = self.pending_error.lock().unwrap();
            if g.is_none() {
                *g = Some(t("One or more attachments couldn't be uploaded").into());
            }
            return false;
        }
        let location_change = |l: &MemoEntity| if self.remote.supports_location() { Some(l.location.clone()) } else { None };
        if !force_create {
            if let Some(rid) = &local.remote_id {
                let sent = db::sending(id, &local.content);
                let r = self
                    .remote
                    .update_memo(rid, MemoChange { content: Some(local.content.clone()), resources: Some(ids.clone()), visibility: Some(local.visibility), pinned: Some(local.pinned), archived: Some(local.archived), location: location_change(&local) })
                    .await;
                let mut updated = match r {
                    Ok(u) => u,
                    Err(e) => {
                        if e.may_name_a_gone_file() && self.send_gone_files_again(&local).await {
                            return Box::pin(self.push_local_memo(id, false, false)).await;
                        }
                        self.try_remote::<()>(Err(e));
                        return false;
                    }
                };
                updated.archived = local.archived;
                db::answered(id, &updated.content, &sent);
                self.reconcile(&local, &updated, false);
                return true;
            }
        }
        let sending = db::sending(id, &local.content);
        let own_id = db::record_sent(id, &sent_hash(&local.content, local.visibility, ids.clone()));
        let created = self.remote.create_memo(&own_id, &local.content, local.visibility, &ids, Some(local.date), if self.remote.supports_location() { local.location.clone() } else { None }).await;
        match &created {
            // An earlier attempt got there after all: looked up at the next one.
            Err(e) if e.status() == 409 => db::sent_is_taken(id),
            Err(e) if e.surely_not_done() => db::forget_sent(id),
            _ => {}
        }
        let Ok(mut remote_memo) = created.map_err(|e| self.try_remote::<()>(Err(e))) else { return false };
        db::answered(id, &remote_memo.content, &sending);
        let created_id = remote_memo.remote_id.clone();
        // A new memo can't be created pinned or archived; set those right after.
        if local.pinned || local.archived {
            let after = self
                .remote
                .update_memo(&created_id, MemoChange { content: Some(local.content.clone()), resources: Some(ids.clone()), visibility: Some(local.visibility), pinned: Some(local.pinned), archived: Some(local.archived), location: location_change(&local) })
                .await;
            match after {
                Ok(mut a) => {
                    a.remote_id = created_id;
                    a.archived = local.archived;
                    remote_memo = a;
                }
                Err(e) => {
                    self.try_remote::<()>(Err(e));
                    // Keep the server link and needsSync: the next push is an update, and it tries again.
                    self.reconcile(&local, &remote_memo, true);
                    return false;
                }
            }
        }
        self.reconcile(&local, &remote_memo, false);
        db::forget_sent(id);
        true
    }

    /// Memos that were sent without an answer coming back: finds them in what the server has, by the id
    /// the app gave them, so that they aren't created a second time.
    fn link_lost(&self, remote: &[RemoteMemo]) {
        for m in db::all_for_sync(&self.account_key).into_iter().filter(|m| m.remote_id.is_none() && !m.is_deleted) {
            let Some(sent) = db::sent(&m.identifier) else { continue };
            if let Some(rm) = remote.iter().find(|r| id_on_server(&r.remote_id) == sent.id) {
                self.link(&m, &sent, rm);
            }
        }
    }

    /// Remembers that [m] is [rm] on the server. It stays "not synced": what changed here since goes there
    /// as an update. False when it isn't there the way it was sent: then the memo counts as changed on
    /// both sides, and both stay.
    fn link(&self, m: &MemoEntity, sent: &db::Sent, rm: &RemoteMemo) -> bool {
        let as_sent = sent.texts.contains(&sent_hash(&rm.content, rm.visibility, rm.resources.iter().map(|r| r.remote_id.clone()).collect()));
        let mut linked = m.clone();
        linked.remote_id = Some(rm.remote_id.clone());
        linked.last_synced_at = as_sent.then(|| rm.updated_at.unwrap_or(rm.date));
        linked.needs_sync = true;
        if db::insert_memo_if_unchanged(&linked, m.last_modified) {
            db::forget_sent(&m.identifier);
        }
        as_sent
    }

    /// The memo [id] was changed here and, as [theirs], on another device. What is here stays in it with its files, also
    /// because an editor may be open on it. The other text becomes a second memo; files that came with it stay with the
    /// first one: an attachment on the server belongs to one memo only.
    async fn keep_both(&self, id: &str, theirs: &RemoteMemo) -> bool {
        for _ in 0..MAX_RECONCILE_ATTEMPTS {
            // (Deleted meanwhile: that is sent by itself.)
            let Some(local) = db::get_memo(id, &self.account_key).filter(|m| !m.is_deleted) else { return true };
            let second = loses_text(&theirs.content, &local.content, db::on_server(id).as_ref()).then(|| MemoEntity {
                identifier: uuid(),
                remote_id: None,
                content: theirs.content.clone(),
                date: theirs.date,
                visibility: theirs.visibility,
                // (One of the two is enough.)
                pinned: false,
                archived: theirs.archived,
                needs_sync: true,
                is_deleted: false,
                last_modified: now_ms(),
                last_synced_at: None,
                location: theirs.location.clone(),
                resources: vec![],
                account_key: self.account_key.clone(),
            });
            let mut first = local.clone();
            first.remote_id = Some(theirs.remote_id.clone());
            first.last_synced_at = Some(theirs.updated_at.unwrap_or(theirs.date));
            first.needs_sync = true;
            first.last_modified = next_last_modified(&local);
            // Never seen by more people than either side wants.
            first.visibility = stricter(local.visibility, theirs.visibility);
            let files = theirs.resources.iter().map(|r| self.from_server(r, uuid(), id, None)).collect();
            if !db::keep_both(&first, second.as_ref(), files, &theirs.content, local.last_modified) {
                continue;
            }
            db::no_doubt(id);
            self.second.fetch_or(second.is_some(), Ordering::SeqCst);
            let sent = self.push_local_memo(id, false, false).await;
            let error = self.consume_error();
            let other = match &second {
                Some(m) => self.push_local_memo(&m.identifier, true, false).await,
                None => true,
            };
            if error.is_some() {
                *self.pending_error.lock().unwrap() = error;
            }
            return sent && other;
        }
        false
    }

    fn from_server(&self, r: &RemoteResource, identifier: String, memo_id: &str, local_uri: Option<String>) -> ResourceEntity {
        ResourceEntity {
            identifier,
            remote_id: Some(r.remote_id.clone()),
            account_key: self.account_key.clone(),
            date: r.date,
            filename: r.filename.clone(),
            uri: r.uri.clone(),
            local_uri,
            mime_type: r.mime_type.clone(),
            memo_id: Some(memo_id.into()),
        }
    }

    fn reconcile(&self, pushed: &MemoEntity, rm: &RemoteMemo, keep_local: bool) {
        for _ in 0..MAX_RECONCILE_ATTEMPTS {
            let Some(current) = db::get_memo(&pushed.identifier, &self.account_key) else { return };
            let written = if keep_local || current.last_modified != pushed.last_modified {
                // Edited here while the push was on its way: keep the local text, record the server link.
                let mut c = current.clone();
                c.remote_id = Some(rm.remote_id.clone());
                c.last_synced_at = Some(rm.updated_at.unwrap_or(rm.date));
                c.needs_sync = true;
                db::insert_memo_if_unchanged(&c, current.last_modified)
            } else {
                self.apply_remote(rm, Some(&pushed.identifier), true, Some(pushed.last_modified))
            };
            if written {
                return;
            }
        }
        if !keep_local {
            self.apply_remote(rm, Some(&pushed.identifier), true, None);
        }
    }

    /// [anew]: the memo isn't on the server any more and is made again, so its files don't name the old one there
    /// (Memos refuses them then, and the memo would stay here with an error).
    async fn ensure_uploaded_resources(&self, memo: &MemoEntity, anew: bool) -> (Vec<String>, usize) {
        let there = memo.remote_id.as_deref().filter(|_| !anew);
        let mut ids = vec![];
        let mut failed = 0;
        for mut r in db::memo_resources(&memo.identifier, &self.account_key) {
            // Memos deletes a memo's files with it: one that went too goes up again from the copy kept here.
            // Without a copy there's nothing left to send, and Memos would refuse the memo for naming it.
            if let Some(rid) = r.remote_id.clone().filter(|_| anew) {
                match self.remote.file_is_gone(&rid).await {
                    Ok(false) => {}
                    Ok(true) if existing_local_file(&r).is_some() => r.remote_id = None,
                    Ok(true) => continue,
                    Err(e) => {
                        self.try_remote::<()>(Err(e));
                        failed += 1;
                        continue;
                    }
                }
            }
            match self.ensure_uploaded(&r, there).await.and_then(|x| x.remote_id) {
                Some(rid) => ids.push(rid),
                None => {
                    if r.remote_id.is_none() {
                        failed += 1;
                    }
                }
            }
        }
        (ids, failed)
    }

    /// The server refused a change of [memo], which it still has: it does that when a file named in it is gone there
    /// (taken off the memo on another device, say). Such a file goes up again from the copy kept here; without a
    /// copy it is left out. True when that changed something. Asked once for each state of the memo.
    async fn send_gone_files_again(&self, memo: &MemoEntity) -> bool {
        let state = (memo.identifier.clone(), memo.last_modified);
        if self.asked_files.lock().unwrap().contains(&state) {
            return false;
        }
        let mut any = false;
        for r in db::memo_resources(&memo.identifier, &self.account_key) {
            let Some(rid) = &r.remote_id else { continue };
            match self.remote.file_is_gone(rid).await {
                Ok(false) => {}
                Ok(true) => {
                    // (Read again: a copy may have been kept since.)
                    let Some(mut now) = db::get_resource(&r.identifier, &self.account_key) else { continue };
                    if existing_local_file(&now).is_some() {
                        now.remote_id = None;
                        db::insert_resource(&now);
                    } else {
                        db::delete_resource(&now.identifier);
                    }
                    any = true;
                }
                // No answer: the next sync asks again.
                Err(_) => return false,
            }
        }
        self.asked_files.lock().unwrap().insert(state);
        any
    }

    async fn ensure_uploaded(&self, r: &ResourceEntity, memo_remote_id: Option<&str>) -> Option<ResourceEntity> {
        if r.remote_id.is_some() {
            return Some(r.clone());
        }
        let file = existing_local_file(r)?;
        if let Some(s) = db::sent(&r.identifier) {
            // Sent before without an answer: taken over when the server has it.
            match self.remote.made_file(&s.id).await {
                Ok(Some(x)) => {
                    db::forget_sent(&r.identifier);
                    return db::record_upload(&r.identifier, &self.account_key, &x.remote_id, &x.uri);
                }
                // Sent again under another id: this one may be in use without us seeing it.
                Ok(None) => db::forget_sent(&r.identifier),
                Err(e) => {
                    self.try_remote::<()>(Err(e));
                    return None;
                }
            }
        }
        let own_id = db::record_sent(&r.identifier, "");
        let mut up = self.remote.create_resource(&own_id, &r.filename, r.mime_type.as_deref(), &file, memo_remote_id).await;
        // The memo was deleted there meanwhile: the file goes up by itself, and the next sync makes the memo again.
        if memo_remote_id.is_some() && matches!(up, Err(ApiError::Api { status: 404, generic: false, .. })) {
            up = self.remote.create_resource(&own_id, &r.filename, r.mime_type.as_deref(), &file, None).await;
        }
        let done: RemoteResource = match up {
            Ok(d) => d,
            Err(e) => {
                if e.surely_not_done() {
                    db::forget_sent(&r.identifier);
                }
                self.try_remote::<()>(Err(e));
                return None;
            }
        };
        if done.remote_id.is_empty() {
            return None;
        }
        db::forget_sent(&r.identifier);
        let kept = db::record_upload(&r.identifier, &self.account_key, &done.remote_id, &done.uri);
        if kept.is_none() && !self.closed.load(Ordering::SeqCst) {
            // Thrown away here while it went up.
            db::must_delete(&done.remote_id, &self.account_key);
            self.delete_taken_out().await;
        }
        kept
    }

    fn enqueue_deletes(&self) {
        self.enqueue(t("Couldn't delete an attachment on the server"), |me| Box::pin(async move { me.delete_taken_out().await }));
    }

    /// Deletes the attachments on the server that were taken out here, also ones that were sent without an answer.
    /// What the server couldn't be told now is tried again with the next sync. False when something is left.
    async fn delete_taken_out(&self) -> bool {
        let mut all = true;
        for (id, sent) in db::to_delete(&self.account_key) {
            if self.closed.load(Ordering::SeqCst) {
                return false;
            }
            match self.delete_on_server(&id, sent).await {
                Ok(()) => db::deleted(&id),
                Err(e) => {
                    all = false;
                    // (Without an answer the others don't get one either.)
                    let answered = matches!(e, ApiError::Api { .. });
                    self.try_remote::<()>(Err(e));
                    if !answered {
                        break;
                    }
                }
            }
        }
        all
    }

    async fn delete_on_server(&self, id: &str, sent: bool) -> Result<(), ApiError> {
        let remote_id = if sent {
            match self.remote.made_file(id).await? {
                Some(x) => x.remote_id,
                None => return Ok(()),
            }
        } else {
            id.to_string()
        };
        if db::is_used(&remote_id, &self.account_key) {
            return Ok(());
        }
        match self.remote.delete_resource(&remote_id).await {
            // It wasn't there any more: that was what it should become.
            Err(ApiError::Api { .. }) if self.remote.file_is_gone(&remote_id).await.unwrap_or(false) => Ok(()),
            r => r,
        }
    }

    /// Writes [rm] over the local row. With [expected] it only writes if the row still has that
    /// lastModified, and returns false when it skipped the write for that reason.
    fn apply_remote(&self, rm: &RemoteMemo, preferred: Option<&str>, keep_pending_resources: bool, expected: Option<i64>) -> bool {
        let current = db::get_memo_by_remote(&rm.remote_id, &self.account_key).or_else(|| preferred.and_then(|p| db::get_memo(p, &self.account_key)));
        let local_id = current.as_ref().map(|c| c.identifier.clone()).unwrap_or_else(uuid);
        let updated = rm.updated_at.unwrap_or(rm.date);
        let entity = MemoEntity {
            identifier: local_id.clone(),
            remote_id: Some(rm.remote_id.clone()),
            account_key: self.account_key.clone(),
            content: rm.content.clone(),
            date: rm.date,
            visibility: rm.visibility,
            pinned: rm.pinned,
            archived: rm.archived,
            needs_sync: false,
            is_deleted: false,
            last_modified: updated,
            last_synced_at: Some(updated),
            location: rm.location.clone(),
            resources: vec![],
        };
        // (Before the check: a file that is added after this isn't in it, and one added before it changed the memo.)
        let current_res = db::memo_resources(&local_id, &self.account_key);
        match (&current, expected) {
            (Some(_), Some(exp)) => {
                if !db::insert_memo_if_unchanged(&entity, exp) {
                    return false;
                }
            }
            _ => db::insert_memo(&entity),
        }
        let remote_ids: HashSet<&str> = rm.resources.iter().map(|r| r.remote_id.as_str()).collect();
        for r in &current_res {
            if keep_pending_resources && r.remote_id.is_none() {
                continue;
            }
            if !r.remote_id.as_deref().map(|x| remote_ids.contains(x)).unwrap_or(false) {
                delete_local_file(r);
                db::delete_resource(&r.identifier);
            }
        }
        for res in &rm.resources {
            let existing = current_res.iter().find(|r| r.remote_id.as_deref() == Some(res.remote_id.as_str()));
            let kept = existing.and_then(|e| {
                e.local_uri.as_deref().filter(|u| files::own_existing(u).is_some()).or_else(|| Some(e.uri.as_str()).filter(|u| files::own_existing(u).is_some())).map(str::to_string)
            });
            db::insert_resource(&self.from_server(res, existing.map(|e| e.identifier.clone()).unwrap_or_else(uuid), &local_id, kept));
        }
        true
    }

    fn mark_synced(&self, local: &MemoEntity, rm: &RemoteMemo) {
        let mut s = local.clone();
        s.remote_id = Some(rm.remote_id.clone());
        s.date = rm.date;
        s.needs_sync = false;
        s.is_deleted = false;
        s.archived = rm.archived;
        s.last_synced_at = Some(rm.updated_at.unwrap_or(rm.date));
        if s.remote_id == local.remote_id && s.date == local.date && !local.needs_sync && !local.is_deleted && s.archived == local.archived && s.last_synced_at == local.last_synced_at {
            return;
        }
        db::insert_memo_if_unchanged(&s, local.last_modified);
    }

    fn equivalent(&self, local: &MemoEntity, rm: &RemoteMemo) -> bool {
        if self.remote.supports_location() && local.location != rm.location {
            return false;
        }
        if local.content != rm.content || local.pinned != rm.pinned || local.visibility != rm.visibility || local.archived != rm.archived {
            return false;
        }
        let mut a: Vec<String> = db::memo_resources(&local.identifier, &self.account_key).iter().map(|r| r.remote_id.clone().unwrap_or_else(|| format!("local:{}", r.local_uri.clone().unwrap_or(r.uri.clone())))).collect();
        let mut b: Vec<String> = rm.resources.iter().map(|r| r.remote_id.clone()).collect();
        a.sort();
        b.sort();
        a == b
    }

    async fn push_local_resource(&self, id: &str) -> bool {
        *self.pending_error.lock().unwrap() = None;
        let Some(r) = db::get_resource(id, &self.account_key) else { return true };
        if self.ensure_uploaded(&r, None).await.and_then(|x| x.remote_id).is_none() {
            let mut g = self.pending_error.lock().unwrap();
            if g.is_none() {
                *g = Some(t("One or more attachments couldn't be uploaded").into());
            }
            return false;
        }
        true
    }

    fn enqueue_push_memo(&self, id: &str) {
        let id = id.to_string();
        self.enqueue(t("Couldn't sync a memo"), move |me| Box::pin(async move { me.push_local_memo(&id, false, true).await }));
    }

    fn enqueue_push_resource(&self, id: &str) {
        let id = id.to_string();
        self.enqueue(t("Couldn't upload an attachment"), move |me| Box::pin(async move { me.push_local_resource(&id).await }));
    }

    fn enqueue(&self, default_error: &'static str, block: impl FnOnce(Arc<Repo>) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send>> + Send + 'static) {
        if self.is_local() || self.closed.load(Ordering::SeqCst) {
            return;
        }
        let Some(me) = self.arc() else { return };
        crate::rt::rt().spawn(async move {
            let _g = me.op.lock().await;
            if me.closed.load(Ordering::SeqCst) {
                return;
            }
            me.set_syncing(true);
            let ok = block(me.clone()).await;
            if ok {
                me.set_error(None);
            } else {
                let e = me.consume_error().unwrap_or_else(|| default_error.to_string());
                me.set_error(Some(e));
            }
            me.refresh_unsynced();
            me.set_syncing(false);
            me.tell_second();
        });
    }

    /// Autosave: every schedule restarts a short wait and only the last one pushes.
    fn schedule_deferred(&self, id: &str) {
        if self.is_local() {
            return;
        }
        let Some(me) = self.arc() else { return };
        let idc = id.to_string();
        let h = crate::rt::rt().spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(DEFERRED_PUSH_MS)).await;
            me.deferred.lock().unwrap().remove(&idc);
            if db::get_memo(&idc, &me.account_key).map(|m| m.needs_sync).unwrap_or(false) {
                me.enqueue_push_memo(&idc);
            }
        });
        if let Some(old) = self.deferred.lock().unwrap().insert(id.to_string(), h) {
            old.abort();
        }
    }

    pub fn refresh_unsynced(&self) {
        let n = db::count_unsynced(&self.account_key);
        let changed = {
            let mut s = self.status.lock().unwrap();
            let c = s.unsynced != n;
            s.unsynced = n;
            c
        };
        if changed {
            send(Event::Sync);
        }
    }

    fn set_syncing(&self, on: bool) {
        self.status.lock().unwrap().syncing = on;
        send(Event::Sync);
    }

    fn set_error(&self, e: Option<String>) {
        self.status.lock().unwrap().error = e;
        send(Event::Sync);
    }

    /// What was written in a memo that was removed meanwhile becomes a memo of its own. (Its attachments went
    /// with it; only files that are still here come along.)
    pub fn keep_as_new(&self, text: &str, visibility: Visibility, resources: &[ResourceEntity], location: Option<Location>) -> MemoEntity {
        let here: Vec<ResourceEntity> = resources.iter().filter(|r| r.remote_id.is_none() && existing_local_file(r).is_some()).cloned().collect();
        self.create_memo(text, visibility, &here, false, location, None, false, false)
    }

    /// The files of a draft that are still there and in no memo yet.
    pub fn draft_files(&self, ids: &[String]) -> Vec<ResourceEntity> {
        let mut files: Vec<_> = ids.iter().filter_map(|id| db::get_resource(id, &self.account_key)).collect();
        files.retain(|r| r.memo_id.is_none() && (r.remote_id.is_some() || existing_local_file(r).is_some()));
        files
    }

    /// Changes to [m] that the app lock kept aside, before the memo goes.
    fn keep_draft(&self, m: &MemoEntity) {
        let key = prefs::edit_key(&self.account_key, &m.identifier);
        let d = prefs::draft(&key);
        if m.is_deleted || d.is_empty() {
            return;
        }
        // (They belong to no memo yet, so the ones already on the server go along too.)
        let files = self.draft_files(&d.files);
        if !d.content.trim().is_empty() || !files.is_empty() {
            self.create_memo(&d.content, m.visibility, &files, false, d.location, None, false, false);
            prefs::clear_draft(&key);
        }
    }

    fn permanently_delete(&self, id: &str) {
        if db::get_memo(id, &self.account_key).is_none() {
            return;
        }
        for r in db::memo_resources(id, &self.account_key) {
            delete_local_file(&r);
        }
        db::delete_memo(id);
    }
}

fn sent_hash(text: &str, v: Visibility, mut files: Vec<String>) -> String {
    files.sort();
    crate::util::short_hash(&format!("{} {files:?} {text}", v.api()))
}

/// "memos/abc" or "memos/abc|1" → "abc".
fn id_on_server(remote_id: &str) -> &str {
    let n = remote_id.split('|').next().unwrap_or(remote_id);
    n.rsplit('/').next().unwrap_or(n)
}

/// Strictly after the stored value, so a compare-and-set on lastModified sees every local write.
fn next_last_modified(existing: &MemoEntity) -> i64 {
    now_ms().max(existing.last_modified + 1)
}

fn has_remote_changed(local: &MemoEntity, rm: &RemoteMemo) -> bool {
    match local.last_synced_at {
        None => true,
        Some(ls) => rm.updated_at.unwrap_or(rm.date) != ls,
    }
}

fn existing_local_file(r: &ResourceEntity) -> Option<std::path::PathBuf> {
    r.local_uri.as_deref().and_then(files::own_existing).or_else(|| files::own_existing(&r.uri))
}

fn delete_local_file(r: &ResourceEntity) {
    match r.local_uri.as_deref() {
        Some(u) => files::delete_file(u),
        None if r.uri.starts_with("file://") => files::delete_file(&r.uri),
        None => {}
    }
}

#[cfg(test)]
#[path = "repo_tests.rs"]
mod lost_answers;

/// Against a running Memos server, like the API test in api/mod.rs:
/// `MEMOS_TEST_URL=… MEMOS_TEST_USER=… MEMOS_TEST_PASS=… cargo test live_sync -- --ignored`
#[cfg(test)]
mod live_sync {
    use super::*;
    use crate::api::{v1::MemosV1, MemoChange};

    #[test]
    #[ignore]
    fn live_sync() {
        let dir = std::env::temp_dir().join(format!("memoctrl-sync-test-{}", std::process::id()));
        unsafe {
            std::env::set_var("XDG_DATA_HOME", dir.join("data"));
            std::env::set_var("XDG_CACHE_HOME", dir.join("cache"));
        }
        let url = std::env::var("MEMOS_TEST_URL").expect("MEMOS_TEST_URL");
        let user = std::env::var("MEMOS_TEST_USER").unwrap();
        let pass = std::env::var("MEMOS_TEST_PASS").unwrap();
        crate::api::allow_cleartext(&url);
        let rt = crate::rt::rt();
        rt.block_on(async {
            let anon = MemosV1::new(&url, None, "", None);
            let tok = anon.create_token_with_password(&user, &pass, "sync test").await.unwrap();
            let me = MemosV1::new(&url, Some(tok.token.clone()), "", None).me().await.unwrap();
            let version = anon.server_version().await.unwrap();
            let remote = Remote::V1(Arc::new(MemosV1::new(&url, Some(tok.token.clone()), &me.name, Some(version))));
            // An empty server gets a memo of its own.
            if remote.list_memos().await.unwrap().is_empty() {
                remote.create_memo(&crate::api::new_id(), "Already there", Visibility::Private, &[], None, None).await.unwrap();
            }
            // Leftovers of an earlier run.
            for x in remote.list_memos().await.unwrap() {
                if x.content.contains("#synctest") || x.content.contains("#synced") {
                    remote.delete_memo(&x.remote_id).await.unwrap();
                }
            }
            let repo = Repo::new(remote.clone(), format!("memos:{url}:{}", me.name), User::default());
            repo.sync().await.expect("first sync");
            let before = repo.list_memos().len();
            // A memo written on the phone gets to the server.
            let f = dir.join("note.txt");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&f, b"attached").unwrap();
            let r = repo.create_resource("note.txt", Some("text/plain"), &f, None).unwrap();
            let m = repo.create_memo("Written offline #synctest", Visibility::Private, &[r], false, None, None, true, false);
            repo.sync().await.expect("sync 2");
            let m = repo.get_memo(&m.identifier).unwrap();
            assert!(!m.needs_sync, "pushed");
            let rid = m.remote_id.clone().unwrap();
            let on_server = remote.get_memo(&rid).await.unwrap();
            assert!(on_server.pinned && on_server.resources.len() == 1 && on_server.content.contains("offline"));
            // A change on the server comes to the phone.
            remote.update_memo(&rid, MemoChange { content: Some("Changed on the server #synctest".into()), ..Default::default() }).await.unwrap();
            repo.sync().await.unwrap();
            assert_eq!(repo.get_memo(&m.identifier).unwrap().content, "Changed on the server #synctest");
            // Both sides changed: the server wins and the phone's text becomes a new memo.
            tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
            repo.update_memo(&m.identifier, MemoEdit { content: Some("Phone edit #synctest".into()), ..Default::default() }, true).unwrap();
            remote.update_memo(&rid, MemoChange { content: Some("Server edit #synctest".into()), ..Default::default() }).await.unwrap();
            repo.sync().await.unwrap();
            let texts: Vec<String> = repo.list_memos().into_iter().filter(|x| x.content.contains("#synctest")).map(|x| x.content).collect();
            println!("after conflict: {texts:?}");
            assert!(texts.contains(&"Server edit #synctest".to_string()) && texts.contains(&"Phone edit #synctest".to_string()));
            // Rename a tag everywhere, then delete the memos.
            assert_eq!(repo.rename_tag("synctest", Some("synced")).await, 2);
            repo.sync().await.unwrap();
            let server_list = remote.list_memos().await.unwrap();
            assert_eq!(server_list.iter().filter(|x| x.content.contains("#synced")).count(), 2);
            for x in repo.list_memos().into_iter().filter(|x| x.content.contains("#synced")) {
                repo.delete_memo(&x.identifier);
            }
            repo.sync().await.unwrap();
            assert_eq!(remote.list_memos().await.unwrap().iter().filter(|x| x.content.contains("#synced")).count(), 0);
            assert_eq!(repo.list_memos().len(), before);
            assert_eq!(repo.status().unsynced, 0);
            // Archive and restore.
            let first = repo.list_memos()[0].clone();
            repo.archive_memo(&first.identifier);
            repo.sync().await.unwrap();
            assert!(remote.list_archived_memos().await.unwrap().iter().any(|x| Some(&x.remote_id) == first.remote_id.as_ref()));
            repo.restore_memo(&first.identifier);
            repo.sync().await.unwrap();
            // Memos 0.26 to 0.29 may keep it (see MemosV1::revoke_token).
            let _ = remote.revoke_token(tok.id.as_deref().unwrap()).await;
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Against a Memos 0.21 server (or a stand-in for one): `MEMOS_TEST_V0_URL=… cargo test live_v0 -- --ignored`
#[cfg(test)]
mod live_v0 {
    use super::*;
    use crate::api::v0::MemosV0;

    #[test]
    #[ignore]
    fn live_v0() {
        let dir = std::env::temp_dir().join(format!("memoctrl-v0-test-{}", std::process::id()));
        unsafe {
            std::env::set_var("XDG_DATA_HOME", dir.join("data"));
            std::env::set_var("XDG_CACHE_HOME", dir.join("cache"));
        }
        let url = std::env::var("MEMOS_TEST_V0_URL").expect("MEMOS_TEST_V0_URL");
        crate::api::allow_cleartext(&url);
        crate::rt::rt().block_on(async {
            let anon = MemosV0::new(&url, None);
            assert_eq!(anon.server_version().await.unwrap(), "0.21.0");
            assert!(anon.create_token_with_password("alex", "wrong", "x").await.unwrap_err().is_unauthorized());
            let tok = anon.create_token_with_password("alex", "pw", "MemoCtrl test").await.unwrap();
            assert_eq!(tok.token, "tok");
            let remote = Remote::V0(MemosV0::new(&url, Some(tok.token.clone())));
            let u = remote.current_user().await.unwrap();
            assert_eq!((u.name.as_str(), u.default_visibility), ("Alex", Visibility::Protected));
            let repo = Repo::new(remote.clone(), format!("memos:{url}:1"), u);
            std::fs::create_dir_all(&dir).unwrap();
            let f = dir.join("a.txt");
            std::fs::write(&f, b"hello").unwrap();
            let r = repo.create_resource("a.txt", Some("text/plain"), &f, None).unwrap();
            let m = repo.create_memo("Old server #oldtag", Visibility::Public, &[r], false, None, None, true, false);
            repo.sync().await.unwrap();
            let m = repo.get_memo(&m.identifier).unwrap();
            assert!(!m.needs_sync && m.remote_id.is_some() && m.pinned && m.resources[0].remote_id.is_some());
            assert_eq!(remote.list_explore(20, None).await.unwrap().0.len(), 1);
            assert_eq!(repo.rename_tag("oldtag", Some("newtag")).await, 1);
            assert!(repo.list_memos()[0].content.contains("#newtag"));
            repo.archive_memo(&m.identifier);
            repo.sync().await.unwrap();
            assert_eq!(remote.list_archived_memos().await.unwrap().len(), 1);
            repo.delete_memo(&m.identifier);
            repo.sync().await.unwrap();
            assert!(remote.list_memos().await.unwrap().is_empty() && remote.list_archived_memos().await.unwrap().is_empty());
            assert_eq!(repo.rename_tag("newtag", None).await, 0);
            remote.revoke_token(tok.id.as_deref().unwrap()).await.unwrap();
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
