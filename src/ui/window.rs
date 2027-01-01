// SPDX-License-Identifier: GPL-3.0-only
//! The window (MainActivity.kt, AppRoot.kt): navigation, toasts, what to show (loading, sign-in, the
//! tabs), the app lock, and shares and shortcuts from outside.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::i18n::t;
use crate::data::{accounts, lock};
use crate::events::Event;
use crate::rt;

/// Something another app or a shortcut asked MemoCtrl to open.
#[derive(Clone, Debug)]
pub enum Pending {
    NewMemo,
    Share { text: String, files: Vec<PathBuf> },
}

type Listener = (Event, Box<dyn Fn() -> bool>);

#[derive(Clone)]
pub struct Window(Rc<Inner>);

struct Inner {
    win: adw::ApplicationWindow,
    nav: adw::NavigationView,
    toasts: adw::ToastOverlay,
    listeners: RefCell<Vec<Listener>>,
    /// What the main page was built for: (ready, active account key).
    shown: RefCell<Option<(bool, bool, Option<String>)>>,
    pending: RefCell<Option<Pending>>,
    /// From unlocking until the old dialogs are closed: one that opens in between would go with them.
    unlocking: Cell<bool>,
    /// The editor keeps what was typed when the app lock closes it.
    before_lock: RefCell<Option<Rc<dyn Fn()>>>,
    select_tab: RefCell<Option<Rc<dyn Fn(&str)>>>,
    db_queued: Cell<bool>,
}

