// SPDX-License-Identifier: GPL-3.0-only
//! Pictures and files of a memo (Attachments.kt, ImageViewer.kt): a grid of pictures (tap for the
//! full-screen viewer), a chip per file (tap plays a sound right here, any other file opens in another
//! app), the location, and getting a server file onto the phone.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gst::prelude::*;
use gtk::{gdk, gio, glib};

use crate::api::Location;
use crate::data::db::ResourceEntity;
use crate::data::{accounts, files, prefs};
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::markdown::{is_external, open_link};
use crate::ui::widgets::*;
use crate::ui::window::Window;

/// The pictures of a memo, three across; tapping one opens the viewer. Pictures that are only a link
/// to another website load only with "Load pictures from other websites" on; until then they're a link.
pub fn image_grid(images: &[ResourceEntity], server: Option<&str>, on_remove: Option<Rc<dyn Fn(&ResourceEntity)>>) -> Option<gtk::Widget> {
    if images.is_empty() {
        return None;
    }
    let server = server.map(str::to_string).or_else(|| accounts::active().map(|s| s.account.host.clone()));
    let external_ok = prefs::load().external_images;
    let blocked: Vec<bool> = images.iter().map(|r| !external_ok && is_external(r.display_uri(), server.as_deref())).collect();
    let viewable: Vec<String> = images.iter().zip(&blocked).filter(|(_, b)| !**b).map(|(r, _)| r.display_uri().to_string()).collect();
    let grid = gtk::Grid::builder().column_spacing(4).row_spacing(4).column_homogeneous(true).build();
    for (i, r) in images.iter().enumerate() {
        // A square as wide as its column, whatever the picture's shape is and before it's loaded.
        let square = gtk::Picture::builder().paintable(&gdk::Paintable::new_empty(360, 360)).can_shrink(true).hexpand(true).accessible_role(gtk::AccessibleRole::Presentation).build();
        let cell = gtk::Overlay::builder().child(&square).build();
        if blocked[i] {
            let host = reqwest::Url::parse(r.display_uri()).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or(r.display_uri().to_string());
            let b = vbox(4);
            b.add_css_class("thumb-link");
            b.set_valign(gtk::Align::Fill);
            b.append(&icon("image-x-generic-symbolic", 20, &["dim-label"]));
            let l = gtk::Label::builder()
                .label(f("{name} · {host}", &[("name", &if r.filename.trim().is_empty() { t("Image").to_string() } else { r.filename.clone() }), ("host", &host)]))
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .lines(3)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .justify(gtk::Justification::Center)
                .css_classes(["caption", "dim-label"])
                .build();
            b.append(&l);
            b.set_vexpand(true);
            let btn = gtk::Button::builder().child(&b).css_classes(["flat", "thumb-link"]).build();
            let u = r.display_uri().to_string();
            btn.connect_clicked(move |b| open_link(b, &u));
            cell.add_overlay(&btn);
            cell.set_measure_overlay(&btn, true);
        } else {
            let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).can_shrink(true).css_classes(["thumb"]).build();
            pic.set_overflow(gtk::Overflow::Hidden);
            pic.set_alternative_text(Some(&r.filename));
            crate::ui::images::load_into(&pic, r.display_uri(), 360);
            let click = gtk::GestureClick::new();
            let (list, idx) = (viewable.clone(), viewable.iter().position(|u| u == r.display_uri()).unwrap_or(0));
            click.connect_released(move |g, _, _, _| {
                if let Some(w) = g.widget() {
                    view_urls(&w, list.clone(), idx);
                }
            });
            pic.add_controller(click);
            cell.add_overlay(&pic);
        }
        if let Some(rm) = on_remove.clone() {
            let b = gtk::Button::builder().icon_name("window-close-symbolic").css_classes(["thumb-remove"]).halign(gtk::Align::End).valign(gtk::Align::Start).tooltip_text(f("Remove {name}", &[("name", &r.filename)])).build();
            let rr = r.clone();
            b.connect_clicked(move |_| rm(&rr));
            cell.add_overlay(&b);
        }
        grid.attach(&cell, (i % 3) as i32, (i / 3) as i32, 1, 1);
    }
    // Keep three columns even with one or two pictures.
    for i in images.len()..3 {
        grid.attach(&gtk::Box::new(gtk::Orientation::Horizontal, 0), i as i32, 0, 1, 1);
    }
    Some(grid.upcast())
}

