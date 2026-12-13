// SPDX-License-Identifier: GPL-3.0-only
use crate::ui::window::Window;
pub enum Start { New(Option<String>), Edit(String), Share(String, Vec<std::path::PathBuf>) }
pub fn open(_win: &Window, _s: Start) {}
