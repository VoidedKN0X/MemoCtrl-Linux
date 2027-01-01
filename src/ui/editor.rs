// SPDX-License-Identifier: GPL-3.0-only
//! Writing and editing memos (EditorScreen.kt, EditorFormatting.kt, LocationDialog.kt,
//! VoiceRecorder.kt): Markdown with a formatting bar, tasks, tags, pictures, files, the camera, a voice
//! recording, a location and who can see it. New memos keep a draft until posted; with autosave on,
//! every change is saved and synced as you type.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gst::prelude::*;
use gtk::{gio, glib};

use crate::api::{Location, Visibility};
use crate::data::db::{MemoEntity, ResourceEntity};
use crate::data::repo::{MemoEdit, Repo, Seen};
use crate::data::{accounts, files, prefs};
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::memos::{visibility_icon, visibility_label};
use crate::ui::widgets::*;
use crate::ui::window::Window;

const MAX_IMAGES: usize = 100;

pub enum Start {
    /// A new memo, optionally starting with some text (like the tag of the list it was opened from).
    New(Option<String>),
    Edit(String),
    /// Text and files shared from another app.
    Share(String, Vec<PathBuf>),
}

// ---------- Formatting (EditorFormatting.kt), on character offsets ----------

/// Line starts that make a list item, longest first so "- [ ] " wins over "- ".
const LIST_PREFIXES: [&str; 5] = ["- [ ] ", "- [x] ", "- [X] ", "* ", "- "];

#[derive(Clone, Copy, PartialEq)]
pub enum Format {
    H1,
    H2,
    H3,
    Bold,
    Italic,
    Strike,
    Code,
    Quote,
    Bullet,
    Numbered,
}

impl Format {
    fn prefix(self) -> &'static str {
        match self {
            Format::H1 => "# ",
            Format::H2 => "## ",
            Format::H3 => "### ",
            Format::Bold => "**",
            Format::Italic => "*",
            Format::Strike => "~~",
            Format::Code => "`",
            Format::Quote => "> ",
            Format::Bullet => "- ",
            Format::Numbered => "1. ",
        }
    }
    fn line_prefix(self) -> bool {
        matches!(self, Format::H1 | Format::H2 | Format::H3 | Format::Quote | Format::Bullet | Format::Numbered)
    }
}

/// Text with a selection, in characters.
#[derive(Clone, Debug, PartialEq)]
pub struct Ed {
    pub text: Vec<char>,
    pub start: usize,
    pub end: usize,
}

impl Ed {
    pub fn new(s: &str, start: usize, end: usize) -> Ed {
        let text: Vec<char> = s.chars().collect();
        let (a, b) = (start.min(end).min(text.len()), start.max(end).min(text.len()));
        Ed { text, start: a, end: b }
    }
    pub fn string(&self) -> String {
        self.text.iter().collect()
    }
    fn line(&self) -> (usize, usize) {
        let ls = self.text[..self.start].iter().rposition(|c| *c == '\n').map(|i| i + 1).unwrap_or(0);
        let le = self.text[ls..].iter().position(|c| *c == '\n').map(|i| ls + i).unwrap_or(self.text.len());
        (ls, le)
    }
    fn line_str(&self) -> String {
        let (a, b) = self.line();
        self.text[a..b].iter().collect()
    }
}

fn splice(ed: &Ed, a: usize, b: usize, with: &str, cursor: (usize, usize)) -> Ed {
    let mut t: Vec<char> = ed.text[..a].to_vec();
    t.extend(with.chars());
    t.extend_from_slice(&ed.text[b..]);
    let n = t.len();
    Ed { text: t, start: cursor.0.min(n), end: cursor.1.min(n) }
}

/// Makes the current line a task "- [ ] ", ticks a task, or turns a plain list item into a task.
pub fn toggle_task(ed: &Ed) -> Ed {
    let (ls, le) = ed.line();
    let line = ed.line_str();
    for p in LIST_PREFIXES {
        if !line.starts_with(p) {
            continue;
        }
        let rest: String = line.chars().skip(p.chars().count()).collect();
        if p == "- [ ] " {
            return splice(ed, ls, le, &format!("- [x] {rest}"), (ed.start, ed.end));
        }
        let off = 6 - p.chars().count();
        return splice(ed, ls, le, &format!("- [ ] {rest}"), (ed.start + off, ed.end + off));
    }
    splice(ed, ls, le, &format!("- [ ] {line}"), (ed.start + 6, ed.end + 6))
}

/// Enter on a list item starts the next item with the same marker (an empty task for tasks). None when
/// the line isn't a list item, or the item is empty (then Enter just ends the list).
pub fn continue_list(ed: &Ed) -> Option<Ed> {
    let (ls, _) = ed.line();
    let line = ed.line_str();
    let in_line = ed.start - ls;
    for p in LIST_PREFIXES {
        if !line.starts_with(p) {
            continue;
        }
        let pl = p.chars().count();
        if line.chars().count() <= pl || in_line <= pl {
            return None;
        }
        let next = if p.starts_with("- [") { "- [ ] " } else { p };
        let pos = ed.start + 1 + next.chars().count();
        return Some(splice(ed, ed.start, ed.end, &format!("\n{next}"), (pos, pos)));
    }
    let digits: String = line.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() && line[digits.len()..].starts_with(". ") {
        let ml = digits.len() + 2;
        if line.chars().count() <= ml || in_line <= ml {
            return None;
        }
        let next = format!("{}. ", digits.parse::<u64>().unwrap_or(1) + 1);
        let pos = ed.start + 1 + next.chars().count();
        return Some(splice(ed, ed.start, ed.end, &format!("\n{next}"), (pos, pos)));
    }
    None
}

/// Wraps the selection (or puts markers at the cursor), or toggles a line prefix like "# ".
pub fn apply_format(ed: &Ed, fm: Format) -> Ed {
    if fm.line_prefix() {
        let (ls, le) = ed.line();
        let line = ed.line_str();
        let mut candidates: Vec<&str> = [Format::H1, Format::H2, Format::H3, Format::Quote, Format::Bullet, Format::Numbered].iter().map(|f| f.prefix()).chain(LIST_PREFIXES).collect();
        candidates.sort_by_key(|p| std::cmp::Reverse(p.len()));
        candidates.dedup();
        let existing = candidates.into_iter().find(|p| line.starts_with(p));
        let rest: String = match existing {
            Some(p) => line.chars().skip(p.chars().count()).collect(),
            None => line.clone(),
        };
        let prefix = if existing == Some(fm.prefix()) { "" } else { fm.prefix() };
        let off = prefix.chars().count() as i64 - existing.map(|p| p.chars().count()).unwrap_or(0) as i64;
        let new_len = ed.text.len() as i64 + off;
        let c = |x: usize| ((x as i64 + off).clamp(0, new_len)) as usize;
        return splice(ed, ls, le, &format!("{prefix}{rest}"), (c(ed.start), c(ed.end)));
    }
    let p = fm.prefix();
    if ed.start != ed.end {
        let sel: String = ed.text[ed.start..ed.end].iter().collect();
        let pos = ed.end + 2 * p.chars().count();
        return splice(ed, ed.start, ed.end, &format!("{p}{sel}{p}"), (pos, pos));
    }
    let pos = ed.start + p.chars().count();
    splice(ed, ed.start, ed.start, &format!("{p}{p}"), (pos, pos))
}