// ---------- Sound ----------

thread_local! {
    static PLAYER: RefCell<Option<(String, gst::Element, Rc<dyn Fn()>)>> = const { RefCell::new(None) };
}

/// Stops the sound that's playing, if any.
pub fn stop_audio() {
    if let Some((_, p, done)) = PLAYER.with(|pl| pl.borrow_mut().take()) {
        let _ = p.set_state(gst::State::Null);
        done();
    }
}

fn playing(id: &str) -> bool {
    PLAYER.with(|p| p.borrow().as_ref().map(|(i, _, _)| i == id).unwrap_or(false))
}

/// Plays one sound file at a time. [done] runs when it stops.
fn play(id: &str, path: &std::path::Path, done: Rc<dyn Fn()>) -> bool {
    stop_audio();
    // Set up with the first sound, not before the app's first window (16 ms on the phone).
    if gst::init().is_err() {
        return false;
    }
    let Ok(p) = gst::ElementFactory::make("playbin").build() else { return false };
    let uri = files::file_uri(path);
    p.set_property("uri", &uri);
    let Some(bus) = p.bus() else { return false };
    let idc = id.to_string();
    let watch = bus.add_watch_local(move |_, msg| {
        match msg.view() {
            gst::MessageView::Eos(_) | gst::MessageView::Error(_) => {
                if playing(&idc) {
                    stop_audio();
                }
                glib::ControlFlow::Break
            }
            _ => glib::ControlFlow::Continue,
        }
    });
    if p.set_state(gst::State::Playing).is_err() {
        let _ = p.set_state(gst::State::Null);
        return false;
    }
    if let Ok(w) = watch {
        // The watch lives as long as the bus does.
        std::mem::forget(w);
    }
    PLAYER.with(|pl| pl.replace(Some((id.to_string(), p, done))));
    true
}

