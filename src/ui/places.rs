// SPDX-License-Identifier: GPL-3.0-only
//! Places (PlacesScreen.kt): the memos that have a location, as dots on a map; tapping a dot shows the
//! memo. The map pictures come from openstreetmap.org and are only loaded after you turn that on here
//! (it tells that website which areas you look at). Until then the dots are drawn on an empty
//! background, in the right places relative to each other.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{cairo, gdk};

use crate::data::{accounts, prefs};
use crate::events::Event;
use crate::i18n::t;
use crate::rt;
use crate::ui::widgets::*;
use crate::ui::window::Window;

const MIN_ZOOM: f64 = 1.0;
const MAX_ZOOM: f64 = 18.0;
const TILE: f64 = 256.0;

/// Longitude as a fraction of the world's width (Web Mercator), 0 at 180° west.
fn world_x(lon: f64) -> f64 {
    (lon + 180.0) / 360.0
}

/// Latitude as a fraction of the world's height (Web Mercator), 0 at the top.
fn world_y(lat: f64) -> f64 {
    let l = lat.clamp(-85.0511, 85.0511) * PI / 180.0;
    (1.0 - (l.tan() + 1.0 / l.cos()).ln() / PI) / 2.0
}

struct Map {
    points: RefCell<Vec<(String, f64, f64)>>,
    cx: Cell<f64>,
    cy: Cell<f64>,
    zoom: Cell<f64>,
    selected: RefCell<Option<String>>,
    tiles: RefCell<HashMap<(i32, i64, i64), cairo::ImageSurface>>,
    loading: RefCell<HashSet<(i32, i64, i64)>>,
    fitted: Cell<bool>,
}

fn surface_of(tex: &gdk::Texture) -> Option<cairo::ImageSurface> {
    let (w, h) = (tex.width(), tex.height());
    let stride = cairo::Format::ARgb32.stride_for_width(w as u32).ok()?;
    let mut data = vec![0u8; stride as usize * h as usize];
    tex.download(&mut data, stride as usize);
    cairo::ImageSurface::create_for_data(data, cairo::Format::ARgb32, w, h, stride).ok()
}

