// SPDX-License-Identifier: GPL-3.0-only
//! Reactions, linked memos and comments of a memo on the server (Social.kt, Memos 0.25 and newer).
//! All of it is read from the server when the memo opens and whenever the server says something
//! changed; none of it is kept on the phone, so it needs a connection.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;

use crate::api::{RemoteMemo, RemoteReaction, RemoteRelation, Visibility};
use crate::data::accounts;
use crate::events::Event;
use crate::i18n::{f, plural, t};
use crate::rt;
use crate::ui::memos::relative_time;
use crate::ui::widgets::*;
use crate::ui::window::Window;

#[derive(Clone)]
struct Social {
    reactions: Vec<RemoteReaction>,
    comments: Vec<RemoteMemo>,
    relations: Vec<RemoteRelation>,
}

fn same_memo(a: &str, b: &str) -> bool {
    a.rsplit('/').next() == b.rsplit('/').next()
}

type Job = std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), crate::api::ApiError>> + Send>>;

/// The section under a memo. [may_link]: the memo is yours, so you may change which memos it links to.
pub fn memo_social(win: &Window, memo_id: &str, visibility: Visibility, archived: bool, may_link: bool) -> Option<gtk::Widget> {
    let s = accounts::active()?;
    if !s.remote().supports_social() {
        return None;
    }
    let root = vbox(10);
    root.set_margin_top(8);
    let draft = Rc::new(RefCell::new(String::new()));
    let busy = Rc::new(Cell::new(false));
    let reload_cell: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let reload: Rc<dyn Fn()> = {
        let (w, root, id, draft, busy, rc) = (win.clone(), root.clone(), memo_id.to_string(), draft.clone(), busy.clone(), Rc::downgrade(&reload_cell));
        Rc::new(move || {
            let Some(s) = accounts::active() else { return };
            if root.first_child().is_none() {
                let row = hbox(10);
                let sp = adw::Spinner::new();
                sp.set_size_request(18, 18);
                row.append(&sp);
                row.append(&label(t("Loading reactions and comments…"), &["caption", "dim-label"]));
                root.append(&row);
            }
            let (w, root, id, draft, busy, rc) = (w.clone(), root.clone(), id.clone(), draft.clone(), busy.clone(), rc.clone());
            rt::spawn_local(async move {
                let (r, id2) = (s.remote().clone(), id.clone());
                let res = rt::run(async move {
                    let (a, b, c) = futures_util::join!(r.list_reactions(&id2), r.list_comments(&id2), r.list_relations(&id2));
                    Ok::<Social, crate::api::ApiError>(Social { reactions: a?, comments: b?, relations: c? })
                })
                .await;
                let me: Rc<dyn Fn()> = Rc::new(move || {
                    let f = rc.upgrade().and_then(|c| c.borrow().clone());
                    if let Some(f) = f {
                        f();
                    }
                });
                match res {
                    Ok(soc) => show(&w, &root, &id, visibility, archived, may_link, soc, draft, busy, me),
                    Err(e) => {
                        // A reload that fails keeps what's showing.
                        if root.first_child().map(|c| c.widget_name() == "social").unwrap_or(false) {
                            return;
                        }
                        clear(&root);
                        root.append(&label(t("Reactions, linked memos and comments are on your server. They show when it can be reached."), &["caption", "dim-label"]));
                        root.append(&label(&e.message(), &["caption", "dim-label"]));
                        let b = gtk::Button::builder().label(t("Retry")).css_classes(["flat"]).halign(gtk::Align::Start).build();
                        b.connect_clicked(move |_| me());
                        root.append(&b);
                    }
                }
            });
        })
    };
    reload_cell.replace(Some(reload.clone()));
    unsafe { root.set_data("reload", reload_cell.clone()) };
    // Its closure holds the screen: let go when the screen closes (release.rs).
    {
        let c = reload_cell.clone();
        crate::ui::release::on_close(&root, move || drop(c.take()));
    }
    reload();
    let r = reload.clone();
    win.on(Event::Live, &root, move || r());
    Some(root.upcast())
}

