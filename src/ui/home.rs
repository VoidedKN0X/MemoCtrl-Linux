// SPDX-License-Identifier: GPL-3.0-only
//! The tabs on the floating tab bar (AppRoot.kt, CtrlBottomBar.kt): Memos, Tags, Explore (with a server) and
//! Search. Your profile picture at the top right of every tab opens You.

use std::rc::Rc;

use adw::prelude::*;

use crate::data::accounts;
use crate::i18n::t;
use crate::ui::window::Window;

/// Up to two initials of a name (initialsOf): "Alex Lee" -> "AL", "alex" -> "AL".
pub fn initials(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().filter(|p| !p.is_empty()).collect();
    let out: String = match parts.len() {
        0 => String::new(),
        1 => parts[0].chars().take(2).collect(),
        _ => parts.iter().take(2).filter_map(|p| p.chars().next()).collect(),
    };
    out.to_uppercase()
}

/// The profile picture (CtrlAvatar): your initials on a 44 rounded square with a thin edge, and a small
/// accent badge while the server is reachable (the last sync didn't fail). Opens You.
pub fn profile_button(win: &Window) -> gtk::Widget {
    let title = accounts::active().map(|s| s.account.title()).unwrap_or_default();
    let ini = initials(&title);
    let b = gtk::Button::builder().css_classes(["square-button", "profile-button"]).tooltip_text(t("You")).valign(gtk::Align::Center).build();
    if ini.is_empty() {
        b.set_icon_name("avatar-default-symbolic");
    } else {
        b.set_label(&ini);
    }
    // (Its text, the initial, is its name otherwise.)
    b.reset_relation(gtk::AccessibleRelation::LabelledBy);
    b.update_property(&[gtk::accessible::Property::Label(t("You"))]);
    let w = win.clone();
    b.connect_clicked(move |_| w.push(&crate::ui::you::page(&w)));
    let o = gtk::Overlay::new();
    o.set_valign(gtk::Align::Center);
    o.set_child(Some(&b));
    let badge = gtk::Box::builder().css_classes(["profile-badge"]).halign(gtk::Align::End).valign(gtk::Align::End).can_target(false).build();
    o.add_overlay(&badge);
    let update = move || {
        let on = accounts::active().map(|s| !s.account.is_local() && s.repo.status().error.is_none()).unwrap_or(false);
        badge.set_visible(on);
    };
    update();
    win.on(crate::events::Event::Sync, &o, update);
    o.upcast()
}

/// The top of a tab (TabTitle): the "MemoCtrl" wordmark with any actions and the profile picture at the
/// end, and the tab's name (24, semibold) under it.
pub fn tab_header(win: &Window, title: &str, extra: Option<gtk::Widget>) -> (adw::HeaderBar, gtk::Widget) {
    let h = adw::HeaderBar::builder().show_title(false).css_classes(["ctrl-topbar"]).build();
    h.pack_start(&gtk::Label::builder().label("MemoCtrl").css_classes(["wordmark"]).build());
    h.pack_end(&profile_button(win));
    if let Some(e) = extra {
        h.pack_end(&e);
    }
    let l = gtk::Label::builder().label(title).css_classes(["tab-title"]).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
    // (With the keyboard open on a phone on its side the search field stands at the top.)
    crate::ui::room::only_with(win.widget(), &l);
    (h, l.upcast())
}

