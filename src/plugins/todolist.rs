//! Todo List — clean status markers and divider lines from the active document
//! (ported from the gedit todo-list plugin). Ctrl+Shift+R moves marked items
//! above the dash divider.

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;

use crate::plugin::activatable::{Plugin, PluginInfo, WindowActivatable, WindowContext};
use crate::plugins::{info, make_factory};

fn long_dash_line() -> String {
    "➖️".repeat(58)
}

fn long_block_line() -> String {
    "🬂".repeat(72)
}

struct TodoListPlugin {
    info: PluginInfo,
}

impl Plugin for TodoListPlugin {
    fn info(&self) -> &PluginInfo {
        &self.info
    }
    fn as_window(&mut self) -> Option<&mut dyn WindowActivatable> {
        Some(self)
    }
}

impl WindowActivatable for TodoListPlugin {
    fn activate(&mut self, ctx: &WindowContext) {
        let win = ctx.window.clone();
        let action = gio::SimpleAction::new("todo-list", None);
        let status = ctx.status_label.clone();
        action.connect_activate(move |_, _| show_todo_dialog(&win, &status));
        ctx.window.add_action(&action);
        ctx.menu_icons.borrow_mut().append(
            &ctx.tools_menu,
            "Todo List…",
            "win.todo-list",
            "view-list-symbolic",
        );

        let win = ctx.window.clone();
        let status = ctx.status_label.clone();
        let move_action = gio::SimpleAction::new("todo-move-marked", None);
        move_action.connect_activate(move |_, _| run_move_marked(&win, &status));
        ctx.window.add_action(&move_action);
        ctx.menu_icons.borrow_mut().append(
            &ctx.tools_menu,
            "Move Marked Todos Above Divider",
            "win.todo-move-marked",
            "go-up-symbolic",
        );

        if let Some(app) = ctx.window.application() {
            app.set_accels_for_action("win.todo-list", &["<Primary>r"]);
            app.set_accels_for_action("win.todo-move-marked", &["<Primary><Shift>r"]);
        }
    }

    fn deactivate(&mut self) {}
}

fn show_todo_dialog(win: &gtk::ApplicationWindow, status: &gtk::Label) {
    let dialog = gtk::Window::builder()
        .title("TODO List")
        .transient_for(win)
        .modal(true)
        .default_width(320)
        .default_height(120)
        .build();
    gtk_theme::style_dialog(&dialog);

    let hint = gtk::Label::new(Some(
        "Start cleans status markers (💤 ✓ …) and normalizes divider lines in the active document.\n\nMove Marked (Ctrl+Shift+R) moves items starting with 💤 or ✓ above the ➖️ divider.",
    ));
    hint.set_wrap(true);
    hint.set_xalign(0.0);
    hint.add_css_class("dim-label");

    let start = gtk_theme::labeled_button("media-playback-start-symbolic", "Start");
    start.add_css_class("suggested-action");
    let close = gtk_theme::labeled_button(gtk_theme::icon_for_label("Close"), "Close");
    let move_marked = gtk_theme::labeled_button("go-up-symbolic", "Move Marked");
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    buttons.set_halign(gtk::Align::End);
    buttons.append(&close);
    buttons.append(&move_marked);
    buttons.append(&start);

    let outer = gtk::Box::new(gtk::Orientation::Vertical, 12);
    outer.set_margin_top(16);
    outer.set_margin_bottom(16);
    outer.set_margin_start(16);
    outer.set_margin_end(16);
    outer.append(&hint);
    outer.append(&buttons);
    dialog.set_child(Some(&outer));

    {
        let d = dialog.clone();
        close.connect_clicked(move |_| d.close());
    }
    {
        let d = dialog.clone();
        let win = win.clone();
        start.connect_clicked(move |_| {
            run_todo_cleanup(&win);
            d.close();
        });
    }
    {
        let d = dialog.clone();
        let win = win.clone();
        let status = status.clone();
        move_marked.connect_clicked(move |_| {
            run_move_marked(&win, &status);
            d.close();
        });
    }
    dialog.present();
}

fn run_move_marked(win: &gtk::ApplicationWindow, status: &gtk::Label) {
    let Some(tab) = crate::window::current_tab_from_window(win) else {
        return;
    };
    if !tab.view.is_editable() {
        return;
    }
    let buffer = &tab.document.buffer;
    let text = buffer
        .text(&buffer.start_iter(), &buffer.end_iter(), true)
        .to_string();

    let moved = match move_marked_above_divider(&text) {
        Ok(moved) => moved,
        Err(message) => {
            status.set_text(message);
            return;
        }
    };

    // Everything before the divider is untouched, so only replace the tail.
    let offset = text[..moved.start].chars().count() as i32;
    buffer.begin_user_action();
    let mut s = buffer.iter_at_offset(offset);
    let mut e = buffer.end_iter();
    buffer.delete(&mut s, &mut e);
    buffer.insert(&mut s, &moved.tail);
    buffer.end_user_action();

    buffer.place_cursor(&buffer.iter_at_offset(offset));
    tab.view
        .scroll_to_mark(&buffer.get_insert(), 0.1, true, 0.0, 0.1);
    status.set_text(&format!("Moved {} todo item(s) above the divider", moved.count));
}

