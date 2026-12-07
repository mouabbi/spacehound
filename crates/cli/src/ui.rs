//! Draws the interactive view. One monospace font, hierarchy from color and
//! weight only: no borders, no panels.

use std::path::Path;
use std::time::Duration;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};

use spacehound_core::apps::installed_tag;
use spacehound_core::categories::{CategoryId, Tier};
use spacehound_core::classify::{Label, Verdict, after_tag, now_ms, short_age};
use spacehound_core::format::{capacity, gb, pct, size};
use spacehound_core::history::{Estimate, progress_words};
use spacehound_core::paths::{name, relative};
use spacehound_core::scan::{Item, Phase};
use spacehound_core::{t, tn};

use crate::app::{App, Confirm, CulpritState, ItemType, MAX_ROWS, Pane, Tool};
use crate::console;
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
/// Installed apps, the desktop's link blue.
const APP: Color = Color::Rgb(157, 180, 255);
/// The view under the list of keys, and the list's own background.
const UNDER_HELP: Color = Color::Rgb(48, 48, 48);
const PANEL: Color = Color::Rgb(22, 22, 22);

/// In front of a marked item, where a folder has its triangle: in every
/// console font, as the categories' squares are.
const MARK: &str = "■";

const LEFT: u16 = 42;
/// The category column without its dot meters, in windows narrower than
/// `WIDE`, so the list keeps room for its names.
const LEFT_COMPACT: u16 = 28;
const WIDE: u16 = 100;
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
    /// Drawn for a light background (--light, or COLORFGBG says so).
    pub light: bool,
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

/// A piece of text in one style.
type Span = (String, Style);

/// Breaks styled text into lines of at most `max` characters, between words.
/// A word longer than a whole line is cut. Past `most` lines, the last line
/// ends in an ellipsis.
fn wrap(parts: &[(&str, Style)], max: u16, most: usize) -> Vec<Vec<Span>> {
    let max = max as usize;
    if max == 0 || most == 0 {
        return Vec::new();
    }
    let mut lines: Vec<Vec<Span>> = vec![Vec::new()];
    let mut len = 0;
    for (part, style) in parts {
        for word in part.split(' ').filter(|w| !w.is_empty()) {
            let mut word: Vec<char> = word.chars().collect();
            if len > 0 && len + 1 + word.len() > max {
                lines.push(Vec::new());
                len = 0;
            }
            while word.len() > max {
                let rest = word.split_off(max);
                lines.last_mut().expect("never empty").push((word.into_iter().collect(), *style));
                lines.push(Vec::new());
                word = rest;
            }
            let line = lines.last_mut().expect("never empty");
            if len > 0 {
                line.push((" ".into(), *style));
                len += 1;
            }
            len += word.len();
            line.push((word.into_iter().collect(), *style));
        }
    }
    if lines.len() > most {
        lines.truncate(most);
        let last = lines.last_mut().expect("most is above 0");
        let mut count: usize = last.iter().map(|(text, _)| text.chars().count()).sum();
        let style = last.last().map(|(_, style)| *style).unwrap_or_default();
        // Make room for the ellipsis, and drop a space left in front of it.
        while let Some((text, _)) = last.last_mut() {
            if count < max && !text.ends_with(' ') && !text.is_empty() {
                break;
            }
            if text.pop().is_some() {
                count -= 1;
            } else {
                last.pop();
            }
        }
        last.push(("…".into(), style));
    }
    lines
}

/// Writes styled pieces one after another. Returns where they ended.
fn put_spans(buf: &mut Buffer, x: u16, y: u16, limit: u16, spans: &[Span]) -> u16 {
    spans.iter().fold(x, |x, (text, style)| put(buf, x, y, limit, text, *style))
}

/// What the header says while measuring, longest first, so the widest that
/// fits can be shown: "measuring · 38 GB of about 214 GB · 12s · about 40s
/// left", in the desktop's words (see [`progress_words`]). The time taken
/// goes first when room is short, then the drive's used space.
fn progress_lines(measured: u64, used: u64, elapsed: Duration, estimate: Option<&Estimate>) -> Vec<String> {
    let words = progress_words(measured, used, elapsed, estimate);
    let line = |parts: &[&str]| {
        let mut all = vec![t!("scan.measuring")];
        all.extend(parts.iter().copied().chain(words.left.as_deref()));
        all.join(" · ")
    };
    let mut lines = vec![
        words.line(),
        line(&[&words.amount]),
        line(&[&words.measured]),
        line(&[]),
        format!("{} · {}", t!("scan.measuring"), words.measured),
        t!("scan.measuring").into(),
    ];
    let mut seen = std::collections::HashSet::new();
    lines.retain(|line| seen.insert(line.clone()));
    lines
}

/// The whole progress line: "measuring · 38 GB of about 214 GB · 12s".
pub fn progress_text(measured: u64, used: u64, elapsed: Duration, estimate: Option<&Estimate>) -> String {
    progress_lines(measured, used, elapsed, estimate).swap_remove(0)
}

/// "a 1.2 GB  ·  b 800 MB  ·  +3 more": as many whole entries (name, size)
/// as fit in `max` characters; else the first name alone. A name is cut only
/// when it alone is wider than that.
fn spread_text(entries: &[(String, String)], max: u16) -> String {
    let fits = |text: &String| text.chars().count() <= max as usize;
    let whole: Vec<String> = entries.iter().map(|(name, size)| format!("{name} {size}")).collect();
    for shown in (1..=whole.len()).rev() {
        let mut text = whole[..shown].join("  ·  ");
        if shown < whole.len() {
            text += &format!("  ·  {}", t!("ui.plus_more", n = whole.len() - shown));
        }
        if fits(&text) {
            return text;
        }
    }
    if let Some(first) = whole.first().filter(|text| fits(text)) {
        return first.clone();
    }
    let first = entries.first().map(|(name, _)| name.as_str()).unwrap_or_default();
    fit(first, max)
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
        Verdict::Junk => (GREEN, t!("tag.junk")),
        Verdict::Unused => (AMBER, t!("tag.unused")),
        Verdict::Yours => (MUTED, ""),
        Verdict::System => (SYSTEM, t!("tag.system")),
    }
}

/// The colour and the tag of a label in the list. An installed app is not
/// "system": it is yours to uninstall. Its tag column is narrow, so the
/// row says "app" and the words under it "installed app", as the desktop's tag does.
fn label_style(label: &Label) -> (Color, &'static str) {
    if label.tag() == installed_tag() { (APP, t!("tag.app")) } else { verdict_style(label.verdict) }
}

/// How wide the tag column of the list is: its longest word in the language
/// shown ("unused", "inutilisé"), and never less than six.
fn tag_width() -> u16 {
    [t!("tag.junk"), t!("tag.unused"), t!("tag.system"), t!("tag.app")].into_iter().map(width).max().unwrap_or(0).max(6)
}

/// How wide the last-used column is: its longest date ("today", "11 mois"),
/// and never less than six.
fn age_width() -> u16 {
    const DAY: i64 = 86_400_000;
    [0, 29 * DAY, 330 * DAY, 3650 * DAY].map(|age| width(&short_age(age))).into_iter().max().unwrap_or(0).max(6)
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
        CategoryId::Trash => (t!("action.empty_bin"), t!("action.emptying_bin")),
        _ => (t!("action.clear_caches"), t!("action.clearing_caches")),
    }
}

