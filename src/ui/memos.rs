// SPDX-License-Identifier: GPL-3.0-only
//! The Memos tab and a tag's memos (MemosScreen.kt, MemoCard.kt, Sync.kt): the timeline with pinned
//! memos first, a card per memo with its menu, the sync button and the syncs you start yourself.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::api::Visibility;
use crate::data::db::MemoEntity;
use crate::data::{accounts, markdown, prefs};
use crate::events::Event;
use crate::i18n::{f, plural, t};
use crate::rt;
use crate::ui::markdown::Actions;
use crate::ui::widgets::*;
use crate::ui::window::Window;

// ---------- Visibility ----------

pub fn visibility_label(v: Visibility) -> &'static str {
    match v {
        Visibility::Private => t("Private"),
        Visibility::Protected => t("Signed-in users"),
        Visibility::Public => t("Public"),
        Visibility::Space => t("Space members"),
    }
}

pub fn visibility_description(v: Visibility) -> &'static str {
    match v {
        Visibility::Private => t("Only you"),
        Visibility::Protected => t("Everyone with an account on your server"),
        Visibility::Public => t("Anyone, including people who aren't signed in"),
        Visibility::Space => t("Members of your space"),
    }
}

pub fn visibility_icon(v: Visibility) -> &'static str {
    match v {
        Visibility::Private => "system-lock-screen-symbolic",
        Visibility::Protected => "system-users-symbolic",
        Visibility::Public => "memoctrl-public-symbolic",
        Visibility::Space => "auth-smartcard-symbolic",
    }
}

/// "5 minutes ago", "Yesterday", "3 Mar" (DateUtils.getRelativeTimeSpanString).
pub fn relative_time(ms: i64) -> String {
    let now = crate::util::now_ms();
    let diff = (now - ms).max(0);
    let min = diff / 60_000;
    if min < 60 {
        return plural(min, "{n} minute ago", "{n} minutes ago", &[]);
    }
    let hours = min / 60;
    if hours < 24 {
        return plural(hours, "{n} hour ago", "{n} hours ago", &[]);
    }
    let days = crate::util::today() - crate::util::local_day(ms);
    if days == 1 {
        return t("Yesterday").into();
    }
    if days < 7 {
        return plural(days, "{n} day ago", "{n} days ago", &[]);
    }
    let Some(d) = crate::util::local(ms) else { return String::new() };
    let this_year = crate::util::local(now).map(|n| n.year()) == Some(d.year());
    crate::i18n::format_date(&d, if this_year { "%e %b" } else { "%e %b %Y" }).trim().to_string()
}

/// "1 May 2024, 14:05" (a long date and a short time).
pub fn full_date_time(ms: i64) -> String {
    crate::util::local(ms).map(|d| crate::i18n::format_date(&d, "%e %B %Y, %H:%M")).map(|s| s.trim().to_string()).unwrap_or_default()
}

// ---------- Cards ----------

/// The header of a card: when, by whom, pinned, who can see it, not synced, and the ⋮ menu.
pub fn memo_header(time: &str, pinned: bool, unsynced: bool, visibility: Option<Visibility>, author: Option<&str>, menu: Option<Rc<dyn Fn(&gtk::Button)>>) -> gtk::Box {
    let row = hbox(8);
    row.set_margin_top(if menu.is_none() { 10 } else { 0 });
    row.set_margin_bottom(if menu.is_none() { 4 } else { 0 });
    let tl = gtk::Label::builder().label(time.to_uppercase()).css_classes(["memo-time"]).build();
    row.append(&tl);
    if let Some(a) = author {
        row.append(&gtk::Label::builder().label(format!("@{a}")).css_classes(["memo-author"]).ellipsize(gtk::pango::EllipsizeMode::End).build());
    }
    if pinned {
        let i = icon("view-pin-symbolic", 14, &["accent-text"]);
        i.set_tooltip_text(Some(t("Pinned")));
        row.append(&i);
    }
    if let Some(v) = visibility {
        let i = icon(visibility_icon(v), 14, &["dim-label"]);
        i.set_tooltip_text(Some(visibility_label(v)));
        row.append(&i);
    }
    if unsynced {
        let i = icon("memoctrl-cloud-off-symbolic", 14, &["error-icon"]);
        i.set_tooltip_text(Some(t("Not synced yet")));
        row.append(&i);
    }
    let sp = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    sp.set_hexpand(true);
    row.append(&sp);
    if let Some(m) = menu {
        let b = gtk::Button::builder().icon_name("view-more-symbolic").css_classes(["flat", "circular", "dim-label"]).tooltip_text(t("More")).valign(gtk::Align::Center).build();
        b.connect_clicked(move |b| m(b));
        row.append(&b);
    }
    row
}