thread_local! {
    static CURRENT: RefCell<Option<Window>> = const { RefCell::new(None) };
    static SECOND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Window {
    pub fn new(app: &adw::Application) -> Self {
        let nav = adw::NavigationView::new();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&nav));
        let win = adw::ApplicationWindow::builder().application(app).title("MemoCtrl").default_width(400).default_height(800).width_request(360).height_request(120).build();
        crate::ui::cover::install(&win, &toasts);
        rt::watch_touch(&win);
        // No text field takes the focus by itself (that pops up the phone's keyboard when a page
        // or tab opens): only after you touch the window or use its keys.
        {
            let touched = std::rc::Rc::new(std::cell::Cell::new(false));
            let click = gtk::GestureClick::new();
            click.set_propagation_phase(gtk::PropagationPhase::Capture);
            let t = touched.clone();
            click.connect_pressed(move |_, _, _, _| t.set(true));
            win.add_controller(click);
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            let t = touched.clone();
            keys.connect_key_pressed(move |_, _, _, _| {
                t.set(true);
                gtk::glib::Propagation::Proceed
            });
            win.add_controller(keys);
            win.connect_focus_widget_notify(move |w| {
                if !touched.get() && w.visible_dialog().is_none() && gtk::prelude::GtkWindowExt::focus(w).is_some_and(|f| f.is::<gtk::Text>()) {
                    gtk::prelude::GtkWindowExt::set_focus(w, None::<&gtk::Widget>);
                }
            });
        }
        // Typing in a question goes on when the window gets lower or is turned (calm.rs).
        crate::ui::calm::dialogs(&win);
        crate::ui::inview::pages(&win);
        // Closed screens are freed (release.rs).
        crate::ui::release::watch(&win, &nav);
        crate::ui::touchtext::install(&win);
        win.connect_close_request(|w| {
            // (What was typed in an open editor, as when the lock comes on.)
            if let Some(me) = Window::current() {
                me.run_before_lock();
            }
            crate::data::db::flush();
            if crate::bg::wanted() {
                // Background sync keeps running; the app locks.
                lock::lock();
                crate::bg::set_foreground(false);
                w.set_visible(false);
                glib::Propagation::Stop
            } else {
                CURRENT.with(|c| c.replace(None));
                glib::Propagation::Proceed
            }
        });
        win.connect_is_active_notify(|w| {
            let Some(me) = Window::current() else { return };
            if !w.is_active() {
                lock::left_app();
                crate::bg::set_foreground(false);
                crate::data::db::flush();
            } else {
                accounts::try_now();
                if lock::needs_unlock() {
                    me.show_lock();
                    lock::here();
                    return;
                }
                lock::here();
                crate::bg::set_foreground(true);
                // A sync every time you come back to the app.
                accounts::sync_in_background();
                me.tell_second();
            }
        });
        win.connect_visible_dialog_notify(|_| {
            if let Some(me) = Window::current() {
                me.tell_second();
            }
        });
        let this = Self(Rc::new(Inner {
            win,
            nav,
            toasts,
            listeners: RefCell::new(vec![]),
            shown: RefCell::new(None),
            pending: RefCell::new(None),
            unlocking: Cell::new(false),
            before_lock: RefCell::new(None),
            select_tab: RefCell::new(None),
            db_queued: Cell::new(false),
        }));
        CURRENT.with(|c| c.replace(Some(this.clone())));
        this.listen_events();
        this
    }

    pub fn current() -> Option<Window> {
        CURRENT.with(|c| c.borrow().clone())
    }
    /// Calls `f` each time the window comes on the screen after it was closed.
    pub fn on_show(&self, f: fn()) {
        self.0.win.connect_show(move |_| f());
    }
    pub fn present(&self) {
        self.0.win.present();
    }
    pub fn widget(&self) -> &adw::ApplicationWindow {
        &self.0.win
    }
    pub fn nav(&self) -> &adw::NavigationView {
        &self.0.nav
    }
    pub fn push(&self, p: &adw::NavigationPage) {
        self.0.nav.push(p);
    }
    pub fn pop(&self) {
        self.0.nav.pop();
    }
    /// Messages sit above the floating tab bar while the tabs show, not on it.
    fn lift_toasts(&self) {
        let home = self.0.nav.visible_page().and_then(|p| p.tag()).is_some_and(|t| t == "home");
        // Where the New memo button floats above the bar, the message goes above that too.
        let fab = home && FAB_SHOWN.with(|f| f.get());
        for (class, on) in [("above-bar", home && !fab), ("above-fab", fab)] {
            if on {
                self.0.toasts.add_css_class(class);
            } else {
                self.0.toasts.remove_css_class(class);
            }
        }
    }
    pub fn toast(&self, t: &str) {
        self.lift_toasts();
        let (win, text, at, again) = (self.0.win.clone(), t.to_string(), lock::locks(), Cell::new(false));
        crate::ui::says::say(&self.0.win, &self.0.toasts, move || {
            let toast = message(&text, win.width());
            // Made again: its sheet closed. When the app was locked since, the message ends there too.
            if again.replace(true) && lock::locks() != at {
                let toast = toast.clone();
                glib::idle_add_local_once(move || toast.dismiss());
            }
            toast
        });
    }
    pub fn set_before_lock(&self, f: Option<Rc<dyn Fn()>>) {
        self.0.before_lock.replace(f);
    }
    fn run_before_lock(&self) {
        let f = self.0.before_lock.borrow().clone();
        if let Some(f) = f {
            f();
        }
    }
    pub fn set_select_tab(&self, f: Rc<dyn Fn(&str)>) {
        self.0.select_tab.replace(Some(f));
    }
    /// Shows that tab (test builds' long runs).
    #[cfg(feature = "testhooks")]
    pub fn select_tab(&self, name: &str) {
        let f = self.0.select_tab.borrow().clone();
        if let Some(f) = f {
            f(name);
        }
    }
    // ---------- Changes ----------

    /// [f] runs on every [event] while [w] is alive.
    pub fn on(&self, event: Event, w: &impl IsA<gtk::Widget>, f: impl Fn() + 'static) {
        let weak = w.downgrade();
        // `w` keeps `f` (it goes with w's screen, release.rs); the list only a weak reference (a list
        // holding `f` kept everything it captured, usually w's whole screen, for as long as the app ran).
        let f: Rc<dyn Fn()> = Rc::new(f);
        let f = crate::ui::release::tie(w, f);
        self.0.listeners.borrow_mut().push((
            event,
            Box::new(move || {
                let Some(f) = f.upgrade().filter(|_| weak.upgrade().is_some()) else { return false };
                f();
                true
            }),
        ));
    }

    fn dispatch(&self, e: Event) {
        let list = std::mem::take(&mut *self.0.listeners.borrow_mut());
        let mut kept = vec![];
        for (ev, f) in list {
            if ev != e || f() {
                kept.push((ev, f));
            }
        }
        let mut cur = self.0.listeners.borrow_mut();
        kept.append(&mut cur);
        *cur = kept;
    }

    fn listen_events(&self) {
        let rx = crate::events::receiver();
        let weak = Rc::downgrade(&self.0);
        rt::spawn_local(async move {
            while let Ok(e) = rx.recv().await {
                let Some(inner) = weak.upgrade() else { break };
                let me = Window(inner);
                match e {
                    Event::Db => {
                        // Lists reload once for a burst of writes.
                        if !me.0.db_queued.replace(true) {
                            let me2 = me.clone();
                            rt::spawn_local(async move {
                                glib::timeout_future(std::time::Duration::from_millis(80)).await;
                                rt::finger_up().await;
                                me2.0.db_queued.set(false);
                                me2.dispatch(Event::Db);
                            });
                        }
                    }
                    Event::Session => {
                        crate::bg::live_refresh();
                        me.session_changed();
                        me.dispatch(Event::Session);
                    }
                    Event::Second => {
                        SECOND.set(true);
                        me.tell_second();
                    }
                    other => me.dispatch(other),
                }
            }
        });
    }

    // ---------- Pages ----------

    pub fn start(&self) {
        if lock::needs_unlock() {
            lock::lock();
        }
        if lock::enabled() && lock::is_locked() {
            self.show_lock();
        } else {
            self.show_main();
        }
        let me = self.clone();
        crate::saved::on_failure(move || {
            let now = me.widget().is_visible() && !(crate::data::lock::enabled() && crate::data::lock::is_locked());
            if now {
                me.toast(crate::i18n::t("This couldn't be saved. Is this phone's storage full?"));
            }
            now
        });
        crate::saved::later();
        crate::bg::set_foreground(true);
    }

    /// Whether there's something to show, and the account that is open.
    fn state() -> (bool, bool, Option<String>) {
        (accounts::ready(), accounts::silent(), accounts::active().map(|s| s.account.key()))
    }

    fn session_changed(&self) {
        if lock::is_locked() {
            return;
        }
        if self.0.shown.borrow().as_ref() != Some(&Self::state()) {
            self.show_main();
        }
    }

    /// Loading, sign-in when there's no account, else the tabs.
    pub fn show_main(&self) {
        let state = Self::state();
        self.0.shown.replace(Some(state.clone()));
        self.0.listeners.borrow_mut().clear();
        self.0.select_tab.replace(None);
        self.0.before_lock.replace(None);
        let page = match &state {
            (false, false, _) => adw::NavigationPage::builder().title("MemoCtrl").child(&crate::ui::widgets::loading_view()).build(),
            // The keyring doesn't answer: never the sign-in page, as you're not signed out.
            (_, true, None) => crate::ui::signin::waiting(),
            (_, _, None) => crate::ui::signin::page(self, false),
            (_, _, Some(_)) => {
                // A first sync for this account; later ones happen whenever the app comes back.
                accounts::sync_in_background();
                crate::ui::home::page(self)
            }
        };
        self.0.nav.replace(&[page]);
        if state.0 && !state.1 {
            self.tell_unread();
        }
        if state.2.is_some() {
            self.run_pending();
        }
    }

    /// Something on the phone couldn't be read: said once (the files are kept, data/intact.rs).
    fn tell_unread(&self) {
        use crate::data::intact::{complete, take_notice};
        let (data, config) = (glib::user_data_dir().join("memoctrl"), glib::user_config_dir().join("memoctrl"));
        // (Not behind the lock: what is open there closes when you unlock, and this is said only once.)
        if lock::is_locked() || self.0.unlocking.get() {
            return;
        }
        // (Both notes are taken.)
        if !(take_notice(&data) | take_notice(&config)) {
            return;
        }
        let mut text = vec![];
        if lock::lost() {
            text.push(t("The app lock's file was damaged, so the app lock is off now. Set a PIN again to turn it on."));
        }
        if !complete(&data.join("memos.json")) || !complete(&data.join("drafts.json")) {
            text.push(t("Some memos or drafts on this phone couldn't be read. Nothing is deleted because of that on your server."));
        }
        if !complete(&config.join("settings.json")) || !complete(&config.join("accounts.json")) {
            text.push(t("Some settings or saved accounts on this phone couldn't be read. Those settings are as they were at first, and you may have to sign in again."));
        }
        if text.is_empty() {
            return;
        }
        text.push(t("MemoCtrl keeps what it couldn't read until you sign out."));
        let d = adw::AlertDialog::new(Some(t("Something couldn't be read")), Some(&text.join("\n\n")));
        d.add_response("ok", t("OK"));
        d.present(Some(&self.0.win));
    }

    pub fn show_lock(&self) {
        if crate::ui::cover::shown(&self.0.win) {
            return;
        }
        self.run_before_lock();
        // (The lock isn't a page: a memo's page doesn't stop its sound by itself.)
        crate::ui::attachments::stop_audio();
        lock::lock();
        crate::bg::set_foreground(false);
        // (Nobody signed in: there's nothing to open anew, and the address you were typing stays.)
        let signed_out = self.0.shown.borrow().as_ref() == Some(&(true, false, None));
        if !signed_out {
            self.0.shown.replace(None);
        }
        crate::ui::lock::lock_screen(self);
    }

    /// Another device's text became a second memo: told once, when you can see it. Not over the lock, and not
    /// while another app or a dialog is in front (the lock itself only comes on when you return).
    fn tell_second(&self) {
        if !lock::is_locked() && self.0.win.is_active() && self.0.win.visible_dialog().is_none() && SECOND.replace(false) {
            self.toast(t("Changed on another device too. That text is now a second memo."));
        }
    }

    /// After unlocking: the logins are opened again, then the main page follows.
    pub fn unlocked(&self) {
        let w = self.clone();
        self.0.unlocking.set(true);
        rt::spawn_local(async move {
            rt::run(accounts::on_unlocked()).await;
            crate::bg::set_foreground(w.0.win.is_active());
            // The pages are made again with the account opened anew. What was asked on an old one could
            // no longer be done, so those questions go, unanswered; a saved view being written stays.
            for d in w.0.win.dialogs().iter::<adw::Dialog>().flatten().filter(|d| d.widget_name() != "saved-view").collect::<Vec<_>>() {
                d.set_visible(false);
                d.force_close();
            }
            w.0.unlocking.set(false);
            w.session_changed();
            w.tell_unread();
            w.tell_second();
        });
    }

    /// A share or shortcut: opened once MemoCtrl is unlocked and signed in.
    pub fn open(&self, p: Pending) {
        self.0.pending.replace(Some(p));
        if !lock::is_locked() && accounts::active().is_some() {
            self.run_pending();
        }
    }

    fn run_pending(&self) {
        if lock::is_locked() || accounts::active().is_none() {
            return;
        }
        let Some(p) = self.0.pending.borrow_mut().take() else { return };
        let w = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            if let Some(h) = w.0.nav.find_page("home") {
                w.0.nav.pop_to_page(&h);
            }
            match p {
                Pending::NewMemo => crate::ui::editor::open(&w, crate::ui::editor::Start::New(None)),
                Pending::Share { text, files } => crate::ui::editor::open(&w, crate::ui::editor::Start::Share(text, files)),
            }
        });
    }
}