/// Replaces the selection with [s] and puts the cursor after it.
pub fn replace_selection(ed: &Ed, s: &str) -> Ed {
    let pos = ed.start + s.chars().count();
    splice(ed, ed.start, ed.end, s, (pos, pos))
}

// ---------- The editor ----------

struct State {
    win: Window,
    repo: Arc<Repo>,
    account_key: String,
    local: bool,
    supports_location: bool,
    autosave: bool,
    memo_id: Option<String>,
    uses_draft: bool,
    buffer: gtk::TextBuffer,
    view: gtk::TextView,
    visibility: Cell<Visibility>,
    location: RefCell<Option<Location>>,
    resources: RefCell<Vec<ResourceEntity>>,
    autosave_id: RefCell<Option<String>>,
    baseline: RefCell<Option<MemoEntity>>,
    /// The memo as this editor last read or saved it.
    seen: RefCell<Option<Seen>>,
    dirty: Cell<bool>,
    exiting: Cell<bool>,
    busy: Cell<bool>,
    /// The microphone is being opened, or recording.
    mic: Cell<bool>,
    /// "Back" came while the end of a recording was still being written; it's done afterwards.
    leave: Cell<bool>,
    /// While a recording is open: adds it, when the app lock closes this editor.
    voice: RefCell<Option<Box<dyn FnOnce()>>>,
    initialized: Cell<bool>,
    applying: Cell<bool>,
    attachments: gtk::Box,
    post: gtk::Button,
    vis_button: gtk::Button,
    page: RefCell<Option<adw::NavigationPage>>,
    autosave_timer: RefCell<Option<glib::SourceId>>,
    camera_since: Cell<i64>,
}

impl State {
    fn text(&self) -> String {
        self.buffer.text(&self.buffer.start_iter(), &self.buffer.end_iter(), false).to_string()
    }
    fn ed(&self) -> Ed {
        let (a, b) = self.buffer.selection_bounds().map(|(a, b)| (a.offset() as usize, b.offset() as usize)).unwrap_or_else(|| {
            let c = self.buffer.iter_at_mark(&self.buffer.get_insert()).offset() as usize;
            (c, c)
        });
        Ed::new(&self.text(), a, b)
    }
    fn set_ed(&self, ed: &Ed) {
        self.buffer.set_text(&ed.string());
        let a = self.buffer.iter_at_offset(ed.start as i32);
        let b = self.buffer.iter_at_offset(ed.end as i32);
        self.buffer.select_range(&a, &b);
        self.view.grab_focus();
    }
    fn draft_key(&self) -> String {
        match &self.memo_id {
            Some(id) => prefs::edit_key(&self.account_key, id),
            None => self.account_key.clone(),
        }
    }
    /// An existing memo with nothing changed: autosave must not write it back.
    fn untouched_existing(&self) -> bool {
        let b = self.baseline.borrow();
        let Some(base) = b.as_ref() else { return false };
        !self.dirty.get() && self.text() == base.content && self.visibility.get() == base.visibility && *self.location.borrow() == base.location && self.resources.borrow().len() == base.resources.len()
    }
    fn has_changes(&self) -> bool {
        let b = self.baseline.borrow();
        let default_vis = accounts::active().map(|s| s.account.default_visibility).unwrap_or_default();
        self.text() != b.as_ref().map(|x| x.content.clone()).unwrap_or_default()
            || *self.location.borrow() != b.as_ref().and_then(|x| x.location.clone())
            || self.visibility.get() != b.as_ref().map(|x| x.visibility).unwrap_or(default_vis)
            || self.resources.borrow().len() != b.as_ref().map(|x| x.resources.len()).unwrap_or(0)
    }
    fn update_post(&self) {
        self.post.set_sensitive(self.initialized.get() && !self.busy.get() && (!self.text().trim().is_empty() || !self.resources.borrow().is_empty()));
    }
    fn close(&self) {
        self.exiting.set(true);
        self.win.set_before_lock(None);
        // Cloned out first: popping runs handlers that may touch the page cell.
        let page = self.page.borrow().clone();
        if let Some(p) = page.as_ref() {
            if self.win.nav().visible_page().as_ref() == Some(p) {
                self.win.pop();
            } else {
                self.win.nav().remove(p);
            }
        }
    }
    /// Saves the text as a memo row right away (autosave). Creates the row the first time.
    fn autosave_now(&self) {
        let (text, vis, loc) = (self.text(), self.visibility.get(), self.location.borrow().clone());
        let id = self.autosave_id.borrow().clone();
        match id {
            None => {
                let m = self.repo.create_memo(&text, vis, &self.resources.borrow(), true, loc, None, false, false);
                self.seen.replace(Some(Seen::of(&m)));
                self.autosave_id.replace(Some(m.identifier));
            }
            Some(id) => self.update(&id, MemoEdit { content: Some(text), visibility: Some(vis), location: Some(loc), ..Default::default() }, true),
        }
    }
    /// Saves what was written here in memo [id]; what another device wrote there meanwhile stays, as a second memo.
    fn update(&self, id: &str, e: MemoEdit, defer: bool) {
        let text = e.content.clone().unwrap_or_default();
        let seen = self.seen.borrow().clone().unwrap_or(Seen { content: text.clone(), files: vec![], visibility: None });
        match self.repo.update_seen(id, e, &seen, defer) {
            Ok(saved) => {
                self.seen.replace(Some(Seen { content: text, visibility: Some(saved.visibility), ..seen }));
                // Another device chose who can see it, and nothing else was chosen here.
                if self.visibility.replace(saved.visibility) != saved.visibility {
                    update_visibility_button(self);
                }
                if saved.second {
                    self.win.toast(t("Changed on another device too. That text is now a second memo."));
                }
            }
            Err(_) => self.keep_as_new(),
        }
    }
    /// Another device chose who can see the memo: the button shows that, unless something else was chosen here.
    fn follow_visibility(&self) {
        let Some(id) = self.memo_id.clone().or_else(|| self.autosave_id.borrow().clone()) else { return };
        let was = self.visibility.get();
        let Some(m) = self.repo.get_memo(&id).filter(|m| !m.is_deleted && m.visibility != was) else { return };
        if let Some(s) = self.seen.borrow_mut().as_mut().filter(|s| s.visibility == Some(was)) {
            s.visibility = Some(m.visibility);
            self.visibility.set(m.visibility);
            if let Some(b) = self.baseline.borrow_mut().as_mut() {
                b.visibility = m.visibility;
            }
            update_visibility_button(self);
        }
    }
    /// The memo is gone (deleted on another device while it was open here): nothing written is dropped.
    fn keep_as_new(&self) {
        if self.text().trim().is_empty() && self.resources.borrow().is_empty() {
            return;
        }
        let m = self.repo.keep_as_new(&self.text(), self.visibility.get(), &self.resources.borrow(), self.location.borrow().clone());
        self.seen.replace(Some(Seen::of(&m)));
        self.resources.replace(m.resources);
        self.autosave_id.replace(Some(m.identifier));
        self.win.toast(t("This memo was deleted meanwhile. Your text is saved as a new memo."));
    }
    /// The lock comes on, or the window closes: what was typed is there again afterwards.
    fn keep_typed(&self) {
        if self.exiting.replace(true) {
            return;
        }
        if self.autosave {
            // (The last keystrokes may still wait.)
            if let Some(id) = self.autosave_timer.borrow_mut().take() {
                id.remove();
                self.autosave_now();
            }
        } else if self.has_changes() {
            match &self.memo_id {
                Some(id) if self.repo.get_memo(id).is_none() => self.keep_as_new(),
                _ => prefs::save_draft(&self.draft_key(), &self.draft_with_files()),
            }
        }
        if let Some(add) = self.voice.take() {
            add();
        }
    }
    fn flush_autosave(&self) {
        self.autosave_now();
        if let Some(id) = self.autosave_id.borrow().clone() {
            let r = self.repo.clone();
            rt::rt().spawn(async move { r.flush_pending_push(&id).await });
        }
    }
    fn discard_empty_autosave(&self) {
        if let Some(id) = self.autosave_id.borrow_mut().take() {
            self.repo.delete_memo(&id);
        }
    }
    fn draft(&self) -> prefs::Draft {
        let from = self.memo_id.as_ref().and_then(|_| self.seen.borrow().as_ref().map(|s| s.content.clone()));
        prefs::Draft { content: self.text(), location: self.location.borrow().clone(), from, files: vec![] }
    }
    /// The same with what was added here (not for the draft you keep yourself: that says it has no files).
    fn draft_with_files(&self) -> prefs::Draft {
        let before: Vec<String> = self.baseline.borrow().as_ref().map(|b| b.resources.iter().map(|r| r.identifier.clone()).collect()).unwrap_or_default();
        let files = self.resources.borrow().iter().map(|r| r.identifier.clone()).filter(|id| !before.contains(id)).collect();
        prefs::Draft { files, ..self.draft() }
    }
    /// The files of a draft are there again.
    fn take_files(&self, ids: &[String]) {
        for r in ids.iter().filter_map(|id| crate::data::db::get_resource(id, &self.account_key)) {
            if let Some(s) = self.seen.borrow_mut().as_mut() {
                s.files.push(r.identifier.clone());
            }
            self.resources.borrow_mut().push(r);
        }
    }
    fn changed(self: &Rc<Self>) {
        self.update_post();
        if !self.initialized.get() || !self.autosave || self.exiting.get() {
            return;
        }
        if self.autosave_id.borrow().is_none() && self.text().is_empty() && self.resources.borrow().is_empty() {
            return;
        }
        if self.untouched_existing() {
            return;
        }
        self.dirty.set(true);
        // Every change is written (a burst of typing as one write).
        if let Some(id) = self.autosave_timer.borrow_mut().take() {
            id.remove();
        }
        let me = Rc::downgrade(self);
        let src = glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
            if let Some(s) = me.upgrade() {
                s.autosave_timer.replace(None);
                if !s.exiting.get() {
                    s.autosave_now();
                }
            }
        });
        self.autosave_timer.replace(Some(src));
    }
}