struct MovedItems {
    /// Byte offset in the original text where `tail` replaces the rest.
    start: usize,
    tail: String,
    count: usize,
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn is_dash_divider(line: &str) -> bool {
    let line = line.trim();
    line.chars().filter(|&c| c == '➖').count() >= 10
        && line.chars().all(|c| c == '➖' || c == '\u{fe0f}')
}

fn is_marked(line: &str) -> bool {
    line.trim_start().starts_with(['💤', '✓'])
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// Move every 💤 / ✓ item below the dash divider to just above it, keeping
/// their order. More deeply indented lines under an item travel with it.
fn move_marked_above_divider(text: &str) -> Result<MovedItems, &'static str> {
    let lines: Vec<&str> = text.split('\n').collect();
    let Some(divider) = lines.iter().position(|l| is_dash_divider(l)) else {
        return Err("No ➖️ divider line found");
    };
    let body = &lines[divider + 1..];
    let base = body
        .iter()
        .filter(|l| !is_blank(l))
        .map(|l| indent_of(l))
        .min()
        .unwrap_or(0);

    // Keep the document's spacing: blank-separated lists stay separated.
    let mut top_level = 0;
    let mut spaced = 0;
    for (i, line) in body.iter().enumerate() {
        if !is_blank(line) && indent_of(line) == base {
            top_level += 1;
            if i > 0 && is_blank(body[i - 1]) {
                spaced += 1;
            }
        }
    }
    let gap = spaced * 2 >= top_level;

    let mut items: Vec<Vec<&str>> = Vec::new();
    let mut rest: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < body.len() {
        let line = body[i];
        if !is_marked(line) {
            rest.push(line);
            i += 1;
            continue;
        }
        let indent = indent_of(line);
        let mut end = i + 1;
        let mut j = end;
        while j < body.len() {
            if !is_blank(body[j]) {
                if indent_of(body[j]) <= indent {
                    break;
                }
                end = j + 1;
            }
            j += 1;
        }
        // Line nested items up with the top level.
        let shift = indent - base;
        items.push(
            body[i..end]
                .iter()
                .map(|l| if is_blank(l) { "" } else { &l[shift..] })
                .collect(),
        );
        i = end;
        // Drop the separator that followed the item so gaps don't pile up.
        if rest.last().map_or(true, |l| is_blank(l)) {
            while i < body.len() && is_blank(body[i]) {
                i += 1;
            }
        }
    }

    if items.is_empty() {
        return Err("No 💤 or ✓ items below the divider");
    }

    let mut out: Vec<&str> = Vec::new();
    if gap {
        out.push("");
    }
    for item in &items {
        out.extend(item);
        if gap {
            out.push("");
        }
    }
    out.push(lines[divider]);
    out.extend(rest);

    Ok(MovedItems {
        start: lines[..divider].iter().map(|l| l.len() + 1).sum(),
        tail: out.join("\n"),
        count: items.len(),
    })
}

fn run_todo_cleanup(win: &gtk::ApplicationWindow) {
    let Some(tab) = crate::window::current_tab_from_window(win) else {
        return;
    };
    let buffer = &tab.document.buffer;
    let start = buffer.start_iter();
    let end = buffer.end_iter();
    let mut text = buffer.text(&start, &end, true).to_string();

    for marker in ["💤 ", "✓ ", "..."] {
        text = text.replace(marker, "");
    }

    let dash = long_dash_line();
    let block = long_block_line();
    text = text.replace(&dash, "");
    text = text.replace(&block, &format!("{block}\n{dash}"));

    let cleaned: String = text
        .split_inclusive('\n')
        .map(|line| {
            if line.trim().is_empty() {
                "\n".to_string()
            } else {
                line.to_string()
            }
        })
        .collect();
    let cleaned = cleaned.replace("\n\n\n", "\n");

    buffer.begin_user_action();
    let mut s = buffer.start_iter();
    let mut e = buffer.end_iter();
    buffer.delete(&mut s, &mut e);
    let mut at = buffer.start_iter();
    buffer.insert(&mut at, &cleaned);
    buffer.end_user_action();
}

pub fn factory() -> (PluginInfo, crate::plugin::activatable::PluginFactory) {
    let i = info(
        "todolist",
        "Todo List",
        "Simple TODO helper that cleans status markers and divider lines (Ctrl+R) or moves marked items above the divider (Ctrl+Shift+R).",
    );
    make_factory(i.clone(), move || Box::new(TodoListPlugin { info: i.clone() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(text: &str) -> String {
        let moved = move_marked_above_divider(text).unwrap();
        format!("{}{}", &text[..moved.start], moved.tail)
    }

    #[test]
    fn moves_marked_items_in_order() {
        let d = long_dash_line();
        let b = long_block_line();
        let input = format!("notes\n\n{b}\n{d}\n\n    💤 a\n    \n    b\n\n    ✓ c\n\n    ...d\n");
        let want = format!("notes\n\n{b}\n\n    💤 a\n\n    ✓ c\n\n{d}\n\n    b\n\n    ...d\n");
        assert_eq!(apply(&input), want);
        assert!(move_marked_above_divider(&want).is_err());
    }

    #[test]
    fn keeps_children_and_lifts_nested_items() {
        let d = long_dash_line();
        let input = format!("{d}\n\n    ✓ a\n\n        child\n\n    b\n\n        💤 c\n          note\n\n        e\n");
        let want = format!("\n    ✓ a\n\n        child\n\n    💤 c\n      note\n\n{d}\n\n    b\n\n        e\n");
        assert_eq!(apply(&input), want);
    }

    #[test]
    fn compact_list_stays_compact() {
        let d = long_dash_line();
        assert_eq!(apply(&format!("{d}\na\n✓ b\nc")), format!("✓ b\n{d}\na\nc"));
    }

    #[test]
    fn requires_divider() {
        assert!(move_marked_above_divider("✓ a\n").is_err());
    }
}