/// A memo's #tags as small chips; tapping one opens that tag.
pub fn tag_chips(win: &Window, content: &str) -> Option<gtk::Widget> {
    let tags = markdown::extract_tags(content);
    if tags.is_empty() {
        return None;
    }
    let fb = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).column_spacing(6).row_spacing(6).homogeneous(false).max_children_per_line(30).build();
    for tag in tags {
        let b = gtk::Button::builder().label(format!("#{tag}")).css_classes(["tag-chip"]).build();
        if let Some(l) = b.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            l.set_max_width_chars(24);
        }
        let w = win.clone();
        b.connect_clicked(move |_| w.push(&tag_page(&w, &tag)));
        let child = gtk::FlowBoxChild::builder().child(&b).focusable(false).build();
        fb.append(&child);
    }
    Some(fb.upcast())
}

/// A new text for a memo whose text was [old] on the screen. False: the memo is gone.
pub fn change_text(repo: &crate::data::repo::Repo, id: &str, old: String, new: String) -> bool {
    let r = repo.update_seen(id, crate::data::repo::MemoEdit { content: Some(new), ..Default::default() }, &crate::data::repo::Seen { content: old, files: vec![], visibility: None }, false);
    if let (true, Some(w)) = (r.as_ref().is_ok_and(|s| s.second), Window::current()) {
        w.toast(t("Changed on another device too. That text is now a second memo."));
    }
    r.is_ok()
}

/// Ticks or unticks a "- [ ]" task: only the box itself changes in the memo's text.
fn toggle_task(memo_id: String, content: String, checked: bool, range: std::ops::Range<usize>) {
    let Some(new) = markdown::toggled_task_text(&content, checked, range) else { return };
    if let Some(s) = accounts::active() {
        let _ = change_text(&s.repo, &memo_id, content, new);
    }
}