thread_local! {
    /// The floating New memo button is on screen.
    static FAB_SHOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The floating New memo button came on screen or left it (messages keep clear of it).
pub fn fab_shown(on: bool) {
    FAB_SHOWN.with(|f| f.set(on));
}

/// A message: long text on several lines, never wider than the screen.
fn message(t: &str, width: i32) -> adw::Toast {
    let toast = adw::Toast::new("");
    // (The picture viewer is narrower than the page.)
    toast.set_custom_title(Some(&message_label(t, width, 26)));
    toast.set_timeout(4);
    toast
}

/// A message's words: a long text wraps instead of being cut off at the edge. No more characters a line than there is
/// room for beside the close button, in a narrow window or with large text, or the message is measured too low for its
/// lines and the first and last line are cut off. `width`: the window's, `most`: characters a line at most.
fn message_label(text: &str, width: i32, most: i32) -> gtk::Label {
    let label = gtk::Label::builder().label(text).wrap_mode(gtk::pango::WrapMode::WordChar).justify(gtk::Justification::Center).build();
    let m = label.pango_context().metrics(None, None);
    let letter = m.approximate_char_width().max(m.approximate_digit_width()).max(1) as f64 / gtk::pango::SCALE as f64;
    let fit = |beside: i32| ((if width == 0 { 360 } else { width } - beside) as f64 / letter) as i32;
    let chars = fit(136).clamp(8, most);
    // (But as many as its longest word has, up to 19: a word stays whole where there is room.)
    let chars = text.split_whitespace().map(|w| w.chars().count() as i32).max().unwrap_or(0).min(19).min(fit(96)).max(chars);
    label.set_wrap(text.chars().count() as i32 > chars);
    label.set_max_width_chars(chars);
    label
}