/// Files that aren't pictures: a chip each. Tapping plays a sound file, and opens any other file in
/// another app (a long press opens a sound file in another app too).
pub fn attachment_chips(list: &[ResourceEntity], on_remove: Option<Rc<dyn Fn(&ResourceEntity)>>) -> Option<gtk::Widget> {
    if list.is_empty() {
        return None;
    }
    let fb = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).column_spacing(8).row_spacing(8).homogeneous(false).max_children_per_line(2).min_children_per_line(1).build();
    for r in list {
        let row = hbox(8);
        row.add_css_class("file-chip");
        let audio = r.is_audio();
        let ic = icon(if audio { "media-playback-start-symbolic" } else { "mail-attachment-symbolic" }, 16, &["accent-text"]);
        let spin = adw::Spinner::builder().visible(false).build();
        row.append(&ic);
        row.append(&spin);
        let name = gtk::Label::builder().label(if r.filename.trim().is_empty() { t("Attachment").to_string() } else { r.filename.clone() }).ellipsize(gtk::pango::EllipsizeMode::Middle).max_width_chars(26).build();
        row.append(&name);
        if let Some(rm) = on_remove.clone() {
            let b = gtk::Button::builder().icon_name("window-close-symbolic").css_classes(["flat", "circular"]).tooltip_text(f("Remove {name}", &[("name", &r.filename)])).build();
            let rr = r.clone();
            b.connect_clicked(move |_| rm(&rr));
            row.append(&b);
        }
        let btn = gtk::Button::builder().child(&row).css_classes(["flat"]).build();
        btn.set_tooltip_text(Some(if audio { t("Play") } else { t("Attachment") }));
        // A button takes the tap on its way in, so before the remove button inside it: its turn comes after.
        for c in btn.observe_controllers().iter::<glib::Object>().flatten() {
            if let Ok(g) = c.downcast::<gtk::GestureClick>() {
                g.set_propagation_phase(gtk::PropagationPhase::Bubble);
            }
        }
        let res = r.clone();
        let (ic2, spin2) = (ic.clone(), spin.clone());
        btn.connect_clicked(move |b| {
            let res = res.clone();
            if audio && playing(&res.identifier) {
                stop_audio();
                return;
            }
            let (b, ic, spin) = (b.clone(), ic2.clone(), spin2.clone());
            spin.set_visible(true);
            ic.set_visible(false);
            rt::spawn_local(async move {
                let file = ensure_local_file(&res).await;
                spin.set_visible(false);
                ic.set_visible(true);
                let Some(file) = file else {
                    toast(t("Couldn't open this attachment"));
                    return;
                };
                if audio {
                    let ic3 = ic.clone();
                    let done: Rc<dyn Fn()> = Rc::new(move || {
                        ic3.set_icon_name(Some("media-playback-start-symbolic"));
                        ic3.set_tooltip_text(Some(t("Play")));
                    });
                    if play(&res.identifier, &file, done) {
                        ic.set_icon_name(Some("media-playback-stop-symbolic"));
                        ic.set_tooltip_text(Some(t("Stop")));
                    } else {
                        toast(t("Couldn't open this attachment"));
                    }
                } else {
                    open_file(&b, &file, false);
                }
            });
        });
        if audio {
            let res = r.clone();
            let b2 = btn.clone();
            on_long_press(&btn, move || {
                stop_audio();
                let (res, b) = (res.clone(), b2.clone());
                rt::spawn_local(async move {
                    match ensure_local_file(&res).await {
                        Some(file) => open_file(&b, &file, false),
                        None => toast(t("Couldn't open this attachment")),
                    }
                });
            });
        }
        fb.append(&btn);
    }
    Some(fb.upcast())
}

fn toast(s: &str) {
    if let Some(w) = Window::current() {
        w.toast(s);
    }
}

/// Opens a file in another app; with [choose], the app chooser (Share).
pub fn open_file(w: &impl IsA<gtk::Widget>, path: &std::path::Path, choose: bool) {
    crate::data::lock::expect_return();
    let l = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
    l.set_always_ask(choose);
    let parent = w.root().and_then(|r| r.downcast::<gtk::Window>().ok());
    l.launch(parent.as_ref(), gio::Cancellable::NONE, |r| {
        if r.is_err() {
            toast(t("No app can open this file"));
        }
    });
}

/// Gets an attachment onto the phone: its kept copy, or a download from the server (which is then
/// kept, so it opens offline next time). None when that failed.
pub async fn ensure_local_file(r: &ResourceEntity) -> Option<PathBuf> {
    for u in [r.local_uri.as_deref(), Some(r.uri.as_str())].into_iter().flatten() {
        if let Some(p) = files::path_of(u).filter(|p| p.is_file()) {
            return Some(p);
        }
    }
    if !crate::api::is_web(&r.uri) {
        return None;
    }
    let target = files::cache_dir("open").join(files::safe_name(&format!("{}_{}", r.identifier, if r.filename.trim().is_empty() { "attachment" } else { &r.filename })));
    let (uri, t2) = (r.uri.clone(), target.clone());
    let token = crate::ui::images::token_for(&uri);
    rt::run(async move { crate::ui::images::download_to(&uri, token.as_deref(), &t2).await }).await.ok()?;
    let kept = accounts::active().and_then(|s| s.repo.cache_resource_file(&r.identifier, &target)).and_then(|k| k.local_uri.and_then(|u| files::path_of(&u)));
    match kept.filter(|p| p.is_file()) {
        Some(p) => {
            let _ = std::fs::remove_file(&target);
            Some(p)
        }
        None => Some(target),
    }
}