pub fn page(win: &Window) -> adw::NavigationPage {
    let header = BackBar::new(t("Places"), None).hb;
    let map_b = gtk::Button::builder().icon_name("memoctrl-map-symbolic").tooltip_text(crate::i18n::t("Map")).build();
    header.pack_end(&map_b);
    let stack = gtk::Stack::new();
    let empty = message_view("location-services-disabled-symbolic", t("No memos with a location"), t("Add a location to a memo in the editor and it shows up here."), None);
    stack.add_named(&empty, Some("empty"));
    let body = vbox(0);
    stack.add_named(&body, Some("map"));
    let map = Rc::new(Map { points: RefCell::new(vec![]), cx: Cell::new(0.5), cy: Cell::new(0.5), zoom: Cell::new(2.0), selected: RefCell::new(None), tiles: RefCell::new(HashMap::new()), loading: RefCell::new(HashSet::new()), fitted: Cell::new(false) });
    let area = gtk::DrawingArea::builder().hexpand(true).vexpand(true).build();
    area.add_css_class("map-area");
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&area));
    let credit = gtk::Label::builder().label("© OpenStreetMap contributors").css_classes(["osm-credit"]).halign(gtk::Align::End).valign(gtk::Align::End).build();
    overlay.add_overlay(&credit);
    body.append(&overlay);
    let below = vbox(0);
    body.append(&below);

    let update_button = {
        let (map_b, credit) = (map_b.clone(), credit.clone());
        move || {
            let on = prefs::load().map_tiles;
            map_b.set_tooltip_text(Some(if on { t("Hide the map") } else { t("Show the map") }));
            if on {
                map_b.add_css_class("accent-text");
            } else {
                map_b.remove_css_class("accent-text");
            }
            credit.set_visible(on);
        }
    };
    update_button();
    let update_button = Rc::new(update_button);

    let show_below: Rc<dyn Fn()> = {
        let (w, map, below) = (win.clone(), map.clone(), below.clone());
        Rc::new(move || {
            clear(&below);
            let sel = map.selected.borrow().clone();
            let memo = sel.and_then(|id| accounts::active().and_then(|s| s.repo.get_memo(&id)));
            match memo {
                Some(m) => {
                    let sc = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).max_content_height(320).child(&crate::ui::memos::memo_card(&w, &m)).build();
                    below.append(&sc);
                }
                None => {
                    let l = label(if prefs::load().map_tiles { t("Tap a dot to see its memo. Drag to move, pinch to zoom.") } else { t("Tap a dot to see its memo. The dots are in the right places, but the map itself isn't loaded: tap the map button at the top to show it.") }, &["caption", "dim-label"]);
                    l.set_margin_start(20);
                    l.set_margin_end(20);
                    l.set_margin_top(12);
                    l.set_margin_bottom(12);
                    below.append(&l);
                }
            }
        })
    };

    // ---------- Drawing ----------
    {
        let (map, area2) = (map.clone(), area.clone());
        area.set_draw_func(move |_, cr, w, h| {
            let (w, h) = (w as f64, h as f64);
            let points = map.points.borrow();
            if !map.fitted.get() && !points.is_empty() && w > 1.0 {
                // Start with every dot in view.
                let (mut minx, mut maxx, mut miny, mut maxy) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
                for (_, x, y) in points.iter() {
                    minx = minx.min(*x);
                    maxx = maxx.max(*x);
                    miny = miny.min(*y);
                    maxy = maxy.max(*y);
                }
                let dx = (maxx - minx).max(1e-9);
                let dy = (maxy - miny).max(1e-9);
                let fit = (w / (TILE * dx)).log2().min((h / (TILE * dy)).log2()) - 0.6;
                map.cx.set((minx + maxx) / 2.0);
                map.cy.set((miny + maxy) / 2.0);
                map.zoom.set(if points.len() == 1 || fit > 14.0 { 14.0 } else { fit.clamp(MIN_ZOOM, MAX_ZOOM) });
                map.fitted.set(true);
            }
            let zoom = map.zoom.get();
            let world = TILE * 2f64.powf(zoom);
            let left = map.cx.get() * world - w / 2.0;
            let top = map.cy.get() * world - h / 2.0;
            if prefs::load().map_tiles {
                let z = zoom.floor().clamp(0.0, 19.0) as i32;
                let n = 1i64 << z;
                let ts = TILE * 2f64.powf(zoom - z as f64);
                let (fx, lx) = ((left / ts).floor() as i64, ((left + w) / ts).floor() as i64);
                let (fy, ly) = ((top / ts).floor().max(0.0) as i64, ((top + h) / ts).floor().min((n - 1) as f64) as i64);
                for ty in fy..=ly {
                    for tx in fx..=lx {
                        let wx = tx.rem_euclid(n);
                        let key = (z, wx, ty);
                        let surf = map.tiles.borrow().get(&key).cloned();
                        match surf {
                            Some(s) => {
                                let _ = cr.save();
                                cr.translate(tx as f64 * ts - left, ty as f64 * ts - top);
                                let k = (ts + 1.0) / s.width() as f64;
                                cr.scale(k, k);
                                let _ = cr.set_source_surface(&s, 0.0, 0.0);
                                let _ = cr.paint();
                                let _ = cr.restore();
                            }
                            None => {
                                if map.loading.borrow_mut().insert(key) {
                                    let (map2, area3) = (map.clone(), area2.clone());
                                    rt::spawn_local(async move {
                                        let url = format!("https://tile.openstreetmap.org/{}/{}/{}.png", key.0, key.1, key.2);
                                        if let Some(tex) = crate::ui::images::texture(&url, 256).await {
                                            if let Some(s) = surface_of(&tex) {
                                                map2.tiles.borrow_mut().insert(key, s);
                                                area3.queue_draw();
                                            }
                                        }
                                        map2.loading.borrow_mut().remove(&key);
                                    });
                                }
                            }
                        }
                    }
                }
            }
            let accent = (244.0 / 255.0, 114.0 / 255.0, 182.0 / 255.0);
            let sel = map.selected.borrow().clone();
            for (id, x, y) in points.iter() {
                // The nearest copy of the dot when the map wraps around the date line.
                let mut px = x * world - left;
                if px < -world / 2.0 {
                    px += world;
                } else if px > w + world / 2.0 {
                    px -= world;
                }
                let py = y * world - top;
                if px < -22.0 || px > w + 22.0 || py < -22.0 || py > h + 22.0 {
                    continue;
                }
                let is_sel = sel.as_deref() == Some(id.as_str());
                cr.arc(px, py, 11.0, 0.0, 2.0 * PI);
                if is_sel {
                    cr.set_source_rgb(0.0, 0.0, 0.0);
                } else {
                    cr.set_source_rgb(accent.0, accent.1, accent.2);
                }
                let _ = cr.fill_preserve();
                cr.set_line_width(3.0);
                if is_sel {
                    cr.set_source_rgb(accent.0, accent.1, accent.2);
                } else {
                    cr.set_source_rgb(0.0, 0.0, 0.0);
                }
                let _ = cr.stroke();
            }
        });
    }

    // ---------- Moving and zooming ----------
    let drag = gtk::GestureDrag::new();
    {
        let start = Rc::new(Cell::new((0.0, 0.0)));
        let (m1, s2) = (map.clone(), start.clone());
        drag.connect_drag_begin(move |_, _, _| s2.set((m1.cx.get(), m1.cy.get())));
        let (map, area2) = (map.clone(), area.clone());
        drag.connect_drag_update(move |g, dx, dy| {
            // (A finger from there goes back; a mouse can't.)
            if g.device().is_some_and(|d| d.source() == gtk::gdk::InputSource::Touchscreen) && crate::ui::aside::from_edge(g) {
                return;
            }
            // (To the right only, which the page would take. Else a second finger that comes later could no longer zoom.)
            if dx > 0.0 {
                crate::ui::aside::any(g, dx, dy);
            }
            let world = TILE * 2f64.powf(map.zoom.get());
            let (sx, sy) = start.get();
            let nx = sx - dx / world;
            map.cx.set(nx - nx.floor());
            map.cy.set((sy - dy / world).clamp(0.0, 1.0));
            area2.queue_draw();
        });
    }
    area.add_controller(drag);
    let zoom_to = {
        let (map, area2) = (map.clone(), area.clone());
        Rc::new(move |new_zoom: f64, fx: f64, fy: f64| {
            // Keep the place under the fingers where it is while zooming.
            let (w, h) = (area2.width() as f64, area2.height() as f64);
            let before = TILE * 2f64.powf(map.zoom.get());
            let nz = new_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
            let after = TILE * 2f64.powf(nz);
            let wx = (map.cx.get() * before - w / 2.0 + fx) / before;
            let wy = (map.cy.get() * before - h / 2.0 + fy) / before;
            map.zoom.set(nz);
            let nx = (wx * after - fx + w / 2.0) / after;
            map.cx.set(nx - nx.floor());
            map.cy.set(((wy * after - fy + h / 2.0) / after).clamp(0.0, 1.0));
            area2.queue_draw();
        })
    };
    let pinch = gtk::GestureZoom::new();
    {
        let base = Rc::new(Cell::new(0.0));
        let (map, b2) = (map.clone(), base.clone());
        pinch.connect_begin(move |_, _| b2.set(map.zoom.get()));
        let z = zoom_to.clone();
        pinch.connect_scale_changed(move |g, s| {
            let (fx, fy) = g.bounding_box_center().unwrap_or((0.0, 0.0));
            z(base.get() + s.log2(), fx, fy);
        });
    }
    area.add_controller(pinch);
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    {
        let (map, z, area2) = (map.clone(), zoom_to.clone(), area.clone());
        scroll.connect_scroll(move |_, _, dy| {
            z(map.zoom.get() - dy * 0.5, area2.width() as f64 / 2.0, area2.height() as f64 / 2.0);
            gtk::glib::Propagation::Stop
        });
    }
    area.add_controller(scroll);
    let click = gtk::GestureClick::new();
    {
        let (map, area2, below) = (map.clone(), area.clone(), show_below.clone());
        click.connect_released(move |_, n, x, y| {
            if n != 1 {
                return;
            }
            let (w, h) = (area2.width() as f64, area2.height() as f64);
            let world = TILE * 2f64.powf(map.zoom.get());
            let left = map.cx.get() * world - w / 2.0;
            let top = map.cy.get() * world - h / 2.0;
            let mut best: Option<(f64, String)> = None;
            for (id, px, py) in map.points.borrow().iter() {
                let mut sx = px * world - left;
                if sx < -world / 2.0 {
                    sx += world;
                } else if sx > w + world / 2.0 {
                    sx -= world;
                }
                let d = ((sx - x).powi(2) + (py * world - top - y).powi(2)).sqrt();
                if d < 22.0 && best.as_ref().map(|b| d < b.0).unwrap_or(true) {
                    best = Some((d, id.clone()));
                }
            }
            if let Some((_, id)) = best {
                let cur = map.selected.borrow().clone();
                map.selected.replace(if cur.as_deref() == Some(id.as_str()) { None } else { Some(id) });
                area2.queue_draw();
                below();
            }
        });
    }
    area.add_controller(click);

    let reload: Rc<dyn Fn()> = {
        let (map, stack, area, below) = (map.clone(), stack.clone(), area.clone(), show_below.clone());
        Rc::new(move || {
            let Some(s) = accounts::active() else { return };
            let pts: Vec<(String, f64, f64)> = s.repo.list_memos().into_iter().filter_map(|m| m.location.filter(|l| l.has_valid_coordinates()).map(|l| (m.identifier.clone(), world_x(l.longitude), world_y(l.latitude)))).collect();
            if pts.len() != map.points.borrow().len() {
                map.fitted.set(false);
            }
            stack.set_visible_child_name(if pts.is_empty() { "empty" } else { "map" });
            // Out of the cell first: the block below writes to it (that crashed when the pin was gone).
            let sel = map.selected.borrow().clone();
            if let Some(sel) = sel {
                if !pts.iter().any(|p| p.0 == sel) {
                    map.selected.replace(None);
                }
            }
            map.points.replace(pts);
            area.queue_draw();
            below();
        })
    };
    reload();
    {
        let r = reload.clone();
        win.on(Event::Db, &stack, move || r());
    }
    {
        let (w, area, ub, below) = (win.clone(), area.clone(), update_button.clone(), show_below.clone());
        map_b.connect_clicked(move |_| {
            if prefs::load().map_tiles {
                prefs::update(|p| p.map_tiles = false);
                ub();
                area.queue_draw();
                below();
                return;
            }
            let (area, ub, below) = (area.clone(), ub.clone(), below.clone());
            let d = adw::AlertDialog::new(Some(t("Load the map from OpenStreetMap?")), Some(t("The map pictures come from openstreetmap.org, not from your Memos server. That website then sees which areas you look at, which is roughly where your memos were written. Your memos themselves are never sent. You can turn this off again with the map button.")));
            d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Show the map"))]);
            d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
            d.connect_response(None, move |_, r| {
                if r == "ok" {
                    prefs::update(|p| p.map_tiles = true);
                    ub();
                    area.queue_draw();
                    below();
                }
            });
            d.present(Some(w.widget()));
        });
    }
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(&stack));
    adw::NavigationPage::builder().title(t("Places")).child(&tv).build()
}
