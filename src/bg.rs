// SPDX-License-Identifier: GPL-3.0-only
//! MemoCtrl's own background work (BackgroundSync.kt, LiveUpdates.kt), while it runs, also with the
//! window closed (started at login with --background while background sync is on):
//!
//! - background sync every 15 or 30 minutes, every hour or every 6 hours, optionally only on a network
//!   that isn't metered or while charging, with an optional "Background sync failed" notification.
//!   With NtfyCtrl switched on, its timer wakes MemoCtrl for each sync and MemoCtrl doesn't stay
//!   running (not with the app lock: the login is only open in a process you unlocked);
//! - live updates: while the window is open and unlocked, it stays connected to the server's event
//!   stream (Memos 0.27 and newer) and syncs as soon as something changes there.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Mutex;

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::data::{accounts, lock, prefs};
use crate::i18n::t;
use crate::ntfyctrl;
use crate::rt;

thread_local! {
    static APP: RefCell<Option<adw::Application>> = const { RefCell::new(None) };
    static HOLD: RefCell<Option<gio::ApplicationHoldGuard>> = const { RefCell::new(None) };
    static RUNNING: Cell<bool> = const { Cell::new(false) };
    static HANDED: Cell<bool> = const { Cell::new(false) };
}

static LAST_BG_SYNC: AtomicI64 = AtomicI64::new(0);
const NOTICE: &str = "sync-failed";

/// NtfyCtrl's timer starts each background sync.
pub fn handed_over() -> bool {
    ntfyctrl::in_use() && !lock::enabled()
}

/// Whether MemoCtrl starts at login and stays running for its own sync timer.
fn resident(interval: u32, handed: bool) -> bool {
    interval > 0 && !handed
}

/// Keeps the app running with the window closed while background sync is on, or hands the timer to
/// NtfyCtrl.
pub fn settings_changed() {
    let p = prefs::load();
    let handed = handed_over();
    HANDED.with(|h| h.set(handed));
    let want = resident(p.sync_interval, handed);
    if handed && p.sync_interval > 0 {
        ntfyctrl::register(&ntfyctrl::Registration {
            name: "MemoCtrl",
            enabled: true,
            topics: vec![],
            check_every_min: p.sync_interval,
            first_check_after_s: 60,
            push_min_gap_s: 0,
            extra_checks: vec![],
            resident: false,
            background_args: vec!["--background".into()],
            categories: vec![],
            settings_action: "app.show".into(),
        });
    } else {
        ntfyctrl::unregister();
    }
    prefs::set_autostart(want);
    APP.with(|a| {
        let Some(app) = a.borrow().clone() else { return };
        HOLD.with(|h| {
            let mut h = h.borrow_mut();
            if want && h.is_none() {
                *h = Some(app.hold());
            } else if !want {
                *h = None;
            }
        });
    });
    live_refresh();
}

/// Closing the window leaves MemoCtrl running.
pub fn wanted() -> bool {
    resident(prefs::load().sync_interval, handed_over())
}

pub fn start(app: &adw::Application) {
    APP.with(|a| a.replace(Some(app.clone())));
    settings_changed();
    LAST_BG_SYNC.store(crate::util::now_ms(), Ordering::SeqCst);
    glib::timeout_add_seconds_local(60, || {
        // NtfyCtrl switched on or off, or the app lock, since the last look.
        if handed_over() != HANDED.with(|h| h.get()) {
            settings_changed();
        }
        tick();
        glib::ControlFlow::Continue
    });
    ntfyctrl::install_action(app, |_, work| {
        rt::spawn_local(async move {
            // Just started for this: the account is still being opened (at most ten seconds).
            for _ in 0..100 {
                if accounts::ready() || (lock::enabled() && !lock::is_open()) {
                    break;
                }
                glib::timeout_future(std::time::Duration::from_millis(100)).await;
            }
            sync(Some(work));
        });
    });
}

fn tick() {
    let p = prefs::load();
    if p.sync_interval == 0 || HANDED.with(|h| h.get()) {
        return;
    }
    let due = LAST_BG_SYNC.load(Ordering::SeqCst) + p.sync_interval as i64 * 60_000;
    if crate::util::now_ms() < due - 15_000 {
        return;
    }
    sync(None);
}

/// One background sync, if the settings, the network and the app lock allow it now. [work] keeps a
/// process that NtfyCtrl started for this running until it's done.
fn sync(work: Option<ntfyctrl::Work>) {
    let p = prefs::load();
    if p.sync_interval == 0 || RUNNING.with(|r| r.get()) {
        return;
    }
    // Locked: the login stays encrypted until you unlock, so there's nothing to sign in with.
    if lock::enabled() && !lock::is_open() {
        return;
    }
    let Some(session) = accounts::active() else { return };
    if session.account.is_local() {
        return;
    }
    // Memos refused the token before, and that was told: nothing goes out before somebody opens MemoCtrl.
    if crate::api::is_refused(&session.account.host, &session.token) {
        return;
    }
    let monitor = gio::NetworkMonitor::default();
    if !monitor.is_network_available() || (p.sync_wifi_only && monitor.is_network_metered()) {
        return;
    }
    RUNNING.with(|r| r.set(true));
    rt::spawn_local(async move {
        if p.sync_charging && on_battery().await {
            RUNNING.with(|r| r.set(false));
            drop(work);
            return;
        }
        LAST_BG_SYNC.store(crate::util::now_ms(), Ordering::SeqCst);
        let (host, token) = (session.account.host.clone(), session.token.clone());
        let ok = rt::run(async move {
            match accounts::check_sync(true, None).await {
                accounts::SyncCheck::Allowed => session.repo.sync().await.is_ok(),
                _ => true,
            }
        })
        .await;
        let refused = crate::api::is_refused(&host, &token);
        if ok && !refused {
            withdraw(NOTICE);
        } else if prefs::load().sync_failure_notice {
            notify_failure(refused);
        }
        RUNNING.with(|r| r.set(false));
        drop(work);
    });
}

