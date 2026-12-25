// SPDX-License-Identifier: GPL-3.0-only
//! MemoCtrl for Linux phones: notes on your self-hosted Memos server, on GTK4/libadwaita.

/// A test or debug hook from the environment (`MEMOCTRL_PAGE`, …): only in builds with the
/// `testhooks` feature; release builds neither read nor contain them.
#[macro_export]
macro_rules! hook {
    ($name:literal) => {{
        #[cfg(feature = "testhooks")]
        let v = std::env::var($name);
        #[cfg(not(feature = "testhooks"))]
        let v: Result<String, std::env::VarError> = Err(std::env::VarError::NotPresent);
        v
    }};
}

mod plain;
mod api;
mod nethost;
mod ntfyctrl;
mod bg;
mod data;
mod events;
mod i18n;
mod rt;
mod theme;
mod ui;
mod util;

use adw::prelude::*;
use gtk::{gio, glib};

pub const APP_ID: &str = "com.vknxworks.MemoCtrl";

/// MEMOCTRL_TEST=1: a separate instance for testing (its own app ID and keyring items; point
/// XDG_CONFIG_HOME, XDG_DATA_HOME and XDG_CACHE_HOME at a temporary folder too). It never
/// touches the MemoCtrl you use or its accounts.
pub fn test_mode() -> bool {
    static T: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *T.get_or_init(|| hook!("MEMOCTRL_TEST").is_ok())
}

/// The application ID (also the keyring items' "application" attribute).
pub fn app_id() -> &'static str {
    #[cfg(feature = "testhooks")]
    if test_mode() {
        return "com.vknxworks.MemoCtrl.Test";
    }
    APP_ID
}

/// The command that starts MemoCtrl at login: the installed ~/.local/bin/memoctrl when it's there
/// (never "/path (deleted)", which /proc/self/exe gives while an update replaces the binary).
pub fn exe_path() -> String {
    let installed = glib::home_dir().join(".local/bin/memoctrl");
    if installed.is_file() && !test_mode() {
        return installed.display().to_string();
    }
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "memoctrl".into());
    exe.strip_suffix(" (deleted)").unwrap_or(&exe).to_string()
}

thread_local! {
    static FEEDBACK: std::cell::RefCell<Option<gio::DBusProxy>> = const { std::cell::RefCell::new(None) };
}

/// A short tick through feedbackd (Android's haptic feedback: tab changes, switches). Does nothing
/// without feedbackd.
pub fn haptic(event: &'static str) {
    let have = FEEDBACK.with(|f| f.borrow().clone());
    let send = move |p: &gio::DBusProxy| {
        let hints = glib::VariantDict::new(None).end();
        p.call("TriggerFeedback", Some(&(app_id(), event, hints, -1i32).to_variant()), gio::DBusCallFlags::NONE, 1000, gio::Cancellable::NONE, |_| {});
    };
    match have {
        Some(p) => send(&p),
        None => {
            gio::DBusProxy::for_bus(gio::BusType::Session, gio::DBusProxyFlags::DO_NOT_LOAD_PROPERTIES | gio::DBusProxyFlags::DO_NOT_CONNECT_SIGNALS, None, "org.sigxcpu.Feedback", "/org/sigxcpu/Feedback", "org.sigxcpu.Feedback", gio::Cancellable::NONE, move |r| {
                if let Ok(p) = r {
                    send(&p);
                    FEEDBACK.with(|f| f.replace(Some(p)));
                }
            });
        }
    }
}

/// How long a keyring (Secret Service) call may take before giving up, instead of hanging the
/// window when the keyring is locked and its prompt never shows.
pub const KEYRING_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

/// The app's own folders are private to you (0700), whatever the files in them were made with:
/// other accounts on the phone, and anything that copies folders by their mode, stay out.
fn private_folders() {
    use std::os::unix::fs::PermissionsExt;
    for d in [glib::user_config_dir(), glib::user_data_dir(), glib::user_cache_dir()] {
        let d = d.join("memoctrl");
        if d.is_dir() {
            let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
        }
    }
}