pub fn open(win: &Window, start: Start) {
    let Some(s) = accounts::active() else { return };
    let p = prefs::load();
    let (memo_id, from_share, initial) = match &start {
        Start::Edit(id) => (Some(id.clone()), false, None),
        Start::Share(..) => (None, true, None),
        Start::New(t) => (None, false, t.clone()),
    };
    let is_edit = memo_id.is_some();
    let buffer = gtk::TextBuffer::new(None);
    let view = gtk::TextView::builder().buffer(&buffer).wrap_mode(gtk::WrapMode::WordChar).top_margin(14).bottom_margin(14).left_margin(14).right_margin(14).accepts_tab(false).vexpand(true).build();
    view.set_input_hints(gtk::InputHints::SPELLCHECK | gtk::InputHints::UPPERCASE_SENTENCES | gtk::InputHints::WORD_COMPLETION);
    view.set_size_request(-1, 220);
    crate::ui::widgets::follows_width(&view);
    crate::ui::widgets::follows_cursor(&view);
    let post = gtk::Button::builder().css_classes(["post-button"]).sensitive(false).valign(gtk::Align::Center).build();
    post.set_child(Some(&adw::ButtonContent::builder().icon_name("mail-send-symbolic").label(if is_edit { t("Save") } else { t("Post") }).build()));
    let vis_button = gtk::Button::builder().css_classes(["flat", "visibility-button"]).build();
    let st = Rc::new(State {
        win: win.clone(),
        repo: s.repo.clone(),
        account_key: s.account.key(),
        local: s.account.is_local(),
        supports_location: s.remote().supports_location(),
        autosave: p.autosave,
        memo_id: memo_id.clone(),
        uses_draft: !is_edit && !from_share && initial.is_none(),
        buffer: buffer.clone(),
        view: view.clone(),
        visibility: Cell::new(s.account.default_visibility),
        location: RefCell::new(None),
        resources: RefCell::new(vec![]),
        autosave_id: RefCell::new(memo_id.clone()),
        baseline: RefCell::new(None),
        seen: RefCell::new(None),
        dirty: Cell::new(false),
        exiting: Cell::new(false),
        busy: Cell::new(false),
        mic: Cell::new(false),
        leave: Cell::new(false),
        voice: RefCell::new(None),
        initialized: Cell::new(false),
        applying: Cell::new(false),
        attachments: vbox(10),
        post: post.clone(),
        vis_button: vis_button.clone(),
        page: RefCell::new(None),
        autosave_timer: RefCell::new(None),
        camera_since: Cell::new(0),
    });

    // ---------- Header ----------
    // CtrlBackBar with a close button and Post; what they do is set up below.
    // A plain row, not a header bar: a header bar keeps its (empty) middle centred, which left the
    // title only half the width ("Nouveau m…" beside Publier). The title takes all the room left.
    let close = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text(t("Close")).css_classes(["square-button"]).valign(gtk::Align::Center).build();
    let title_label = gtk::Label::builder().label(if is_edit { t("Edit memo") } else { t("New memo") }).xalign(0.0).hexpand(true).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).natural_wrap_mode(gtk::NaturalWrapMode::None).lines(3).ellipsize(gtk::pango::EllipsizeMode::End).valign(gtk::Align::Center).css_classes(["back-title"]).build();
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    header.add_css_class("editor-bar");
    header.append(&close);
    header.append(&title_label);
    header.append(&post);
    {
        let (bar, post) = (header.downgrade(), post.downgrade());
        crate::ui::fit::when_sized(&title_label, move |l, width| {
            let (Some(bar), Some(post)) = (bar.upgrade(), post.upgrade()) else { return };
            let least = |w: &gtk::Widget| w.measure(gtk::Orientation::Horizontal, -1).0;
            // (Post keeps its whole word as well.)
            let post = post.measure(gtk::Orientation::Horizontal, -1);
            crate::ui::widgets::word_fits(l, width - (least(bar.upcast_ref()) - least(l.upcast_ref())) - (post.1 - post.0) - 2);
        });
    }

    // ---------- The text and what's attached ----------
    let frame = gtk::Overlay::new();
    let fbox = vbox(0);
    fbox.add_css_class("editor-frame");
    fbox.append(&view);
    frame.set_child(Some(&fbox));
    let placeholder = gtk::Label::builder().label(t("Any thoughts…")).css_classes(["dim-label"]).halign(gtk::Align::Start).valign(gtk::Align::Start).margin_start(20).margin_top(20).can_target(false).build();
    frame.add_overlay(&placeholder);
    let col = vbox(12);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_top(4);
    col.set_margin_bottom(16);
    col.append(&frame);
    col.append(&st.attachments);
    let content = scrolled(&col);

    // ---------- Formatting ----------
    let fmt = hbox(0);
    fmt.add_css_class("format-strip");
    let fmt_button = |label_text: &str, fm: Format, icon_name: Option<&str>| -> gtk::Button {
        let b = match icon_name {
            Some(i) => gtk::Button::builder().icon_name(i).tooltip_text(label_text).css_classes(["flat"]).build(),
            None => gtk::Button::builder().label(label_text).css_classes(["flat", "format-text"]).build(),
        };
        let st = st.clone();
        b.connect_clicked(move |_| {
            let e = apply_format(&st.ed(), fm);
            st.set_ed(&e);
        });
        b
    };
    fmt.append(&fmt_button(t("H1"), Format::H1, None));
    fmt.append(&fmt_button(t("H2"), Format::H2, None));
    fmt.append(&fmt_button(t("H3"), Format::H3, None));
    fmt.append(&fmt_button(t("Bold"), Format::Bold, Some("format-text-bold-symbolic")));
    fmt.append(&fmt_button(t("Italic"), Format::Italic, Some("format-text-italic-symbolic")));
    fmt.append(&fmt_button(t("Strikethrough"), Format::Strike, Some("format-text-strikethrough-symbolic")));
    fmt.append(&fmt_button(t("Code"), Format::Code, Some("memoctrl-code-symbolic")));
    fmt.append(&fmt_button(t("Quote"), Format::Quote, Some("memoctrl-quote-symbolic")));
    fmt.append(&fmt_button(t("Bulleted list"), Format::Bullet, Some("view-list-bullet-symbolic")));
    fmt.append(&fmt_button(t("Numbered list"), Format::Numbered, Some("view-list-ordered-symbolic")));
    let fmt_scroll = gtk::ScrolledWindow::builder().child(&fmt).vscrollbar_policy(gtk::PolicyType::Never).hscrollbar_policy(gtk::PolicyType::External).build();

    // ---------- What to add ----------
    let tools = hbox(0);
    let tool = |icon_name: &str, tip: &str| gtk::Button::builder().icon_name(icon_name).tooltip_text(tip).css_classes(["flat"]).build();
    let tag_b = tool("memoctrl-tag-symbolic", t("Tag"));
    {
        let st = st.clone();
        tag_b.connect_clicked(move |b| tag_menu(&st, b));
    }
    tools.append(&tag_b);
    let task_b = tool("checkbox-checked-symbolic", t("Task"));
    {
        let st = st.clone();
        task_b.connect_clicked(move |_| {
            let e = toggle_task(&st.ed());
            st.set_ed(&e);
        });
    }
    tools.append(&task_b);
    let pics_b = tool("insert-image-symbolic", t("Add pictures"));
    {
        let st = st.clone();
        pics_b.connect_clicked(move |_| pick_files(&st, true));
    }
    tools.append(&pics_b);
    let cam_b = tool("camera-photo-symbolic", t("Take a photo"));
    {
        let st = st.clone();
        cam_b.connect_clicked(move |_| launch_camera(&st));
    }
    tools.append(&cam_b);
    let file_b = tool("mail-attachment-symbolic", t("Attach a file"));
    {
        let st = st.clone();
        file_b.connect_clicked(move |_| pick_files(&st, false));
    }
    tools.append(&file_b);
    let mic_b = tool("audio-input-microphone-symbolic", t("Record a voice memo"));
    {
        let st = st.clone();
        mic_b.connect_clicked(move |_| voice_dialog(&st));
    }
    tools.append(&mic_b);
    if st.supports_location {
        let loc_b = tool("mark-location-symbolic", t("Location"));
        let st2 = st.clone();
        loc_b.connect_clicked(move |_| location_dialog(&st2));
        tools.append(&loc_b);
    }
    let tools_scroll = gtk::ScrolledWindow::builder().child(&tools).vscrollbar_policy(gtk::PolicyType::Never).hscrollbar_policy(gtk::PolicyType::External).hexpand(true).build();
    let strip = hbox(4);
    strip.add_css_class("toolbar-strip");
    strip.append(&tools_scroll);
    // Who can see a memo only means something on a server.
    if !st.local {
        let st2 = st.clone();
        vis_button.connect_clicked(move |_| visibility_sheet(&st2));
        strip.append(&vis_button);
    }

    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(&content));
    let bottom = vbox(0);
    bottom.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    bottom.append(&fmt_scroll);
    // (With the keyboard open on its side the two rows would leave no line to write in.)
    crate::ui::room::only_with(win.widget(), &fmt_scroll);
    bottom.append(&strip);
    tv.add_bottom_bar(&bottom);
    tv.set_reveal_bottom_bars(true);
    let page = adw::NavigationPage::builder().title(if is_edit { t("Edit memo") } else { t("New memo") }).child(&tv).can_pop(false).build();
    st.page.replace(Some(page.clone()));
    // A long title (French "Nouveau mémo") that doesn't fit beside Post: Post without its icon,
    // which leaves the title room.
    {
        let (tl, post) = (title_label.clone(), post.downgrade());
        page.connect_shown(move |_| {
            let (tl, post) = (tl.clone(), post.clone());
            glib::idle_add_local_once(move || {
                let Some(post) = post.upgrade() else { return };
                if let Some(c) = post.child().and_downcast::<adw::ButtonContent>() {
                    // The title wants more room than it got (it shows "…"): Post as text only.
                    let (_, natural, _, _) = tl.measure(gtk::Orientation::Horizontal, -1);
                    if tl.width() > 0 && natural > tl.width() {
                        post.set_child(Some(&gtk::Label::new(Some(&c.label()))));
                    }
                }
            });
        });
    }

    // ---------- Wiring ----------
    {
        // Weak: the state holds the buffer (a strong one here kept the editor alive for ever).
        let (st, ph) = (Rc::downgrade(&st), placeholder.downgrade());
        buffer.connect_changed(move |b| {
            if let Some(ph) = ph.upgrade() {
                ph.set_visible(b.char_count() == 0);
            }
            let Some(st) = st.upgrade() else { return };
            if !st.applying.get() {
                st.changed();
            }
        });
    }
    // Once the editor is closed for good (release.rs): the state holds the page.
    {
        let st2 = Rc::downgrade(&st);
        crate::ui::release::on_close(&tv, move || {
            if let Some(st) = st2.upgrade() {
                drop(st.page.take());
            }
        });
    }
    // Enter on a list item continues the list.
    let keys = gtk::EventControllerKey::new();
    {
        let st = st.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            // Ctrl+Enter posts (or saves), like the button.
            if (key == gtk::gdk::Key::Return || key == gtk::gdk::Key::KP_Enter) && mods.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
                if st.post.is_sensitive() {
                    submit(&st);
                }
                return glib::Propagation::Stop;
            }
            if (key == gtk::gdk::Key::Return || key == gtk::gdk::Key::KP_Enter) && !mods.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
                let ed = st.ed();
                if ed.start == ed.end {
                    if let Some(n) = continue_list(&ed) {
                        st.set_ed(&n);
                        return glib::Propagation::Stop;
                    }
                }
            }
            if key == gtk::gdk::Key::Escape {
                exit(&st);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    view.add_controller(keys);
    {
        let st = st.clone();
        close.connect_clicked(move |_| exit(&st));
    }
    {
        let st = st.clone();
        post.connect_clicked(move |_| submit(&st));
    }
    // The app lock closes the editor: keep what was typed so it's there after unlocking.
    {
        let st2 = Rc::downgrade(&st);
        win.set_before_lock(Some(Rc::new(move || {
            if let Some(st) = st2.upgrade() {
                st.keep_typed();
            }
        })));
    }
    // Leaving the app mid-edit: push autosaved changes now, or keep the draft.
    {
        let st2 = Rc::downgrade(&st);
        let id = win.widget().connect_is_active_notify(move |w| {
            let Some(st) = st2.upgrade() else { return };
            if st.exiting.get() || !st.initialized.get() {
                return;
            }
            if !w.is_active() {
                if st.autosave && st.dirty.get() {
                    st.flush_autosave();
                } else if !st.autosave && st.uses_draft {
                    prefs::save_draft(&st.account_key, &st.draft_with_files());
                }
            } else if st.camera_since.get() > 0 {
                pick_up_photos(&st);
            }
        });
        let w = win.widget().clone();
        let cell = RefCell::new(Some(id));
        page.connect_hidden(move |_| {
            if let Some(id) = cell.borrow_mut().take() {
                w.disconnect(id);
            }
        });
    }
    // Closing a new memo without posting keeps it as a draft for next time.
    {
        let st2 = Rc::downgrade(&st);
        page.connect_hidden(move |_| {
            let Some(st) = st2.upgrade() else { return };
            if !st.autosave && st.uses_draft && st.initialized.get() && !st.exiting.get() {
                prefs::save_draft(&st.account_key, &st.draft());
            }
            crate::ui::attachments::stop_audio();
        });
    }
    unsafe { page.set_data("state", st.clone()) };

    // ---------- Loading ----------
    let row = memo_id.as_ref().and_then(|id| st.repo.get_memo(id));
    st.applying.set(true);
    match (&row, start) {
        (Some(m), _) => {
            st.baseline.replace(Some(m.clone()));
            st.seen.replace(Some(Seen::of(m)));
            st.resources.replace(m.resources.clone());
            st.location.replace(m.location.clone());
            st.visibility.set(m.visibility);
            buffer.set_text(&m.content);
            // Changes kept when the app lock closed this editor last time.
            let kept = prefs::draft(&st.draft_key());
            if !kept.is_empty() {
                buffer.set_text(&kept.content);
                st.location.replace(kept.location);
                st.take_files(&kept.files);
                if let (Some(from), Some(s)) = (kept.from, st.seen.borrow_mut().as_mut()) {
                    s.content = from;
                }
                prefs::clear_draft(&st.draft_key());
                win.toast(t("Restored your unsaved changes"));
            }
        }
        (None, Start::Share(text, paths)) => {
            buffer.set_text(&text);
            let st2 = st.clone();
            glib::idle_add_local_once(move || upload_all(&st2, paths));
        }
        (None, Start::New(Some(text))) => buffer.set_text(&text),
        (None, _) => {
            if st.uses_draft {
                let d = prefs::draft(&st.account_key);
                buffer.set_text(&d.content);
                st.location.replace(d.location);
                st.take_files(&d.files);
            }
        }
    }
    buffer.place_cursor(&buffer.end_iter());
    st.applying.set(false);
    placeholder.set_visible(buffer.char_count() == 0);
    st.initialized.set(true);
    update_visibility_button(&st);
    render_attachments(&st);
    st.update_post();
    // Once the page has slid in: before that the text can refuse the focus, and the keyboard stays away.
    let v = view.clone();
    let first = Cell::new(true);
    page.connect_shown(move |_| {
        if first.replace(false) {
            v.grab_focus();
        }
    });
    let weak = Rc::downgrade(&st);
    win.on(crate::events::Event::Db, &page, move || {
        if let Some(st) = weak.upgrade() {
            st.follow_visibility();
        }
    });
    win.push(&page);
    // For checking the recorder on a device (with MEMOCTRL_TEST_AUDIO_SRC).
    if crate::hook!("MEMOCTRL_TEST_VOICE").is_ok() {
        #[cfg(feature = "testhooks")]
        unsafe { std::env::remove_var("MEMOCTRL_TEST_VOICE") };
        let st2 = st.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || voice_dialog(&st2));
    }
}