/// Where a memo was written. Tapping opens it in a map app (or OpenStreetMap in the browser).
pub fn location_row(loc: &Location, on_click: Option<Rc<dyn Fn()>>) -> gtk::Widget {
    let b = gtk::Button::builder().css_classes(["flat"]).halign(gtk::Align::Start).build();
    // (A whole address goes over several lines: on one it made the page, and every tab with it, wider than the window.)
    let c = hbox(6);
    c.add_css_class("accent-text");
    c.append(&gtk::Image::from_icon_name("mark-location-symbolic"));
    let place = gtk::Label::builder().label(loc.display_text()).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar);
    c.append(&place.natural_wrap_mode(gtk::NaturalWrapMode::None).lines(3).ellipsize(gtk::pango::EllipsizeMode::End).build());
    b.set_child(Some(&c));
    b.set_tooltip_text(Some(t("Location")));
    let l = loc.clone();
    b.set_sensitive(on_click.is_some() || l.has_valid_coordinates());
    b.connect_clicked(move |b| match &on_click {
        Some(f) => f(),
        None => open_location(b, &l),
    });
    b.upcast()
}

pub fn open_location(w: &impl IsA<gtk::Widget>, l: &Location) {
    let geo = format!("geo:{:.6},{:.6}", l.latitude, l.longitude);
    let osm = format!("https://www.openstreetmap.org/?mlat={0:.6}&mlon={1:.6}#map=16/{0:.6}/{1:.6}", l.latitude, l.longitude);
    // A map app when there's one for geo: addresses, else the browser.
    let has_maps = gio::AppInfo::default_for_uri_scheme("geo").is_some();
    if let Some(win) = w.root().and_then(|r| r.downcast::<gtk::Window>().ok()) {
        open_uri(&win, if has_maps { &geo } else { &osm });
    }
}

// ---------- The picture viewer ----------

/// Full-screen pictures: swipe between them, pinch or double-tap to zoom.
pub fn view_urls(w: &impl IsA<gtk::Widget>, urls: Vec<String>, start: usize) {
    if urls.is_empty() {
        return;
    }
    let carousel = adw::Carousel::builder().vexpand(true).hexpand(true).allow_scroll_wheel(true).build();
    for u in &urls {
        carousel.append(&zoomable(u, carousel.downgrade()));
    }
    let tv = adw::ToolbarView::new();
    tv.add_css_class("viewer");
    let hb = adw::HeaderBar::builder().show_end_title_buttons(false).show_start_title_buttons(false).build();
    let pos = gtk::Label::new(None);
    hb.set_title_widget(Some(&pos));
    let close = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text(t("Close")).build();
    hb.pack_start(&close);
    let share = gtk::Button::builder().icon_name("document-send-symbolic").tooltip_text(t("Share")).build();
    hb.pack_end(&share);
    tv.add_top_bar(&hb);
    tv.set_content(Some(&carousel));
    let d = adw::Dialog::builder().child(&tv).content_width(4000).content_height(4000).presentation_mode(adw::DialogPresentationMode::Floating).build();
    let n = urls.len();
    let update = {
        let pos = pos.clone();
        move |i: usize| pos.set_label(&if n > 1 { f("{n} / {total}", &[("n", &(i + 1)), ("total", &n)]) } else { String::new() })
    };
    update(start);
    carousel.connect_page_changed(move |_, i| update(i as usize));
    let c2 = carousel.clone();
    // Once the carousel has its size: before that it can stay on the first.
    carousel.add_tick_callback(move |_, _| {
        if c2.width() == 0 {
            return glib::ControlFlow::Continue;
        }
        c2.scroll_to(&c2.nth_page(start as u32), false);
        glib::ControlFlow::Break
    });
    let d2 = d.clone();
    close.connect_clicked(move |_| {
        d2.close();
    });
    let (c3, urls2) = (carousel.clone(), urls.clone());
    share.connect_clicked(move |b| {
        let i = c3.position().round() as usize;
        let Some(u) = urls2.get(i).cloned() else { return };
        let b = b.clone();
        rt::spawn_local(async move {
            match local_copy_of(&u).await {
                Some(p) => open_file(&b, &p, true),
                None => toast(t("Couldn't get this file")),
            }
        });
    });
    crate::ui::says::says(&d);
    d.present(Some(w));
}

