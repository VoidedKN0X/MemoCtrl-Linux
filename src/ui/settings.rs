// SPDX-License-Identifier: GPL-3.0-only
//! Settings (SettingsScreens.kt, DataGroups.kt): appearance, privacy and security with the app lock and
//! the client certificate, sync, writing, search, memos as a ZIP file, and the settings as a file.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::data::{accounts, backup, certs, fprint, lock, prefs, ziptasks};
use crate::events::Event;
use crate::i18n::{f, plural, t};
use crate::rt;
use crate::ui::widgets::*;
use crate::ui::window::Window;
use crate::ui::you::sub_page;

pub fn page(win: &Window) -> adw::NavigationPage {
    let col = column();
    build(win, &col);
    let page = sub_page(t("Settings"), &scrolled(&col));
    // Rebuilt when coming back from a PIN screen.
    let (w, c) = (win.clone(), col.clone());
    page.connect_showing(move |_| {
        clear(&c);
        build(&w, &c);
    });
    zip_dialogs(win, &col);
    page
}

fn theme_name(k: &str) -> &'static str {
    match k {
        "light" => t("Light"),
        "dark" => t("Dark"),
        "black" => t("Pure black"),
        _ => t("Follow system"),
    }
}

pub fn lock_timeout_label(s: i64) -> &'static str {
    match s {
        0 => t("As soon as you leave the app"),
        60 => t("After 1 minute away"),
        300 => t("After 5 minutes away"),
        900 => t("After 15 minutes away"),
        3600 => t("After 1 hour away"),
        _ => t("Only when the app restarts"),
    }
}

pub fn interval_label(m: u32) -> &'static str {
    match m {
        15 => t("Every 15 minutes"),
        30 => t("Every 30 minutes"),
        60 => t("Every hour"),
        360 => t("Every 6 hours"),
        _ => t("Off"),
    }
}

pub fn gesture_label(g: &str) -> &'static str {
    match g {
        "SINGLE" => t("Tap"),
        "DOUBLE" => t("Double-tap"),
        "LONG" => t("Long-press"),
        _ => t("Only from the menu"),
    }
}

