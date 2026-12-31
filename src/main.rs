//! gtk-edit: GTK4 + GtkSourceView 5 text editor (gedit feature port).

mod config;
mod document;
mod recent_host;
mod documents_panel;
#[allow(dead_code)]
mod encodings;
mod io;
mod markdown_preview;
mod panel;
// Plugin API keeps scaffolding for future/external plugins.
#[allow(dead_code)]
mod plugin;
#[allow(dead_code)]
mod plugins;
mod prefs;
mod print;
mod replace;
mod search;
mod statusbar;
mod tab;
mod window;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;

use config::Config;
use plugin::PluginEngine;
use window::{open_files, start_autosave, EditorWindow};

const APP_ID: &str = "org.hyprcore.GtkEdit";

fn prefer_color_emoji_renderer() {
    // Hyprland on hyprCore Linux pins GSK_RENDERER=cairo, which cannot paint COLRv1
    // Noto Color Emoji (they render as black-and-white outlines).
    if std::env::var("GSK_RENDERER")
        .map(|v| v.eq_ignore_ascii_case("cairo"))
        .unwrap_or(false)
    {
        std::env::set_var("GSK_RENDERER", "ngl");
    }
}

/// App-level overrides at USER priority so Adwaita's notebook accent bar and
/// 1px frames lose even when a session theme (hyprcore) reloads after chrome CSS.
fn install_tab_chrome_overrides() {
    let profile = gtk_theme::load_profile();
    // Match gtk-theme chrome_css_raw mixes so tabs stay visible vs editor bg.
    let surface = gtk_theme::mix_hex(profile.background, profile.foreground, 0.10);
    let surface_alt = gtk_theme::mix_hex(profile.background, profile.foreground, 0.18);
    let fg = profile.foreground;
    let bg = profile.background;
    let css = format!(
        r#"
notebook,
notebook.frame,
notebook > header,
notebook > header > tabs,
notebook > stack,
paned > separator,
paned > separator.wide {{
  border: none;
  border-width: 0;
  outline: none;
  box-shadow: none;
}}
notebook > header,
notebook > header.top,
notebook > header.bottom {{
  background: {surface};
  background-color: {surface};
  background-image: none;
  border: none;
  box-shadow: none;
  min-height: 2.4em;
}}
notebook > header > tabs > tab,
notebook > header.top > tabs > tab,
notebook > header.bottom > tabs > tab,
notebook > header.left > tabs > tab,
notebook > header.right > tabs > tab {{
  background: {surface};
  background-color: {surface};
  background-image: none;
  color: alpha({fg}, 0.65);
  border: none;
  border-width: 0;
  border-bottom: none;
  border-image: none;
  outline: none;
  box-shadow: none;
  border-radius: 0;
  min-height: 2.4em;
  padding: 6px 12px;
}}
notebook > header > tabs > tab:hover,
notebook > header.top > tabs > tab:hover {{
  background: alpha({fg}, 0.10);
  background-color: alpha({fg}, 0.10);
  color: {fg};
  box-shadow: none;
  border: none;
}}
notebook > header > tabs > tab:checked,
notebook > header > tabs > tab:checked:hover,
notebook > header > tabs > tab:checked:active,
notebook > header > tabs > tab:checked:backdrop,
notebook > header.top > tabs > tab:checked,
notebook > header.top > tabs > tab:checked:hover,
notebook > header.top > tabs > tab:checked:active,
notebook > header.top > tabs > tab:checked:backdrop,
notebook > header.bottom > tabs > tab:checked,
notebook > header.left > tabs > tab:checked,
notebook > header.right > tabs > tab:checked {{
  background: {surface_alt};
  background-color: {surface_alt};
  background-image: none;
  color: {fg};
  border: none;
  border-width: 0;
  border-bottom: none;
  border-image: none;
  outline: none;
  box-shadow: none;
}}
notebook > stack {{
  background-color: {bg};
  border: none;
  box-shadow: none;
}}
.gtk-content,
.side-panel,
scrolledwindow.gtk-content,
scrolledwindow.side-panel,
scrolledwindow.editor-view {{
  border: none;
  outline: none;
  box-shadow: none;
}}
"#
    );
    if let Some(display) = gdk::Display::default() {
        let provider = gtk::CssProvider::new();
        provider.load_from_data(&css);
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_USER,
        );
    }
}

