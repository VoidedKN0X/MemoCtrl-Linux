// SPDX-License-Identifier: GPL-3.0-only
//! One memo in full (MemoDetailScreen.kt, SharedMemoScreen.kt, LinkPreviews.kt): your own memo from the
//! phone, or a memo read straight from the server (someone else's, or one yours links to), with link
//! previews, reactions, linked memos and comments.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Mutex;

use adw::prelude::*;

use crate::api::{LinkPreview, Remote, RemoteMemo};
use crate::data::db::{self, ResourceEntity};
use crate::data::{accounts, markdown, prefs};
use crate::events::Event;
use crate::i18n::t;
use crate::rt;
use crate::ui::markdown::Actions;
use crate::ui::memos::*;
use crate::ui::widgets::*;
use crate::ui::window::Window;

fn page_with(title: &str, child: &impl IsA<gtk::Widget>, header: &adw::HeaderBar) -> adw::NavigationPage {
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(header);
    tv.set_content(Some(child));
    adw::NavigationPage::builder().title(title).child(&tv).build()
}

fn meta_line(parts: Vec<String>) -> gtk::Label {
    let l = label(&parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("  ·  "), &["mono", "dim-label"]);
    l.set_margin_top(8);
    l
}

/// Your memo from the phone: all its text (selectable), pictures, files and location.
pub fn memo_page(win: &Window, id: &str) -> adw::NavigationPage {
    let header = BackBar::new(t("Memo"), None).hb;
    let edit = gtk::Button::builder().icon_name("document-edit-symbolic").tooltip_text(t("Edit")).build();
    let more = gtk::Button::builder().icon_name("view-more-symbolic").tooltip_text(t("More")).build();
    header.pack_end(&more);
    header.pack_end(&edit);
    let holder = vbox(0);
    holder.set_vexpand(true);
    let page = page_with(t("Memo"), &holder, &header);
    let seen = Rc::new(Cell::new(false));
    let last_sig = Rc::new(RefCell::new(String::new()));
    let current: Rc<RefCell<Option<db::MemoEntity>>> = Rc::new(RefCell::new(None));
    {
        let (w, c) = (win.clone(), current.clone());
        edit.connect_clicked(move |_| {
            if let Some(m) = c.borrow().as_ref() {
                crate::ui::editor::open(&w, crate::ui::editor::Start::Edit(m.identifier.clone()));
            }
        });
    }
    {
        let (w, c) = (win.clone(), current.clone());
        more.connect_clicked(move |b| {
            let m = c.borrow().clone();
            if let Some(m) = m {
                memo_actions(&w, b, &m);
            }
        });
    }
    let reload = {
        let (w, holder, id, seen, page, edit, more, sig) = (win.clone(), holder.clone(), id.to_string(), seen.clone(), page.clone(), edit.clone(), more.clone(), last_sig.clone());
        move || {
            let memo = accounts::active().and_then(|s| s.repo.get_memo(&id)).filter(|m| !m.is_deleted);
            let Some(m) = memo else {
                // Deleted (here or on another device during a sync) while open: go back.
                if seen.get() {
                    if w.nav().visible_page().as_ref() == Some(&page) {
                        w.pop();
                    } else {
                        w.nav().remove(&page);
                    }
                    return;
                }
                clear(&holder);
                holder.append(&message_view("system-search-symbolic", t("Memo not found"), t("It may have been deleted."), None));
                edit.set_visible(false);
                more.set_visible(false);
                return;
            };
            seen.set(true);
            let s = format!("{:?}", m);
            if *sig.borrow() == s {
                return;
            }
            sig.replace(s);
            current.replace(Some(m.clone()));
            edit.set_visible(!m.archived);
            more.set_visible(true);
            clear(&holder);
            let col = vbox(12);
            col.set_margin_start(16);
            col.set_margin_end(16);
            col.set_margin_bottom(32);
            col.append(&memo_header(&relative_time(m.date), m.pinned, m.needs_sync, Some(m.visibility), None, None));
            col.append(&memo_body(&w, &m, false, None, true));
            if let Some(c) = tag_chips(&w, &m.content) {
                col.append(&c);
            }
            if let Some(s) = accounts::active() {
                if let Some(lp) = link_previews(&m.content, s.remote()) {
                    col.append(&lp);
                }
            }
            col.append(&meta_line(vec![
                full_date_time(m.date),
                visibility_description(m.visibility).into(),
                if m.archived { t("Archived").into() } else { String::new() },
                if m.needs_sync { t("Not synced yet").into() } else { String::new() },
            ]));
            // Reactions, linked memos and comments live on the server only (Memos 0.27 and newer).
            if let Some(rid) = &m.remote_id {
                if let Some(soc) = crate::ui::social::memo_social(&w, rid, m.visibility, m.archived, true) {
                    col.append(&soc);
                }
            }
            holder.append(&scrolled(&col));
        }
    };
    let reload = Rc::new(reload);
    reload();
    let r = reload.clone();
    win.on(Event::Db, &holder, move || r());
    page
}

