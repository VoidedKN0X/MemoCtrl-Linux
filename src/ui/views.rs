// SPDX-License-Identifier: GPL-3.0-only
//! Saved views (ViewsScreen.kt): the named filters Memos keeps on the server ("shortcuts" on Memos 0.27
//! to 0.30, "views" on 0.31). They're the same ones the Memos website shows; adding, changing or
//! removing one here changes it there too. Tapping one lists your memos that match, worked out by the
//! server.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::api::{RemoteMemo, SavedView};
use crate::data::{accounts, db};
use crate::events::Event;
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::widgets::*;
use crate::ui::window::Window;

const PAGE_SIZE: usize = 30;

pub fn page(win: &Window) -> adw::NavigationPage {
    let header = BackBar::new(t("Saved views"), None).hb;
    let add = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text(t("New view")).valign(gtk::Align::Center).build();
    let holder = vbox(0);
    holder.set_vexpand(true);
    if accounts::active().is_some_and(|s| s.account.is_local()) {
        // (Nothing to load, and "Try again" would never help.)
        holder.append(&message_view("memoctrl-filter-symbolic", t("Saved views need a server"), t("They are kept on a Memos server. The memos you're looking at are only on this phone."), None));
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&header);
        tv.set_content(Some(&holder));
        return adw::NavigationPage::builder().title(t("Saved views")).child(&tv).build();
    }
    header.pack_end(&add);
    holder.append(&loading_view());
    let views: Rc<RefCell<Option<Vec<SavedView>>>> = Rc::new(RefCell::new(None));
    let cell: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let reload: Rc<dyn Fn()> = {
        let (w, holder, views, me) = (win.clone(), holder.clone(), views.clone(), Rc::downgrade(&cell));
        Rc::new(move || {
            let Some(s) = accounts::active() else { return };
            let (w, holder, views, me) = (w.clone(), holder.clone(), views.clone(), me.clone());
            rt::spawn_local(async move {
                let r = s.remote().clone();
                let res = rt::run(async move { r.list_views().await }).await;
                let again: Rc<dyn Fn()> = Rc::new(move || {
                    let f = me.upgrade().and_then(|c| c.borrow().clone());
                    if let Some(f) = f {
                        f();
                    }
                });
                match res {
                    Ok(list) => {
                        views.replace(Some(list.clone()));
                        clear(&holder);
                        if list.is_empty() {
                            let (w2, a2) = (w.clone(), again.clone());
                            holder.append(&message_view("memoctrl-filter-symbolic", t("No saved views"), t("A saved view is a name for a filter, such as all pinned memos. They are the same ones the Memos website shows."), Some((t("New view"), Box::new(move || view_dialog(&w2, None, a2.clone()))))));
                            return;
                        }
                        let col = column();
                        let g = group(None, Some(t("Kept on your server and shared with the Memos website. Hold a view to change or delete it.")));
                        for v in list {
                            let title = if v.title.trim().is_empty() { t("Untitled view").to_string() } else { v.title.clone() };
                            let r = nav_row(&title, Some(&v.filter), Some("memoctrl-filter-symbolic"), {
                                let (w3, v3) = (w.clone(), v.clone());
                                move || w3.push(&view_memos_page(&w3, &v3.title, &v3.filter))
                            });
                            let (w4, v4, a4) = (w.clone(), v.clone(), again.clone());
                            on_long_press(&r, move || {
                                let (w5, v5, a5) = (w4.clone(), v4.clone(), a4.clone());
                                let (w6, v6, a6) = (w4.clone(), v4.clone(), a4.clone());
                                action_sheet(
                                    w4.widget(),
                                    &v4.title,
                                    None,
                                    vec![
                                        SheetAction::new(t("Edit"), "document-edit-symbolic", move || view_dialog(&w5, Some(v5.clone()), a5.clone())),
                                        SheetAction::danger(t("Delete"), "user-trash-symbolic", move || delete_view(&w6, &v6, a6.clone())),
                                    ],
                                );
                            });
                            g.add(&r);
                        }
                        col.append(&g);
                        holder.append(&scrolled(&col));
                    }
                    Err(e) => {
                        if views.borrow().is_none() {
                            clear(&holder);
                            let a = again.clone();
                            holder.append(&error_view(&e.message(), move || a()));
                        }
                    }
                }
            });
        })
    };
    cell.replace(Some(reload.clone()));
    unsafe { holder.set_data("reload", cell.clone()) };
    // Its closure holds the screen: let go when the screen closes (release.rs).
    {
        let c = cell.clone();
        crate::ui::release::on_close(&holder, move || drop(c.take()));
    }
    {
        let (w, r) = (win.clone(), reload.clone());
        add.connect_clicked(move |_| view_dialog(&w, None, r.clone()));
    }
    reload();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(&holder));
    adw::NavigationPage::builder().title(t("Saved views")).child(&tv).build()
}

