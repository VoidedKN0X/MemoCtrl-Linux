// SPDX-License-Identifier: GPL-3.0-only
//! Reading memo text the way Memos does (MarkdownText.kt): #tags (not inside code or links), renaming
//! and removing tags, previews, task boxes and the web links in a memo.

use std::collections::BTreeSet;
use std::ops::Range;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

pub fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS
}

/// Places where "#word" is not a tag: code, links, pictures, HTML and bare web addresses.
fn excluded(text: &str) -> Vec<Range<usize>> {
    let mut out = vec![];
    for (ev, r) in Parser::new_ext(text, options()).into_offset_iter() {
        match ev {
            Event::Start(Tag::CodeBlock(_)) | Event::Start(Tag::Link { .. }) | Event::Start(Tag::Image { .. }) | Event::Start(Tag::HtmlBlock) => out.push(r),
            Event::Code(_) | Event::Html(_) | Event::InlineHtml(_) => out.push(r),
            _ => {}
        }
    }
    out.extend(bare_links(text).into_iter().map(|(r, _)| r));
    out
}

/// Bare web addresses in text (GitHub's autolinks): "https://…", "http://…" and "www.…".
pub fn bare_links(text: &str) -> Vec<(Range<usize>, String)> {
    let mut out = vec![];
    let lower = text.to_ascii_lowercase();
    let mut i = 0;
    while i < text.len() {
        let rest = &lower[i..];
        let starts = rest.starts_with("https://") || rest.starts_with("http://") || rest.starts_with("www.");
        let boundary = i == 0 || !text[..i].chars().last().map(|c| c.is_alphanumeric()).unwrap_or(false);
        if starts && boundary && text.is_char_boundary(i) {
            let mut end = i;
            for (k, c) in text[i..].char_indices() {
                if c.is_whitespace() || c == '<' || c == '>' || c == '"' || c == '`' {
                    break;
                }
                end = i + k + c.len_utf8();
            }
            // Punctuation at the end belongs to the sentence, and a ")" only when it doesn't close one.
            let mut s = &text[i..end];
            loop {
                let trimmed = s.trim_end_matches(['.', ',', ';', ':', '!', '?', '*', '_', '~', '\'']);
                let t2 = if trimmed.ends_with(')') && trimmed.matches('(').count() < trimmed.matches(')').count() { &trimmed[..trimmed.len() - 1] } else { trimmed };
                if t2.len() == s.len() {
                    break;
                }
                s = t2;
            }
            let link_end = i + s.len();
            if link_end > i + 4 {
                let target = if s.to_ascii_lowercase().starts_with("www.") { format!("https://{s}") } else { s.to_string() };
                out.push((i..link_end, target));
            }
            i = end.max(i + 1);
            continue;
        }
        i += text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
    }
    out
}