#[allow(clippy::too_many_arguments)]
fn show(win: &Window, root: &gtk::Box, id: &str, visibility: Visibility, archived: bool, may_link: bool, soc: Social, draft: Rc<RefCell<String>>, busy: Rc<Cell<bool>>, reload: Rc<dyn Fn()>) {
    let Some(s) = accounts::active() else { return };
    let me_id = s.account.remote_identifier.clone();
    clear(root);
    let col = vbox(10);
    col.set_widget_name("social");
    root.append(&col);
    // Runs one change on the server, then reads everything again. One at a time.
    let change: Rc<dyn Fn(Job)> = {
        let (busy, reload) = (busy.clone(), reload.clone());
        Rc::new(move |job: Job| {
            if busy.get() {
                return;
            }
            busy.set(true);
            let (busy, reload) = (busy.clone(), reload.clone());
            rt::spawn_local(async move {
                let r = rt::run(job).await;
                busy.set(false);
                match r {
                    Ok(_) => reload(),
                    Err(e) => {
                        if let Some(w) = Window::current() {
                            w.toast(&e.message());
                        }
                    }
                }
            });
        })
    };

    // ---------- Reactions ----------
    col.append(&ctrl_label(t("Reactions")));
    let fb = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).column_spacing(6).row_spacing(6).homogeneous(false).max_children_per_line(20).build();
    let mut kinds: Vec<String> = vec![];
    for r in &soc.reactions {
        if !kinds.contains(&r.kind) {
            kinds.push(r.kind.clone());
        }
    }
    for kind in kinds {
        let list: Vec<&RemoteReaction> = soc.reactions.iter().filter(|r| r.kind == kind).collect();
        let mine = list.iter().find(|r| r.creator == me_id).map(|r| r.name.clone());
        let b = gtk::Button::builder().label(format!("{kind} {}", list.len())).css_classes(["chip"]).build();
        if mine.is_some() {
            b.add_css_class("selected");
            b.set_tooltip_text(Some(&f("Take back your {emoji}", &[("emoji", &kind)])));
        } else {
            b.set_tooltip_text(Some(&f("React with {emoji}", &[("emoji", &kind)])));
        }
        let (ch, r, idc, k) = (change.clone(), s.remote().clone(), id.to_string(), kind.clone());
        b.connect_clicked(move |_| {
            let (r, idc, k, mine) = (r.clone(), idc.clone(), k.clone(), mine.clone());
            ch(Box::pin(async move {
                match mine {
                    Some(n) => r.delete_reaction(&n).await,
                    None => r.add_reaction(&idc, &k).await.map(|_| ()),
                }
            }));
        });
        fb.append(&gtk::FlowBoxChild::builder().child(&b).focusable(false).build());
    }
    let pick = gtk::Button::builder().icon_name("memoctrl-reaction-symbolic").css_classes(["chip", "accent-text"]).tooltip_text(t("Add a reaction")).build();
    {
        let (ch, r, idc, w, soc2, me2) = (change.clone(), s.remote().clone(), id.to_string(), win.clone(), soc.clone(), me_id.clone());
        pick.connect_clicked(move |_| {
            let (ch, r2, idc, soc2, me2) = (ch.clone(), r.clone(), idc.clone(), soc2.clone(), me2.clone());
            reaction_picker(&w, r.clone(), move |kind| {
                let already = soc2.reactions.iter().any(|x| x.kind == kind && x.creator == me2);
                if !already {
                    let (r, idc) = (r2.clone(), idc.clone());
                    ch(Box::pin(async move { r.add_reaction(&idc, &kind).await.map(|_| ()) }));
                }
            });
        });
    }
    fb.append(&gtk::FlowBoxChild::builder().child(&pick).focusable(false).build());
    col.append(&fb);

    // ---------- Linked memos ----------
    let outgoing: Vec<RemoteRelation> = soc.relations.iter().filter(|r| !r.comment && same_memo(&r.memo, id)).cloned().collect();
    let incoming: Vec<RemoteRelation> = soc.relations.iter().filter(|r| !r.comment && !same_memo(&r.memo, id)).cloned().collect();
    if !outgoing.is_empty() || !incoming.is_empty() || may_link {
        let l = ctrl_label(t("Linked memos"));
        l.set_margin_top(6);
        col.append(&l);
        for r in &outgoing {
            let remove: Option<Rc<dyn Fn()>> = if may_link {
                let (ch, rem, idc) = (change.clone(), s.remote().clone(), id.to_string());
                let keep: Vec<String> = outgoing.iter().filter(|x| x.related != r.related).map(|x| x.related.clone()).collect();
                Some(Rc::new(move || {
                    let (rem, idc, keep) = (rem.clone(), idc.clone(), keep.clone());
                    ch(Box::pin(async move { rem.set_references(&idc, &keep).await }));
                }))
            } else {
                None
            };
            col.append(&link_row(win, true, if r.related_snippet.trim().is_empty() { t("Memo") } else { &r.related_snippet }, &r.related, remove));
        }
        for r in &incoming {
            col.append(&link_row(win, false, if r.memo_snippet.trim().is_empty() { t("Memo") } else { &r.memo_snippet }, &r.memo, None));
        }
        if may_link {
            let b = gtk::Button::builder().css_classes(["flat"]).halign(gtk::Align::Start).build();
            b.set_child(Some(&adw::ButtonContent::builder().icon_name("list-add-symbolic").label(t("Link a memo")).build()));
            let (w, ch, rem, idc) = (win.clone(), change.clone(), s.remote().clone(), id.to_string());
            let linked: Vec<String> = outgoing.iter().map(|r| r.related.clone()).collect();
            b.connect_clicked(move |_| {
                let mut exclude = linked.clone();
                exclude.push(idc.clone());
                let (ch, rem, idc, linked) = (ch.clone(), rem.clone(), idc.clone(), linked.clone());
                link_picker(&w, exclude, move |picked| {
                    let mut all = linked.clone();
                    all.push(picked);
                    let (rem, idc) = (rem.clone(), idc.clone());
                    ch(Box::pin(async move { rem.set_references(&idc, &all).await }));
                });
            });
            col.append(&b);
        }
    }

    // ---------- Comments ----------
    let l = ctrl_label(&plural(soc.comments.len() as i64, "{n} comment", "{n} comments", &[]));
    l.set_margin_top(6);
    col.append(&l);
    let host = s.account.host.clone();
    for c in &soc.comments {
        let b = vbox(6);
        b.add_css_class("comment");
        let head = hbox(10);
        head.append(&gtk::Label::builder().label(relative_time(c.date).to_uppercase()).css_classes(["memo-time"]).build());
        if let Some(a) = c.creator.as_ref().map(|u| u.name.clone()).filter(|n| !n.trim().is_empty()) {
            head.append(&gtk::Label::builder().label(format!("@{a}")).css_classes(["memo-author"]).ellipsize(gtk::pango::EllipsizeMode::End).build());
        }
        b.append(&head);
        b.append(&crate::ui::markdown::render_with(&c.content, Some(&host), crate::ui::markdown::Actions::default(), true, true));
        col.append(&b);
    }
    if archived {
        col.append(&label(t("Archived memos can't be commented on."), &["caption", "dim-label"]));
    } else {
        let row = hbox(6);
        let entry = gtk::Entry::builder().placeholder_text(t("Write a comment")).hexpand(true).text(draft.borrow().as_str()).sensitive(!busy.get()).build();
        entry.update_property(&[gtk::accessible::Property::Label(t("Write a comment"))]);
        let send = gtk::Button::builder().icon_name("mail-send-symbolic").css_classes(["flat", "circular"]).tooltip_text(t("Send comment")).sensitive(!draft.borrow().trim().is_empty()).build();
        {
            let (send, draft) = (send.clone(), draft.clone());
            entry.connect_changed(move |e| {
                draft.replace(e.text().to_string());
                send.set_sensitive(!e.text().trim().is_empty());
            });
        }
        let go: Rc<dyn Fn()> = {
            let (ch, r, idc, draft) = (change.clone(), s.remote().clone(), id.to_string(), draft.clone());
            Rc::new(move || {
                let text = draft.borrow().trim().to_string();
                if text.is_empty() {
                    return;
                }
                draft.borrow_mut().clear();
                let (r, idc) = (r.clone(), idc.clone());
                ch(Box::pin(async move { r.create_comment(&idc, &text, visibility).await.map(|_| ()) }));
            })
        };
        let g = go.clone();
        send.connect_clicked(move |_| g());
        entry.connect_activate(move |_| go());
        row.append(&entry);
        row.append(&send);
        col.append(&row);
    }
}

