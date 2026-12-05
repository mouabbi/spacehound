//! Draws the interactive view. One monospace font, hierarchy from color and
//! weight only: no borders, no panels.

use std::path::Path;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};

use spacehound_core::browse::deletes_for_good;
use spacehound_core::categories::{CategoryId, Tier};
use spacehound_core::classify::{Verdict, classify, now_ms, short_age};
use spacehound_core::format::{capacity, gb, pct, size};
use spacehound_core::paths::{name, relative};
use spacehound_core::scan::{Item, Phase};

use crate::app::{App, Confirm, CulpritState, MAX_ROWS, Pane};
use crate::input::Cmd;
use crate::meter::{self, Meter};

pub const BG: Color = Color::Rgb(0, 0, 0);
pub const FG: Color = Color::Rgb(230, 230, 230);
pub const BRIGHT: Color = Color::Rgb(181, 181, 181);
pub const MUTED: Color = Color::Rgb(140, 140, 140);
pub const FAINT: Color = Color::Rgb(88, 88, 88);
pub const RED: Color = Color::Rgb(248, 113, 113);
pub const GREEN: Color = Color::Rgb(74, 222, 128);
pub const AMBER: Color = Color::Rgb(251, 191, 36);
const SYSTEM: Color = Color::Rgb(124, 138, 160);

const LEFT: u16 = 42;
const GAP: u16 = 4;

/// What the mouse can click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Drive(usize),
    Category(CategoryId),
    Segment(CategoryId),
    Row(usize),
    Crumb(Option<usize>),
    Cmd(Cmd),
}

#[derive(Default)]
pub struct Ui {
    pub hits: Vec<(Rect, Hit)>,
    pub meter: Meter,
}

impl Ui {
    pub fn hit(&self, x: u16, y: u16) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| x >= r.x && x < r.right() && y >= r.y && y < r.bottom()).map(|(_, h)| *h)
    }
}

fn rgb((r, g, b): (u8, u8, u8)) -> Color {
    Color::Rgb(r, g, b)
}

fn style(color: Color) -> Style {
    Style::default().fg(color)
}

fn bold(color: Color) -> Style {
    Style::default().fg(color).add_modifier(Modifier::BOLD)
}

fn width(text: &str) -> u16 {
    text.chars().count().min(u16::MAX as usize) as u16
}

/// Shortens text to `max` characters, ending in an ellipsis when cut.
fn fit(text: &str, max: u16) -> String {
    let max = max as usize;
    if text.chars().count() <= max {
        return text.into();
    }
    if max == 0 {
        return String::new();
    }
    text.chars().take(max - 1).chain(std::iter::once('…')).collect()
}

/// Writes text at (x, y), never past `limit`. Returns where the text ended.
fn put(buf: &mut Buffer, x: u16, y: u16, limit: u16, text: &str, style: Style) -> u16 {
    if x >= limit {
        return x;
    }
    let text = fit(text, limit - x);
    buf.set_string(x, y, &text, style);
    x + width(&text)
}

/// Right-aligns text so it ends at `right`.
fn put_right(buf: &mut Buffer, right: u16, y: u16, text: &str, style: Style) -> u16 {
    let x = right.saturating_sub(width(text));
    buf.set_string(x, y, text, style);
    x
}

struct Hint {
    key: &'static str,
    label: String,
    key_color: Color,
    color: Color,
    cmd: Option<Cmd>,
}

fn hint(key: &'static str, label: impl Into<String>, cmd: Cmd) -> Hint {
    Hint { key, label: label.into(), key_color: FG, color: MUTED, cmd: Some(cmd) }
}

impl Hint {
    fn len(&self) -> u16 {
        width(self.key) + 1 + width(&self.label)
    }

    fn draw(&self, buf: &mut Buffer, ui: &mut Ui, x: u16, y: u16, limit: u16) -> u16 {
        let start = x;
        let x = put(buf, x, y, limit, self.key, bold(self.key_color));
        let x = put(buf, x, y, limit, &format!(" {}", self.label), style(self.color));
        if let Some(cmd) = self.cmd {
            ui.hits.push((Rect::new(start, y, x - start, 1), Hit::Cmd(cmd)));
        }
        x
    }
}

