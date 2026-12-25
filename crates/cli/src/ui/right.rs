//! The right column: what is inside the open category or folder.

use std::path::Path;

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style};
use spacehound_core::categories::CategoryId;
use spacehound_core::classify::{Verdict, after_tag, now_ms, short_age};
use spacehound_core::format::{gb, pct, size};
use spacehound_core::growth;
use spacehound_core::paths::{name, relative};
use spacehound_core::scan::{Item, Phase};
use spacehound_core::{t, tn};

use super::left::action_label;
use super::{
    AMBER, APP, BRIGHT, FAINT, FG, GREEN, Hint, Hit, MARK, MUTED, RED, SYSTEM, Span, Ui, age_width, bold, fit, hint, label_style, put,
    put_right, put_spans, rgb, spread_text, style, tag_width, tier_color, width, wrap,
};
use crate::app::{App, Confirm, CulpritState, ItemType, MAX_ROWS, Pane, Tool};
use crate::console;
use crate::input::Cmd;
use crate::meter;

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
            let blocked =
                if !app.in_system() && app.removing.as_ref() != Some(&item.path) && !armed { app.blocked(Some(item)) } else { None };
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
            // How it changed since an earlier scan, when there is room to say it.
            let grew = if app.stack.is_empty() { growth::item_words(&app.scan, item, now_ms()) } else { None };
            if let Some(grew) = grew.filter(|_| lines.len() - start + 3 + usize::from(blocked.is_some()) < rows) {
                lines.extend(wrap(&[(grew.as_str(), style(MUTED))], width, 1).into_iter().map(Line::Text));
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

pub(super) fn inside(buf: &mut Buffer, ui: &mut Ui, app: &mut App, area: Rect) {
    if area.width < 30 {
        return;
    }
    let limit = area.right();
    let info = app.selected.info();
    let scope = app.scope_size();
    let mut y = area.y;

    // Breadcrumb, with the size of what is on screen at the right; the share
    // of the disk and the tier give way when the breadcrumb needs the room.
    let mut parts: Vec<(String, Option<usize>)> = vec![(if app.largest { t!("largest.name") } else { info.name() }.to_string(), None)];
    parts.extend(app.stack.iter().enumerate().map(|(i, level)| (app_name(app, &level.path, i), Some(i))));
    let crumb_len: u16 = parts.iter().map(|(label, _)| width(label)).sum::<u16>() + 3 * (parts.len() as u16 - 1);
    let share =
        if app.scan.space.total > 0 { t!("ui.share", pct = pct(scope, app.scan.space.total)) } else { t!("ui.share_unknown").into() };
    let tier = info.tier.label().to_lowercase();
    let mut right_parts = vec![(gb(scope), bold(FG)), (share, style(MUTED)), (tier, style(tier_color(info.tier)))];
    if app.largest {
        // These files are from every category: no one tier is theirs.
        right_parts.pop();
    }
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
        cx = put(buf, cx, y, crumb_limit, &label, if last { bold(if app.largest { FG } else { rgb(info.color) }) } else { style(MUTED) });
        if !last {
            ui.hits.push((Rect::new(start, y, cx - start, 1), Hit::Crumb(level)));
        }
    }
    y += 1;

    // What this is, and the button to clear it.
    let at_top = app.stack.is_empty();
    let can_clear = at_top && !app.largest && app.can_clear(app.selected);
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
        let lines =
            wrap(&[(if app.largest { t!("largest.about") } else { info.blurb() }, style(FAINT))], text_limit.saturating_sub(area.x), 3);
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
    } else if app.stack.is_empty() && (app.scan.phase == Phase::Scanning || (app.largest && app.saved.is_some())) {
        // Results kept by an older version know no largest files.
        t!("ui.still_measuring")
    } else if app.largest {
        t!("ui.nothing_large")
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
    let info = app.shown_in(&item.path).info();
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
        && app.shown_in(&item.path) != CategoryId::Trash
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
    if app.confirm == Some(Confirm::Unkeep(item.path.clone())) {
        let end = put(buf, x, y, limit, t!("ui.p_again"), bold(AMBER));
        ui.hits.push((Rect::new(x, y, end - x, 1), Hit::Cmd(Cmd::Keep)));
        return;
    }
    // Armed, the second press is all that matters: it gets the whole line.
    if !app.in_system() && app.confirm == Some(Confirm::Item(item.path.clone())) {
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
    if !app.in_system() && app.blocked(Some(item)).is_none() {
        let label = if for_good { t!("hint.delete") } else { t!("hint.to_bin") };
        hints.push(Hint { key_color: RED, ..hint("del", label, Cmd::Remove) });
        let mark = if app.is_marked(&item.path) { t!("hint.unmark") } else { t!("key.mark") };
        hints.push(Hint { key_color: AMBER, ..hint("m", mark, Cmd::Mark) });
    }
    if app.is_kept(item) {
        hints.push(hint("p", t!("hint.unkeep"), Cmd::Keep));
    } else if app.can_keep(item) {
        hints.push(hint("p", t!("hint.keep"), Cmd::Keep));
    }
    let mut x = x;
    for h in &hints {
        x = h.draw(buf, ui, x, y, limit) + 3;
    }
}
