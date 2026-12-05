//! Text and JSON output, for scripts and terminals without a full screen.
//! Never deletes anything.

use std::io::{IsTerminal, Write};

use serde_json::json;

use spacehound_core::categories::{CATEGORIES, Tier};
use spacehound_core::demo;
use spacehound_core::drives::{self, Drive, Space};
use spacehound_core::format::{capacity, gb, size, tilde};
use spacehound_core::layout::{self, Layout};
use spacehound_core::recycle;
use spacehound_core::scan::{self, Phase, ScanSnapshot};

use crate::app::Options;

pub fn run(opts: &Options, json: bool, list_drives: bool) -> Result<(), String> {
    let drives = if opts.demo { demo::demo_drives() } else { drives::list_drives() };
    if drives.is_empty() {
        return Err("no drives found".into());
    }
    let space = |d: &Drive| if opts.demo { demo::demo_space(d) } else { drives::disk_space(d) };

    let mut out = std::io::stdout().lock();
    if list_drives {
        let spaces: Vec<Space> = drives.iter().map(space).collect();
        let text = if json { drives_json(&drives, &spaces) } else { drives_text(&drives, &spaces) };
        return out.write_all(text.as_bytes()).map_err(|e| e.to_string());
    }

    let drive = drives::pick_drive(opts.drive.as_deref(), &drives)
        .ok_or_else(|| format!("no drive matches {}; spacehound --drives lists them", opts.drive.as_deref().unwrap_or("")))?;
    let layout = if opts.demo { demo::demo_layout(drive) } else { layout::layout_for(drive) };
    let handle = if opts.demo { demo::start_demo_scan(&layout) } else { scan::start_scan(&layout) };

    // A live progress line on stderr while measuring, when someone is watching.
    let live = std::io::stderr().is_terminal();
    let mut err = std::io::stderr();
    let scan = loop {
        std::thread::sleep(std::time::Duration::from_millis(80));
        let snap = handle.snapshot();
        if snap.phase == Phase::Done {
            break snap;
        }
        if live {
            let line = format!("{} measured  {}", gb(snap.measured), tilde(std::path::Path::new(&snap.current), &layout.home));
            let _ = write!(err, "\r\x1b[2K{}", line.chars().take(118).collect::<String>());
            let _ = err.flush();
        }
    };
    if live {
        let _ = write!(err, "\r\x1b[2K");
    }
    let text = if json { to_json(&scan, &layout) } else { to_text(&scan, &layout, drives.len()) };
    out.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

fn drives_text(drives: &[Drive], spaces: &[Space]) -> String {
    let label_width = drives.iter().map(|d| d.label.chars().count()).max().unwrap_or(0);
    let mut lines: Vec<String> = drives
        .iter()
        .zip(spaces)
        .enumerate()
        .map(|(i, (d, s))| {
            let usage = if s.total > 0 { format!("{:>9} of {:<8}", gb(s.used), capacity(s.total)) } else { " ".repeat(21) };
            let kind = match d.kind {
                drives::DriveKind::System => "system drive",
                drives::DriveKind::Data => "",
                drives::DriveKind::Removable => "removable",
            };
            let ro = if d.read_only { "  read-only" } else { "" };
            format!("{:>2}  {}  {:<lw$}  {}  {:<6}  {}{}", i + 1, d.name, d.label, usage, d.fstype, kind, ro, lw = label_width)
                .trim_end()
                .to_string()
        })
        .collect();
    if drives.len() > 1 {
        lines.push(String::new());
        lines.push("Scan one with spacehound --drive <number, letter or label>.".into());
    }
    lines.join("\n") + "\n"
}

fn drives_json(drives: &[Drive], spaces: &[Space]) -> String {
    let list: Vec<_> = drives
        .iter()
        .zip(spaces)
        .map(|(d, s)| {
            json!({
                "name": d.name, "root": d.root, "label": d.label, "fstype": d.fstype, "kind": d.kind,
                "readOnly": d.read_only, "total": s.total, "used": s.used, "available": s.available,
            })
        })
        .collect();
    serde_json::to_string_pretty(&json!({ "drives": list })).unwrap_or_default() + "\n"
}

pub fn to_json(scan: &ScanSnapshot, layout: &Layout) -> String {
    let d = &layout.drive;
    let categories: Vec<_> = CATEGORIES
        .iter()
        .map(|c| {
            json!({
                "id": c.id, "name": c.name, "tier": c.tier, "bytes": scan.size(c.id),
                "largest": scan.items(c.id).iter().take(5).collect::<Vec<_>>(),
            })
        })
        .collect();
    let value = json!({
        "drive": { "name": d.name, "root": d.root, "label": d.label, "fstype": d.fstype, "kind": d.kind, "lookOnly": layout.look_only },
        "total": scan.space.total,
        "used": scan.space.used,
        "available": scan.space.available,
        "measured": scan.measured,
        "categories": categories,
        "blocked": scan.blocked,
    });
    serde_json::to_string_pretty(&value).unwrap_or_default() + "\n"
}

pub fn to_text(scan: &ScanSnapshot, layout: &Layout, drive_count: usize) -> String {
    let d = &layout.drive;
    let mut lines = Vec::new();
    lines.push(format!("{} {}", d.name, d.detail()).trim().to_string());
    lines.push(format!("{} of {} used, {} available", gb(scan.space.used), capacity(scan.space.total), gb(scan.space.available)));
    if scan.space.total > 0 && scan.measured > scan.space.used {
        lines.push(format!(
            "{} measured across files and folders ({} above drive usage)",
            gb(scan.measured),
            size(scan.measured - scan.space.used)
        ));
    }
    if let Some(why) = &layout.look_only {
        lines.push(why.clone());
    }
    lines.push(String::new());

    let width = CATEGORIES.iter().map(|c| c.name.len()).max().unwrap_or(0);
    for c in &CATEGORIES {
        lines.push(format!("{:<width$}  {:>9}  {}", c.name, gb(scan.size(c.id)), c.tier.label()));
    }

    for c in CATEGORIES.iter().filter(|c| c.tier == Tier::Safe && !scan.items(c.id).is_empty()) {
        lines.push(String::new());
        lines.push(format!("{}: {}", c.name, c.blurb));
        for item in scan.items(c.id).iter().take(5) {
            let shown = if c.id == spacehound_core::CategoryId::Trash {
                recycle::display_name(&item.path)
            } else {
                tilde(&item.path, &layout.home)
            };
            lines.push(format!("  {:>8}  {}", size(item.size), shown));
        }
    }

    if !scan.blocked.is_empty() {
        lines.push(String::new());
        lines.push("Could not read (run as administrator to include these; until then they count as System data):".into());
        for path in scan.blocked.iter().take(8) {
            lines.push(format!("  {}", tilde(path, &layout.home)));
        }
        if scan.blocked.len() > 8 {
            lines.push(format!("  and {} more", scan.blocked.len() - 8));
        }
    }
    if drive_count > 1 {
        lines.push(String::new());
        lines.push(format!("{drive_count} drives · spacehound --drives lists them"));
    }
    lines.join("\n") + "\n"
}
