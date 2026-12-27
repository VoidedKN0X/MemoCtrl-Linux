// SPDX-License-Identifier: GPL-3.0-only
//! Pictures and files from the server or the phone: downloads (with the account's token, only for its
//! own server), a disk cache for pictures, and textures scaled for where they show.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use futures_util::StreamExt;
use gtk::prelude::*;
use gtk::{gdk, gio, glib, graphene};

use crate::data::{accounts, files};
use crate::i18n::t;
use crate::{picsize, rt};

/// The token of the signed-in account, when [url] is on its own server.
pub fn token_for(url: &str) -> Option<String> {
    let s = accounts::active()?;
    (!s.account.is_local() && crate::api::same_origin(url, &s.account.host)).then(|| s.token.clone())
}

/// Downloads [url] to [target] (the token only goes to the account's own server).
pub async fn download_to(url: &str, token: Option<&str>, target: &Path) -> Result<(), String> {
    let u = reqwest::Url::parse(url).map_err(|e| e.to_string())?;
    crate::api::check_cleartext(&u).map_err(|e| e.message())?;
    let mut req = crate::api::http_files().get(u);
    if let Some(tk) = token {
        req = req.bearer_auth(tk);
    }
    let req = req.build().map_err(|e| crate::api::from_reqwest(e).message())?;
    let resp = crate::api::sent(&crate::api::http_files(), req).await.map_err(|e| e.message())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    let tmp = target.with_extension("part");
    let mut out = tokio::fs::File::create(&tmp).await.map_err(|e| e.to_string())?;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let c = chunk.map_err(|e| e.to_string())?;
        tokio::io::AsyncWriteExt::write_all(&mut out, &c).await.map_err(|e| e.to_string())?;
    }
    tokio::io::AsyncWriteExt::flush(&mut out).await.map_err(|e| e.to_string())?;
    drop(out);
    tokio::fs::rename(&tmp, target).await.map_err(|e| e.to_string())
}

fn cache_path(url: &str) -> PathBuf {
    files::cache_dir("img").join(crate::util::sha256_hex(url.as_bytes()))
}

/// The bytes of a picture: one of MemoCtrl's own files, or a download (kept in the cache).
async fn bytes_of(uri: String) -> Option<Vec<u8>> {
    if uri.starts_with("file://") {
        let p = files::path_of(&uri)?;
        // Only files MemoCtrl wrote itself or keeps in its cache.
        let cache = gtk::glib::user_cache_dir().join("memoctrl");
        let ok = files::is_own_file(&p) || p.canonicalize().ok().map(|c| c.starts_with(cache.canonicalize().unwrap_or(cache))).unwrap_or(false);
        if !ok {
            return None;
        }
        return tokio::fs::read(p).await.ok();
    }
    if !crate::api::is_web(&uri) {
        return None;
    }
    let cp = cache_path(&uri);
    if let Ok(b) = tokio::fs::read(&cp).await {
        return Some(b);
    }
    let token = token_for(&uri);
    download_to(&uri, token.as_deref(), &cp).await.ok()?;
    tokio::fs::read(&cp).await.ok()
}

fn pixbuf_texture(p: &gtk::gdk_pixbuf::Pixbuf) -> gdk::Texture {
    let format = if p.has_alpha() { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
    gdk::MemoryTexture::new(p.width(), p.height(), format, &p.read_pixel_bytes(), p.rowstride() as usize).upcast()
}

/// Pictures that weren't opened (picsize.rs): their place says so.
static REFUSED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether [data], from [uri], may be decoded: a picture from somebody else's website has a lower limit than one of
/// your own memos.
fn may_open(uri: &str, data: &[u8]) -> bool {
    if crate::api::is_web(uri) && token_for(uri).is_none() { picsize::sent_opens(data) } else { picsize::opens(data, picsize::OWN) }
}

/// In place of a picture that wasn't opened: a sentence.
fn sentence(pic: &gtk::Picture) -> Option<gdk::Paintable> {
    let l = pic.create_pango_layout(Some(t("Can't show this picture")));
    l.set_width(160 * gtk::pango::SCALE);
    l.set_wrap(gtk::pango::WrapMode::WordChar);
    l.set_alignment(gtk::pango::Alignment::Center);
    let s = gtk::Snapshot::new();
    s.translate(&graphene::Point::new(20.0, ((200 - l.pixel_size().1) as f32 / 2.0).max(0.0)));
    s.append_layout(&l, &pic.color());
    s.to_paintable(Some(&graphene::Size::new(200.0, 200.0)))
}

/// Decodes a picture, scaled down to at most [max] pixels on its longest side. Runs anywhere.
fn decode(data: &[u8], max: i32) -> Option<gdk::Texture> {
    let _turn = picsize::turn_for(data);
    let bytes = glib::Bytes::from(data);
    let stream = gio::MemoryInputStream::from_bytes(&bytes);
    let pb = gtk::gdk_pixbuf::Pixbuf::from_stream_at_scale(&stream, max, max, true, gio::Cancellable::NONE).ok();
    match pb {
        Some(pb) => {
            let pb = pb.apply_embedded_orientation().unwrap_or(pb);
            Some(pixbuf_texture(&pb))
        }
        None => gdk::Texture::from_bytes(&bytes).ok(),
    }
}

thread_local! {
    static CACHE: RefCell<HashMap<String, gdk::Texture>> = RefCell::new(HashMap::new());
    static ORDER: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn remember(key: String, t: gdk::Texture) {
    CACHE.with(|c| c.borrow_mut().insert(key.clone(), t));
    ORDER.with(|o| {
        let mut o = o.borrow_mut();
        o.push(key);
        if o.len() > 120 {
            let old = o.remove(0);
            CACHE.with(|c| c.borrow_mut().remove(&old));
        }
    });
}

/// A texture for [uri] at most [max] pixels big; None when it can't be loaded.
pub async fn texture(uri: &str, max: i32) -> Option<gdk::Texture> {
    let key = format!("{uri}@{max}");
    if let Some(t) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return Some(t);
    }
    let u = uri.to_string();
    let t = rt::run(async move {
        let b = bytes_of(u.clone()).await?;
        if !may_open(&u, &b) {
            let mut r = REFUSED.lock().unwrap();
            if !r.contains(&u) {
                r.push(u);
            }
            return None;
        }
        tokio::task::spawn_blocking(move || decode(&b, max)).await.ok().flatten()
    })
    .await?;
    remember(key, t.clone());
    Some(t)
}

/// Shows [uri] in [pic] once it's loaded.
pub fn load_into(pic: &gtk::Picture, uri: &str, max: i32) {
    let (p, u) = (pic.downgrade(), uri.to_string());
    rt::spawn_local(async move {
        let tex = texture(&u, max).await;
        let Some(p) = p.upgrade() else { return };
        if let Some(tex) = tex {
            p.set_paintable(Some(&tex));
        } else if REFUSED.lock().unwrap().contains(&u) {
            p.set_paintable(sentence(&p).as_ref());
            p.set_alternative_text(Some(t("Can't show this picture")));
        }
    });
}