/// A picture as a file on the phone, for sharing.
async fn local_copy_of(uri: &str) -> Option<PathBuf> {
    if let Some(p) = files::path_of(uri).filter(|p| p.is_file()) {
        return Some(p);
    }
    let name = reqwest::Url::parse(uri).ok().and_then(|u| u.path_segments().and_then(|mut s| s.next_back().map(str::to_string))).filter(|s| !s.is_empty()).unwrap_or("picture".into());
    let target = files::cache_dir("open").join(files::safe_name(&glib::Uri::unescape_string(&name, None::<&str>).map(|s| s.to_string()).unwrap_or(name)));
    let (u, t2) = (uri.to_string(), target.clone());
    let token = crate::ui::images::token_for(uri);
    rt::run(async move { crate::ui::images::download_to(&u, token.as_deref(), &t2).await }).await.ok()?;
    Some(target)
}

fn zoomable(uri: &str, car: glib::WeakRef<adw::Carousel>) -> gtk::Widget {
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).can_shrink(true).hexpand(true).vexpand(true).build();
    crate::ui::images::load_into(&pic, uri, 2400);
    // (Bars only when zoomed in, by themselves: with "External" this would take a finger's swipe to the next picture.)
    let sc = gtk::ScrolledWindow::builder().child(&pic).hexpand(true).vexpand(true).build();
    // Zoom: pinch, or double tap between fit and 2.5×.
    let zoom = Rc::new(std::cell::Cell::new(1.0f64));
    let apply = {
        // (Weak: the gestures on these hold this, and the picture would stay in memory.)
        let (pic, sc, zoom) = (pic.downgrade(), sc.downgrade(), zoom.clone());
        Rc::new(move |z: f64, x: f64, y: f64| {
            let (Some(pic), Some(sc)) = (pic.upgrade(), sc.upgrade()) else { return };
            let z = z.clamp(1.0, 5.0);
            let old = zoom.replace(z);
            // Zoomed in, a finger moves the picture instead of going to the next one.
            if let Some(c) = car.upgrade() {
                c.set_interactive(z <= 1.01);
            }
            if z <= 1.01 {
                pic.set_size_request(-1, -1);
            } else {
                let (w, h) = (sc.width().max(1), sc.height().max(1));
                pic.set_size_request((w as f64 * z) as i32, (h as f64 * z) as i32);
                // The spot at (x, y) stays there.
                for (adj, at, side) in [(sc.hadjustment(), x, sc.width() as f64), (sc.vadjustment(), y, sc.height() as f64)] {
                    let value = (adj.value() + at) * z / old - at;
                    adj.set_upper((side * z).max(side));
                    adj.set_value(value);
                }
            }
        })
    };
    let pinch = gtk::GestureZoom::new();
    let start = Rc::new(std::cell::Cell::new(1.0));
    let (st, z2) = (start.clone(), zoom.clone());
    pinch.connect_begin(move |_, _| st.set(z2.get()));
    let a2 = apply.clone();
    pinch.connect_scale_changed(move |g, s| {
        let (x, y) = g.bounding_box_center().unwrap_or_default();
        a2(start.get() * s, x, y);
    });
    sc.add_controller(pinch);
    let dbl = gtk::GestureClick::new();
    dbl.connect_pressed(move |_, n, x, y| {
        if n == 2 {
            apply(if zoom.get() > 1.01 { 1.0 } else { 2.5 }, x, y);
        }
    });
    sc.add_controller(dbl);
    sc.upcast()
}