fn update_visibility_button(st: &State) {
    let v = st.visibility.get();
    let c = adw::ButtonContent::builder().icon_name(visibility_icon(v)).label(visibility_label(v).to_uppercase()).build();
    st.vis_button.set_child(Some(&c));
}

fn render_attachments(st: &Rc<State>) {
    clear(&st.attachments);
    let (images, others): (Vec<_>, Vec<_>) = st.resources.borrow().iter().cloned().partition(|r| r.is_image());
    let rm: Rc<dyn Fn(&ResourceEntity)> = {
        let st = Rc::downgrade(st);
        Rc::new(move |r: &ResourceEntity| {
            if let Some(st) = st.upgrade() {
                remove_resource(&st, r);
            }
        })
    };
    if let Some(g) = crate::ui::attachments::image_grid(&images, None, Some(rm.clone())) {
        st.attachments.append(&g);
    }
    if let Some(c) = crate::ui::attachments::attachment_chips(&others, Some(rm)) {
        st.attachments.append(&c);
    }
    if let Some(l) = st.location.borrow().clone() {
        let st2 = st.clone();
        st.attachments.append(&crate::ui::attachments::location_row(&l, Some(Rc::new(move || location_dialog(&st2)))));
    }
}

fn remove_resource(st: &Rc<State>, r: &ResourceEntity) {
    st.resources.borrow_mut().retain(|x| x.identifier != r.identifier);
    // A saved memo keeps its files until it's saved without them (or right away with autosave).
    if r.memo_id.is_none() || st.autosave {
        st.repo.delete_resource(&r.identifier);
    }
    render_attachments(st);
    st.changed();
}