/// Whether the phone runs on its battery (UPower); false when that can't be read.
async fn on_battery() -> bool {
    let Ok(conn) = gio::bus_get_future(gio::BusType::System).await else { return false };
    let r = conn
        .call_future(Some("org.freedesktop.UPower"), "/org/freedesktop/UPower", "org.freedesktop.DBus.Properties", "Get", Some(&("org.freedesktop.UPower", "OnBattery").to_variant()), None, gio::DBusCallFlags::NONE, 3000)
        .await;
    r.ok().and_then(|v| v.child_value(0).as_variant()).and_then(|v| v.get::<bool>()).unwrap_or(false)
}

/// "Background sync failed": no memo text, account or server name, so it's fine on the lock screen.
fn notify_failure(refused: bool) {
    APP.with(|a| {
        if let Some(app) = a.borrow().as_ref() {
            let mut n = ntfyctrl::Note::new(t("Background sync failed"));
            let why = crate::api::ApiError::TokenInvalid.message();
            n.set_body(Some(if refused { why.as_str() } else { t("Open MemoCtrl to see why and sync again.") }));
            n.set_icon(&gio::ThemedIcon::new("com.vknxworks.MemoCtrl"));
            n.set_priority(gio::NotificationPriority::Low);
            n.set_default_action("app.show");
            ntfyctrl::send(app, Some(NOTICE), &n);
        }
    });
}

pub fn withdraw(key: &str) {
    APP.with(|a| {
        if let Some(app) = a.borrow().as_ref() {
            ntfyctrl::withdraw(app, key);
        }
    });
}

/// After a sync the user started worked: the failure notice goes.
pub fn clear_failure() {
    withdraw(NOTICE);
}

// ---------- Live updates ----------

static FOREGROUND: AtomicBool = AtomicBool::new(false);
static LIVE: Mutex<Option<(String, tokio::task::JoinHandle<()>)>> = Mutex::new(None);
static CONNECTED: AtomicBool = AtomicBool::new(false);

/// The window came to the front or went away.
pub fn set_foreground(on: bool) {
    FOREGROUND.store(on, Ordering::SeqCst);
    live_refresh();
}

/// Opens or closes the event stream to match the session, the setting and whether the window is in front.
pub fn live_refresh() {
    let session = accounts::active();
    let want = FOREGROUND.load(Ordering::SeqCst) && prefs::load().live_updates && !lock::is_locked();
    let target = session.filter(|s| want && s.remote().supports_social());
    let mut g = LIVE.lock().unwrap();
    let key = target.as_ref().map(|s| format!("{}#{:p}", s.account.key(), std::sync::Arc::as_ptr(&s.repo)));
    if g.as_ref().map(|(k, _)| Some(k.clone())) == Some(key.clone()) || (g.is_none() && key.is_none()) {
        return;
    }
    if let Some((_, h)) = g.take() {
        h.abort();
        CONNECTED.store(false, Ordering::SeqCst);
    }
    let (Some(s), Some(k)) = (target, key) else { return };
    let h = rt::rt().spawn(async move {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        // Several events in a row (a memo with attachments, your own change coming back) become one sync.
        let syncer = tokio::spawn(async move {
            let mut rx = rx;
            while rx.recv().await.is_some() {
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                while rx.try_recv().is_ok() {}
                accounts::sync_in_background();
            }
        });
        let mut wait = 10u64;
        loop {
            let tx2 = tx.clone();
            let r = s
                .remote()
                .watch_changes(
                    || {
                        CONNECTED.store(true, Ordering::SeqCst);
                    },
                    move || {
                        crate::events::send(crate::events::Event::Live);
                        let _ = tx2.send(());
                    },
                )
                .await;
            if CONNECTED.swap(false, Ordering::SeqCst) {
                wait = 10;
            }
            if let Err(e) = r {
                // No event stream on this server (or behind this proxy): don't keep asking.
                if matches!(e.status(), 404 | 405 | 501) || (e.status() == 0 && matches!(e, crate::api::ApiError::Api { .. })) {
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
            wait = (wait * 2).min(300);
        }
        syncer.abort();
    });
    *g = Some((k, h));
}

#[cfg(test)]
mod tests {
    #[test]
    fn stays_running_only_for_its_own_timer() {
        assert!(super::resident(15, false));
        assert!(!super::resident(15, true));
        assert!(!super::resident(0, false));
    }
}
