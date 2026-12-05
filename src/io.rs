//! Document load/save with encoding, backups, and external modification checks.

use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use encoding_rs::Encoding;
use gtk4 as gtk;
use gtk::prelude::*;

use crate::config::EditorConfig;
use crate::document::{Document, NewlineType};

pub fn detect_newline(text: &str) -> NewlineType {
    if text.contains("\r\n") {
        NewlineType::CrLf
    } else if text.contains('\r') {
        NewlineType::Cr
    } else {
        NewlineType::Lf
    }
}

fn decode_bytes(bytes: &[u8], preferred: &[&str]) -> (String, String) {
    for name in preferred {
        if *name == "CURRENT" {
            let (cow, _, had_errors) = encoding_rs::UTF_8.decode(bytes);
            if !had_errors {
                return (cow.into_owned(), "UTF-8".into());
            }
            continue;
        }
        if let Some(enc) = Encoding::for_label(name.as_bytes()) {
            let (cow, _, had_errors) = enc.decode(bytes);
            if !had_errors {
                return (cow.into_owned(), enc.name().to_string());
            }
        }
    }
    let (cow, enc, _) = encoding_rs::UTF_8.decode(bytes);
    (cow.into_owned(), enc.name().to_string())
}

/// True when content looks like binary / non-text (not suitable for the editor).
pub fn is_binary_content(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    // NUL bytes are a strong binary signal.
    if bytes.contains(&0) {
        return true;
    }
    // Sample up to 8 KiB for control characters outside common whitespace.
    let sample = &bytes[..bytes.len().min(8192)];
    let mut suspicious = 0usize;
    for &b in sample {
        let is_textish = b == b'\t'
            || b == b'\n'
            || b == b'\r'
            || (0x20..=0x7E).contains(&b)
            || b >= 0x80; // allow UTF-8 / high bytes
        if !is_textish {
            suspicious += 1;
        }
    }
    // More than ~10% odd control bytes → treat as binary.
    suspicious * 10 > sample.len()
}

pub fn non_text_message(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    format!(
        "“{name}” does not appear to be a text file.\n\n\
         GTK Edit can only open plain text documents. \
         Binary files (images, archives, executables, and similar) cannot be edited here."
    )
}

/// Expand `~` / `~/…`. Relative paths stay relative.
pub fn expand_user_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    let text = text.trim();
    if text == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    }
    if let Some(rest) = text.strip_prefix("~/") {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        return home.join(rest);
    }
    PathBuf::from(text)
}

/// Resolve a command-line path. Absolute paths and `file://` URIs stay put.
/// Relative paths join the terminal working directory, then this process's
/// directory, so a second instance does not resolve them against Home.
pub fn resolve_cli_path(arg: &std::ffi::OsStr, cwd: Option<&Path>) -> PathBuf {
    let text = arg.to_string_lossy();
    let text = text.trim();
    if let Some(rest) = text.strip_prefix("file://") {
        let path = PathBuf::from(rest.split('?').next().unwrap_or(rest));
        return path.canonicalize().unwrap_or(path);
    }
    let path = expand_user_path(Path::new(text));
    if path.is_absolute() {
        return path.canonicalize().unwrap_or(path);
    }
    let base = cwd
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let joined = base.join(path);
    joined.canonicalize().unwrap_or(joined)
}

/// Resolve a path the user typed. Absolute and `~/` paths stand alone.
/// Relative paths are tried against `bases` (document folder, then the
/// caller’s working directory) so `notes.txt` opens next to the current file.
pub fn resolve_user_path(path: &Path, bases: &[PathBuf]) -> PathBuf {
    let path = expand_user_path(path);
    if path.is_absolute() {
        return path.canonicalize().unwrap_or(path);
    }
    for base in bases {
        let base = if base.is_dir() {
            base.clone()
        } else {
            base.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| base.clone())
        };
        let candidate = base.join(&path);
        if candidate.exists() {
            return candidate.canonicalize().unwrap_or(candidate);
        }
    }
    if let Some(base) = bases.first() {
        let base = if base.is_dir() {
            base.clone()
        } else {
            base.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| base.clone())
        };
        return base.join(path);
    }
    path
}

