// SPDX-License-Identifier: GPL-3.0-only
//! The Ctrl building blocks (Ctrl.kt, Ui.kt): grouped rows, switches, choices, cards, chips,
//! dialogs and bottom sheets, on libadwaita.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::i18n::t;

pub fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::builder().label(text).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(0.0).build();
    for c in classes {
        l.add_css_class(c);
    }
    l
}

pub fn vbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

pub fn hbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, spacing)
}

/// A page's scrolling column, clamped to a readable width, with room for the tab bar.
pub fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let clamp = adw::Clamp::builder().maximum_size(640).child(child).build();
    let sc = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&clamp).build();
    whole(&sc);
    sc
}

/// What scrolls gets the height it wants. (GTK gives it the least it can do with, and a picture can do with
/// none: on a page longer than the screen pictures had no height at all.)
pub fn whole(sc: &gtk::ScrolledWindow) {
    if let Some(v) = sc.child().and_downcast::<gtk::Viewport>() {
        v.set_vscroll_policy(gtk::ScrollablePolicy::Natural);
    }
}

pub fn column() -> gtk::Box {
    let b = vbox(12);
    // Android's 20 gutter on both sides.
    b.set_margin_start(20);
    b.set_margin_end(20);
    b.set_margin_top(8);
    b.set_margin_bottom(24);
    b
}

pub fn clear(b: &gtk::Box) {
    // The focus of what goes would move to the first button of the page, and the page would scroll there.
    if let Some(root) = b.root().filter(|r| r.focus().is_some_and(|w| w.is_ancestor(b))) {
        root.set_focus(None::<&gtk::Widget>);
    }
    while let Some(c) = b.first_child() {
        b.remove(&c);
        crate::ui::release::removed(&c);
    }
}

pub fn group(title: Option<&str>, footer: Option<&str>) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::new();
    if let Some(t) = title {
        // CtrlLabel: the system monospace font, small, in the muted tone (MemoCtrl keeps its case).
        g.set_title(&glib::markup_escape_text(t));
        wrap_title(g.upcast_ref());
    }
    g.add_css_class("ctrl-group");
    if let Some(f) = footer {
        let l = label(f, &["dim-label", "caption"]);
        l.set_margin_top(8);
        l.set_margin_start(6);
        l.set_margin_end(6);
        g.add(&l);
    }
    g
}

/// A long heading goes over two lines (GTK's own cuts it off with "…").
fn wrap_title(w: &gtk::Widget) {
    let mut c = w.first_child();
    while let Some(ch) = c {
        match ch.downcast_ref::<gtk::Label>() {
            Some(l) if l.has_css_class("heading") => {
                l.set_ellipsize(gtk::pango::EllipsizeMode::None);
                l.set_wrap(true);
                l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            }
            Some(_) => {}
            None => wrap_title(&ch),
        }
        c = ch.next_sibling();
    }
}

/// A row's icon in its small rounded tile (GroupRow: 36dp, 12dp corners, the raised tone).
pub fn row_tile(name: &str) -> gtk::Image {
    let i = gtk::Image::from_icon_name(name);
    i.add_css_class("row-tile");
    i.set_valign(gtk::Align::Center);
    i
}

fn row_icon(row: &adw::ActionRow, name: Option<&str>, class: Option<&str>) {
    if let Some(n) = name {
        let i = row_tile(n);
        if let Some(c) = class {
            i.add_css_class(c);
        }
        row.add_prefix(&i);
    }
}

/// A row: title, subtitle, optional icon; [on] makes it tappable (with a chevron when [chevron]).
pub fn row(title: &str, subtitle: Option<&str>, icon_name: Option<&str>) -> adw::ActionRow {
    let r = adw::ActionRow::builder().title(glib::markup_escape_text(title)).use_markup(true).build();
    r.set_title_lines(0);
    if let Some(s) = subtitle.filter(|s| !s.is_empty()) {
        r.set_subtitle(&glib::markup_escape_text(s));
        r.set_subtitle_lines(0);
    }
    row_icon(&r, icon_name, None);
    r
}