fn main() -> glib::ExitCode {
    private_folders();
    data::guard::harden_process();
    data::lock::init();
    let _ = rt::rt();
    // "Forgot PIN?": what it started is finished before anything shows.
    data::reset::finish();
    // The app lock's state in the keyring and in the app's files are brought in line, off the start
    // path (it asks the keyring). A lock that was taken off by deleting a file comes back on.
    std::thread::spawn(|| {
        let settled = data::lock::reconcile();
        gtk::glib::MainContext::default().invoke(move || {
            data::prefs::repair();
            lock_settled(settled);
        });
    });
    gio::resources_register_include!("memoctrl.gresource").expect("bundled resources");
    let app = adw::Application::builder().application_id(app_id()).flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE).build();
    app.connect_startup(|app| {
        // The phone locks its screen or goes to sleep: MemoCtrl locks with it.
        data::guard::on_screen_lock(|| {
            if data::lock::enabled() {
                match ui::window::Window::current() {
                    Some(w) => w.show_lock(),
                    None => data::lock::lock(),
                }
            }
        });
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::IconTheme::for_display(&display).add_resource_path("/com/vknxworks/MemoCtrl/icons");
        }
        let p = data::prefs::load();
        #[cfg(feature = "testhooks")]
        ui::soak::font("MEMOCTRL_TEST_FONT");
        theme::init("/com/vknxworks/MemoCtrl", &p.theme, p.wallpaper_colour, p.reduce_transparency);
        let quit = gio::SimpleAction::new("quit", None);
        let a = app.clone();
        quit.connect_activate(move |_, _| a.quit());
        app.add_action(&quit);
        let show = gio::SimpleAction::new("show", None);
        let a = app.clone();
        show.connect_activate(move |_, _| activate(&a, true, None));
        app.add_action(&show);
        rt::rt().spawn(async {
            data::files::clean_cache();
            tokio::join!(data::certs::load(), data::accounts::load());
        });
        bg::start(app);
        data::openwith::apply(data::prefs::load().open_with);
    });
    app.connect_shutdown(|_| data::db::flush());
    // The .desktop action (Android's "New memo" shortcut) and files or text shared with MemoCtrl.
    app.connect_command_line(|app, cl| {
        let args: Vec<String> = cl.arguments().iter().skip(1).map(|a| a.to_string_lossy().to_string()).collect();
        let background = args.iter().any(|a| a == "--background");
        let mut pending = None;
        if args.iter().any(|a| a == "--new-memo") {
            pending = Some(ui::window::Pending::NewMemo);
        }
        let mut text = String::new();
        let mut files = vec![];
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            if a == "--share-text" {
                if let Some(t) = args.get(i + 1) {
                    text = t.clone();
                }
                i += 2;
                continue;
            }
            if !a.starts_with("--") {
                let f = if a.starts_with("file://") { gio::File::for_uri(a) } else { cl.create_file_for_arg(a) };
                if let Some(p) = f.path().filter(|p| p.is_file()) {
                    files.push(p);
                }
            }
            i += 1;
        }
        if !text.is_empty() || !files.is_empty() {
            pending = Some(ui::window::Pending::Share { text, files });
        }
        activate(app, !background, pending);
        glib::ExitCode::SUCCESS
    });
    let args: Vec<String> = std::env::args().collect();
    app.run_with_args(&args)
}

/// What the keyring said about the app lock.
pub fn lock_settled(s: data::lock::Settled) {
    use data::lock::Settled;
    match (s, ui::window::Window::current()) {
        (Settled::Nothing, _) => {}
        (Settled::TurnedOn, Some(w)) => {
            if !ui::lock::answered(&w) {
                w.show_lock();
            }
        }
        (Settled::TurnedOn, None) => data::lock::lock(),
        (Settled::Open, Some(w)) => {
            ui::lock::answered(&w);
        }
        // Started for the background sync.
        (Settled::Open, None) => {
            rt::rt().spawn(data::accounts::on_unlocked());
        }
    }
}

fn activate(app: &adw::Application, show: bool, pending: Option<ui::window::Pending>) {
    if let Some(w) = ui::window::Window::current() {
        if show {
            // Locked before it's on the screen again, not once it is.
            if data::lock::needs_unlock() {
                w.show_lock();
            }
            w.present();
        }
        if let Some(p) = pending {
            w.open(p);
        }
        return;
    }
    if !show {
        // Background only: no window until MemoCtrl is opened.
        return;
    }
    let win = ui::window::Window::new(app);
    win.present();
    win.start();
    if let Some(p) = pending {
        win.open(p);
    }
}
