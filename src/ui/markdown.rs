// SPDX-License-Identifier: GPL-3.0-only
//! Shows memo text (Markdown.kt): GitHub-flavoured Markdown with tappable #tags, task checkboxes,
//! links, code, quotes, tables and pictures. Pictures from other websites only load with "Load pictures
//! from other websites" on; until then they show as a link.

use std::ops::Range;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Parser, Tag, TagEnd};

use crate::data::markdown::{bare_links, options};
use crate::i18n::{f, t};
use crate::ui::widgets::*;

/// What tapping things inside a memo does.
#[derive(Clone, Default)]
pub struct Actions {
    /// A task box was ticked (true) or unticked at this byte range of the text. None: read-only boxes.
    pub on_checkbox: Option<Rc<dyn Fn(bool, Range<usize>)>>,
    pub on_tag: Option<Rc<dyn Fn(String)>>,
}

struct Ctx<'a> {
    src: &'a str,
    server: Option<String>,
    actions: Actions,
    selectable: bool,
    small: bool,
    events: Vec<(Event<'a>, Range<usize>)>,
    pos: usize,
}

/// Renders [text] as widgets. [server] resolves relative picture paths and decides which pictures
/// count as coming from another website.
pub fn render(text: &str, server: Option<&str>, actions: Actions, selectable: bool) -> gtk::Box {
    render_with(text, server, actions, selectable, false)
}

pub fn render_with(text: &str, server: Option<&str>, actions: Actions, selectable: bool, small: bool) -> gtk::Box {
    let events: Vec<(Event, Range<usize>)> = Parser::new_ext(text, options()).into_offset_iter().collect();
    let mut cx = Ctx { src: text, server: server.map(str::to_string).filter(|s| s != crate::api::LOCAL_HOST), actions, selectable, small, events, pos: 0 };
    let root = vbox(8);
    blocks(&mut cx, &root, None);
    root
}

/// Reads blocks into [into] until the end of [until] (or the end of the text).
fn blocks(cx: &mut Ctx, into: &gtk::Box, until: Option<TagEnd>) {
    let mut inline = Inline::default();
    while cx.pos < cx.events.len() {
        let (ev, range) = cx.events[cx.pos].clone();
        cx.pos += 1;
        match ev {
            Event::End(end) if Some(end) == until => {
                inline.flush(cx, into, None);
                return;
            }
            Event::Start(Tag::Paragraph) => {
                inline.flush(cx, into, None);
                let mut p = Inline::default();
                read_inline(cx, &mut p, into, TagEnd::Paragraph);
                p.flush(cx, into, None);
            }
            Event::Start(Tag::Heading { level, .. }) => {
                inline.flush(cx, into, None);
                let mut p = Inline::default();
                let end = TagEnd::Heading(level);
                read_inline(cx, &mut p, into, end);
                let class = match level {
                    HeadingLevel::H1 => "md-h1",
                    HeadingLevel::H2 => "md-h2",
                    _ => "md-h3",
                };
                p.flush(cx, into, Some(class));
            }
            Event::Start(Tag::BlockQuote(_)) => {
                inline.flush(cx, into, None);
                let q = vbox(6);
                q.add_css_class("md-quote");
                blocks(cx, &q, Some(TagEnd::BlockQuote(None)));
                into.append(&q);
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                inline.flush(cx, into, None);
                let mut code = String::new();
                while cx.pos < cx.events.len() {
                    let (e, _) = cx.events[cx.pos].clone();
                    cx.pos += 1;
                    match e {
                        Event::Text(s) => code.push_str(&s),
                        Event::End(TagEnd::CodeBlock) => break,
                        _ => {}
                    }
                }
                let _ = matches!(kind, CodeBlockKind::Fenced(_));
                let l = gtk::Label::builder().label(code.trim_end_matches('\n')).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).selectable(true).css_classes(["md-code"]).build();
                into.append(&l);
            }
            Event::Start(Tag::List(start)) => {
                inline.flush(cx, into, None);
                let list = vbox(4);
                let ordered = start.is_some();
                let mut n = start.unwrap_or(1);
                while cx.pos < cx.events.len() {
                    let (e, _) = cx.events[cx.pos].clone();
                    match e {
                        Event::Start(Tag::Item) => {
                            cx.pos += 1;
                            list.append(&item(cx, ordered, n));
                            n += 1;
                        }
                        Event::End(TagEnd::List(_)) => {
                            cx.pos += 1;
                            break;
                        }
                        _ => cx.pos += 1,
                    }
                }
                into.append(&list);
            }
            Event::Start(Tag::Table(aligns)) => {
                inline.flush(cx, into, None);
                into.append(&table(cx, aligns));
            }
            Event::Rule => {
                inline.flush(cx, into, None);
                let r = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                r.add_css_class("md-hr");
                into.append(&r);
            }
            Event::Start(Tag::HtmlBlock) => {
                inline.flush(cx, into, None);
                let mut html = String::new();
                while cx.pos < cx.events.len() {
                    let (e, _) = cx.events[cx.pos].clone();
                    cx.pos += 1;
                    match e {
                        Event::Html(s) | Event::Text(s) => html.push_str(&s),
                        Event::End(TagEnd::HtmlBlock) => break,
                        _ => {}
                    }
                }
                let l = label(html.trim_end(), &["md-p"]);
                l.set_selectable(cx.selectable);
                into.append(&l);
            }
            Event::TaskListMarker(checked) => {
                // Handled by the list item.
                let _ = (checked, range);
            }
            Event::End(_) => {}
            // Inline content straight in a block (a tight list item).
            other => {
                cx.pos -= 1;
                let _ = other;
                read_inline_one(cx, &mut inline, into);
            }
        }
    }
    inline.flush(cx, into, None);
}