/// Copies picked files into the app and links them to the memo.
fn upload_all(st: &Rc<State>, paths: Vec<PathBuf>) {
    for p in paths.into_iter().take(MAX_IMAGES) {
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| format!("attachment_{}", &crate::util::uuid()[..8]));
        let mime = files::mime_for(&name);
        let memo = st.autosave_id.borrow().clone();
        match st.repo.create_resource(&name, mime.as_deref(), &p, memo.as_deref()) {
            Ok(r) => {
                // (Of this editor: taken out again before saving, it doesn't come back as another device's.)
                if let Some(s) = st.seen.borrow_mut().as_mut() {
                    s.files.push(r.identifier.clone());
                }
                st.resources.borrow_mut().push(r)
            }
            Err(e) => st.win.toast(&f("Couldn't add the file: {error}", &[("error", &e)])),
        }
    }
    render_attachments(st);
    st.changed();
}

fn pick_files(st: &Rc<State>, images: bool) {
    crate::data::lock::expect_return();
    let d = gtk::FileDialog::builder().title(if images { t("Add pictures") } else { t("Attach a file") }).modal(true).build();
    if images {
        let filter = gtk::FileFilter::new();
        filter.add_mime_type("image/*");
        filter.set_name(Some(t("Pictures")));
        let list = gio::ListStore::new::<gtk::FileFilter>();
        list.append(&filter);
        d.set_filters(Some(&list));
        let st2 = st.clone();
        d.open_multiple(Some(st.win.widget()), gio::Cancellable::NONE, move |r| {
            let Ok(model) = r else { return };
            let paths: Vec<PathBuf> = (0..model.n_items()).filter_map(|i| model.item(i).and_downcast::<gio::File>()).filter_map(|f| f.path()).collect();
            if !paths.is_empty() {
                upload_all(&st2, paths);
            }
        });
    } else {
        let st2 = st.clone();
        d.open(Some(st.win.widget()), gio::Cancellable::NONE, move |r| {
            if let Some(p) = r.ok().and_then(|f| f.path()) {
                upload_all(&st2, vec![p]);
            }
        });
    }
}