/// Whether the server lets you change [memo]: its author and administrators may. No until known.
pub fn can_change(memo: &RemoteMemo, done: impl Fn(bool) + 'static) {
    let Some(s) = accounts::active() else { return done(false) };
    if memo.creator_id.is_some() && memo.creator_id.as_deref() == Some(s.account.remote_identifier.as_str()) {
        return done(true);
    }
    rt::spawn_local(async move {
        let r = s.remote().clone();
        done(rt::run(async move { r.is_admin().await }).await);
    });
}

fn remote_resources(m: &RemoteMemo) -> Vec<ResourceEntity> {
    m.resources
        .iter()
        .map(|r| ResourceEntity { identifier: r.remote_id.clone(), remote_id: Some(r.remote_id.clone()), account_key: String::new(), date: r.date, filename: r.filename.clone(), uri: r.uri.clone(), local_uri: None, mime_type: r.mime_type.clone(), memo_id: None })
        .collect()
}

/// The text, tags, pictures, files and location of a memo that comes straight from the server.
/// Its task boxes can be ticked when [can_tick]; [on_changed] gets the memo with the new text.
pub fn remote_memo_body(win: &Window, memo: &RemoteMemo, server: &str, can_tick: bool, on_changed: Rc<dyn Fn(RemoteMemo)>, selectable: bool) -> gtk::Box {
    let b = vbox(10);
    let w = win.clone();
    let mut actions = Actions { on_checkbox: None, on_tag: Some(Rc::new(move |tag| w.push(&tag_page(&w, &tag)))) };
    if can_tick {
        let m = memo.clone();
        actions.on_checkbox = Some(Rc::new(move |checked, range| {
            let Some(content) = markdown::toggled_task_text(&m.content, checked, range) else { return };
            let Some(s) = accounts::active() else { return };
            let (m2, on) = (m.clone(), on_changed.clone());
            rt::spawn_local(async move {
                let local = db::get_memo_by_remote(&m2.remote_id, &s.repo.account_key).filter(|l| !l.is_deleted);
                // Your own memo that is also on the phone: changed there first and synced, like in your timeline.
                let ok = match local {
                    Some(l) => s.repo.update_memo(&l.identifier, crate::data::repo::MemoEdit { content: Some(content.clone()), ..Default::default() }, false).is_ok(),
                    None => {
                        let (r, id, c) = (s.remote().clone(), m2.remote_id.clone(), content.clone());
                        match rt::run(async move { r.update_memo(&id, crate::api::MemoChange { content: Some(c), ..Default::default() }).await }).await {
                            Ok(_) => true,
                            Err(e) => {
                                if let Some(w) = Window::current() {
                                    w.toast(&e.message());
                                }
                                false
                            }
                        }
                    }
                };
                if ok {
                    let mut n = m2.clone();
                    n.content = content;
                    on(n);
                }
            });
        }));
    }
    if !memo.content.trim().is_empty() {
        b.append(&crate::ui::markdown::render(&memo.content, Some(server), actions, selectable));
    }
    if let Some(c) = tag_chips(win, &memo.content) {
        b.append(&c);
    }
    let res = remote_resources(memo);
    let (images, others): (Vec<_>, Vec<_>) = res.into_iter().partition(|r| r.is_image());
    if let Some(g) = crate::ui::attachments::image_grid(&images, Some(server), None) {
        b.append(&g);
    }
    if let Some(c) = crate::ui::attachments::attachment_chips(&others, None) {
        b.append(&c);
    }
    if let Some(l) = &memo.location {
        b.append(&crate::ui::attachments::location_row(l, None));
    }
    b
}

