// SPDX-License-Identifier: GPL-3.0-only
//! The Tags tab (TagsScreen.kt): how much you've written, a heatmap of the days you wrote, and every tag
//! you use. Long-press a tag to rename or delete it in every memo (also offline).

use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::data::db::MemoEntity;
use crate::data::{accounts, markdown};
use crate::events::Event;
use crate::i18n::{f, plural, t};
use crate::rt;
use crate::ui::widgets::*;
use crate::ui::window::Window;

pub fn view(win: &Window) -> gtk::Widget {
    let col = vbox(10);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_top(8);
    col.set_margin_bottom(94);
    let animated = Rc::new(std::cell::Cell::new(false));
    let ring_cell: Rc<std::cell::RefCell<Option<glib::WeakRef<gtk::DrawingArea>>>> = Rc::new(std::cell::RefCell::new(None));
    {
        // The ring is drawn in code: draw it again in the new colours.
        let rc = ring_cell.clone();
        crate::theme::on_change(move || {
            if let Some(a) = rc.borrow().as_ref().and_then(|w| w.upgrade()) {
                a.queue_draw();
            }
        });
    }
    let reload = {
        let (w, col) = (win.clone(), col.clone());
        move || {
            let Some(s) = accounts::active() else { return };
            let memos = s.repo.list_memos();
            clear(&col);
            let mut counts: HashMap<String, usize> = HashMap::new();
            for m in &memos {
                for tg in markdown::extract_tags(&m.content) {
                    *counts.entry(tg).or_default() += 1;
                }
            }
            let mut tags: Vec<(String, usize)> = counts.into_iter().collect();
            tags.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
            let start = s.account.to_user().start_date;
            let days = (crate::util::today() - crate::util::local_day(start)).max(0);
            // The one big number: how many memos you've written, as one glowing ring (PulseRingHero).
            let hero = ring_hero(&memos.len().to_string(), &plural(memos.len() as i64, "Memo", "Memos", &[]), !animated.replace(true));
            ring_cell.replace(Some(hero.1.downgrade()));
            col.append(&hero.0);
            let stats = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).spacing(10).homogeneous(true).build();
            stats.append(&stat_card(&tags.len().to_string(), &plural(tags.len() as i64, "Tag", "Tags", &[])));
            stats.append(&stat_card(&days.to_string(), &plural(days, "Day", "Days", &[])));
            col.append(&stats);
            let card = vbox(0);
            card.add_css_class("ctrl-card");
            card.append(&heatmap(&memos));
            col.append(&card);
            if tags.is_empty() {
                let l = label(t("No tags yet. Add one to a memo by writing #something."), &["dim-label"]);
                l.set_margin_start(4);
                l.set_margin_top(16);
                col.append(&l);
            } else {
                let g = group(Some(t("Tags")), None);
                for (tag, n) in tags {
                    let r = adw::ActionRow::builder().title(glib::markup_escape_text(&format!("#{tag}"))).activatable(true).build();
                    r.add_prefix(&row_tile("memoctrl-tag-symbolic"));
                    r.add_suffix(&gtk::Label::builder().label(plural(n as i64, "{n} memo", "{n} memos", &[]).to_uppercase()).css_classes(["mono-strong", "dim-label"]).build());
                    let (w2, tg) = (w.clone(), tag.clone());
                    r.connect_activated(move |_| w2.push(&crate::ui::memos::tag_page(&w2, &tg)));
                    let (w3, tg) = (w.clone(), tag.clone());
                    on_long_press(&r, move || tag_actions(&w3, &tg));
                    g.add(&r);
                }
                col.append(&g);
            }
        }
    };
    let reload = Rc::new(reload);
    {
        let r = reload.clone();
        glib::idle_add_local_once(move || r());
    }
    let sc = scrolled(&col);
    let r = reload.clone();
    win.on(Event::Db, &sc, move || r());
    sc.upcast()
}