/// The phone's camera app takes the photo and saves it in Pictures itself; when you come back, the
/// photos it saved since are attached.
fn launch_camera(st: &Rc<State>) {
    let apps = gio::AppInfo::all();
    let cam = apps.into_iter().find(|a| {
        let id = a.id().map(|s| s.to_lowercase()).unwrap_or_default();
        let exe = a.executable().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
        ["snapshot", "megapixels", "camera", "cheese"].iter().any(|k| id.contains(k) || exe.ends_with(k))
    });
    let Some(app) = cam else {
        st.win.toast(t("No camera app found"));
        return;
    };
    crate::data::lock::expect_return();
    st.camera_since.set(crate::util::now_ms() - 2000);
    if let Err(e) = app.launch(&[], gio::AppLaunchContext::NONE) {
        st.camera_since.set(0);
        st.win.toast(&e.to_string());
    }
}

fn pick_up_photos(st: &Rc<State>) {
    let since = st.camera_since.replace(0);
    let base = glib::user_special_dir(glib::UserDirectory::Pictures).unwrap_or_else(|| glib::home_dir().join("Pictures"));
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = vec![];
    for dir in [base.join("Camera"), base.clone(), base.join("Screenshots").with_file_name("Camera Roll")] {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                let Ok(m) = e.metadata() else { continue };
                let Ok(t) = m.modified() else { continue };
                let ms = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
                if m.is_file() && ms >= since && files::mime_for(&p.to_string_lossy()).map(|m| m.starts_with("image/")).unwrap_or(false) {
                    found.push((t, p));
                }
            }
        }
    }
    found.sort();
    if !found.is_empty() {
        upload_all(st, found.into_iter().map(|(_, p)| p).collect());
    }
}

fn tag_menu(st: &Rc<State>, anchor: &gtk::Button) {
    let tags = st.repo.list_tags();
    if tags.is_empty() {
        let e = replace_selection(&st.ed(), "#");
        st.set_ed(&e);
        return;
    }
    let col = vbox(0);
    let pop = gtk::Popover::builder().child(&gtk::ScrolledWindow::builder().child(&col).propagate_natural_width(true).propagate_natural_height(true).max_content_height(360).hscrollbar_policy(gtk::PolicyType::Never).build()).build();
    pop.set_parent(anchor);
    let add = |label_text: String, insert: String| {
        let b = gtk::Button::builder().label(&label_text).css_classes(["flat"]).build();
        if let Some(l) = b.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
            l.set_xalign(0.0);
            crate::ui::widgets::menu_text(&l);
        }
        let (st, pop) = (st.clone(), pop.clone());
        b.connect_clicked(move |_| {
            pop.popdown();
            let e = replace_selection(&st.ed(), &insert);
            st.set_ed(&e);
        });
        col.append(&b);
    };
    add(t("New tag").into(), "#".into());
    for tg in tags {
        add(format!("#{tg}"), format!("#{tg} "));
    }
    pop.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    pop.popup();
}

fn visibility_sheet(st: &Rc<State>) {
    let mut options = vec![Visibility::Private, Visibility::Protected, Visibility::Public];
    if st.visibility.get() == Visibility::Space || st.baseline.borrow().as_ref().map(|b| b.visibility) == Some(Visibility::Space) {
        options.push(Visibility::Space);
    }
    let short = |v: Visibility| match v {
        Visibility::Private => t("only you"),
        Visibility::Protected => t("anyone signed in to your server"),
        Visibility::Public => t("anyone with the link"),
        Visibility::Space => t("members of your space"),
    };
    let opts: Vec<(Visibility, String)> = options.into_iter().map(|v| (v, f("{name} · {who}", &[("name", &visibility_label(v)), ("who", &short(v))]))).collect();
    let st2 = st.clone();
    choice_sheet(st.win.widget(), t("Who can see this memo"), opts, Some(st.visibility.get()), move |v| {
        st2.visibility.set(v);
        update_visibility_button(&st2);
        st2.changed();
    });
}

