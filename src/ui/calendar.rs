// SPDX-License-Identifier: GPL-3.0-only
//! Calendar (CalendarScreen.kt): a month at a time, every day with how many memos you wrote; tapping a
//! day lists them. Works from the memos on the phone, so also offline and without a server. Archived
//! memos aren't counted.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;

use crate::data::accounts;
use crate::data::db::MemoEntity;
use crate::events::Event;
use crate::i18n::{plural, t};
use crate::ui::widgets::*;
use crate::ui::window::Window;
use crate::util::{day_of, days_in_month, today, weekday, ymd};

fn first_weekday() -> i64 {
    if gtk::glib::language_names().iter().any(|l| l.starts_with("en_US") || l.starts_with("en_CA")) { 7 } else { 1 }
}

fn month_title(y: i64, m: i64) -> String {
    let d = gtk::glib::DateTime::from_local(y as i32, m as i32, 1, 12, 0, 0.0).ok();
    let s = d.map(|d| crate::i18n::format_date(&d, "%B %Y")).unwrap_or_default();
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => s,
    }
}

fn long_date(day: i64) -> String {
    let (y, m, d) = ymd(day);
    gtk::glib::DateTime::from_local(y as i32, m as i32, d as i32, 12, 0, 0.0).ok().map(|x| crate::i18n::format_date(&x, if crate::i18n::lang() == "de" { "%A, %e. %B %Y" } else { "%A %e %B %Y" })).map(|s| s.to_string().split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default()
}

pub fn page(win: &Window) -> adw::NavigationPage {
    let header = BackBar::new(t("Calendar"), None).hb;
    let today_b = gtk::Button::builder().label(t("Today")).visible(false).build();
    header.pack_end(&today_b);
    let col = vbox(0);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_bottom(32);
    let now = today();
    let (ty, tm, _) = ymd(now);
    let month = Rc::new(Cell::new((ty, tm)));
    let selected = Rc::new(Cell::new(now));
    let cell: Rc<std::cell::RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(std::cell::RefCell::new(None));
    let render: Rc<dyn Fn()> = {
        let (w, col, month, selected, today_b) = (win.clone(), col.clone(), month.clone(), selected.clone(), today_b.clone());
        let me = Rc::downgrade(&cell);
        Rc::new(move || {
                let Some(s) = accounts::active() else { return };
                let mut by_day: HashMap<i64, Vec<MemoEntity>> = HashMap::new();
                for m in s.repo.list_memos() {
                    by_day.entry(crate::util::local_day(m.date)).or_default().push(m);
                }
                let (y, m) = month.get();
                today_b.set_visible((y, m) != (ty, tm) || selected.get() != now);
                clear(&col);
                let nav = hbox(0);
                let prev = gtk::Button::builder().icon_name("go-previous-symbolic").css_classes(["flat", "circular"]).tooltip_text(t("Previous month")).build();
                let next = gtk::Button::builder().icon_name("go-next-symbolic").css_classes(["flat", "circular"]).tooltip_text(t("Next month")).build();
                let title = gtk::Label::builder().label(month_title(y, m)).css_classes(["title-4"]).hexpand(true).build();
                nav.append(&prev);
                nav.append(&title);
                nav.append(&next);
                for (b, delta) in [(&prev, -1i64), (&next, 1)] {
                    let (month, me) = (month.clone(), me.clone());
                    b.connect_clicked(move |_| {
                        let (y, m) = month.get();
                        let total = y * 12 + (m - 1) + delta;
                        month.set((total.div_euclid(12), total.rem_euclid(12) + 1));
                        let f = me.upgrade().and_then(|c| c.borrow().clone());
                        if let Some(f) = f {
                            f();
                        }
                    });
                }
                col.append(&nav);
                let grid = gtk::Grid::builder().column_homogeneous(true).row_spacing(4).column_spacing(4).build();
                let first = first_weekday();
                for i in 0..7 {
                    let wd = (first - 1 + i) % 7 + 1;
                    let d = gtk::glib::DateTime::from_local(2024, 1, wd as i32, 12, 0, 0.0).ok().map(|d| crate::i18n::format_date(&d, "%a")).map(|s| s.to_uppercase()).unwrap_or_default();
                    // (Seven of "LUN." side by side were wider than the screen.)
                    let d = if crate::ui::widgets::large_text() { d.trim_end_matches('.') } else { &d };
                    grid.attach(&gtk::Label::builder().label(d).css_classes(["ctrl-label"]).margin_top(6).margin_bottom(6).build(), i as i32, 0, 1, 1);
                }
                let first_day = day_of(y, m, 1);
                let lead = (weekday(first_day) - first).rem_euclid(7);
                let len = days_in_month(y, m);
                for n in 0..len {
                    let day = first_day + n;
                    let cell = lead + n;
                    let count = by_day.get(&day).map(|v| v.len()).unwrap_or(0);
                    let b = vbox(0);
                    b.set_valign(gtk::Align::Center);
                    b.append(&gtk::Label::new(Some(&(n + 1).to_string())));
                    let cl = gtk::Label::builder().label(if count > 0 { count.to_string() } else { " ".into() }).css_classes(["day-count"]).build();
                    b.append(&cl);
                    let btn = gtk::Button::builder().child(&b).css_classes(["flat", "day-cell"]).build();
                    if count > 0 {
                        btn.add_css_class("has");
                    }
                    if day == now {
                        btn.add_css_class("today");
                    }
                    if day == selected.get() {
                        btn.add_css_class("selected");
                    }
                    btn.set_tooltip_text(Some(&format!("{}, {}", long_date(day), plural(count as i64, "{n} memo", "{n} memos", &[]))));
                    let (selected, me) = (selected.clone(), me.clone());
                    btn.connect_clicked(move |_| {
                        selected.set(day);
                        let f = me.upgrade().and_then(|c| c.borrow().clone());
                        if let Some(f) = f {
                            f();
                        }
                    });
                    grid.attach(&btn, (cell % 7) as i32, (cell / 7 + 1) as i32, 1, 1);
                }
                col.append(&grid);
                let l = ctrl_label(&long_date(selected.get()));
                l.set_margin_start(4);
                l.set_margin_top(16);
                l.set_margin_bottom(4);
                col.append(&l);
                let memos = by_day.remove(&selected.get()).unwrap_or_default();
                if memos.is_empty() {
                    let e = label(t("No memos on this day."), &["dim-label"]);
                    e.set_margin_start(4);
                    e.set_margin_top(8);
                    col.append(&e);
                }
                for m in &memos {
                    let c = crate::ui::memos::memo_card(&w, m);
                    c.set_margin_start(0);
                    c.set_margin_end(0);
                    col.append(&c);
                }
        })
    };
    cell.replace(Some(render.clone()));
    unsafe { col.set_data("render", cell.clone()) };
    // Its closure holds the screen: let go when the screen closes (release.rs).
    {
        let c = cell.clone();
        crate::ui::release::on_close(&col, move || drop(c.take()));
    }
    {
        let (month, selected, r) = (month.clone(), selected.clone(), render.clone());
        today_b.connect_clicked(move |_| {
            month.set((ty, tm));
            selected.set(now);
            r();
        });
    }
    render();
    let sc = scrolled(&col);
    let r = render.clone();
    win.on(Event::Db, &sc, move || r());
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(&sc));
    adw::NavigationPage::builder().title(t("Calendar")).child(&tv).build()
}