fn build(win: &Window, col: &gtk::Box) {
    let p = prefs::load();
    let session = accounts::active();
    let local = session.as_ref().map(|s| s.account.is_local()).unwrap_or(false);

    let g = group(Some(t("Appearance")), None);
    g.add(&choice_row(t("Theme"), crate::theme::CHOICES.iter().map(|(k, _)| (k.to_string(), theme_name(k).to_string())).collect(), Some(p.theme.clone()), Some("weather-clear-night-symbolic"), |c| {
        prefs::update(|p| p.theme = c.clone());
        crate::theme::apply(&c);
    }));
    // As on Android, the two switches of the look have no icon.
    g.add(&switch_row(t("Colour from wallpaper"), Some(t("Use your wallpaper's colour as the accent instead of this app's own")), None, p.wallpaper_colour, |on| {
        let p = prefs::update(|p| p.wallpaper_colour = on);
        crate::theme::set_options(p.wallpaper_colour, p.reduce_transparency);
    }));
    g.add(&switch_row(t("Reduce transparency"), Some(t("Solid panels instead of glass, nothing blurred")), None, p.reduce_transparency, |on| {
        let p = prefs::update(|p| p.reduce_transparency = on);
        crate::theme::set_options(p.wallpaper_colour, p.reduce_transparency);
    }));
    col.append(&g);

    let g = group(Some(t("Privacy and security")), Some(t("MemoCtrl has no analytics or tracking. It only talks to your own Memos server, and, only when you turn them on, to OpenStreetMap for the map and to other websites for their pictures.")));
    let w = win.clone();
    let sw = switch_row(t("App lock"), Some(t("Ask for an app PIN (and optionally your fingerprint) when opening MemoCtrl. While locked, your server login stays encrypted with the PIN, and the recent-apps screen hides your memos.")), Some("system-lock-screen-symbolic"), lock::enabled(), move |on| {
        if on == lock::enabled() {
            return;
        }
        if on {
            crate::ui::lock::enable(&w);
        } else {
            crate::ui::lock::disable(&w);
        }
    });
    // Back on Settings without finishing the PIN page: the switch shows the real state.
    sw.connect_map(|r| r.set_active(lock::enabled()));
    g.add(&sw);
    if lock::enabled() {
        let w = win.clone();
        g.add(&nav_row(t("Change app PIN"), Some(&f("At least {n} digits, separate from your phone's PIN", &[("n", &lock::PIN_MIN)])), Some("dialog-password-symbolic"), move || crate::ui::lock::change(&w)));
        let fp = switch_row(t("Unlock with fingerprint"), Some(t("Your fingerprint, checked by the phone itself. The PIN is still needed after a restart and every 72 hours.")), Some("auth-fingerprint-symbolic"), p.app_lock_fingerprint, {
            let w = win.clone();
            move |on| {
                if on == lock::fingerprint_enabled() {
                    return;
                }
                if !on {
                    rt::spawn_local(async { rt::run(lock::disable_fingerprint()).await });
                    return;
                }
                let (w2, stays) = (w.clone(), crate::ui::lock::page_stays(&w));
                crate::ui::lock::before_fingerprint(&w, std::rc::Rc::new(move |at| {
                    if lock::locks() != at {
                        return;
                    }
                    // Confirm your fingerprint once before it can unlock.
                    let (w, stays) = (w2.clone(), stays.clone());
                    w.toast(t("Touch the fingerprint sensor"));
                    rt::spawn_local(async move {
                        let front = w.widget().clone();
                        let matched = fprint::ask(None, || lock::locks() == at && front.is_active() && stays()).await == fprint::Answer::Match;
                        let fingers = if matched { fprint::fingers().await } else { None };
                        let ok = lock::locks() == at && rt::run(lock::enable_fingerprint(fingers)).await;
                        if lock::locks() != at {
                            return;
                        }
                        if !ok {
                            w.toast(t("Couldn't set up fingerprint unlock"));
                        }
                        w.nav().visible_page().map(|p| p.emit_by_name::<()>("showing", &[]));
                    });
                }));
            }
        });
        // Left without the PIN: the switch shows the real state again.
        fp.connect_map(|r| r.set_active(lock::fingerprint_enabled()));
        if !p.app_lock_fingerprint {
            let fp2 = fp.clone();
            fp.set_sensitive(false);
            rt::spawn_local(async move {
                let have = fprint::available().await;
                fp2.set_sensitive(have);
                if !have {
                    fp2.set_subtitle(t("Set up a fingerprint on this phone first"));
                }
            });
        }
        g.add(&fp);
        g.add(&choice_row(t("Lock again"), prefs::LOCK_TIMEOUTS.iter().map(|s| (*s, lock_timeout_label(*s).to_string())).collect(), Some(p.lock_timeout), Some("alarm-symbolic"), |v| {
            prefs::update(|p| p.lock_timeout = v);
        }));
    }
    g.add(&switch_row(t("Load pictures from other websites"), Some(t("Pictures in memos that link to other sites. Off: they show as a link, so those sites can't see when you read your memos")), Some("image-x-generic-symbolic"), p.external_images, |on| {
        prefs::update(|p| p.external_images = on);
        crate::events::send(Event::Db);
    }));
    g.add(&switch_row(t("Show in “Open with”"), Some(t("Other apps offer MemoCtrl for text and pictures, to make a memo of them")), Some("document-open-symbolic"), p.open_with, |on| {
        prefs::update(|p| p.open_with = on);
        crate::data::openwith::apply(on);
    }));
    if !local {
        let name = certs::selected_name();
        let w = win.clone();
        let sub = match &name {
            Some(n) => f("Using \"{name}\". Tap to pick another", &[("name", n)]),
            None => t("For servers behind a proxy that asks for one (mutual TLS). The certificate stays in the keyring").into(),
        };
        g.add(&nav_row(t("Client certificate"), Some(&sub), Some("auth-smartcard-symbolic"), move || pick_certificate(&w, None)));
        if name.is_some() {
            let w = win.clone();
            g.add(&danger_row(t("Stop using the certificate"), None, "system-lock-screen-symbolic", move || {
                let w2 = w.clone();
                confirm(w.widget(), t("Stop using the client certificate?"), t("MemoCtrl won't send it anymore. It stays in the file you picked it from."), t("Stop using"), true, move || {
                    let w3 = w2.clone();
                    rt::spawn_local(async move {
                        rt::run(certs::clear()).await;
                        w3.toast(t("Client certificate removed"));
                        w3.nav().visible_page().map(|p| p.emit_by_name::<()>("showing", &[]));
                    });
                });
            }));
        }
    }
    col.append(&g);

    if !local {
        let g = group(Some(t("Sync")), Some(t("MemoCtrl always syncs when you open it. Background sync also runs now and then while it's closed (it keeps running in the background and starts when you log in). It doesn't run while MemoCtrl is locked with the app lock.")));
        if session.as_ref().map(|s| s.remote().supports_social()).unwrap_or(false) {
            g.add(&switch_row(t("Live updates"), Some(t("While MemoCtrl is open, stay connected to your server and sync the moment something changes there")), Some("thunderbolt-symbolic"), p.live_updates, |on| {
                prefs::update(|p| p.live_updates = on);
            }));
            g.add(&switch_row(t("Link previews"), Some(t("Your server looks up the title and description of links in a memo you open. Your phone never contacts those websites")), Some("insert-link-symbolic"), p.link_previews, |on| {
                prefs::update(|p| p.link_previews = on);
            }));
        }
        let w = win.clone();
        g.add(&choice_row(t("Sync in the background"), prefs::SYNC_INTERVALS.iter().map(|m| (*m, interval_label(*m).to_string())).collect(), Some(p.sync_interval), Some("memoctrl-sync-symbolic"), move |v| {
            prefs::update(|p| p.sync_interval = v);
            w.nav().visible_page().map(|p| p.emit_by_name::<()>("showing", &[]));
        }));
        if p.sync_interval > 0 {
            g.add(&switch_row(t("Only on Wi-Fi"), Some(t("Wait for Wi-Fi or another network that isn't metered")), Some("network-wireless-symbolic"), p.sync_wifi_only, |on| {
                prefs::update(|p| p.sync_wifi_only = on);
            }));
            g.add(&switch_row(t("Only while charging"), Some(t("Wait until the phone is plugged in")), Some("battery-full-charging-symbolic"), p.sync_charging, |on| {
                prefs::update(|p| p.sync_charging = on);
            }));
            g.add(&switch_row(t("Tell me when it fails"), Some(t("A quiet notification when a background sync didn't work. It never shows your memos")), Some("preferences-system-notifications-symbolic"), p.sync_failure_notice, |on| {
                prefs::update(|p| p.sync_failure_notice = on);
            }));
        }
        col.append(&g);
    }

    let g = group(Some(t("Writing")), None);
    g.add(&choice_row(t("Open a memo in the editor with"), prefs::EDIT_GESTURES.iter().map(|g| (g.to_string(), gesture_label(g).to_string())).collect(), Some(p.edit_gesture.clone()), Some("document-edit-symbolic"), |v| {
        prefs::update(|p| p.edit_gesture = v.clone());
        crate::events::send(Event::Db);
    }));
    g.add(&switch_row(t("Autosave"), Some(t("Save every change as you type and sync it in the background, instead of when you tap Post")), Some("document-save-symbolic"), p.autosave, |on| {
        prefs::update(|p| p.autosave = on);
    }));
    col.append(&g);

    let g = group(Some(t("Search")), None);
    g.add(&switch_row(t("Include archived memos"), Some(t("Search results also show archived memos that match")), Some("memoctrl-archive-symbolic"), p.search_includes_archived, |on| {
        prefs::update(|p| p.search_includes_archived = on);
        crate::events::send(Event::Db);
    }));
    col.append(&g);

    memo_zip_group(win, col);
    settings_file_group(win, col);
}

