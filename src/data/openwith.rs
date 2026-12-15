// SPDX-License-Identifier: GPL-3.0-only
//! "Show in Open with": the installed desktop entry declares no file types, so the phone never
//! picks MemoCtrl by itself to open files of a kind it isn't the natural app for. With the switch
//! on, the entry (the one in ~/.local/share/applications, which install.sh puts there and which
//! overrides a system-wide one) lists them, so other apps offer MemoCtrl in Open with and Share;
//! off, it lists them no longer. Applied at start too (a reinstall writes the plain entry again).

use gtk::glib;

/// What MemoCtrl opens: text and pictures.
const TYPES: &str = "text/plain;text/markdown;image/png;image/jpeg;image/webp;image/gif;";
const DESKTOP_ID: &str = "com.vknxworks.MemoCtrl.desktop";

/// Lists (or stops listing) [TYPES] in the desktop entry. Nothing happens when the entry isn't
/// installed (a test run, `cargo run`).
pub fn apply(on: bool) {
    let id = DESKTOP_ID;
    let user = glib::user_data_dir().join("applications").join(id);
    let text = match std::fs::read_to_string(&user) {
        Ok(t) => t,
        Err(_) => {
            // Installed system-wide only: an override in the user's folder, when there's something to add.
            if !on {
                return;
            }
            let Some(sys) = glib::system_data_dirs().into_iter().map(|d| d.join("applications").join(id)).find(|p| p.is_file()) else { return };
            let Ok(t) = std::fs::read_to_string(sys) else { return };
            t
        }
    };
    let new = with_types(&text, on);
    if new != text {
        if let Some(dir) = user.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = user.with_extension("desktop.tmp");
        if std::fs::write(&tmp, &new).is_ok() {
            let _ = std::fs::rename(&tmp, &user);
        }
    }
}

/// The entry's text with its MimeType line holding [TYPES] (besides what it always declares) or not.
fn with_types(text: &str, on: bool) -> String {
    let mine: Vec<&str> = TYPES.split(';').filter(|s| !s.is_empty()).collect();
    let mut out = Vec::new();
    let mut in_main = false;
    let mut done = false;
    let mut exec_at = None;
    for line in text.lines() {
        if line.starts_with('[') {
            if in_main && !done {
                // No MimeType line in the main group: add one after Exec.
                if let (true, Some(i)) = (on, exec_at) {
                    out.insert(i + 1, format!("MimeType={TYPES}"));
                }
                done = true;
            }
            in_main = line.trim() == "[Desktop Entry]";
        }
        if in_main && !done {
            if let Some(v) = line.strip_prefix("MimeType=") {
                let mut kept: Vec<&str> = v.split(';').filter(|s| !s.is_empty() && !mine.contains(s)).collect();
                if on {
                    kept.extend(mine.iter());
                }
                if !kept.is_empty() {
                    out.push(format!("MimeType={};", kept.join(";")));
                }
                done = true;
                continue;
            }
            if line.starts_with("Exec=") {
                exec_at = Some(out.len());
            }
        }
        out.push(line.to_string());
    }
    if in_main && !done && on {
        if let Some(i) = exec_at {
            out.insert(i + 1, format!("MimeType={TYPES}"));
        }
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str = "[Desktop Entry]\nType=Application\nName=X\nExec=x %U\nMimeTypeX=1\nStartupNotify=true\n\n[Desktop Action new]\nName=New\nExec=x --new\n";

    #[test]
    fn adds_and_removes() {
        let on = with_types(ENTRY, true);
        assert!(on.contains(&format!("Exec=x %U\nMimeType={TYPES}\n")));
        assert_eq!(on.matches("MimeType=").count(), 1);
        assert_eq!(with_types(&on, true), on);
        let off = with_types(&on, false);
        assert_eq!(off, ENTRY);
    }

    #[test]
    fn keeps_what_it_always_declares() {
        let e = "[Desktop Entry]\nExec=x %u\nMimeType=x-scheme-handler/x;\n";
        let on = with_types(e, true);
        assert!(on.starts_with("[Desktop Entry]\nExec=x %u\nMimeType=x-scheme-handler/x;"));
        assert_eq!(with_types(&on, false), e);
    }
}