/// A memo someone shared on the server, as a card (Explore, saved views). Tapping it opens it in full.
pub fn explore_card(win: &Window, memo: &RemoteMemo, server: &str, on_open: Option<Rc<dyn Fn()>>, on_changed: Rc<dyn Fn(RemoteMemo)>) -> gtk::Widget {
    let col = vbox(10);
    col.add_css_class("memo-card");
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_top(5);
    col.set_margin_bottom(5);
    let author = memo.creator.as_ref().map(|u| u.name.clone()).filter(|n| !n.trim().is_empty());
    col.append(&memo_header(&relative_time(memo.date), false, false, Some(memo.visibility), author.as_deref(), None));
    let body_holder = vbox(0);
    body_holder.set_margin_end(14);
    body_holder.append(&remote_memo_body(win, memo, server, false, on_changed.clone(), false));
    col.append(&body_holder);
    // The boxes become tickable once it's known that you may change the memo.
    if markdown::has_tasks(&memo.content) {
        let (w, m, bh, srv) = (win.clone(), memo.clone(), body_holder.clone(), server.to_string());
        can_change(memo, move |ok| {
            if ok {
                clear(&bh);
                bh.append(&remote_memo_body(&w, &m, &srv, true, on_changed.clone(), false));
            }
        });
    }
    if let Some(open) = on_open {
        col.add_css_class("pressable");
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, n, _, _| {
            if n == 1 {
                open();
            }
        });
        col.add_controller(click);
    }
    col.upcast()
}