/// Picks a .p12/.pfx or .pem file, asks for its password, and uses it for every server.
pub fn pick_certificate(win: &Window, done: Option<Rc<dyn Fn(String)>>) {
    lock::expect_return();
    let w = win.clone();
    gtk::FileDialog::builder().title(t("Client certificate")).build().open(Some(win.widget()), gio::Cancellable::NONE, move |r| {
        let Some(path) = r.ok().and_then(|f| f.path()) else { return };
        let Ok(bytes) = std::fs::read(&path) else { return };
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let finish = {
            let (w, done, name) = (w.clone(), done.clone(), name.clone());
            move |pem: String| {
                let (w, done, name) = (w.clone(), done.clone(), name.clone());
                rt::spawn_local(async move {
                    let n2 = name.clone();
                    if rt::run(certs::select(pem, n2)).await {
                        if let Some(d) = done {
                            d(name);
                        }
                        w.nav().visible_page().map(|p| p.emit_by_name::<()>("showing", &[]));
                    } else {
                        w.toast(t("Couldn't save your login in the keyring."));
                    }
                });
            }
        };
        if let Ok(pem) = certs::to_pem(&bytes, "") {
            finish(pem);
            return;
        }
        let pass = gtk::PasswordEntry::builder().activates_default(true).show_peek_icon(true).build();
        pass.update_property(&[gtk::accessible::Property::Label(t("Certificate password"))]);
        let d = adw::AlertDialog::new(Some(t("Certificate password")), Some(t("Leave empty if the file has no password.")));
        d.set_extra_child(Some(&pass));
        d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Use"))]);
        d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        d.set_default_response(Some("ok"));
        let w2 = w.clone();
        d.connect_response(None, move |_, r| {
            if r != "ok" {
                return;
            }
            match certs::to_pem(&bytes, &pass.text()) {
                Ok(pem) => finish(pem),
                Err(e) => w2.toast(&e),
            }
        });
        d.present(Some(w.widget()));
    });
}