/// The text, pictures, files and location of a memo. Task checkboxes can be ticked right here.
pub fn memo_body(win: &Window, memo: &MemoEntity, preview: bool, on_show_more: Option<Rc<dyn Fn()>>, selectable: bool) -> gtk::Box {
    let b = vbox(10);
    let server = accounts::active().map(|s| s.account.host.clone());
    let (text, cut) = if preview { markdown::extract_preview(&memo.content, markdown::PREVIEW_MAX_WIDTH) } else { (memo.content.clone(), false) };
    let (id, content) = (memo.identifier.clone(), memo.content.clone());
    let w = win.clone();
    let actions = Actions {
        on_checkbox: Some(Rc::new(move |checked, range| toggle_task(id.clone(), content.clone(), checked, range))),
        on_tag: Some(Rc::new(move |tag| w.push(&tag_page(&w, &tag)))),
    };
    if !text.trim().is_empty() {
        b.append(&crate::ui::markdown::render(&text, server.as_deref(), actions, selectable));
    }
    // Easter egg: a memo that is just "42" gets the question it answers.
    if memo.content.trim() == "42" {
        b.append(&label(t("…the answer to life, the universe and everything 🌌"), &["egg"]));
    }
    if cut {
        if let Some(more) = on_show_more {
            let l = gtk::Button::builder().label(t("Show more")).css_classes(["flat", "show-more"]).halign(gtk::Align::Start).build();
            l.connect_clicked(move |_| more());
            b.append(&l);
        }
    }
    let (images, others): (Vec<_>, Vec<_>) = memo.resources.iter().cloned().partition(|r| r.is_image());
    if let Some(g) = crate::ui::attachments::image_grid(&images, None, None) {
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

/// One memo in a list: when it was written, its text (shortened, with "Show more"), pictures,
/// attachments and location.
pub fn memo_card(win: &Window, memo: &MemoEntity) -> gtk::Widget {
    let gesture = prefs::load().edit_gesture;
    let default_vis = accounts::active().map(|s| s.account.default_visibility);
    let col = vbox(0);
    col.add_css_class("memo-card");
    col.add_css_class("pressable");
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_top(5);
    col.set_margin_bottom(5);
    let m = memo.clone();
    let w = win.clone();
    let menu: Rc<dyn Fn(&gtk::Button)> = Rc::new(move |b: &gtk::Button| memo_actions(&w, b, &m));
    col.append(&memo_header(&relative_time(memo.date), memo.pinned, memo.needs_sync, Some(memo.visibility).filter(|v| Some(*v) != default_vis), None, Some(menu.clone())));
    let inner = vbox(10);
    inner.set_margin_end(14);
    let (w, id) = (win.clone(), memo.identifier.clone());
    let open: Rc<dyn Fn()> = Rc::new(move || w.push(&crate::ui::detail::memo_page(&w, &id)));
    inner.append(&memo_body(win, memo, true, Some(open.clone()), false));
    if let Some(c) = tag_chips(win, &memo.content) {
        inner.append(&c);
    }
    col.append(&inner);
    let (w, id) = (win.clone(), memo.identifier.clone());
    let edit: Rc<dyn Fn()> = Rc::new(move || crate::ui::editor::open(&w, crate::ui::editor::Start::Edit(id.clone())));
    let click = gtk::GestureClick::new();
    let presses = Rc::new(Cell::new(0u32));
    {
        let p = presses.clone();
        click.connect_pressed(move |_, _, _, _| p.set(p.get() + 1));
    }
    {
        let (edit, open, g) = (edit.clone(), open.clone(), gesture.clone());
        click.connect_released(move |_, n, _, _| match (g.as_str(), n) {
            ("SINGLE", 1) => edit(),
            ("DOUBLE", 2) => edit(),
            ("DOUBLE", 1) => {
                // Wait: this may become a double-tap.
                let (open, p, mine) = (open.clone(), presses.clone(), presses.get());
                glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                    if p.get() == mine {
                        open();
                    }
                });
            }
            ("SINGLE", _) | ("DOUBLE", _) => {}
            (_, 1) => open(),
            _ => {}
        });
    }
    col.add_controller(click);
    let (w, m, col2) = (win.clone(), memo.clone(), col.clone());
    on_long_press(&col, move || {
        if gesture == "LONG" {
            crate::ui::editor::open(&w, crate::ui::editor::Start::Edit(m.identifier.clone()));
        } else {
            memo_actions(&w, &col2, &m);
        }
    });
    col.upcast()
}

/// The ⋮ menu of a memo.
pub fn memo_actions(win: &Window, anchor: &impl IsA<gtk::Widget>, memo: &MemoEntity) {
    let Some(s) = accounts::active() else { return };
    let repo = s.repo.clone();
    let mut actions = vec![];
    let id = memo.identifier.clone();
    if memo.archived {
        let (r, i) = (repo.clone(), id.clone());
        actions.push(SheetAction::new(t("Restore"), "edit-undo-symbolic", move || r.restore_memo(&i)));
    } else {
        let (r, i) = (repo.clone(), id.clone());
        if memo.pinned {
            actions.push(SheetAction::new(t("Unpin"), "view-pin-symbolic", move || {
                let _ = r.update_memo(&i, crate::data::repo::MemoEdit { pinned: Some(false), ..Default::default() }, false);
            }));
        } else {
            actions.push(SheetAction::new(t("Pin to the top"), "view-pin-symbolic", move || {
                let _ = r.update_memo(&i, crate::data::repo::MemoEdit { pinned: Some(true), ..Default::default() }, false);
            }));
        }
        let (w, i) = (win.clone(), id.clone());
        actions.push(SheetAction::new(t("Edit"), "document-edit-symbolic", move || crate::ui::editor::open(&w, crate::ui::editor::Start::Edit(i.clone()))));
        let (w, c) = (win.clone(), memo.content.clone());
        actions.push(SheetAction::new(t("Share"), "document-send-symbolic", move || share_text(&w, &c)));
        let (w, c) = (win.clone(), memo.content.clone());
        actions.push(SheetAction::new(t("Copy text"), "edit-copy-symbolic", move || {
            copy(&c);
            w.toast(t("Copied"));
        }));
        if let Some(rid) = &memo.remote_id {
            let url = s.remote().memo_url(rid);
            if !url.is_empty() {
                let w = win.clone();
                actions.push(SheetAction::new(t("Share link"), "insert-link-symbolic", move || {
                    copy(&url);
                    w.toast(t("Link copied"));
                }));
            }
        }
        let (r, i) = (repo.clone(), id.clone());
        actions.push(SheetAction::new(t("Archive"), "memoctrl-archive-symbolic", move || r.archive_memo(&i)));
    }
    let (w, r, i) = (win.clone(), repo.clone(), id.clone());
    actions.push(SheetAction::danger(t("Delete"), "user-trash-symbolic", move || {
        let (r, i) = (r.clone(), i.clone());
        confirm(w.widget(), t("Delete this memo?"), t("It's removed from your server too. This can't be undone."), t("Delete"), true, move || r.delete_memo(&i));
    }));
    let title = memo.content.lines().find(|l| !l.trim().is_empty()).map(|l| l.trim().chars().take(80).collect::<String>()).unwrap_or_else(|| t("Memo").into());
    let _ = anchor;
    action_sheet(win.widget(), &title, Some(&relative_time(memo.date)), actions);
}

