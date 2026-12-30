// SPDX-License-Identifier: GPL-3.0-only
//! The Search tab (SearchScreen.kt): finds memos on this phone by their text, so it works offline too,
//! optionally in the archive as well.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::data::{accounts, markdown, prefs};
use crate::events::Event;
use crate::i18n::{f, t};
use crate::ui::memos::MemoList;
use crate::ui::widgets::*;
use crate::ui::window::Window;

pub fn view(win: &Window) -> gtk::Widget {
    let col = vbox(0);
    let entry = gtk::SearchEntry::builder().placeholder_text(t("Search your memos")).margin_start(20).margin_end(20).margin_bottom(8).build();
    crate::ui::hint::fits(&entry);
    entry.update_property(&[gtk::accessible::Property::Label(t("Search your memos"))]);
    col.append(&entry);
    let stack = gtk::Stack::new();
    stack.set_vexpand(true);
    let hint = message_view("system-search-symbolic", t("Search your memos"), "", None);
    hint.set_margin_bottom(64);
    stack.add_named(&low(&hint), Some("hint"));
    let nothing = message_view("system-search-symbolic", t("Nothing found"), "", None);
    nothing.set_margin_bottom(64);
    stack.add_named(&low(&nothing), Some("nothing"));
    let list = MemoList::new(win, 94);
    let results = vbox(0);
    results.append(&list.scroller);
    stack.add_named(&results, Some("results"));
    col.append(&stack);
    let archived_list = vbox(0);
    // The archive's matches go under the timeline's, with their own label.
    let arch_holder = archived_list.clone();
    let query = Rc::new(RefCell::new(String::new()));
    let run = {
        let (w, stack, list, hint, nothing, query) = (win.clone(), stack.clone(), list.clone(), hint.clone(), nothing.clone(), query.clone());
        move || {
            let Some(s) = accounts::active() else { return };
            let p = prefs::load();
            let q = query.borrow().trim().to_string();
            hint.set_description(Some(&glib::markup_escape_text(if p.search_includes_archived { t("Searches your memos and archive.") } else { t("Searches every memo on your timeline. Turn on archived memos in Settings.") })));
            if q.is_empty() {
                stack.set_visible_child_name("hint");
                return;
            }
            let found: Vec<_> = s.repo.list_memos().into_iter().filter(|m| markdown::matches_search(&m.content, &q)).collect();
            let archived: Vec<_> = if p.search_includes_archived { s.repo.list_archived().into_iter().filter(|m| markdown::matches_search(&m.content, &q)).collect() } else { vec![] };
            if found.is_empty() && archived.is_empty() {
                nothing.set_description(Some(&glib::markup_escape_text(&f("No memo contains \"{query}\".", &[("query", &q)]))));
                stack.set_visible_child_name("nothing");
                return;
            }
            stack.set_visible_child_name("results");
            list.set(found);
            clear(&arch_holder);
            if !archived.is_empty() {
                let l = ctrl_label(t("Archived"));
                l.set_margin_start(20);
                l.set_margin_top(16);
                l.set_margin_bottom(6);
                arch_holder.append(&l);
                for m in &archived {
                    arch_holder.append(&crate::ui::memos::memo_card(&w, m));
                }
            }
        }
    };
    let run = Rc::new(run);
    list.footer.append(&archived_list);
    // Searched a moment after you stop typing.
    let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    {
        let (run, query, pending) = (run.clone(), query.clone(), pending.clone());
        entry.connect_search_changed(move |e| {
            query.replace(e.text().to_string());
            if let Some(id) = pending.borrow_mut().take() {
                id.remove();
            }
            let (run, pending2) = (run.clone(), pending.clone());
            let id = glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
                pending2.replace(None);
                run();
            });
            pending.replace(Some(id));
        });
    }
    run();
    {
        let r = run.clone();
        win.on(Event::Db, &col, move || r());
    }
    col.upcast()
}