fn verdict_style(verdict: Verdict) -> (Color, &'static str) {
    match verdict {
        Verdict::Junk => (GREEN, "junk"),
        Verdict::Unused => (AMBER, "unused"),
        Verdict::Yours => (MUTED, ""),
        Verdict::System => (SYSTEM, "system"),
    }
}

fn tier_color(tier: Tier) -> Color {
    match tier {
        Tier::Safe => GREEN,
        Tier::Review => AMBER,
        Tier::Keep => MUTED,
    }
}

fn action_label(id: CategoryId) -> (&'static str, &'static str) {
    match id {
        CategoryId::Trash => ("empty recycle bin", "emptying the recycle bin"),
        _ => ("clear caches", "clearing caches"),
    }
}

pub fn draw(frame: &mut Frame, app: &mut App, ui: &mut Ui) {
    let area = frame.area();
    let buf = frame.buffer_mut();
    buf.set_style(area, Style::default().bg(BG).fg(FG));
    ui.hits.clear();

    if area.width < 80 || area.height < 22 {
        let text = format!("make this window bigger · spacehound needs 80 × 22, it has {} × {}", area.width, area.height);
        put(buf, area.x + 1, area.y + area.height / 2, area.right(), &text, style(MUTED));
        return;
    }

    let x0 = area.x + 2;
    let right = area.right() - 2;
    let mut y = area.y + 1;

    top_line(buf, ui, app, x0, right, y);
    y += 2;
    totals(buf, app, x0, right, y);
    y += 1;
    let excess = app.scan.measured.saturating_sub(app.scan.space.used);
    if app.scan.phase == Phase::Scanning {
        put(buf, x0, y, right, &format!("{} measured so far", gb(app.scan.measured)), style(MUTED));
    } else if app.scan.space.total > 0 && excess > 0 {
        put(buf, x0, y, right, &format!("{} measured · {} above drive usage", gb(app.scan.measured), size(excess)), style(MUTED));
    }
    y += 1;

    let meter_area = Rect::new(x0, y, right - x0, meter::ROWS);
    for (id, start, end) in ui.meter.draw(buf, meter_area, app) {
        ui.hits.push((Rect::new(start, y, end - start, meter::ROWS), Hit::Segment(id)));
    }
    y += meter::ROWS + 1;

    let bottom = area.bottom() - 1;
    let body = Rect::new(x0, y, right - x0, bottom.saturating_sub(y + 1));
    categories(buf, ui, app, Rect::new(body.x, body.y, LEFT, body.height));
    let detail_x = body.x + LEFT + GAP;
    inside(buf, ui, app, Rect::new(detail_x, body.y, right.saturating_sub(detail_x), body.height));
    bottom_line(buf, ui, app, x0, right, bottom - 1);
}

// ---- top lines -------------------------------------------------------------------

fn top_line(buf: &mut Buffer, ui: &mut Ui, app: &App, x0: u16, right: u16, y: u16) {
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
        Some("demo disk")
    } else if app.opts.dry_run {
        Some("dry run")
    } else {
        None
    };
    if let Some(mode) = mode {
        x = put(buf, x, y, right, mode, style(AMBER)) + 2;
    }
    if app.layout.as_ref().is_some_and(|l| l.look_only.is_some()) {
        x = put(buf, x, y, right, "look only", style(AMBER)) + 2;
    }

    // Status on the right.
    let room = right.saturating_sub(x + 2);
    let (head, head_color, tail) = if let Some(action) = &app.action {
        let doing = action_label(action.id).1;
        let doing = if app.pretend() { format!("{doing} (dry run)") } else { doing.to_string() };
        (doing, rgb(action.id.info().color), app.short(Path::new(&action.current)))
    } else if app.scan.phase == Phase::Scanning {
        ("measuring".to_string(), FG, app.short(Path::new(&app.scan.current)))
    } else {
        let blocked = app.scan.blocked.len();
        let text = if blocked > 0 {
            format!("{blocked} folders unreadable · run as administrator to include them")
        } else {
            "scan complete".into()
        };
        (String::new(), FG, text)
    };
    let head_len = if head.is_empty() { 0 } else { width(&head) + 2 };
    let tail = fit(&tail, room.saturating_sub(head_len));
    let start = right.saturating_sub(head_len + width(&tail));
    let mut sx = start;
    if !head.is_empty() {
        sx = put(buf, sx, y, right, &head, style(head_color)) + 2;
    }
    put(buf, sx, y, right, &tail, style(FAINT));
}

