# Architecture

One Cargo workspace, three crates. All logic lives in `core`; the two apps only draw and ask.

```
crates/
  core/     spacehound-core      scanning, labels, culprits, safe removal, launching Windows tools. No UI.
  cli/      spacehound           terminal app (ratatui) -> spacehound.exe
  desktop/  spacehound-desktop   desktop app (Tauri 2); ui/ is plain HTML/CSS/JS, no build step
```

`cargo build` / `cargo test` cover `core` and `cli` (the workspace's default members). The desktop crate builds with `-p spacehound-desktop` or `--workspace`.

## Data flow

```
drives::list_drives ─► layout::layout_for(drive) ─► scan::start_scan(&layout) ─► ScanSnapshot
                         roots per category,           parallel (rayon), never        per-category sizes,
                         protected / sealed /          enters links; polled by        biggest items, blocked
                         managed folders, apps,        the UI each tick               folders
                         app caches, look-only
                                                                   │
            ┌──────────────────────────────────────────────────────┤
            ▼                                                      ▼
  classify: junk / unused / system /               browse: folder listing, culprits, last-used dates,
  installed app, with a reason                     reveal, move_to_recycle_bin, delete_for_good
                                                   clean:  plan + clear a whole category (Caches, Recycle Bin)
                                                   sys:    the few Win32 calls (SHFileOperationW, volumes, tokens)
```

| Module (core) | Role |
| --- | --- |
| `drives`, `layout`, `paths` | which drives, which folders count toward which category, what is protected; case-insensitive Windows paths |
| `scan`, `categories`, `format` | measuring in parallel; the categories; sizes and paths as text |
| `classify`, `apps`, `appcaches`, `launches`, `developer`, `system_data` | labels and reasons; installed apps and uninstallers; caches inside apps; last program starts; rebuildable project folders and WSL/Docker disks; System data parts |
| `browse`, `clean`, `recycle`, `sys` | acting on items: listing, culprits, removal checks, Recycle Bin, Win32 |
| `shell` | starting Windows tools through `ShellExecuteW`: uninstallers, Settings pages, Storage Sense, Disk Cleanup, spacehound as administrator (moved here from `cli/src/launch.rs` and `desktop/src/shell.rs`) |
| `saved`, `history` | each drive's last finished scan (open instantly), last scan durations (time-left estimate), in `%LOCALAPPDATA%\spacehound` |
| `growth` | what changed since an earlier scan, kept in `%LOCALAPPDATA%\spacehound\before-<serial>.json` |
| `kept` | what the person asked to always keep, shared by both apps, in `%LOCALAPPDATA%\spacehound\keep.json` |
| `i18n` | English and French catalogs (`i18n/en.txt`, `i18n/fr.txt`), `t!` / `tn!` macros |
| `demo` | the made-up PC behind `--demo`: reads and deletes nothing |

**cli**: `main.rs` (flags), `app.rs` + `app/` (state and actions, background threads, `tick`; the list, removing, clearing), `ui.rs` + `ui/` + `meter.rs` (drawing: top lines, left and right columns, bottom line), `input.rs` (keys, mouse), `plain.rs` (`--plain` / `--json` / `--drives`, never deletes), `console.rs` (console window and glyphs).

**desktop**: `main.rs` (the Tauri commands the page may call), `engine.rs` + `engine/` (state and actions mirroring `cli/app.rs`; view, list, basket, removing, clearing, search and sort), `settings.rs` (theme, language, tour), `ui/` (the page).

## Safety layers

Each removal passes every layer; any one can refuse.

1. **Layout** decides what may ever be removed: category roots, protected folders (Windows, Program Files, AppData itself, scan roots and their parents), sealed folders (keys, browser profiles: contents too), tool-managed folders, installed apps' folders, look-only drives (read-only or another Windows install).
2. **Scan** never enters junctions or symbolic links; the layout marks roots that sit below one (`through_link`).
3. **UI** offers removal only for items `browse::cannot_remove` allows, needs a second keypress or a dialog, and refuses while a saved (stale) scan is on screen. The desktop side trusts no path from the page: it must be one it listed, with a confirmation token for that exact item.
4. **Re-check at the moment of removal**: `cannot_remove` + `via_link` in `browse`, `refusal` in `clean`, run again right before each delete, whatever the scan said.
5. **Mechanism**: Recycle Bin through `SHFileOperationW` with undo and Windows' "delete for good?" warning; delete-for-good only for Caches and Recycle Bin items, never descending into links, only this account's bin.
6. `--dry-run` and `--demo` go through the motions and touch nothing.

User-facing rules: [SAFETY.md](SAFETY.md). Code invariants: [AGENTS.md](../AGENTS.md#deletion-safety-invariants).

## Build and release

CI (`.github/workflows/ci.yml`): fmt, clippy, test, desktop build, plus `sandbox-cli` (release CLI with static CRT, checked in a clean Server Core container) and `audit` (cargo-deny advisories). Release (`release.yml`): build → `verify-sandbox` on Windows Server 2022 and 2025 → publish. See [RELEASING.md](RELEASING.md).