fn link_row(win: &Window, outgoing: bool, text: &str, target: &str, remove: Option<Rc<dyn Fn()>>) -> gtk::Widget {
    let row = hbox(10);
    let i = icon(if outgoing { "go-next-symbolic" } else { "go-previous-symbolic" }, 16, &["accent-text"]);
    i.set_tooltip_text(Some(if outgoing { t("Links to") } else { t("Linked from") }));
    row.append(&i);
    let l = gtk::Label::builder().label(text).xalign(0.0).wrap(true).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).hexpand(true).build();
    row.append(&l);
    let b = gtk::Button::builder().child(&row).css_classes(["flat"]).hexpand(true).build();
    let (w, tg) = (win.clone(), target.to_string());
    b.connect_clicked(move |_| crate::ui::detail::open_remote(&w, &tg));
    let outer = hbox(0);
    outer.append(&b);
    if let Some(rm) = remove {
        let x = gtk::Button::builder().icon_name("window-close-symbolic").css_classes(["flat", "circular", "dim-label"]).tooltip_text(t("Remove link")).valign(gtk::Align::Center).build();
        x.connect_clicked(move |_| rm());
        outer.append(&x);
    }
    outer.upcast()
}

/// The emoji the server offers as reactions.
fn reaction_picker(win: &Window, remote: crate::api::Remote, on: impl Fn(String) + 'static) {
    let col = vbox(8);
    col.set_margin_start(20);
    col.set_margin_end(20);
    col.set_margin_bottom(24);
    let holder = vbox(0);
    holder.append(&loading_view());
    col.append(&holder);
    let d = sheet(win.widget(), t("Add a reaction"), &col);
    let on = Rc::new(on);
    rt::spawn_local(async move {
        let choices = rt::run(async move { remote.reaction_choices().await }).await;
        clear(&holder);
        let fb = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).column_spacing(8).row_spacing(8).homogeneous(true).max_children_per_line(6).min_children_per_line(4).build();
        for c in choices {
            let b = gtk::Button::builder().label(&c).css_classes(["reaction-tile"]).build();
            let (d, on) = (d.clone(), on.clone());
            b.connect_clicked(move |_| {
                d.close();
                on(c.clone());
            });
            fb.append(&gtk::FlowBoxChild::builder().child(&b).focusable(false).build());
        }
        holder.append(&fb);
    });
}

