# MemoCtrl for Linux phones

A native GTK4/libadwaita version of [MemoCtrl](https://github.com/VoidedKN0X/MemoCtrl), the app for
your self-hosted [Memos](https://usememos.com/) server, for Linux phones (postmarketOS/Alpine,
Phosh): capture thoughts, links and to-dos like tweeting to yourself. Written in Rust against the
Memos API, with the Android app's Ctrl Tonal look. No Android runtime, no emulation, no web view.

## Install on your phone (postmarketOS / Alpine, aarch64)

Download `MemoCtrl-Linux-<version>-aarch64-alpine.tar.gz` from the
[latest release](https://github.com/VoidedKN0X/MemoCtrl-Linux/releases/latest), then on the phone:

```sh
sudo apk add gtk4.0 libadwaita gnome-keyring gst-plugins-base gst-plugins-good
tar xzf MemoCtrl-Linux-*-aarch64-alpine.tar.gz && cd MemoCtrl-Linux-*-aarch64-alpine
sh install.sh
```

Open MemoCtrl, enter your Memos address (like `https://memos.example.com`; without `http://`
MemoCtrl uses HTTPS) and sign in with your Memos username and password, or an access token. No
server? Tap **Use without a server**. Memos 0.21, or Memos 0.27 to 0.31 (newer versions ask before
you continue).

## Features

Everything MemoCtrl for Android does, on a Linux phone:

- **Timeline** of your memos, pinned ones first, with pull to sync (drag down at the top) and the
  sync button with the number of changes waiting
- **Works offline**: memos are kept on the phone and changes sync when your server can be reached,
  without losing anything when both sides changed (the server's version wins and yours becomes a new
  memo)
- **Background sync** every 15 or 30 minutes, every hour or every 6 hours (or off), optionally only on
  a network that isn't metered or while charging, plus a sync every time you open the app and an
  optional "Background sync failed" notification
- **Use without a server**: a local-only account that keeps memos, pictures and files only on the
  phone, with the editor, tags, heatmap, search and archive; **Move memos to a server** whenever you
  add one
- **Editor** with formatting (H1–H3, bold, italic, strikethrough, code, quote, bulleted and numbered
  lists, lists that continue on Enter), tasks, tags (with a menu of the tags you use), pictures, the
  camera, file attachments, a **voice memo** recorded with the microphone, a location you type in and
  who can see the memo; Ctrl+Enter posts
- **Markdown** the way Memos shows it, with tappable tasks and #tags, links, code, quotes, tables and
  pictures (pictures from other websites only after you allow that)
- **Drafts** for unposted memos, or **autosave** while you type; unsaved edits survive the app lock
- **Pin, edit, share, copy, archive and delete** memos; open a memo in the editor with a tap, a
  double-tap or a long press if you like
- **Tags** with the number of memos, tags and days, a heatmap of the days you wrote, and every tag;
  long-press a tag to **rename** or **delete** it in every memo (also offline; Memos 0.21 renames on
  the server)
- **Explore** what others shared on your server; open a shared memo to read it in full, and tick its
  tasks when it's yours or you're an administrator
- **Comments and reactions** under every memo that is on your server (Memos 0.27 or newer)
- **Linked memos**: link a memo to your other memos, and see which memos link back to it
- **Link previews**: the title and description of links in a memo, looked up by your server so your
  phone never contacts those websites (Memos 0.29 or newer)
- **Live updates**: while the app is open, changes made elsewhere show up right away (Memos 0.27 or
  newer)
- **Search** that works offline, optionally in your archive too
- **Calendar**: a month at a time with the number of memos per day; tap a day to read them
- **Places**: memos that have a location as dots on a map; the OpenStreetMap map pictures are only
  loaded after you turn that on
- **Saved views**: your Memos shortcuts (named filters kept on the server), to open, add, change and
  delete (Memos 0.27 or newer)
- **Voice memos and sound files** play right in the memo
- **Export and import memos as a ZIP file** in Memos' own export format (it keeps running when you
  leave Settings; attachments that are only links to other websites are saved as links, never
  downloaded), and **export and import the app's settings** (never a login, token or PIN; the same
  file format as the Android app)
