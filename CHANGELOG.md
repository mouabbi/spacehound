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
