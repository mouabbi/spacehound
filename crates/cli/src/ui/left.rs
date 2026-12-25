//! The left column: the categories, and the quick wins under them.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use spacehound_core::categories::CategoryId;
use spacehound_core::format::gb;
use spacehound_core::scan::Phase;
use spacehound_core::t;

use super::{AMBER, BRIGHT, FAINT, FG, GREEN, Hit, LEFT, MUTED, RED, Ui, bold, put, put_right, rgb, style, width};
use crate::app::{App, Confirm, Pane};
use crate::input::Cmd;
use crate::meter;

pub(super) fn action_label(id: CategoryId) -> (&'static str, &'static str) {
    match id {
        CategoryId::Trash => (t!("action.empty_bin"), t!("action.emptying_bin")),
        _ => (t!("action.clear_caches"), t!("action.clearing_caches")),
    }
}

// ---- left column: categories --------------------------------------------------------

pub(super) fn categories(buf: &mut Buffer, ui: &mut Ui, app: &App, area: Rect) {
    let limit = area.right();
    put(buf, area.x + 2, area.y, limit, t!("ui.categories"), style(if app.pane == Pane::Sidebar { MUTED } else { FAINT }));
    let largest = app.scan.sizes.iter().copied().max().unwrap_or(1).max(1);
    for (i, id) in CategoryId::ALL.into_iter().enumerate() {
        let y = area.y + 2 + i as u16;
        if y >= area.bottom() {
            break;
        }
        let info = id.info();
        let selected = app.selected == id && !app.largest;
        let focused = selected && app.pane == Pane::Sidebar;
        let dimmed = app.hover.is_some_and(|h| h != id) && !selected;
        let bytes = app.scan.size(id);
        let marker = if focused {
            "›"
        } else if selected {
            "·"
        } else {
            " "
        };
        put(buf, area.x, y, limit, marker, bold(if selected { rgb(info.color) } else { FAINT }));
        put(buf, area.x + 2, y, limit, "■", style(rgb(info.color)));
        let name_style = if selected {
            bold(FG)
        } else if dimmed {
            style(FAINT)
        } else {
            style(BRIGHT)
        };
        put(buf, area.x + 4, y, limit, info.name(), name_style);
        put_right(buf, area.x + 26, y, &gb(bytes), style(if selected { FG } else { MUTED }));
        if area.width >= LEFT {
            let fraction = bytes as f64 / largest as f64;
            meter::dots(buf, Position::new(area.x + 28, y), 14, fraction, info.color, i as u32 * 7 + 3, dimmed, ui.light);
        }
        ui.hits.push((Rect::new(area.x, y, area.width, 1), Hit::Category(id)));
    }
    quick_wins(buf, ui, app, area);
}

/// Draws one line of the quick wins at the given row.
type DrawLine = Box<dyn Fn(&mut Buffer, &mut Ui, u16)>;

/// At the bottom of the left column: what is safe to clear right now.
fn quick_wins(buf: &mut Buffer, ui: &mut Ui, app: &App, area: Rect) {
    let limit = area.right();
    let mut lines: Vec<DrawLine> = Vec::new();
    let x = area.x + 2;

    if let Some(why) = app.layout.as_ref().and_then(|l| l.look_only.clone()) {
        for (i, part) in why.split(" · ").map(str::to_string).enumerate() {
            lines.push(Box::new(move |buf, _, y| {
                put(buf, x, y, limit, &part, style(if i == 0 { AMBER } else { FAINT }));
            }));
        }
    } else if app.scan.phase != Phase::Done {
        lines.push(Box::new(move |buf, _, y| {
            put(buf, x, y, limit, t!("ui.looking_for_space"), style(FAINT));
        }));
    } else if app.saved.is_some() {
        // What was safe to clear last time; clearing goes by the fresh sizes.
        let total: u64 =
            [CategoryId::Caches, CategoryId::Trash].into_iter().filter(|id| app.worth_clearing(*id)).map(|id| app.clearable(id)).sum();
        if total > 0 {
            lines.push(Box::new(move |buf, _, y| {
                let end = put(buf, x, y, limit, &gb(total), bold(GREEN));
                put(buf, end, y, limit, &format!(" {}", t!("ui.safe_to_clear")), style(MUTED));
            }));
        }
        lines.push(Box::new(move |buf, _, y| {
            put(buf, x, y, limit, t!("ui.clear_once_refreshed"), style(FAINT));
        }));
    } else {
        let ids: Vec<CategoryId> = [CategoryId::Caches, CategoryId::Trash]
            .into_iter()
            .filter(|id| app.can_clear(*id) || app.action.as_ref().is_some_and(|a| a.id == *id))
            .collect();
        if ids.is_empty() {
            lines.push(Box::new(move |buf, _, y| {
                put(buf, x, y, limit, t!("ui.nothing_safe"), style(FAINT));
            }));
        } else {
            let total: u64 = ids.iter().map(|id| app.clearable(*id)).sum();
            lines.push(Box::new(move |buf, _, y| {
                let end = put(buf, x, y, limit, &gb(total), bold(GREEN));
                put(buf, end, y, limit, &format!(" {}", t!("ui.safe_to_clear")), style(MUTED));
            }));
            let busy = app.action.is_some() || app.removing.is_some();
            let marker = app.marker();
            for id in ids {
                let armed = app.confirm == Some(Confirm::Category(id));
                let bytes = app.clearable(id);
                let color = id.info().color;
                let marker = marker.clone();
                lines.push(Box::new(move |buf, ui, y| {
                    put(buf, x, y, limit, "■", style(rgb(color)));
                    if armed {
                        // The narrow column (24 cells of text) still says it is
                        // permanent; a pretend run only needs its marker.
                        let candidates = if marker.is_empty() {
                            [
                                t!("ui.delete_for_good_again", size = gb(bytes)),
                                t!("ui.for_good_again", size = gb(bytes)),
                                t!("ui.delete_for_good_again_short").to_string(),
                            ]
                        } else {
                            [
                                format!("{}{marker}", t!("ui.delete_again", size = gb(bytes))),
                                format!("{}{marker}", t!("ui.press_again")),
                                format!("{}{marker}", t!("ui.again")),
                            ]
                        };
                        let [.., last] = &candidates;
                        let text = candidates.iter().find(|t| x + 2 + width(t) <= limit).unwrap_or(last);
                        let end = put(buf, x + 2, y, limit, text, style(RED));
                        ui.hits.push((Rect::new(x, y, end - x, 1), Hit::Cmd(Cmd::Press(id))));
                    } else {
                        let tone = style(if busy { FAINT } else { MUTED });
                        put(buf, x + 2, y, limit, action_label(id).0, tone);
                        let end = put_right(buf, x + 26, y, &gb(bytes), tone) + width(&gb(bytes));
                        if !busy {
                            ui.hits.push((Rect::new(x, y, end - x, 1), Hit::Cmd(Cmd::Press(id))));
                        }
                    }
                }));
            }
        }
    }

    // Right under the categories, level with the list next to it, rather
    // than at the bottom of the screen with a gap above when the list is short.
    let start = area.y + 2 + CategoryId::ALL.len() as u16 + 1;
    for (i, line) in lines.iter().enumerate() {
        let y = start + i as u16;
        if y < area.bottom() {
            line(buf, ui, y);
        }
    }
}
