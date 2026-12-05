<div align="center">

# spacehound

**See what is filling your Windows disk, find the culprit, and clear what is safe to clear, from the terminal.**

![Windows 10 | 11](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-lightgrey)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Written in Rust](https://img.shields.io/badge/written%20in-Rust-orange)

</div>

---

## Why

"C: is almost full" doesn't tell you what to do. spacehound measures your drive, sorts everything into categories, and then goes further:

- **Finds the culprit.** Under every big folder it prints where the space actually is, following the biggest subfolder down: `└ mostly in app\node_modules\  31.2 GB · 77%  junk`. Press `g` to jump straight there.
- **Labels everything.** Each item is tagged `junk`, `unused`, `system` or left as yours, with a one-line reason: *rebuilds with npm install · not touched in 7 months*, *installer · not needed once installed*, *hibernation file · powercfg /h off removes it*.
- **Shows when you last used it**, so a folder nobody has touched in two years stands out.
- **Every drive.** C:, your data drives and USB drives each get their own scan. Press `v` or `1`–`9` to switch.
- **Clears safely.** Caches and the Recycle Bin are cleared for good; everything else goes to the Recycle Bin so you can restore it. Nothing is removed without a second keypress.
- **Fast and small.** One `.exe`, no runtime to install. Folders are measured in parallel.

## Install

From source, with [Rust](https://rustup.rs) installed:

```powershell
git clone <this repository> spacehound
cd spacehound
cargo install --path crates/cli
```

That puts `spacehound.exe` in `%USERPROFILE%\.cargo\bin`. Prebuilt releases (winget, scoop) are planned.

**Requirements:** Windows 10 or 11, 64-bit. For the best look, use [Windows Terminal](https://aka.ms/terminal).

## Usage

```powershell
spacehound              # scan your system drive and open the interactive view
spacehound --dry-run    # same, but clearing only pretends: nothing is deleted
spacehound --demo       # a made-up PC, to try the interface; reads and deletes nothing
spacehound --plain      # print a text summary and exit
spacehound --json       # print the summary as JSON and exit
spacehound --drives     # list the drives
spacehound --drive D    # start on drive D: (its number, letter, label or any path on it)
```

> [!TIP]
> Run it as yourself first. Folders only an administrator can read are counted under *System data*; run the terminal as administrator to include them.

### Keys

| Key | In the category list | In a folder |
| --- | --- | --- |
| `↑` `↓` / `j` `k` | pick a category | move |
| `→` / `Enter` | look inside | open the folder |
| `←` / `Esc` | | go up a level |
| `g` | | jump to the culprit |
| `f` | show only junk and unused | show only junk and unused |
| `o` / `Space` | | show in Explorer |
| `Del` / `Backspace` / `d` | | move to the Recycle Bin, or delete for caches and the Recycle Bin (press twice) |
| `c` | clear all caches / empty the Recycle Bin (press twice) | |
| `v` / `1`–`9` | next drive / that drive | next drive / that drive |
| `Tab` | switch panes | switch panes |
| `r` / `q` | rescan / quit | rescan / quit |

The mouse works too: categories, the disk meter, rows, the breadcrumb, the drive names and every action are clickable.

The headline and meter use the drive's own usage figures. Category sizes are estimates from measuring files and folders; whatever the drive reports as used beyond what was measured (Windows itself, restore points, folders this account cannot read) is shown as System data.

## How it decides

### Categories

| Category | What counts | Clearable |
| --- | --- | --- |
| Apps | Program Files, ProgramData, AppData | no, review first |
| Developer | `.cargo`, `.rustup`, `.nuget`, `.gradle`, Android SDK, Docker, npm globals, dot-folders in your home | no, review first |
| Photos / Videos / Music | your Pictures, Videos and Music folders | no, yours |
| Documents | Documents, Desktop, Downloads, OneDrive, the rest of your home and other top-level folders | no, review first |
| System data | the page file, hibernation file, `Windows.old`, other accounts, and everything not measured | no, Windows manages it |
| Caches | `%TEMP%`, npm, pip, Yarn and Go caches, browser caches, shader caches, crash dumps | **yes** |
| Recycle Bin | this account's Recycle Bin on the drive, listed by original name | **yes** |

### Labels

| Label | Meaning | Examples |
| --- | --- | --- |
| `junk` | Rebuilds by itself or is a leftover. Removing it loses nothing. | `node_modules`, `.next`, `__pycache__`, `.vs`, installers (`.msi`, `.iso`, `*setup*.exe` in Downloads), caches, the Recycle Bin |
| `unused` | Probably not needed, but your call. | build output (`target`, `dist`, `build`, `out`, `obj`), `.venv`, archives in Downloads, old screen recordings, anything not touched in a year |
| `system` | A tool manages it; removing it by hand breaks the tool. The reason says what to use instead. | installed programs, Docker and WSL disks, Ollama models, Scoop, rustup toolchains, the page file |
| *(none)* | Yours and in use. | everything else |

The rules live in [`crates/core/src/classify.rs`](crates/core/src/classify.rs). They are deliberately conservative; pull requests with new patterns are welcome.

### Culprits

For a folder, spacehound measures every subfolder once, then follows the biggest child down for as long as that child holds more than half of its parent. It stops at things that are one unit to you, like `node_modules` or a virtual disk, and ends at a single file if one file is most of the folder. When no one thing dominates, it shows the three biggest instead. Sizes measured along the way are reused, so opening those folders afterwards is instant.

### What it will and won't remove

- **Caches and Recycle Bin** items are deleted for good. Apps rebuild caches when they need them; files an app is still using are left alone.
- **Everything else** goes to the Recycle Bin, the same way Explorer's Delete does, so you can restore it. If Windows would have to delete something for good (too big for the bin), it asks first.
- **Never removed:** System data, anything in `C:\Windows`, installed programs in Program Files (uninstall them in Settings › Apps), Store app data, your AppData, Microsoft and browser profile folders, `.ssh`, the top-level folders the scan measures, and anything outside them.
- Junctions and symbolic links are never followed, so nothing is counted twice or deleted through a link.
- `--dry-run` and `--demo` never touch the disk.

## Development

```powershell
cargo run -p spacehound -- --demo     # open the demo PC
cargo test --workspace
```

```
crates/
  core/            everything that knows nothing about the screen
    scan.rs        measures a drive, in parallel
    layout.rs      which folders count toward which category, what is protected
    categories.rs  the categories
    classify.rs    junk / unused / system labels and their reasons
    browse.rs      folder listing, culprits, last-used dates, reveal, remove
    clean.rs       clearing a whole category
    recycle.rs     reading the Recycle Bin
    drives.rs      the drives
    sys.rs         the few Windows calls it needs
    demo.rs        the made-up demo PC
  cli/             the terminal app
    app.rs         state and actions
    ui.rs          the interface
    meter.rs       the dot-matrix disk meter
    input.rs       keys and mouse
    plain.rs       --plain / --json / --drives
```

The `core` crate is kept free of any interface code so a desktop app can build on it later.

## Credits

spacehound's design, labels and safety rules are adapted from [fix-storage](https://github.com/govijr/fix-storage) (MIT), which does the same for macOS and Linux. spacehound is a separate Rust rewrite for Windows.

## License

[MIT](LICENSE)
