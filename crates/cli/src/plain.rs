//! Text and JSON output, for scripts and terminals without a full screen.
//! Never deletes anything.

use std::io::{IsTerminal, Write};
use std::path::Path;
use std::time::Instant;

use serde_json::{Value, json};

use spacehound_core::categories::{CATEGORIES, Tier};
use spacehound_core::demo;
use spacehound_core::drives::{self, Drive, Space};
use spacehound_core::format::{capacity, gb, size, tilde};
use spacehound_core::layout::{self, Layout};
use spacehound_core::recycle;
use spacehound_core::scan::{self, Item, Phase, ScanSnapshot};

use crate::app::Options;
use crate::ui::progress_text;

pub fn run(opts: &Options, json: bool, list_drives: bool) -> Result<(), String> {
    let drives = if opts.demo { demo::demo_drives() } else { drives::list_drives() };
    if drives.is_empty() {
        return Err("no drives found".into());
    }
    let space = |d: &Drive| if opts.demo { demo::demo_space(d) } else { drives::disk_space(d) };

    let mut out = std::io::stdout().lock();
    if list_drives {
        let spaces: Vec<Space> = drives.iter().map(space).collect();
        let text = if json { drives_json(&drives, &spaces)? } else { drives_text(&drives, &spaces) };
        return out.write_all(text.as_bytes()).map_err(|e| e.to_string());
    }

    let drive = drives::pick_drive(opts.drive.as_deref(), &drives)
        .ok_or_else(|| format!("no drive matches {}; spacehound --drives lists them", opts.drive.as_deref().unwrap_or("")))?;
    let layout = if opts.demo { demo::demo_layout(drive) } else { layout::layout_for(drive) };
    let handle = if opts.demo { demo::start_demo_scan(&layout) } else { scan::start_scan(&layout) };

    // A live progress line on stderr while measuring, when someone is watching.
    let live = std::io::stderr().is_terminal();
    let mut err = std::io::stderr();
    let started = Instant::now();
    let scan = loop {
        std::thread::sleep(std::time::Duration::from_millis(80));
        let snap = handle.snapshot();
        if snap.phase == Phase::Done {
            break snap;
        }
        if live {
            let elapsed = started.elapsed();
            let progress = progress_text(snap.measured, snap.space.used, elapsed, snap.estimate(elapsed).as_ref());
            let line = format!("{progress}  {}", tilde(Path::new(&snap.current), &layout.home));
            let _ = write!(err, "\r\x1b[2K{}", line.chars().take(118).collect::<String>());
            let _ = err.flush();
        }
    };
    if live {
        let _ = write!(err, "\r\x1b[2K");
    }
    let text = if json { to_json(&scan, &layout)? } else { to_text(&scan, &layout, drives.len()) };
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

/// A path as JSON text. Windows names need not be valid Unicode (a lone
/// surrogate, as some files in a Recycle Bin have), which JSON cannot hold:
/// such characters become U+FFFD rather than failing the whole output.
fn path_json(path: &Path) -> Value {
    Value::String(path.to_string_lossy().into_owned())
}

fn item_json(item: &Item) -> Value {
    json!({ "path": path_json(&item.path), "size": item.size, "dir": item.dir })
}

/// Pretty JSON and a newline, or why it could not be written.
fn pretty(value: &Value) -> Result<String, String> {
    serde_json::to_string_pretty(value).map(|text| text + "\n").map_err(|e| format!("could not write the JSON: {e}"))
}

fn drives_json(drives: &[Drive], spaces: &[Space]) -> Result<String, String> {
    let list: Vec<_> = drives
        .iter()
        .zip(spaces)
        .map(|(d, s)| {
            json!({
                "name": d.name, "root": path_json(&d.root), "label": d.label, "fstype": d.fstype, "kind": d.kind,
                "readOnly": d.read_only, "total": s.total, "used": s.used, "available": s.available,
            })
        })
        .collect();
    pretty(&json!({ "drives": list }))
}

pub fn to_json(scan: &ScanSnapshot, layout: &Layout) -> Result<String, String> {
    let d = &layout.drive;
    let categories: Vec<_> = CATEGORIES
        .iter()
        .map(|c| {
            json!({
                "id": c.id, "name": c.name, "tier": c.tier, "bytes": scan.size(c.id),
                "largest": scan.items(c.id).iter().take(5).map(item_json).collect::<Vec<_>>(),
            })
        })
        .collect();
    let value = json!({
        "drive": {
            "name": d.name, "root": path_json(&d.root), "label": d.label, "fstype": d.fstype, "kind": d.kind,
            "lookOnly": layout.look_only,
        },
        "total": scan.space.total,
        "used": scan.space.used,
        "available": scan.space.available,
        "measured": scan.measured,
        "categories": categories,
        "blocked": scan.blocked.iter().map(|p| path_json(p)).collect::<Vec<_>>(),
    });
    pretty(&value)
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
            } else if let Some(name) = layout.root_name(&item.path) {
                // "CapCut cache", then where it is: its folder alone is called Cache.
                format!("{name}  {}", tilde(&item.path, &layout.home))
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;

    use spacehound_core::CategoryId;

    /// A name Windows allows and Unicode does not: a lone surrogate, as two
    /// files in a real Recycle Bin had.
    fn odd_path(folder: &str) -> PathBuf {
        let mut wide: Vec<u16> = format!(r"{folder}\$Rbad").encode_utf16().collect();
        wide.push(0xD800);
        wide.extend(".txt".encode_utf16());
        PathBuf::from(OsString::from_wide(&wide))
    }

    #[test]
    fn output_survives_names_that_are_not_unicode() {
        let drive = demo::demo_drives().remove(0);
        let layout = demo::demo_layout(&drive);
        let bin = r"C:\$Recycle.Bin\S-1-5-21-test";
        let path = odd_path(bin);
        assert!(path.to_str().is_none());
        let shown = format!(r"{bin}\$Rbad{}.txt", '\u{FFFD}');

        let mut scan = ScanSnapshot { phase: Phase::Done, space: demo::demo_space(&drive), ..ScanSnapshot::default() };
        let trash = CategoryId::Trash.index();
        scan.items[trash].push(Item { path: path.clone(), size: 3_000_000_000, dir: false });
        scan.sizes[trash] = 3_000_000_000;
        scan.measured = 3_000_000_000;
        scan.blocked.push(path.clone());
        // What --json did before: serializing the path itself fails.
        assert!(serde_json::to_value(&scan.items[trash][0]).is_err());

        let text = to_json(&scan, &layout).expect("JSON for an odd name");
        let value: Value = serde_json::from_str(&text).unwrap();
        let categories = value["categories"].as_array().unwrap();
        let bin_json = categories.iter().find(|c| c["id"] == "trash").unwrap();
        assert_eq!(bin_json["largest"][0], json!({ "path": shown, "size": 3_000_000_000u64, "dir": false }));
        assert_eq!(value["blocked"], json!([shown]));
        assert_eq!(value["drive"]["root"], "C:\\");

        let text = to_text(&scan, &layout, 1);
        assert!(text.contains('\u{FFFD}'), "{text}");
    }

    #[test]
    fn caches_go_by_their_names() {
        let drive = demo::demo_drives().remove(0);
        let layout = demo::demo_layout(&drive);
        let scan = demo::start_demo_scan(&layout).wait();
        let text = to_text(&scan, &layout, 1);
        assert!(text.contains(r"CapCut cache  ~\AppData\Local\CapCut\User Data\Cache"), "{text}");
        assert!(text.contains(r"  ~\AppData\Local\Temp\WinGet"), "{text}");
    }

    #[test]
    fn drives_list_as_json() {
        let drives = demo::demo_drives();
        let spaces: Vec<Space> = drives.iter().map(demo::demo_space).collect();
        let value: Value = serde_json::from_str(&drives_json(&drives, &spaces).unwrap()).unwrap();
        assert_eq!(value["drives"][1]["root"], "D:\\");
        assert_eq!(value["drives"][0]["used"], 431_000_000_000u64);
    }
}