/// A memo read straight from the server: one that someone shared, or one a memo of yours links to.
pub fn shared_page(win: &Window, remote_id: &str) -> adw::NavigationPage {
    let header = BackBar::new(t("Memo"), None).hb;
    let copy_b = gtk::Button::builder().icon_name("edit-copy-symbolic").tooltip_text(t("Copy text")).visible(false).build();
    let link_b = gtk::Button::builder().icon_name("insert-link-symbolic").tooltip_text(t("Share link")).visible(false).build();
    header.pack_end(&link_b);
    header.pack_end(&copy_b);
    let holder = vbox(0);
    holder.set_vexpand(true);
    holder.append(&loading_view());
    let page = page_with(t("Memo"), &holder, &header);
    let current: Rc<RefCell<Option<RemoteMemo>>> = Rc::new(RefCell::new(None));
    {
        let (w, c) = (win.clone(), current.clone());
        copy_b.connect_clicked(move |_| {
            if let Some(m) = c.borrow().as_ref() {
                copy(&m.content);
                w.toast(t("Copied"));
            }
        });
    }
    {
        let (w, c) = (win.clone(), current.clone());
        link_b.connect_clicked(move |_| {
            if let (Some(m), Some(s)) = (c.borrow().as_ref(), accounts::active()) {
                copy(&s.remote().memo_url(&m.remote_id));
                w.toast(t("Link copied"));
            }
        });
    }
    let show_cell: Rc<RefCell<Option<Rc<dyn Fn(RemoteMemo)>>>> = Rc::new(RefCell::new(None));
    let show: Rc<dyn Fn(RemoteMemo)> = {
        let (w, holder, current, copy_b, link_b, cell) = (win.clone(), holder.clone(), current.clone(), copy_b.clone(), link_b.clone(), Rc::downgrade(&show_cell));
        Rc::new(move |m: RemoteMemo| {
            let Some(s) = accounts::active() else { return };
            current.replace(Some(m.clone()));
            copy_b.set_visible(true);
            link_b.set_visible(true);
            clear(&holder);
            let col = vbox(12);
            col.set_margin_start(16);
            col.set_margin_end(16);
            col.set_margin_bottom(32);
            let author = m.creator.as_ref().map(|u| u.name.clone()).filter(|n| !n.trim().is_empty());
            col.append(&memo_header(&relative_time(m.date), m.pinned, false, Some(m.visibility), author.as_deref(), None));
            let host = s.account.host.clone();
            let cell2 = cell.clone();
            let on_changed: Rc<dyn Fn(RemoteMemo)> = Rc::new(move |n| {
                let f = cell2.upgrade().and_then(|c| c.borrow().clone());
                if let Some(f) = f {
                    f(n);
                }
            });
            let body = vbox(0);
            body.append(&remote_memo_body(&w, &m, &host, false, on_changed.clone(), true));
            col.append(&body);
            let note = label(t("Only the author of this memo or an administrator can tick its tasks."), &["dim-label", "caption"]);
            note.set_visible(false);
            col.append(&note);
            if markdown::has_tasks(&m.content) {
                let (w2, m2, body2, note2, host2) = (w.clone(), m.clone(), body.clone(), note.clone(), host.clone());
                can_change(&m, move |ok| {
                    if ok {
                        clear(&body2);
                        body2.append(&remote_memo_body(&w2, &m2, &host2, true, on_changed.clone(), true));
                    } else {
                        note2.set_visible(true);
                    }
                });
            }
            if let Some(lp) = link_previews(&m.content, s.remote()) {
                col.append(&lp);
            }
            col.append(&meta_line(vec![full_date_time(m.date), visibility_description(m.visibility).into(), if m.archived { t("Archived").into() } else { String::new() }]));
            let mine = m.creator_id.is_some() && m.creator_id.as_deref() == Some(s.account.remote_identifier.as_str());
            if let Some(soc) = crate::ui::social::memo_social(&w, &m.remote_id, m.visibility, m.archived, mine) {
                col.append(&soc);
            }
            holder.append(&scrolled(&col));
        })
    };
    show_cell.replace(Some(show.clone()));
    // Kept alive by the page.
    unsafe { page.set_data("show", show_cell.clone()) };
    // Its closure holds the screen: let go when the screen closes (release.rs).
    {
        let c = show_cell.clone();
        crate::ui::release::on_close(&page, move || drop(c.take()));
    }
    let attempt = Rc::new(Cell::new(0u32));
    let load_cell: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let load: Rc<dyn Fn()> = {
        let (holder, current, show, id, lc) = (holder.clone(), current.clone(), show.clone(), remote_id.to_string(), Rc::downgrade(&load_cell));
        Rc::new(move || {
            let Some(s) = accounts::active() else { return };
            let (holder, current, show, id, lc) = (holder.clone(), current.clone(), show.clone(), id.clone(), lc.clone());
            attempt.set(attempt.get() + 1);
            rt::spawn_local(async move {
                let r = s.remote().clone();
                match rt::run(async move { r.get_memo(&id).await }).await {
                    Ok(m) => show(m),
                    Err(e) => {
                        // A reload that fails keeps what is already on screen.
                        if current.borrow().is_none() {
                            clear(&holder);
                            holder.append(&error_view(&e.message(), move || {
                                let f = lc.upgrade().and_then(|c| c.borrow().clone());
                                if let Some(f) = f {
                                    f();
                                }
                            }));
                        }
                    }
                }
            });
        })
    };
    load_cell.replace(Some(load.clone()));
    unsafe { page.set_data("load", load_cell.clone()) };
    // Its closure holds the screen: let go when the screen closes (release.rs).
    {
        let c = load_cell.clone();
        crate::ui::release::on_close(&page, move || drop(c.take()));
    }
    load();
    let l = load.clone();
    win.on(Event::Live, &holder, move || l());
    page
}

