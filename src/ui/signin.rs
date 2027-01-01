// SPDX-License-Identifier: GPL-3.0-only
//! Signing in (SignInScreen.kt): the server address, your username and password (MemoCtrl makes its own
//! access token and never keeps the password) or an access token, an optional account name and a
//! client certificate, or "Use without a server".

use std::rc::Rc;

use adw::prelude::*;

use crate::data::accounts::{self, Credentials, SignInError};
use crate::data::certs;
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::widgets::*;
use crate::ui::window::Window;

/// The keyring doesn't answer: the sign-in and the key of the memos are in it.
pub fn waiting() -> adw::NavigationPage {
    let p = crate::ui::widgets::empty("system-lock-screen-symbolic", t("Your memos can't be opened now"), t("This phone's keyring isn't answering, and it keeps the key to your memos and your sign-in. Nothing is lost: MemoCtrl goes on by itself when the keyring answers."));
    let b = gtk::Button::builder().label(t("Try again")).halign(gtk::Align::Center).css_classes(["pill", "suggested-action"]).build();
    b.connect_clicked(|_| crate::data::accounts::try_now());
    p.set_child(Some(&b));
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::builder().show_title(false).build());
    tv.set_content(Some(&p));
    adw::NavigationPage::builder().title("MemoCtrl").child(&tv).build()
}

