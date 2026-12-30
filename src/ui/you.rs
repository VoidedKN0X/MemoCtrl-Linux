// SPDX-License-Identifier: GPL-3.0-only
//! You (YouScreen.kt, and the Archive, Attachments and Servers and accounts pages of SettingsScreens.kt):
//! who you're signed in as, sync, the archive, attachments, calendar, places, saved views, the server,
//! settings, accounts, sign out, and About.

use std::rc::Rc;

use adw::prelude::*;

use crate::api::Visibility;
use crate::data::accounts::{self, ServerApi};
use crate::data::{db, ziptasks};
use crate::events::Event;
use crate::i18n::{f, plural, t};
use crate::rt;
use crate::ui::widgets::*;
use crate::ui::window::Window;

const SPONSOR_URL: &str = "https://github.com/sponsors/VoidedKN0X";
const REPO_URL: &str = "https://github.com/VoidedKN0X/MemoCtrl-Linux";
const ISSUES_URL: &str = "https://github.com/VoidedKN0X/MemoCtrl-Linux/issues";
const LICENCE_URL: &str = "https://www.gnu.org/licenses/gpl-3.0.html";

/// A pushed page with a header (ScreenTopBar).
pub fn sub_page(title: &str, child: &impl IsA<gtk::Widget>) -> adw::NavigationPage {
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&BackBar::new(title, None).hb);
    tv.set_content(Some(child));
    adw::NavigationPage::builder().title(title).child(&tv).build()
}

/// For checking screens on a device (MEMOCTRL_PAGE).
pub fn open_named(w: &Window, name: &str) {
    match name {
        "toast" => w.toast("A message that is long enough to wrap over two lines"),
        "settings" => w.push(&crate::ui::settings::page(w)),
        "accounts" => w.push(&accounts_page(w)),
        "archive" => w.push(&archive_page(w)),
        "attachments" => w.push(&attachments_page(w)),
        "calendar" => w.push(&crate::ui::calendar::page(w)),
        "places" => w.push(&crate::ui::places::page(w)),
        "views" => w.push(&crate::ui::views::page(w)),
        "editor" => crate::ui::editor::open(w, crate::ui::editor::Start::New(None)),
        "lockon" => crate::ui::lock::enable(w),
        "lockoff" => crate::ui::lock::disable(w),
        "local" => rt::spawn_local(async move {
            rt::run(accounts::use_without_server()).await;
        }),
        "move" => {
            let list = accounts::accounts();
            if let (Some(l), Some(t)) = (list.iter().find(|a| a.is_local()), list.iter().find(|a| !a.is_local())) {
                let (lk, tk, w2) = (l.key(), t.key(), w.clone());
                rt::spawn_local(async move {
                    let n = rt::run(async move { accounts::move_local_memos(&lk, &tk).await }).await;
                    w2.toast(&plural(n as i64, "Moved {n} memo. It uploads when the server can be reached", "Moved {n} memos. They upload when the server can be reached", &[]));
                    accounts::sync_in_background();
                });
            }
        }
        "signout-all" => rt::spawn_local(async move {
            for a in accounts::accounts() {
                let k = a.key();
                let _ = rt::run(async move { accounts::sign_out(&k).await }).await;
            }
        }),
        "server" => {
            if let Some(a) = accounts::accounts().into_iter().find(|a| !a.is_local()) {
                rt::spawn_local(async move { rt::run(async move { accounts::switch_to(&a.key()).await }).await });
            }
        }
        "add" => w.push(&crate::ui::signin::page(w, true)),
        n if n.starts_with("memo:") => {
            let idx: usize = n[5..].parse().unwrap_or(0);
            if let Some(m) = accounts::active().and_then(|s| s.repo.list_memos().into_iter().nth(idx)) {
                w.push(&crate::ui::detail::memo_page(w, &m.identifier));
            }
        }
        n if n.starts_with("edit:") => {
            let idx: usize = n[5..].parse().unwrap_or(0);
            if let Some(m) = accounts::active().and_then(|s| s.repo.list_memos().into_iter().nth(idx)) {
                crate::ui::editor::open(w, crate::ui::editor::Start::Edit(m.identifier));
            }
        }
        // For the walk through the pages (MEMOCTRL_TEST_SOAK): whatever there is of each.
        #[cfg(feature = "testhooks")]
        "newest-tag" | "tag-actions" | "tag-name" => {
            let tags: Vec<String> = accounts::active().map(|s| s.repo.list_tags()).unwrap_or_default();
            match (tags.first(), name) {
                (Some(tag), "newest-tag") => w.push(&crate::ui::memos::tag_page(w, tag)),
                (Some(tag), "tag-name") => crate::ui::tags::rename(w, tag, 2),
                (Some(tag), _) => crate::ui::tags::tag_actions(w, tag),
                _ => {}
            }
        }
        #[cfg(feature = "testhooks")]
        "shared" => {
            if let Some(id) = accounts::active().and_then(|s| s.repo.list_memos().into_iter().filter_map(|m| m.remote_id).nth(1)) {
                w.push(&crate::ui::detail::shared_page(w, &id));
            }
        }
        #[cfg(feature = "testhooks")]
        "a-view" | "view-form" => {
            let (w, form) = (w.clone(), name == "view-form");
            if let Some(s) = accounts::active() {
                rt::spawn_local(async move {
                    let r = s.remote().clone();
                    let Some(v) = rt::run(async move { r.list_views().await }).await.ok().and_then(|l| l.into_iter().nth(1)) else { return };
                    if form {
                        crate::ui::views::view_dialog(&w, Some(v), std::rc::Rc::new(|| {}));
                    } else {
                        w.push(&crate::ui::views::view_memos_page(&w, &v.title, &v.filter));
                    }
                });
            }
        }
        n if n.starts_with("tag:") => w.push(&crate::ui::memos::tag_page(w, &n[4..])),
        _ => w.push(&page(w)),
    }
}

