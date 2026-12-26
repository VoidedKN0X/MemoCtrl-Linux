// SPDX-License-Identifier: GPL-3.0-only
//! The Explore tab (ExploreScreen.kt): what people on your server shared with everyone (public and
//! signed-in only), a page at a time. Tap one to read it with its comments and reactions.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;

use crate::api::RemoteMemo;
use crate::data::accounts;
use crate::i18n::t;
use crate::rt;
use crate::ui::widgets::*;
use crate::ui::window::Window;

const PAGE_SIZE: usize = 20;

struct Model {
    memos: RefCell<Vec<RemoteMemo>>,
    next: RefCell<Option<String>>,
    loading: Cell<bool>,
    end: Cell<bool>,
    error: RefCell<Option<String>>,
    generation: Cell<u32>,
}

pub fn view(win: &Window) -> gtk::Widget {
    let model = Rc::new(Model { memos: RefCell::new(vec![]), next: RefCell::new(None), loading: Cell::new(false), end: Cell::new(false), error: RefCell::new(None), generation: Cell::new(0) });
    let stack = gtk::Stack::new();
    stack.set_vexpand(true);
    let list = vbox(0);
    list.set_margin_top(4);
    let footer = vbox(0);
    footer.set_margin_top(16);
    footer.set_margin_bottom(94);
    let wrap = vbox(0);
    wrap.append(&list);
    wrap.append(&footer);
    let scroller = scrolled(&wrap);
    stack.add_named(&scroller, Some("list"));
    stack.add_named(&loading_view(), Some("loading"));
    let error_holder = vbox(0);
    stack.add_named(&error_holder, Some("error"));
    let empty = message_view("memoctrl-public-symbolic", t("Nothing shared yet"), t("Memos that are public or visible to signed-in users on your server show up here."), None);
    empty.set_margin_bottom(64);
    stack.add_named(&empty, Some("empty"));
    stack.set_visible_child_name("loading");

    let render: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let load: Rc<RefCell<Option<Rc<dyn Fn(bool)>>>> = Rc::new(RefCell::new(None));
    let render_fn: Rc<dyn Fn()> = {
        let (w, model, list, footer, stack, error_holder, load) = (win.clone(), model.clone(), list.clone(), footer.clone(), stack.clone(), error_holder.clone(), Rc::downgrade(&load));
        let render_w = Rc::downgrade(&render);
        Rc::new(move || {
            let Some(s) = accounts::active() else { return };
            let memos = model.memos.borrow().clone();
            let reload = {
                let load = load.clone();
                move |replace: bool| {
                    if let Some(f) = load.upgrade().and_then(|c| c.borrow().clone()) {
                        f(replace);
                    }
                }
            };
            if memos.is_empty() {
                if model.loading.get() {
                    stack.set_visible_child_name("loading");
                } else if let Some(e) = model.error.borrow().clone() {
                    clear(&error_holder);
                    let r = reload.clone();
                    error_holder.append(&error_view(&e, move || {
                        crate::api::ask_again();
                        r(true)
                    }));
                    stack.set_visible_child_name("error");
                } else if model.end.get() {
                    stack.set_visible_child_name("empty");
                }
                return;
            }
            stack.set_visible_child_name("list");
            clear(&list);
            let host = s.account.host.clone();
            for m in memos {
                let open: Option<Rc<dyn Fn()>> = if s.remote().supports_social() {
                    // Comments and reactions need Memos 0.25 or newer; on 0.21 a card is all there is.
                    let (w2, id) = (w.clone(), m.remote_id.clone());
                    Some(Rc::new(move || w2.push(&crate::ui::detail::shared_page(&w2, &id))))
                } else {
                    None
                };
                let (model2, rw) = (model.clone(), render_w.clone());
                let changed: Rc<dyn Fn(RemoteMemo)> = Rc::new(move |n: RemoteMemo| {
                    // A memo changed from here (a task ticked): show it without loading the list again.
                    if let Some(x) = model2.memos.borrow_mut().iter_mut().find(|x| x.remote_id == n.remote_id) {
                        *x = n;
                    }
                    if let Some(f) = rw.upgrade().and_then(|c| c.borrow().clone()) {
                        f();
                    }
                });
                list.append(&crate::ui::detail::explore_card(&w, &m, &host, open, changed));
            }
            clear(&footer);
            if model.loading.get() {
                let sp = adw::Spinner::new();
                sp.set_size_request(28, 28);
                footer.append(&sp);
            } else if model.error.borrow().is_some() {
                let b = gtk::Button::builder().label(t("Couldn't load more. Try again")).css_classes(["flat"]).halign(gtk::Align::Center).build();
                let r = reload.clone();
                b.connect_clicked(move |_| {
                    crate::api::ask_again();
                    r(false);
                });
                footer.append(&b);
            } else if model.end.get() {
                footer.append(&gtk::Label::builder().label(t("That's everything")).css_classes(["caption", "dim-label"]).build());
            }
        })
    };
    render.replace(Some(render_fn.clone()));
    let load_fn: Rc<dyn Fn(bool)> = {
        let (model, render) = (model.clone(), render_fn.clone());
        Rc::new(move |replace: bool| {
            let Some(s) = accounts::active() else { return };
            if model.loading.get() && !replace {
                return;
            }
            if model.end.get() && !replace {
                return;
            }
            let generation = model.generation.get() + if replace { 1 } else { 0 };
            model.generation.set(generation);
            model.loading.set(true);
            model.error.replace(None);
            if replace {
                model.end.set(false);
                model.next.replace(None);
            }
            render();
            let token = if replace { None } else { model.next.borrow().clone() };
            let (model, render) = (model.clone(), render.clone());
            rt::spawn_local(async move {
                let r = s.remote().clone();
                let res = rt::run(async move { r.list_explore(PAGE_SIZE, token).await }).await;
                if model.generation.get() != generation {
                    return;
                }
                model.loading.set(false);
                match res {
                    Ok((page, next)) => {
                        if replace {
                            model.memos.borrow_mut().clear();
                        }
                        let known: Vec<String> = model.memos.borrow().iter().map(|m| m.remote_id.clone()).collect();
                        model.memos.borrow_mut().extend(page.into_iter().filter(|m| !known.contains(&m.remote_id)));
                        model.end.set(next.is_none());
                        model.next.replace(next);
                    }
                    Err(e) => {
                        model.error.replace(Some(e.message()));
                    }
                }
                render();
            });
        })
    };
    load.replace(Some(load_fn.clone()));
    unsafe { stack.set_data("explore", (render.clone(), load.clone())) };
    {
        let l = load_fn.clone();
        scroller.connect_edge_reached(move |_, pos| {
            if pos == gtk::PositionType::Bottom {
                l(false);
            }
        });
    }
    // Pull down at the top to load it again.
    let drag = gtk::GestureDrag::new();
    {
        let (sc, l) = (scroller.clone(), load_fn.clone());
        let at_top = Rc::new(Cell::new(false));
        let (a2, sc2) = (at_top.clone(), sc.clone());
        drag.connect_drag_begin(move |_, _, _| a2.set(sc2.vadjustment().value() <= 0.5));
        drag.connect_drag_end(move |_, _, dy| {
            if at_top.get() && dy > 140.0 && sc.vadjustment().value() <= 0.5 {
                l(true);
            }
        });
    }
    drag.set_propagation_phase(gtk::PropagationPhase::Capture);
    scroller.add_controller(drag);
    load_fn(true);
    stack.upcast()
}
