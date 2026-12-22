// SPDX-License-Identifier: GPL-3.0-only
//! The memo ZIP export and import, run on their own instead of in the Settings page (MemoZipTasks.kt):
//! leaving Settings or the app lock covering it doesn't stop them. Settings only shows what's going on:
//! the progress, the import question and the outcome, which is still there when you come back.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::data::memozip::{self, Plan, ReadError};
use crate::data::repo::Repo;
use crate::events::{send, Event};
use crate::i18n::{f, plural, t};

#[derive(Clone, Copy)]
pub struct Progress {
    pub export: bool,
    pub done: usize,
    pub total: usize,
}

#[derive(Default)]
struct State {
    progress: Option<Progress>,
    plan: Option<(Arc<Plan>, String)>,
    message: Option<String>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static CANCEL: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    let mut g = STATE.lock().unwrap();
    f(g.get_or_insert_with(State::default))
}

pub fn progress() -> Option<Progress> {
    with(|s| s.progress)
}

/// The ZIP that was read, waiting for "Import?", and the account it was read for.
pub fn plan() -> Option<(Arc<Plan>, String)> {
    with(|s| s.plan.clone())
}

pub fn message() -> Option<String> {
    with(|s| s.message.clone())
}

pub fn dismiss_message() {
    with(|s| s.message = None);
    send(Event::Zip);
}

/// "Cancel" on the import question, or the account changed: the unpacked files are deleted.
pub fn discard_plan() {
    if let Some((p, _)) = with(|s| s.plan.take()) {
        p.discard();
    }
    send(Event::Zip);
}

pub fn cancel() {
    CANCEL.store(true, Ordering::SeqCst);
}

fn set_progress(p: Option<Progress>) {
    with(|s| s.progress = p);
    send(Event::Zip);
}

fn set_message(m: String) {
    with(|s| s.message = Some(m));
    send(Event::Zip);
}

fn start(export: bool, job: impl std::future::Future<Output = ()> + Send + 'static) -> bool {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return false;
    }
    CANCEL.store(false, Ordering::SeqCst);
    set_progress(Some(Progress { export, done: 0, total: 0 }));
    crate::rt::rt().spawn(async move {
        job.await;
        set_progress(None);
        RUNNING.store(false, Ordering::SeqCst);
    });
    true
}

/// Writes every memo of [repo] to [out]. If it fails or is cancelled, the half-written file is deleted.
pub fn export(repo: Arc<Repo>, server: Option<String>, token: Option<String>, username: String, display_name: String, out: std::path::PathBuf) {
    start(true, async move {
        let cancel = Arc::new(AtomicBool::new(false));
        let watcher = {
            let c = cancel.clone();
            tokio::spawn(async move {
                loop {
                    if CANCEL.load(Ordering::SeqCst) {
                        c.store(true, Ordering::SeqCst);
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
            })
        };
        let r = memozip::export(repo, server, token, username, display_name, out.clone(), cancel.clone(), |d, n| set_progress(Some(Progress { export: true, done: d, total: n }))).await;
        watcher.abort();
        match r {
            Ok(res) => {
                let mut m = plural(res.memos as i64, "Exported {n} memo and {files} attached files.", "Exported {n} memos and {files} attached files.", &[("files", &res.attachments)]);
                if res.missing > 0 {
                    m.push_str("\n\n");
                    m.push_str(&plural(res.missing as i64, "{n} attached file couldn't be fetched from your server and isn't in the file.", "{n} attached files couldn't be fetched from your server and aren't in the file.", &[]));
                }
                set_message(m);
            }
            Err(e) => {
                let removed = std::fs::remove_file(&out).is_ok() || !out.exists();
                if cancel.load(Ordering::SeqCst) {
                    set_message(if removed { t("The export was stopped. The unfinished ZIP file was deleted.").into() } else { t("The ZIP file it was writing is incomplete and couldn't be deleted. Delete it yourself; it's not a usable export.").into() });
                } else {
                    let mut m = f("The export didn't finish: {error}", &[("error", &crate::plain::cause(&e))]);
                    if !removed {
                        m.push_str("\n\n");
                        m.push_str(t("The ZIP file it was writing is incomplete and couldn't be deleted. Delete it yourself; it's not a usable export."));
                    }
                    set_message(m);
                }
            }
        }
    });
}

/// Reads the ZIP at [path] for [repo]'s account; the question then shows in Settings.
pub fn read(path: std::path::PathBuf, repo: Arc<Repo>) {
    start(false, async move {
        discard_plan();
        let r = tokio::task::spawn_blocking(move || {
            let res = memozip::read(&path, &repo, &CANCEL);
            (res, repo.account_key.clone())
        })
        .await;
        match r {
            Ok((Ok(plan), key)) => {
                with(|s| s.plan = Some((Arc::new(plan), key)));
                send(Event::Zip);
            }
            Ok((Err(ReadError::NotAMemoZip), _)) => set_message(t("There are no memos in that file. Pick a Memos export, or a ZIP file with Markdown or text files in it.").into()),
            Ok((Err(ReadError::Failed(e)), _)) => {
                if !CANCEL.load(Ordering::SeqCst) {
                    set_message(f("The import didn't finish: {error}", &[("error", &crate::plain::cause(&e))]));
                }
            }
            Err(e) => set_message(f("The import didn't finish: {error}", &[("error", &e)])),
        }
    });
}

/// "Import" on the question: creates the memos in [repo], which must be the account the ZIP was read for.
pub fn import(repo: Arc<Repo>) {
    let Some((plan, key)) = plan() else { return };
    if key != repo.account_key {
        discard_plan();
        return;
    }
    with(|s| s.plan = None);
    let total = plan.memos.len();
    start(false, async move {
        let r = tokio::task::spawn_blocking(move || memozip::import_plan(&plan, &repo, &CANCEL, |d, n| set_progress(Some(Progress { export: false, done: d, total: n })))).await;
        match r {
            Ok(made) if CANCEL.load(Ordering::SeqCst) && made < total => set_message(f("The import was stopped after {done} of {total} memos. The memos already imported stay.", &[("done", &made), ("total", &total)])),
            Ok(made) => set_message(plural(made as i64, "Imported {n} memo.", "Imported {n} memos.", &[])),
            Err(e) => set_message(f("The import didn't finish: {error}", &[("error", &e)])),
        }
    });
}