fn totals(buf: &mut Buffer, app: &App, x0: u16, right: u16, y: u16) {
    let space = app.scan.space;
    let known = space.total > 0;
    let value = |v: String| if known { v } else { "…".into() };
    let mut x = put(buf, x0, y, right, &value(gb(space.used)), bold(FG));
    x = put(buf, x, y, right, &if known { format!(" used of {}", capacity(space.total)) } else { " used".into() }, style(MUTED));
    x = put(buf, x, y, right, "   ·   ", style(FAINT));
    x = put(buf, x, y, right, &value(gb(space.available)), style(FG));
    x = put(buf, x, y, right, " free", style(MUTED));
    x = put(buf, x, y, right, "   ·   ", style(FAINT));
    x = put(buf, x, y, right, &value(pct(space.used, space.total)), style(FG));
    x = put(buf, x, y, right, " full", style(MUTED));

    let (text, color) = if app.freed > 0 {
        (format!("~{} cleared this session", gb(app.freed)), GREEN)
    } else if let Some(drive) = app.drives.get(app.drive) {
        (drive.detail(), FAINT)
    } else {
        (String::new(), FAINT)
    };
    let text = fit(&text, right.saturating_sub(x + 2));
    put_right(buf, right, y, &text, style(color));
}

// ---- left column: categories --------------------------------------------------------

