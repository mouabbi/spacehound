//! The bottom line and the help screen.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use spacehound_core::format::size;
use spacehound_core::{t, tn};

use super::{AMBER, BRIGHT, FAINT, FG, Hint, Hit, MUTED, PANEL, RED, UNDER_HELP, Ui, bold, fit, hint, put, put_right, style, width};
use crate::app::{App, Confirm, CulpritState, Pane, Tool};
use crate::input::Cmd;

// ---- bottom line -----------------------------------------------------------------------

pub(super) fn bottom_line(buf: &mut Buffer, ui: &mut Ui, app: &App, x0: u16, right: u16, y: u16) {
    let mut keys: Vec<(&'static str, &'static str, Cmd)> = Vec::new();
    if app.searching {
        // Letters type into the search: only the keys that do something else.
        let keys = [
            ("↑↓", t!("key.move"), Cmd::Down),
            ("enter", t!("key.keep_search"), Cmd::CloseSearch),
            ("esc", t!("key.clear_search"), Cmd::ClearSearch),
        ];
        let mut x = x0;
        for (k, l, c) in keys {
            x = Hint { key_color: MUTED, color: FAINT, ..hint(k, l, c) }.draw(buf, ui, x, y, right) + 3;
        }
        return;
    }
    if app.pane == Pane::List {
        let entries = app.entries();
        let item = entries.get(app.row);
        keys.push(("↑↓", t!("key.move"), Cmd::Down));
        if item.is_some_and(|i| i.dir) {
            keys.push(("→", t!("hint.open"), Cmd::Open));
        }
        keys.push(("←", t!("key.back"), Cmd::Back));
        if item.is_some_and(|i| matches!(app.culprits.get(&i.path), Some(CulpritState::Done(c)) if !c.chain.is_empty())) {
            keys.push(("g", t!("key.culprit"), Cmd::Culprit));
        }
        keys.push(("f", t!("ui.junk_only"), Cmd::Filter));
        keys.push(("o", t!("key.reveal"), Cmd::Reveal));
        if !app.in_system() {
            keys.push(("del", t!("key.remove"), Cmd::Remove));
            if item.is_some_and(|i| app.is_marked(&i.path) || app.blocked(Some(i)).is_none()) {
                keys.push(("m", t!("key.mark"), Cmd::Mark));
            }
        }
        if item.is_some_and(|i| app.uninstall_for(i).is_some()) {
            keys.push(("u", t!("key.uninstall"), Cmd::Uninstall));
        }
        for tool in app.tools() {
            keys.push(match tool {
                Tool::StorageSense => ("s", t!("key.storage_sense_short"), Cmd::Tool(tool)),
                Tool::DiskCleanup => ("n", t!("key.disk_cleanup_short"), Cmd::Tool(tool)),
            });
        }
        // Last, so they give way first when the window is narrow; ? lists them.
        if app.sortable() {
            keys.push(("/", t!("key.search"), Cmd::Search));
            keys.push(("s", t!("key.sort"), Cmd::Sort));
            keys.push(("t", t!("key.type"), Cmd::Type));
        }
    } else {
        keys.push(("↑↓", t!("key.category"), Cmd::Down));
        keys.push(("→", t!("key.look_inside"), Cmd::Open));
        keys.push(("f", t!("ui.junk_only"), Cmd::Filter));
        if app.can_clear(app.selected) || app.suggestion().is_some() {
            keys.push(("c", t!("key.clear"), Cmd::Clear));
        }
        if app.drives.len() > 1 {
            keys.push(("v", t!("key.drive"), Cmd::NextDrive));
        }
        keys.push(("r", t!("key.rescan"), Cmd::Rescan));
        if app.can_elevate() {
            keys.push(("a", t!("key.admin"), Cmd::Admin));
        }
        // Last, so it gives way first when the window is narrow; ? lists it.
        keys.push(("b", t!("key.largest"), Cmd::Largest));
    }
    keys.push(("q", t!("key.quit"), Cmd::Quit));
    keys.push(("?", t!("key.keys"), Cmd::Help));

    // What is marked comes first, and stays when the keys give way.
    let x0 = marked_line(buf, ui, app, x0, right, y);

    let mut hints: Vec<Hint> = keys.into_iter().map(|(k, l, c)| Hint { key_color: MUTED, color: FAINT, ..hint(k, l, c) }).collect();
    let note = app.note.clone().unwrap_or_default();
    let room = right.saturating_sub(x0);
    let note_room = if note.is_empty() { 0 } else { width(&note).min(room) + 2 };
    // Too narrow for every key: the ones before "q quit" go first; "? keys" always stays.
    let total = |hints: &[Hint]| hints.iter().map(|h| h.len() + 3).sum::<u16>();
    while hints.len() > 1 && total(&hints) + note_room > room {
        let index = hints.len().saturating_sub(3);
        hints.remove(index);
    }
    let mut x = x0;
    for h in &hints {
        x = h.draw(buf, ui, x, y, right) + 3;
    }
    if !note.is_empty() {
        let text = fit(&note, right.saturating_sub(x));
        put_right(buf, right, y, &text, style(MUTED));
    }
}