pub fn row_tinted(title: &str, subtitle: Option<&str>, icon_name: &str, class: &str) -> adw::ActionRow {
    let r = row(title, subtitle, None);
    row_icon(&r, Some(icon_name), Some(class));
    r
}

pub fn nav_row(title: &str, subtitle: Option<&str>, icon_name: Option<&str>, on: impl Fn() + 'static) -> adw::ActionRow {
    let r = row(title, subtitle, icon_name);
    r.set_activatable(true);
    r.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    r.connect_activated(move |_| on());
    r
}

pub fn action_row(title: &str, subtitle: Option<&str>, icon_name: Option<&str>, on: impl Fn() + 'static) -> adw::ActionRow {
    let r = row(title, subtitle, icon_name);
    r.set_activatable(true);
    r.connect_activated(move |_| on());
    r
}

pub fn danger_row(title: &str, subtitle: Option<&str>, icon_name: &str, on: impl Fn() + 'static) -> adw::ActionRow {
    let r = row_tinted(title, subtitle, icon_name, "error");
    r.add_css_class("error");
    r.set_activatable(true);
    r.connect_activated(move |_| on());
    r
}

/// A switch row that only calls [on] when the user flips it (not when set from code).
pub fn switch_row(title: &str, subtitle: Option<&str>, icon_name: Option<&str>, active: bool, on: impl Fn(bool) + 'static) -> adw::SwitchRow {
    let r = adw::SwitchRow::builder().title(glib::markup_escape_text(title)).active(active).build();
    r.set_title_lines(0);
    if let Some(s) = subtitle.filter(|s| !s.is_empty()) {
        r.set_subtitle(&glib::markup_escape_text(s));
        r.set_subtitle_lines(0);
    }
    if let Some(n) = icon_name {
        r.add_prefix(&row_tile(n));
    }
    r.connect_active_notify(move |r| {
        if r.widget_name() != "quiet" {
            // A light tick when flipped, like the system switches (islandToggle).
            crate::haptic(if r.is_active() { crate::haptic::ON } else { crate::haptic::OFF });
            on(r.is_active());
        }
    });
    r
}

/// A choice from a list (GroupChoice): shows the current one, picks from a popover list.
pub fn choice_row<T: Clone + PartialEq + 'static>(title: &str, options: Vec<(T, String)>, selected: Option<T>, icon_name: Option<&str>, on: impl Fn(T) + 'static) -> adw::ComboRow {
    let names: Vec<&str> = options.iter().map(|(_, n)| n.as_str()).collect();
    let model = gtk::StringList::new(&names);
    // Plain text: a combo row doesn't read its title as markup, so an escaped "l'éditeur" showed "&apos;".
    let r = adw::ComboRow::builder().title(title).use_markup(false).model(&model).build();
    r.set_title_lines(0);
    if let Some(n) = icon_name {
        r.add_prefix(&row_tile(n));
    }
    let idx = selected.and_then(|s| options.iter().position(|(v, _)| *v == s)).unwrap_or(gtk::INVALID_LIST_POSITION as usize);
    r.set_selected(idx as u32);
    // The chosen value under the title, whole (Android's GroupChoice: GroupRow(title, current)), instead
    // of cut short beside it: the row's own value label hidden, the subtitle kept up to date here.
    r.set_use_subtitle(true);
    if let Some((_, n)) = options.get(idx) {
        r.set_subtitle(n);
    }
    r.connect_selected_notify(move |r| {
        if let Some((v, n)) = options.get(r.selected() as usize) {
            r.set_subtitle(n);
            on(v.clone());
        }
    });
    r
}