/// The floating tab bar (CtrlBottomBar): a pill only as wide as its tabs, centred, in the see-through
/// bar tone with a thin edge and a soft shadow. The selected tab is a soft block of a deeper accent tone
/// with its icon and name; the others show just their icon. A light tick on change.
fn tab_bar(stack: &adw::ViewStack, tabs: &[(&'static str, &'static str, &'static str)]) -> gtk::Box {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    bar.add_css_class("ctrl-tabbar");
    if crate::ui::widgets::large_text() {
        bar.add_css_class("large");
    }
    bar.set_halign(gtk::Align::Center);
    bar.set_valign(gtk::Align::End);
    let mut parts: Vec<(&'static str, gtk::Button, gtk::Label)> = vec![];
    for (name, title, icon_name) in tabs {
        let img = gtk::Image::from_icon_name(icon_name);
        img.set_pixel_size(20);
        // Shrinks (ellipsized) when a long name in large text would make the bar wider than the screen.
        let label = gtk::Label::builder().label(*title).css_classes(["ctrl-tab-label"]).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let inner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        inner.set_halign(gtk::Align::Center);
        inner.append(&img);
        inner.append(&label);
        let b = gtk::Button::builder().child(&inner).css_classes(["ctrl-tab"]).tooltip_text(*title).build();
        b.update_property(&[gtk::accessible::Property::Label(title)]);
        let (st, n) = (stack.clone(), *name);
        b.connect_clicked(move |_| {
            if st.visible_child_name().as_deref() != Some(n) {
                crate::haptic(crate::haptic::TOUCH);
            } else if let Some(page) = st.visible_child() {
                // The tab you are on: back to the top of its list.
                to_top(&page);
            }
            st.set_visible_child_name(n);
        });
        bar.append(&b);
        parts.push((name, b, label));
    }
    let update = move |st: &adw::ViewStack| {
        let cur = st.visible_child_name();
        for (name, b, label) in &parts {
            let sel = cur.as_deref() == Some(*name);
            if sel {
                b.add_css_class("selected");
            } else {
                b.remove_css_class("selected");
            }
            label.set_visible(sel);
            b.set_has_tooltip(!sel);
        }
    };
    update(stack);
    stack.connect_visible_child_name_notify(update);
    bar
}

pub fn page(win: &Window) -> adw::NavigationPage {
    let stack = adw::ViewStack::new();
    stack.set_vhomogeneous(false);
    let local = accounts::active().map(|s| s.account.is_local()).unwrap_or(false);
    let mut tabs: Vec<(&str, &str, &str)> = vec![("memos", t("Memos"), "view-grid-symbolic"), ("tags", t("Tags"), "memoctrl-tag-symbolic")];
    // Explore needs a server: a local-only account doesn't get the tab.
    if !local {
        tabs.push(("explore", t("Explore"), "memoctrl-public-symbolic"));
    }
    tabs.push(("search", t("Search"), "system-search-symbolic"));
    let mut headers = vec![];
    for (name, title, icon) in tabs.iter().copied() {
        let ((header, heading), content): ((adw::HeaderBar, gtk::Widget), gtk::Widget) = match name {
            "memos" => (tab_header(win, title, Some(crate::ui::memos::sync_button(win))), crate::ui::memos::timeline(win, None, true)),
            "tags" => (tab_header(win, title, None), crate::ui::tags::view(win)),
            "explore" => (tab_header(win, title, None), crate::ui::explore::view(win)),
            _ => (tab_header(win, title, None), crate::ui::search::view(win)),
        };
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&header);
        tv.add_top_bar(&heading);
        tv.set_content(Some(&content));
        stack.add_titled_with_icon(&tv, Some(name), title, icon);
        headers.push(header);
    }
    let bar = tab_bar(&stack, &tabs);
    // The bar floats over the page with the memos blurred behind it (blurbar.rs).
    // What the bar blurs gets the page colour, so nothing sharp shows through the blur.
    stack.add_css_class("ctrl-blur-source");
    let bar = crate::ui::blurbar::BlurBar::new(&bar, &stack, 999.0, false);
    // The open tab's list scrolls under the bar: the bar follows it with the blur it has and blurs
    // again when it stops (blurbar v5 tracker), instead of a GPU round trip every frame.
    track_tab_list(&bar, &stack);
    bar.set_halign(gtk::Align::Center);
    bar.set_valign(gtk::Align::End);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&stack));
    overlay.add_overlay(&bar);
    crate::ui::room::bar(win.widget(), &bar);
    // MEMOCTRL_TEST_FRAMES=12 (test instances): after 12 s, scrolls the visible tab for 4 s and prints
    // the frame times (with or without blur: CTRL_BLUR=0).
    #[cfg(feature = "testhooks")]
    if crate::test_mode() {
        crate::ui::frametest::schedule(&stack, "MEMOCTRL_TEST_FRAMES");
    }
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
    if let Ok(tab) = crate::hook!("MEMOCTRL_TAB") {
        stack.set_visible_child_name(&tab);
    }
    if let Ok(p) = crate::hook!("MEMOCTRL_PAGE") {
        // Only once, not again when the tabs are rebuilt.
        #[cfg(feature = "testhooks")]
        unsafe { std::env::remove_var("MEMOCTRL_PAGE") };
        let w = win.clone();
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || crate::ui::you::open_named(&w, &p));
    }
    // MEMOCTRL_TEST_SOAK=<secs> (test builds): every few seconds the next tab or screen, for long runs.
    #[cfg(feature = "testhooks")]
    if crate::test_mode() {
        use crate::ui::soak::Step;
        let mut steps: Vec<Step> = vec![];
        for tab in ["memos", "tags", "explore", "search"] {
            let w = win.clone();
            steps.push((tab, Rc::new(move || w.select_tab(tab))));
        }
        // (The calendar last: after a reader of the screen has been there, GTK ends the app when it closes.)
        for p in ["settings", "editor", "accounts", "archive", "attachments", "views", "places", "you", "add", "memo:0", "memo:1", "memo:2", "edit:2", "newest-tag", "shared", "a-view", "view-form", "tag-actions", "tag-name", "calendar"] {
            let w = win.clone();
            steps.push((p, Rc::new(move || {
                w.select_tab("memos");
                if !crate::data::lock::is_locked() {
                    // (Else the page for another account uses the app "without a server" by itself, and all pages after it are empty.)
                    #[cfg(feature = "testhooks")]
                    unsafe { std::env::remove_var("MEMOCTRL_TEST_SIGNIN") };
                    if p == "you" {
                        w.push(&crate::ui::you::page(&w));
                    } else {
                        crate::ui::you::open_named(&w, p);
                    }
                }
            })));
        }
        crate::ui::soak::start(win.widget(), "MEMOCTRL_TEST_SOAK", "MEMOCTRL_TEST_FONT", steps);
    }
    adw::NavigationPage::builder().title("MemoCtrl").tag("home").child(&overlay).build()
}