/// "3 marked · 18.4 GB · x remove marked" at the start of the bottom line;
/// once x is pressed, how many go where; while they go, how far it got.
/// Returns where the keys may start.
fn marked_line(buf: &mut Buffer, ui: &mut Ui, app: &App, x0: u16, right: u16, y: u16) -> u16 {
    if let Some((done, total)) = app.batch {
        return put(buf, x0, y, right, &t!("ui.removing_n", n = done + 1, total = total), style(AMBER)) + 3;
    }
    if app.marks.is_empty() {
        return x0;
    }
    let (count, bytes) = app.marked_total();
    if app.confirm == Some(Confirm::Marked) {
        let marker = app.marker();
        let for_good = app.marks.iter().filter(|m| m.for_good).count();
        let good = if for_good > 0 { format!(" · {}", t!("ui.n_for_good", n = for_good)) } else { String::new() };
        // "for good" and the marker survive narrow windows: shorter words before cutting them.
        let candidates = [
            format!("{} · {} · {}{marker}", t!("ui.x_again_to", n = count), size(bytes), app.marks_go()),
            format!("{} · {}{good}{marker}", t!("ui.x_again_n", n = count), size(bytes)),
            format!("{}{good}{marker}", t!("ui.x_again")),
        ];
        let [.., last] = &candidates;
        let text = candidates.iter().find(|t| x0 + width(t) <= right).unwrap_or(last);
        let end = put(buf, x0, y, right, text, bold(RED));
        ui.hits.push((Rect::new(x0, y, end - x0, 1), Hit::Cmd(Cmd::RemoveMarked)));
        return end + 3;
    }
    let x = put(buf, x0, y, right, &format!("{} · {}", tn!("ui.marked", count), size(bytes)), bold(AMBER));
    let x = put(buf, x, y, right, " · ", style(FAINT));
    let busy = app.action.is_some() || app.removing.is_some();
    let h = Hint { key_color: if busy { FAINT } else { RED }, color: MUTED, ..hint("x", t!("key.remove_marked"), Cmd::RemoveMarked) };
    h.draw(buf, ui, x, y, right) + 3
}

/// Every key, grouped, for the list that opens with ?.
type KeyGroup = (&'static str, Vec<(&'static str, &'static str)>);

pub(super) fn keys() -> [KeyGroup; 5] {
    [
        (
            t!("keys.move"),
            vec![
                ("↑↓ j k", t!("key.move")),
                ("PgUp PgDn", t!("keys.ten_rows")),
                ("Home End", t!("keys.first_last")),
                ("Tab", t!("keys.switch")),
            ],
        ),
        (
            t!("keys.look"),
            vec![
                ("→ l Enter", t!("keys.open")),
                ("← h Esc", t!("key.back")),
                ("g", t!("keys.culprit")),
                ("f", t!("keys.junk")),
                ("b", t!("keys.largest")),
                ("/", t!("keys.search")),
                ("s", t!("keys.sort")),
                ("t", t!("keys.type")),
                ("o space", t!("hint.reveal")),
                ("s", t!("keys.storage_sense")),
                ("n", t!("keys.disk_cleanup")),
            ],
        ),
        (
            t!("keys.act"),
            vec![
                ("d Del", t!("keys.remove")),
                ("m", t!("keys.mark")),
                ("x", t!("keys.remove_marked")),
                ("p", t!("keys.keep")),
                ("c", t!("keys.clear")),
                ("u", t!("keys.uninstall")),
                ("a", t!("keys.admin")),
            ],
        ),
        (t!("keys.drives"), vec![("v V", t!("keys.next_drive")), ("1-9", t!("keys.drive_number")), ("r", t!("key.rescan"))]),
        (t!("keys.more"), vec![("?", t!("keys.these")), ("q", t!("key.quit")), (t!("keys.mouse_key"), t!("keys.mouse"))]),
    ]
}

/// The list of keys, in two columns over a dimmed view. ?, Esc or q closes
/// it, and so does a click anywhere. It also closes when the window gets too
/// small to show it (see `draw`).
pub(super) fn help(buf: &mut Buffer, ui: &mut Ui, area: Rect) {
    // Dim what is underneath, and let a click anywhere close the list.
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            buf[(x, y)].set_fg(UNDER_HELP);
        }
    }
    ui.hits.clear();
    ui.hits.push((area, Hit::Cmd(Cmd::Help)));

    const KEY: u16 = 10;
    let all = keys();
    // Twenty wide in English; as wide as the longest words in another language.
    let words = all.iter().flat_map(|(_, keys)| keys.iter().map(|(_, what)| width(what))).max().unwrap_or(0).max(20);
    let column = KEY + 2 + words;
    let (left, right) = all.split_at(2);
    let rows = |groups: &[KeyGroup]| groups.iter().map(|(_, keys)| keys.len() as u16 + 2).sum::<u16>() - 1;
    let w = (column * 2 + 4 + 6).min(area.width);
    let h = (rows(left).max(rows(right)) + 4).min(area.height);
    let panel = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    buf.set_style(panel, Style::default().bg(PANEL));
    for y in panel.top()..panel.bottom() {
        for x in panel.left()..panel.right() {
            buf[(x, y)].set_symbol(" ");
        }
    }

    let limit = panel.right() - 3;
    let x0 = panel.x + 3;
    let top = panel.y + 1;
    put(buf, x0, top, limit, t!("key.keys"), bold(FG));
    put_right(buf, limit, top, &format!("? esc q  {}", t!("keys.close")), style(FAINT));
    for (index, groups) in [left, right].into_iter().enumerate() {
        let x = x0 + index as u16 * (column + 4);
        let mut y = top + 2;
        for (title, keys) in groups {
            put(buf, x, y, limit, title, style(MUTED));
            y += 1;
            for (key, what) in keys {
                put(buf, x, y, limit, key, bold(FG));
                put(buf, x + KEY + 2, y, limit, what, style(BRIGHT));
                y += 1;
            }
            y += 1;
        }
    }
}