/// Every "#name" in [text] with its byte range (the regex #([^\s#]+) the Android app uses).
fn tag_matches(text: &str) -> Vec<(Range<usize>, String)> {
    let mut out = vec![];
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'#' {
            let start = i;
            let mut end = i + 1;
            for (k, c) in text[i + 1..].char_indices() {
                if c.is_whitespace() || c == '#' {
                    break;
                }
                end = i + 1 + k + c.len_utf8();
            }
            if end > start + 1 {
                out.push((start..end, text[start + 1..end].to_string()));
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn allowed(r: &Range<usize>, ex: &[Range<usize>]) -> bool {
    !ex.iter().any(|e| e.start <= r.start && r.start < e.end)
}

/// The #tags in a memo, as Memos counts them: not inside code or links. In order, without repeats.
pub fn extract_tags(text: &str) -> Vec<String> {
    if !text.contains('#') {
        return vec![];
    }
    let ex = excluded(text);
    let mut seen = BTreeSet::new();
    let mut out = vec![];
    for (r, name) in tag_matches(text) {
        if allowed(&r, &ex) && seen.insert(name.clone()) {
            out.push(name);
        }
    }
    out
}

/// Whether a memo has [tag] or one of its sub-tags ("work" matches "#work/meetings"). Case-sensitive.
pub fn has_tag(text: &str, tag: &str) -> bool {
    let sub = format!("{tag}/");
    extract_tags(text).iter().any(|t| t == tag || t.starts_with(&sub))
}

/// A tag name someone typed, without the leading '#'; None when it can't be a tag.
pub fn clean_tag_name(input: &str) -> Option<String> {
    let name = input.trim().trim_start_matches('#').trim_matches('/');
    if name.is_empty() || name.chars().any(|c| c.is_whitespace() || c == '#') {
        return None;
    }
    Some(name.to_string())
}

/// Renames (or, with None, removes) [old] and its sub-tags in [text], where [extract_tags] finds them.
/// Removing a tag also takes away one space next to it, so no double spaces are left behind.
pub fn rewrite_tag(text: &str, old: &str, new: Option<&str>) -> String {
    if !text.contains('#') {
        return text.to_string();
    }
    let ex = excluded(text);
    let sub = format!("{old}/");
    let hits: Vec<(Range<usize>, String)> = tag_matches(text).into_iter().filter(|(r, n)| (n == old || n.starts_with(&sub)) && allowed(r, &ex)).collect();
    if hits.is_empty() {
        return text.to_string();
    }
    let mut out = text.to_string();
    for (r, name) in hits.into_iter().rev() {
        match new {
            Some(n) => out.replace_range(r.clone(), &format!("#{n}{}", &name[old.len()..])),
            None => {
                let before = out[..r.start].chars().last().unwrap_or('\n');
                let after = out[r.end..].chars().next().unwrap_or('\n');
                if (before == ' ' || before == '\t') && (after == ' ' || after == '\t' || after == '\n') {
                    out.replace_range(r.start - 1..r.end, "");
                } else if before == '\n' && (after == ' ' || after == '\t') {
                    out.replace_range(r.start..r.end + 1, "");
                } else {
                    out.replace_range(r.clone(), "");
                }
            }
        }
    }
    out
}

pub fn matches_search(content: &str, query: &str) -> bool {
    query.is_empty() || content.to_lowercase().contains(&query.to_lowercase())
}

// ---------- Previews ----------

const PREVIEW_UNBREAKABLE_COST: usize = 100;
pub const PREVIEW_MAX_WIDTH: usize = 500;

fn full_width(c: char) -> bool {
    let cp = c as u32;
    [(0x1100, 0x115F), (0x2E80, 0x303E), (0x3041, 0x33FF), (0x3400, 0x4DBF), (0x4E00, 0x9FFF), (0xA000, 0xA4CF), (0xAC00, 0xD7A3), (0xF900, 0xFAFF), (0xFE10, 0xFE19), (0xFE30, 0xFE6F), (0xFF00, 0xFF60), (0xFFE0, 0xFFE6), (0x20000, 0x3FFFD)].iter().any(|(a, b)| cp >= *a && cp <= *b)
}

pub fn width(text: &str) -> usize {
    text.chars().map(|c| if full_width(c) { 2 } else { 1 }).sum()
}

fn prefix_of_width(text: &str, max: usize) -> &str {
    let mut w = 0;
    for (i, c) in text.char_indices() {
        let cw = if full_width(c) { 2 } else { 1 };
        if w + cw > max {
            return &text[..i];
        }
        w += cw;
    }
    text
}

/// The first line of [text] as it reads, without its marks ("## Weekend" is "Weekend"), up to [max] characters.
pub fn first_words(text: &str, max: usize) -> Option<String> {
    let mut out = String::new();
    for ev in Parser::new_ext(text, options()) {
        match ev {
            Event::Text(s) | Event::Code(s) | Event::Html(s) | Event::InlineHtml(s) | Event::InlineMath(s) | Event::DisplayMath(s) => out.push_str(&s),
            Event::End(TagEnd::TableCell) => out.push(' '),
            Event::SoftBreak | Event::HardBreak | Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item | TagEnd::CodeBlock | TagEnd::TableHead | TagEnd::TableRow | TagEnd::HtmlBlock) if !out.trim().is_empty() => break,
            _ => {}
        }
    }
    let line = out.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(line.chars().take(max).collect())
}

/// A preview of [text] limited to [max] display-width units, and whether anything was left out.
/// Full-width (CJK) characters count twice. Code blocks, pictures, tables and headings are kept whole
/// or left out; paragraphs, lists and quotes are cut.
pub fn extract_preview(text: &str, max: usize) -> (String, bool) {
    if width(text) <= max {
        return (text.to_string(), false);
    }
    // The top-level blocks and their kind.
    let mut blocks: Vec<(Range<usize>, bool)> = vec![];
    let mut depth = 0usize;
    for (ev, r) in Parser::new_ext(text, options()).into_offset_iter() {
        match ev {
            Event::Start(tag) => {
                if depth == 0 {
                    let breakable = matches!(tag, Tag::Paragraph | Tag::List(_) | Tag::BlockQuote(_) | Tag::Item);
                    blocks.push((r, breakable));
                }
                depth += 1;
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::Rule if depth == 0 => blocks.push((r, false)),
            _ => {}
        }
    }
    let mut out = String::new();
    let mut remaining = max;
    let mut last_text = false;
    let mut pos = 0;
    let mut truncated = false;
    for (r, breakable) in blocks {
        // Whitespace between blocks.
        let gap = &text[pos.min(r.start)..r.start];
        out.push_str(gap);
        pos = r.end;
        let body = &text[r.clone()];
        if breakable {
            let w = width(body);
            if w <= remaining {
                out.push_str(body);
                remaining -= w;
                last_text = true;
                continue;
            }
            out.push_str(prefix_of_width(body, remaining));
            last_text = true;
            truncated = true;
            break;
        } else {
            if remaining < PREVIEW_UNBREAKABLE_COST {
                truncated = true;
                break;
            }
            out.push_str(body);
            remaining -= PREVIEW_UNBREAKABLE_COST;
            last_text = false;
        }
    }
    if !truncated {
        return (text.to_string(), false);
    }
    if last_text {
        let p = out.trim_end().to_string();
        return (if p.ends_with('…') { p } else { format!("{p}…") }, true);
    }
    (out, true)
}

// ---------- Tasks ----------

/// [content] with the task box at [range] ticked or unticked; None when that isn't a box.
pub fn toggled_task_text(content: &str, checked: bool, range: Range<usize>) -> Option<String> {
    if range.start >= range.end || range.end > content.len() || !content.is_char_boundary(range.start) || !content.is_char_boundary(range.end) {
        return None;
    }
    let bx = &content[range.clone()];
    let replaced = if checked { bx.replacen("[ ]", "[x]", 1) } else { bx.replacen("[x]", "[ ]", 1).replacen("[X]", "[ ]", 1) };
    if replaced == bx {
        return None;
    }
    let mut out = content.to_string();
    out.replace_range(range, &replaced);
    Some(out)
}

/// A Markdown task item at the start of a line: "- [ ]", "* [x]" or "1. [ ]".
pub fn has_tasks(content: &str) -> bool {
    content.lines().any(|l| {
        let s = l.trim_start();
        let rest = if let Some(r) = s.strip_prefix(['-', '*', '+']) {
            r
        } else {
            let digits = s.chars().take_while(|c| c.is_ascii_digit()).count();
            if digits == 0 {
                return false;
            }
            match s[digits..].strip_prefix(['.', ')']) {
                Some(r) => r,
                None => return false,
            }
        };
        let rest = rest.trim_start();
        rest.len() >= 4 && (rest.starts_with("[ ] ") || rest.starts_with("[x] ") || rest.starts_with("[X] ") || rest == "[ ]" || rest == "[x]")
    })
}

// ---------- Links ----------

/// The web links written in a memo, in order and without repeats: not pictures, not code, and not
/// links to [server] itself. At most [max].
pub fn links_in(content: &str, server: Option<&str>, max: usize) -> Vec<String> {
    let server = server.and_then(|s| reqwest::Url::parse(s).ok());
    let mut skip: Vec<Range<usize>> = vec![];
    for (ev, r) in Parser::new_ext(content, options()).into_offset_iter() {
        match ev {
            Event::Start(Tag::CodeBlock(_)) | Event::Start(Tag::Image { .. }) | Event::Code(_) => skip.push(r),
            _ => {}
        }
    }
    let mut out: Vec<String> = vec![];
    let add = |link: &str, out: &mut Vec<String>| {
        let Ok(u) = reqwest::Url::parse(link) else { return };
        if !matches!(u.scheme(), "http" | "https") {
            return;
        }
        if let Some(s) = &server {
            if u.host_str().map(|h| h.eq_ignore_ascii_case(s.host_str().unwrap_or(""))).unwrap_or(false) && u.port_or_known_default() == s.port_or_known_default() {
                return;
            }
        }
        if !out.iter().any(|x| x == link) {
            out.push(link.to_string());
        }
    };
    // Links written as [text](address) and bare addresses, in the order they appear.
    let mut found: Vec<(usize, String)> = vec![];
    for (ev, r) in Parser::new_ext(content, options()).into_offset_iter() {
        if let Event::Start(Tag::Link { dest_url, .. }) = ev {
            if !skip.iter().any(|s| s.start <= r.start && r.start < s.end) {
                found.push((r.start, dest_url.to_string()));
            }
        }
    }
    for (r, target) in bare_links(content) {
        if !skip.iter().any(|s| s.start <= r.start && r.start < s.end) && !found.iter().any(|(_, f)| *f == target) {
            found.push((r.start, target));
        }
    }
    found.sort_by_key(|(p, _)| *p);
    for (_, l) in found {
        if out.len() >= max {
            break;
        }
        add(&l, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tags() {
        assert_eq!(extract_tags("hello #work and #home/x `#code` [#no](http://x) https://a.b/#frag"), vec!["work", "home/x"]);
        assert!(has_tag("a #work/meet b", "work"));
        assert_eq!(rewrite_tag("a #work/meet b #work", "work", Some("job")), "a #job/meet b #job");
        assert_eq!(rewrite_tag("a #work b", "work", None), "a b");
        assert_eq!(rewrite_tag("#work b", "work", None), "b");
        assert_eq!(clean_tag_name(" #a/b/ "), Some("a/b".into()));
        assert_eq!(clean_tag_name("a b"), None);
    }
    #[test]
    fn tasks() {
        let s = "- [ ] one\n- [x] two";
        assert_eq!(toggled_task_text(s, true, 2..5).unwrap(), "- [x] one\n- [x] two");
        assert!(has_tasks(s));
        assert!(!has_tasks("no tasks"));
    }
    #[test]
    fn first_words_without_marks() {
        let w = |s: &str| first_words(s, 80);
        assert_eq!(w("## Weekend groceries\n- [x] Bread").as_deref(), Some("Weekend groceries"));
        assert_eq!(w("\n- [ ] Buy **milk** and `tea`\n- [ ] Eggs").as_deref(), Some("Buy milk and tea"));
        assert_eq!(w("See [the list](https://example.com) #home\nmore").as_deref(), Some("See the list #home"));
        assert_eq!(w("![](a.png)\n\nBelow the picture").as_deref(), Some("Below the picture"));
        assert_eq!(w("```\nlet a = 1;\n```").as_deref(), Some("let a = 1;"));
        assert_eq!(w("a < b & c").as_deref(), Some("a < b & c"));
        assert_eq!(first_words("abcdef", 3).as_deref(), Some("abc"));
        assert_eq!(w("  \n***\n"), None);
    }
    #[test]
    fn preview() {
        let long = "word ".repeat(200);
        let (p, cut) = extract_preview(&long, 50);
        assert!(cut && p.ends_with('…') && width(&p) <= 52);
    }
    #[test]
    fn links() {
        assert_eq!(links_in("see https://example.com/a. and [x](https://b.org) `https://c.org`", None, 3), vec!["https://example.com/a", "https://b.org"]);
    }
}
