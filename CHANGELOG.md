# Changelog

All notable changes to spacehound are listed in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and spacehound follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Every pull request that changes what users see adds a line under **Unreleased**.
When a version is released, those lines move into a new section with the version
number and date. [docs/RELEASING.md](docs/RELEASING.md) explains the steps.

## [Unreleased]

### Added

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

### Changed

- An app folder that holds caches is listed once in Apps, without its caches,
  so nothing is counted twice. Its date still counts what changed inside its
  caches.
- A cache opened from another list, such as CapCut's cache opened from Apps, is
  deleted for good as a cache instead of going to the Recycle Bin.
- A leftover app folder that holds only caches can go to the Recycle Bin whole,
  caches included; the confirmation shows the full size.
- Scans list folders with fewer calls into Windows, and use more threads while
  the disk is not cached yet, so they finish somewhat sooner.
- The desktop app no longer always opens dark: by default it follows Windows.
  Choose *Dark* in Settings for the old look.
- Terminal: `s` now sorts the list. Inside System data's parts it still opens
  Storage Sense.
- `--json` names follow the language; category ids stay the same.

### Fixed

- Desktop: the `installed app` tag was drawn as tall as the window.

### Removed

## [0.1.0] - 2026-12-05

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

[Unreleased]: https://github.com/mouabbi/spacehound/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/mouabbi/spacehound/releases/tag/v0.1.0
