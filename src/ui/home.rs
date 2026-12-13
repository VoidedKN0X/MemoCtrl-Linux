// SPDX-License-Identifier: GPL-3.0-only
//! The tabs on the floating glass tab bar (AppRoot.kt): Memos, Tags, Explore (with a server) and
//! Search. Your profile picture at the top right of every tab opens You.

use std::rc::Rc;

use adw::prelude::*;

use crate::data::accounts;
use crate::i18n::t;
use crate::ui::window::Window;

/// "AL" from "Alex Lee", "A" from "Alex".
pub fn initials(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().filter(|p| !p.is_empty()).collect();
    let mut out: String = parts.iter().take(2).filter_map(|p| p.chars().next()).flat_map(|c| c.to_uppercase()).collect();
    if out.is_empty() {
        out = "M".into();
    }
    out
}

/// The profile picture: your initials on the accent tile.
pub fn profile_button(win: &Window) -> gtk::Button {
    let title = accounts::active().map(|s| s.account.title()).unwrap_or_default();
    let b = gtk::Button::builder().label(initials(&title)).css_classes(["circular", "suggested-action", "profile-button"]).tooltip_text(t("You")).valign(gtk::Align::Center).build();
    let w = win.clone();
    b.connect_clicked(move |_| w.push(&crate::ui::you::page(&w)));
    b
}

/// A tab's header: its big title, actions and the profile picture (TabTitle).
pub fn tab_header(win: &Window, title: &str, extra: Option<gtk::Widget>) -> adw::HeaderBar {
    let h = adw::HeaderBar::builder().show_title(false).build();
    let l = gtk::Label::builder().label(title).css_classes(["tab-title"]).build();
    h.pack_start(&l);
    h.pack_end(&profile_button(win));
    if let Some(e) = extra {
        h.pack_end(&e);
    }
    h
}

pub fn page(win: &Window) -> adw::NavigationPage {
    let stack = adw::ViewStack::new();
    let local = accounts::active().map(|s| s.account.is_local()).unwrap_or(false);
    let mut tabs: Vec<(&str, &str, &str)> = vec![("memos", t("Memos"), "view-grid-symbolic"), ("tags", t("Tags"), "memoctrl-tag-symbolic")];
    // Explore needs a server: a local-only account doesn't get the tab.
    if !local {
        tabs.push(("explore", t("Explore"), "memoctrl-public-symbolic"));
    }
    tabs.push(("search", t("Search"), "system-search-symbolic"));
    let mut headers = vec![];
    for (name, title, icon) in tabs {
        let (header, content): (adw::HeaderBar, gtk::Widget) = match name {
            "memos" => (tab_header(win, title, Some(crate::ui::memos::sync_button(win))), crate::ui::memos::timeline(win, None, true)),
            "tags" => (tab_header(win, title, None), crate::ui::tags::view(win)),
            "explore" => (tab_header(win, title, None), crate::ui::explore::view(win)),
            _ => (tab_header(win, title, None), crate::ui::search::view(win)),
        };
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&header);
        tv.set_content(Some(&content));
        stack.add_titled_with_icon(&tv, Some(name), title, icon);
        headers.push(header);
    }
    let switcher = adw::ViewSwitcher::builder().stack(&stack).policy(adw::ViewSwitcherPolicy::Narrow).build();
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bar.add_css_class("ctrl-tabbar");
    bar.set_halign(gtk::Align::Center);
    bar.set_valign(gtk::Align::End);
    bar.append(&switcher);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&stack));
    overlay.add_overlay(&bar);
    // Tablets and landscape: the tabs move to the header.
    let wide = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MinWidth, 700.0, adw::LengthUnit::Sp));
    wide.add_setter(&bar, "visible", Some(&false.to_value()));
    for h in &headers {
        let top = adw::ViewSwitcher::builder().stack(&stack).policy(adw::ViewSwitcherPolicy::Wide).visible(false).build();
        h.set_title_widget(Some(&top));
        h.set_show_title(true);
        wide.add_setter(&top, "visible", Some(&true.to_value()));
    }
    win.widget().add_breakpoint(wide);
    {
        let s = stack.clone();
        win.set_select_tab(Rc::new(move |name: &str| s.set_visible_child_name(name)));
    }
    // For checking screens on a device: MEMOCTRL_TAB=tags, MEMOCTRL_PAGE=you|settings|…
    if let Ok(tab) = std::env::var("MEMOCTRL_TAB") {
        stack.set_visible_child_name(&tab);
    }
    if let Ok(p) = std::env::var("MEMOCTRL_PAGE") {
        // Only once, not again when the tabs are rebuilt.
        unsafe { std::env::remove_var("MEMOCTRL_PAGE") };
        let w = win.clone();
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || crate::ui::you::open_named(&w, &p));
    }
    adw::NavigationPage::builder().title("MemoCtrl").tag("home").child(&overlay).build()
}