/// A sub screen's top bar (CtrlBackBar): a 44 square back button with a thin edge, then the title in
/// 24 on the left, and actions on the right (pack_end).
#[derive(Clone)]
pub struct BackBar {
    pub hb: adw::HeaderBar,
    #[allow(dead_code)]
    pub back: gtk::Button,
    title: gtk::Label,
}

impl BackBar {
    /// [on_back]: None goes back a page (navigation.pop).
    pub fn new(title: &str, on_back: Option<Box<dyn Fn()>>) -> BackBar {
        Self::with_icon(title, "go-previous-symbolic", t("Back"), on_back)
    }

    pub fn with_icon(title: &str, icon_name: &str, tooltip: &str, on_back: Option<Box<dyn Fn()>>) -> BackBar {
        let hb = adw::HeaderBar::builder().show_back_button(false).show_start_title_buttons(false).show_end_title_buttons(false).css_classes(["ctrl-backbar"]).build();
        hb.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        let back = gtk::Button::builder().icon_name(icon_name).tooltip_text(tooltip).css_classes(["square-button"]).valign(gtk::Align::Center).build();
        match on_back {
            Some(f) => {
                back.connect_clicked(move |_| f());
            }
            None => back.set_action_name(Some("navigation.pop")),
        }
        hb.pack_start(&back);
        // (Two lines when it doesn't fit on one, in large text.)
        let tl = gtk::Label::builder().xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).natural_wrap_mode(gtk::NaturalWrapMode::None).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).valign(gtk::Align::Center).css_classes(["back-title"]).build();
        // (Beside the buttons at the other end, not under them.)
        hb.pack_start(&super::title_slot::Slot::around(&tl));
        title_fits(&hb, &tl);
        let me = BackBar { hb, back, title: tl };
        me.set_title(title);
        me
    }

    fn set_title(&self, text: &str) {
        self.title.set_label(text);
        self.title.set_visible(!text.is_empty());
    }

}

pub fn flat(text: &str, on: impl Fn(&gtk::Button) + 'static) -> gtk::Button {
    let b = gtk::Button::builder().label(text).css_classes(["flat"]).build();
    b.connect_clicked(on);
    b
}

/// A box of buttons that wraps to the next line.
pub fn flow() -> gtk::FlowBox {
    gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).column_spacing(8).row_spacing(8).homogeneous(false).max_children_per_line(4).build()
}

pub fn empty(icon_name: &str, title: &str, body: &str) -> adw::StatusPage {
    adw::StatusPage::builder().icon_name(icon_name).title(title).description(glib::markup_escape_text(body)).vexpand(true).build()
}

/// The buttons of a dialog that checks something first. An AlertDialog closes the moment one of its own
/// responses is tapped, and a closed dialog is soon freed (release.rs): after a slow check it came back
/// with buttons that did nothing. These keep it open. Returns the button that goes on.
pub fn staying_buttons(d: &adw::AlertDialog, body: &gtk::Box, action: &str) -> gtk::Button {
    let ok = gtk::Button::builder().label(action).css_classes(["suggested-action"]).build();
    let cancel = gtk::Button::with_label(t("Cancel"));
    let weak = d.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(d) = weak.upgrade() {
            d.close();
        }
    });
    let b = vbox(10);
    b.set_margin_top(8);
    b.append(&ok);
    b.append(&cancel);
    body.append(&b);
    ok
}

/// The buttons of a question show their whole text, on two lines when it's long in large text.
pub fn whole_buttons(w: &gtk::Widget) {
    if let Some(l) = w.downcast_ref::<gtk::Button>().and_then(|b| b.child()).and_downcast::<gtk::Label>() {
        l.set_ellipsize(gtk::pango::EllipsizeMode::None);
        l.set_wrap(true);
        l.set_justify(gtk::Justification::Center);
        // (The dialog counts with one line: the room for a second one is asked for when its width is known.)
        l.add_tick_callback(|l, _| {
            if l.width() == 0 {
                return gtk::glib::ControlFlow::Continue;
            }
            l.set_height_request(-1); // (what was asked for a longer text)
            l.set_height_request(l.measure(gtk::Orientation::Vertical, l.width()).1);
            gtk::glib::ControlFlow::Break
        });
        return;
    }
    let mut c = w.first_child();
    while let Some(ch) = c {
        whole_buttons(&ch);
        c = ch.next_sibling();
    }
}

