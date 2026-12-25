//! The top lines: the drive, how full it is, and the scan's progress.

use std::path::Path;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use spacehound_core::categories::CategoryId;
use spacehound_core::classify::now_ms;
use spacehound_core::format::{capacity, gb, pct};
use spacehound_core::growth::Growth;
use spacehound_core::scan::Phase;
use spacehound_core::{t, tn};

use super::left::action_label;
use super::{AMBER, FAINT, FG, GREEN, Hit, MUTED, RED, Ui, bold, fit, progress_lines, put, put_right, rgb, style, width};
use crate::app::{App, Confirm};
use crate::input::Cmd;

// ---- top lines -------------------------------------------------------------------

pub(super) fn top_line(buf: &mut Buffer, ui: &mut Ui, app: &App, x0: u16, right: u16, y: u16) {
    let mut x = put(buf, x0, y, right, "spacehound", bold(FG));
    x += 2;
    for (i, drive) in app.drives.iter().enumerate() {
        let on = i == app.drive;
        let start = x;
        x = put(buf, x, y, right, &drive.name, if on { bold(FG) } else { style(FAINT) });
        if !on && app.drives.len() > 1 {
            ui.hits.push((Rect::new(start, y, x - start, 1), Hit::Drive(i)));
        }
        x += 2;
    }
    let mode = if app.opts.demo {
        Some(t!("ui.demo_disk"))
    } else if app.opts.dry_run {
        Some(t!("ui.dry_run"))
    } else {
        None
    };
    if let Some(mode) = mode {
        x = put(buf, x, y, right, mode, style(AMBER)) + 2;
    }
    if app.layout.as_ref().is_some_and(|l| l.look_only.is_some()) {
        x = put(buf, x, y, right, t!("ui.look_only"), style(AMBER)) + 2;
    }

    // Status on the right.
    let room = right.saturating_sub(x + 2);
    let (head, head_color, tail) = if let Some(action) = &app.action {
        let doing = action_label(action.id).1;
        let doing = format!("{doing}{}", app.marker());
        (doing, rgb(action.id.info().color), app.short(Path::new(&action.current)))
    } else if app.scan.phase == Phase::Scanning {
        // As much of the progress as fits next to the drives.
        let elapsed = app.scan_started.elapsed();
        let estimate = app.scan.estimate(elapsed);
        let candidates = progress_lines(app.scan.measured, app.scan.space.used, elapsed, estimate.as_ref());
        let last = candidates.last().cloned().unwrap_or_default();
        let head = candidates.into_iter().find(|h| width(h) + 2 <= room).unwrap_or(last);
        (head, FG, app.short(Path::new(&app.scan.current)))
    } else if let Some(saved) = &app.saved {
        // Saved results on screen: how old they are, and that new ones are coming.
        let words = saved.refreshing_words(now_ms());
        let head = if width(&words) + 2 <= room { words } else { t!("ui.refreshing").into() };
        (head, FG, app.short(Path::new(&app.refresh_at)))
    } else if app.confirm == Some(Confirm::Admin) {
        (format!("{}{}", t!("ui.admin_again"), app.marker()), RED, String::new())
    } else {
        let blocked = app.scan.blocked.len();
        let text = if blocked > 0 && app.can_elevate() {
            // The key matters more than the words around it.
            let fitting = [tn!("ui.unreadable", blocked) + " · ", tn!("ui.unreadable_short", blocked) + " · ", String::new()]
                .into_iter()
                .map(|start| start + t!("ui.a_admin"))
                .find(|text| width(text) <= room);
            fitting.unwrap_or_else(|| t!("ui.a_admin").into())
        } else if blocked > 0 {
            tn!("ui.unreadable_admin", blocked)
        } else {
            t!("ui.scan_complete").into()
        };
        (String::new(), FG, text)
    };
    let head_len = if head.is_empty() { 0 } else { width(&head) + 2 };
    let tail = fit(&tail, room.saturating_sub(head_len));
    // Never left of the drives and markers: a head still too wide is cut at
    // `right` instead of covering them (and their click areas).
    let floor = right.saturating_sub(room);
    let start = right.saturating_sub(head_len + width(&tail)).max(floor);
    let mut sx = start;
    if !head.is_empty() {
        sx = put(buf, sx, y, right, &head, style(head_color)) + 2;
    }
    let end = put(buf, sx, y, right, &tail, style(if app.can_elevate() { MUTED } else { FAINT }));
    if app.can_elevate() && app.action.is_none() {
        ui.hits.push((Rect::new(start, y, end.max(sx) - start, 1), Hit::Cmd(Cmd::Admin)));
    }
}

pub(super) fn totals(buf: &mut Buffer, app: &App, x0: u16, right: u16, y: u16) {
    let space = app.scan.space;
    let known = space.total > 0;
    let value = |v: String| if known { v } else { "…".into() };
    let used_of = if known { format!(" {}", t!("ui.used_of", total = capacity(space.total))) } else { format!(" {}", t!("ui.used")) };
    let mut parts: Vec<(String, Style)> = vec![
        (value(gb(space.used)), bold(FG)),
        (used_of, style(MUTED)),
        (value(gb(space.available)), style(FG)),
        (format!(" {}", t!("ui.free")), style(MUTED)),
        (value(pct(space.used, space.total)), style(FG)),
        (format!(" {}", t!("ui.full")), style(MUTED)),
    ];
    // What is in the Recycle Bin is still used space until the bin is
    // emptied. Narrow, the gaps shrink before it goes.
    let bin = app.scan.size(CategoryId::Trash);
    let base: u16 = parts.iter().map(|(text, _)| width(text)).sum();
    let fits = |gap: &str, words: &str| x0 + base + width(gap) * 3 + width(&gb(bin)) + width(words) <= right;
    let wide = "   ·   ";
    let (long, short) = (format!(" {}", t!("ui.in_bin")), format!(" {}", t!("ui.in_bin_short")));
    let layout =
        [(wide, &long), (wide, &short), (" · ", &long), (" · ", &short)].into_iter().find(|(gap, words)| bin > 0 && fits(gap, words));
    if let Some((_, words)) = layout {
        parts.extend([(gb(bin), style(AMBER)), (words.to_string(), style(MUTED))]);
    }
    let gap = layout.map_or(wide, |(gap, _)| gap);
    let mut x = x0;
    for (i, (text, text_style)) in parts.iter().enumerate() {
        if i > 0 && i % 2 == 0 {
            x = put(buf, x, y, right, gap, style(FAINT));
        }
        x = put(buf, x, y, right, text, *text_style);
    }

    // What changed since an earlier scan, as much of it as fits.
    let grew = Growth::of(&app.scan).and_then(|g| {
        let now = now_ms();
        [g.words(now), g.short(now)].into_iter().find(|text| x + 2 + width(text) <= right)
    });
    let (text, color) = if app.freed > 0 {
        (t!("ui.cleared_session", size = gb(app.freed)), GREEN)
    } else if let Some(grew) = grew {
        (grew, MUTED)
    } else if let Some(drive) = app.drives.get(app.drive) {
        (drive.detail(), FAINT)
    } else {
        (String::new(), FAINT)
    };
    let text = fit(&text, right.saturating_sub(x + 2));
    put_right(buf, right, y, &text, style(color));
}