/// Shares memo text: there's no share sheet on Phosh, so the text goes to the app you pick, as a file.
pub fn share_text(win: &Window, text: &str) {
    let p = crate::data::files::cache_dir("open").join(format!("{}.txt", t("Memo")));
    if std::fs::write(&p, text).is_ok() {
        crate::ui::attachments::open_file(win.widget(), &p, true);
    }
}

// ---------- Syncing ----------

/// A sync the user asked for (pull down, the sync button). Unlike background syncs, it explains problems.
pub fn manual_sync(win: &Window, allow_version: Option<String>, done: Option<Rc<dyn Fn()>>) {
    let Some(s) = accounts::active() else { return };
    if s.account.is_local() {
        return;
    }
    crate::api::ask_again();
    let w = win.clone();
    rt::spawn_local(async move {
        let av = allow_version.clone();
        let r = rt::run(async move {
            match accounts::check_sync(false, av.as_deref()).await {
                accounts::SyncCheck::Allowed => match s.repo.sync().await {
                    Ok(_) => {
                        if let Some(v) = av {
                            accounts::accept_version(&v);
                        }
                        Ok(None)
                    }
                    Err(e) => Err(e.message()),
                },
                accounts::SyncCheck::Blocked(m) => Ok(Some((None, m.unwrap_or_else(|| t("This server's Memos version isn't supported.").into())))),
                accounts::SyncCheck::NeedsConfirmation(v, m) => Ok(Some((Some(v), m))),
            }
        })
        .await;
        if let Some(d) = &done {
            d();
        }
        match r {
            Ok(None) => crate::bg::clear_failure(),
            Ok(Some((None, m))) => {
                info_dialog(w.widget(), t("Unsupported Memos version"), &m);
            }
            Ok(Some((Some(v), m))) => {
                let w2 = w.clone();
                let d = adw::AlertDialog::new(Some(t("Newer Memos version")), Some(&m));
                d.connect_map(|d| crate::ui::widgets::whole_buttons(d.upcast_ref()));
                d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Sync anyway"))]);
                d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
                d.connect_response(None, move |_, r| {
                    if r == "ok" {
                        manual_sync(&w2, Some(v.clone()), None);
                    }
                });
                d.present(Some(w.widget()));
            }
            Err(m) => {
                info_dialog(w.widget(), t("Sync didn't finish"), &f("{error}\n\nYour changes are kept on this phone and sync next time.", &[("error", &m)]));
            }
        }
    });
}