/// The Pulse hero (CtrlHeroRing in PulseRingHero): one ring in the accent, a sweep from the accent to a
/// lighter tint and back, over a blurred copy of itself for a soft glow, with the number (56, semibold,
/// smaller when long) and its label inside. 236 by 236 with an 18 wide stroke, filling up over 0.9 s.
fn ring_hero(value: &str, label_text: &str, animate: bool) -> (gtk::Widget, gtk::DrawingArea) {
    const SIZE: i32 = 236;
    const STROKE: f64 = 18.0;
    let area = gtk::DrawingArea::builder().content_width(SIZE).content_height(SIZE).halign(gtk::Align::Center).build();
    let shown = Rc::new(std::cell::Cell::new(if animate { 0.0f64 } else { 1.0 }));
    let sh = shown.clone();
    let sh_glow = shown.clone();
    area.set_draw_func(move |_, cr, w, h| {
        let pal = crate::theme::palette();
        let size = w.min(h) as f64;
        let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
        let r = size / 2.0 - (STROKE / 2.0 + 8.0);
        let set = |c: crate::theme::Rgb, a: f64| cr.set_source_rgba(c.0 as f64, c.1 as f64, c.2 as f64, a);
        set(pal.ring_track, 1.0);
        cr.set_line_width(STROKE);
        cr.arc(cx, cy, r, 0.0, std::f64::consts::TAU);
        let _ = cr.stroke();
        let sweep = sh.get() * std::f64::consts::TAU;
        if sweep <= 0.0 {
            return;
        }
        let start = -std::f64::consts::FRAC_PI_2;
        let light = pal.accent.lerp(crate::theme::Rgb(1.0, 1.0, 1.0), 0.45);
        // Drawn in short pieces so the colour runs along the ring: accent, lighter halfway round, accent.
        cr.set_line_width(STROKE);
        let n = ((sweep / std::f64::consts::TAU) * 120.0).ceil().max(1.0) as usize;
        for i in 0..n {
            let a0 = start + sweep * i as f64 / n as f64;
            let a1 = start + sweep * (i + 1) as f64 / n as f64;
            let pos = ((a0 + a1) / 2.0 - start) / std::f64::consts::TAU;
            let f = 1.0 - (pos * 2.0 - 1.0).abs();
            set(pal.accent.lerp(light, f as f32), 1.0);
            cr.set_line_cap(if i > 0 && i + 1 < n { gtk::cairo::LineCap::Butt } else { gtk::cairo::LineCap::Round });
            cr.arc(cx, cy, r, a0, a1 + 0.002);
            let _ = cr.stroke();
        }
    });
    if animate {
        let a2 = area.clone();
        let begin = std::time::Instant::now();
        area.add_tick_callback(move |_, _| {
            let p = (begin.elapsed().as_secs_f64() / 0.9).min(1.0);
            shown.set(1.0 - (1.0 - p).powi(3));
            a2.queue_draw();
            if p >= 1.0 { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
        });
    }
    // The glow: the lit arc again at 55% (dark) or 35% (light), blurred 14 dp under the ring
    // (Pulse.kt's Modifier.blur on a copy).
    let sh2 = sh_glow;
    let glow = crate::ui::glow::Glow::new(&area, 14.0, move |cr, w, h| {
        let frac = sh2.get();
        if frac <= 0.0 {
            return;
        }
        let pal = crate::theme::palette();
        let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
        let r = w.min(h) as f64 / 2.0 - (STROKE / 2.0 + 8.0);
        let a = if pal.dark { 0.55 } else { 0.35 };
        cr.set_source_rgba(pal.accent.0 as f64, pal.accent.1 as f64, pal.accent.2 as f64, a);
        cr.set_line_width(STROKE);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        let start = -std::f64::consts::FRAC_PI_2;
        cr.arc(cx, cy, r, start, start + frac * std::f64::consts::TAU);
        let _ = cr.stroke();
    });
    let o = gtk::Overlay::new();
    o.set_halign(gtk::Align::Center);
    o.set_child(Some(&glow));
    let inner = vbox(0);
    inner.set_halign(gtk::Align::Center);
    inner.set_valign(gtk::Align::Center);
    inner.set_margin_start(36);
    inner.set_margin_end(36);
    let big = gtk::Label::builder().label(value).css_classes(["ring-number"]).build();
    // Long numbers get smaller to fit inside the ring (autoSize, 56 down to 26).
    let n = value.chars().count();
    if n > 4 {
        big.add_css_class(if n > 6 { "smaller" } else { "small" });
    } else if crate::ui::widgets::large_text() {
        // Room for the name under it, inside the ring.
        big.add_css_class("small");
    }
    inner.append(&big);
    inner.append(&gtk::Label::builder().label(label_text).css_classes(["ring-label"]).justify(gtk::Justification::Center).wrap(true).lines(2).build());
    o.add_overlay(&inner);
    let wrap = vbox(0);
    wrap.add_css_class("ring-hero");
    wrap.append(&o);
    (wrap.upcast(), area)
}

fn stat_card(value: &str, name: &str) -> gtk::Widget {
    let c = vbox(10);
    c.add_css_class("ctrl-card");
    c.append(&ctrl_label(name));
    c.append(&gtk::Label::builder().label(value).css_classes(["readout"]).xalign(0.0).build());
    c.upcast()
}

/// The first day of the week where the phone's language puts it (Monday, or Sunday for English).
fn first_weekday() -> i64 {
    if crate::i18n::lang() == "en" && glib::language_names().iter().any(|l| l.starts_with("en_US") || l.starts_with("en_CA")) { 7 } else { 1 }
}

fn day_name(weekday: i64) -> String {
    // 2024-01-01 was a Monday.
    let d = glib::DateTime::from_local(2024, 1, (weekday as i32).clamp(1, 7), 12, 0, 0.0).ok();
    d.map(|d| crate::i18n::format_date(&d, "%a")).map(|s| s.to_uppercase()).unwrap_or_default()
}

/// A square per day, weeks as columns, today at the bottom right. Darker means more memos that day.
fn heatmap(memos: &[MemoEntity]) -> gtk::Widget {
    let mut counts: HashMap<i64, usize> = HashMap::new();
    for m in memos {
        *counts.entry(crate::util::local_day(m.date)).or_default() += 1;
    }
    let first = first_weekday();
    let row = hbox(6);
    let names = vbox(0);
    names.set_homogeneous(true);
    for i in [0, 3, 6] {
        let wd = (first - 1 + i) % 7 + 1;
        names.append(&gtk::Label::builder().label(day_name(wd)).css_classes(["ctrl-label"]).xalign(0.0).valign(gtk::Align::Center).build());
        if i != 6 {
            names.append(&gtk::Box::new(gtk::Orientation::Vertical, 0));
            names.append(&gtk::Box::new(gtk::Orientation::Vertical, 0));
        }
    }
    row.append(&names);
    let area = gtk::DrawingArea::builder().hexpand(true).content_height(118).build();
    let today = crate::util::today();
    let week_start = today - ((crate::util::weekday(today) - first).rem_euclid(7));
    let dark_check = area.clone();
    area.set_draw_func(move |_, cr, w, h| {
        let gap = 3.0;
        let cell = (h as f64 - gap * 6.0) / 7.0;
        let columns = (((w as f64) + gap) / (cell + gap)).floor().max(1.0) as i64;
        let total = columns as f64 * cell + (columns - 1) as f64 * gap;
        let left = w as f64 - total;
        let dark = adw::StyleManager::default().is_dark();
        let pink = (244.0 / 255.0, 114.0 / 255.0, 182.0 / 255.0);
        let deep = (190.0 / 255.0, 24.0 / 255.0, 93.0 / 255.0);
        let empty = if dark { (0x1A as f64 / 255.0, 0x1B as f64 / 255.0, 0x1F as f64 / 255.0) } else { (0xE9 as f64 / 255.0, 0xEB as f64 / 255.0, 0xEF as f64 / 255.0) };
        for col in 0..columns {
            let offset = columns - 1 - col;
            for r in 0..7 {
                let day = week_start - offset * 7 + r;
                if day > today {
                    continue;
                }
                let n = counts.get(&day).copied().unwrap_or(0);
                let (c, a) = match (n, dark) {
                    (0, _) => (empty, 1.0),
                    (1, true) => (pink, 0.30),
                    (2, true) => (pink, 0.52),
                    (3..=4, true) => (pink, 0.76),
                    (_, true) => (pink, 1.0),
                    (1, false) => (pink, 0.40),
                    (2, false) => (pink, 0.70),
                    (3..=4, false) => (pink, 1.0),
                    (_, false) => (deep, 1.0),
                };
                let x = left + col as f64 * (cell + gap);
                let y = r as f64 * (cell + gap);
                rounded(cr, x, y, cell, cell, cell * 0.2);
                cr.set_source_rgba(c.0, c.1, c.2, a);
                let _ = cr.fill();
                if day == today {
                    rounded(cr, x + 0.5, y + 0.5, cell - 1.0, cell - 1.0, cell * 0.2);
                    let fg = if dark { 0.96 } else { 0.07 };
                    cr.set_source_rgb(fg, fg, fg);
                    cr.set_line_width(1.0);
                    let _ = cr.stroke();
                }
            }
        }
    });
    // Redrawn when dark mode changes; the app-wide StyleManager only holds the heatmap weakly and
    // lets go of the handler when it goes (the Tags tab is rebuilt as memos change).
    let weak = dark_check.downgrade();
    let id = adw::StyleManager::default().connect_dark_notify(move |_| {
        if let Some(a) = weak.upgrade() {
            a.queue_draw();
        }
    });
    let id = std::cell::Cell::new(Some(id));
    dark_check.connect_destroy(move |_| {
        if let Some(id) = id.take() {
            adw::StyleManager::default().disconnect(id);
        }
    });
    row.append(&area);
    row.upcast()
}

pub fn rounded(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    use std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 1.5 * PI);
    cr.close_path();
}