/// Where a memo was written: a place name and coordinates, typed in. MemoCtrl never reads the phone's
/// position; a location already on a memo is kept.
fn location_dialog(st: &Rc<State>) {
    let cur = st.location.borrow().clone();
    let name = adw::EntryRow::builder().title(t("Place name")).text(cur.as_ref().map(|l| l.placeholder.clone()).unwrap_or_default()).build();
    crate::ui::hint::fits(&name);
    let lat = adw::EntryRow::builder().title(t("Latitude")).text(cur.as_ref().map(|l| l.latitude.to_string()).unwrap_or_default()).input_purpose(gtk::InputPurpose::Number).build();
    crate::ui::hint::fits(&lat);
    let lon = adw::EntryRow::builder().title(t("Longitude")).text(cur.as_ref().map(|l| l.longitude.to_string()).unwrap_or_default()).input_purpose(gtk::InputPurpose::Number).build();
    crate::ui::hint::fits(&lon);
    let lb = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    lb.append(&name);
    lb.append(&lat);
    lb.append(&lon);
    let col = vbox(8);
    col.append(&lb);
    col.append(&label(&format!("{}: {}   ·   {}: {}", t("Latitude"), t("−90 to 90"), t("Longitude"), t("−180 to 180")), &["caption", "dim-label"]));
    let d = adw::AlertDialog::new(Some(t("Location")), None);
    d.connect_map(|d| crate::ui::widgets::whole_buttons(d.upcast_ref()));
    d.set_extra_child(Some(&col));
    d.add_response("cancel", t("Cancel"));
    if cur.is_some() {
        d.add_response("remove", t("Remove location"));
        d.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    }
    d.add_response("ok", t("Save"));
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    d.set_close_response("cancel");
    let check = {
        let (d, name, lat, lon) = (d.clone(), name.clone(), lat.clone(), lon.clone());
        move || d.set_response_enabled("ok", Location::from_input(&name.text(), &lat.text(), &lon.text()).is_some())
    };
    check();
    let check = Rc::new(check);
    for e in [&name, &lat, &lon] {
        let c = check.clone();
        e.connect_changed(move |_| c());
    }
    let st2 = st.clone();
    d.connect_response(None, move |_, r| {
        match r {
            "ok" => {
                st2.location.replace(Location::from_input(&name.text(), &lat.text(), &lon.text()));
            }
            "remove" => {
                st2.location.replace(None);
            }
            _ => return,
        }
        render_attachments(&st2);
        st2.changed();
    });
    d.present(Some(st.win.widget()));
}

fn submit(st: &Rc<State>) {
    if st.busy.get() {
        return;
    }
    st.busy.set(true);
    st.update_post();
    if let Some(id) = st.autosave_timer.borrow_mut().take() {
        id.remove();
    }
    let result: Result<(), String> = if st.autosave && st.untouched_existing() {
        Ok(())
    } else if st.autosave {
        st.flush_autosave();
        if st.uses_draft {
            prefs::clear_draft(&st.account_key);
        }
        Ok(())
    } else if let Some(base) = st.baseline.borrow().clone() {
        st.update(&base.identifier, MemoEdit { content: Some(st.text()), resources: Some(st.resources.borrow().clone()), visibility: Some(st.visibility.get()), location: Some(st.location.borrow().clone()), pinned: None }, false);
        Ok(())
    } else {
        st.repo.create_memo(&st.text(), st.visibility.get(), &st.resources.borrow(), false, st.location.borrow().clone(), None, false, false);
        if st.uses_draft {
            prefs::clear_draft(&st.account_key);
        }
        Ok(())
    };
    st.busy.set(false);
    match result {
        Ok(_) => st.close(),
        Err(e) => {
            st.update_post();
            st.win.toast(&e);
        }
    }
}

/// Leaves without saving: files picked in this editor are deleted again.
fn discard(st: &Rc<State>) {
    let kept: Vec<String> = st.baseline.borrow().as_ref().map(|b| b.resources.iter().map(|r| r.identifier.clone()).collect()).unwrap_or_default();
    for r in st.resources.borrow().iter().filter(|r| !kept.contains(&r.identifier)) {
        st.repo.delete_resource(&r.identifier);
    }
    if st.uses_draft {
        prefs::clear_draft(&st.account_key);
    }
    st.close();
}

fn exit(st: &Rc<State>) {
    if st.exiting.get() {
        return;
    }
    if st.busy.get() {
        st.leave.set(true);
        return;
    }
    if st.autosave {
        if let Some(id) = st.autosave_timer.borrow_mut().take() {
            id.remove();
        }
        let row = st.autosave_id.borrow().clone();
        // Only a row this editor created may be thrown away, never the memo being edited.
        let owns_row = row.is_none() || row != st.memo_id;
        if owns_row && st.text().is_empty() && st.resources.borrow().is_empty() {
            st.discard_empty_autosave();
        } else if !st.untouched_existing() {
            st.flush_autosave();
        }
        if st.uses_draft {
            prefs::clear_draft(&st.account_key);
        }
        st.close();
        return;
    }
    let is_edit = st.memo_id.is_some();
    let empty = st.text().trim().is_empty() && st.resources.borrow().is_empty() && st.location.borrow().is_none();
    if is_edit && !st.has_changes() {
        st.close();
        return;
    }
    if !is_edit && empty {
        if st.uses_draft {
            prefs::clear_draft(&st.account_key);
        }
        st.close();
        return;
    }
    let (title, body, keep_label) = if is_edit {
        (t("Save your changes?"), t("You changed this memo. Save the changes before closing?"), t("Save"))
    } else if st.uses_draft {
        (t("Keep this as a draft?"), t("It opens again next time you write a new memo. Pictures and files aren't kept in drafts."), t("Keep draft"))
    } else {
        (t("Post this memo?"), t("You haven't posted it yet."), t("Post"))
    };
    let d = adw::AlertDialog::new(Some(title), Some(body));
    d.add_responses(&[("cancel", t("Cancel")), ("discard", t("Discard")), ("keep", keep_label)]);
    d.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
    d.set_response_appearance("keep", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("keep"));
    d.set_close_response("cancel");
    let st2 = st.clone();
    d.connect_response(None, move |_, r| match r {
        "discard" => discard(&st2),
        "keep" if !is_edit && st2.uses_draft => {
            prefs::save_draft(&st2.account_key, &st2.draft());
            st2.close();
        }
        "keep" => submit(&st2),
        _ => {}
    });
    d.present(Some(st.win.widget()));
}

// ---------- Voice memos ----------

/// Records a voice memo with the microphone and attaches the sound file to the memo. The microphone is
/// only used while this dialog shows "Recording"; leaving MemoCtrl stops the recording and keeps what
/// was said until then.
fn voice_dialog(st: &Rc<State>) {
    if st.busy.get() || st.mic.replace(true) {
        return;
    }
    let st = st.clone();
    rt::spawn_local(async move {
        record(&st).await;
        st.mic.set(false);
    });
}

/// Opens the microphone for `file`, or None when it can't be had. (The sound service may take seconds to answer.)
fn open_mic(source: Option<String>, file: &std::path::Path) -> Option<gst::Pipeline> {
    gst::init().ok()?;
    let source = source.or_else(|| crate::ui::mic::source().map(str::to_string))?;
    let p = gst::parse::launch(&format!("{source} ! audioconvert ! audioresample ! opusenc bitrate=64000 ! oggmux ! filesink buffer-mode=unbuffered location=\"{}\"", file.display().to_string().replace('"', ""))).ok()?.downcast::<gst::Pipeline>().ok()?;
    if p.set_state(gst::State::Playing).is_err() {
        crate::ui::mic::finish(&p, false);
        return None;
    }
    Some(p)
}