/// The bar's blur follows the list of the open tab while it scrolls (blurbar v5 tracker).
fn track_tab_list(bar: &crate::ui::blurbar::BlurBar, stack: &adw::ViewStack) {
    let st = stack.downgrade();
    let cache: std::cell::RefCell<Option<(String, gtk::glib::WeakRef<gtk::ScrolledWindow>)>> = Default::default();
    bar.set_tracker(move || {
        let st = st.upgrade()?;
        let name = st.visible_child_name()?.to_string();
        let known = cache.borrow().as_ref().filter(|(n, _)| *n == name).and_then(|(_, w)| w.upgrade()).filter(|sw| sw.is_mapped());
        let sw = match known {
            Some(sw) => sw,
            None => {
                let sw = vertical_scroller(&st.visible_child()?)?;
                cache.replace(Some((name.clone(), sw.downgrade())));
                sw
            }
        };
        let key = name.bytes().fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64));
        Some((0.0, -sw.vadjustment().value(), key))
    });
}

/// The first list on screen that scrolls up and down in `w`.
fn vertical_scroller(w: &gtk::Widget) -> Option<gtk::ScrolledWindow> {
    if let Some(sw) = w.downcast_ref::<gtk::ScrolledWindow>() {
        if sw.is_mapped() && sw.vscrollbar_policy() != gtk::PolicyType::Never {
            return Some(sw.clone());
        }
    }
    let mut c = w.first_child();
    while let Some(ch) = c {
        if ch.is_mapped() {
            if let Some(sw) = vertical_scroller(&ch) {
                return Some(sw);
            }
        }
        c = ch.next_sibling();
    }
    None
}

/// Scrolls the tab's main list back to its top (a tap on the tab that is already open): the first
/// scrolled list on screen under `page` that isn't at its top. Animated over a quarter of a second;
/// at once when animations are off or the way is long. At the top already: nothing happens.
fn to_top(page: &gtk::Widget) {
    let mut queue = std::collections::VecDeque::from([page.clone()]);
    while let Some(w) = queue.pop_front() {
        if !w.is_mapped() {
            continue;
        }
        if let Some(sc) = w.downcast_ref::<gtk::ScrolledWindow>() {
            let adj = sc.vadjustment();
            let from = adj.value();
            if from > adj.lower() {
                let animate = gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations()) && from - adj.lower() < 20.0 * adj.page_size().max(1.0);
                if animate {
                    let (a2, to) = (adj.clone(), adj.lower());
                    let target = adw::CallbackAnimationTarget::new(move |v| a2.set_value(v));
                    adw::TimedAnimation::builder().widget(sc).value_from(from).value_to(to).duration(250).easing(adw::Easing::EaseOutCubic).target(&target).build().play();
                } else {
                    adj.set_value(adj.lower());
                }
                return;
            }
        }
        let mut c = w.first_child();
        while let Some(x) = c {
            c = x.next_sibling();
            queue.push_back(x);
        }
    }
}
