# Changelog

All notable changes to spacehound are listed in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and spacehound follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Every pull request that changes what users see adds a line under **Unreleased**.
When a version is released, those lines move into a new section with the version
number and date. [docs/RELEASING.md](docs/RELEASING.md) explains the steps.

## [Unreleased]

### Added

### Changed

### Fixed

### Removed

## [0.2.0] - 2026-12-25

Checked by automated tests and in a clean Windows sandbox, but not yet tried by hand on a real PC. In particular, nobody has looked at the desktop app's new button and lines on a screen yet. Please [report](https://github.com/mouabbi/spacehound/issues) anything odd.

### Added

- **Always keep**: choose folders or files spacehound must never remove (`p` in the terminal app, **Always keep** in the desktop app). They are refused everywhere, left alone by Clear caches, and not counted as space to win. One list for both apps.
- **Largest files**: one list of the biggest files of the whole drive, wherever they are (`b` in the terminal app, under the categories in the desktop app, `largestFiles` in `--json`). Each keeps the label and the removal rules of its own category.
- **What grew**: each scan is compared with the newest earlier one that is at least a day old (*12.4 GB more used than 3 days ago · Developer +8.1 GB*), for the drive, its categories and each item both scans list. Also `growth` in `--json`.

## [0.1.1] - 2026-12-12

### Fixed