fn categories(buf: &mut Buffer, ui: &mut Ui, app: &App, area: Rect) {
    let limit = area.right();
    put(buf, area.x + 2, area.y, limit, "categories", style(if app.pane == Pane::Sidebar { MUTED } else { FAINT }));
    let largest = app.scan.sizes.iter().copied().max().unwrap_or(1).max(1);
    for (i, id) in CategoryId::ALL.into_iter().enumerate() {
        let y = area.y + 2 + i as u16;
        if y >= area.bottom() {
            break;
        }
        let info = id.info();
        let selected = app.selected == id;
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
        put(buf, area.x + 4, y, limit, info.name, name_style);
        put_right(buf, area.x + 26, y, &gb(bytes), style(if selected { FG } else { MUTED }));
        meter::dots(buf, Position::new(area.x + 28, y), 14, bytes as f64 / largest as f64, info.color, i as u32 * 7 + 3, dimmed);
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
            put(buf, x, y, limit, "looking for space you can get back…", style(FAINT));
        }));
    } else {
        let ids: Vec<CategoryId> = [CategoryId::Caches, CategoryId::Trash]
            .into_iter()
            .filter(|id| app.can_clear(*id) || app.action.as_ref().is_some_and(|a| a.id == *id))
            .collect();
        if ids.is_empty() {
            lines.push(Box::new(move |buf, _, y| {
                put(buf, x, y, limit, "nothing left that is safe to clear", style(FAINT));
            }));
        } else {
            let total: u64 = ids.iter().map(|id| app.scan.size(*id)).sum();
            lines.push(Box::new(move |buf, _, y| {
                let end = put(buf, x, y, limit, &gb(total), bold(GREEN));
                put(buf, end, y, limit, " safe to clear", style(MUTED));
            }));
            let busy = app.action.is_some() || app.removing.is_some();
            for id in ids {
                let armed = app.confirm == Some(Confirm::Category(id));
                let bytes = app.scan.size(id);
                let color = id.info().color;
                lines.push(Box::new(move |buf, ui, y| {
                    put(buf, x, y, limit, "■", style(rgb(color)));
                    if armed {
                        let end = put(buf, x + 2, y, limit, &format!("delete {} for good? press again", gb(bytes)), style(RED));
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

    let top = area.y + 2 + CategoryId::ALL.len() as u16 + 1;
    let start = area.bottom().saturating_sub(lines.len() as u16).max(top);
    for (i, line) in lines.iter().enumerate() {
        let y = start + i as u16;
        if y < area.bottom() {
            line(buf, ui, y);
        }
    }
}

// ---- right column: what is inside ---------------------------------------------------

/// Is a culprit worth printing under its folder without being asked?
fn telling(item: &Item, culprit: Option<&CulpritState>) -> bool {
    match culprit {
        Some(CulpritState::Done(c)) => {
            c.chain.last().is_some_and(|last| last.size >= 1_000_000_000 || last.size as f64 >= item.size as f64 * 0.6)
        }
        _ => false,
    }
}

enum Line {
    Item(usize),
    Reason(usize),
    Pending,
    Culprit(usize, bool),
    Spread(usize),
    Actions(usize),
    More(usize),
}

fn inside(buf: &mut Buffer, ui: &mut Ui, app: &mut App, area: Rect) {
    if area.width < 30 {
        return;
    }
    let limit = area.right();
    let info = app.selected.info();
    let scope = app.scope_size();
    let mut y = area.y;

    // Breadcrumb, with the size of what is on screen at the right.
    let tier = info.tier.label().to_lowercase();
    let capacity_text =
        if app.scan.space.total > 0 { format!("est. {} of capacity", pct(scope, app.scan.space.total)) } else { "estimated".into() };
    let right_len = width(&gb(scope)) + 2 + width(&capacity_text) + 2 + width(&tier);
    let rx = limit.saturating_sub(right_len);
    let mut x = put(buf, rx, y, limit, &gb(scope), bold(FG)) + 2;
    x = put(buf, x, y, limit, &capacity_text, style(MUTED)) + 2;
    put(buf, x, y, limit, &tier, style(tier_color(info.tier)));

    let crumb_limit = rx.saturating_sub(2);
    let mut parts: Vec<(String, Option<usize>)> = vec![(info.name.to_string(), None)];
    parts.extend(app.stack.iter().enumerate().map(|(i, level)| (app_name(app, &level.path, i), Some(i))));
    let mut cx = area.x;
    let count = parts.len();
    for (i, (label, level)) in parts.into_iter().enumerate() {
        let last = i + 1 == count;
        if i > 0 {
            cx = put(buf, cx, y, crumb_limit, " \\ ", style(FAINT));
        }
        let start = cx;
        cx = put(buf, cx, y, crumb_limit, &label, if last { bold(rgb(info.color)) } else { style(MUTED) });
        if !last {
            ui.hits.push((Rect::new(start, y, cx - start, 1), Hit::Crumb(level)));
        }
    }
    y += 1;

    // What this is, and the button to clear it.
    let at_top = app.stack.is_empty();
    let can_clear = at_top && app.can_clear(app.selected);
    let mut text_limit = limit;
    if can_clear {
        let armed = app.confirm == Some(Confirm::Category(app.selected));
        if armed {
            let text = format!("c again to delete all {}", gb(scope));
            let start = put_right(buf, limit, y, &text, style(RED));
            ui.hits.push((Rect::new(start, y, width(&text), 1), Hit::Cmd(Cmd::Press(app.selected))));
            text_limit = start.saturating_sub(2);
        } else {
            let h = Hint { key_color: GREEN, ..hint("c", action_label(app.selected).0, Cmd::Press(app.selected)) };
            let start = limit.saturating_sub(h.len());
            h.draw(buf, ui, start, y, limit);
            text_limit = start.saturating_sub(2);
        }
    }
    let about = app.stack.last().map(|l| app.short(&l.path)).unwrap_or_else(|| info.blurb.to_string());
    put(buf, area.x, y, text_limit, &about, style(FAINT));
    y += 1;

    // How much of this looks like junk.
    let (junk, unused) = app.reclaimable();
    if junk + unused >= 1_000_000 || app.junk_only {
        let mut x = area.x;
        if junk >= 1_000_000 {
            x = put(buf, x, y, limit, &size(junk), bold(GREEN));
            x = put(buf, x, y, limit, " junk", style(MUTED));
        }
        if junk >= 1_000_000 && unused >= 1_000_000 {
            x = put(buf, x, y, limit, "   ·   ", style(FAINT));
        }
        if unused >= 1_000_000 {
            x = put(buf, x, y, limit, &size(unused), bold(AMBER));
            put(buf, x, y, limit, " probably unused", style(MUTED));
        }
        let label = if app.junk_only { "show everything" } else { "show only junk & unused" };
        let h = Hint { key_color: if app.junk_only { AMBER } else { FG }, ..hint("f", label, Cmd::Filter) };
        let start = limit.saturating_sub(h.len());
        h.draw(buf, ui, start, y, limit);
    }
    y += 2;

    // The list.
    let all = app.all_entries();
    let entries: Vec<Item> = all.iter().take(MAX_ROWS).cloned().collect();
    let header = format!(
        "{} {}{}{}",
        all.len(),
        if all.len() == 1 { "item" } else { "items" },
        if app.junk_only { " labelled junk or unused" } else { "" },
        if app.listing { " · measuring" } else { "" }
    );
    put(buf, area.x + 2, y, limit, &header, style(if app.pane == Pane::List { MUTED } else { FAINT }));
    put_right(buf, limit, y, "last used", style(FAINT));
    y += 1;

    let list_area = Rect::new(area.x, y, area.width, area.bottom().saturating_sub(y));
    if entries.is_empty() {
        put(buf, area.x + 4, y + 1, limit, &empty_text(app), style(FAINT));
        return;
    }

    let mut lines = Vec::new();
    let mut block = (0, 0);
    for (i, item) in entries.iter().enumerate() {
        let start = lines.len();
        lines.push(Line::Item(i));
        if i == app.row {
            let label = app.label(item);
            if !label.reason.is_empty() || label.verdict != Verdict::Yours {
                lines.push(Line::Reason(i));
            }
            if item.dir {
                match app.culprits.get(&item.path) {
                    Some(CulpritState::Pending) => lines.push(Line::Pending),
                    Some(CulpritState::Done(c)) if !c.chain.is_empty() => lines.push(Line::Culprit(i, true)),
                    Some(CulpritState::Done(c)) if c.top.len() > 1 => lines.push(Line::Spread(i)),
                    _ => {}
                }
            }
            lines.push(Line::Actions(i));
            block = (start, lines.len() - 1);
        } else if telling(item, app.culprits.get(&item.path)) {
            lines.push(Line::Culprit(i, false));
        }
    }
    if all.len() > MAX_ROWS {
        lines.push(Line::More(all.len() - MAX_ROWS));
    }

    // Keep the highlighted item and its details on screen.
    let height = list_area.height as usize;
    if block.0 < app.scroll {
        app.scroll = block.0;
    }
    if block.1 >= app.scroll + height {
        app.scroll = block.1 + 1 - height;
    }
    app.scroll = app.scroll.min(lines.len().saturating_sub(height));

    let max = entries.first().map(|i| i.size).unwrap_or(1).max(1);
    for (n, line) in lines.iter().skip(app.scroll).take(height).enumerate() {
        let y = list_area.y + n as u16;
        match line {
            Line::Item(i) => item_line(buf, ui, app, &entries[*i], *i, max, list_area, y),
            Line::Reason(i) => {
                let label = app.label(&entries[*i]);
                let (color, _) = verdict_style(label.verdict);
                let word =
                    if label.verdict == Verdict::Unused { "probably unused".into() } else { format!("{:?}", label.verdict).to_lowercase() };
                let x = put(buf, area.x + 4, y, limit, &word, bold(color));
                if !label.reason.is_empty() {
                    put(buf, x, y, limit, &format!(" · {}", label.reason), style(MUTED));
                }
            }
            Line::Pending => {
                put(buf, area.x + 4, y, limit, "└ finding what is taking the space…", style(FAINT));
            }
            Line::Culprit(i, highlighted) => culprit_line(buf, app, &entries[*i], area.x + 4, y, limit, *highlighted),
            Line::Spread(i) => {
                if let Some(CulpritState::Done(c)) = app.culprits.get(&entries[*i].path) {
                    let x = put(buf, area.x + 4, y, limit, "└ spread out: ", style(FAINT));
                    let text = c.top.iter().map(|t| format!("{} {}", name(&t.path), size(t.size))).collect::<Vec<_>>().join("  ·  ");
                    put(buf, x, y, limit, &text, style(MUTED));
                }
            }
            Line::Actions(i) => actions_line(buf, ui, app, &entries[*i], area.x + 4, y, limit),
            Line::More(count) => {
                put(buf, area.x + 4, y, limit, &format!("… and {count} smaller"), style(FAINT));
            }
        }
    }
}

fn app_name(app: &App, path: &Path, level: usize) -> String {
    if level == 0 && app.selected == CategoryId::Trash { spacehound_core::recycle::display_name(path) } else { name(path) }
}

fn empty_text(app: &App) -> String {
    let text = if app.listing {
        "measuring what is inside…"
    } else if app.layout.is_none() {
        "looking at this drive…"
    } else if app.junk_only {
        "nothing here looks like junk · f to show everything"
    } else if app.scan.phase == Phase::Scanning && app.stack.is_empty() {
        "still measuring…"
    } else if app.selected == CategoryId::System {
        "windows itself, restore points and anything this scan could not read. windows manages it."
    } else if !app.stack.is_empty() {
        "empty, or could not be read"
    } else if app.scan.size(app.selected) < 1_000_000 {
        "nothing here"
    } else {
        "nothing large enough to list"
    };
    text.into()
}

#[allow(clippy::too_many_arguments)]
fn item_line(buf: &mut Buffer, ui: &mut Ui, app: &App, item: &Item, index: usize, max: u64, area: Rect, y: u16) {
    let limit = area.right();
    let info = app.selected.info();
    let selected = app.row == index;
    let focused = selected && app.pane == Pane::List;
    let label = app.label(item);
    let (verdict_color, tag) = verdict_style(label.verdict);
    let narrow = area.width < 72;
    let dot_count: u16 = if narrow { 8 } else { 16 };
    let right_block = 6 + 1 + 8 + 1 + dot_count + 1 + 4 + 1 + 6;
    let block_x = limit.saturating_sub(right_block);

    put(
        buf,
        area.x,
        y,
        limit,
        if focused {
            "›"
        } else if selected {
            "·"
        } else {
            " "
        },
        bold(if focused { rgb(info.color) } else { FAINT }),
    );
    if item.dir {
        put(buf, area.x + 2, y, limit, "▸", style(rgb(info.color)));
    }
    let name_style = if app.removing.as_ref() == Some(&item.path) {
        style(FAINT)
    } else if selected {
        bold(FG)
    } else {
        style(BRIGHT)
    };
    let name_limit = block_x.saturating_sub(1);
    let shown = app.display_name(&item.path) + if item.dir { "\\" } else { "" };
    let x = put(buf, area.x + 4, y, name_limit, &shown, name_style);
    if app.stack.is_empty()
        && app.selected != CategoryId::Trash
        && let Some(parent) = item.path.parent()
    {
        put(buf, x + 2, y, name_limit, &app.short(parent), style(FAINT));
    }

    let mut x = block_x;
    put(buf, x, y, limit, tag, style(verdict_color));
    x += 7;
    put_right(buf, x + 8, y, &size(item.size), style(if selected { FG } else { MUTED }));
    x += 9;
    let color = if label.verdict == Verdict::Yours {
        info.color
    } else {
        match verdict_color {
            Color::Rgb(r, g, b) => (r, g, b),
            _ => info.color,
        }
    };
    meter::dots(
        buf,
        Position::new(x, y),
        dot_count,
        item.size as f64 / max as f64,
        color,
        index as u32 + 3,
        label.verdict == Verdict::Yours && !selected,
    );
    x += dot_count + 1;
    put_right(buf, x + 4, y, &pct(item.size, app.scope_size()), style(FAINT));
    x += 5;
    if let Some(used) = app.usage.get(&item.path) {
        let age = now_ms() - used.at;
        put_right(buf, x + 6, y, &short_age(age), style(if age > 180 * 86_400_000 { AMBER } else { FAINT }));
    }
    ui.hits.push((Rect::new(area.x, y, area.width, 1), Hit::Row(index)));
}

/// "└ mostly in a\b\c.mp4  31.2 GB · 77%  junk", under a folder.
fn culprit_line(buf: &mut Buffer, app: &App, item: &Item, x: u16, y: u16, limit: u16, highlighted: bool) {
    let Some(CulpritState::Done(culprit)) = app.culprits.get(&item.path) else { return };
    let Some(last) = culprit.chain.last() else { return };
    let verdict = classify(last, app.selected, None, now_ms()).verdict;
    let (color, tag) = verdict_style(verdict);
    let mut tail = format!("  {} · {}", size(last.size), pct(last.size, item.size));
    if verdict != Verdict::Yours && !tag.is_empty() {
        tail += &format!("  {tag}");
    }
    let x = put(buf, x, y, limit, "└ mostly in ", style(FAINT));
    let path = relative(&item.path, &last.path) + if last.dir { "\\" } else { "" };
    let x = put(buf, x, y, limit.saturating_sub(width(&tail)), &path, style(if highlighted { FG } else { MUTED }));
    let size_text = format!("  {}", size(last.size));
    let x = put(buf, x, y, limit, &size_text, style(MUTED));
    let x = put(buf, x, y, limit, &format!(" · {}", pct(last.size, item.size)), style(FAINT));
    if verdict != Verdict::Yours && !tag.is_empty() {
        put(buf, x + 2, y, limit, tag, style(color));
    }
}

/// What can be done with the highlighted item.
fn actions_line(buf: &mut Buffer, ui: &mut Ui, app: &App, item: &Item, x: u16, y: u16, limit: u16) {
    let for_good = deletes_for_good(app.selected);
    if app.removing.as_ref() == Some(&item.path) {
        put(buf, x, y, limit, if for_good { "deleting…" } else { "moving to the recycle bin…" }, style(MUTED));
        return;
    }
    let mut hints = Vec::new();
    if item.dir {
        hints.push(hint("→", "open", Cmd::Open));
    }
    if matches!(app.culprits.get(&item.path), Some(CulpritState::Done(c)) if !c.chain.is_empty()) {
        hints.push(Hint { key_color: AMBER, ..hint("g", "go to culprit", Cmd::Culprit) });
    }
    hints.push(hint("o", "show in explorer", Cmd::Reveal));
    let mut x = x;
    for h in &hints {
        x = h.draw(buf, ui, x, y, limit) + 3;
    }
    if app.selected == CategoryId::System {
        return;
    }
    let armed = app.confirm == Some(Confirm::Item(item.path.clone()));
    if armed {
        let text = if for_good {
            format!("del again to delete {} for good", size(item.size))
        } else {
            format!("del again to move {} to the recycle bin", size(item.size))
        };
        let end = put(buf, x, y, limit, &text, bold(RED));
        ui.hits.push((Rect::new(x, y, end - x, 1), Hit::Cmd(Cmd::Remove)));
    } else if let Some(reason) = app.blocked(Some(item)) {
        put(buf, x, y, limit, &format!("can't remove: {}", reason.to_lowercase()), style(FAINT));
    } else {
        let label = if for_good { "delete" } else { "move to recycle bin" };
        Hint { key_color: RED, ..hint("del", label, Cmd::Remove) }.draw(buf, ui, x, y, limit);
    }
}

// ---- bottom line -----------------------------------------------------------------------

fn bottom_line(buf: &mut Buffer, ui: &mut Ui, app: &App, x0: u16, right: u16, y: u16) {
    let mut keys: Vec<(&'static str, &'static str, Cmd)> = if app.pane == Pane::List {
        vec![
            ("↑↓", "move", Cmd::Down),
            ("→", "open", Cmd::Open),
            ("←", "back", Cmd::Back),
            ("g", "culprit", Cmd::Culprit),
            ("f", "junk only", Cmd::Filter),
            ("o", "reveal", Cmd::Reveal),
            ("del", "remove", Cmd::Remove),
            ("q", "quit", Cmd::Quit),
        ]
    } else {
        vec![("↑↓", "category", Cmd::Down), ("→", "look inside", Cmd::Open), ("f", "junk only", Cmd::Filter), ("c", "clear", Cmd::Clear)]
    };
    if app.pane == Pane::Sidebar {
        if app.drives.len() > 1 {
            keys.push(("v", "drive", Cmd::NextDrive));
        }
        keys.push(("r", "rescan", Cmd::Rescan));
        keys.push(("q", "quit", Cmd::Quit));
    }
    let hints: Vec<Hint> = keys.into_iter().map(|(k, l, c)| Hint { key_color: MUTED, color: FAINT, ..hint(k, l, c) }).collect();
    let hints_len: u16 = hints.iter().map(|h| h.len() + 3).sum();
    let note = app.note.clone().unwrap_or_default();
    let show_hints = note.is_empty() || hints_len + width(&note) + 2 <= right - x0;
    if show_hints {
        let mut x = x0;
        for h in &hints {
            x = h.draw(buf, ui, x, y, right) + 3;
        }
    }
    if !note.is_empty() {
        let room = if show_hints { right - x0 - hints_len } else { right - x0 };
        let text = fit(&note, room);
        put_right(buf, right, y, &text, style(MUTED));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Options;
    use ratatui::{Terminal, backend::TestBackend};
    use std::time::{Duration, Instant};

    fn settle(app: &mut App, wait: Duration) {
        let start = Instant::now();
        while start.elapsed() < wait {
            app.tick();
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn render(app: &mut App, ui: &mut Ui, w: u16, h: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        for _ in 0..60 {
            ui.meter.step(app);
        }
        terminal.draw(|f| draw(f, app, ui)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let mut out = String::new();
        for y in 0..h {
            let line: String = (0..w).map(|x| buffer[(x, y)].symbol().to_string()).collect();
            out.push_str(line.trim_end());
            out.push('\n');
        }
        out
    }

    /// Draws the demo PC at a few moments; run with --nocapture to look at it.
    #[test]
    fn demo_screens() {
        let mut app = App::new(Options { demo: true, dry_run: false, drive: None });
        let mut ui = Ui::default();
        let start = Instant::now();
        while app.scan.phase != Phase::Done && start.elapsed() < Duration::from_secs(10) {
            settle(&mut app, Duration::from_millis(50));
        }
        settle(&mut app, Duration::from_millis(300));
        let home = render(&mut app, &mut ui, 130, 36);
        println!("{home}");
        assert!(home.contains("spacehound"));
        assert!(home.contains("431.0 GB used of 512 GB"));
        assert!(home.contains("safe to clear"));

        app.select(CategoryId::Documents, Pane::List);
        settle(&mut app, Duration::from_millis(900));
        let list = render(&mut app, &mut ui, 130, 36);
        println!("{list}");
        assert!(list.contains("code\\"));
        assert!(list.contains("Win11_24H2_English_x64.iso"));

        crate::input::run(&mut app, Cmd::Open);
        settle(&mut app, Duration::from_millis(900));
        let inside = render(&mut app, &mut ui, 130, 36);
        println!("{inside}");
        assert!(inside.contains("Documents \\ code"));

        let small = render(&mut app, &mut ui, 60, 15);
        assert!(small.contains("make this window bigger"));
    }
}