fn delete_view(win: &Window, v: &SavedView, done: Rc<dyn Fn()>) {
    let (w, name) = (win.clone(), v.name.clone());
    confirm(win.widget(), &f("Delete \"{name}\"?", &[("name", &v.title)]), t("The view is removed from your server. Your memos stay."), t("Delete"), true, move || {
        let Some(s) = accounts::active() else { return };
        let (w, name, done) = (w.clone(), name.clone(), done.clone());
        rt::spawn_local(async move {
            let r = s.remote().clone();
            match rt::run(async move { r.delete_view(&name).await }).await {
                Ok(_) => done(),
                Err(e) => w.toast(&e.message()),
            }
        });
    });
}

/// Name and filter of a view. The server checks the filter and says what's wrong with it.
pub fn view_dialog(win: &Window, existing: Option<SavedView>, done: Rc<dyn Fn()>) {
    let title = adw::EntryRow::builder().title(t("Name")).text(existing.as_ref().map(|v| v.title.clone()).unwrap_or_default()).build();
    crate::ui::hint::fits(&title);
    let lb = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    lb.append(&title);
    let (frame, filter) = text_area(&existing.as_ref().map(|v| v.filter.clone()).unwrap_or_default(), true, 3);
    let col = vbox(10);
    col.append(&lb);
    col.append(&label(t("Filter"), &["heading"]));
    col.append(&frame);
    col.append(&label(t("Written in Memos' filter language. Your server checks it when you save. Tap a piece to add it:"), &["caption"]));
    let pieces = flow();
    for piece in ["pinned == true", "content.contains(\"\")", "visibility == \"PUBLIC\""] {
        let b = gtk::Button::builder().label(piece).css_classes(["chip", "mono"]).build();
        let fl = filter.clone();
        b.connect_clicked(move |_| {
            let cur = text_of(&fl);
            fl.buffer().set_text(&if cur.trim().is_empty() { piece.to_string() } else { format!("{cur} && {piece}") });
        });
        pieces.insert(&b, -1);
    }
    col.append(&pieces);
    let error = label("", &["error", "caption"]);
    error.set_visible(false);
    col.append(&error);
    let d = adw::AlertDialog::new(Some(if existing.is_none() { t("New view") } else { t("Change view") }), None);
    // Stays over a lock (window.rs, unlocked): it saves to the account that is open then.
    d.set_widget_name("saved-view");
    d.set_extra_child(Some(&col));
    let save = staying_buttons(&d, &col, t("Save"));
    let check = {
        let (save, title, filter) = (save.clone(), title.clone(), filter.clone());
        move || save.set_sensitive(!title.text().trim().is_empty() && !text_of(&filter).trim().is_empty())
    };
    check();
    let check = Rc::new(check);
    {
        let c = check.clone();
        title.connect_changed(move |_| c());
    }
    {
        let (c, e) = (check.clone(), error.clone());
        let buffer = filter.buffer();
        let id = buffer.connect_changed(move |_| {
            e.set_visible(false);
            c();
        });
        // The buffer isn't a widget: its handler (which holds the dialog) goes when the dialog closes.
        let cell = std::cell::RefCell::new(Some(id));
        crate::ui::release::on_close(&filter, move || {
            if let Some(id) = cell.borrow_mut().take() {
                buffer.disconnect(id);
            }
        });
    }
    // The dialog stays open until the server accepted the view.
    let saving = Rc::new(Cell::new(false));
    let d2 = d.downgrade();
    save.connect_clicked(move |_| {
        if saving.get() {
            return;
        }
        let Some(s) = accounts::active() else { return };
        // (Not greyed out meanwhile: the focus would jump to the name and select it.)
        saving.set(true);
        let (tl, fl) = (title.text().trim().to_string(), text_of(&filter).trim().to_string());
        let (existing, done, error, d3, saving2) = (existing.clone(), done.clone(), error.clone(), d2.clone(), saving.clone());
        rt::spawn_local(async move {
            let r = s.remote().clone();
            let res = rt::run(async move {
                match existing {
                    None => r.create_view(&tl, &fl).await.map(|_| ()),
                    Some(v) => r.update_view(&v.name, &tl, &fl).await.map(|_| ()),
                }
            })
            .await;
            saving2.set(false);
            match res {
                Ok(_) => {
                    if let Some(d) = d3.upgrade() {
                        d.force_close();
                    }
                    done();
                }
                Err(e) => {
                    error.set_label(&e.message());
                    error.set_visible(true);
                }
            }
        });
    });
    d.present(Some(win.widget()));
    let _ = glib::MainContext::default();
}