/// A confirmation dialog (ConfirmDialog in Ui.kt).
pub fn confirm(parent: &impl IsA<gtk::Widget>, title: &str, body: &str, confirm_label: &str, danger: bool, on: impl Fn() + 'static) {
    let d = adw::AlertDialog::new(Some(title), Some(body));
    d.connect_map(|d| whole_buttons(d.upcast_ref()));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", confirm_label)]);
    d.set_response_appearance("ok", if danger { adw::ResponseAppearance::Destructive } else { adw::ResponseAppearance::Suggested });
    d.set_default_response(Some("cancel"));
    d.connect_response(None, move |_, r| {
        if r == "ok" {
            on();
        }
    });
    d.present(Some(parent));
    auto_respond(&d);
}

/// A bottom sheet on the phone (CtrlSheet): a dialog with a title and scrolling content.
pub fn sheet(parent: &impl IsA<gtk::Widget>, title: &str, content: &impl IsA<gtk::Widget>) -> adw::Dialog {
    let tv = adw::ToolbarView::new();
    let hb = adw::HeaderBar::new();
    hb.set_title_widget(Some(&adw::WindowTitle::new(title, "")));
    tv.add_top_bar(&hb);
    let s = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).child(content).build();
    tv.set_content(Some(&s));
    let d = adw::Dialog::builder().child(&tv).content_width(480).build();
    super::sheet::follow(&d, 480);
    crate::ui::says::says(&d);
    d.present(Some(parent));
    d
}

/// A multi-line text field with a title and a note below (the view filter).
pub fn text_area(text: &str, mono: bool, min_lines: i32) -> (gtk::Frame, gtk::TextView) {
    let tv = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).top_margin(10).bottom_margin(10).left_margin(12).right_margin(12).accepts_tab(false).build();
    tv.buffer().set_text(text);
    if mono {
        tv.add_css_class("mono");
    }
    tv.set_input_hints(gtk::InputHints::NO_SPELLCHECK | gtk::InputHints::LOWERCASE);
    tv.set_size_request(-1, min_lines * 22 + 20);
    let fr = gtk::Frame::builder().child(&tv).css_classes(["card"]).build();
    follows_width(&tv);
    crate::ui::widgets::follows_cursor(&tv);
    (fr, tv)
}

pub fn text_of(tv: &gtk::TextView) -> String {
    let b = tv.buffer();
    b.text(&b.start_iter(), &b.end_iter(), false).to_string()
}

/// Opens a link in the browser (doesn't count as leaving for the app lock).
pub fn open_uri(parent: &impl IsA<gtk::Window>, uri: &str) {
    crate::data::lock::expect_return();
    gtk::UriLauncher::new(uri).launch(Some(parent), gtk::gio::Cancellable::NONE, |_| {});
}

pub fn copy(text: &str) {
    if let Some(d) = gtk::gdk::Display::default() {
        d.clipboard().set_text(text);
    }
}

/// For checking flows on a device: MEMOCTRL_AUTO=ok answers the next dialog with "ok" after 3 seconds.
pub fn auto_respond(d: &adw::AlertDialog) {
    if crate::hook!("MEMOCTRL_AUTO").as_deref() != Ok("ok") {
        return;
    }
    #[cfg(feature = "testhooks")]
    unsafe { std::env::remove_var("MEMOCTRL_AUTO") };
    let d = d.clone();
    glib::timeout_add_local_once(std::time::Duration::from_secs(3), move || {
        d.emit_by_name::<()>("response", &[&"ok"]);
        d.close();
    });
}