/// The same colour for a light background. Its hue stays and its lightness
/// turns around: black becomes white, light text dark text, and a dimmed
/// (darker) shade a paler one, so what stands out on black stands out on
/// white. A little darker than a plain flip, so coloured text keeps its
/// contrast on white.
pub fn for_light(color: Color) -> Color {
    let Color::Rgb(r, g, b) = color else { return color };
    let [r, g, b] = [r, g, b].map(|c| c as f64 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let lightness = (max + min) / 2.0;
    let chroma = max - min;
    let saturation = if chroma == 0.0 { 0.0 } else { chroma / (1.0 - (2.0 * lightness - 1.0).abs()) };
    let hue = if chroma == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / chroma).rem_euclid(6.0)
    } else if max == g {
        (b - r) / chroma + 2.0
    } else {
        (r - g) / chroma + 4.0
    };
    let lightness = (1.0 - lightness).powf(1.3);
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation.min(1.0);
    let x = chroma * (1.0 - (hue.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match hue as u32 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let m = lightness - chroma / 2.0;
    let channel = |c: f64| ((c + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color::Rgb(channel(r), channel(g), channel(b))
}

/// Turns every colour drawn into its light-background twin.
fn lighten(buf: &mut Buffer) {
    for cell in &mut buf.content {
        cell.fg = for_light(cell.fg);
        cell.bg = for_light(cell.bg);
    }
}

pub fn draw(frame: &mut Frame, app: &mut App, ui: &mut Ui) {
    ui.meter.light = ui.light;
    draw_view(frame, app, ui);
    if ui.light {
        lighten(frame.buffer_mut());
    }
}

/// Draws the view in its own colours, for a dark background.
fn draw_view(frame: &mut Frame, app: &mut App, ui: &mut Ui) {
    let area = frame.area();
    let buf = frame.buffer_mut();
    buf.set_style(area, Style::default().bg(BG).fg(FG));
    ui.hits.clear();

    if area.width < 80 || area.height < 22 {
        // The list of keys cannot be shown here, so close it: otherwise it would
        // still swallow the next key (q would only close an overlay nobody sees).
        app.help = false;
        let text = t!("ui.too_small", w = area.width, h = area.height);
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
        put(buf, x0, y, right, &t!("ui.measured_so_far", size = gb(app.scan.measured)), style(MUTED));
    } else if app.scan.space.total > 0 && excess > 0 {
        put(buf, x0, y, right, &t!("ui.measured_above", size = gb(app.scan.measured), above = size(excess)), style(MUTED));
    }
    y += 1;

    let meter_area = Rect::new(x0, y, right - x0, meter::ROWS);
    for (id, start, end) in ui.meter.draw(buf, meter_area, app) {
        ui.hits.push((Rect::new(start, y, end - start, meter::ROWS), Hit::Segment(id)));
    }
    y += meter::ROWS + 1;

    let bottom = area.bottom() - 1;
    let body = Rect::new(x0, y, right - x0, bottom.saturating_sub(y + 1));
    let left = if area.width < WIDE { LEFT_COMPACT } else { LEFT };
    categories(buf, ui, app, Rect::new(body.x, body.y, left, body.height));
    let detail_x = body.x + left + GAP;
    inside(buf, ui, app, Rect::new(detail_x, body.y, right.saturating_sub(detail_x), body.height));
    bottom_line(buf, ui, app, x0, right, bottom - 1);
    if app.help {
        help(buf, ui, area);
    }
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

fn totals(buf: &mut Buffer, app: &App, x0: u16, right: u16, y: u16) {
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

    let (text, color) = if app.freed > 0 {
        (t!("ui.cleared_session", size = gb(app.freed)), GREEN)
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
    put(buf, area.x + 2, area.y, limit, t!("ui.categories"), style(if app.pane == Pane::Sidebar { MUTED } else { FAINT }));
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
            [CategoryId::Caches, CategoryId::Trash].into_iter().filter(|id| app.worth_clearing(*id)).map(|id| app.scan.size(id)).sum();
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
            let total: u64 = ids.iter().map(|id| app.scan.size(*id)).sum();
            lines.push(Box::new(move |buf, _, y| {
                let end = put(buf, x, y, limit, &gb(total), bold(GREEN));
                put(buf, end, y, limit, &format!(" {}", t!("ui.safe_to_clear")), style(MUTED));
            }));
            let busy = app.action.is_some() || app.removing.is_some();
            let marker = app.marker();
            for id in ids {
                let armed = app.confirm == Some(Confirm::Category(id));
                let bytes = app.scan.size(id);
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

/// True when the "can't remove" line under an item says what its label's
/// reason says ("installed app · uninstall it in settings › apps or with its
/// own uninstaller"), so the reason is not shown above it as well.
fn said_below(reason: &str, why_not: Option<&str>) -> bool {
    let plain = |text: &str| text.trim().trim_end_matches('.').to_lowercase();
    !reason.is_empty() && why_not.is_some_and(|why| plain(why) == plain(reason))
}

#[derive(Clone)]
enum Line {
    Item(usize),
    /// Words under the highlighted item, wrapped to the width of the list.
    Text(Vec<Span>),
    Pending,
    Culprit(usize, bool),
    Spread(usize),
    Actions(usize),
    More(usize),
    /// The title of a group of rows, and whether its rows are dated.
    Group(String, bool),
    /// A WSL or Docker disk, and the line under it.
    Disk(usize),
    DiskWhy,
}

/// The groups of the list. Developer has its quick wins first, then the
/// WSL and Docker disks, then its other items; other lists have one group.
struct Groups {
    /// What the line above the list says: the first group's title.
    header: String,
    /// True when the first group's rows have a date.
    dated: bool,
    /// Index of the first entry after the quick wins.
    split: usize,
    /// Lines between the quick wins and the other items.
    middle: Vec<Line>,
}

/// What a WSL or Docker disk says under it. It keeps its size after files
/// inside are deleted, until it is compacted: the README has the steps.
fn disk_why() -> String {
    format!("└ {}", t!("ui.disk_why"))
}

fn groups(app: &App, all: &[Item], entries: &[Item]) -> Groups {
    let items_title = |count: usize| {
        format!(
            "{}{}{}",
            if app.junk_only { tn!("ui.items_junk", count) } else { tn!("ui.items", count) },
            type_words(app),
            if app.listing { format!(" · {}", t!("scan.measuring")) } else { String::new() }
        )
    };
    if !app.developer_view() {
        return Groups { header: items_title(all.len()), dated: true, split: 0, middle: Vec::new() };
    }
    let wins: Vec<&Item> = all.iter().take_while(|i| app.is_win(&i.path)).collect();
    let split = entries.iter().take_while(|i| app.is_win(&i.path)).count();
    let disks = if app.junk_only { 0 } else { app.disks.len() };
    let rest = all.len() - wins.len();
    let disks_title = t!("ui.disks").to_string();
    let mut middle = Vec::new();
    let (header, dated) = if !wins.is_empty() {
        if disks > 0 {
            middle.push(Line::Group(disks_title, false));
        }
        let bytes: u64 = wins.iter().map(|w| w.size).sum();
        (tn!("ui.quick_wins", wins.len(), size = gb(bytes)), true)
    } else if disks > 0 {
        (disks_title, false)
    } else {
        (items_title(rest), true)
    };
    for disk in 0..disks {
        middle.extend([Line::Disk(disk), Line::DiskWhy]);
    }
    if (!wins.is_empty() || disks > 0) && rest > 0 {
        middle.push(Line::Group(items_title(rest), true));
    }
    Groups { header, dated, split, middle }
}

/// How many dots an item's row has at this width, and how wide the block
/// at its right is: tag, size, dots, share and date.
fn columns(width: u16) -> (u16, u16) {
    // Narrower, the dots shrink; narrower still, they and the share go.
    let dot_count: u16 = match width {
        72.. => 16,
        50..72 => 8,
        _ => 0,
    };
    let dots_block = if dot_count > 0 { dot_count + 1 + 4 + 1 } else { 0 };
    (dot_count, tag_width() + 1 + 8 + 1 + dots_block + age_width())
}

/// The lines of the list, and the first and last line of the highlighted
/// item. With `every_culprit`, each folder whose culprit is known shows it;
/// else only the telling ones do. The highlighted item's wrapped words are
/// cut to fit in `rows` with the item and its actions, so on a short screen
/// what can be done with it stays in view.
fn list_lines(
    app: &App,
    entries: &[Item],
    total: usize,
    every_culprit: bool,
    width: u16,
    rows: usize,
    groups: &Groups,
) -> (Vec<Line>, (usize, usize)) {
    let mut lines = Vec::new();
    let mut block = (0, 0);
    for (i, item) in entries.iter().enumerate() {
        if i == groups.split {
            lines.extend(groups.middle.iter().cloned());
        }
        let start = lines.len();
        lines.push(Line::Item(i));
        let culprit = if item.dir { app.culprits.get(&item.path) } else { None };
        if i == app.row {
            let under = match culprit {
                Some(CulpritState::Pending) => Some(Line::Pending),
                Some(CulpritState::Done(c)) if !c.chain.is_empty() => Some(Line::Culprit(i, true)),
                Some(CulpritState::Done(c)) if c.top.len() > 1 => Some(Line::Spread(i)),
                _ => None,
            };
            let armed = app.confirm == Some(Confirm::Item(item.path.clone()));
            let blocked = if app.selected != CategoryId::System && app.removing.as_ref() != Some(&item.path) && !armed {
                app.blocked(Some(item))
            } else {
                None
            };
            // Rows left once the item, the line under it and the actions are in.
            // Short of room, the label keeps one line and why it can't be
            // removed gets one, before either gets more.
            let extra = rows.saturating_sub(2 + usize::from(under.is_some()));
            let label = app.label(item);
            // Said once: the item's row already shows its tag.
            if !said_below(&label.reason, blocked.as_deref()) && (!label.reason.is_empty() || label.verdict != Verdict::Yours) {
                let (color, _) = label_style(&label);
                let word = match label.verdict {
                    Verdict::Unused => t!("ui.probably_unused"),
                    Verdict::Yours => t!("ui.yours"),
                    _ => label.tag(),
                };
                let reason = after_tag(&label.reason, word);
                let reason = if reason.is_empty() { String::new() } else { format!(" · {reason}") };
                let parts = [(word, bold(color)), (reason.as_str(), style(MUTED))];
                let most = if blocked.is_some() { extra.saturating_sub(1).max(extra.min(1)) } else { extra };
                lines.extend(wrap(&parts, width, most.min(2)).into_iter().map(Line::Text));
            }
            lines.extend(under);
            lines.push(Line::Actions(i));
            if let Some(reason) = blocked {
                let text = t!("ui.cant_remove", why = reason.to_lowercase());
                let most = rows.saturating_sub(lines.len() - start).min(3);
                lines.extend(wrap(&[(text.as_str(), style(FAINT))], width, most).into_iter().map(Line::Text));
            }
            block = (start, lines.len() - 1);
        } else if every_culprit {
            match culprit {
                Some(CulpritState::Done(c)) if !c.chain.is_empty() => lines.push(Line::Culprit(i, false)),
                Some(CulpritState::Done(c)) if c.top.len() > 1 => lines.push(Line::Spread(i)),
                _ => {}
            }
        } else if telling(item, culprit) {
            lines.push(Line::Culprit(i, false));
        }
    }
    if groups.split >= entries.len() {
        lines.extend(groups.middle.iter().cloned());
    }
    if total > entries.len() {
        lines.push(Line::More(total - entries.len()));
    }
    (lines, block)
}

fn inside(buf: &mut Buffer, ui: &mut Ui, app: &mut App, area: Rect) {
    if area.width < 30 {
        return;
    }
    let limit = area.right();
    let info = app.selected.info();
    let scope = app.scope_size();
    let mut y = area.y;

    // Breadcrumb, with the size of what is on screen at the right; the share
    // of the disk and the tier give way when the breadcrumb needs the room.
    let mut parts: Vec<(String, Option<usize>)> = vec![(info.name().to_string(), None)];
    parts.extend(app.stack.iter().enumerate().map(|(i, level)| (app_name(app, &level.path, i), Some(i))));
    let crumb_len: u16 = parts.iter().map(|(label, _)| width(label)).sum::<u16>() + 3 * (parts.len() as u16 - 1);
    let share =
        if app.scan.space.total > 0 { t!("ui.share", pct = pct(scope, app.scan.space.total)) } else { t!("ui.share_unknown").into() };
    let tier = info.tier.label().to_lowercase();
    let mut right_parts = vec![(gb(scope), bold(FG)), (share, style(MUTED)), (tier, style(tier_color(info.tier)))];
    let right_len = |parts: &[(String, Style)]| parts.iter().map(|(text, _)| width(text) + 2).sum::<u16>() - 2;
    while right_parts.len() > 1 && crumb_len + 2 + right_len(&right_parts) > area.width {
        right_parts.pop();
    }
    let rx = limit.saturating_sub(right_len(&right_parts));
    let mut x = rx;
    for (text, text_style) in &right_parts {
        x = put(buf, x, y, limit, text, *text_style) + 2;
    }

    let crumb_limit = rx.saturating_sub(2);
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
            let text = format!("{}{}", t!("ui.clear_again", size = gb(scope)), app.marker());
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
    if let Some(level) = app.stack.last() {
        put(buf, area.x, y, text_limit, &app.short(&level.path), style(FAINT));
        y += 1;
    } else {
        // The whole description, on as many lines as it needs, up to three.
        let lines = wrap(&[(info.blurb(), style(FAINT))], text_limit.saturating_sub(area.x), 3);
        for line in &lines {
            put_spans(buf, area.x, y, text_limit, line);
            y += 1;
        }
        y += u16::from(lines.is_empty());
    }

    // How much of this looks like junk.
    let (junk, unused) = app.reclaimable();
    if junk + unused >= 1_000_000 || app.junk_only {
        let mut x = area.x;
        if junk >= 1_000_000 {
            x = put(buf, x, y, limit, &size(junk), bold(GREEN));
            x = put(buf, x, y, limit, &format!(" {}", t!("tag.junk")), style(MUTED));
        }
        if junk >= 1_000_000 && unused >= 1_000_000 {
            x = put(buf, x, y, limit, "   ·   ", style(FAINT));
        }
        if unused >= 1_000_000 {
            x = put(buf, x, y, limit, &size(unused), bold(AMBER));
            x = put(buf, x, y, limit, &format!(" {}", t!("ui.probably_unused")), style(MUTED));
        }
        // The long label when there is room for it, else the footer's.
        let labels = if app.junk_only { [t!("ui.show_everything"), t!("ui.everything")] } else { [t!("ui.show_junk"), t!("ui.junk_only")] };
        let key_color = if app.junk_only { AMBER } else { FG };
        let h = labels.into_iter().map(|label| Hint { key_color, ..hint("f", label, Cmd::Filter) }).find(|h| x + 2 + h.len() <= limit);
        if let Some(h) = h {
            h.draw(buf, ui, limit - h.len(), y, limit);
        }
    }
    y += 2;

    // The list.
    if app.system_view() {
        return system_list(buf, ui, app, area, y);
    }
    let all = app.all_entries();
    let entries: Vec<Item> = all.iter().take(MAX_ROWS).cloned().collect();
    let groups = groups(app, &all, &entries);
    let title_style = style(if app.pane == Pane::List { MUTED } else { FAINT });
    list_header(buf, app, Rect::new(area.x + 2, y, limit.saturating_sub(area.x + 2), 1), &groups, all.len(), title_style);
    y += 1;

    let list_area = Rect::new(area.x, y, area.width, area.bottom().saturating_sub(y));
    if entries.is_empty() && groups.middle.is_empty() {
        put(buf, area.x + 4, y + 1, limit, &empty_text(app), style(FAINT));
        return;
    }

    // Folders show their culprits when there is room for all of them.
    let height = list_area.height as usize;
    let text_width = limit.saturating_sub(area.x + 4);
    // One row may go to the "↓ more" line.
    let room = height.saturating_sub(1);
    let (mut lines, mut block) = list_lines(app, &entries, all.len(), true, text_width, room, &groups);
    if lines.len() > height {
        (lines, block) = list_lines(app, &entries, all.len(), false, text_width, room, &groups);
    }

    // Keep the highlighted item and its details on screen. When the list is
    // longer than the screen, the last row says how much is below.
    let overflow = lines.len() > height;
    let rows = if overflow { height.saturating_sub(1) } else { height };
    // Show as much of the details as fits, but the item's own row always
    // wins: the reasons and actions mean nothing without it.
    if block.1 >= app.scroll + rows {
        app.scroll = (block.1 + 1).saturating_sub(rows);
    }
    app.scroll = app.scroll.min(block.0);
    app.scroll = app.scroll.min(lines.len().saturating_sub(rows));

    let max = entries.first().map(|i| i.size).unwrap_or(1).max(1);
    for (n, line) in lines.iter().skip(app.scroll).take(rows).enumerate() {
        let y = list_area.y + n as u16;
        match line {
            Line::Item(i) => item_line(buf, ui, app, &entries[*i], *i, max, list_area, y),
            Line::Text(spans) => {
                put_spans(buf, area.x + 4, y, limit, spans);
            }
            Line::Pending => {
                put(buf, area.x + 4, y, limit, &format!("└ {}", t!("ui.finding_culprit")), style(FAINT));
            }
            Line::Culprit(i, highlighted) => culprit_line(buf, app, &entries[*i], area.x + 4, y, limit, *highlighted),
            Line::Spread(i) => {
                if let Some(CulpritState::Done(c)) = app.culprits.get(&entries[*i].path) {
                    let x = put(buf, area.x + 4, y, limit, &format!("└ {} ", t!("ui.spread_out")), style(FAINT));
                    let shown: Vec<(String, String)> = c.top.iter().map(|t| (name(&t.path), size(t.size))).collect();
                    put(buf, x, y, limit, &spread_text(&shown, limit.saturating_sub(x)), style(MUTED));
                }
            }
            Line::Actions(i) => actions_line(buf, ui, app, &entries[*i], area.x + 4, y, limit),
            Line::More(count) => {
                put(buf, area.x + 4, y, limit, &format!("… {}", t!("ui.and_smaller", n = count)), style(FAINT));
            }
            Line::Group(title, dated) => group_title(buf, area.x + 2, y, limit, title, *dated, title_style),
            Line::Disk(d) => {
                if let Some(disk) = app.disks.get(*d) {
                    let block_x = limit.saturating_sub(columns(area.width).1);
                    let name_limit = block_x.saturating_sub(1);
                    let x = put(buf, area.x + 4, y, name_limit, &disk.name, style(BRIGHT));
                    put(buf, x + 2, y, name_limit, &name(&disk.path), style(FAINT));
                    put(buf, block_x, y, limit, t!("tag.system"), style(SYSTEM));
                    put_right(buf, block_x + tag_width() + 1 + 8, y, &size(disk.size), style(MUTED));
                }
            }
            Line::DiskWhy => {
                put(buf, area.x + 4, y, limit, &disk_why(), style(FAINT));
            }
        }
    }
    if overflow {
        let below = &lines[(app.scroll + rows).min(lines.len())..];
        let items = below.iter().filter(|l| matches!(l, Line::Item(_))).count();
        let smaller: usize = below.iter().map(|l| if let Line::More(n) = l { *n } else { 0 }).sum();
        if items + smaller > 0 {
            let y = list_area.y + rows as u16;
            put(buf, area.x + 4, y, limit, &format!("↓ {}", t!("ui.more", n = items + smaller)), style(FAINT));
        }
    }
}

/// " · videos" while the list shows one type of item, else nothing.
fn type_words(app: &App) -> String {
    if app.item_type == ItemType::All { String::new() } else { format!(" · {}", app.item_type.words()) }
}

/// The line above the list: what it holds and in which order ("24 items ·
/// by size"), or, while there is a search, the search line ("/ cap_ · 3 of
/// 24 items · by size"), with "last used" at the right when its rows are dated.
fn list_header(buf: &mut Buffer, app: &App, at: Rect, groups: &Groups, shown: usize, title_style: Style) {
    let (x, y, limit) = (at.x, at.y, at.right());
    if !app.searching && app.search.is_empty() {
        let title = format!("{} · {}", groups.header, app.sort.words());
        return group_title(buf, x, y, limit, &title, groups.dated, title_style);
    }
    let end = if groups.dated { put_right(buf, limit, y, t!("ui.last_used"), style(FAINT)).saturating_sub(2) } else { limit };
    let x = put(buf, x, y, end, "/ ", style(MUTED));
    let x = put(buf, x, y, end, &app.search, bold(FG));
    let x = if app.searching { put(buf, x, y, end, "_", style(FG)) } else { x };
    let total = app.unfiltered_count();
    let rest = format!(" · {}{} · {}", tn!("ui.shown_of", total, shown = shown), type_words(app), app.sort.words());
    put(buf, x, y, end, &rest, title_style);
}

/// The title of a group of rows, and "last used" at the right when its rows are dated.
fn group_title(buf: &mut Buffer, x: u16, y: u16, limit: u16, title: &str, dated: bool, title_style: Style) {
    let end = if dated { put_right(buf, limit, y, t!("ui.last_used"), style(FAINT)).saturating_sub(2) } else { limit };
    put(buf, x, y, end, title, title_style);
}

/// One line of System data's list.
enum PartLine {
    Part(usize),
    Text(Vec<Span>),
    Actions(usize),
}

/// System data part by part, biggest first: its size, or "unknown" when it
/// takes administrator rights to know, and the official way to shrink it.
/// The highlighted part also says what it is, in full.
fn system_list(buf: &mut Buffer, ui: &mut Ui, app: &mut App, area: Rect, y: u16) {
    let limit = area.right();
    let parts = app.system_parts();
    if !parts.is_empty() {
        let title = t!("ui.parts", n = parts.len());
        put(buf, area.x + 2, y, limit, &title, style(if app.pane == Pane::List { MUTED } else { FAINT }));
    }
    let list_area = Rect::new(area.x, y + 1, area.width, area.bottom().saturating_sub(y + 1));
    if parts.is_empty() {
        let text = if app.scan.phase == Phase::Done { t!("ui.working_system") } else { t!("ui.still_measuring") };
        put(buf, area.x + 4, list_area.y + 1, limit, text, style(FAINT));
        return;
    }

    let width = limit.saturating_sub(area.x + 4);
    let height = list_area.height as usize;
    // One row may go to the "↓ more" line.
    let room = height.saturating_sub(1);
    let mut lines = Vec::new();
    let mut block = (0, 0);
    for (i, part) in parts.iter().enumerate() {
        let start = lines.len();
        lines.push(PartLine::Part(i));
        if i != app.row {
            let text = format!("└ {}", part.shrink.unwrap_or(part.about));
            lines.push(PartLine::Text(vec![(fit(&text, width), style(FAINT))]));
            continue;
        }
        // Rows left once the part is in. Short of room, how to shrink it
        // comes first, then one line of what it is, then the rest of that,
        // then its actions (o is in the footer too).
        let extra = room.saturating_sub(1);
        let shrink = part.shrink.map(|text| [(t!("ui.to_shrink"), bold(GREEN)), (text, style(BRIGHT))]);
        let shrink_rows = shrink.as_ref().map_or(0, |s| wrap(s, width, 3).len().min(extra.saturating_sub(1).max(1)));
        let about = wrap(&[(part.about, style(MUTED))], width, extra.saturating_sub(shrink_rows).clamp(1, 3));
        let acts = app.part_folder(part).is_some() || part.path.is_some() || !Tool::for_part(part).is_empty();
        let actions = acts && extra > shrink_rows + about.len();
        lines.extend(about.into_iter().map(PartLine::Text));
        if let Some(shrink) = &shrink {
            lines.extend(wrap(shrink, width, shrink_rows.max(1)).into_iter().map(PartLine::Text));
        }
        if actions {
            lines.push(PartLine::Actions(i));
        }
        block = (start, lines.len() - 1);
    }

    let overflow = lines.len() > height;
    let rows = if overflow { height.saturating_sub(1) } else { height };
    if block.1 >= app.scroll + rows {
        app.scroll = (block.1 + 1).saturating_sub(rows);
    }
    app.scroll = app.scroll.min(block.0);
    app.scroll = app.scroll.min(lines.len().saturating_sub(rows));

    let block_x = limit.saturating_sub(columns(area.width).1);
    for (n, line) in lines.iter().skip(app.scroll).take(rows).enumerate() {
        let y = list_area.y + n as u16;
        match line {
            PartLine::Part(i) => {
                let part = &parts[*i];
                let selected = app.row == *i;
                let focused = selected && app.pane == Pane::List;
                let marker = if focused {
                    "›"
                } else if selected {
                    "·"
                } else {
                    " "
                };
                put(buf, area.x, y, limit, marker, bold(if focused { SYSTEM } else { FAINT }));
                put(buf, area.x + 4, y, block_x.saturating_sub(1), part.name, if selected { bold(FG) } else { style(BRIGHT) });
                let (amount, tone) = match part.size {
                    Some(bytes) => (size(bytes), if selected { FG } else { MUTED }),
                    None => (t!("ui.unknown").to_string(), FAINT),
                };
                put_right(buf, block_x + tag_width() + 1 + 8, y, &amount, style(tone));
                ui.hits.push((Rect::new(area.x, y, area.width, 1), Hit::Row(*i)));
            }
            PartLine::Text(spans) => {
                put_spans(buf, area.x + 4, y, limit, spans);
            }
            PartLine::Actions(i) => {
                let part = &parts[*i];
                let mut x = area.x + 4;
                if app.part_folder(part).is_some() {
                    x = hint("→", t!("hint.open"), Cmd::Open).draw(buf, ui, x, y, limit) + 3;
                }
                // The tool that shrinks it, before seeing its folder: the way out is worth more.
                for tool in Tool::for_part(part) {
                    let (key, words) = tool.key();
                    x = Hint { key_color: GREEN, ..hint(key, words, Cmd::Tool(tool)) }.draw(buf, ui, x, y, limit) + 3;
                }
                if part.path.is_some() {
                    hint("o", t!("hint.reveal"), Cmd::Reveal).draw(buf, ui, x, y, limit);
                }
            }
        }
    }
    if overflow {
        let below = lines[(app.scroll + rows).min(lines.len())..].iter().filter(|l| matches!(l, PartLine::Part(_))).count();
        if below > 0 {
            put(buf, area.x + 4, list_area.y + rows as u16, limit, &format!("↓ {}", t!("ui.more", n = below)), style(FAINT));
        }
    }
}

fn app_name(app: &App, path: &Path, level: usize) -> String {
    if level == 0 && app.selected == CategoryId::Trash { spacehound_core::recycle::display_name(path) } else { app.folder_name(path) }
}

fn empty_text(app: &App) -> String {
    let filtered = app.unfiltered_count() > 0;
    if filtered && !app.search.is_empty() {
        return t!("ui.no_name_match", search = app.search);
    }
    if filtered && app.item_type != ItemType::All {
        return t!("ui.no_type", kind = app.item_type.words());
    }
    let text = if app.listing {
        t!("ui.measuring_inside")
    } else if app.layout.is_none() {
        t!("ui.looking_at_drive")
    } else if app.junk_only {
        t!("ui.nothing_junk")
    } else if app.scan.phase == Phase::Scanning && app.stack.is_empty() {
        t!("ui.still_measuring")
    } else if app.selected == CategoryId::System {
        t!("ui.system_empty")
    } else if !app.stack.is_empty() {
        t!("ui.empty_folder")
    } else if app.scan.size(app.selected) < 1_000_000 {
        t!("ui.nothing_here")
    } else {
        t!("ui.nothing_large")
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
    let (verdict_color, tag) = label_style(&label);
    let (dot_count, right_block) = columns(area.width);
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
    // Marked to be removed with others; its name still ends in \ when it is a folder.
    if app.is_marked(&item.path) {
        put(buf, area.x + 2, y, limit, MARK, bold(AMBER));
    } else if item.dir {
        put(buf, area.x + 2, y, limit, console::folder(), style(rgb(info.color)));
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
    x += tag_width() + 1;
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
    if dot_count > 0 {
        meter::dots(
            buf,
            Position::new(x, y),
            dot_count,
            item.size as f64 / max as f64,
            color,
            index as u32 + 3,
            label.verdict == Verdict::Yours && !selected,
            ui.light,
        );
        x += dot_count + 1;
        put_right(buf, x + 4, y, &pct(item.size, app.scope_size()), style(FAINT));
        x += 5;
    }
    // A folder's own date says nothing about what is inside (an app folder
    // made in 2024 whose files changed today): no date until it is measured.
    if let Some(used) = app.usage.get(&item.path).filter(|u| u.kind.telling()) {
        let age = now_ms() - used.at;
        put_right(buf, x + age_width(), y, &short_age(age), style(if age > 180 * 86_400_000 { AMBER } else { FAINT }));
    }
    ui.hits.push((Rect::new(area.x, y, area.width, 1), Hit::Row(index)));
}

/// "└ mostly in a\b\c.mp4  31.2 GB · 77%  junk", under a folder.
fn culprit_line(buf: &mut Buffer, app: &App, item: &Item, x: u16, y: u16, limit: u16, highlighted: bool) {
    let Some(CulpritState::Done(culprit)) = app.culprits.get(&item.path) else { return };
    let Some(last) = culprit.chain.last() else { return };
    let label = app.label_with(last, None);
    let verdict = label.verdict;
    let (color, tag) = label_style(&label);
    let mut tail = format!("  {} · {}", size(last.size), pct(last.size, item.size));
    if verdict != Verdict::Yours && !tag.is_empty() {
        tail += &format!("  {tag}");
    }
    let x = put(buf, x, y, limit, &format!("└ {} ", t!("ui.mostly_in")), style(FAINT));
    let path = relative(&item.path, &last.path) + if last.dir { "\\" } else { "" };
    let x = put(buf, x, y, limit.saturating_sub(width(&tail)), &path, style(if highlighted { FG } else { MUTED }));
    let size_text = format!("  {}", size(last.size));
    let x = put(buf, x, y, limit, &size_text, style(MUTED));
    let x = put(buf, x, y, limit, &format!(" · {}", pct(last.size, item.size)), style(FAINT));
    if verdict != Verdict::Yours && !tag.is_empty() {
        put(buf, x + 2, y, limit, tag, style(color));
    }
}

/// What can be done with the highlighted item. Why it cannot be removed,
/// when it cannot, goes on the lines below.
fn actions_line(buf: &mut Buffer, ui: &mut Ui, app: &App, item: &Item, x: u16, y: u16, limit: u16) {
    let for_good = app.for_good(&item.path);
    if app.removing.as_ref() == Some(&item.path) {
        put(buf, x, y, limit, if for_good { t!("ui.deleting") } else { t!("ui.moving_to_bin") }, style(MUTED));
        return;
    }
    let uninstall = app.uninstall_for(item);
    if let Some(how) = uninstall.as_ref().filter(|_| app.confirm == Some(Confirm::Uninstall(item.path.clone()))) {
        let marker = app.marker();
        let candidates = [format!("{}{marker}", t!("ui.u_again_to", what = how.words())), format!("{}{marker}", t!("ui.u_again"))];
        let [.., last] = &candidates;
        let text = candidates.iter().find(|t| x + width(t) <= limit).unwrap_or(last);
        let end = put(buf, x, y, limit, text, bold(APP));
        ui.hits.push((Rect::new(x, y, end - x, 1), Hit::Cmd(Cmd::Uninstall)));
        return;
    }
    // Armed, the second press is all that matters: it gets the whole line.
    if app.selected != CategoryId::System && app.confirm == Some(Confirm::Item(item.path.clone())) {
        let marker = app.marker();
        // A leftover app folder's caches go with it.
        let bytes = size(app.whole_size(item));
        // The marker, and "for good", must survive narrow windows: shorter
        // words before cutting them.
        let candidates = if for_good {
            [
                format!("{}{marker}", t!("ui.del_again_good", size = bytes)),
                format!("{}{marker}", t!("ui.del_again_good_short", size = bytes)),
                format!("{}{marker}", t!("ui.del_again")),
            ]
        } else {
            [
                format!("{}{marker}", t!("ui.del_again_bin", size = bytes)),
                format!("{}{marker}", t!("ui.del_again_bin_short", size = bytes)),
                format!("{}{marker}", t!("ui.del_again")),
            ]
        };
        let [.., last] = &candidates;
        let text = candidates.iter().find(|t| x + width(t) <= limit).unwrap_or(last);
        let end = put(buf, x, y, limit, text, bold(RED));
        ui.hits.push((Rect::new(x, y, end - x, 1), Hit::Cmd(Cmd::Remove)));
        return;
    }
    let mut hints = Vec::new();
    if item.dir {
        hints.push(hint("→", t!("hint.open"), Cmd::Open));
    }
    if matches!(app.culprits.get(&item.path), Some(CulpritState::Done(c)) if !c.chain.is_empty()) {
        hints.push(Hint { key_color: AMBER, ..hint("g", t!("hint.go_to_culprit"), Cmd::Culprit) });
    }
    // Before "show in explorer": the way out for an app is worth more than seeing its folder.
    if uninstall.is_some() {
        hints.push(Hint { key_color: APP, ..hint("u", t!("key.uninstall"), Cmd::Uninstall) });
    }
    hints.push(hint("o", t!("hint.reveal"), Cmd::Reveal));
    if app.selected != CategoryId::System && app.blocked(Some(item)).is_none() {
        let label = if for_good { t!("hint.delete") } else { t!("hint.to_bin") };
        hints.push(Hint { key_color: RED, ..hint("del", label, Cmd::Remove) });
        let mark = if app.is_marked(&item.path) { t!("hint.unmark") } else { t!("key.mark") };
        hints.push(Hint { key_color: AMBER, ..hint("m", mark, Cmd::Mark) });
    }
    let mut x = x;
    for h in &hints {
        x = h.draw(buf, ui, x, y, limit) + 3;
    }
}

// ---- bottom line -----------------------------------------------------------------------

fn bottom_line(buf: &mut Buffer, ui: &mut Ui, app: &App, x0: u16, right: u16, y: u16) {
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
        if app.selected != CategoryId::System {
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

fn keys() -> [KeyGroup; 5] {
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
fn help(buf: &mut Buffer, ui: &mut Ui, area: Rect) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Options;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};
    use spacehound_core::drives::{Drive, DriveKind};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    fn settle(app: &mut App, wait: Duration) {
        let start = Instant::now();
        while start.elapsed() < wait {
            app.tick();
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The demo PC, measured.
    fn demo() -> (App, Ui) {
        let mut app = App::new(Options { demo: true, dry_run: false, drive: None });
        let start = Instant::now();
        while app.scan.phase != Phase::Done && start.elapsed() < Duration::from_secs(10) {
            settle(&mut app, Duration::from_millis(50));
        }
        settle(&mut app, Duration::from_millis(300));
        (app, Ui::default())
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

    /// The rows of the detail pane, from its left edge: past the margin, the categories and the gap.
    fn detail(screen: &str, w: u16) -> Vec<String> {
        let skip = 2 + if w < WIDE { LEFT_COMPACT } else { LEFT } as usize + GAP as usize;
        screen.lines().map(|line| line.chars().skip(skip).collect()).collect()
    }

    fn squash(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn press(app: &mut App, code: KeyCode) {
        crate::input::key(app, KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// Draws the demo PC at a few moments; run with --nocapture to look at it.
    #[test]
    fn demo_screens() {
        let (mut app, mut ui) = demo();
        let home = render(&mut app, &mut ui, 130, 36);
        println!("{home}");
        assert!(home.contains("spacehound"));
        assert!(home.contains("431.0 GB used of 512 GB"));
        assert!(home.contains("safe to clear"));
        assert!(home.contains("about 21% of the disk"));

        app.select(CategoryId::Documents, Pane::List);
        settle(&mut app, Duration::from_millis(900));
        let list = render(&mut app, &mut ui, 130, 36);
        println!("{list}");
        assert!(list.contains("code\\"));
        assert!(list.contains("Win11_24H2_English_x64.iso"));

        let window = render(&mut app, &mut ui, 108, 34);
        println!("{window}");
        let small = render(&mut app, &mut ui, 80, 24);
        println!("{small}");

        crate::input::run(&mut app, Cmd::Open);
        settle(&mut app, Duration::from_millis(900));
        let inside = render(&mut app, &mut ui, 130, 36);
        println!("{inside}");
        assert!(inside.contains("Documents \\ code"));
        // The breadcrumb keeps its room at the usual window size.
        assert!(render(&mut app, &mut ui, 108, 34).contains("Documents \\ code"));

        let tiny = render(&mut app, &mut ui, 60, 15);
        assert!(tiny.contains("make this window bigger"));
    }

    /// The demo PC in French at the usual window size: the words fit their
    /// places, the columns keep their room, and the list of keys is whole.
    #[test]
    fn french_fits_the_usual_window() {
        use spacehound_core::i18n::{Lang, scoped};
        scoped(Lang::Fr, || {
            let (mut app, mut ui) = demo();
            let home = render(&mut app, &mut ui, 118, 34);
            println!("{home}");
            for words in
                ["431,0 Go utilisés sur 512 Go", "81,0 Go libres", "84 % rempli", "catégories", "à vider sans risque", " % du disque"]
            {
                assert!(home.contains(words), "{words}:\n{home}");
            }
            // Every category name keeps a space before its size.
            for id in CategoryId::ALL {
                let row = home.lines().find(|l| l.contains(id.name())).unwrap_or_else(|| panic!("{:?}:\n{home}", id));
                assert!(row.contains(&format!("{} ", id.name())), "{row}");
            }

            app.select(CategoryId::Documents, Pane::List);
            settle(&mut app, Duration::from_millis(900));
            let list = render(&mut app, &mut ui, 118, 34);
            println!("{list}");
            assert!(list.contains("dernier usage") && list.contains("par taille"), "{list}");
            // The tag column is as wide as its longest word: the size never runs into it.
            let iso = list.lines().find(|l| l.contains("Win11_24H2")).unwrap_or_else(|| panic!("{list}"));
            assert!(iso.contains(" jetable  "), "{iso}");
            let old = list.lines().find(|l| l.contains("xampp")).unwrap_or_else(|| panic!("{list}"));
            assert!(old.contains(" oublié  ") && old.ends_with(" 2 ans"), "{old}");
            // The quick wins keep a space between what a button does and its size.
            assert!(list.contains("■ vider corbeille ") && list.contains("■ vider les caches "), "{list}");
            assert!(list.contains("? touches"), "{list}");

            app.select(CategoryId::Caches, Pane::List);
            settle(&mut app, Duration::from_millis(300));
            let caches = render(&mut app, &mut ui, 118, 34);
            assert!(caches.contains("Cache de CapCut"), "{caches}");

            for (w, h) in [(118, 34), (80, 24)] {
                press(&mut app, KeyCode::Char('?'));
                let screen = render(&mut app, &mut ui, w, h);
                println!("{screen}");
                for (group, keys) in keys() {
                    assert!(screen.contains(group), "{group} at {w}x{h}:\n{screen}");
                    for (key, what) in keys {
                        assert!(screen.lines().any(|l| l.contains(key) && l.contains(what)), "{key} {what} at {w}x{h}:\n{screen}");
                    }
                }
                press(&mut app, KeyCode::Char('?'));
            }
        });
    }

    #[test]
    fn descriptions_wrap_instead_of_being_cut() {
        let (mut app, mut ui) = demo();
        for (w, h) in [(108, 34), (80, 24)] {
            for id in CategoryId::ALL {
                app.select(id, Pane::Sidebar);
                let screen = render(&mut app, &mut ui, w, h);
                let rows = detail(&screen, w)[9..14].join(" ");
                let text = squash(&rows.replace("c clear caches", "").replace("c empty recycle bin", ""));
                assert!(text.contains(id.info().blurb()), "{id:?} at {w}x{h}:\n{screen}");
            }
        }
    }

    #[test]
    fn spread_out_folders_keep_names_whole() {
        let (mut app, mut ui) = demo();
        app.select(CategoryId::Documents, Pane::List);
        settle(&mut app, Duration::from_millis(900));
        let code = app.entries()[app.row].clone();
        let Some(CulpritState::Done(culprit)) = app.culprits.get(&code.path).cloned() else { panic!("no culprit for {code:?}") };
        let names: Vec<String> = culprit.top.iter().map(|t| name(&t.path)).collect();
        let entries: Vec<String> = culprit.top.iter().map(|t| format!("{} {}", name(&t.path), size(t.size))).collect();
        assert!(entries.len() > 1);

        for (w, h) in [(108, 34), (130, 36), (80, 24)] {
            let screen = render(&mut app, &mut ui, w, h);
            let line = screen.lines().find(|l| l.contains("spread out:")).unwrap_or_else(|| panic!("no spread line:\n{screen}"));
            let shown = line.split("spread out: ").nth(1).unwrap();
            assert!(!shown.contains('…'), "{line}");
            for piece in shown.split("  ·  ") {
                let more = piece.strip_prefix('+').is_some_and(|p| p.ends_with(" more"));
                let whole = entries.contains(&piece.to_string()) || names.contains(&piece.to_string());
                assert!(more || whole, "{piece:?} in {line}");
            }
        }
    }

    #[test]
    fn spread_text_fits_whole_entries() {
        let entries: Vec<(String, String)> =
            [("node_modules", "7.6 GB"), ("renders", "5.4 GB"), ("data", "1.2 GB")].map(|(n, s)| (n.into(), s.into())).to_vec();
        assert_eq!(spread_text(&entries, 80), "node_modules 7.6 GB  ·  renders 5.4 GB  ·  data 1.2 GB");
        assert_eq!(spread_text(&entries, 50), "node_modules 7.6 GB  ·  renders 5.4 GB  ·  +1 more");
        assert_eq!(spread_text(&entries, 31), "node_modules 7.6 GB  ·  +2 more");
        assert_eq!(spread_text(&entries, 30), "node_modules 7.6 GB");
        assert_eq!(spread_text(&entries, 15), "node_modules");
        assert_eq!(spread_text(&entries, 10), "node_modu…");
    }

    #[test]
    fn wrap_breaks_between_words() {
        let plain = |lines: Vec<Vec<Span>>| -> Vec<String> { lines.into_iter().map(|l| l.into_iter().map(|(t, _)| t).collect()).collect() };
        let s = Style::default();
        assert_eq!(plain(wrap(&[("one two three four", s)], 9, 3)), ["one two", "three", "four"]);
        assert_eq!(plain(wrap(&[("one two three four", s)], 9, 2)), ["one two", "three…"]);
        assert_eq!(plain(wrap(&[("one twothree", s)], 8, 1)), ["one…"]);
        assert_eq!(plain(wrap(&[("onetwothree", s)], 8, 1)), ["onetwot…"]);
        assert_eq!(plain(wrap(&[("abcdefghij", s)], 4, 3)), ["abcd", "efgh", "ij"]);
        assert_eq!(plain(wrap(&[("unused", s), (" · not touched", s)], 20, 2)), ["unused · not touched"]);
        assert!(wrap(&[("text", s)], 0, 2).is_empty());
    }

    #[test]
    fn progress_says_how_much_and_how_long_without_a_percent() {
        let gb = 1_000_000_000;
        let left = |secs: f64| Estimate { remaining: Duration::from_secs_f64(secs), fraction: 0.5 };
        let text =
            |measured, used, secs, estimate: Option<Estimate>| progress_text(measured, used, Duration::from_secs(secs), estimate.as_ref());
        // The words are core's, the same as the desktop's; tested there.
        assert_eq!(text(118 * gb, 214 * gb, 8, Some(left(44.0))), "measuring · 118 GB of about 214 GB · 8s · about 45s left");
        assert_eq!(text(230 * gb, 214 * gb, 62, None), "measuring · 230 GB · 1m 2s");

        // Shorter and shorter, each one different, down to the bare word.
        let lines = progress_lines(38 * gb, 214 * gb, Duration::from_secs(12), Some(&left(40.0)));
        assert_eq!(
            lines,
            [
                "measuring · 38 GB of about 214 GB · 12s · about 40s left",
                "measuring · 38 GB of about 214 GB · about 40s left",
                "measuring · 38 GB · about 40s left",
                "measuring · about 40s left",
                "measuring · 38 GB",
                "measuring",
            ]
        );
        let lines = progress_lines(38 * gb, 214 * gb, Duration::from_secs(12), None);
        assert_eq!(
            lines,
            ["measuring · 38 GB of about 214 GB · 12s", "measuring · 38 GB of about 214 GB", "measuring · 38 GB", "measuring"]
        );
        assert!(lines.iter().all(|l| !l.contains('%')));
    }

    #[test]
    fn header_shows_progress_while_measuring() {
        let mut app = App::new(Options { demo: true, dry_run: false, drive: None });
        let mut ui = Ui::default();
        settle(&mut app, Duration::from_millis(400));
        for (w, h) in [(118, 34), (80, 24)] {
            assert_eq!(app.scan.phase, Phase::Scanning);
            let screen = render(&mut app, &mut ui, w, h);
            let top = screen.lines().nth(1).unwrap();
            assert!(!top.contains('%'), "{top}");
            // The demo has a past scan to go by: the time left fits even at 80 columns.
            assert!(top.contains("measuring · ") && top.contains(" left"), "{w}x{h}: {top}");
            assert!(w < 118 || top.contains(" GB of about 431 GB · 0s · "), "{w}x{h}: {top}");
        }
    }

    #[test]
    fn footer_offers_every_key() {
        let (mut app, mut ui) = demo();
        for (w, h) in [(130, 36), (108, 34), (80, 24)] {
            for pane in [Pane::Sidebar, Pane::List] {
                app.select(CategoryId::Documents, pane);
                let screen = render(&mut app, &mut ui, w, h);
                let footer = screen.lines().nth(h as usize - 2).unwrap();
                assert!(footer.contains("? keys"), "{w}x{h}: {footer}");
                assert!(footer.contains("q quit"), "{w}x{h}: {footer}");
            }
        }
        // A long note leaves room for "? keys".
        app.note = Some("x".repeat(200));
        let screen = render(&mut app, &mut ui, 80, 24);
        assert!(screen.lines().nth(22).unwrap().contains("? keys"));
    }

    #[test]
    fn help_lists_every_key_and_closes() {
        let (mut app, mut ui) = demo();
        for (w, h) in [(108, 34), (80, 24), (80, 22)] {
            press(&mut app, KeyCode::Char('?'));
            assert!(app.help);
            let screen = render(&mut app, &mut ui, w, h);
            println!("{screen}");
            for (group, keys) in keys() {
                assert!(screen.contains(group), "{group}");
                for (key, what) in keys {
                    let line = screen.lines().find(|l| l.contains(key) && l.contains(what));
                    assert!(line.is_some(), "{key} {what} at {w}x{h}:\n{screen}");
                }
            }
            // A click anywhere closes it, through the one place left to click.
            assert_eq!(ui.hit(0, 0), Some(Hit::Cmd(Cmd::Help)));
            press(&mut app, KeyCode::Char('q'));
            assert!(!app.help && !app.quit);
            assert!(!render(&mut app, &mut ui, w, h).contains("these keys"));
        }
    }

    #[test]
    fn list_uses_the_height() {
        let (mut app, mut ui) = demo();
        app.select(CategoryId::Documents, Pane::List);
        settle(&mut app, Duration::from_millis(1500));

        // The safe-to-clear box sits right under the categories, not far below.
        let screen = render(&mut app, &mut ui, 108, 34);
        let row = |text: &str| screen.lines().position(|l| l.contains(text)).unwrap_or_else(|| panic!("no {text}:\n{screen}"));
        assert_eq!(row("safe to clear"), row("Recycle Bin") + 2, "{screen}");
        // With room to spare, folders other than the highlighted one show their culprits.
        let under: usize = screen.lines().filter(|l| l.contains("└ ")).count();
        assert!(under >= 2, "{screen}");

        // Too short for the whole list: it runs to the footer and says what is below.
        let screen = render(&mut app, &mut ui, 80, 24);
        let rows: Vec<&str> = screen.lines().collect();
        assert!(rows[21].contains("↓ ") && rows[21].contains(" more"), "{screen}");
        // Moving down keeps the highlighted item on screen.
        for _ in 0..6 {
            press(&mut app, KeyCode::Down);
        }
        let screen = render(&mut app, &mut ui, 80, 24);
        assert!(screen.lines().any(|l| l.contains("› ")), "{screen}");
    }

    #[test]
    fn pretend_removals_say_so() {
        let (mut app, mut ui) = demo();
        app.select(CategoryId::Documents, Pane::List);
        app.remove_item();
        let screen = render(&mut app, &mut ui, 108, 34);
        assert!(screen.contains("del again to move 41.2 GB to the recycle bin (demo)"), "{screen}");
        assert!(!screen.to_lowercase().contains("pretend"));
        // Narrow, the words get shorter but the marker stays.
        let screen = render(&mut app, &mut ui, 80, 24);
        let line = screen.lines().find(|l| l.contains("del again")).unwrap_or_else(|| panic!("{screen}"));
        assert!(line.ends_with("(demo)") && !line.contains('…'), "{line}");

        app.select(CategoryId::Caches, Pane::Sidebar);
        crate::input::run(&mut app, Cmd::Clear);
        let screen = render(&mut app, &mut ui, 108, 34);
        assert!(screen.contains("c again to delete all 8.7 GB (demo)"), "{screen}");
        assert!(screen.contains("delete 8.7 GB? press again (demo)"), "{screen}");
    }

    #[test]
    fn narrow_confirm_still_says_for_good() {
        let (mut app, mut ui) = demo();
        // The demo's files, but a real run: emptying the bin is permanent.
        app.opts.demo = false;
        app.select(CategoryId::Documents, Pane::Sidebar);
        app.confirm = Some(Confirm::Category(CategoryId::Trash));
        let screen = render(&mut app, &mut ui, 90, 30);
        let line = screen.lines().find(|l| l.contains("again")).unwrap_or_else(|| panic!("{screen}"));
        assert!(line.contains("for good"), "{screen}");
    }

    #[test]
    fn highlighted_item_stays_on_screen() {
        let (mut app, mut ui) = demo();
        app.select(CategoryId::Documents, Pane::List);
        settle(&mut app, Duration::from_millis(1500));
        // The longest details: every item also says why it cannot be removed.
        app.layout.as_mut().unwrap().look_only = Some("another windows install · clean it up from that windows".into());
        for (w, h) in [(80, 22), (80, 24)] {
            for r in 0..app.entries().len() {
                app.row = r;
                let screen = render(&mut app, &mut ui, w, h);
                // Long names are cut at this width: their start is enough.
                let item: String = name(&app.entries()[r].path).chars().take(12).collect();
                assert!(screen.contains(&item), "{item} at {w}x{h}:\n{screen}");
                assert!(screen.lines().any(|l| l.contains("› ")), "{item} at {w}x{h}:\n{screen}");
                // And what can be done with it; with a few more rows, why it can't be removed.
                assert!(screen.contains("o show"), "{item} at {w}x{h}:\n{screen}");
                assert!(h < 24 || screen.contains("can't remove"), "{item} at {w}x{h}:\n{screen}");
            }
        }
    }

    #[test]
    fn progress_never_covers_the_drives() {
        let mut app = App::new(Options { demo: true, dry_run: false, drive: None });
        let mut ui = Ui::default();
        settle(&mut app, Duration::from_millis(400));
        assert_eq!(app.scan.phase, Phase::Scanning);
        app.drives = ('C'..='J').map(|letter| Drive::new(letter, "", "NTFS", DriveKind::Data)).collect();
        app.layout.as_mut().unwrap().look_only = Some("read-only drive".into());
        let screen = render(&mut app, &mut ui, 80, 22);
        let top = screen.lines().nth(1).unwrap();
        assert!(top.contains("J:") && top.contains("demo disk"), "{top}");
        // Everything before the markers' end is plain ASCII: bytes are columns.
        let end = top.find("look only").unwrap_or_else(|| panic!("{top}")) + "look only".len();
        let status = &top[end..];
        assert!(status.starts_with("  ") && status.trim_start().starts_with("measur"), "{top}");
    }

    /// The detail pane's rows as one line of words, for text that wraps.
    fn detail_words(screen: &str, w: u16) -> String {
        squash(&detail(screen, w).join(" "))
    }

    /// Highlights the listed item with this name.
    fn highlight(app: &mut App, wanted: &str) -> Item {
        let row = app.entries().iter().position(|i| name(&i.path) == wanted).unwrap_or_else(|| panic!("no {wanted}"));
        app.row = row;
        app.entries()[row].clone()
    }

    #[test]
    fn installed_apps_say_why_once() {
        use spacehound_core::apps::{InstalledApp, InstalledApps, installed_refusal};
        use std::sync::Arc;
        let (mut app, mut ui) = demo();
        // The demo's files, but a real run: CapCut is installed in AppData.
        app.opts.demo = false;
        let local = Path::new(r"C:\Users\you\AppData\Local");
        let installed =
            Arc::new(InstalledApps::new(vec![InstalledApp { name: "CapCut".into(), folder: local.join(r"CapCut\Apps"), uninstall: None }]));
        app.apps = installed.clone();
        let without_apps = app.layout.clone();
        app.layout = app.layout.take().map(|l| l.with_apps(installed));
        let apps = &mut app.scan.items[CategoryId::Apps.index()];
        apps.push(Item { path: local.join("CapCut"), size: 6_500_000_000, dir: true });
        apps.sort_by_key(|i| std::cmp::Reverse(i.size));
        app.select(CategoryId::Apps, Pane::List);
        highlight(&mut app, "CapCut");
        // Its row is tagged as an app, not as Windows'.
        let row = |screen: &str| screen.lines().find(|l| l.contains("CapCut\\")).unwrap_or_default().to_string();

        let refusal = format!("can't remove: {}", installed_refusal().to_lowercase());
        for (w, h) in [(118, 34), (80, 24)] {
            let screen = render(&mut app, &mut ui, w, h);
            assert!(detail_words(&screen, w).contains(&refusal), "{w}x{h}:\n{screen}");
            assert_eq!(screen.matches("installed app").count(), 1, "{w}x{h}:\n{screen}");
            assert!(!screen.contains("move to recycle bin"), "{w}x{h}:\n{screen}");
            assert!(row(&screen).contains(" app ") && !row(&screen).contains("system"), "{w}x{h}:\n{screen}");
        }

        // Refused for another reason, or not at all: the words under it say
        // what it is, once, the way the desktop's card does.
        app.layout = without_apps;
        for (w, h) in [(118, 34), (80, 24)] {
            let screen = render(&mut app, &mut ui, w, h);
            let words = detail_words(&screen, w);
            assert!(words.contains("installed app · uninstall it in settings › apps or with its own uninstaller"), "{w}x{h}:\n{screen}");
            assert_eq!(screen.matches("installed app").count(), 1, "{w}x{h}:\n{screen}");
            assert!(row(&screen).contains(" app "), "{w}x{h}:\n{screen}");
        }
    }

    #[test]
    fn program_folders_on_the_demo_pc_say_why_once() {
        let (mut app, mut ui) = demo();
        app.select(CategoryId::Apps, Pane::List);
        highlight(&mut app, "Steam");
        for (w, h) in [(118, 34), (80, 24)] {
            let screen = render(&mut app, &mut ui, w, h);
            assert!(detail_words(&screen, w).contains("can't remove: installed program · uninstall it in settings › apps."), "{screen}");
            assert_eq!(screen.matches("installed program").count(), 1, "{w}x{h}:\n{screen}");
            assert!(!screen.contains("move to recycle bin"), "{w}x{h}:\n{screen}");
        }
        // The demo still offers what is yours.
        app.select(CategoryId::Documents, Pane::List);
        assert!(render(&mut app, &mut ui, 118, 34).contains("del move to recycle bin"));
    }

    #[test]
    fn dates_say_what_they_are() {
        use spacehound_core::classify::{Usage, UsageKind};
        const DAY: i64 = 86_400_000;
        let (mut app, mut ui) = demo();
        app.select(CategoryId::Documents, Pane::List);
        let thesis = highlight(&mut app, "thesis");
        let row = |screen: &str| screen.lines().find(|l| l.contains("thesis\\")).unwrap_or_default().to_string();

        // A program inside was started three days ago: the label says so.
        app.usage.insert(thesis.path.clone(), Usage { at: now_ms() - 3 * DAY, kind: UsageKind::AppOpened });
        for (w, h) in [(118, 34), (80, 24)] {
            let screen = render(&mut app, &mut ui, w, h);
            assert!(screen.contains("yours · app opened 3 days ago"), "{w}x{h}:\n{screen}");
            assert!(row(&screen).ends_with("3d"), "{w}x{h}:\n{screen}");
        }

        // Only the folder's own date, from 2 years ago: no date, and not unused.
        app.usage.insert(thesis.path.clone(), Usage { at: now_ms() - 800 * DAY, kind: UsageKind::FolderOnly });
        for (w, h) in [(118, 34), (80, 24)] {
            let screen = render(&mut app, &mut ui, w, h);
            assert!(!row(&screen).ends_with("2y"), "{w}x{h}:\n{screen}");
            assert!(!screen.contains("unused ·") && !screen.contains("not touched"), "{w}x{h}:\n{screen}");
        }

        // The newest change inside was 2 years ago: that is telling.
        app.usage.insert(thesis.path, Usage { at: now_ms() - 800 * DAY, kind: UsageKind::Changed });
        let screen = render(&mut app, &mut ui, 118, 34);
        assert!(row(&screen).ends_with("2y"), "{screen}");
        assert!(screen.contains("probably unused · not touched in 2 years"), "{screen}");
    }

    /// The footer: the line above the last.
    fn footer(screen: &str, h: u16) -> String {
        screen.lines().nth(h as usize - 2).unwrap_or_default().to_string()
    }

    #[test]
    fn system_data_lists_its_parts_and_how_to_shrink_them() {
        let (mut app, mut ui) = demo();
        app.select(CategoryId::System, Pane::List);
        assert_eq!(app.pane, Pane::List, "the parts can be moved through");
        let parts = app.system_parts();
        let names: Vec<&str> = parts.iter().map(|p| p.name).collect();
        assert_eq!(names[..3], ["Not measured", "Previous Windows", "Hibernation file"]);
        assert_eq!(parts.last().unwrap().size, None);

        for (w, h) in [(118, 34), (80, 24)] {
            app.row = 0;
            app.scroll = 0;
            let screen = render(&mut app, &mut ui, w, h);
            println!("{screen}");
            let words = detail_words(&screen, w);
            assert!(words.contains("8 parts · and how to shrink each"), "{w}x{h}:\n{screen}");
            // Each part, with its size and the one-line way to shrink it.
            let row = screen.lines().find(|l| l.contains("Previous Windows")).unwrap_or_else(|| panic!("{screen}"));
            assert!(row.trim_end().ends_with("18.4 GB"), "{row}");
            assert!(w < 118 || words.contains("└ Storage Sense or Disk Cleanup › Previous Windows"), "{w}x{h}:\n{screen}");
            assert!(!footer(&screen, h).contains("del") && !footer(&screen, h).contains("m mark"), "{w}x{h}:\n{screen}");

            // The highlighted part says what it is, and how to shrink it, in full.
            app.row = 2;
            let screen = render(&mut app, &mut ui, w, h);
            let words = detail_words(&screen, w);
            // Short of room, how to shrink it comes first.
            assert!(
                words.contains(if w < 118 { "A copy of memory" } else { "A copy of memory, so the PC can hibernate and start fast." }),
                "{w}x{h}:\n{screen}"
            );
            assert!(
                words.contains("to shrink: If you never hibernate, turn it off with powercfg /h off in an administrator terminal."),
                "{w}x{h}:\n{screen}"
            );
            assert!(w < 118 || words.contains("o show in explorer"), "{w}x{h}:\n{screen}");

            // Sizes only administrators can read say so; the list scrolls to them.
            press(&mut app, KeyCode::End);
            let screen = render(&mut app, &mut ui, w, h);
            let row = screen.lines().find(|l| l.contains("Component store")).unwrap_or_else(|| panic!("{screen}"));
            assert!(row.trim_end().ends_with("unknown") && row.contains('›'), "{row}");
        }

        // Windows.old opens like a folder, and back lands on it again.
        app.row = 1;
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.stack.len(), 1);
        assert!(render(&mut app, &mut ui, 118, 34).contains("System data \\ Windows.old"));
        press(&mut app, KeyCode::Left);
        assert_eq!((app.stack.len(), app.row), (0, 1));
        // Nothing to remove here.
        press(&mut app, KeyCode::Delete);
        assert_eq!(app.note.as_deref(), Some("Windows manages System data · the label says how to shrink it."));
    }

    #[test]
    fn system_data_opens_the_windows_tool_that_shrinks_a_part() {
        let (mut app, mut ui) = demo();
        app.select(CategoryId::System, Pane::List);
        let at = |app: &App, name: &str| app.system_parts().iter().position(|p| p.name == name).unwrap();
        // Previous Windows: Storage Sense or Disk Cleanup, as the desktop's card offers.
        app.row = at(&app, "Previous Windows");
        assert_eq!(app.tools(), [Tool::StorageSense, Tool::DiskCleanup]);
        let screen = render(&mut app, &mut ui, 118, 34);
        let words = detail_words(&screen, 118);
        assert!(words.contains("s open storage sense") && words.contains("n open disk cleanup"), "{screen}");
        assert!(footer(&screen, 34).contains("s storage sense"), "{screen}");
        press(&mut app, KeyCode::Char('s'));
        assert_eq!(app.note.as_deref(), Some("Demo: would open Storage Sense."));
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.note.as_deref(), Some("Demo: would open Disk Cleanup."));
        // The component store: Disk Cleanup only.
        app.row = at(&app, "Component store");
        assert_eq!(app.tools(), [Tool::DiskCleanup]);
        app.note = None;
        press(&mut app, KeyCode::Char('s'));
        assert_eq!(app.note, None, "Storage Sense does not shrink it");
        // A part no tool shrinks, and any other list: the keys do nothing.
        app.row = at(&app, "Hibernation file");
        assert!(app.tools().is_empty());
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.note, None);
        app.select(CategoryId::Apps, Pane::List);
        assert!(app.tools().is_empty());
    }

    #[test]
    fn developer_lists_quick_wins_first() {
        let (mut app, mut ui) = demo();
        app.select(CategoryId::Developer, Pane::List);
        for (w, h) in [(118, 34), (80, 24)] {
            app.row = 0;
            app.scroll = 0;
            let screen = render(&mut app, &mut ui, w, h);
            println!("{screen}");
            let rows = detail(&screen, w);
            let header = rows.iter().find(|l| l.contains("quick wins")).unwrap_or_else(|| panic!("{screen}"));
            assert!(header.contains("quick wins · 17.8 GB in 5 project folders that rebuild") || w < 118, "{header}");
            // Biggest first, where each one is, and why it is safe.
            let first = screen.lines().find(|l| l.contains("› ")).unwrap_or_else(|| panic!("{screen}"));
            assert!(first.contains("node_modules\\") && first.contains("7.6 GB"), "{first}");
            assert!(w < 118 || first.contains("~\\Documents"), "{first}");
            assert!(detail_words(&screen, w).contains("rebuilds with npm install"), "{w}x{h}:\n{screen}");
        }

        // Then the virtual disks, which cannot be removed, then the other items.
        let screen = render(&mut app, &mut ui, 118, 40);
        let words = detail_words(&screen, 118);
        let at = |text: &str| words.find(text).unwrap_or_else(|| panic!("no {text}:\n{screen}"));
        assert!(at("quick wins") < at("wsl and docker disks"));
        assert!(at("wsl and docker disks") < at("Docker Desktop docker_dat"));
        assert!(at("Docker Desktop") < at("system 24.6 GB"));
        assert!(at("system 24.6 GB") < at("└ shrink: see README · it never shrinks on its own"));
        assert!(at("shrink: see README") < at("7 items"), "{screen}");
        // Moving down goes from the quick wins straight to the items, past the disks.
        for _ in 0..5 {
            press(&mut app, KeyCode::Down);
        }
        assert_eq!(name(&app.entries()[app.row].path), "Docker");
        for (w, h) in [(118, 34), (80, 24)] {
            let screen = render(&mut app, &mut ui, w, h);
            let row = screen.lines().find(|l| l.contains("› ")).unwrap_or_else(|| panic!("{screen}"));
            assert!(row.contains("Docker\\"), "{w}x{h}:\n{screen}");
        }
    }

    #[test]
    fn caches_go_by_their_names() {
        let (mut app, mut ui) = demo();
        app.select(CategoryId::Caches, Pane::List);
        for (w, h) in [(118, 34), (80, 24)] {
            app.row = 0;
            let screen = render(&mut app, &mut ui, w, h);
            let first = screen.lines().find(|l| l.contains("› ")).unwrap_or_else(|| panic!("{screen}"));
            assert!(first.contains("CapCut cache\\"), "{first}");
            assert!(!screen.contains("Cache\\  "), "a bare folder name:\n{screen}");
            assert!(detail_words(&screen, w).contains("del delete"), "{w}x{h}:\n{screen}");
        }
        // The breadcrumb too.
        press(&mut app, KeyCode::Enter);
        assert!(render(&mut app, &mut ui, 118, 34).contains("Caches \\ CapCut cache"));
    }

    #[test]
    fn marked_items_go_together() {
        let (mut app, mut ui) = demo();
        let bin_before = app.scan.size(CategoryId::Trash);
        app.select(CategoryId::Documents, Pane::List);
        let iso = highlight(&mut app, "Win11_24H2_English_x64.iso");
        press(&mut app, KeyCode::Char('m'));
        assert!(app.is_marked(&iso.path));
        highlight(&mut app, "Archive.zip");
        press(&mut app, KeyCode::Char('m'));
        app.select(CategoryId::Caches, Pane::List);
        press(&mut app, KeyCode::Char('m'));
        assert_eq!(app.marked_total(), (3, 6_100_000_000 + 3_200_000_000 + 3_600_000_000));

        for (w, h) in [(118, 34), (80, 24)] {
            let screen = render(&mut app, &mut ui, w, h);
            println!("{screen}");
            assert!(footer(&screen, h).starts_with("  3 marked · 12.9 GB · x remove marked"), "{w}x{h}:\n{screen}");
            let row = screen.lines().find(|l| l.contains("CapCut cache")).unwrap_or_else(|| panic!("{screen}"));
            assert!(row.contains("› ■ CapCut cache\\"), "{row}");
            // Narrow, the actions under it are cut before "m unmark"; ? lists the key.
            assert!(w < 118 || detail_words(&screen, w).contains("m unmark"), "{w}x{h}:\n{screen}");
        }

        // One press asks, saying how many go where; the marker survives narrow windows.
        press(&mut app, KeyCode::Char('x'));
        assert_eq!(app.confirm, Some(Confirm::Marked));
        let screen = render(&mut app, &mut ui, 118, 34);
        assert!(
            footer(&screen, 34).contains("x again to remove 3 · 12.9 GB · 2 to the recycle bin, 1 deleted for good (demo)"),
            "{screen}"
        );
        let screen = render(&mut app, &mut ui, 80, 24);
        let line = footer(&screen, 24);
        assert!(line.contains("x again") && line.contains("1 for good") && line.contains("(demo)") && !line.contains('…'), "{line}");

        // The second press removes them, one after another.
        press(&mut app, KeyCode::Char('x'));
        settle(&mut app, Duration::from_millis(100));
        assert!(footer(&render(&mut app, &mut ui, 118, 34), 34).contains("removing "), "says how far it got");
        let start = Instant::now();
        while app.batch.is_some() && start.elapsed() < Duration::from_secs(5) {
            settle(&mut app, Duration::from_millis(50));
        }
        assert!(app.marks.is_empty());
        assert_eq!(
            app.note.as_deref(),
            Some("Demo, nothing changed. Would have removed 3 (12.9 GB): 2 to the recycle bin, 1 deleted for good.")
        );
        assert!(
            app.scan
                .items(CategoryId::Caches)
                .iter()
                .all(|i| name(&i.path) != "Cache" || !i.path.starts_with(r"C:\Users\you\AppData\Local\CapCut"))
        );
        assert!(app.scan.items(CategoryId::Documents).iter().all(|i| i.path != iso.path));
        // The two moved are in the Recycle Bin, and the usage line says so.
        assert_eq!(app.scan.size(CategoryId::Trash), bin_before + 6_100_000_000 + 3_200_000_000);
        for (w, h) in [(118, 34), (80, 24)] {
            let screen = render(&mut app, &mut ui, w, h);
            let usage = screen.lines().nth(3).unwrap();
            assert!(usage.contains("16.4 GB in the "), "{w}x{h}: {usage}");
            assert!(!footer(&screen, h).contains("marked"), "{w}x{h}:\n{screen}");
        }
    }

    #[test]
    fn marking_refuses_what_cannot_go_and_what_is_marked_already() {
        let (mut app, mut ui) = demo();
        app.select(CategoryId::Documents, Pane::List);
        let code = highlight(&mut app, "code");
        press(&mut app, KeyCode::Char('m'));
        press(&mut app, KeyCode::Enter);
        settle(&mut app, Duration::from_millis(100));
        press(&mut app, KeyCode::Char('m'));
        assert_eq!(app.marks.len(), 1);
        assert!(app.note.as_deref().is_some_and(|n| n.ends_with("is inside code, which is marked already.")), "{:?}", app.note);
        // Marking a folder takes the marks inside it along.
        press(&mut app, KeyCode::Left);
        press(&mut app, KeyCode::Char('m'));
        assert!(app.marks.is_empty(), "m again unmarks");
        press(&mut app, KeyCode::Enter);
        settle(&mut app, Duration::from_millis(100));
        press(&mut app, KeyCode::Char('m'));
        press(&mut app, KeyCode::Left);
        press(&mut app, KeyCode::Char('m'));
        assert!(app.marks.len() == 1 && app.marks[0].item.path == code.path, "{:?}", app.marks);

        // Installed programs are not marked: they are uninstalled.
        app.select(CategoryId::Apps, Pane::List);
        highlight(&mut app, "Steam");
        press(&mut app, KeyCode::Char('m'));
        assert_eq!(app.marks.len(), 1);
        assert!(app.note.as_deref().is_some_and(|n| n.starts_with("Installed program")), "{:?}", app.note);
        let screen = render(&mut app, &mut ui, 118, 34);
        assert!(!footer(&screen, 34).contains("m mark") && !detail_words(&screen, 118).contains("m mark"), "{screen}");

        // Marks belong to one scan of one drive.
        app.set_drive(1);
        assert!(app.marks.is_empty());
        app.set_drive(0);
        app.select(CategoryId::Documents, Pane::List);
        highlight(&mut app, "code");
        press(&mut app, KeyCode::Char('m'));
        assert_eq!(app.marks.len(), 1);
        app.rescan();
        assert!(app.marks.is_empty());
    }

    #[test]
    fn installed_programs_open_their_uninstaller_after_a_second_press() {
        let (mut app, mut ui) = demo();
        app.select(CategoryId::Apps, Pane::List);
        highlight(&mut app, "Steam");
        for (w, h) in [(118, 34), (80, 24)] {
            let screen = render(&mut app, &mut ui, w, h);
            assert!(detail_words(&screen, w).contains("u uninstall"), "{w}x{h}:\n{screen}");
            assert!(footer(&screen, h).contains("u uninstall") || w < 118, "{w}x{h}:\n{screen}");
        }
        press(&mut app, KeyCode::Char('u'));
        assert_eq!(app.confirm, Some(Confirm::Uninstall(app.entries()[app.row].path.clone())));
        for (w, h) in [(118, 34), (80, 24)] {
            let screen = render(&mut app, &mut ui, w, h);
            assert!(screen.contains("u again to open Settings › Apps (demo)"), "{w}x{h}:\n{screen}");
        }
        press(&mut app, KeyCode::Char('u'));
        assert_eq!(app.note.as_deref(), Some("Demo: would open Settings › Apps."));
        assert!(app.confirm.is_none());

        // Your own files have no uninstaller.
        app.select(CategoryId::Documents, Pane::List);
        assert!(!render(&mut app, &mut ui, 118, 34).contains("u uninstall"));
        press(&mut app, KeyCode::Char('u'));
        assert!(app.confirm.is_none());
    }

    #[test]
    fn unreadable_folders_offer_to_start_as_administrator() {
        let (mut app, mut ui) = demo();
        app.elevated = false;
        app.scan.blocked = vec![PathBuf::from(r"C:\Users\guest"), PathBuf::from(r"C:\Windows\CSC")];
        for (w, h) in [(118, 34), (80, 24)] {
            let screen = render(&mut app, &mut ui, w, h);
            let top = screen.lines().nth(1).unwrap();
            assert!(top.contains("a to run as administrator"), "{w}x{h}: {top}");
            assert!(footer(&screen, h).contains("a admin") || w < 118, "{w}x{h}:\n{screen}");
        }
        press(&mut app, KeyCode::Char('a'));
        let top = render(&mut app, &mut ui, 118, 34).lines().nth(1).unwrap().to_string();
        assert!(top.contains("a again to start as administrator (demo)"), "{top}");
        press(&mut app, KeyCode::Char('a'));
        assert_eq!(app.note.as_deref(), Some("Demo: would start again as administrator."));
        assert!(!app.quit);

        // Already administrator: nothing to offer.
        app.elevated = true;
        let top = render(&mut app, &mut ui, 118, 34).lines().nth(1).unwrap().to_string();
        assert!(top.contains("2 folders unreadable · run as administrator to include them"), "{top}");
        press(&mut app, KeyCode::Char('a'));
        assert!(app.confirm.is_none());
    }

    #[test]
    fn help_shows_the_new_keys() {
        let keys: Vec<&str> = keys().iter().flat_map(|(_, keys)| keys.iter().map(|(key, _)| *key)).collect();
        for key in ["m", "x", "u", "a", "/", "s", "t"] {
            assert!(keys.contains(&key), "{key}");
        }
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    fn names(app: &App) -> Vec<String> {
        app.entries().iter().map(|i| app.display_name(&i.path)).collect()
    }

    /// The line above the list.
    fn header(screen: &str, w: u16) -> String {
        detail(screen, w).into_iter().find(|l| l.contains(" items") || l.contains(" item ")).unwrap_or_default()
    }

    #[test]
    fn slash_searches_the_list_by_name() {
        let (mut app, mut ui) = demo();
        app.select(CategoryId::Documents, Pane::Sidebar);
        let total = app.entries().len();
        press(&mut app, KeyCode::Char('/'));
        assert!(app.searching && app.pane == Pane::List);
        // Every letter goes into the search, q and ? included: none quits or opens the keys.
        type_text(&mut app, "q?");
        assert_eq!(app.search, "q?");
        assert!(!app.quit && !app.help);
        press(&mut app, KeyCode::Backspace);
        press(&mut app, KeyCode::Backspace);
        type_text(&mut app, "ZIP");
        assert_eq!(names(&app), ["Archive.zip"], "any case");
        for (w, h) in [(118, 34), (80, 24)] {
            let screen = render(&mut app, &mut ui, w, h);
            assert!(header(&screen, w).contains(&format!("/ ZIP_ · 1 of {total} items")), "{w}x{h}:\n{screen}");
            assert!(footer(&screen, h).contains("enter keep this search") && !footer(&screen, h).contains("q quit"), "{w}x{h}:\n{screen}");
        }

        // Enter keeps it and gives the keys back; Esc empties it.
        press(&mut app, KeyCode::Enter);
        assert!(!app.searching && app.search == "ZIP");
        let screen = render(&mut app, &mut ui, 118, 34);
        assert!(header(&screen, 118).contains(&format!("/ ZIP · 1 of {total} items · by size")), "{screen}");
        assert!(footer(&screen, 34).contains("q quit"), "{screen}");
        press(&mut app, KeyCode::Esc);
        assert!(app.search.is_empty() && app.pane == Pane::List, "esc clears before it goes back");
        assert_eq!(app.entries().len(), total);

        // Nothing matches: the list says so, and how to get it back.
        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "zzz");
        let screen = render(&mut app, &mut ui, 118, 34);
        assert!(screen.contains("no name here contains zzz · esc clears the search"), "{screen}");
        press(&mut app, KeyCode::Esc);
        assert!(!app.searching && app.search.is_empty());

        // A search is for the list it was typed in: opening a folder forgets it.
        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "code");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.stack.len(), 1);
        assert!(app.search.is_empty() && !app.searching);
    }

    #[test]
    fn s_sorts_the_list_and_t_shows_one_type() {
        let (mut app, mut ui) = demo();
        app.select(CategoryId::Documents, Pane::List);
        settle(&mut app, Duration::from_millis(300));
        let by_size = names(&app);
        assert!(header(&render(&mut app, &mut ui, 118, 34), 118).contains(" items · by size"));

        // By last used: untouched longest first, undated last.
        press(&mut app, KeyCode::Char('s'));
        assert_eq!(app.sort, crate::app::Sort::LastUsed);
        let dates: Vec<i64> =
            app.entries().iter().map(|i| app.usage.get(&i.path).filter(|u| u.kind.telling()).map_or(i64::MAX, |u| u.at)).collect();
        assert!(dates.windows(2).all(|d| d[0] <= d[1]) && dates[0] < i64::MAX, "{dates:?}");
        assert!(header(&render(&mut app, &mut ui, 118, 34), 118).contains(" items · by last used"));

        // By name, A to Z, still on the item that was highlighted.
        app.row = 2;
        let highlighted = names(&app)[2].clone();
        press(&mut app, KeyCode::Char('s'));
        assert_eq!(app.sort, crate::app::Sort::Name);
        let mut sorted = by_size.clone();
        sorted.sort_by_key(|n| n.to_lowercase());
        assert_eq!(names(&app), sorted);
        assert_eq!(names(&app)[app.row], highlighted);
        assert!(header(&render(&mut app, &mut ui, 118, 34), 118).contains(" items · by name"));
        press(&mut app, KeyCode::Char('s'));
        assert_eq!(names(&app), by_size, "and back to biggest first");

        // One type at a time, said in the header.
        press(&mut app, KeyCode::Char('t'));
        assert!(app.entries().is_empty(), "no videos in Documents: {:?}", names(&app));
        let screen = render(&mut app, &mut ui, 118, 34);
        assert!(screen.contains("no videos here · t to show other types"), "{screen}");
        press(&mut app, KeyCode::Char('t'));
        assert_eq!(names(&app), ["Archive.zip"]);
        assert!(header(&render(&mut app, &mut ui, 118, 34), 118).contains("1 item · archives · by size"));
        press(&mut app, KeyCode::Char('t'));
        assert_eq!(names(&app), ["VSCodeUserSetup-x64-1.96.0.exe"]);
        press(&mut app, KeyCode::Char('t'));
        assert_eq!(names(&app), ["Win11_24H2_English_x64.iso"]);
        press(&mut app, KeyCode::Char('t'));
        assert!(!app.entries().is_empty() && app.entries().iter().all(|i| i.dir));
        press(&mut app, KeyCode::Char('t'));
        assert_eq!(names(&app), by_size);

        // System data's parts keep their order: there s opens Storage Sense.
        app.select(CategoryId::System, Pane::List);
        press(&mut app, KeyCode::Char('t'));
        assert_eq!(app.item_type, ItemType::All);
        assert!(!footer(&render(&mut app, &mut ui, 130, 34), 34).contains("s sort"));
    }

    #[test]
    fn developer_keeps_its_quick_wins_first_in_any_order() {
        let (mut app, _) = demo();
        app.select(CategoryId::Developer, Pane::List);
        let wins = app.wins.len();
        assert!(wins > 1);
        for _ in 0..2 {
            press(&mut app, KeyCode::Char('s'));
            let entries = app.entries();
            assert!(entries[..wins].iter().all(|i| app.is_win(&i.path)), "{:?}", app.sort);
            assert!(entries[wins..].iter().all(|i| !app.is_win(&i.path)), "{:?}", app.sort);
        }
    }

    #[test]
    fn saved_results_show_at_once_and_nothing_goes_until_they_are_fresh() {
        use crate::app::refreshing;
        use spacehound_core::browse::Culprit;
        use spacehound_core::saved::SavedScan;
        const HOUR: i64 = 3_600_000;
        let (done, _) = demo();
        let mut last_time = done.scan.clone();
        // Last time, Documents held 1 GB more.
        last_time.sizes[CategoryId::Documents.index()] += 1_000_000_000;
        let mut saved = SavedScan::new(&last_time, 'C', now_ms() - 2 * HOUR - 60_000);
        let code = done.scan.items(CategoryId::Documents).iter().find(|i| name(&i.path) == "code").cloned().unwrap();
        let culprit = Culprit { chain: vec![Item { path: code.path.join("shop"), size: code.size / 2, dir: true }], top: vec![] };
        saved.culprits.push((code.path.clone(), culprit.clone()));

        // A start: the fresh scan has only begun, the saved one is drawn at once.
        let mut app = App::new(Options { demo: true, dry_run: false, drive: None });
        let mut ui = Ui::default();
        app.show_saved(saved.clone());
        settle(&mut app, Duration::from_millis(200));
        assert!(app.saved.is_some(), "the demo scan takes longer than this");
        assert_eq!(app.scan.sizes, last_time.sizes, "the saved sizes stay until the fresh ones are complete");
        assert!(matches!(app.culprits.get(&code.path), Some(CulpritState::Done(c)) if *c == culprit));
        for (w, h) in [(130, 36), (80, 24)] {
            let screen = render(&mut app, &mut ui, w, h);
            let top = screen.lines().nth(1).unwrap();
            assert!(top.contains("results from 2 hours ago · refreshing"), "{w}x{h}: {top}");
            assert!(w < 130 || screen.contains("15.8 GB safe to clear") && screen.contains("clear once refreshed"), "{w}x{h}:\n{screen}");
        }

        // Nothing is removed, marked or cleared by sizes that may be old.
        app.select(CategoryId::Documents, Pane::List);
        let row = app.entries().iter().position(|i| i.path == code.path).unwrap();
        app.row = row;
        press(&mut app, KeyCode::Delete);
        assert_eq!((app.confirm.clone(), app.note.as_deref()), (None, Some(refreshing())));
        press(&mut app, KeyCode::Char('m'));
        assert!(app.marks.is_empty());
        let screen = render(&mut app, &mut ui, 118, 34);
        assert!(
            detail_words(&screen, 118).contains("can't remove: still refreshing · these results are from an earlier scan."),
            "{screen}"
        );
        assert!(!screen.contains("del move to recycle bin"), "{screen}");
        app.select(CategoryId::Caches, Pane::Sidebar);
        app.note = None;
        press(&mut app, KeyCode::Char('c'));
        assert_eq!((app.confirm.clone(), app.note.as_deref()), (None, Some(refreshing())));

        // The fresh scan is in: its sizes, and removing works again.
        let start = Instant::now();
        while app.saved.is_some() && start.elapsed() < Duration::from_secs(10) {
            settle(&mut app, Duration::from_millis(50));
        }
        assert!(app.saved.is_none() && app.settled());
        assert_eq!(app.scan.sizes, done.scan.sizes);
        assert!(!render(&mut app, &mut ui, 118, 34).contains("refreshing"));
        app.select(CategoryId::Documents, Pane::List);
        highlight(&mut app, "thesis");
        press(&mut app, KeyCode::Delete);
        assert!(matches!(app.confirm, Some(Confirm::Item(_))));
    }

    /// The colours of the view as drawn.
    fn render_buffer(app: &mut App, ui: &mut Ui, w: u16, h: u16) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        for _ in 0..60 {
            ui.meter.step(app);
        }
        terminal.draw(|f| draw(f, app, ui)).unwrap();
        terminal.backend().buffer().clone()
    }

    fn luma(color: Color) -> f64 {
        let Color::Rgb(r, g, b) = color else { panic!("{color:?}") };
        0.2126 * r as f64 + 0.7152 * g as f64 + 0.0722 * b as f64
    }

    #[test]
    fn a_light_background_turns_the_colors_around() {
        assert_eq!(for_light(BG), Color::Rgb(255, 255, 255));
        assert_eq!(for_light(Color::Reset), Color::Reset);
        // Text stays in the same order of strength, now dark on white.
        let text = [FG, BRIGHT, MUTED, FAINT].map(|c| luma(for_light(c)));
        assert!(text.windows(2).all(|t| t[0] < t[1]) && text[0] < 30.0 && text[3] < 200.0, "{text:?}");
        // Colours keep their hue, darker: green stays green.
        let Color::Rgb(r, g, b) = for_light(GREEN) else { unreachable!() };
        assert!(g > r && g > b && luma(Color::Rgb(r, g, b)) < luma(GREEN), "{r} {g} {b}");
        // A dimmed shade is paler than the full colour, as it is darker on black.
        assert!(luma(for_light(meter::shade((59, 130, 246), 0.3))) > luma(for_light(Color::Rgb(59, 130, 246))));

        let (mut app, mut ui) = demo();
        let dark = render_buffer(&mut app, &mut ui, 118, 34);
        ui.light = true;
        let light = render_buffer(&mut app, &mut ui, 118, 34);
        assert_eq!(dark[(0, 0)].bg, BG);
        assert_eq!(light[(0, 0)].bg, Color::Rgb(255, 255, 255));
        // "spacehound", top left: dark on white, the same words.
        assert_eq!(light[(2, 1)].symbol(), "s");
        assert!(luma(light[(2, 1)].fg) < 30.0, "{:?}", light[(2, 1)].fg);
        for (a, b) in dark.content.iter().zip(&light.content) {
            assert_eq!(a.symbol(), b.symbol());
        }
        // The meter's white glints are left out rather than turned into dark specks.
        let dots: Vec<(u16, u16)> =
            (0..118).flat_map(|x| (5..8).map(move |y| (x, y))).filter(|at| light[*at].symbol() == console::dot()).collect();
        assert!(dots.len() > 100 && dots.iter().all(|at| dark[*at].symbol() == console::dot()));
        assert!(dots.iter().any(|at| dark[*at].fg == Color::Rgb(235, 235, 235)), "the dark meter has glints");
        let darkest = dots.iter().map(|at| luma(light[*at].fg)).fold(f64::MAX, f64::min);
        assert!(darkest > 25.0, "{darkest}");
    }

    #[test]
    fn q_quits_when_the_window_is_too_small_for_the_keys() {
        let (mut app, mut ui) = demo();
        press(&mut app, KeyCode::Char('?'));
        assert!(app.help);
        assert!(render(&mut app, &mut ui, 60, 15).contains("make this window bigger"));
        assert!(!app.help);
        press(&mut app, KeyCode::Char('q'));
        assert!(app.quit);
    }
}