// ---------- Memos as a file ----------

fn memo_zip_group(win: &Window, col: &gtk::Box) {
    let Some(s) = accounts::active() else { return };
    let g = group(Some(t("Memos as a file")), Some(t("The ZIP file uses Memos' own export format, so the Memos website (0.31 and newer) can import it too. It isn't encrypted: anyone who has the file can read your memos.")));
    let w = win.clone();
    let s2 = s.clone();
    g.add(&action_row(t("Export memos to a ZIP file"), Some(t("Every memo of this account with its attachments, also archived ones")), Some("media-zip-symbolic"), move || {
        lock::expect_return();
        let s = s2.clone();
        let d = gtk::FileDialog::builder().title(t("Export memos to a ZIP file")).initial_name(crate::data::memozip::file_name(&s.account.username)).build();
        d.save(Some(w.widget()), gio::Cancellable::NONE, move |r| {
            let Some(path) = r.ok().and_then(|f| f.path()) else { return };
            let local = s.account.is_local();
            ziptasks::export(s.repo.clone(), (!local).then(|| s.account.host.clone()), (!local).then(|| s.token.clone()), s.account.username.clone(), s.account.display_name.clone(), path);
        });
    }));
    let w = win.clone();
    g.add(&action_row(t("Import memos from a ZIP file"), Some(t("A Memos export, or any ZIP of Markdown or text files")), Some("document-open-symbolic"), move || {
        lock::expect_return();
        let d = gtk::FileDialog::builder().title(t("Import memos from a ZIP file")).build();
        d.open(Some(w.widget()), gio::Cancellable::NONE, move |r| {
            let Some(path) = r.ok().and_then(|f| f.path()) else { return };
            if let Some(s) = accounts::active() {
                ziptasks::read(path, s.repo.clone());
            }
        });
    }));
    col.append(&g);
}