/// A page as tall as it likes, where there may be less height than that: it scrolls then. (By itself it would make the window
/// higher than the screen, also while another page of the stack is shown.)
pub fn low(page: &adw::StatusPage) -> gtk::ScrolledWindow {
    // (Its own scrolled window would shrink to a strip in this one.)
    if let Some(own) = page.first_child().and_downcast::<gtk::ScrolledWindow>() {
        own.set_vscrollbar_policy(gtk::PolicyType::Never);
    }
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(page).build()
}

// ---------- MemoCtrl additions ----------

/// A big message in the middle of a page (MessageView in Loaders.kt), with an optional button.
pub fn message_view(icon_name: &str, title: &str, body: &str, action: Option<(&str, Box<dyn Fn()>)>) -> adw::StatusPage {
    let p = empty(icon_name, title, body);
    if let Some((l, on)) = action {
        let b = gtk::Button::builder().label(l).css_classes(["pill", "suggested-action"]).halign(gtk::Align::Center).build();
        b.connect_clicked(move |_| on());
        p.set_child(Some(&b));
    }
    p
}

/// "Couldn't load this" with the reason and Retry (ErrorView).
pub fn error_view(message: &str, retry: impl Fn() + 'static) -> adw::StatusPage {
    message_view("dialog-warning-symbolic", t("Couldn't load this"), message, Some((t("Retry"), Box::new(retry))))
}

pub fn loading_view() -> gtk::Widget {
    let b = vbox(0);
    b.set_vexpand(true);
    b.set_valign(gtk::Align::Center);
    let s = adw::Spinner::new();
    s.set_size_request(32, 32);
    b.append(&s);
    b.upcast()
}

/// One action of a bottom sheet (SheetAction).
pub struct SheetAction {
    pub label: String,
    pub icon: &'static str,
    pub destructive: bool,
    pub on: Box<dyn Fn()>,
}

impl SheetAction {
    pub fn new(label: &str, icon: &'static str, on: impl Fn() + 'static) -> Self {
        SheetAction { label: label.into(), icon, destructive: false, on: Box::new(on) }
    }
    pub fn danger(label: &str, icon: &'static str, on: impl Fn() + 'static) -> Self {
        SheetAction { label: label.into(), icon, destructive: true, on: Box::new(on) }
    }
}

/// A bottom sheet with a title, a subtitle and a list of actions (ActionSheet).
pub fn action_sheet(parent: &impl IsA<gtk::Widget>, title: &str, subtitle: Option<&str>, actions: Vec<SheetAction>) -> adw::Dialog {
    let col = vbox(0);
    col.set_margin_bottom(12);
    let head = vbox(2);
    head.set_margin_start(20);
    head.set_margin_end(20);
    head.set_margin_top(4);
    head.set_margin_bottom(8);
    let tl = label(title, &["heading"]);
    tl.set_lines(2);
    tl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    head.append(&tl);
    if let Some(s) = subtitle {
        head.append(&label(s, &["dim-label", "caption"]));
    }
    col.append(&head);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).margin_start(12).margin_end(12).build();
    col.append(&list);
    let d = adw::Dialog::builder().content_width(sheet_width(parent, 480)).build();
    let tv = adw::ToolbarView::new();
    let hb = adw::HeaderBar::builder().show_title(false).build();
    tv.add_top_bar(&hb);
    tv.set_content(Some(&col));
    d.set_child(Some(&tv));
    for a in actions {
        let r = adw::ActionRow::builder().title(glib::markup_escape_text(&a.label)).activatable(true).build();
        let i = gtk::Image::from_icon_name(a.icon);
        if a.destructive {
            r.add_css_class("error");
            i.add_css_class("error");
        }
        r.add_prefix(&i);
        let (d2, on) = (d.clone(), a.on);
        r.connect_activated(move |_| {
            d2.close();
            on();
        });
        list.append(&r);
    }
    crate::ui::panel::scrolls(&d, parent);
    d.present(Some(parent));
    d
}

