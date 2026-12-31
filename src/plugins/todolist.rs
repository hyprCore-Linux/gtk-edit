//! Todo List — clean status markers and divider lines from the active document
//! (ported from the gedit todo-list plugin). Ctrl+Shift+R moves marked items
//! above the dash divider and in-progress items just below it.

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
            "Move Marked Todos",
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
        "Start cleans status markers (💤 ✓ …) and normalizes divider lines in the active document.\n\nMove Marked (Ctrl+Shift+R) moves items starting with 💤 or ✓ above the ➖️ divider and items starting with ... just below it.",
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
    let message = match (moved.count, moved.in_progress) {
        (above, 0) => format!("Moved {above} todo item(s) above the divider"),
        (0, below) => format!("Moved {below} in-progress item(s) below the divider"),
        (above, below) => format!(
            "Moved {above} todo item(s) above the divider and {below} in-progress item(s) below it"
        ),
    };
    status.set_text(&message);
}

struct MovedItems {
    /// Byte offset in the original text where `tail` replaces the rest.
    start: usize,
    tail: String,
    count: usize,
    in_progress: usize,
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

fn is_in_progress(line: &str) -> bool {
    line.trim_start().starts_with("...")
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// End (exclusive) of the item at `lines[start]`, including its children.
fn item_end(lines: &[&str], start: usize) -> usize {
    let indent = indent_of(lines[start]);
    let mut end = start + 1;
    for (j, line) in lines.iter().enumerate().skip(end) {
        if !is_blank(line) {
            if indent_of(line) <= indent {
                break;
            }
            end = j + 1;
        }
    }
    end
}

/// Copy an item, lining nested items up with the top level.
fn lift<'a>(item: &[&'a str], base: usize) -> Vec<&'a str> {
    let shift = indent_of(item[0]) - base;
    item.iter()
        .map(|l| if is_blank(l) { "" } else { &l[shift..] })
        .collect()
}

/// Drop the separator that followed a removed item so gaps don't pile up.
fn skip_separator(lines: &[&str], mut i: usize, kept: &[&str]) -> usize {
    if kept.last().map_or(true, |l| is_blank(l)) {
        while i < lines.len() && is_blank(lines[i]) {
            i += 1;
        }
    }
    i
}

/// Move every 💤 / ✓ item below the dash divider to just above it and every
/// ... item to just below it, keeping their order. More deeply indented
/// lines under an item travel with it.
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
    let mut progress: Vec<Vec<&str>> = Vec::new();
    let mut rest: Vec<&str> = Vec::new();
    // Index in `rest` where in-progress items go: after any that are
    // already in place directly below the divider.
    let mut slot: Option<usize> = None;
    let mut placed_end = 0;
    let mut i = 0;
    while i < body.len() {
        let line = body[i];
        if is_marked(line) {
            let end = item_end(body, i);
            items.push(lift(&body[i..end], base));
            i = skip_separator(body, end, &rest);
            continue;
        }
        if slot.is_none() && i >= placed_end && !is_blank(line) {
            if is_in_progress(line) {
                placed_end = item_end(body, i);
            } else {
                slot = Some(rest.len());
            }
        }
        if slot.is_some() && is_in_progress(line) {
            let end = item_end(body, i);
            let block = &body[i..end];
            // Marked children still go above the divider.
            let mut kept = vec![block[0]];
            let mut j = 1;
            while j < block.len() {
                if is_marked(block[j]) {
                    let child_end = item_end(block, j);
                    items.push(lift(&block[j..child_end], base));
                    j = skip_separator(block, child_end, &kept);
                } else {
                    kept.push(block[j]);
                    j += 1;
                }
            }
            while kept.last().is_some_and(|l| is_blank(l)) {
                kept.pop();
            }
            progress.push(lift(&kept, base));
            i = skip_separator(body, end, &rest);
            continue;
        }
        rest.push(line);
        i += 1;
    }

    if items.is_empty() && progress.is_empty() {
        return Err("No todo items to move below the divider");
    }

    if let (Some(at), false) = (slot, progress.is_empty()) {
        let mut moved: Vec<&str> = Vec::new();
        if gap && at > 0 && !is_blank(rest[at - 1]) {
            moved.push("");
        }
        for item in &progress {
            moved.extend(item);
            if gap {
                moved.push("");
            }
        }
        rest.splice(at..at, moved);
    }

    let mut out: Vec<&str> = Vec::new();
    if !items.is_empty() {
        if gap {
            out.push("");
        }
        for item in &items {
            out.extend(item);
            if gap {
                out.push("");
            }
        }
    }
    out.push(lines[divider]);
    out.extend(rest);

    Ok(MovedItems {
        start: lines[..divider].iter().map(|l| l.len() + 1).sum(),
        tail: out.join("\n"),
        count: items.len(),
        in_progress: progress.len(),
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
        "Simple TODO helper that cleans status markers and divider lines (Ctrl+R) or arranges marked items around the divider (Ctrl+Shift+R).",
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
        let want = format!("notes\n\n{b}\n\n    💤 a\n\n    ✓ c\n\n{d}\n\n    ...d\n\n    b\n");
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
    fn moves_in_progress_items_below_divider() {
        let d = long_dash_line();
        let input = format!("\n{d}\n\n    ...a\n\n    b...\n\n    ....c\n        child\n\n    e\n\n    ...f\n");
        let want = format!("\n{d}\n\n    ...a\n\n    ....c\n        child\n\n    ...f\n\n    b...\n\n    e\n");
        assert_eq!(apply(&input), want);
        assert!(move_marked_above_divider(&want).is_err());
    }

    #[test]
    fn splits_marked_children_from_in_progress_items() {
        let d = long_dash_line();
        let input = format!("{d}\n✓ a\n...b\n  ✓ c\nd\n  ...e\n...f\n  g\n  💤 h");
        let want = format!("✓ a\n✓ c\n💤 h\n{d}\n...b\n...e\n...f\n  g\nd");
        assert_eq!(apply(&input), want);
    }

    #[test]
    fn requires_divider() {
        assert!(move_marked_above_divider("✓ a\n").is_err());
    }
}