pub fn page(win: &Window) -> adw::NavigationPage {
    let col = column();
    build(win, &col);
    let page = sub_page(t("You"), &scrolled(&col));
    let (w, c) = (win.clone(), col.clone());
    page.connect_showing(move |_| {
        clear(&c);
        build(&w, &c);
    });
    let (w, c) = (win.clone(), col.clone());
    win.on(Event::Session, &col, move || {
        clear(&c);
        build(&w, &c);
    });
    page
}

fn sync_title(st: &crate::data::repo::SyncStatus) -> String {
    if st.syncing {
        t("Syncing…").into()
    } else if st.error.is_some() {
        t("Last sync failed").into()
    } else if st.unsynced > 0 {
        plural(st.unsynced as i64, "{n} change waiting to sync", "{n} changes waiting to sync", &[])
    } else {
        t("Everything is synced").into()
    }
}

fn build(win: &Window, col: &gtk::Box) {
    let Some(s) = accounts::active() else { return };
    let acc = s.account.clone();
    let head = hbox(16);
    head.set_margin_start(8);
    head.set_margin_bottom(8);
    head.append(&gtk::Label::builder().label(crate::ui::home::initials(&acc.title())).css_classes(["avatar-tile"]).valign(gtk::Align::Center).build());
    let info = vbox(4);
    info.set_valign(gtk::Align::Center);
    let tl = label(&acc.title(), &["title-2"]);
    tl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    tl.set_lines(2);
    info.append(&tl);
    let sub = label(if acc.is_local() { t("No server · memos stay on this phone") } else { &acc.host }, &["mono", "dim-label"]);
    sub.set_ellipsize(gtk::pango::EllipsizeMode::End);
    sub.set_lines(3);
    info.append(&sub);
    if !acc.is_local() {
        let mut meta = vec![];
        if !acc.username.trim().is_empty() && acc.username != acc.title() {
            meta.push(format!("@{}", acc.username));
        }
        meta.push(acc.server_name());
        if let Some(v) = &acc.server_version {
            meta.push(f("Memos {version}", &[("version", &v.trim_start_matches('v'))]));
        }
        info.append(&label(&meta.join("  ·  "), &["caption", "dim-label"]));
    }
    head.append(&info);
    col.append(&head);

    if acc.is_local() {
        let g = group(Some(t("On this phone")), Some(t("These memos aren't on any server and aren't backed up. Move them to a server account to keep them safe and see them elsewhere.")));
        g.add(&move_local_row(win, &acc.key()));
        col.append(&g);
    } else {
        let g = group(Some(t("Sync")), None);
        let st = s.repo.status();
        let r = adw::ActionRow::builder().title(glib_escape(&sync_title(&st))).subtitle(glib_escape(st.error.as_deref().unwrap_or(t("Memos are kept on this phone and work offline. Changes sync to your server.")))).activatable(true).build();
        r.set_subtitle_lines(0);
        let i = gtk::Image::from_icon_name(if st.error.is_some() { "memoctrl-cloud-off-symbolic" } else { "memoctrl-sync-symbolic" });
        i.add_css_class(if st.error.is_some() { "error-icon" } else { "accent-text" });
        r.add_prefix(&i);
        r.add_suffix(&crate::ui::memos::sync_button(win));
        let w = win.clone();
        r.connect_activated(move |_| crate::ui::memos::manual_sync(&w, None, None));
        let (r2, rp) = (r.clone(), s.repo.clone());
        win.on(Event::Sync, &r, move || {
            let st = rp.status();
            r2.set_title(&glib_escape(&sync_title(&st)));
            r2.set_subtitle(&glib_escape(st.error.as_deref().unwrap_or(t("Memos are kept on this phone and work offline. Changes sync to your server."))));
        });
        g.add(&r);
        col.append(&g);
    }

    let g = group(None, None);
    let w = win.clone();
    g.add(&nav_row(t("Archive"), Some(t("Memos you put away. Restore or delete them here")), Some("memoctrl-archive-symbolic"), move || w.push(&archive_page(&w))));
    let w = win.clone();
    g.add(&nav_row(t("Attachments"), Some(t("Every picture and file in your memos")), Some("mail-attachment-symbolic"), move || w.push(&attachments_page(&w))));
    let w = win.clone();
    g.add(&nav_row(t("Calendar"), Some(t("Your memos by day")), Some("x-office-calendar-symbolic"), move || w.push(&crate::ui::calendar::page(&w))));
    let w = win.clone();
    g.add(&nav_row(t("Places"), Some(t("Memos with a location, on a map")), Some("mark-location-symbolic"), move || w.push(&crate::ui::places::page(&w))));
    if s.remote().supports_social() {
        let w = win.clone();
        g.add(&nav_row(t("Saved views"), Some(t("Your Memos shortcuts: named filters kept on the server")), Some("memoctrl-filter-symbolic"), move || w.push(&crate::ui::views::page(&w))));
    }
    col.append(&g);

    if !acc.is_local() {
        let g = group(Some(t("Server")), None);
        let mut parts = vec![];
        if !acc.is_encrypted() {
            parts.push(t("Not encrypted (HTTP)").to_string());
        }
        parts.push(
            match acc.default_visibility {
                Visibility::Private => t("New memos are private by default"),
                Visibility::Protected => t("New memos are visible to signed-in users by default"),
                Visibility::Public => t("New memos are public by default"),
                Visibility::Space => t("New memos are visible to space members by default"),
            }
            .to_string(),
        );
        if acc.api == ServerApi::V0 {
            parts.push(t("Memos 0.21 API").into());
        }
        g.add(&row(&acc.host, Some(&parts.join("  ·  ")), Some("network-server-symbolic")));
        col.append(&g);
    }

    let g = group(None, None);
    let w = win.clone();
    g.add(&nav_row(t("Settings"), None, Some("emblem-system-symbolic"), move || w.push(&crate::ui::settings::page(&w))));
    let w = win.clone();
    g.add(&nav_row(t("Servers and accounts"), None, Some("system-switch-user-symbolic"), move || w.push(&accounts_page(&w))));
    let (w, a2, rp) = (win.clone(), acc.clone(), s.repo.clone());
    g.add(&danger_row(if acc.is_local() { t("Delete local memos") } else { t("Sign out") }, None, "application-exit-symbolic", move || {
        let (key, w3) = (a2.key(), w.clone());
        if a2.is_local() {
            confirm(w.widget(), t("Delete memos on this phone?"), t("Every memo, picture and file kept only on this phone is deleted for good. They aren't on any server, so they can't be brought back."), t("Delete local memos"), true, move || sign_out(&w3, key.clone()));
        } else {
            let n = rp.status().unsynced;
            let body = if n > 0 { plural(n as i64, "{n} change hasn't synced yet and will be lost. Memos on your server stay there.", "{n} changes haven't synced yet and will be lost. Memos on your server stay there.", &[]) } else { t("Memos kept on this phone for this account are removed. They stay on your server.").into() };
            confirm(w.widget(), &f("Sign out of {server}?", &[("server", &a2.server_name())]), &body, t("Sign out"), true, move || sign_out(&w3, key.clone()));
        }
    }));
    col.append(&g);

    let g = group(Some(t("About")), None);
    let w = win.clone();
    g.add(&nav_row(t("Report a bug"), Some(t("Found a problem or have an idea? Open an issue on GitHub")), Some("memoctrl-bug-symbolic"), move || open_uri(w.widget(), ISSUES_URL)));
    let w = win.clone();
    g.add(&nav_row(t("Source code"), Some("github.com/VoidedKN0X/MemoCtrl-Linux"), Some("memoctrl-code-symbolic"), move || open_uri(w.widget(), REPO_URL)));
    let w = win.clone();
    g.add(&nav_row(t("Licence"), Some(t("GNU General Public License v3.0")), Some("x-office-document-symbolic"), move || open_uri(w.widget(), LICENCE_URL)));
    col.append(&g);
    let w = win.clone();
    let support = gtk::Button::builder().css_classes(["pill"]).margin_top(16).build();
    support.set_child(Some(&adw::ButtonContent::builder().icon_name("memoctrl-heart-symbolic").label(t("Support MemoCtrl")).build()));
    crate::ui::fit::button(&support);
    support.connect_clicked(move |_| open_uri(w.widget(), SPONSOR_URL));
    col.append(&support);
    let l = label(t("MemoCtrl is free and open source. Sponsor development on GitHub"), &["caption", "dim-label"]);
    l.set_justify(gtk::Justification::Center);
    l.set_xalign(0.5);
    col.append(&l);
    let v = gtk::Label::builder().label(f("MemoCtrl {version} · VKNXWorks", &[("version", &env!("CARGO_PKG_VERSION"))]).to_uppercase()).css_classes(["footer-badges"]).wrap(true).justify(gtk::Justification::Center).margin_top(12).build();
    col.append(&v);
    // Wraps (centred) when large text or a longer translation is wider than the screen.
    col.append(&gtk::Label::builder().label(t("GOOGLE-FREE · TELEMETRY-FREE · ARM64")).css_classes(["footer-badges"]).wrap(true).justify(gtk::Justification::Center).build());
}