pub fn load_path(
    doc: &Document,
    path: &Path,
    cfg: &EditorConfig,
    auto_encodings: &[String],
) -> Result<(), String> {
    let bytes = fs::read(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("Couldn't find “{}”.", path.display()),
        std::io::ErrorKind::PermissionDenied => {
            format!("Permission denied for “{}”.", path.display())
        }
        _ => format!("Couldn't open “{}”.\n\n{e}", path.display()),
    })?;
    if is_binary_content(&bytes) {
        return Err(non_text_message(path));
    }
    let prefs: Vec<&str> = auto_encodings.iter().map(|s| s.as_str()).collect();
    let (text, encoding) = decode_bytes(&bytes, &prefs);
    // Reject content that still isn't valid enough as editable text (replacement chars
    // from forced UTF-8 decode of binary can pass the byte heuristic in rare cases).
    let char_count = text.chars().count();
    let replacement_count = text.chars().filter(|c| *c == '\u{FFFD}').count();
    if char_count > 0 && replacement_count > char_count.saturating_div(20).max(8) {
        return Err(non_text_message(path));
    }
    let nl = detect_newline(&text);
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    doc.set_text(&normalized);
    *doc.encoding.borrow_mut() = encoding;
    *doc.newline.borrow_mut() = nl;
    doc.set_path(Some(path.to_path_buf()));
    if let Ok(meta) = fs::metadata(path) {
        *doc.mtime.borrow_mut() = meta.modified().ok();
        *doc.readonly.borrow_mut() = meta.permissions().readonly();
    }
    *doc.ignored_disk_mtime.borrow_mut() = None;
    doc.disk_change_prompt_open.set(false);
    doc.apply_editor_config(cfg);
    Ok(())
}

pub fn save_path(doc: &Document, path: &Path, cfg: &EditorConfig) -> Result<(), String> {
    if cfg.ensure_trailing_newline {
        doc.ensure_trailing_newline();
    }
    let mut text = doc.text();
    match *doc.newline.borrow() {
        NewlineType::Lf => {}
        NewlineType::Cr => text = text.replace('\n', "\r"),
        NewlineType::CrLf => text = text.replace('\n', "\r\n"),
    }

    let enc_name = doc.encoding.borrow().clone();
    let bytes = if let Some(enc) = Encoding::for_label(enc_name.as_bytes()) {
        let (encoded, _, _) = enc.encode(&text);
        encoded.into_owned()
    } else {
        text.into_bytes()
    };

    if cfg.create_backup_copy && path.exists() {
        let backup = PathBuf::from(format!(
            "{}{}",
            path.display(),
            cfg.backup_copy_extension
        ));
        let _ = fs::copy(path, &backup);
    }

    fs::write(path, &bytes).map_err(|e| e.to_string())?;
    doc.set_path(Some(path.to_path_buf()));
    doc.set_modified(false);
    if let Ok(meta) = fs::metadata(path) {
        *doc.mtime.borrow_mut() = meta.modified().ok();
    }
    *doc.ignored_disk_mtime.borrow_mut() = None;
    doc.disk_change_prompt_open.set(false);
    Ok(())
}

pub fn externally_modified(doc: &Document) -> bool {
    let Some(path) = doc.path() else {
        return false;
    };
    let Some(old) = *doc.mtime.borrow() else {
        return false;
    };
    match fs::metadata(&path).and_then(|m| m.modified()) {
        Ok(new) => {
            if new <= old {
                return false;
            }
            // User already chose Ignore for this disk revision.
            if doc.ignored_disk_mtime.borrow().as_ref() == Some(&new) {
                return false;
            }
            true
        }
        Err(_) => false,
    }
}

/// Current on-disk mtime (if the file still exists).
pub fn disk_mtime(doc: &Document) -> Option<SystemTime> {
    let path = doc.path()?;
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// True when this document was loaded from a path that is no longer on disk.
pub fn file_vanished(doc: &Document) -> bool {
    let Some(path) = doc.path() else {
        return false;
    };
    !path.exists()
}

pub fn show_io_error(parent: &impl IsA<gtk::Window>, title: &str, message: &str) {
    gtk_theme::present_message(Some(parent), title, message);
}

#[allow(dead_code)]
pub fn confirm_save(
    _parent: &impl IsA<gtk::Window>,
    title: &str,
) -> gtk::AlertDialog {
    gtk::AlertDialog::builder()
        .modal(true)
        .message(format!("Save changes to document \"{title}\" before closing?"))
        .detail("If you don't save, changes will be permanently lost.")
        .buttons(["Close without Saving", "Cancel", "Save"])
        .cancel_button(1)
        .default_button(2)
        .build()
}

/// Autosave helper — returns true if a save was performed.
pub fn maybe_autosave(doc: &Rc<Document>, cfg: &EditorConfig) -> bool {
    if !cfg.auto_save || !doc.is_modified() {
        return false;
    }
    let Some(path) = doc.path() else {
        return false;
    };
    save_path(doc, &path, cfg).is_ok()
}

#[allow(dead_code)]
pub fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Open gtk-files on this path (reveals a file in its folder).
pub fn reveal_in_files(path: &Path) {
    if std::process::Command::new("gtk-files").arg(path).spawn().is_ok() {
        return;
    }
    let folder = path.parent().unwrap_or(path);
    let _ = std::process::Command::new("xdg-open").arg(folder).spawn();
}