/// Long-press a tag: rename it or delete it. Both say first how many memos change, and work offline.
pub fn tag_actions(win: &Window, tag: &str) {
    let Some(s) = accounts::active() else { return };
    let n = s.repo.count_memos_with_tag(tag);
    let tg = tag.to_string();
    let (w1, t1) = (win.clone(), tg.clone());
    let (w2, t2) = (win.clone(), tg.clone());
    let (w3, t3) = (win.clone(), tg.clone());
    action_sheet(
        win.widget(),
        &format!("#{tag}"),
        Some(&plural(n as i64, "{n} memo", "{n} memos", &[])),
        vec![
            // "Show memos" goes to the tag's memos, like a tap.
            SheetAction::new(t("Show memos"), "memoctrl-tag-symbolic", move || w1.push(&crate::ui::memos::tag_page(&w1, &t1))),
            SheetAction::new(t("Rename"), "document-edit-symbolic", move || rename(&w2, &t2, n)),
            SheetAction::danger(t("Delete tag"), "user-trash-symbolic", move || delete(&w3, &t3, n)),
        ],
    );
}

pub fn rename(win: &Window, tag: &str, n: usize) {
    let (w, tg) = (win.clone(), tag.to_string());
    text_input_dialog(win.widget(), &f("Rename #{tag}", &[("tag", &tag)]), t("New name"), t("Next"), tag, move |typed| {
        let Some(clean) = markdown::clean_tag_name(&typed) else {
            w.toast(t("A tag can't be empty or have spaces or #"));
            return;
        };
        if clean == tg {
            return;
        }
        let d = adw::AlertDialog::new(Some(&f("#{old} → #{new}", &[("old", &tg), ("new", &clean)])), Some(&plural(n as i64, "{n} memo has #{old}. It's changed to #{new}, and so are sub-tags like #{old}/…. The change syncs to your server like any edit, also if you're offline now.", "{n} memos have #{old}. They're changed to #{new}, and so are sub-tags like #{old}/…. The change syncs to your server like any edit, also if you're offline now.", &[("old", &tg), ("new", &clean)])));
        d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Rename"))]);
        d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        d.set_response_enabled("ok", n > 0);
        let (w2, tg2) = (w.clone(), tg.clone());
        d.connect_response(None, move |_, r| {
            if r != "ok" {
                return;
            }
            let Some(s) = accounts::active() else { return };
            let (old, new) = (tg2.clone(), clean.clone());
            w2.toast(&plural(n as i64, "Renamed to #{new} in {n} memo", "Renamed to #{new} in {n} memos", &[("new", &new)]));
            rt::rt().spawn(async move {
                s.repo.rename_tag(&old, Some(&new)).await;
            });
        });
        d.present(Some(w.widget()));
    });
}

fn delete(win: &Window, tag: &str, n: usize) {
    let (w, tg) = (win.clone(), tag.to_string());
    confirm(win.widget(), &f("Delete #{tag}?", &[("tag", &tag)]), &plural(n as i64, "#{tag} (and its sub-tags) is taken out of the text of {n} memo. The memo itself stays. The change syncs to your server like any edit.", "#{tag} (and its sub-tags) is taken out of the text of {n} memos. The memos themselves stay. The change syncs to your server like any edit.", &[("tag", &tag)]), t("Delete tag"), true, move || {
        let Some(s) = accounts::active() else { return };
        w.toast(&plural(n as i64, "Removed #{tag} from {n} memo", "Removed #{tag} from {n} memos", &[("tag", &tg)]));
        let old = tg.clone();
        rt::rt().spawn(async move {
            s.repo.rename_tag(&old, None).await;
        });
    });
}
