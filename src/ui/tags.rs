// SPDX-License-Identifier: GPL-3.0-only
use crate::ui::window::Window;
pub fn view(_win: &Window) -> gtk::Widget { use gtk::prelude::*; gtk::Box::new(gtk::Orientation::Vertical, 0).upcast() }
