# MemoCtrl for Linux phones

[![Tests](https://github.com/VoidedKN0X/MemoCtrl-Linux/actions/workflows/ci.yml/badge.svg?branch=main&event=push)](https://github.com/VoidedKN0X/MemoCtrl-Linux/actions/workflows/ci.yml) [![Latest release](https://img.shields.io/github/v/release/VoidedKN0X/MemoCtrl-Linux?label=release)](https://github.com/VoidedKN0X/MemoCtrl-Linux/releases/latest) [![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue)](LICENSE)

A native GTK4/libadwaita version of [MemoCtrl](https://github.com/VoidedKN0X/MemoCtrl), the app for
your self-hosted [Memos](https://usememos.com/) server, for Linux phones (postmarketOS/Alpine,
Phosh): capture thoughts, links and to-dos like tweeting to yourself. Written in Rust against the
Memos API, with the Android app's Ctrl Tonal look. No Android runtime, no emulation, no web view.

## Screenshots

<p><img src="data/screenshots/1-memos.png" width="200" alt="Your memos with tasks and tags"> <img src="data/screenshots/2-tags.png" width="200" alt="Tags and activity"> <img src="data/screenshots/3-calendar.png" width="200" alt="Calendar"></p>

## Features

Everything MemoCtrl for Android does, on a Linux phone:

- **Timeline** of your memos, pinned ones first, with pull to sync (drag down at the top) and the
  sync button with the number of changes waiting
- **Works offline**: memos are kept on the phone and changes sync when your server can be reached,
  without losing anything when both sides changed (yours stays in the memo and the server's text
  becomes a second one)
- **Background sync** every 15 or 30 minutes, every hour or every 6 hours (or off), optionally only on
  a network that isn't metered or while charging, plus a sync every time you open the app and an
  optional "Background sync failed" notification. With [NtfyCtrl](https://github.com/VoidedKN0X/NtfyCtrl-Linux)
  installed and switched on, MemoCtrl doesn't stay running for this: NtfyCtrl's one small service wakes
  it for each sync and it ends again (with the app lock on MemoCtrl keeps its own timer, as your login
  is only open while it runs unlocked)
- **Use without a server**: a local-only account that keeps memos, pictures and files only on the
  phone, with the editor, tags, heatmap, search and archive; **Move memos to a server** whenever you
  add one
- **Editor** with formatting (H1–H3, bold, italic, strikethrough, code, quote, bulleted and numbered
  lists, lists that continue on Enter), tasks, tags (with a menu of the tags you use), pictures, the
  camera, file attachments, a **voice memo** recorded with the microphone, a location you type in and
  who can see the memo; Ctrl+Enter posts
- **Markdown** the way Memos shows it, with tappable tasks and #tags, links, code, quotes, tables and
  pictures (pictures from other websites only after you allow that)
- **Drafts** for unposted memos, with their pictures and files, or **autosave** while you type;
  unsaved edits survive the app lock
- **Pin, edit, share, copy, archive and delete** memos; open a memo in the editor with a tap, a
  double-tap or a long press if you like
- **Tags** with the number of memos, tags and days, a heatmap of the days you wrote, and every tag;
  long-press a tag to **rename** or **delete** it in every memo (also offline; Memos 0.21 renames on
  the server)
- **Explore** what others shared on your server; open a shared memo to read it in full, and tick its
  tasks when it's yours or you're an administrator
- **Comments and reactions** under every memo that is on your server (Memos 0.25 or newer)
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
  delete (Memos 0.25 or newer)
- **Voice memos and sound files** play right in the memo
- **Export and import memos as a ZIP file** in Memos' own export format (it keeps running when you
  leave Settings; attachments that are only links to other websites are saved as links, never
  downloaded), and **export and import the app's settings** (never a login, token or PIN; the same
  file format as the Android app)
- **Archive** and **Attachments** pages, and a full-screen picture viewer (swipe, pinch or
  double-tap to zoom). JPEG XL pictures and drawings (SVG) aren't shown, because a damaged one can
  keep the phone busy
- **Share to MemoCtrl**: open text or pictures "with" MemoCtrl from another app (after turning on
  Settings → Show in “Open with”; off by default, so MemoCtrl never becomes the phone's app for
  every text file or picture), or run `memoctrl --share-text "…" [files…]`; and a **New memo** action on the app icon
- **App lock** with its own PIN (at least 6 digits, PBKDF2 with 600,000 rounds, waits after wrong
  tries) and optional fingerprint unlock (fprintd); your server login stays encrypted with the PIN
  while MemoCtrl is locked; lock again right away, after 1, 5 or 15 minutes or 1 hour away, or only
  when the app restarts; "Forgot PIN?" asks for your phone's password, then signs out everywhere
  and starts over
- **Client certificates** (mutual TLS, a .p12/.pfx or PEM file) for servers behind a proxy that asks
  for one
- **Sign in with your password** (MemoCtrl makes its own access token and never keeps the password;
  it's revoked when you sign out) or an access token; plain HTTP only after a warning
- **Several servers and accounts**, switch with a tap
- **The Ctrl Tonal look** of MemoCtrl for Android: every screen in deep tones of one colour
  (soft light ones in light mode), solid rounded cards, the floating tab bar that blurs what scrolls under it, the memo count in a
  glowing ring on the Tags tab, system fonts only; follow the system, light, dark or pure black;
  **Colour from wallpaper** (on by default) takes the tones from the phone's accent colour instead
  of MemoCtrl's pink; **Reduce transparency** makes the tab bar solid
- **Short vibrations** when you switch tabs, flip a switch or type your PIN; a firmer one when you
  hold a memo or a tag and after a wrong PIN. They follow the phone's own feedback setting
  (feedbackd): on silent nothing vibrates. The app has no switch of its own for them.
- **English, Dutch, French and German**, following your phone's language

Your login (the access token) is kept in the keyring (gnome-keyring), never in a file.
MemoCtrl has no analytics or tracking; [Privacy](#privacy) says what it connects to.

## Install on your phone (postmarketOS / Alpine, aarch64)

**With apk (recommended).** Add the [Ctrl apk repository](https://github.com/VoidedKN0X/ctrl-apk) to the phone once (three commands, in its README), then:

```sh
sudo apk add memoctrl
```

It installs in `/usr` with everything it needs, and updates with the rest of the system (`sudo apk upgrade`, or GNOME Software's updates).

**Or by hand, from a release:**

Download `MemoCtrl-Linux-<version>-aarch64-alpine.tar.gz` from the
[latest release](https://github.com/VoidedKN0X/MemoCtrl-Linux/releases/latest), then on the phone:

```sh
sudo apk add gtk4.0 libadwaita gnome-keyring gst-plugins-base gst-plugins-good
tar xzf MemoCtrl-Linux-*-aarch64-alpine.tar.gz && cd MemoCtrl-Linux-*-aarch64-alpine
sh install.sh
```

Open MemoCtrl, enter your Memos address (like `https://memos.example.com`; without `http://`
MemoCtrl uses HTTPS) and sign in with your Memos username and password, or an access token. No
server? Tap **Use without a server**. Memos 0.21, or Memos 0.25 to 26.11 (newer versions ask before
you continue).

## Built by GitHub

**Built by GitHub, not on a personal computer.** Releases are built by [GitHub Actions](.github/workflows/ci.yml)
from the code in this repository, natively on aarch64 in Alpine edge, after the tests pass; the job that
builds has no secrets and the job that publishes runs none of the app's code.

**Check a download.** Compare `sha256sum MemoCtrl-Linux-<version>-aarch64-alpine.tar.gz` with the SHA-256 in
the release notes, and check where it was built with the [GitHub CLI](https://cli.github.com/):
`gh attestation verify MemoCtrl-Linux-<version>-aarch64-alpine.tar.gz -R VoidedKN0X/MemoCtrl-Linux --signer-workflow VoidedKN0X/ctrl-apk/.github/workflows/app-release.yml`
(the release workflow is shared by all Ctrl apps and lives in the Ctrl apk repository).

## Privacy

MemoCtrl talks only to your own Memos servers, to openstreetmap.org for the map in Places once you turn that on, and to the websites a memo's pictures come from once you allow pictures from other websites. Sign-ins are kept in the phone's keyring; it has no analytics and writes no log files.
Developers: see [DEVELOPMENT.md](DEVELOPMENT.md).

## Security

Found a security problem? Please don't open a public issue: [report it privately](https://github.com/VoidedKN0X/MemoCtrl-Linux/security/advisories/new). [SECURITY.md](SECURITY.md) says what counts, which versions get fixes and how releases are built and protected.

## Support the project

MemoCtrl is free and open source. If it's useful to you, you can support development on [GitHub Sponsors](https://github.com/sponsors/VoidedKN0X). Bugs and ideas are welcome in the [issue tracker](https://github.com/VoidedKN0X/MemoCtrl-Linux/issues). Starring the repo helps too.

## The Ctrl series

Native apps for self-hosted services and everyday tools, all with the same design. Most of them exist for Android and for Linux phones (postmarketOS / Phosh). The Android apps install from their Releases page or the [CtrlF-Droid](https://github.com/VoidedKN0X/CtrlF-Droid) F-Droid repo, the Linux apps with apk from the [Ctrl apk repository](https://github.com/VoidedKN0X/ctrl-apk).

| App | What it's for | Android | Linux |
| --- | --- | --- | --- |
| AdCtrl | Control your AdGuard Home DNS server | [AdCtrl](https://github.com/VoidedKN0X/AdCtrl) | [AdCtrl-Linux](https://github.com/VoidedKN0X/AdCtrl-Linux) |
| ArrCtrl | Radarr, Sonarr, Prowlarr, Bazarr, qBittorrent, autobrr and Cleanuparr in one app | [ArrCtrl](https://github.com/VoidedKN0X/ArrCtrl) | [ArrCtrl-Linux](https://github.com/VoidedKN0X/ArrCtrl-Linux) |
| AskCtrl | Chat with Claude, OpenAI and your own AI servers, with your own keys | [AskCtrl](https://github.com/VoidedKN0X/AskCtrl) | [AskCtrl-Linux](https://github.com/VoidedKN0X/AskCtrl-Linux) |
| AuthCtrl | Offline two-factor authenticator with an encrypted vault | [AuthCtrl](https://github.com/VoidedKN0X/AuthCtrl) | [AuthCtrl-Linux](https://github.com/VoidedKN0X/AuthCtrl-Linux) |
| BeamCtrl | TV remote for phones with an IR blaster | [BeamCtrl](https://github.com/VoidedKN0X/BeamCtrl) | – |
| BinCtrl | Waste collection calendar for Belgium, with reminders | [BinCtrl](https://github.com/VoidedKN0X/BinCtrl) | [BinCtrl-Linux](https://github.com/VoidedKN0X/BinCtrl-Linux) |
| CallCtrl | Phone app: dialer, call history and in-call screen | [CallCtrl](https://github.com/VoidedKN0X/CallCtrl) | – |
| CameraCtrl | Private camera with RAW (DNG) on every lens | [CameraCtrl](https://github.com/VoidedKN0X/CameraCtrl) | [CameraCtrl-Linux](https://github.com/VoidedKN0X/CameraCtrl-Linux) |
| ChatCtrl | Matrix chat client for matrix.org and self-hosted Synapse | [ChatCtrl](https://github.com/VoidedKN0X/ChatCtrl) | [ChatCtrl-Linux](https://github.com/VoidedKN0X/ChatCtrl-Linux) |
| ClockCtrl | Alarms, timers, stopwatch and world clock | [ClockCtrl](https://github.com/VoidedKN0X/ClockCtrl) | [ClockCtrl-Linux](https://github.com/VoidedKN0X/ClockCtrl-Linux) |
| ContactCtrl | Contacts: browse, edit, import and export | [ContactCtrl](https://github.com/VoidedKN0X/ContactCtrl) | – |
| CordCtrl | Unofficial, native Discord client | [CordCtrl](https://github.com/VoidedKN0X/CordCtrl) | [CordCtrl-Linux](https://github.com/VoidedKN0X/CordCtrl-Linux) |
| CraftyCtrl | Manage Minecraft servers on Crafty Controller | [CraftyCtrl](https://github.com/VoidedKN0X/CraftyCtrl) | [CraftyCtrl-Linux](https://github.com/VoidedKN0X/CraftyCtrl-Linux) |
| DateCtrl | Calendar for the calendars on your phone and your accounts | [DateCtrl](https://github.com/VoidedKN0X/DateCtrl) | [DateCtrl-Linux](https://github.com/VoidedKN0X/DateCtrl-Linux) |
| DiagCtrl | Offline phone tests and reports | [DiagCtrl](https://github.com/VoidedKN0X/DiagCtrl) | – |
| DocCtrl | Private, offline viewer for PDFs, e-books and comics | [DocCtrl](https://github.com/VoidedKN0X/DocCtrl) | [DocCtrl-Linux](https://github.com/VoidedKN0X/DocCtrl-Linux) |
| FilesCtrl | File manager with NFS, SMB, SFTP, FTP and WebDAV | [FilesCtrl](https://github.com/VoidedKN0X/FilesCtrl) | [FilesCtrl-Linux](https://github.com/VoidedKN0X/FilesCtrl-Linux) |
| FluxCtrl | Native Fluxer chat client with voice and video calls | [FluxCtrl](https://github.com/VoidedKN0X/FluxCtrl) | [FluxCtrl-Linux](https://github.com/VoidedKN0X/FluxCtrl-Linux) |
| FrigateCtrl | Watch and review your Frigate NVR cameras | [FrigateCtrl](https://github.com/VoidedKN0X/FrigateCtrl) | [FrigateCtrl-Linux](https://github.com/VoidedKN0X/FrigateCtrl-Linux) |
| GalleryCtrl | Private, offline gallery with an encrypted vault | [GalleryCtrl](https://github.com/VoidedKN0X/GalleryCtrl) | [GalleryCtrl-Linux](https://github.com/VoidedKN0X/GalleryCtrl-Linux) |
| HomeCtrl | Native app for your Home Assistant | [HomeCtrl](https://github.com/VoidedKN0X/HomeCtrl) | [HomeCtrl-Linux](https://github.com/VoidedKN0X/HomeCtrl-Linux) |
| ImmichCtrl | Photos and backup for your Immich server | [ImmichCtrl](https://github.com/VoidedKN0X/ImmichCtrl) | [ImmichCtrl-Linux](https://github.com/VoidedKN0X/ImmichCtrl-Linux) |
| JellyCtrl | Movies, shows, music and Live TV from Jellyfin | [JellyCtrl](https://github.com/VoidedKN0X/JellyCtrl) | [JellyCtrl-Linux](https://github.com/VoidedKN0X/JellyCtrl-Linux) |
| LijnCtrl | Live De Lijn bus and tram departures | [LijnCtrl](https://github.com/VoidedKN0X/LijnCtrl) | [LijnCtrl-Linux](https://github.com/VoidedKN0X/LijnCtrl-Linux) |
| LinkCtrl | Connect your phone and computer (KDE Connect) | [LinkCtrl](https://github.com/VoidedKN0X/LinkCtrl) | [LinkCtrl-Linux](https://github.com/VoidedKN0X/LinkCtrl-Linux) |
| LumenCtrl | Private, offline photo and video editor | [LumenCtrl](https://github.com/VoidedKN0X/LumenCtrl) | [LumenCtrl-Linux](https://github.com/VoidedKN0X/LumenCtrl-Linux) |
| MailCtrl | Email for Gmail and Proton Mail | [MailCtrl](https://github.com/VoidedKN0X/MailCtrl) | [MailCtrl-Linux](https://github.com/VoidedKN0X/MailCtrl-Linux) |
| MapsCtrl | Private, offline maps and navigation | [MapsCtrl](https://github.com/VoidedKN0X/MapsCtrl) | [MapsCtrl-Linux](https://github.com/VoidedKN0X/MapsCtrl-Linux) |
| **MemoCtrl** (this app) | Notes on your Memos server | [MemoCtrl](https://github.com/VoidedKN0X/MemoCtrl) | [MemoCtrl-Linux](https://github.com/VoidedKN0X/MemoCtrl-Linux) |
| NaviCtrl | Music player for Navidrome servers | [NaviCtrl](https://github.com/VoidedKN0X/NaviCtrl) | [NaviCtrl-Linux](https://github.com/VoidedKN0X/NaviCtrl-Linux) |
| NtfyCtrl | Shared ntfy push service for the Ctrl apps, with topics and history | – | [NtfyCtrl-Linux](https://github.com/VoidedKN0X/NtfyCtrl-Linux) |
| PaperCtrl | Scan and browse documents on Paperless-ngx | [PaperCtrl](https://github.com/VoidedKN0X/PaperCtrl) | [PaperCtrl-Linux](https://github.com/VoidedKN0X/PaperCtrl-Linux) |
| PrintCtrl | Bambu Lab printers through Bambuddy, and Spoolman spools | [PrintCtrl](https://github.com/VoidedKN0X/PrintCtrl) | [PrintCtrl-Linux](https://github.com/VoidedKN0X/PrintCtrl-Linux) |
| ProxCtrl | Manage your Proxmox VE server | [ProxCtrl](https://github.com/VoidedKN0X/ProxCtrl) | [ProxCtrl-Linux](https://github.com/VoidedKN0X/ProxCtrl-Linux) |
| RecorderCtrl | Private, offline voice recorder | [RecorderCtrl](https://github.com/VoidedKN0X/RecorderCtrl) | [RecorderCtrl-Linux](https://github.com/VoidedKN0X/RecorderCtrl-Linux) |
| ReelCtrl | Video and music player for the files on your phone and network streams | [ReelCtrl](https://github.com/VoidedKN0X/ReelCtrl) | [ReelCtrl-Linux](https://github.com/VoidedKN0X/ReelCtrl-Linux) |
| RideCtrl | Offline maintenance, fuel and mod log for your vehicles | [RideCtrl](https://github.com/VoidedKN0X/RideCtrl) | [RideCtrl-Linux](https://github.com/VoidedKN0X/RideCtrl-Linux) |
| SeerrCtrl | Request movies and shows on Seerr / Jellyseerr | [SeerrCtrl](https://github.com/VoidedKN0X/SeerrCtrl) | [SeerrCtrl-Linux](https://github.com/VoidedKN0X/SeerrCtrl-Linux) |
| SendCtrl | Send files and text to nearby devices with LocalSend | [SendCtrl](https://github.com/VoidedKN0X/SendCtrl) | [SendCtrl-Linux](https://github.com/VoidedKN0X/SendCtrl-Linux) |
| ShutterCtrl | Remote control and photo transfer for Canon cameras | [ShutterCtrl](https://github.com/VoidedKN0X/ShutterCtrl) | – |
| SkyCtrl | Weather, air quality, pollen and warnings for your places | [SkyCtrl](https://github.com/VoidedKN0X/SkyCtrl) | [SkyCtrl-Linux](https://github.com/VoidedKN0X/SkyCtrl-Linux) |
| SoundCtrl | JBL headphones and speakers, without the account | [SoundCtrl](https://github.com/VoidedKN0X/SoundCtrl) | – |
| SumCtrl | Offline calculator, unit converter and work tools | [SumCtrl](https://github.com/VoidedKN0X/SumCtrl) | [SumCtrl-Linux](https://github.com/VoidedKN0X/SumCtrl-Linux) |
| SynapseCtrl | Administer your Matrix Synapse server | [SynapseCtrl](https://github.com/VoidedKN0X/SynapseCtrl) | [SynapseCtrl-Linux](https://github.com/VoidedKN0X/SynapseCtrl-Linux) |
| TalkCtrl | Cardo intercom settings, radio and updates | [TalkCtrl](https://github.com/VoidedKN0X/TalkCtrl) | – |
| TapoCtrl | Tapo plugs, bulbs and cameras on your home network | [TapoCtrl](https://github.com/VoidedKN0X/TapoCtrl) | [TapoCtrl-Linux](https://github.com/VoidedKN0X/TapoCtrl-Linux) |
| TextCtrl | Private SMS and MMS messaging | [TextCtrl](https://github.com/VoidedKN0X/TextCtrl) | – |
| TrueCtrl | Monitor and manage your TrueNAS server | [TrueCtrl](https://github.com/VoidedKN0X/TrueCtrl) | [TrueCtrl-Linux](https://github.com/VoidedKN0X/TrueCtrl-Linux) |
| TubeCtrl | YouTube without ads, with SponsorBlock, Return YouTube Dislike and DeArrow | [TubeCtrl](https://github.com/VoidedKN0X/TubeCtrl) | [TubeCtrl-Linux](https://github.com/VoidedKN0X/TubeCtrl-Linux) |
| VaultCtrl | Bitwarden and Vaultwarden password manager | [VaultCtrl](https://github.com/VoidedKN0X/VaultCtrl) | [VaultCtrl-Linux](https://github.com/VoidedKN0X/VaultCtrl-Linux) |
| WakeCtrl | Keep the screen awake, per app or while charging | [WakeCtrl](https://github.com/VoidedKN0X/WakeCtrl) | – |
| WrtCtrl | Manage your OpenWrt router | [WrtCtrl](https://github.com/VoidedKN0X/WrtCtrl) | [WrtCtrl-Linux](https://github.com/VoidedKN0X/WrtCtrl-Linux) |

## License

GPL-3.0-only, like MemoCtrl. MemoCtrl is an independent app and isn't made by or affiliated with the
Memos project.

Not possible on Phosh: **Hide in screenshots** and **Hide in recent apps** (apps can't hide
themselves from screenshots or the app switcher there; the settings are still kept in settings
files), hiding other apps' floating windows over the lock and sign-in screens, Android's local-network permission
and notification permission (Linux has neither), and the Android Keystore (the login lives in the
keyring instead). **Android's share sheet** doesn't exist: Share opens the "Open with" app chooser
with the memo's text as a file, and Share link copies the link. **The camera writing straight into
the memo** (Android's capture intent): Linux camera apps save into Pictures themselves, so
**Take a photo** opens the camera app and attaches the photos it saved when you come back. Background
sync runs from NtfyCtrl's timer when NtfyCtrl is installed (it starts MemoCtrl for a moment), and
otherwise while MemoCtrl runs (it then keeps running with the window closed and starts at login),
not at a moment the system picks. **Colours from the wallpaper**: Phosh has no wallpaper colours (Material
You), so "Colour from wallpaper" uses the accent colour picked in the phone's settings, and works
out every other tone from it, as the Android app does from its own colour.