async fn record(st: &Rc<State>) {
    let stamp = crate::util::local(crate::util::now_ms()).and_then(|d| d.format("%Y-%m-%d %H.%M.%S").ok()).map(|s| s.to_string()).unwrap_or_default();
    let file = files::cache_dir("camera").join(format!("Voice {stamp}.ogg"));
    let d = adw::AlertDialog::new(Some(t("Recording")), None);
    d.connect_map(|d| crate::ui::widgets::whole_buttons(d.upcast_ref()));
    let time = gtk::Label::builder().label("0:00").css_classes(["voice-time"]).build();
    let body = label(t("Speak now. The recording is attached to the memo as a sound file."), &[]);
    let col = vbox(8);
    col.append(&time);
    col.append(&body);
    d.set_extra_child(Some(&col));
    d.add_responses(&[("discard", t("Discard")), ("attach", t("Stop and attach"))]);
    d.set_response_appearance("attach", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("attach"));
    d.set_close_response("discard");
    d.set_can_close(true);
    // For checking the recorder on a device without its microphone: MEMOCTRL_TEST_AUDIO_SRC=audiotestsrc.
    let source = crate::hook!("MEMOCTRL_TEST_AUDIO_SRC").ok().filter(|s| s == "audiotestsrc").map(|s| format!("{s} is-live=true"));
    let to = file.clone();
    let pipeline = gio::spawn_blocking(move || open_mic(source, &to)).await.ok().flatten();
    // Left or locked meanwhile: nothing is recorded.
    let gone = st.exiting.get() || st.busy.get() || !st.win.widget().is_active();
    let pipeline = match pipeline {
        Some(p) if !gone => p,
        p => {
            let opened = p.is_some();
            let _ = gio::spawn_blocking(move || {
                if let Some(p) = p {
                    crate::ui::mic::finish(&p, false);
                }
                let _ = std::fs::remove_file(&file);
            })
            .await;
            if !opened && !gone {
                info_dialog(st.win.widget(), t("Couldn't record"), t("The microphone couldn't be started. Another app may be using it."));
            }
            return;
        }
    };
    let begun = std::time::Instant::now();
    let stopped = Rc::new(Cell::new(false));
    // Ends the recording cleanly so the file is complete; `ending` is done once it is.
    let ending: Rc<RefCell<Option<gio::JoinHandle<()>>>> = Rc::default();
    let finish = {
        let (p, ending) = (pipeline.clone(), ending.clone());
        Rc::new(move || {
            let p = p.clone();
            ending.replace(Some(gio::spawn_blocking(move || crate::ui::mic::finish(&p, true))));
        })
    };
    {
        let (time, stopped) = (time.clone(), stopped.clone());
        let weak = d.downgrade();
        glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
            if weak.upgrade().is_none() || stopped.get() {
                return glib::ControlFlow::Break;
            }
            let s = begun.elapsed().as_secs();
            time.set_label(&format!("{}:{:02}", s / 60, s % 60));
            glib::ControlFlow::Continue
        });
    }
    // Leaving the app stops the recording; what was said is kept.
    let handler = {
        let (stopped, finish, d2, body) = (stopped.clone(), finish.clone(), d.clone(), body.clone());
        st.win.widget().connect_is_active_notify(move |w| {
            if !w.is_active() && !stopped.get() {
                stopped.set(true);
                finish();
                d2.set_heading(Some(t("Recording stopped")));
                body.set_label(t("Recording stopped when you left MemoCtrl. Attach what was recorded, or discard it."));
            }
        })
    };
    let handler = RefCell::new(Some(handler));
    let st2 = st.clone();
    let done = Rc::new(move |attach: bool| {
        let Some(h) = handler.borrow_mut().take() else { return };
        st2.win.widget().disconnect(h);
        if !stopped.replace(true) {
            finish();
        }
        // (Saving waits until the sound is there.)
        st2.busy.set(attach);
        st2.update_post();
        let (st, file, ending) = (st2.clone(), file.clone(), ending.take());
        rt::spawn_local(async move {
            if let Some(e) = ending {
                let _ = e.await;
            }
            let len = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
            tracing::debug!("voice: attach {attach}, size {len}");
            if attach && len > 0 {
                upload_all(&st, vec![file.clone()]);
                // (Closed by the lock: it goes into what is kept.)
                if st.exiting.get() && st.autosave {
                    st.autosave_now();
                } else if st.exiting.get() {
                    // (Deleted elsewhere meanwhile: with other changes it is a new memo already, and the sound in it.)
                    let gone = st.memo_id.as_ref().is_some_and(|id| st.repo.get_memo(id).is_none());
                    if !gone {
                        prefs::save_draft(&st.draft_key(), &st.draft_with_files());
                    } else if *st.autosave_id.borrow() == st.memo_id {
                        st.keep_as_new();
                    }
                }
            } else if attach && len == 0 && !st.exiting.get() {
                // (The sound service was there, but no sound ever came: no microphone, or another app keeps it.)
                info_dialog(st.win.widget(), t("Couldn't record"), t("The microphone couldn't be started. Another app may be using it."));
            }
            let _ = std::fs::remove_file(&file);
            if attach {
                st.busy.set(false);
                st.update_post();
                if st.leave.replace(false) {
                    exit(&st);
                }
            }
        });
    });
    let add = done.clone();
    st.voice.replace(Some(Box::new(move || add(true))));
    let st2 = st.clone();
    d.connect_response(None, move |_, r| {
        st2.voice.take();
        done(r == "attach");
    });
    d.present(Some(st.win.widget()));
    // For checking on a device: MEMOCTRL_TEST_VOICE=attach stops and attaches after 3 seconds.
    if crate::hook!("MEMOCTRL_TEST_VOICE_ATTACH").is_ok() {
        #[cfg(feature = "testhooks")]
        unsafe { std::env::remove_var("MEMOCTRL_TEST_VOICE_ATTACH") };
        let d2 = d.clone();
        glib::timeout_add_local_once(std::time::Duration::from_secs(3), move || {
            d2.emit_by_name::<()>("response", &[&"attach"]);
            d2.force_close();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formatting() {
        let e = Ed::new("hello", 0, 5);
        assert_eq!(apply_format(&e, Format::Bold).string(), "**hello**");
        let e = Ed::new("title", 2, 2);
        let h = apply_format(&e, Format::H1);
        assert_eq!(h.string(), "# title");
        assert_eq!(apply_format(&h, Format::H1).string(), "title");
        assert_eq!(apply_format(&h, Format::H2).string(), "## title");
        let l = Ed::new("- one", 5, 5);
        let c = continue_list(&l).unwrap();
        assert_eq!(c.string(), "- one\n- ");
        assert!(continue_list(&Ed::new("- ", 2, 2)).is_none());
        let n = continue_list(&Ed::new("3. x", 4, 4)).unwrap();
        assert_eq!(n.string(), "3. x\n4. ");
        assert_eq!(toggle_task(&Ed::new("buy milk", 0, 0)).string(), "- [ ] buy milk");
        assert_eq!(toggle_task(&Ed::new("- [ ] buy", 0, 0)).string(), "- [x] buy");
        assert_eq!(toggle_task(&Ed::new("- buy", 0, 0)).string(), "- [ ] buy");
    }
}