/// Sync state at a glance: spinning while syncing, a count of changes waiting, red when the last sync
/// failed. Nothing without a server.
pub fn sync_button(win: &Window) -> gtk::Widget {
    let overlay = gtk::Overlay::new();
    let b = gtk::Button::builder().css_classes(["flat", "circular"]).valign(gtk::Align::Center).build();
    let badge = gtk::Label::builder().css_classes(["sync-badge"]).halign(gtk::Align::End).valign(gtk::Align::Start).visible(false).can_target(false).build();
    overlay.set_child(Some(&b));
    overlay.add_overlay(&badge);
    let running = Rc::new(Cell::new(false));
    let update = {
        let (b, badge, running) = (b.clone(), badge.clone(), running.clone());
        move || {
            let Some(s) = accounts::active() else { return };
            if s.account.is_local() {
                b.set_visible(false);
                return;
            }
            let st = s.repo.status();
            badge.set_visible(false);
            b.remove_css_class("error-icon");
            if st.syncing || running.get() {
                let sp = adw::Spinner::new();
                sp.set_size_request(18, 18);
                b.set_child(Some(&sp));
                b.set_sensitive(false);
                b.set_tooltip_text(Some(t("Syncing…")));
            } else if st.error.is_some() {
                b.set_child(Some(&icon("memoctrl-cloud-off-symbolic", 16, &["error-icon"])));
                b.set_sensitive(true);
                b.set_tooltip_text(Some(t("Last sync failed. Sync now")));
            } else if st.unsynced > 0 {
                b.set_child(Some(&icon("memoctrl-sync-symbolic", 16, &[])));
                badge.set_label(&st.unsynced.min(99).to_string());
                badge.set_visible(true);
                b.set_sensitive(true);
                b.set_tooltip_text(Some(&plural(st.unsynced as i64, "{n} change not synced yet. Sync now", "{n} changes not synced yet. Sync now", &[])));
            } else {
                b.set_child(Some(&icon("memoctrl-sync-symbolic", 16, &["dim-label"])));
                b.set_sensitive(true);
                b.set_tooltip_text(Some(t("Sync now")));
            }
        }
    };
    update();
    let update = Rc::new(update);
    {
        let u = update.clone();
        win.on(Event::Sync, &overlay, move || u());
    }
    let (w, running2, u) = (win.clone(), running.clone(), update.clone());
    b.connect_clicked(move |_| {
        running2.set(true);
        u();
        let (r3, u3) = (running2.clone(), u.clone());
        manual_sync(&w, None, Some(Rc::new(move || {
            r3.set(false);
            u3();
        })));
    });
    overlay.upcast()
}

// ---------- The timeline ----------

const PAGE: usize = 40;

/// A list of memo cards that keeps the cards of unchanged memos and shows more as you scroll.
pub struct MemoList {
    pub scroller: gtk::ScrolledWindow,
    pub list: gtk::Box,
    /// Shown after the cards (the archive's search results).
    pub footer: gtk::Box,
    cards: RefCell<HashMap<String, (String, gtk::Widget)>>,
    shown: Cell<usize>,
    memos: RefCell<Vec<MemoEntity>>,
    win: Window,
}

fn signature(m: &MemoEntity) -> String {
    format!("{}|{}|{}|{}|{:?}|{}|{}|{:?}|{:?}|{}", m.content, m.pinned, m.needs_sync, m.archived, m.visibility, m.date, m.last_modified, m.location, m.resources.iter().map(|r| r.display_uri()).collect::<Vec<_>>(), relative_time(m.date))
}

impl MemoList {
    pub fn new(win: &Window, bottom_space: i32) -> Rc<MemoList> {
        let list = vbox(0);
        list.set_margin_top(4);
        let footer = vbox(0);
        let wrap = vbox(0);
        wrap.set_margin_bottom(bottom_space);
        wrap.append(&list);
        wrap.append(&footer);
        let clamp = adw::Clamp::builder().maximum_size(720).child(&wrap).build();
        let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&clamp).build();
        let me = Rc::new(MemoList { scroller, list, footer, cards: RefCell::new(HashMap::new()), shown: Cell::new(PAGE), memos: RefCell::new(vec![]), win: win.clone() });
        let weak = Rc::downgrade(&me);
        me.scroller.connect_edge_reached(move |_, pos| {
            if pos == gtk::PositionType::Bottom {
                if let Some(m) = weak.upgrade() {
                    if m.shown.get() < m.memos.borrow().len() {
                        m.shown.set(m.shown.get() + PAGE);
                        m.render();
                    }
                }
            }
        });
        me
    }

    pub fn set(&self, memos: Vec<MemoEntity>) {
        *self.memos.borrow_mut() = memos;
        self.render();
    }

    fn render(&self) {
        // (Not `clear`: cards that haven't changed are put back; only those that really go are freed.)
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        let memos = self.memos.borrow();
        let mut old = std::mem::take(&mut *self.cards.borrow_mut());
        let mut fresh = HashMap::new();
        for m in memos.iter().take(self.shown.get()) {
            let sig = signature(m);
            let card = match old.remove(&m.identifier) {
                Some((s, w)) if s == sig => w,
                gone => {
                    if let Some((_, w)) = gone {
                        crate::ui::release::removed(&w);
                    }
                    memo_card(&self.win, m)
                }
            };
            self.list.append(&card);
            fresh.insert(m.identifier.clone(), (sig, card));
        }
        for (_, card) in old.values() {
            crate::ui::release::removed(card);
        }
        *self.cards.borrow_mut() = fresh;
    }

    pub fn scroll_top(&self) {
        self.scroller.vadjustment().set_value(0.0);
    }
}