/// Opens a memo by its server name: from the phone when it's there, else from the server.
pub fn open_remote(win: &Window, name: &str) {
    let local = accounts::active().and_then(|s| db::get_memo_by_remote(name, &s.repo.account_key)).filter(|m| !m.is_deleted);
    match local {
        Some(m) => win.push(&memo_page(win, &m.identifier)),
        None => win.push(&shared_page(win, name)),
    }
}

// ---------- Link previews ----------

/// What the server answered for a link since the app started; a missing preview is remembered as well.
static SEEN: Mutex<Option<HashMap<String, Option<LinkPreview>>>> = Mutex::new(None);

/// Cards with the title and description of the first few links in a memo. The Memos server looks them
/// up (Memos 0.29 and newer); the phone never contacts those websites. A link's picture is on that
/// website, so it only shows with "Load pictures from other websites" on.
pub fn link_previews(content: &str, remote: &Remote) -> Option<gtk::Widget> {
    let p = prefs::load();
    if !p.link_previews || !remote.supports_social() {
        return None;
    }
    let host = remote.host();
    let links = markdown::links_in(content, Some(&host), 3);
    if links.is_empty() {
        return None;
    }
    let col = vbox(8);
    for link in links {
        let slot = vbox(0);
        col.append(&slot);
        let key = format!("{host}\n{link}");
        let known = SEEN.lock().unwrap().as_ref().and_then(|m| m.get(&key).cloned());
        let fill = {
            let (slot, link, ext) = (slot.clone(), link.clone(), p.external_images);
            move |pv: Option<LinkPreview>| {
                let Some(pv) = pv else { return };
                let card = vbox(0);
                card.add_css_class("link-card");
                if ext && crate::api::is_web(&pv.image) {
                    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).can_shrink(true).build();
                    pic.set_size_request(-1, 140);
                    crate::ui::images::load_into(&pic, &pv.image, 800);
                    card.append(&pic);
                }
                let inner = vbox(3);
                inner.set_margin_start(14);
                inner.set_margin_end(14);
                inner.set_margin_top(10);
                inner.set_margin_bottom(10);
                if !pv.title.is_empty() {
                    let l = label(&pv.title, &["heading"]);
                    l.set_lines(2);
                    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    inner.append(&l);
                }
                if !pv.description.is_empty() {
                    let l = label(&pv.description, &["caption", "dim-label"]);
                    l.set_lines(3);
                    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    inner.append(&l);
                }
                let h = reqwest::Url::parse(&link).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or(link.clone());
                inner.append(&label(&h, &["mono", "dim-label"]));
                card.append(&inner);
                let b = gtk::Button::builder().child(&card).css_classes(["flat"]).build();
                let l2 = link.clone();
                b.connect_clicked(move |b| crate::ui::markdown::open_link(b, &l2));
                slot.append(&b);
            }
        };
        match known {
            Some(pv) => fill(pv),
            None => {
                let r = remote.clone();
                let (l2, k2) = (link.clone(), key.clone());
                rt::spawn_local(async move {
                    // A failed lookup (offline) isn't remembered; "nothing to show" is.
                    if let Ok(found) = rt::run(async move { r.link_preview(&l2).await }).await {
                        SEEN.lock().unwrap().get_or_insert_with(HashMap::new).insert(k2, found.clone());
                        fill(found);
                    }
                });
            }
        }
    }
    Some(col.upcast())
}