/// How wide a sheet asks to be: [most], or the window where that's narrower. (Its height is measured at this width: at 480
/// on a phone the text took fewer lines than on the page, and the buttons stood on the edge of the screen.)
pub fn sheet_width(parent: &impl IsA<gtk::Widget>, most: i32) -> i32 {
    match parent.as_ref().root().map_or(0, |r| r.width()) {
        w if w > 0 => w.min(most),
        _ => most,
    }
}

/// Picks one of [options] in a bottom sheet (ChoiceSheet); the current one has a check mark.
pub fn choice_sheet<T: Clone + PartialEq + 'static>(parent: &impl IsA<gtk::Widget>, title: &str, options: Vec<(T, String)>, selected: Option<T>, on: impl Fn(T) + 'static) -> adw::Dialog {
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).margin_start(12).margin_end(12).margin_bottom(16).build();
    let d = adw::Dialog::builder().content_width(sheet_width(parent, 480)).title(title).build();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    let sc = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).max_content_height(560).child(&list).build();
    tv.set_content(Some(&sc));
    d.set_child(Some(&tv));
    let on = Rc::new(on);
    for (v, name) in options {
        let r = adw::ActionRow::builder().title(glib::markup_escape_text(&name)).activatable(true).build();
        r.set_title_lines(0);
        if selected.as_ref() == Some(&v) {
            r.add_suffix(&gtk::Image::from_icon_name("object-select-symbolic"));
        }
        let (d2, on) = (d.clone(), on.clone());
        r.connect_activated(move |_| {
            d2.close();
            on(v.clone());
        });
        list.append(&r);
    }
    d.present(Some(parent));
    d
}

/// A dialog with one text field (TextInputDialog).
pub fn text_input_dialog(parent: &impl IsA<gtk::Widget>, title: &str, field: &str, confirm_label: &str, initial: &str, on: impl Fn(String) + 'static) {
    let e = adw::EntryRow::builder().title(field).text(initial).activates_default(true).build();
    crate::ui::hint::fits(&e);
    let lb = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    lb.append(&e);
    let d = adw::AlertDialog::new(Some(title), None);
    d.set_extra_child(Some(&lb));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", confirm_label)]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    d.set_close_response("cancel");
    d.connect_response(None, move |_, r| {
        if r == "ok" {
            on(e.text().to_string());
        }
    });
    d.present(Some(parent));
    lb.grab_focus();
}

/// A simple message with a Close button.
pub fn info_dialog(parent: &impl IsA<gtk::Widget>, title: &str, body: &str) -> adw::AlertDialog {
    let d = adw::AlertDialog::new(Some(title), Some(body));
    d.add_response("close", t("Close"));
    d.set_default_response(Some("close"));
    d.present(Some(parent));
    d
}

/// A small mono label above a group of things (CtrlLabel), in its own case as on Android.
pub fn ctrl_label(text: &str) -> gtk::Label {
    let l = gtk::Label::builder().label(text).xalign(0.0).css_classes(["ctrl-label"]).build();
    l.set_wrap(true);
    l
}

pub fn icon(name: &str, size: i32, classes: &[&str]) -> gtk::Image {
    let i = gtk::Image::from_icon_name(name);
    i.set_pixel_size(size);
    for c in classes {
        i.add_css_class(c);
    }
    i
}

/// A row that also does something on a long press (or right click).
pub fn on_long_press(w: &impl IsA<gtk::Widget>, f: impl Fn() + 'static) {
    let f = Rc::new(f);
    let lp = gtk::GestureLongPress::new();
    let f2 = f.clone();
    lp.connect_pressed(move |g, _, _| {
        crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
        g.set_state(gtk::EventSequenceState::Claimed);
        f2();
    });
    w.add_controller(lp);
    let rc = gtk::GestureClick::builder().button(3).build();
    rc.connect_pressed(move |g, _, _, _| {
        g.set_state(gtk::EventSequenceState::Claimed);
        f();
    });
    w.add_controller(rc);
}