fn item(cx: &mut Ctx, ordered: bool, n: u64) -> gtk::Widget {
    let row = hbox(8);
    let content = vbox(4);
    content.set_hexpand(true);
    // A task box comes first in the item.
    let mut marker: gtk::Widget = label(&if ordered { format!("{n}.") } else { "•".to_string() }, &["md-p"]).upcast();
    if let Some((Event::TaskListMarker(checked), range)) = cx.events.get(cx.pos).cloned() {
        cx.pos += 1;
        let cb = gtk::CheckButton::builder().active(checked).valign(gtk::Align::Start).build();
        match cx.actions.on_checkbox.clone() {
            Some(on) => {
                // The "[ ]" in the text: the box, wherever the parser's range starts.
                let start = cx.src[range.start..].find('[').map(|i| range.start + i).unwrap_or(range.start);
                let r = start..(start + 3).min(cx.src.len());
                cb.connect_toggled(move |b| on(b.is_active(), r.clone()));
            }
            None => {
                // Without something to do on a tap, the box shows as read-only.
                cb.set_sensitive(false);
            }
        }
        // In the middle of the first line, whatever the text size: as high as a line, the box in its centre.
        let line = gtk::Box::builder().valign(gtk::Align::Start).build();
        cb.set_valign(gtk::Align::Center);
        cb.set_vexpand(true);
        let strut = label("", &["md-p"]);
        line.append(&cb);
        line.append(&strut);
        // (The box's own wish to fill the height stays in the line: else the items share the whole page.)
        line.set_vexpand(false);
        marker = line.upcast();
    } else if let Some(m) = marker.downcast_ref::<gtk::Label>() {
        m.set_valign(gtk::Align::Start);
        m.set_xalign(1.0);
        m.set_width_chars(2);
    }
    row.append(&marker);
    blocks(cx, &content, Some(TagEnd::Item));
    row.append(&content);
    row.upcast()
}

fn table(cx: &mut Ctx, aligns: Vec<Alignment>) -> gtk::Widget {
    let grid = gtk::Grid::builder().column_spacing(0).row_spacing(0).css_classes(["md-table"]).build();
    let (mut r, mut c) = (0, 0);
    let mut head = false;
    while cx.pos < cx.events.len() {
        let (e, _) = cx.events[cx.pos].clone();
        cx.pos += 1;
        match e {
            Event::Start(Tag::TableHead) => {
                head = true;
                c = 0;
            }
            Event::End(TagEnd::TableHead) => {
                head = false;
                r += 1;
            }
            Event::Start(Tag::TableRow) => c = 0,
            Event::End(TagEnd::TableRow) => r += 1,
            Event::Start(Tag::TableCell) => {
                let cell = vbox(0);
                cell.add_css_class("md-cell");
                let mut p = Inline::default();
                read_inline(cx, &mut p, &cell, TagEnd::TableCell);
                p.flush(cx, &cell, if head { Some("md-head") } else { None });
                if let Some(l) = cell.first_child().and_then(|w| w.downcast::<gtk::Label>().ok()) {
                    l.set_xalign(match aligns.get(c as usize) {
                        Some(Alignment::Center) => 0.5,
                        Some(Alignment::Right) => 1.0,
                        _ => 0.0,
                    });
                }
                grid.attach(&cell, c, r, 1, 1);
                c += 1;
            }
            Event::End(TagEnd::Table) => break,
            _ => {}
        }
    }
    let sc = gtk::ScrolledWindow::builder().child(&grid).vscrollbar_policy(gtk::PolicyType::Never).hscrollbar_policy(gtk::PolicyType::Automatic).propagate_natural_height(true).build();
    sc.upcast()
}

