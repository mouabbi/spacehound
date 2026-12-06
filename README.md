<div align="center">

<img src="crates/desktop/icons/128x128.png" width="96" height="96" alt="spacehound icon">

# spacehound

**See what is filling your Windows disk, find the culprit, and clear what is safe to clear.**

A terminal app and a desktop app for Windows 10 and 11, written in Rust.

[![CI](https://github.com/mouabbi/spacehound/actions/workflows/ci.yml/badge.svg)](https://github.com/mouabbi/spacehound/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/mouabbi/spacehound?include_prereleases&label=release)](https://github.com/mouabbi/spacehound/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform: Windows 10 | 11](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078D6)
![Built with Rust](https://img.shields.io/badge/built%20with-Rust-orange?logo=rust)

[Download](#install) ·
[Features](#features) ·
[Safety](#safety) ·
[Usage](#usage) ·
[How it works](#how-it-works) ·
[Contributing](#contributing)

</div>

<br>

<p align="center">
  <img src="docs/screenshots/desktop.png" alt="spacehound desktop app on the demo PC: C: is 84% full, 15.8 GB safe to clear, Documents open with a 41.2 GB unused folder" width="100%">
</p>

<p align="center"><sub>The desktop app on the built-in demo PC (<code>--demo</code>). No real files are shown.</sub></p>

## Why

"C: is almost full" doesn't tell you what to do. spacehound measures your drive, sorts everything into categories, and then goes further. It shows you **which folder is really taking the space**, tells you **whether it is safe to remove and why**, and **clears it safely**, with the Recycle Bin as a safety net.

## Features

| Feature | What it does |
| --- | --- |
| **Finds the culprit** | Under every big folder it shows where the space actually is, following the biggest subfolder down: `└ mostly in app\node_modules\  31.2 GB · 77%  junk`. One key or click takes you there. |
| **Labels with reasons** | Each item is tagged `junk`, `unused`, `system` or `installed app`, or left as yours, with a one-line reason: *rebuilds with npm install*, *installer · not needed once installed*, *hibernation file · powercfg /h off (as administrator) removes it*. |
| **Last used** | Every item shows when it was last opened or changed, so a folder nobody has touched in two years stands out. A folder is dated by the newest change inside it, and an app's folder by when you last started the app. |
| **Every drive** | C:, your other internal drives and USB drives each get their own scan. |
| **Clears safely** | Caches and the Recycle Bin are cleared for good. Everything else goes to the Recycle Bin, so you can restore it. Nothing is removed until you confirm: a second keypress in the terminal, a dialog in the desktop app. |
| **Terminal or window** | A keyboard-and-mouse terminal app, and a desktop app with an installer. Both use the same core and the same safety rules. |
| **Small and quick** | The terminal app is one `.exe` with no runtime to install. Folders are measured in parallel. |
| **Scriptable** | `--plain` prints a text summary and `--json` prints it as JSON, for scripts and reports. |
| **Try it without risk** | `--demo` opens a made-up PC; `--dry-run` scans your real disk but only pretends to clear. |

## Screenshots

<p align="center">
  <img src="docs/screenshots/terminal.png" width="100%" alt="The spacehound terminal app: a dot-matrix disk meter, the categories with dot bars, and the Documents list with junk and unused labels and a last used column.">
</p>

<p align="center"><sub><b>Terminal app.</b> Dot-matrix disk meter, categories, labels, last-used dates and key hints.</sub></p>

<p align="center">
  <img src="docs/screenshots/desktop-confirm.png" width="80%" alt="The spacehound desktop app asking: Move code to the Recycle Bin? with Cancel and Pretend buttons.">
</p>

<p align="center"><sub><b>Every removal asks first.</b> The dialog says what will happen and where it goes. In the demo and in dry-run mode the button says <i>Pretend</i>.</sub></p>

## Install

Every release has these files. Download them from the [latest release](https://github.com/mouabbi/spacehound/releases/latest).

| File | What it is |
| --- | --- |
| `spacehound-desktop_<version>_x64-setup.exe` | **Desktop app** installer. Most people want this one. |
| `spacehound-desktop_<version>_x64.msi` | The same desktop app as an `.msi`, handy for managed PCs. |
| `spacehound-<version>-windows-x64.zip` | **Terminal app**: `spacehound.exe`, plus the README and license. |
| `SHA256SUMS.txt` | Checksums. Compare with `(Get-FileHash .\<file>).Hash.ToLower()` in PowerShell. |

### Desktop app

Run the setup `.exe` and open **spacehound** from the Start menu.

> [!NOTE]
> The downloads are not code-signed yet, so Windows SmartScreen may say **"Windows protected your PC"** the first time.
> Click **More info**, then **Run anyway**. You can check the file against `SHA256SUMS.txt` first.

### Terminal app

Unzip `spacehound-<version>-windows-x64.zip` from the [latest release](https://github.com/mouabbi/spacehound/releases/latest) and put `spacehound.exe` in a folder on your `PATH`.

Or build it with [Rust](https://rustup.rs) 1.88 or newer:

```powershell
cargo install --locked --git https://github.com/mouabbi/spacehound spacehound
```

`spacehound.exe` lands in `%USERPROFILE%\.cargo\bin`. `--locked` uses the exact dependency versions that were tested.

### Requirements

- Windows 10 or 11, 64-bit.
- For the terminal app, [Windows Terminal](https://aka.ms/terminal) gives the best look.
- The desktop app uses the WebView2 runtime. It comes with Windows 11 and up-to-date Windows 10, and if it is missing the installer downloads it from Microsoft (this needs an internet connection).

## Usage

### Terminal app

```powershell
spacehound              # scan your system drive and open the interactive view
spacehound --dry-run    # same, but clearing only pretends: nothing is deleted
spacehound --demo       # a made-up PC, to try the interface; reads and deletes nothing
spacehound --plain      # print a text summary and exit
spacehound --json       # print the summary as JSON and exit
spacehound --drives     # list the drives and exit
spacehound --drive D    # start on drive D: (its number, letter, label or any path on it)
spacehound --help       # show the options
spacehound --version    # show the version
```

#### Keys

| Key | In the category list | In the list |
| --- | --- | --- |
| `↑` `↓` / `k` `j` | pick a category | move |
| `PgUp` `PgDn` / `Home` `End` | | move faster / jump to the top or bottom |
| `→` / `l` / `Enter` | look inside | open the folder |
| `←` / `h` / `Esc` | | go up a level |
| `g` | | jump to the culprit |
| `f` | show only junk and unused | show only junk and unused |
| `o` / `Space` | | show in Explorer |
| `Del` / `Backspace` / `d` | | move to the Recycle Bin, or delete for good in Caches and the Recycle Bin (press twice) |
| `c` | clear Caches or empty the Recycle Bin (press twice) | the same, while the list shows Caches or the Recycle Bin itself (not a folder inside) |
| `v` / `V` / `1`–`9` | next / previous / drive 1–9 | next / previous / drive 1–9 |
| `Tab` | switch panes | switch panes |
| `r` | rescan | rescan |
| `?` | show every key | show every key |
| `q` / `Ctrl+C` | quit | quit |

Drives are numbered as `spacehound --drives` lists them.

The mouse works too: the drive names, the disk meter, categories, rows, the breadcrumb and every action on screen are clickable, and the wheel scrolls.

### Desktop app

The desktop app shows the same scan in a window. If its usual size does not fit your screen, it opens maximized. Click a drive on the left, then a category or a block of the disk bar. Click an item to see its details and actions; double-click a folder, or press **Open**, to look inside. Each item has **Show in Explorer**, folders also have **Open**, and when an item may be removed there is **Move to Recycle Bin** (or **Delete for good** in Caches and the Recycle Bin). The **Junk & unused** filter hides everything else, and the green button at the top clears everything that is safe to clear.

- Every removal opens a confirmation dialog first. *Cancel* has the focus.
- The **Dry run** checkbox makes removals only pretend, and a banner stays at the top while it is on. Started with `--dry-run`, dry run stays on for the whole session.
- To try it on the demo PC, run `& "$env:LOCALAPPDATA\spacehound\spacehound-desktop.exe" --demo` in PowerShell (that is where the setup `.exe` installs it).
- `↑` `↓` move through the list, `Home` `End` jump to the first or last item, and `Enter` opens one.
- `Backspace` or `Alt+←` goes up one folder. (In the terminal app, `Backspace` removes instead; use `←` or `Esc` to go up there.)

## How it works

### Sizes

The headline and the disk meter use the drive's own usage figures. Category sizes come from measuring files and folders. Whatever the drive reports as used beyond what was measured (Windows itself, restore points, folders this account cannot read) is shown as *System data*.

### Categories

| Category | What counts | Clearable |
| --- | --- | --- |
| Apps | Program Files, ProgramData, AppData, game libraries at the top of the drive | no, review first |
| Developer | `.cargo`, `.rustup`, `.nuget`, `.gradle`, Android SDK, Docker, npm globals, dot-folders in your home | no, review first |
| Photos / Videos / Music | your Pictures, Videos and Music folders | no, yours |
| Documents | Documents, Desktop, Downloads, OneDrive, the rest of your home and other top-level folders | no, review first |
| System data | the page file, hibernation file, `Windows.old`, other accounts, Store apps, and everything not measured | no, Windows manages it |
| Caches | `%TEMP%`, npm, pip, Yarn and Go caches, browser caches, shader caches, crash dumps | **yes** |
| Recycle Bin | your own Recycle Bin on the drive, listed by original name | **yes** |

### Labels

| Label | Meaning | Examples |
| --- | --- | --- |
| `junk` | Rebuilds by itself or is a leftover. Removing it loses nothing. | `node_modules`, `.next`, `__pycache__`, `.vs`, installers (`.msi`, `.iso` and similar anywhere, `*setup*.exe` or `*install*.exe` in Downloads), caches, the Recycle Bin |
| `unused` | Probably not needed, but your call. | build output (`target`, `dist`, `build`, `out`, `obj`), `.venv`, archives in Downloads, screenshots and screen recordings older than two weeks, iPhone backups, anything not touched in a year |
| `system` | A tool manages it; removing it by hand breaks the tool. The reason says what to use instead. | installed programs, Docker and WSL disks, Ollama models, Scoop, rustup toolchains, the page file |
| `installed app` | An app installed outside `Program Files`, found in Windows' list of installed programs. Uninstall it instead of deleting its folder; its caches can still be cleared. (The terminal's list shows it as `app`.) | apps in `AppData`, such as CapCut or Discord |
| *(none)* | Yours and in use. | everything else |

The rules live in [`crates/core/src/classify.rs`](crates/core/src/classify.rs). They are deliberately conservative. Pull requests with new patterns are welcome.

### Dates

- A file shows when it was last changed, or when it was last opened if Windows records that. Windows can be set not to record when files are opened; then spacehound only uses changes.
- A folder shows the newest change anywhere inside it, never the folder's own date, which can be years older than its files.
- An app's folder also counts when a program inside it was last started, from the record Windows keeps for the Start menu (*app opened 3 days ago*).
- By date alone, an item is called `unused` only after a year without being opened or changed. A folder that has not been measured yet is never called unused because of its own date.

### Progress

While a drive is scanned, both apps show what has been measured out of about what the drive uses, and how long it has taken. From the second scan of a drive on, they also say about how long is left, based on how long the last scan took. There is no percent: a few big files measure fast and millions of small ones slowly, so bytes say little about time left.

### Culprits

For a folder, spacehound measures every subfolder once, then follows the biggest child down for as long as that child holds at least half of its parent. It stops at things that are one unit to you, like `node_modules` or a virtual disk, and ends at a single file if one file is most of the folder. When no one thing dominates, it shows the three biggest instead (*spread out*). Sizes measured along the way are reused, so opening those folders afterwards is instant.

## Safety

spacehound deletes files, so the rules are strict. Both apps share them, because they live in the core.

**What it removes, and how**

- **Caches and Recycle Bin items** are deleted for good. Apps rebuild caches when they need them. Files an app is still using are left alone.
- **Everything else** goes to the Recycle Bin, the same way Explorer's Delete does, so you can restore it. If Windows would have to delete something for good (for example, too big for the bin), it asks first.
- Every removal needs a second keypress or a click in a confirmation dialog, and every item is checked again right before it is removed.

**What it never removes**

- System data, and anything inside `C:\Windows`, `ProgramData\Microsoft` or Store app data (`AppData\Local\Packages`).
- Anything inside these sealed folders, or the folders themselves: `.ssh` and `.gnupg` (also `%APPDATA%\gnupg`), the profile folders of Chrome, Edge, Brave, Vivaldi, Chromium and Opera, Firefox's `Mozilla` folder in `AppData\Roaming`, and the `Microsoft` folders in `AppData\Local` and `AppData\Roaming`. The one exception is a cache folder spacehound clears on its own inside them (the browsers' `Cache` and `Code Cache`, Windows' `INetCache`).
- Your `AppData` folder itself. Leftover folders of uninstalled apps inside `AppData\Local` and `AppData\Roaming` can still be moved to the Recycle Bin after you confirm, so look before you remove.
- Installed programs and Store apps: `Program Files`, `Program Files (x86)`, `WindowsApps` and similar folders, **on every drive**. Uninstall them in *Settings › Apps*.
- Apps installed elsewhere, such as in `AppData` (CapCut, Discord and the like), and any folder that holds one. spacehound finds them in Windows' list of installed programs. Uninstall them in *Settings › Apps* or with their own uninstaller. Their cache folders can still be cleared.
- Installer caches (`Package Cache`), which programs need to repair or uninstall themselves.
- Folders a tool manages: Docker's disk, Scoop apps, rustup toolchains and programs installed in `AppData\Local\Programs`. The reason says what to use instead.
- The folders the scan starts from, such as Documents or Downloads themselves, and any folder above them or above a protected folder. It only removes items inside them.
- Other accounts' Recycle Bins. Only your own is ever emptied, even when you run as administrator.
- Anything reached through a junction or symbolic link. Links are never followed, so nothing is counted twice or deleted through a link.
- Names ending in a dot or a space, which Windows would read as a different name.
- Anything on a read-only drive, or on a drive that holds another Windows install.

`--dry-run` and `--demo` never touch the disk.

spacehound makes no network requests of its own: it sends no telemetry and does not check for updates. The desktop app's window is only allowed to talk to the app itself.

On your PC, it reads (and never changes) Windows' list of installed programs and the Start menu's record of when each program was last started, to label and date app folders. It keeps one small file of its own, `%LOCALAPPDATA%\spacehound\scans.json`, which keeps how long the last scan of each drive took and how much it measured.

## FAQ

<details>
<summary><b>Is it safe to use?</b></summary>

It is built to be careful: only caches and the Recycle Bin are deleted for good, everything else goes to the Recycle Bin, and every removal asks first. See [Safety](#safety) for the full list of what it will not touch. If you want to look first, start with `--dry-run`.
</details>

<details>
<summary><b>Why is System data so big?</b></summary>

System data is everything the drive reports as used that spacehound did not measure or that Windows manages: Windows itself, the page file, the hibernation file, restore points, other accounts and folders your account cannot read. Open it to see the big known files, each with a reason that says what tool can shrink it, for example `powercfg /h off` for the hibernation file.
</details>

<details>
<summary><b>Do I need to run it as administrator?</b></summary>

No. Run it as yourself. Running as administrator only lets it measure folders your account cannot read, so less ends up in System data. The safety rules are the same either way.
</details>

<details>
<summary><b>Does it work on other drives and USB sticks?</b></summary>

Yes. Every internal drive, USB stick and memory card gets its own scan. In the terminal app, press `v` or `1`–`9`, or start with `--drive D`. In the desktop app, click the drive on the left. Read-only drives and drives that hold another Windows install are shown, but nothing on them can be removed.
</details>

<details>
<summary><b>Why does Windows warn me when I install it?</b></summary>

The installers are not code-signed yet, so SmartScreen does not recognize them. See [Install](#install) for what to click and how to check the checksum.
</details>

<details>
<summary><b>How is the desktop app different from the terminal app?</b></summary>

They show the same scan, categories, labels and culprits, and follow the same safety rules. The terminal app is a single `.exe` that runs in any terminal and adds `--plain`, `--json` and `--drives` for scripts. The desktop app has an installer, a window, and confirmation dialogs instead of a second keypress.
</details>

## Roadmap

- Code-signed builds (later).

Ideas are welcome in the [issues](https://github.com/mouabbi/spacehound/issues/new/choose).

## Development

```powershell
cargo run -p spacehound -- --demo             # the terminal app on the demo PC
cargo run -p spacehound-desktop -- --demo     # the desktop app on the demo PC
cargo test --workspace
```

Plain `cargo build` and `cargo test` skip the desktop app, which takes longer to build. [CONTRIBUTING.md](CONTRIBUTING.md) lists what to install first.

<details>
<summary><b>Project layout</b> (main files)</summary>

```
crates/
  core/            everything that knows nothing about the screen
    scan.rs        measures a drive, in parallel
    layout.rs      which folders count toward which category, what is protected
    categories.rs  the categories
    classify.rs    junk / unused / system labels and their reasons
    apps.rs        installed apps outside Program Files
    launches.rs    when each program was last started
    history.rs     how long the last scan of each drive took
    browse.rs      folder listing, culprits, last-used dates, reveal, remove
    clean.rs       clearing a whole category
    recycle.rs     reading the Recycle Bin
    drives.rs      the drives
    sys.rs         the few Windows calls it needs
    demo.rs        the made-up demo PC
    format.rs      sizes, percentages and paths as text
    paths.rs       comparing Windows paths without regard to case
  cli/             the terminal app
    main.rs        flags and start-up
    app.rs         state and actions
    ui.rs          the interface
    meter.rs       the dot-matrix disk meter
    input.rs       keys and mouse
    plain.rs       --plain / --json / --drives
  desktop/         the desktop app (Tauri)
    src/           the Rust side, calling into core
      main.rs      the commands the window may call
      engine.rs    state and actions, mirroring the terminal app
    ui/            the window: plain HTML, CSS and JavaScript, no build step
```

The `core` crate has no interface code, so the terminal and desktop apps share the same scanning and the same safety rules.
</details>

## Contributing

Contributions are welcome: bug reports, ideas, new label rules, fixes and docs. You do not need to be a Rust expert to start.

- Read [CONTRIBUTING.md](CONTRIBUTING.md) for setup, checks and how pull requests work.
- Issues labeled [good first issue](https://github.com/mouabbi/spacehound/labels/good%20first%20issue) are a good place to begin.
- Teaching spacehound a new cache or build folder is often a line or two in [`classify.rs`](crates/core/src/classify.rs).
- Changes are listed in the [changelog](CHANGELOG.md).
- Please follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Security

If you find a way to make spacehound delete something it should not, please report it privately as described in [SECURITY.md](SECURITY.md), not in a public issue.

## Credits

spacehound's design, labels and safety rules are adapted from [fix-storage](https://github.com/govijr/fix-storage) (MIT), which does the same for macOS and Linux. spacehound is a separate Rust rewrite for Windows.

## License

spacehound is released under the [MIT License](LICENSE).