/// Very large text (over 1.35 times).
pub fn large_text() -> bool {
    gtk::Settings::default().map_or(98304, |s| s.gtk_xft_dpi()) > 98304 * 27 / 20
}

/// A text view knows how tall its text is only once it has its width, and what it stands in doesn't ask again: after the
/// screen was turned, the last lines of a text were gone or had a gap below them. So it asks when its width changes.
pub fn follows_width(view: &gtk::TextView) {
    use gtk::prelude::*;
    let Some(a) = view.hadjustment() else { return };
    let (width, view) = (std::cell::Cell::new(0.0), view.downgrade());
    a.connect_page_size_notify(move |a| {
        let before = width.replace(a.page_size());
        if let (Some(v), true) = (view.upgrade(), before > 0.0 && before != a.page_size()) {
            // (After this layout.)
            v.add_tick_callback(|v, _| {
                v.queue_resize();
                gtk::glib::ControlFlow::Break
            });
        }
    });
}

/// A text view without a scroller of its own only knows its own lines: while you type past the edge, its page stays where it
/// is and you no longer see what you write. So after each change you make, the page follows the line with the cursor, if that
/// is out of sight or under the floating tab bar.
pub fn follows_cursor(view: &gtk::TextView) {
    use gtk::prelude::*;
    let (view, asked) = (view.downgrade(), std::rc::Rc::new(std::cell::Cell::new(false)));
    let Some(buffer) = view.upgrade().map(|v| v.buffer()) else { return };
    // (Typing, Enter, deleting and pasting; not a text the app puts in.)
    buffer.connect_end_user_action(move |_| {
        let Some(v) = view.upgrade().filter(|v| v.has_focus() && !asked.replace(true)) else { return };
        // The text, and with it the page, gets its new height in the frames after this.
        let (asked, height, frames) = (asked.clone(), std::cell::Cell::new(-1.0), std::cell::Cell::new(0));
        v.add_tick_callback(move |v, _| {
            frames.set(frames.get() + 1);
            let page = v.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>();
            let upper = page.as_ref().map_or(0.0, |p| p.vadjustment().upper());
            if frames.get() < 3 || (height.replace(upper) != upper && frames.get() < 12) {
                return gtk::glib::ControlFlow::Continue;
            }
            asked.set(false);
            if let Some(page) = page {
                line_in_sight(v, &page);
            }
            gtk::glib::ControlFlow::Break
        });
    });
}

fn line_in_sight(v: &gtk::TextView, page: &gtk::ScrolledWindow) {
    use gtk::prelude::*;
    let line = v.cursor_locations(None).0;
    let (x, y) = v.buffer_to_window_coords(gtk::TextWindowType::Widget, line.x(), line.y());
    let at = |w: &gtk::Widget, x: i32, y: i32| v.compute_point(w, &gtk::graphene::Point::new(x as f32, y as f32));
    let Some(top) = at(page.upcast_ref(), x, y).map(|p| f64::from(p.y())) else { return };
    let (a, bottom) = (page.vadjustment(), top + f64::from(line.height()));
    let room = a.page_size();
    // The tab bar lies over the middle of the end of the page.
    let covered = || {
        let root = v.root()?.upcast::<gtk::Widget>();
        let p = at(&root, v.width() / 2, y + line.height() / 2)?;
        let on = root.pick(f64::from(p.x()), f64::from(p.y()), gtk::PickFlags::INSENSITIVE)?;
        Some(on != *v.upcast_ref::<gtk::Widget>() && !on.is_ancestor(v) && !v.is_ancestor(&on))
    };
    let by = if top < 0.0 {
        top - 8.0
    } else if bottom > room {
        bottom + 8.0 - room
    } else if top > room / 2.0 && covered().unwrap_or(false) {
        (bottom + 96.0 - room).clamp(0.0, top)
    } else {
        return;
    };
    a.set_value(a.value() + by);
}