/// Pango markup for a run of inline text.
#[derive(Default)]
struct Inline {
    markup: String,
    any: bool,
}

impl Inline {
    fn flush(&mut self, cx: &Ctx, into: &gtk::Box, class: Option<&str>) {
        if !self.any {
            self.markup.clear();
            return;
        }
        let text = std::mem::take(&mut self.markup);
        self.any = false;
        let trimmed = text.trim_matches('\n');
        if trimmed.trim().is_empty() {
            return;
        }
        let l = gtk::Label::builder().use_markup(true).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(0.0).selectable(cx.selectable).build();
        l.set_markup(trimmed);
        l.add_css_class("md-p");
        if cx.small {
            l.add_css_class("body-small");
        }
        if let Some(c) = class {
            l.add_css_class(c);
        }
        let on_tag = cx.actions.on_tag.clone();
        l.connect_activate_link(move |lbl, uri| {
            if let Some(tag) = uri.strip_prefix("memoctrl-tag:") {
                if let Some(f) = &on_tag {
                    f(glib::Uri::unescape_string(tag, None::<&str>).map(|s| s.to_string()).unwrap_or(tag.to_string()));
                }
                return glib::Propagation::Stop;
            }
            open_link(lbl, uri);
            glib::Propagation::Stop
        });
        if cx.selectable {
            // A selectable label selects all of itself when it gets focus; don't.
            l.connect_has_focus_notify(|l| {
                if l.has_focus() {
                    l.select_region(0, 0);
                }
            });
        }
        crate::ui::links::free(&l);
        into.append(&l);
    }
    fn push(&mut self, s: &str) {
        self.markup.push_str(s);
        self.any = true;
    }
}

/// Opens a web or mail link in another app; a toast when it's another kind of link.
pub fn open_link(w: &impl IsA<gtk::Widget>, uri: &str) {
    let lower = uri.to_ascii_lowercase();
    let target = if lower.starts_with("www.") { format!("https://{uri}") } else { uri.to_string() };
    let l = target.to_ascii_lowercase();
    if !(l.starts_with("https://") || l.starts_with("http://") || l.starts_with("mailto:")) {
        if let Some(win) = crate::ui::window::Window::current() {
            win.toast(t("Can't open this kind of link"));
        }
        return;
    }
    if let Some(win) = w.root().and_then(|r| r.downcast::<gtk::Window>().ok()) {
        open_uri(&win, &target);
    }
}

fn esc(s: &str) -> String {
    glib::markup_escape_text(s).to_string()
}

/// Text with bare web addresses and #tags made tappable (only outside code and links).
fn text_markup(s: &str) -> String {
    let links = bare_links(s);
    let mut out = String::new();
    let mut pos = 0;
    let push_tags = |out: &mut String, part: &str| {
        let mut last = 0;
        let b = part.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'#' {
                let mut end = i + 1;
                for (k, c) in part[i + 1..].char_indices() {
                    if c.is_whitespace() || c == '#' {
                        break;
                    }
                    end = i + 1 + k + c.len_utf8();
                }
                if end > i + 1 {
                    out.push_str(&esc(&part[last..i]));
                    let name = &part[i + 1..end];
                    out.push_str(&format!("<a href=\"memoctrl-tag:{}\">#{}</a>", esc(&glib::Uri::escape_string(name, None, true)), esc(name)));
                    last = end;
                    i = end;
                    continue;
                }
            }
            i += 1;
        }
        out.push_str(&esc(&part[last..]));
    };
    for (r, target) in links {
        push_tags(&mut out, &s[pos..r.start]);
        out.push_str(&format!("<a href=\"{}\">{}</a>", esc(&target), esc(&s[r.clone()])));
        pos = r.end;
    }
    push_tags(&mut out, &s[pos..]);
    out
}

fn read_inline(cx: &mut Ctx, p: &mut Inline, into: &gtk::Box, until: TagEnd) {
    while cx.pos < cx.events.len() {
        if let (Event::End(e), _) = &cx.events[cx.pos] {
            if *e == until {
                cx.pos += 1;
                return;
            }
        }
        read_inline_one(cx, p, into);
    }
}