- **Archive** and **Attachments** pages, and a full-screen picture viewer (swipe, pinch or
  double-tap to zoom)
- **Share to MemoCtrl**: open text or pictures "with" MemoCtrl from another app, or run
  `memoctrl --share-text "…" [files…]`; and a **New memo** action on the app icon
- **App lock** with its own PIN (at least 6 digits, PBKDF2 with 600,000 rounds, waits after wrong
  tries) and optional fingerprint unlock (fprintd); your server login stays encrypted with the PIN
  while MemoCtrl is locked; lock again right away, after 1, 5 or 15 minutes or 1 hour away, or only
  when the app restarts; "Forgot PIN?" signs out everywhere and starts over
- **Client certificates** (mutual TLS, a .p12/.pfx or PEM file) for servers behind a proxy that asks
  for one
- **Sign in with your password** (MemoCtrl makes its own access token and never keeps the password;
  it's revoked when you sign out) or an access token; plain HTTP only after a warning
- **Several servers and accounts**, switch with a tap
- **The Ctrl Tonal look** of MemoCtrl 0.15 for Android: every screen in deep tones of one colour
  (soft light ones in light mode), solid rounded cards, the floating tab bar that blurs what scrolls under it, the memo count in a
  glowing ring on the Tags tab, system fonts only; follow the system, light, dark or pure black;
  **Colour from wallpaper** (on by default) takes the tones from the phone's accent colour instead
  of MemoCtrl's pink; **Reduce transparency** makes the tab bar solid
- **English, Dutch, French and German**, following your phone's language

Your login (the access token) is kept in the keyring (gnome-keyring), never in a file. MemoCtrl has
no analytics or tracking; it only talks to your own Memos server (and openstreetmap.org for the
Places map, only after you turn that on).

## Build

Cross-built on a PC for the phone (aarch64 musl), with an Alpine sysroot:

```sh
scripts/make-sysroot.sh                          # once: the phone's libraries and headers
scripts/build-phone.sh --release                 # cross-build for the phone
PHONE=user@172.16.42.1 scripts/install-phone.sh  # build and install into the phone's ~/.local
scripts/make-release.sh                          # the release tarball
cargo run                                        # run on this computer for testing
```

`MEMOCTRL_TEST=1` runs a separate test instance (its own app ID and keyring items; point
`XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME` at a temporary folder too). There, `MEMOCTRL_TEST_FRAMES=12` scrolls the visible
tab for 4 s after 12 s and prints the frame times (`CTRL_BLUR=0` turns the tab bar's blur off,
`CTRL_BLUR_RADIUS=20` sets its radius).

Tests: `cargo test`, and against a running Memos server
`MEMOS_TEST_URL=http://127.0.0.1:5230 MEMOS_TEST_USER=… MEMOS_TEST_PASS=… cargo test -- --ignored`.

Translations come from the Android app's strings: `python3 -I scripts/i18n.py table . <MemoCtrl>/app/src/main/res`
(with `data/i18n/manual-*.json` for the Linux-only wording).

## Licence

GPL-3.0-only, like MemoCtrl. MemoCtrl is an independent app and isn't made by or affiliated with the
Memos project.

Not possible on Phosh: **Hide in screenshots** and **Hide in recent apps** (apps can't hide
themselves from screenshots or the app switcher there; the settings are still kept in settings
files), hiding other apps' floating windows over the lock and sign-in screens, confirming "Forgot
PIN?" with the phone's screen lock (no such prompt for apps), Android's local-network permission
and notification permission (Linux has neither), and the Android Keystore (the login lives in the
keyring instead). **Android's share sheet** doesn't exist: Share opens the "Open with" app chooser
with the memo's text as a file, and Share link copies the link. **The camera writing straight into
the memo** (Android's capture intent): Linux camera apps save into Pictures themselves, so
**Take a photo** opens the camera app and attaches the photos it saved when you come back. Background
sync runs while MemoCtrl runs (it keeps running with the window closed and starts at login while
background sync is on), not at a moment the system picks. **Colours from the wallpaper**: Phosh has no wallpaper colours (Material
You), so "Colour from wallpaper" uses the accent colour picked in the phone's settings, and works
out every other tone from it, as the Android app does from its own colour.