pub fn page(win: &Window, adding: bool) -> adw::NavigationPage {
    let col = vbox(14);
    col.set_margin_start(24);
    col.set_margin_end(24);
    col.set_margin_top(16);
    col.set_margin_bottom(32);
    // The top row: a square back button when adding a server, then the "MemoCtrl" wordmark.
    let top = hbox(14);
    top.set_size_request(-1, 48);
    if adding {
        let back = gtk::Button::builder().icon_name("go-previous-symbolic").tooltip_text(t("Back")).css_classes(["square-button"]).valign(gtk::Align::Center).action_name("navigation.pop").build();
        top.append(&back);
    }
    top.append(&gtk::Label::builder().label("MemoCtrl").css_classes(["wordmark"]).xalign(0.0).valign(gtk::Align::Center).build());
    col.append(&top);
    let head = gtk::Label::builder().label(if adding { t("Add a server") } else { "MemoCtrl" }).css_classes(["signin-title"]).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).build();
    // (Its longest word stays whole at large text: the page was wider than the window.)
    crate::ui::fit::when_sized(&head, |l, width| word_fits(l, width - 48));
    col.append(&head);
    let gone = if adding { None } else { accounts::gone() };
    let about = match &gone {
        Some(a) => f("Your sign-in to {server} isn't in this phone's keyring any more. Sign in again.", &[("server", &a.host)]),
        None => t("Sign in to your Memos server with the address you'd open in a browser.").to_string(),
    };
    col.append(&label(&about, &["dim-label"]));

    let address = adw::EntryRow::builder().title(t("Server address")).input_purpose(gtk::InputPurpose::Url).build();
    crate::ui::hint::fits(&address);
    address.set_input_hints(gtk::InputHints::NO_SPELLCHECK | gtk::InputHints::LOWERCASE);
    let addr_box = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    addr_box.append(&address);
    col.append(&addr_box);
    let hint = label(t("memos.example.com"), &["caption", "dim-label"]);
    col.append(&hint);
    let warn = hbox(12);
    warn.add_css_class("http-warning");
    warn.append(&icon("channel-insecure-symbolic", 16, &["error-icon"]));
    warn.append(&label(t("Not encrypted (HTTP). Your password, access token and memos are sent in the clear. Fine on your home network, risky anywhere else."), &["caption", "dim-label"]));
    warn.set_visible(false);
    col.append(&warn);
    {
        let w = warn.clone();
        address.connect_changed(move |e| w.set_visible(e.text().trim().to_lowercase().starts_with("http://")));
    }

    // Password sign-in by default; an access token for SSO accounts or if you'd rather make one yourself.
    let mode = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).css_classes(["linked"]).homogeneous(true).build();
    let pw_tab = gtk::ToggleButton::builder().label(t("Password")).active(true).build();
    let tok_tab = gtk::ToggleButton::builder().label(t("Access token")).group(&pw_tab).build();
    mode.append(&pw_tab);
    mode.append(&tok_tab);
    crate::ui::fit::button(pw_tab.upcast_ref());
    crate::ui::fit::button(tok_tab.upcast_ref());
    for b in [&pw_tab, &tok_tab] {
        let Some(l) = b.child().and_downcast::<gtk::Label>() else { continue };
        let b = b.downgrade();
        crate::ui::fit::when_sized(&l, move |l, width| {
            let Some(b) = b.upgrade() else { return };
            let natural = |w: &gtk::Widget| w.measure(gtk::Orientation::Horizontal, -1).1;
            word_fits(l, (width - 48) / 2 - (natural(b.upcast_ref()) - natural(l.upcast_ref())));
        });
    }
    col.append(&mode);

    let creds = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    let username = adw::EntryRow::builder().title(t("Username")).build();
    crate::ui::hint::fits(&username);
    username.set_input_hints(gtk::InputHints::NO_SPELLCHECK | gtk::InputHints::LOWERCASE);
    // Kept in memory only for this screen; never saved.
    let password = adw::PasswordEntryRow::builder().title(t("Password")).build();
    crate::ui::hint::fits(&password);
    let token = adw::PasswordEntryRow::builder().title(t("Access token")).visible(false).build();
    crate::ui::hint::fits(&token);
    creds.append(&username);
    creds.append(&password);
    creds.append(&token);
    col.append(&creds);
    let note = label(t("Your password is only used to sign in. MemoCtrl then gets its own access token from your server and never keeps the password. You'll find the token under Settings > My account > Access tokens in Memos, and it's revoked when you sign out here."), &["caption", "dim-label"]);
    col.append(&note);
    {
        let (u, p, tk, note) = (username.clone(), password.clone(), token.clone(), note.clone());
        pw_tab.connect_toggled(move |b| {
            let pw = b.is_active();
            u.set_visible(pw);
            p.set_visible(pw);
            tk.set_visible(!pw);
            note.set_label(if pw { t("Your password is only used to sign in. MemoCtrl then gets its own access token from your server and never keeps the password. You'll find the token under Settings > My account > Access tokens in Memos, and it's revoked when you sign out here.") } else { t("For accounts that sign in with SSO, or if you'd rather make the token yourself: Memos > Settings > My account > Access tokens. Pick one that never expires.") });
        });
    }

    let label_row = adw::EntryRow::builder().title(t("Account name (optional)")).build();
    crate::ui::hint::fits(&label_row);
    if let Some(a) = &gone {
        address.set_text(&a.host);
        username.set_text(&a.username);
        label_row.set_text(&a.label);
    }
    let lb = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    lb.append(&label_row);
    let cert_row = adw::ActionRow::builder().title(t("Client certificate")).activatable(true).build();
    cert_row.add_prefix(&gtk::Image::from_icon_name("auth-smartcard-symbolic"));
    cert_row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    cert_row.set_subtitle(&match certs::selected_name() {
        Some(n) => f("Using \"{name}\"", &[("name", &n)]),
        None => t("Only if your server's proxy asks for one").into(),
    });
    lb.append(&cert_row);
    col.append(&lb);
    {
        let (w, cr) = (win.clone(), cert_row.clone());
        cert_row.connect_activated(move |_| {
            let cr2 = cr.clone();
            crate::ui::settings::pick_certificate(&w, Some(Rc::new(move |n: String| cr2.set_subtitle(&f("Using \"{name}\"", &[("name", &n)])))));
        });
    }

    let error = label("", &["error"]);
    error.set_visible(false);
    col.append(&error);
    let button = gtk::Button::builder().label(t("Sign in")).css_classes(["pill", "suggested-action"]).sensitive(false).build();
    let spinner = adw::Spinner::builder().visible(false).halign(gtk::Align::Center).build();
    spinner.set_size_request(28, 28);
    col.append(&button);
    col.append(&spinner);
    col.append(&label(t("The access token is stored encrypted on this phone and is only sent to your server. MemoCtrl works with Memos 0.21 and 0.25 to 26.11."), &["caption", "dim-label"]));

    // No server (yet): memos stay on the phone. Only offered when there isn't a local-only account already.
    let local_b = gtk::Button::builder().css_classes(["pill"]).visible(!accounts::accounts().iter().any(|a| a.is_local())).build();
    local_b.set_child(Some(&adw::ButtonContent::builder().icon_name("phone-symbolic").label(t("Use without a server")).build()));
    crate::ui::fit::button(&local_b);
    let local_note = label(t("Your memos, pictures and files are kept only on this phone. You can move them to a Memos server later."), &["caption", "dim-label"]);
    local_note.set_visible(local_b.is_visible());
    col.append(&local_b);
    col.append(&local_note);

    let can_submit = {
        let (a, u, p, tk, pw_tab, b) = (address.clone(), username.clone(), password.clone(), token.clone(), pw_tab.clone(), button.clone());
        move || {
            let ok = !a.text().trim().is_empty() && if pw_tab.is_active() { !u.text().trim().is_empty() && !p.text().is_empty() } else { !tk.text().trim().is_empty() };
            b.set_sensitive(ok);
            ok
        }
    };
    let can_submit = Rc::new(can_submit);
    for e in [address.upcast_ref::<adw::EntryRow>(), username.upcast_ref(), password.upcast_ref(), token.upcast_ref()] {
        let c = can_submit.clone();
        e.connect_changed(move |_| {
            c();
        });
    }
    {
        let c = can_submit.clone();
        pw_tab.connect_toggled(move |_| {
            c();
        });
    }

    let busy = {
        let (b, s, fields, lb) = (button.clone(), spinner.clone(), vec![addr_box.clone(), creds.clone()], lb.clone());
        let mode = mode.clone();
        move |on: bool| {
            b.set_visible(!on);
            s.set_visible(on);
            for f in &fields {
                f.set_sensitive(!on);
            }
            lb.set_sensitive(!on);
            mode.set_sensitive(!on);
        }
    };
    let busy = Rc::new(busy);
    let attempt_cell: Rc<std::cell::RefCell<Option<Rc<dyn Fn(String, bool)>>>> = Rc::new(std::cell::RefCell::new(None));
    let attempt: Rc<dyn Fn(String, bool)> = {
        let (w, u, p, tk, pw_tab, lbl, error, busy, address, me) = (win.clone(), username.clone(), password.clone(), token.clone(), pw_tab.clone(), label_row.clone(), error.clone(), busy.clone(), address.clone(), Rc::downgrade(&attempt_cell));
        Rc::new(move |target: String, allow_newer: bool| {
            busy(true);
            error.set_visible(false);
            let creds = if pw_tab.is_active() { Credentials::Password(u.text().to_string(), p.text().to_string()) } else { Credentials::Token(tk.text().to_string()) };
            let label_text = lbl.text().to_string();
            let (w, error, busy, p, tk, address, me) = (w.clone(), error.clone(), busy.clone(), p.clone(), tk.clone(), address.clone(), me.clone());
            rt::spawn_local(async move {
                let t2 = target.clone();
                let r = rt::run(async move { accounts::sign_in(&t2, creds, &label_text, allow_newer).await }).await;
                busy(false);
                let again = move |target: String, allow: bool| {
                    let f = me.upgrade().and_then(|c| c.borrow().clone());
                    if let Some(f) = f {
                        f(target, allow);
                    }
                };
                match r {
                    Ok(_) => {
                        p.set_text("");
                        tk.set_text("");
                        if let Some(h) = w.nav().find_page("home") {
                            w.nav().pop_to_page(&h);
                        }
                    }
                    Err(SignInError::Failed(e)) => {
                        error.set_label(&e.message());
                        error.set_visible(true);
                    }
                    Err(SignInError::HttpFallback(http)) => {
                        let d = adw::AlertDialog::new(Some(t("Use an unencrypted connection?")), Some(t("MemoCtrl couldn't connect to this server over HTTPS. It can try plain HTTP instead, but then your password or access token and your memos are sent unencrypted and anyone on the network can read them. Only do this on a network you trust.")));
                        d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Use HTTP"))]);
                        d.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
                        d.set_close_response("cancel");
                        let (error, address) = (error.clone(), address.clone());
                        d.connect_response(None, move |_, r| {
                            if r == "ok" {
                                address.set_text(&http);
                                again(http.clone(), false);
                            } else {
                                error.set_label(t("Couldn't connect securely (HTTPS)"));
                                error.set_visible(true);
                            }
                        });
                        d.present(Some(w.widget()));
                    }
                    Err(SignInError::Newer(v)) => {
                        let msg = f("This server runs Memos {version}, newer than MemoCtrl was made for ({supported}). Most things should work, but a newer version can change how memos are stored.", &[("version", &v), ("supported", &accounts::supported_text())]);
                        let d = adw::AlertDialog::new(Some(t("Newer Memos version")), Some(&msg));
                        d.connect_map(|d| crate::ui::widgets::whole_buttons(d.upcast_ref()));
                        d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Sign in anyway"))]);
                        d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
                        d.connect_response(Some("ok"), move |_, _| again(target.clone(), true));
                        d.present(Some(w.widget()));
                    }
                }
            });
        })
    };
    attempt_cell.replace(Some(attempt.clone()));
    let submit = {
        let (a, c, attempt) = (address.clone(), can_submit.clone(), attempt.clone());
        move || {
            if c() {
                attempt(a.text().to_string(), false);
            }
        }
    };
    let submit = Rc::new(submit);
    {
        let s = submit.clone();
        button.connect_clicked(move |_| s());
    }
    {
        let s = submit.clone();
        label_row.connect_entry_activated(move |_| s());
    }
    {
        let (s, tk) = (submit.clone(), token.clone());
        tk.connect_entry_activated(move |_| s());
    }
    {
        let (s, p) = (submit.clone(), password.clone());
        p.connect_entry_activated(move |_| s());
    }
    {
        let (w, busy, error) = (win.clone(), busy.clone(), error.clone());
        local_b.connect_clicked(move |_| {
            busy(true);
            let (w, busy, _error) = (w.clone(), busy.clone(), error.clone());
            rt::spawn_local(async move {
                rt::run(accounts::use_without_server()).await;
                busy(false);
                if let Some(h) = w.nav().find_page("home") {
                    w.nav().pop_to_page(&h);
                }
            });
        });
    }
    // For checking the sign-in on a device against a test server: MEMOCTRL_TEST_SIGNIN=address|user|password.
    if let Ok(v) = crate::hook!("MEMOCTRL_TEST_SIGNIN") {
        #[cfg(feature = "testhooks")]
        unsafe { std::env::remove_var("MEMOCTRL_TEST_SIGNIN") };
        let parts: Vec<String> = v.splitn(3, '|').map(str::to_string).collect();
        if v == "local" {
            // MEMOCTRL_TEST_SIGNIN=local: "Use without a server".
            let l = local_b.clone();
            gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || l.emit_clicked());
        } else if parts.len() == 3 {
            address.set_text(&parts[0]);
            username.set_text(&parts[1]);
            password.set_text(&parts[2]);
            let s = submit.clone();
            gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || s());
        }
    }
    let clamp = adw::Clamp::builder().maximum_size(460).child(&col).build();
    let sc = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&clamp).build();
    let tv = adw::ToolbarView::new();
    tv.set_content(Some(&sc));
    adw::NavigationPage::builder().title(if adding { t("Add a server") } else { "MemoCtrl" }).child(&tv).build()
}