/// The "New memo" button, wide while the list is at the top.
pub fn fab(win: &Window, scroller: &gtk::ScrolledWindow, text: Option<String>, above_tabs: bool) -> gtk::Button {
    let content = adw::ButtonContent::builder().icon_name("list-add-symbolic").label(t("New memo")).build();
    let b = gtk::Button::builder().child(&content).css_classes(["fab"]).halign(gtk::Align::End).valign(gtk::Align::End).tooltip_text(t("New memo")).build();
    b.connect_map(|_| crate::ui::window::fab_shown(true));
    b.connect_unmap(|_| crate::ui::window::fab_shown(false));
    if !above_tabs {
        b.add_css_class("no-tabs");
    }
    crate::ui::room::bar(win.widget(), &b);
    let w = win.clone();
    b.connect_clicked(move |_| crate::ui::editor::open(&w, crate::ui::editor::Start::New(text.clone())));
    let c = content.clone();
    scroller.vadjustment().connect_value_changed(move |a| {
        let top = a.value() < 8.0;
        c.set_label(if top { t("New memo") } else { "" });
    });
    b
}

/// The timeline: [filter] picks a tag's memos. Reloads after every change on the phone.
pub fn timeline(win: &Window, tag: Option<String>, above_tabs: bool) -> gtk::Widget {
    let overlay = gtk::Overlay::new();
    let stack = gtk::Stack::new();
    let list = MemoList::new(win, if above_tabs { 154 } else { 96 });
    stack.add_named(&list.scroller, Some("list"));
    stack.add_named(&loading_view(), Some("loading"));
    let empty_page = if tag.is_none() {
        let local = accounts::active().is_some_and(|s| s.repo.is_local());
        message_view("document-edit-symbolic", t("No memos yet"), if local { t("Capture a thought, a link or a to-do. It stays on this phone.") } else { t("Capture a thought, a link or a to-do. It syncs to your Memos server.") }, None)
    } else {
        message_view("document-edit-symbolic", t("No memos with this tag"), t("Memos you write with this tag show up here."), None)
    };
    if above_tabs {
        // (The tab bar and the "New memo" button above it, as under the list.)
        empty_page.set_margin_bottom(154);
    }
    stack.add_named(&low(&empty_page), Some("empty"));
    stack.set_visible_child_name("loading");
    overlay.set_child(Some(&stack));
    overlay.add_overlay(&fab(win, &list.scroller, tag.as_ref().map(|t| format!("#{t} ")), above_tabs));
    let top_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let reload = {
        let (list, stack, tag, top_id) = (list.clone(), stack.clone(), tag.clone(), top_id.clone());
        move || {
            let Some(s) = accounts::active() else { return };
            let all = s.repo.list_memos();
            let memos: Vec<MemoEntity> = match &tag {
                None => all,
                Some(t) => all.into_iter().filter(|m| markdown::has_tag(&m.content, t)).collect(),
            };
            stack.set_visible_child_name(if memos.is_empty() { "empty" } else { "list" });
            // A memo you just wrote appears at the top: scroll up to show it.
            let first = memos.first().map(|m| m.identifier.clone());
            let prev = top_id.replace(first.clone());
            list.set(memos);
            if prev.is_some() && first.is_some() && prev != first {
                list.scroll_top();
            }
        }
    };
    let reload = Rc::new(reload);
    {
        let r = reload.clone();
        glib::idle_add_local_once(move || r());
    }
    {
        let r = reload.clone();
        win.on(Event::Db, &overlay, move || r());
    }
    {
        // Relative times move on.
        let r = reload.clone();
        let weak = overlay.downgrade();
        // Only while the list is on screen: hidden (another tab or page) or behind another app, the
        // minute is only noted, and the list is brought up to date when it shows again.
        let stale = Rc::new(Cell::new(false));
        let hidden = |w: &gtk::Widget| {
            use gtk::gdk::prelude::ToplevelExt;
            !w.is_mapped() || w.native().and_then(|n| n.surface()).and_then(|s| s.downcast::<gtk::gdk::Toplevel>().ok()).is_some_and(|t| t.state().contains(gtk::gdk::ToplevelState::SUSPENDED))
        };
        {
            let (r, stale) = (r.clone(), stale.clone());
            glib::timeout_add_seconds_local(60, move || {
                let Some(w) = weak.upgrade() else { return glib::ControlFlow::Break };
                if hidden(w.upcast_ref()) {
                    stale.set(true);
                } else {
                    r();
                }
                glib::ControlFlow::Continue
            });
        }
        {
            // Back on screen: now, when a minute went by meanwhile.
            let (r2, stale2) = (r.clone(), stale.clone());
            overlay.connect_map(move |w| {
                if stale2.replace(false) {
                    r2();
                }
                use gtk::gdk::prelude::ToplevelExt;
                let Some(top) = w.native().and_then(|n| n.surface()).and_then(|s| s.downcast::<gtk::gdk::Toplevel>().ok()) else { return };
                // Watched once per window surface.
                if unsafe { top.data::<bool>("memoctrl-minute").is_some() } {
                    return;
                }
                unsafe { top.set_data("memoctrl-minute", true) };
                let (r3, stale3, weak3) = (r2.clone(), stale2.clone(), w.downgrade());
                top.connect_state_notify(move |t| {
                    let shown = !t.state().contains(gtk::gdk::ToplevelState::SUSPENDED) && weak3.upgrade().is_some_and(|w| w.is_mapped());
                    if shown && stale3.replace(false) {
                        r3();
                    }
                });
            });
        }
    }
    // Pull down at the top to sync.
    let w = win.clone();
    on_pull(&list.scroller, move || manual_sync(&w, None, None));
    overlay.upcast()
}