/// Your memos that match a saved view, a page at a time, newest first.
pub fn view_memos_page(win: &Window, title: &str, filter: &str) -> adw::NavigationPage {
    let list = vbox(0);
    list.set_margin_top(4);
    let footer = vbox(0);
    footer.set_margin_top(16);
    footer.set_margin_bottom(32);
    let wrap = vbox(0);
    wrap.append(&list);
    wrap.append(&footer);
    let scroller = scrolled(&wrap);
    let stack = gtk::Stack::new();
    stack.add_named(&loading_view(), Some("loading"));
    stack.add_named(&scroller, Some("list"));
    let error_holder = vbox(0);
    stack.add_named(&error_holder, Some("error"));
    stack.add_named(&message_view("memoctrl-filter-symbolic", t("No memos match"), t("None of your memos match this view's filter."), None), Some("empty"));
    stack.set_visible_child_name("loading");
    let memos: Rc<RefCell<Vec<RemoteMemo>>> = Rc::new(RefCell::new(vec![]));
    let token: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let end = Rc::new(Cell::new(false));
    let loading = Rc::new(Cell::new(false));
    let error: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let cell: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let render: Rc<dyn Fn()> = {
        let (w, list, footer, stack, error_holder, memos, end, loading, error, me) = (win.clone(), list.clone(), footer.clone(), stack.clone(), error_holder.clone(), memos.clone(), end.clone(), loading.clone(), error.clone(), Rc::downgrade(&cell));
        Rc::new(move || {
            let Some(s) = accounts::active() else { return };
            let more = {
                let me = me.clone();
                move || {
                    let f = me.upgrade().and_then(|c| c.borrow().clone());
                    if let Some(f) = f {
                        f();
                    }
                }
            };
            let ms = memos.borrow().clone();
            if ms.is_empty() {
                if let Some(e) = error.borrow().clone() {
                    clear(&error_holder);
                    let m2 = more.clone();
                    error_holder.append(&error_view(&e, move || m2()));
                    stack.set_visible_child_name("error");
                } else if end.get() {
                    stack.set_visible_child_name("empty");
                } else {
                    stack.set_visible_child_name("loading");
                }
                return;
            }
            stack.set_visible_child_name("list");
            clear(&list);
            for m in ms {
                // Your own memos are on the phone too: those open and behave like in the timeline.
                match db::get_memo_by_remote(&m.remote_id, &s.repo.account_key).filter(|x| !x.is_deleted).and_then(|x| s.repo.get_memo(&x.identifier)) {
                    Some(local) => list.append(&crate::ui::memos::memo_card(&w, &local)),
                    None => {
                        let (w2, id) = (w.clone(), m.remote_id.clone());
                        list.append(&crate::ui::detail::explore_card(&w, &m, &s.account.host, Some(Rc::new(move || w2.push(&crate::ui::detail::shared_page(&w2, &id)))), Rc::new(|_| {})));
                    }
                }
            }
            clear(&footer);
            if loading.get() {
                let sp = adw::Spinner::new();
                sp.set_size_request(28, 28);
                footer.append(&sp);
            } else if error.borrow().is_some() {
                let b = gtk::Button::builder().label(t("Couldn't load more. Try again")).css_classes(["flat"]).halign(gtk::Align::Center).build();
                b.connect_clicked(move |_| more());
                footer.append(&b);
            }
        })
    };
    let load: Rc<dyn Fn()> = {
        let (memos, token, end, loading, error, render, filter) = (memos.clone(), token.clone(), end.clone(), loading.clone(), error.clone(), render.clone(), filter.to_string());
        Rc::new(move || {
            if end.get() || loading.get() {
                return;
            }
            let Some(s) = accounts::active() else { return };
            loading.set(true);
            error.replace(None);
            render();
            let (memos, token, end, loading, error, render, filter) = (memos.clone(), token.clone(), end.clone(), loading.clone(), error.clone(), render.clone(), filter.clone());
            rt::spawn_local(async move {
                let (r, tk) = (s.remote().clone(), token.borrow().clone());
                let res = rt::run(async move { r.list_memos_by_filter(&filter, PAGE_SIZE, tk).await }).await;
                loading.set(false);
                match res {
                    Ok((page, next)) => {
                        let known: Vec<String> = memos.borrow().iter().map(|m| m.remote_id.clone()).collect();
                        memos.borrow_mut().extend(page.into_iter().filter(|m| !known.contains(&m.remote_id)));
                        end.set(next.is_none());
                        token.replace(next);
                    }
                    Err(e) => {
                        error.replace(Some(e.message()));
                    }
                }
                render();
            });
        })
    };
    cell.replace(Some(load.clone()));
    unsafe { stack.set_data("load", cell.clone()) };
    // Its closure holds the screen: let go when the screen closes (release.rs).
    {
        let c = cell.clone();
        crate::ui::release::on_close(&stack, move || drop(c.take()));
    }
    {
        let l = load.clone();
        scroller.connect_edge_reached(move |_, pos| {
            if pos == gtk::PositionType::Bottom {
                l();
            }
        });
    }
    load();
    // A memo edited or ticked here shows its new text.
    let r = render.clone();
    win.on(Event::Db, &stack, move || r());
    let tv = adw::ToolbarView::new();
    let name = if title.trim().is_empty() { t("Untitled view").to_string() } else { title.to_string() };
    tv.add_top_bar(&BackBar::new(&name, None).hb);
    tv.set_content(Some(&stack));
    adw::NavigationPage::builder().title(name).child(&tv).build()
}