fn glib_escape(s: &str) -> String {
    gtk::glib::markup_escape_text(s).to_string()
}

fn sign_out(win: &Window, key: String) {
    let w = win.clone();
    rt::spawn_local(async move {
        match rt::run(async move { accounts::sign_out(&key).await }).await {
            Ok(say) if say.is_empty() => {}
            Ok(say) => {
                info_dialog(w.widget(), t("Signed out on this phone"), &say.join("\n\n"));
            }
            Err(()) => {
                info_dialog(w.widget(), t("Couldn't be saved"), t("Nothing was deleted or signed out. Is this phone's storage full?"));
            }
        }
    });
}

// ---------- Servers and accounts ----------

pub fn accounts_page(win: &Window) -> adw::NavigationPage {
    let col = column();
    let build = {
        let (w, col) = (win.clone(), col.clone());
        move || {
            clear(&col);
            let list = accounts::accounts();
            let active = accounts::active().map(|s| s.account.key());
            let g = group(None, Some(t("Tap an account to switch to it. Each account keeps its own memos on this phone.")));
            for a in &list {
                let is_active = Some(a.key()) == active;
                let sub = if a.is_local() {
                    t("No server · memos stay on this phone").to_string()
                } else {
                    let mut p = vec![];
                    if !a.username.trim().is_empty() && a.username != a.title() {
                        p.push(format!("@{}", a.username));
                    }
                    p.push(a.host.clone());
                    if !a.is_encrypted() {
                        p.push(t("Not encrypted (HTTP)").into());
                    }
                    p.join("  ·  ")
                };
                let r = row(&a.title(), Some(&sub), None);
                if is_active {
                    r.add_suffix(&gtk::Label::builder().label(t("Active")).css_classes(["tag-chip"]).valign(gtk::Align::Center).build());
                } else {
                    r.set_activatable(true);
                    let key = a.key();
                    r.connect_activated(move |_| {
                        let key = key.clone();
                        rt::spawn_local(async move { rt::run(async move { accounts::switch_to(&key).await }).await });
                    });
                }
                let out = gtk::Button::builder().icon_name("application-exit-symbolic").css_classes(["flat", "circular"]).tooltip_text(t("Sign out of this account")).valign(gtk::Align::Center).build();
                let (w2, a2) = (w.clone(), a.clone());
                out.connect_clicked(move |_| {
                    let (key, w3) = (a2.key(), w2.clone());
                    if a2.is_local() {
                        confirm(w2.widget(), t("Delete memos on this phone?"), t("Every memo, picture and file kept only on this phone is deleted for good. They aren't on any server, so they can't be brought back."), t("Delete local memos"), true, move || sign_out(&w3, key.clone()));
                    } else {
                        confirm(w2.widget(), &f("Sign out of {server}?", &[("server", &a2.server_name())]), t("Memos kept on this phone for this account are removed, including changes that haven't synced. They stay on your server."), t("Sign out"), true, move || sign_out(&w3, key.clone()));
                    }
                });
                r.add_suffix(&out);
                g.add(&r);
            }
            col.append(&g);
            let g = group(None, None);
            let w2 = w.clone();
            g.add(&nav_row(t("Add a server or account"), None, Some("list-add-symbolic"), move || w2.push(&crate::ui::signin::page(&w2, true))));
            // "Use without a server" as an account of its own, when there isn't one yet.
            if !list.iter().any(|a| a.is_local()) {
                g.add(&action_row(t("Use without a server"), Some(t("Keep memos only on this phone")), Some("phone-symbolic"), || {
                    rt::spawn_local(async move {
                        rt::run(async move { accounts::use_without_server().await }).await;
                    });
                }));
            }
            col.append(&g);
            if let Some(local) = list.iter().find(|a| a.is_local()) {
                let g = group(Some(t("On this phone")), Some(t("These memos aren't on any server and aren't backed up. Move them to a server account to keep them safe and see them elsewhere.")));
                g.add(&move_local_row(&w, &local.key()));
                col.append(&g);
            }
        }
    };
    build();
    let build = Rc::new(build);
    let b = build.clone();
    win.on(Event::Session, &col, move || b());
    sub_page(t("Servers and accounts"), &scrolled(&col))
}

