//! Draws the interactive view. One monospace font, hierarchy from color and
//! weight only: no borders, no panels.

mod bottom;
mod left;
mod right;
#[cfg(test)]
mod tests;
mod top;

use std::time::Duration;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use spacehound_core::apps::installed_tag;
use spacehound_core::categories::{CategoryId, Tier};
use spacehound_core::classify::{Label, Verdict, short_age};
use spacehound_core::format::{gb, size};
use spacehound_core::history::{Estimate, progress_words};
use spacehound_core::scan::Phase;
use spacehound_core::t;

use crate::app::App;
use crate::input::Cmd;
use crate::meter::{self, Meter};
use bottom::{bottom_line, help};
use left::categories;
use right::inside;
use top::{top_line, totals};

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
    if label.tag() == installed_tag() {
        (APP, t!("tag.app"))
    } else if label.tag() == t!("tag.kept") {
        (MUTED, t!("tag.kept"))
    } else {
        verdict_style(label.verdict)
    }
}

/// How wide the tag column of the list is: its longest word in the language
/// shown ("unused", "inutilisé"), and never less than six.
fn tag_width() -> u16 {
    [t!("tag.junk"), t!("tag.unused"), t!("tag.system"), t!("tag.app"), t!("tag.kept")].into_iter().map(width).max().unwrap_or(0).max(6)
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