fn main() -> glib::ExitCode {
    prefer_color_emoji_renderer();
    let app = gtk::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN | gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    app.connect_startup(|app| {
        // Register SourceView types
        sourceview5::View::static_type();
        install_app_actions(app);
        gtk::Window::set_default_icon_name(gtk_theme::app_icons::EDIT);
        gtk_theme::apply_chrome(gtk_theme::load_profile());
        install_tab_chrome_overrides();
    });

    app.connect_activate(|app| {
        let config = Rc::new(RefCell::new(Config::load()));
        let engine = PluginEngine::new(&config.borrow());
        let ew = EditorWindow::new(app, Rc::clone(&config), Rc::clone(&engine));

        // Session restore
        if config.borrow().session.restore_on_startup {
            let files: Vec<PathBuf> = config
                .borrow()
                .session
                .open_files
                .iter()
                .map(PathBuf::from)
                .filter(|p| p.exists())
                .collect();
            if !files.is_empty() {
                open_files(&ew, &files);
            }
        }

        start_autosave(Rc::clone(&ew));
        ew.present();
    });

    app.connect_open(|app, files, _| {
        let ew = ensure_window(app);
        let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).collect();
        open_files(&ew, &paths);
        ew.present();
    });

    app.connect_command_line(|app, cmdline| {
        let args = cmdline.arguments();
        let cwd = cmdline.cwd();
        let mut files = Vec::new();
        let mut encoding: Option<String> = None;
        let mut line: Option<i32> = None;
        let mut i = 0;
        while i < args.len() {
            let a = args[i].to_string_lossy();
            let a = a.trim();
            if i == 0 && Path::new(&args[i]).file_name().and_then(|n| n.to_str()) == Some("gtk-edit")
            {
                i += 1;
                continue;
            }
            if a == "--encoding" && i + 1 < args.len() {
                encoding = Some(args[i + 1].to_string_lossy().to_string());
                i += 2;
                continue;
            }
            if a.starts_with('+') && a != "+" {
                if let Ok(n) = a.trim_start_matches('+').parse::<i32>() {
                    line = Some(n);
                }
                i += 1;
                continue;
            }
            if a.starts_with('-') || a.is_empty() {
                i += 1;
                continue;
            }
            // A second instance forwards argv to the primary process, whose cwd
            // is not the terminal the user typed the command in.
            files.push(crate::io::resolve_cli_path(&args[i], cwd.as_deref()));
            i += 1;
        }

        if files.is_empty() {
            app.activate();
        }
        let ew = ensure_window(app);
        if !files.is_empty() {
            let mut docs = Vec::new();
            for path in &files {
                if path.is_dir() {
                    ew.sync_terminal_to_dir(path);
                } else {
                    docs.push(path.clone());
                }
            }
            open_files(&ew, &docs);
        }
        if let Some(enc) = encoding {
            if let Some(tab) = ew.current_tab() {
                *tab.document.encoding.borrow_mut() = enc;
            }
        }
        if let Some(line) = line {
            if let Some(tab) = ew.current_tab() {
                if let Some(iter) = tab.document.buffer.iter_at_line((line - 1).max(0)) {
                    tab.document.buffer.place_cursor(&iter);
                    tab.view.scroll_to_iter(&mut iter.clone(), 0.2, true, 0.0, 0.5);
                }
            }
        }
        ew.present();
        0
    });

    app.run()
}

fn install_app_actions(app: &gtk::Application) {
    let quit = gio::SimpleAction::new("quit", None);
    {
        let app = app.clone();
        quit.connect_activate(move |_, _| app.quit());
    }
    app.add_action(&quit);

    let new_window = gio::SimpleAction::new("new-window", None);
    {
        let app = app.clone();
        new_window.connect_activate(move |_, _| {
            let config = Rc::new(RefCell::new(Config::load()));
            let engine = PluginEngine::new(&config.borrow());
            let ew = EditorWindow::new(&app, config, engine);
            start_autosave(Rc::clone(&ew));
            ew.present();
        });
    }
    app.add_action(&new_window);
}

fn ensure_window(app: &gtk::Application) -> Rc<EditorWindow> {
    if let Some(win) = app.active_window() {
        if let Ok(aw) = win.downcast::<gtk::ApplicationWindow>() {
            if let Some(ew) = window::current_from_window(&aw) {
                return ew;
            }
        }
    }
    // Fallback: create
    let config = Rc::new(RefCell::new(Config::load()));
    let engine = PluginEngine::new(&config.borrow());
    let ew = EditorWindow::new(app, config, engine);
    start_autosave(Rc::clone(&ew));
    ew
}
