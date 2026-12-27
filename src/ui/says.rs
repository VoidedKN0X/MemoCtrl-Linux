// SPDX-License-Identifier: GPL-3.0-only
//! Messages on the sheet that is open (the same file in every Ctrl app that has it: ~/ctrl-tools/linux-shared/says.rs).
//!
//! The window's own messages are on the page, behind an open sheet: an order that was refused said nothing, the sheet
//! only stayed open.

use adw::prelude::*;

/// Messages show on this sheet while it's open. Call it once the sheet has its child (after sheet::follow).
pub fn says(d: &adw::Dialog) {
    let Some(child) = d.child() else { return };
    d.set_child(None::<&gtk::Widget>);
    let over = adw::ToastOverlay::new();
    over.set_child(Some(&child));
    d.set_child(Some(&over));
    d.connect_closed(|d| d.add_css_class("gone"));
}

/// Shows the message that `make` makes: on the sheet on top, or on the `page` when no sheet is open.
pub fn say(win: &adw::ApplicationWindow, page: &adw::ToastOverlay, make: impl Fn() -> adw::Toast + 'static) {
    // (A question has no place for a message: then on what is under it.)
    let open: Vec<adw::Dialog> = win.dialogs().iter::<adw::Dialog>().flatten().collect();
    let sheet = open.into_iter().rev().filter(|d| !d.has_css_class("gone")).find_map(|d| Some((d.child().and_downcast::<adw::ToastOverlay>()?, d)));
    let Some((over, d)) = sheet else { return page.add_toast(make()) };
    over.add_toast(make());
    // The sheet closes at the same moment ("Added"): the message goes on, on what is under it.
    let (win, page, at) = (win.downgrade(), page.downgrade(), std::time::Instant::now());
    let make = std::cell::RefCell::new(Some(make));
    d.connect_closed(move |_| {
        if let (Some(win), Some(page), Some(make), true) = (win.upgrade(), page.upgrade(), make.take(), at.elapsed().as_millis() < 2000) {
            say(&win, &page, make);
        }
    });
}
