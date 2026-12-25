//! The dot-matrix disk meter: one run of lit dots per category, sized by its
//! share of the drive. Shares ease toward their targets, so the meter grows
//! during a scan and shrinks while something is cleared.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style};

use spacehound_core::categories::CategoryId;
use spacehound_core::scan::{Phase, ScanSnapshot};

use crate::app::App;
use crate::console;

pub const ROWS: u16 = 3;
const UNMEASURED: (u8, u8, u8) = (90, 90, 90);
pub const UNLIT: Color = Color::Rgb(38, 38, 38);
pub const OFF: &str = "·";

/// Stable pseudo-random number in [0, 1) for a grid position.
pub fn hash(a: u32, b: u32) -> f64 {
    let mut h = (a.wrapping_add(374_761_393)).wrapping_mul(668_265_263) ^ (b.wrapping_add(1_274_126_177)).wrapping_mul(2_246_822_519);
    h = (h ^ (h >> 13)).wrapping_mul(3_266_489_917);
    (h ^ (h >> 16)) as f64 / 4_294_967_296.0
}

pub fn shade((r, g, b): (u8, u8, u8), level: f64) -> Color {
    let f = |c: u8| (c as f64 * level).round().clamp(0.0, 255.0) as u8;
    Color::Rgb(f(r), f(g), f(b))
}

/// Each category's share of the whole drive, then the used space the scan
/// could not attribute.
pub fn targets(scan: &ScanSnapshot) -> [f64; 10] {
    let mut out = [0.0; 10];
    let total = scan.space.total.max(1) as f64;
    let measured: u64 = scan.sizes.iter().sum();
    let occupied = (scan.space.used as f64 / total).clamp(0.0, 1.0);
    // Fit the estimates into the occupied space, keeping their proportions.
    let scale = if measured > 0 { (1.0 / total).min(occupied / measured as f64) } else { 0.0 };
    for id in CategoryId::ALL {
        out[id.index()] = scan.sizes[id.index()] as f64 * scale;
    }
    out[9] = (occupied - measured as f64 * scale).max(0.0);
    out
}

#[derive(Default)]
pub struct Meter {
    shown: [f64; 10],
    frame: u32,
    /// Drawn for a light background: no white glints, which would turn
    /// into dark specks there (see `ui::for_light`).
    pub light: bool,
}

impl Meter {
    /// Moves the shares a step toward where they should be.
    pub fn step(&mut self, app: &App) {
        self.frame = self.frame.wrapping_add(1);
        let target = targets(&app.scan);
        for (shown, want) in self.shown.iter_mut().zip(target) {
            *shown += (want - *shown) * 0.22;
            if (want - *shown).abs() < 0.00005 {
                *shown = want;
            }
        }
    }

    /// True when the shares shown are where they should be: nothing to animate.
    pub fn settled(&self, app: &App) -> bool {
        self.shown == targets(&app.scan)
    }

    /// Draws the meter and returns, for each category, the columns it covers.
    pub fn draw(&self, buf: &mut Buffer, area: Rect, app: &App) -> Vec<(CategoryId, u16, u16)> {
        let scanning = app.scan.phase == Phase::Scanning;
        let focus = app.hover.or(if !scanning && app.action.is_none() && !app.largest { Some(app.selected) } else { None });
        let clearing = app.action.as_ref().map(|a| a.id);
        let width = area.width as f64;

        // Columns where each segment starts and ends.
        let mut spans: Vec<(usize, u16, u16)> = Vec::new();
        let mut cursor = 0.0;
        for (i, share) in self.shown.iter().enumerate() {
            let start = (cursor * width).round() as u16;
            cursor += share;
            let end = (cursor * width).round() as u16;
            if end > start {
                spans.push((i, start, end));
            }
        }
        let filled = spans.last().map(|s| s.2).unwrap_or(0);

        for col in 0..area.width {
            let segment = spans.iter().find(|(_, s, e)| col >= *s && col < *e).map(|(i, ..)| *i);
            for row in 0..ROWS {
                let cell = (area.x + col, area.y + row);
                let k = hash(col as u32, row as u32);
                let style = match segment {
                    None => Style::default().fg(UNLIT),
                    Some(i) => {
                        let id = CategoryId::ALL.get(i).copied();
                        let color = id.map(|c| c.info().color).unwrap_or(UNMEASURED);
                        let mut level = match (focus, id) {
                            (Some(f), Some(c)) if f == c => 1.0,
                            (Some(_), _) => 0.38,
                            (None, _) => 1.0,
                        };
                        if clearing.is_some() && id == clearing && hash(col as u32 + self.frame / 3, row as u32 * 7) > 0.6 {
                            level *= 0.35;
                        }
                        if scanning && col + 1 == filled && (self.frame / 6).is_multiple_of(2) {
                            Style::default().fg(Color::Rgb(255, 255, 255))
                        } else if k > 0.93 && level >= 1.0 && !self.light {
                            Style::default().fg(Color::Rgb(235, 235, 235))
                        } else {
                            Style::default().fg(shade(color, level * (0.55 + k * 0.45)))
                        }
                    }
                };
                let symbol = if segment.is_some() { console::dot() } else { OFF };
                buf[cell].set_symbol(symbol).set_style(style);
            }
        }

        spans.into_iter().filter_map(|(i, s, e)| CategoryId::ALL.get(i).map(|id| (*id, area.x + s, area.x + e))).collect()
    }
}

/// A small run of dots: lit ones in the given color with the odd bright one
/// (none with `light`), unlit ones for the rest. The same look as the big meter.
#[allow(clippy::too_many_arguments)]
pub fn dots(buf: &mut Buffer, at: Position, count: u16, fraction: f64, color: (u8, u8, u8), seed: u32, dim: bool, light: bool) {
    let Position { x, y } = at;
    let lit = if fraction > 0.0 { ((fraction * count as f64).round() as u16).max(1) } else { 0 };
    for i in 0..count {
        if x + i >= buf.area.right() {
            break;
        }
        let k = hash(i as u32 + seed * 31, seed);
        let (symbol, style) = if i >= lit {
            (OFF, Style::default().fg(UNLIT))
        } else if k > 0.9 && !dim && !light {
            (console::dot(), Style::default().fg(Color::Rgb(255, 255, 255)))
        } else {
            (console::dot(), Style::default().fg(shade(color, if dim { 0.4 } else { 0.55 + k * 0.45 })))
        };
        buf[(x + i, y)].set_symbol(symbol).set_style(style);
    }
}