/// "Move memos to a server": pick one of your server accounts, and every memo kept only on this phone
/// becomes a new memo there, uploaded by the next sync. Without a server account yet, it offers to add one.
pub fn move_local_row(win: &Window, local_key: &str) -> adw::ActionRow {
    let count = db::all_for_sync(local_key).iter().filter(|m| !m.is_deleted).count();
    let r = nav_row(t("Move memos to a server"), Some(&plural(count as i64, "{n} memo kept only on this phone", "{n} memos kept only on this phone", &[])), Some("send-to-symbolic"), {
        let (w, lk) = (win.clone(), local_key.to_string());
        move || {
            let servers: Vec<_> = accounts::accounts().into_iter().filter(|a| !a.is_local()).collect();
            if servers.is_empty() {
                let d = adw::AlertDialog::new(Some(t("Add a server first")), Some(t("Sign in to a Memos server, then come back here to move your memos to it. Signing in doesn't change the memos on this phone.")));
                d.connect_map(|d| crate::ui::widgets::whole_buttons(d.upcast_ref()));
                d.add_responses(&[("cancel", t("Cancel")), ("add", t("Add a server or account"))]);
                d.set_response_appearance("add", adw::ResponseAppearance::Suggested);
                let w2 = w.clone();
                d.connect_response(None, move |_, r| {
                    if r == "add" {
                        w2.push(&crate::ui::signin::page(&w2, true));
                    }
                });
                d.present(Some(w.widget()));
                return;
            }
            let opts: Vec<(String, String)> = servers
                .iter()
                .map(|a| {
                    let mut p = vec![a.title()];
                    if !a.username.trim().is_empty() && a.username != a.title() {
                        p.push(format!("@{}", a.username));
                    }
                    p.push(a.host.clone());
                    p.dedup();
                    (a.key(), p.join("  ·  "))
                })
                .collect();
            let (w2, lk2) = (w.clone(), lk.clone());
            choice_sheet(w.widget(), t("Move to"), opts, None, move |key| {
                let Some(acc) = accounts::accounts().into_iter().find(|a| a.key() == key) else { return };
                let n = db::all_for_sync(&lk2).iter().filter(|m| !m.is_deleted).count();
                let (w3, lk3) = (w2.clone(), lk2.clone());
                confirm(w2.widget(), &f("Move to {name}?", &[("name", &acc.title())]), &plural(n as i64, "{n} memo, with its pictures and files, becomes a new memo on {server} and is uploaded with the next sync. Until then it waits on this phone, also offline. \"On this phone\" is removed afterwards.", "{n} memos, with their pictures and files, become new memos on {server} and are uploaded with the next sync. Until then they wait on this phone, also offline. \"On this phone\" is removed afterwards.", &[("server", &acc.server_name())]), t("Move"), false, move || {
                    let (w4, lk4, key2) = (w3.clone(), lk3.clone(), key.clone());
                    rt::spawn_local(async move {
                        let moved = rt::run(async move { accounts::move_local_memos(&lk4, &key2).await }).await;
                        w4.toast(&plural(moved as i64, "Moved {n} memo. It uploads when the server can be reached", "Moved {n} memos. They upload when the server can be reached", &[]));
                        accounts::sync_in_background();
                    });
                });
            });
        }
    });
    r
}