/// The progress, the import question and the outcome of the ZIP jobs, while Settings shows.
fn zip_dialogs(win: &Window, anchor: &gtk::Box) {
    let shown: Rc<std::cell::RefCell<Option<adw::AlertDialog>>> = Rc::new(std::cell::RefCell::new(None));
    let update = {
        let (w, shown) = (win.clone(), shown.clone());
        move || {
            let close = |shown: &Rc<std::cell::RefCell<Option<adw::AlertDialog>>>| {
                if let Some(d) = shown.borrow_mut().take() {
                    d.set_widget_name("done");
                    d.force_close();
                }
            };
            if let Some(p) = ziptasks::progress() {
                let text = if p.total > 0 { f("{done} of {total}", &[("done", &p.done), ("total", &p.total)]) } else { t("Reading the file…").into() };
                let title = if p.export { t("Exporting memos") } else { t("Importing memos") };
                let same = shown.borrow().as_ref().map(|d| d.widget_name() == "progress").unwrap_or(false);
                if same {
                    if let Some(d) = shown.borrow().as_ref() {
                        d.set_heading(Some(title));
                        d.set_body(&text);
                    }
                    return;
                }
                close(&shown);
                let d = adw::AlertDialog::new(Some(title), Some(&text));
                d.set_widget_name("progress");
                d.add_response("cancel", t("Cancel"));
                d.set_can_close(false);
                d.connect_response(None, |_, _| ziptasks::cancel());
                d.present(Some(w.widget()));
                shown.replace(Some(d));
                return;
            }
            let Some(s) = accounts::active() else { return };
            if let Some((plan, key)) = ziptasks::plan() {
                // A ZIP read for another account is not offered for this one.
                if key != s.repo.account_key {
                    ziptasks::discard_plan();
                    return;
                }
                if shown.borrow().as_ref().map(|d| d.widget_name() == "plan").unwrap_or(false) {
                    return;
                }
                close(&shown);
                let mut body = if plan.memos.is_empty() { t("There is nothing new to import from this file.").to_string() } else { plural(plan.memos.len() as i64, "{n} memo with {files} attached files will be added to {account} as a new memo. Nothing you have is changed or replaced.", "{n} memos with {files} attached files will be added to {account} as new memos. Nothing you have is changed or replaced.", &[("files", &plan.attachments()), ("account", &s.account.title())]) };
                if plan.existing > 0 {
                    body.push_str("\n\n");
                    body.push_str(&plural(plan.existing as i64, "{n} memo is already here and is skipped.", "{n} memos are already here and are skipped.", &[]));
                }
                if plan.comments > 0 {
                    body.push_str("\n\n");
                    body.push_str(&plural(plan.comments as i64, "{n} comment is skipped: comments can only be imported by the Memos website.", "{n} comments are skipped: comments can only be imported by the Memos website.", &[]));
                }
                if !plan.memos_format {
                    body.push_str("\n\n");
                    body.push_str(t("This isn't a Memos export, so every Markdown or text file becomes one private memo."));
                }
                let d = adw::AlertDialog::new(Some(t("Import memos?")), Some(&body));
                d.set_widget_name("plan");
                if plan.memos.is_empty() {
                    d.add_response("cancel", t("Close"));
                } else {
                    d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Import"))]);
                    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
                }
                d.connect_response(None, |d, r| {
                    if d.widget_name() == "done" {
                        return;
                    }
                    match r {
                        "ok" => {
                            if let Some(s) = accounts::active() {
                                ziptasks::import(s.repo.clone());
                            }
                        }
                        _ => ziptasks::discard_plan(),
                    }
                });
                d.present(Some(w.widget()));
                shown.replace(Some(d));
                return;
            }
            if let Some(m) = ziptasks::message() {
                if shown.borrow().as_ref().map(|d| d.widget_name() == "message").unwrap_or(false) {
                    return;
                }
                close(&shown);
                let d = adw::AlertDialog::new(Some(t("Memos as a file")), Some(&m));
                d.set_widget_name("message");
                d.add_response("close", t("Close"));
                d.connect_response(None, |d, _| {
                    if d.widget_name() != "done" {
                        ziptasks::dismiss_message();
                    }
                });
                d.present(Some(w.widget()));
                shown.replace(Some(d));
                return;
            }
            close(&shown);
        }
    };
    let update = Rc::new(update);
    {
        let u = update.clone();
        glib::idle_add_local_once(move || u());
    }
    let u = update.clone();
    win.on(Event::Zip, anchor, move || u());
}

// ---------- Settings as a file ----------

