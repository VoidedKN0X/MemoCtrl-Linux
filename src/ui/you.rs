// SPDX-License-Identifier: GPL-3.0-only
use crate::ui::window::Window;
pub fn page(_win: &Window) -> adw::NavigationPage { adw::NavigationPage::builder().title("x").build() }
pub fn open_named(_w: &Window, _n: &str) {}