/// The text of a menu's entry at large text: on two lines rather than wider than the window (such a menu loses its beginning or
/// doesn't open at all), and a word that is too long alone in smaller letters.
pub fn menu_text(l: &gtk::Label) {
    use gtk::prelude::*;
    let large = gtk::Settings::default().map_or(98304, |s| s.gtk_xft_dpi()).max(98304) as f64 / 98304.0;
    if large < 1.1 {
        return;
    }
    let room = (28.0 / large) as i32;
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::Word);
    l.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
    l.set_max_width_chars(room);
    let longest = l.text().split_whitespace().map(|w| w.chars().count() as i32).max().unwrap_or(0);
    if longest > room {
        // (An address or a name without spaces still breaks.)
        l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        let small = gtk::pango::AttrList::new();
        small.insert(gtk::pango::AttrFloat::new_scale(f64::max(room as f64 / longest as f64, 0.55)));
        l.set_attributes(Some(&small));
    }
}

/// A title that needs more than two lines beside the bar's buttons gets a little smaller, or more lines.
fn title_fits(hb: &adw::HeaderBar, title: &gtk::Label) {
    let fit = {
        let hb = hb.downgrade();
        move |l: &gtk::Label, width: i32| {
            let Some(hb) = hb.upgrade() else { return };
            let least = |w: &gtk::Widget| w.measure(gtk::Orientation::Horizontal, -1).0;
            let room = width - (least(hb.upcast_ref()) - least(l.upcast_ref())) - 2;
            let smaller = |scale: f64| {
                let a = gtk::pango::AttrList::new();
                if scale < 1.0 {
                    a.insert(gtk::pango::AttrFloat::new_scale(scale));
                }
                a
            };
            let two_lines = |scale: f64, mode: gtk::pango::WrapMode| {
                let p = l.create_pango_layout(Some(l.text().as_str()));
                p.set_attributes(Some(&smaller(scale)));
                p.set_wrap(mode);
                p.set_width(room * gtk::pango::SCALE);
                p.line_count() <= 2 && p.pixel_size().0 <= room
            };
            // (With its words whole if that's possible.)
            let sizes = [1.0, 0.9, 0.8, 0.72];
            let fits = [gtk::pango::WrapMode::Word, gtk::pango::WrapMode::WordChar].into_iter().find_map(|mode| sizes.into_iter().find(|s| two_lines(*s, mode)));
            l.set_attributes(Some(&smaller(fits.unwrap_or(0.8))));
            l.set_lines(if fits.is_some() { 2 } else { 6 });
        }
    };
    let fit = std::rc::Rc::new(fit);
    let f = fit.clone();
    title.connect_label_notify(move |l| {
        if let Some(width) = l.root().map(|r| r.width()).filter(|w| *w > 0) {
            f(l, width);
        }
    });
    super::fit::when_sized(title, move |l, width| fit(l, width));
}

/// Smaller letters when the widest word of `l` is wider than `room`.
pub fn word_fits(l: &gtk::Label, room: i32) {
    l.set_attributes(None);
    l.set_wrap_mode(gtk::pango::WrapMode::Word);
    // (A text that may end in "…" asks for the room of that only.)
    let end = l.ellipsize();
    l.set_ellipsize(gtk::pango::EllipsizeMode::None);
    let mut scale = 1.0;
    for _ in 0..3 {
        let word = l.measure(gtk::Orientation::Horizontal, -1).0;
        if word <= room || room <= 0 {
            break;
        }
        scale = f64::max(scale * room as f64 / word as f64 * 0.98, 0.55);
        let small = gtk::pango::AttrList::new();
        small.insert(gtk::pango::AttrFloat::new_scale(scale));
        l.set_attributes(Some(&small));
    }
    l.set_ellipsize(end);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
}