- Stronger reparse-point safety: fail closed on every reparse point and whenever a folder above an item cannot be checked.
- Refuse paths containing `..` traversal or Windows device forms (`\\.\`, `\\?\GLOBALROOT`).
- Start Explorer, Disk Cleanup, and `MsiExec.exe` by full path from the Windows directory (never via `PATH`), and read the Recycle Bin account SID directly from the Windows process token.
- Handle long paths (>260 characters) and Unicode usernames cleanly.
- Support moved Windows user folders (`Documents`, `Desktop`, `Downloads`, `Pictures`, `Videos`, `Music`) under OneDrive or on another drive.
- Skip spacehound's own WebView2 data folder during cache discovery.

### Changed

- Lower idle CPU and RAM usage: both apps redraw only when state changes, and culprit search stops at rebuildable folders (`node_modules`, build caches) with bounded in-memory caches.
- Shorter, clearer documentation and framed screenshots.

## [0.1.0] - 2026-12-07

The first release.

### Added

- **Terminal app** (`spacehound.exe`): scans a drive and opens an interactive
  view in the terminal, with mouse support. Press `?` to see every key. It works in
  Windows Terminal and in the classic console window, and when started with a
  double-click it waits for Enter before its window closes.
- **Categories**: Apps, Developer, Photos, Videos, Music, Documents, System data,
  Caches and Recycle Bin, with sizes and a dot-matrix disk meter that uses the
  drive's own usage figures.
- **Culprits**: under every big folder, spacehound shows where the space really
  is by following the biggest subfolder down. Press `g` to jump there.
- **Labels**: every item is tagged `junk`, `unused`, `system` or `installed app`
  (or left as yours), with a one-line reason. Press `f` to show only junk and
  unused items.
- **Installed apps outside Program Files**: apps that install into AppData (such
  as CapCut or Discord) are found through Windows' list of installed programs and
  labelled `installed app`, with how to uninstall them. Their folders are never
  offered for the Recycle Bin, but the caches inside them still are.
- **Last used**: each item shows when it was last opened or changed. A folder is
  dated by the newest change anywhere inside it, never by its own date, so an app
  folder made two years ago whose files changed this week is not called unused.
  An app folder also counts when a program inside it was last started
  (*app opened 3 days ago*). Files are only called opened when Windows records
  when files are opened.
- **Drives**: every internal and USB drive gets its own scan. Switch with `v` or `1`-`9`.
- **Clearing**: clear all caches or empty this account's Recycle Bin with `c`, or
  remove a single item with `Del`. Every removal needs a second keypress.
- **Command-line options**: `--plain` (text summary), `--json` (summary as JSON;
  a name that is not valid Unicode shows `�` in place of the odd characters),
  `--drives` (list drives), `--drive` (start on a given drive), `--demo` (a made-up
  PC that reads and deletes nothing) and `--dry-run` (clearing only pretends).
- **Desktop app** (`spacehound-desktop`): the same scan, categories, labels and
  safe clearing in a window, with a Windows installer (`.exe` setup and `.msi`).
  The confirmation dialog lists exactly what goes and its size, a banner shows
  while dry run is on, and the arrow keys move through the list. A compact header
  leaves the item list most of the window, and when the window's usual size does
  not fit the screen (a 1080p laptop at 150%, for example) it opens maximized.
- **Progress**: while a drive is scanned, both apps show how much has been
  measured out of about what the drive uses, and how long it has taken
  (*measuring · 38 GB of about 214 GB · 12s · about 40s left*). From the second
  scan of a drive on, they also say about how long is left, based on how long the
  last scan took. There is no percent, because bytes measured say little about
  time left.
- **Caches inside apps**: Caches now lists the cache folders inside app folders
  (CapCut, Discord, Teams, Slack, VS Code and other Electron and Chromium apps),
  each named after its app (*CapCut cache*). Clearing one empties it and keeps
  the folder. Folders that hold your data (Local Storage, IndexedDB, cookies),
  source code, links, installed programs and installer caches are never counted
  as caches.
- **Named caches**: the fixed caches go by their names too (*npm cache*,
  *Chrome cache*), in both apps and in `--plain`. New caches: Yarn Berry,
  `pnpm-cache` and NuGet's `v3-cache`.
- **System data explained**: selecting System data lists what it is made of
  (page file, hibernation file, swap file, previous Windows, upgrade leftovers,
  Windows Update cache, restore points, component store, other accounts, other
  system files, not measured), each with its size, what it is and the official
  way to shrink it. The parts add up to the total. It removes nothing.
- **Developer quick wins**: Developer lists the project folders that rebuild
  (`node_modules`, Rust's `target`, Python environments, build caches and build
  output) first, biggest first, then the WSL and Docker disks with the steps to
  shrink them. spacehound never shrinks a disk itself.
- **Remove several at once**: in the terminal, `m` marks items and `x` removes
  everything marked after a second press. In the desktop app, tick items into
  the basket and press **Review and remove**: one dialog lists each item and
  where it goes, and a result says how much space the drive got back.
- **Uninstall**: installed apps outside Program Files (CapCut, Discord and the
  like) can be uninstalled from spacehound: `u` twice in the terminal, the
  **Uninstall** button in the desktop app. It opens the app's own uninstaller,
  or *Settings › Apps* when the app has none, and asks first.
- **A way out of every dead end**: when folders could not be read, `a` in the
  terminal or **Restart as administrator** in the desktop app starts spacehound
  again as administrator. System data parts open Storage Sense or Disk Cleanup
  (`s` and `n` in the terminal), and items Windows uninstalls open
  *Settings › Apps*.
- **Recycle Bin reminder**: after something goes to the Recycle Bin, both apps
  say how much is in it and that the space comes back only once it is emptied,
  with a way to empty it. The header and usage line show what is in the bin.
- **Space freed**: after deleting for good, both apps say how much free space
  the drive actually gained, as the drive reports it.
- Clearer reasons in Caches for logs (*apps write new ones as they run*) and
  crash reports (*only useful to the app's makers*). pnpm's store is labelled
  `system`, with `pnpm store prune` as the way to shrink it.
- **Opens with your last results**: each drive's last finished scan is kept,
  so both apps show it at once (*results from 2 hours ago · refreshing*) while
  a fresh scan runs. Nothing can be removed or cleared until the fresh scan is
  in.
- **English and French**: both apps follow the Windows display language (any
  French Windows gives French). `--lang en|fr` picks one for a run, and the
  desktop app's Settings keeps a choice. French uses a comma decimal and
  Go/Mo/Ko.
- **Search, sort and types**: every list can be searched by name, sorted by
  size, last used (oldest first) or name, and narrowed to videos, archives,
  installers, disk images or folders. In the terminal: `/` searches (`Enter`
  keeps it, `Esc` clears it), `s` sorts and `t` picks a type.
- **Light theme**: the desktop app follows the Windows light or dark setting
  and changes with it, or keeps *System*, *Light* or *Dark* from Settings (the
  gear). The terminal app has `--light` for light terminals, picked on its own
  when `COLORFGBG` says the background is light.
- **Map view** in the desktop app: the list's items as boxes sized by what they
  hold. Click a folder to open it.
- **A short tour** in the desktop app on first launch: what the labels mean,
  what is never touched and how dry run works. The `?` button opens it again.
- Desktop: better keyboard and screen-reader support. Every button has a name,
  the disk bar is one `Tab` stop moved with the arrow keys, dialogs keep the
  focus inside, `Esc` closes Settings and the tour, and `Ctrl+F` jumps to the
  search.
- **Safety rules**, shared by both apps:
  - Only caches and Recycle Bin items are deleted for good. Everything else goes
    to the Recycle Bin, where it can be restored, and spacehound asks first if
    Windows would have to delete something for good.
  - Every item is checked again right before it is removed.
  - Junctions and symbolic links are never followed, and nothing is removed
    through one.
  - Names ending in a dot or a space are left alone, so a look-alike file is
    never removed by mistake.
  - Only this account's Recycle Bin is ever emptied.
  - System data, `C:\Windows`, installed programs and apps (also those in
    AppData), folders that hold an installed app, installer caches
    (`Package Cache`), Store app data and the top-level folders of the scan are
    never removed.
  - `.ssh`, `.gnupg`, browser profiles and the `Microsoft` folders in AppData are
    sealed: nothing inside them is removed, except the browser and Windows cache
    folders spacehound clears as caches.
  - `--dry-run` and `--demo` never touch the disk.

[Unreleased]: https://github.com/mouabbi/spacehound/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/mouabbi/spacehound/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/mouabbi/spacehound/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/mouabbi/spacehound/releases/tag/v0.1.0