/// One inline event into [p]; pictures break the text and go into [into].
fn read_inline_one(cx: &mut Ctx, p: &mut Inline, into: &gtk::Box) {
    let (ev, _) = cx.events[cx.pos].clone();
    cx.pos += 1;
    match ev {
        Event::Text(s) => p.push(&text_markup(&s)),
        Event::Code(s) => p.push(&format!("<tt>{}</tt>", esc(&s))),
        Event::SoftBreak | Event::HardBreak => p.push("\n"),
        Event::Html(s) | Event::InlineHtml(s) => p.push(&esc(&s)),
        Event::Start(Tag::Emphasis) => p.push("<i>"),
        Event::End(TagEnd::Emphasis) => p.push("</i>"),
        Event::Start(Tag::Strong) => p.push("<b>"),
        Event::End(TagEnd::Strong) => p.push("</b>"),
        Event::Start(Tag::Strikethrough) => p.push("<s>"),
        Event::End(TagEnd::Strikethrough) => p.push("</s>"),
        Event::Start(Tag::Link { dest_url, .. }) => {
            // The link's text, without turning tags or addresses in it into links of their own.
            let mut text = String::new();
            while cx.pos < cx.events.len() {
                let (e, _) = cx.events[cx.pos].clone();
                cx.pos += 1;
                match e {
                    Event::Text(s) | Event::Code(s) => text.push_str(&s),
                    Event::End(TagEnd::Link) => break,
                    _ => {}
                }
            }
            let url = resolve(&dest_url, cx.server.as_deref());
            p.push(&format!("<a href=\"{}\">{}</a>", esc(&url), esc(if text.is_empty() { &url } else { &text })));
        }
        Event::Start(Tag::Image { dest_url, .. }) => {
            let mut alt = String::new();
            while cx.pos < cx.events.len() {
                let (e, _) = cx.events[cx.pos].clone();
                cx.pos += 1;
                match e {
                    Event::Text(s) => alt.push_str(&s),
                    Event::End(TagEnd::Image) => break,
                    _ => {}
                }
            }
            p.flush(cx, into, None);
            into.append(&image(cx, &dest_url, &alt));
        }
        Event::TaskListMarker(c) => p.push(if c { "☑ " } else { "☐ " }),
        Event::FootnoteReference(s) => p.push(&esc(&s)),
        _ => {}
    }
}

fn resolve(link: &str, server: Option<&str>) -> String {
    if crate::api::is_web(link) || link.contains(':') {
        return link.to_string();
    }
    match server.and_then(|s| reqwest::Url::parse(s).ok()) {
        Some(base) => base.join(link).map(|u| u.to_string()).unwrap_or(link.to_string()),
        None => link.to_string(),
    }
}

/// True for a web address on another site than the Memos server (or any web address without a server).
pub fn is_external(url: &str, server: Option<&str>) -> bool {
    if !crate::api::is_web(url) {
        return false;
    }
    match server {
        Some(s) if s != crate::api::LOCAL_HOST => !crate::api::same_origin(url, s),
        _ => true,
    }
}

fn image(cx: &Ctx, dest: &str, alt: &str) -> gtk::Widget {
    let url = resolve(dest, cx.server.as_deref());
    // Only web pictures are loaded: a file: or other address in a memo must never show a file from the phone.
    let blocked = !crate::api::is_web(&url) || (is_external(&url, cx.server.as_deref()) && !crate::data::prefs::load().external_images);
    if blocked {
        let host = reqwest::Url::parse(&url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or(url.clone());
        let b = gtk::Button::builder().css_classes(["thumb-link"]).halign(gtk::Align::Start).build();
        let c = adw::ButtonContent::builder().icon_name("image-x-generic-symbolic").label(f("{name} · {host}", &[("name", &if alt.trim().is_empty() { t("Image").to_string() } else { alt.to_string() }), ("host", &host)])).build();
        b.set_child(Some(&c));
        let u = url.clone();
        b.connect_clicked(move |b| open_link(b, &u));
        return b.upcast();
    }
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).can_shrink(true).halign(gtk::Align::Start).css_classes(["thumb"]).build();
    pic.set_size_request(-1, 200);
    pic.set_alternative_text(Some(alt));
    crate::ui::images::load_into(&pic, &url, 1200);
    let click = gtk::GestureClick::new();
    let u = url.clone();
    click.connect_released(move |g, _, _, _| {
        if let Some(w) = g.widget() {
            crate::ui::attachments::view_urls(&w, vec![u.clone()], 0);
        }
    });
    pic.add_controller(click);
    pic.upcast()
}