/// Calls `go` after pulling the list down from its top.
pub fn on_pull(scroller: &gtk::ScrolledWindow, go: impl Fn() + 'static) {
    let drag = gtk::GestureDrag::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    let from_top = Rc::new(Cell::new(false));
    let top = |g: &gtk::GestureDrag| g.widget().and_downcast::<gtk::ScrolledWindow>().is_some_and(|s| s.vadjustment().value() <= 0.5);
    let from = from_top.clone();
    drag.connect_drag_begin(move |g, _, _| from.set(top(g)));
    let from = from_top.clone();
    drag.connect_drag_update(move |g, dx, dy| {
        // The list would take the finger for scrolling, and the end of the pull would never be heard.
        let finger = g.device().is_some_and(|d| d.source() == gtk::gdk::InputSource::Touchscreen);
        if finger && from.get() && dy > 8.0 && dy > dx.abs() * 2.0 {
            g.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    drag.connect_drag_end(move |g, _, dy| {
        if from_top.get() && dy > 140.0 && top(g) {
            go();
        }
    });
    scroller.add_controller(drag);
}

/// A tag's memos (and its sub-tags), opened by tapping a #tag anywhere.
pub fn tag_page(win: &Window, tag: &str) -> adw::NavigationPage {
    let tv = adw::ToolbarView::new();
    let hb = BackBar::new(&format!("#{tag}"), None).hb;
    hb.pack_end(&sync_button(win));
    tv.add_top_bar(&hb);
    tv.set_content(Some(&timeline(win, Some(tag.to_string()), false)));
    adw::NavigationPage::builder().title(format!("#{tag}")).child(&tv).build()
}