// ---------- Archive and attachments ----------

/// Archived memos: restore them to the timeline, or delete them for good.
pub fn archive_page(win: &Window) -> adw::NavigationPage {
    let stack = gtk::Stack::new();
    let list = crate::ui::memos::MemoList::new(win, 24);
    stack.add_named(&list.scroller, Some("list"));
    stack.add_named(&message_view("memoctrl-archive-symbolic", t("Nothing archived"), t("Archive a memo from its menu to take it off your timeline without deleting it."), None), Some("empty"));
    let reload = {
        let (list, stack) = (list.clone(), stack.clone());
        move || {
            let Some(s) = accounts::active() else { return };
            let memos = s.repo.list_archived();
            stack.set_visible_child_name(if memos.is_empty() { "empty" } else { "list" });
            list.set(memos);
        }
    };
    reload();
    win.on(Event::Db, &stack, reload);
    sub_page(t("Archive"), &stack)
}

/// Every picture and file in your memos, newest first.
pub fn attachments_page(win: &Window) -> adw::NavigationPage {
    let col = vbox(8);
    let switch = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).css_classes(["linked"]).halign(gtk::Align::Center).margin_top(8).build();
    let pics = gtk::ToggleButton::builder().label(t("Pictures")).active(true).build();
    let fls = gtk::ToggleButton::builder().label(t("Files")).group(&pics).build();
    switch.append(&pics);
    switch.append(&fls);
    col.append(&switch);
    let body = vbox(8);
    body.set_margin_start(16);
    body.set_margin_end(16);
    body.set_margin_bottom(24);
    let sc = scrolled(&body);
    col.append(&sc);
    let render = {
        let (body, pics) = (body.clone(), pics.clone());
        move || {
            let Some(s) = accounts::active() else { return };
            let all = s.repo.list_resources();
            clear(&body);
            if pics.is_active() {
                let images: Vec<_> = all.into_iter().filter(|r| r.is_image()).collect();
                match crate::ui::attachments::image_grid(&images, None, None) {
                    Some(g) => body.append(&g),
                    None => body.append(&message_view("image-x-generic-symbolic", t("No pictures yet"), t("Pictures you add to memos show up here."), None)),
                }
            } else {
                let other: Vec<_> = all.into_iter().filter(|r| !r.is_image()).collect();
                match crate::ui::attachments::attachment_chips(&other, None) {
                    Some(c) => body.append(&c),
                    None => body.append(&message_view("mail-attachment-symbolic", t("No files yet"), t("Files you attach to memos show up here."), None)),
                }
            }
        }
    };
    render();
    let render = Rc::new(render);
    {
        let r = render.clone();
        pics.connect_toggled(move |_| r());
    }
    let r = render.clone();
    win.on(Event::Db, &col, move || r());
    let _ = ziptasks::progress();
    sub_page(t("Attachments"), &col)
}
