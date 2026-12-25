# AGENTS.md

Guide for coding agents (and humans) working on spacehound: a Windows disk-space tool that **deletes files on other people's PCs**. Safety beats features.

## Project map

| Crate | Package | What |
| --- | --- | --- |
| `crates/core` | `spacehound-core` | scanning, layout, labels, culprits, removal, Recycle Bin, Win32 calls, launching Windows tools (`shell.rs`), i18n. **No UI code, ever.** |
| `crates/cli` | `spacehound` (`spacehound.exe`) | ratatui terminal app; `plain.rs` = `--plain` / `--json` / `--drives` |
| `crates/desktop` | `spacehound-desktop` | Tauri 2 app; Rust in `src/`, page in `ui/` (plain HTML/CSS/JS, no build step) |

- Anything both apps need goes in `core`. Launching uninstallers, Settings, Storage Sense, Disk Cleanup and elevation lives in `core/src/shell.rs` (formerly duplicated in `cli/src/launch.rs` and `desktop/src/shell.rs`).
- User-visible text goes through `t!` / `tn!` with keys in **both** `crates/core/src/i18n/en.txt` and `fr.txt`.
- Data flow and safety layers: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). User-facing rules: [docs/SAFETY.md](docs/SAFETY.md).

## Commands

```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build -p spacehound-desktop          # not in default members; slow
cargo run -p spacehound -- --demo          # safe manual run: reads and deletes nothing
cargo run -p spacehound-desktop -- --demo
```

All four of the first commands must pass before you finish. CI also runs them with `--locked`. Plain `cargo build` / `cargo test` skip the desktop crate.

## Deletion-safety invariants

Non-negotiable. A change that weakens one is wrong even if tests pass.

1. **Re-check right before acting.** Every removal path calls the checks again at the moment it deletes: `browse::move_to_recycle_bin` and `browse::delete_for_good` run `cannot_remove` and `via_link`; `clean::clean` runs `refusal` per item. Never delete on the strength of scan results alone, and never add a removal path that skips these.
2. **Never follow reparse points, and fail closed.** Junctions, symlinks and every other reparse point (`sys::is_link`, `sys::is_link_path`) are not entered by the scan, `remove_all` removes a link itself and never what it points to, and `via_link` refuses any path with a link at or above it, or one where the item or a folder above it cannot be checked (anything but "not found").
3. **Only Caches and the Recycle Bin are deleted for good** (`browse::deletes_for_good`), and only for paths strictly inside those categories' roots (`layout.inside_category`). Everything else goes to the Recycle Bin via `sys::recycle` (`SHFileOperationW` with `FOF_ALLOWUNDO | FOF_WANTNUKEWARNING`, so Windows asks before deleting for good).
4. **Protected roots stay.** `risky` refuses: protected folders (Windows, Program Files, AppData itself, scan roots and anything above them), installer caches, installed apps' folders and folders holding one, folders holding needed folders or other roots, names ending in a dot or space, and paths that could lead elsewhere (`paths::is_odd_form`: `..`, `\\.\` and other device forms; checked first, since `key()` of `Downloads\..\..\Windows` is inside Downloads). `cannot_remove` adds look-only drives, tool-managed folders, paths outside every root, and roots below a link.
5. **Sealed folders** (`.ssh`, `.gnupg`, browser profiles, `AppData\…\Microsoft`): their contents are off-limits too (`layout.is_sealed_in`), except cache roots spacehound itself lists inside them.
6. **Only this account's Recycle Bin**, found by SID; a `$I` record is removed only after its `$R` data is really gone.
7. **Confirmation**: nothing is removed without a second keypress or dialog; nothing while a saved (stale) scan is on screen. The desktop engine accepts only paths it listed, with a one-use token for that item.
8. **`--dry-run` and `--demo` never touch the disk.** `plain.rs` never deletes.
9. **Labels stay conservative**: when unsure, no label rather than `junk`.
10. **What the person asked to always keep** (`kept::Kept`, `keep.json`) only ever makes spacehound refuse more: `risky` refuses it, what is inside it and what holds it, and each removal path reads the list again first (`Layout::with_kept_now`; `clean::refusal` for each item). A list that is there but cannot be read refuses everything and is never written over.
11. **The largest files come from every category**: both apps ask `shown_in(path)` what a listed item counts as, never the category last selected; one it does not know counts as System data.

## Tests

- Tests that touch the filesystem use only folders they create via `crate::test_util::temp_folder` (`crates/core/src/lib.rs`, under `std::env::temp_dir()`), and clean up. Never real user paths.
- For any safety change, add a test showing the **unsafe case is refused** (link, protected folder, odd name, outside the category), not just that the safe case works. Helpers: `test_util::{layout, junction, verbatim, system_layout}`.
- Tests never start external programs (uninstallers, Explorer, elevation): `core::shell` refuses under `cfg(test)`, the CLI wraps it the same way (`app.rs`, `mod launch`), the desktop engine takes a stand-in `launcher`.
- Windows' own programs are started by full path (`sys::system_program`, `sys::windows_dir`), never looked up on the PATH; no subprocess is spawned to ask Windows anything (the SID comes from the process token).

## Conventions

- `rustfmt.toml`: `max_width = 140`, `use_small_heuristics = "Max"`. Edition 2024, MSRV 1.88. No warnings.
- Comments and docs: short, plain English, describe *why* and *what* in user terms (`/// Moves a file or folder to the Recycle Bin, where it can be restored.`). Every `unsafe` block has a `// SAFETY:` comment.
- Small functions, clear names, `Result<_, String>` with translated messages at the edges.
- User-visible change → one line under `## [Unreleased]` in `CHANGELOG.md`.
- Line endings LF (`.gitattributes`), UTF-8 (`.editorconfig`).