/// Picks one of your own memos that is on the server, to link to.
fn link_picker(win: &Window, exclude: Vec<String>, on: impl Fn(String) + 'static) {
    let Some(s) = accounts::active() else { return };
    let all: Vec<_> = s.repo.list_memos().into_iter().filter(|m| m.remote_id.as_ref().map(|r| !exclude.iter().any(|e| same_memo(e, r))).unwrap_or(false)).collect();
    let col = vbox(8);
    col.set_margin_start(16);
    col.set_margin_end(16);
    col.set_margin_bottom(16);
    let search = gtk::SearchEntry::builder().placeholder_text(t("Search your memos")).build();
    search.update_property(&[gtk::accessible::Property::Label(t("Search your memos"))]);
    col.append(&search);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    col.append(&list);
    let d = sheet(win.widget(), t("Link a memo"), &col);
    let on = Rc::new(on);
    let fill = {
        let (list, d, on) = (list.clone(), d.clone(), on.clone());
        move |q: &str| {
            while let Some(c) = list.first_child() {
                list.remove(&c);
            }
            let q = q.trim().to_lowercase();
            let shown: Vec<_> = all.iter().filter(|m| q.is_empty() || m.content.to_lowercase().contains(&q)).take(50).collect();
            if shown.is_empty() {
                let r = adw::ActionRow::builder().title(t("No memos to link. Only memos that are on your server can be linked.")).build();
                r.set_title_lines(0);
                list.append(&r);
                return;
            }
            for m in shown {
                let first = m.content.lines().find(|l| !l.trim().is_empty()).map(|l| l.trim().to_string()).unwrap_or_else(|| t("Memo").into());
                let r = adw::ActionRow::builder().title(gtk::glib::markup_escape_text(&first)).subtitle(relative_time(m.date)).activatable(true).build();
                r.set_title_lines(2);
                let (d, on, rid) = (d.clone(), on.clone(), m.remote_id.clone().unwrap_or_default());
                r.connect_activated(move |_| {
                    d.close();
                    on(rid.clone());
                });
                list.append(&r);
            }
        }
    };
    fill("");
    search.connect_search_changed(move |e| fill(&e.text()));
}