fn settings_file_group(win: &Window, col: &gtk::Box) {
    let g = group(Some(t("Settings as a file")), Some(t("Only MemoCtrl's settings. No account, server address, access token, PIN, certificate or memo is in the file, and importing one never turns the app lock, Hide in screenshots or Hide in recent apps off.")));
    let w = win.clone();
    g.add(&action_row(t("Export settings"), Some(t("Save MemoCtrl's settings to a file")), Some("document-save-symbolic"), move || {
        lock::expect_return();
        let today = crate::util::to_rfc3339(crate::util::now_ms())[..10].to_string();
        let d = gtk::FileDialog::builder().title(t("Export settings")).initial_name(format!("memoctrl-settings-{today}.json")).build();
        let w2 = w.clone();
        d.save(Some(w.widget()), gio::Cancellable::NONE, move |r| {
            let Some(path) = r.ok().and_then(|f| f.path()) else { return };
            let ok = crate::data::save_as::write(&path, backup::export(&prefs::load()).as_bytes()).is_ok();
            w2.toast(if ok { t("Settings saved") } else { t("Couldn't save the settings file") });
        });
    }));
    let w = win.clone();
    g.add(&action_row(t("Import settings"), Some(t("Read settings from a file; you see what changes first")), Some("document-open-symbolic"), move || {
        lock::expect_return();
        let w2 = w.clone();
        gtk::FileDialog::builder().title(t("Import settings")).build().open(Some(w.widget()), gio::Cancellable::NONE, move |r| {
            let Some(path) = r.ok().and_then(|f| f.path()) else { return };
            // A settings file is a few hundred bytes; anything far bigger isn't one.
            let text = std::fs::metadata(&path).ok().filter(|m| m.len() as usize <= backup::MAX_BYTES).and_then(|_| std::fs::read_to_string(&path).ok());
            let parsed = match text {
                Some(t) => backup::parse(&t),
                None => Err(backup::ParseError::NotValid),
            };
            match parsed {
                Ok(b) => import_question(&w2, b),
                Err(backup::ParseError::TooNew) => w2.toast(t("That file was made by a newer MemoCtrl. Update the app first")),
                Err(backup::ParseError::NotValid) => w2.toast(t("That isn't a MemoCtrl settings file")),
            }
        });
    }));
    col.append(&g);
}

fn setting_label(key: &str) -> &'static str {
    match key {
        "editGesture" => t("Open a memo in the editor with"),
        "autosave" => t("Autosave"),
        "searchIncludesArchived" => t("Include archived memos"),
        "externalImages" => t("Load pictures from other websites"),
        "hideScreenshots" => t("Hide in screenshots"),
        "hideRecents" => t("Hide in recent apps"),
        "syncInterval" => t("Sync in the background"),
        "syncWifiOnly" => t("Only on Wi-Fi"),
        "syncCharging" => t("Only while charging"),
        "liveUpdates" => t("Live updates"),
        "linkPreviews" => t("Link previews"),
        _ => t("Show the map in Places"),
    }
}

fn value_text(v: &backup::Value) -> String {
    match v {
        backup::Value::Bool(true) => t("On").into(),
        backup::Value::Bool(false) => t("Off").into(),
        backup::Value::Gesture(g) => gesture_label(g).into(),
        backup::Value::Interval(m) => interval_label(*m).into(),
    }
}

fn import_question(win: &Window, b: backup::Backup) {
    let current = prefs::load();
    let changes = backup::changes(&current, &b.settings);
    let mut body = f("Settings file from {date}.", &[("date", &b.created_at.as_deref().map(|d| d.chars().take(10).collect::<String>()).unwrap_or("?".into()))]);
    body.push_str("\n\n");
    if changes.is_empty() {
        body.push_str(t("Your settings are already the same as in this file."));
    } else {
        body.push_str(t("These settings will be replaced:"));
        for (k, old, new) in &changes {
            body.push('\n');
            body.push_str(&f("{setting}: {old} → {new}", &[("setting", &setting_label(k)), ("old", &value_text(old)), ("new", &value_text(new))]));
        }
    }
    body.push_str("\n\n");
    body.push_str(t("The app lock, your accounts and your memos are not touched."));
    let d = adw::AlertDialog::new(Some(t("Import settings?")), Some(&body));
    if changes.is_empty() {
        d.add_response("cancel", t("Close"));
    } else {
        d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Import"))]);
        d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    }
    let w = win.clone();
    d.connect_response(Some("ok"), move |_, _| {
        let after = backup::apply(&prefs::load(), &b.settings);
        prefs::save(&after);
        w.toast(t("Settings imported"));
        w.nav().visible_page().map(|p| p.emit_by_name::<()>("showing", &[]));
        crate::events::send(Event::Db);
    });
    d.present(Some(win.widget()));
}
