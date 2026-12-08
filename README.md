<div align="center">

<img src="crates/desktop/icons/128x128.png" width="96" height="96" alt="spacehound icon">

# spacehound

**See what is filling your Windows disk, find the culprit, and clear what is safe to clear.**

A fast terminal app and a desktop app for Windows 10 and 11, written in Rust.

[![CI](https://github.com/mouabbi/spacehound/actions/workflows/ci.yml/badge.svg)](https://github.com/mouabbi/spacehound/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/mouabbi/spacehound?include_prereleases&label=release&color=4ade80)](https://github.com/mouabbi/spacehound/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/mouabbi/spacehound/total?color=4ade80)](https://github.com/mouabbi/spacehound/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform: Windows 10 | 11](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078D6)

[Download](#download) ·
[Terminal app](#terminal-app) ·
[Desktop app](#desktop-app) ·
[Safety](#safety) ·
[How it works](#how-it-works) ·
[Contributing](#contributing)

<br>

<img src="docs/screenshots/terminal.png" width="100%" alt="The spacehound terminal app on the demo PC: a dot-matrix disk meter, the categories with their sizes, and the Documents list with junk and unused labels, reasons and last-used dates.">

</div>

## Download

<div align="center">

[![Download the terminal app](https://img.shields.io/badge/Terminal%20app-.zip-0078D6?style=for-the-badge&logo=windowsterminal&logoColor=white)](https://github.com/mouabbi/spacehound/releases/latest)
&nbsp;
[![Download the desktop app](https://img.shields.io/badge/Desktop%20app-installer-22c55e?style=for-the-badge&logo=windows&logoColor=white)](https://github.com/mouabbi/spacehound/releases/latest)

</div>

Every [release](https://github.com/mouabbi/spacehound/releases/latest) has these files:

| File | What it is |
| --- | --- |
| `spacehound-<version>-windows-x64.zip` | **Terminal app.** One `spacehound.exe`: unzip it and run it, nothing to install. |
| `spacehound-desktop_<version>_x64-setup.exe` | **Desktop app** installer. Most people want this one. |
| `spacehound-desktop_<version>_x64.msi` | The same desktop app as an `.msi`, for managed PCs. |
| `SHA256SUMS.txt` | Checksums, to check a download: `(Get-FileHash .\<file>).Hash.ToLower()` in PowerShell. |

**Nothing else to install.** Both apps need only Windows 10 or 11, 64-bit. The desktop app draws its window with Microsoft's WebView2, which comes with Windows 11 and up-to-date Windows 10; if it is missing, the installer gets it from Microsoft.

> [!NOTE]
> The downloads are not code-signed yet, so Windows SmartScreen may say **"Windows protected your PC"** the first time.
> Click **More info**, then **Run anyway**. You can check the file against `SHA256SUMS.txt` first.

<details>
<summary><b>Build it from source instead</b></summary>

With [Rust](https://rustup.rs) 1.88 or newer and the Visual Studio C++ build tools (rustup offers to install them):

```powershell
# The terminal app, installed as the spacehound command in %USERPROFILE%\.cargo\bin
cargo install --locked --git https://github.com/mouabbi/spacehound spacehound

# Or clone the repository and run either app from it
git clone https://github.com/mouabbi/spacehound.git
cd spacehound
cargo run --release -p spacehound -- --demo
cargo run --release -p spacehound-desktop -- --demo
```

[CONTRIBUTING.md](CONTRIBUTING.md) has the full setup.
</details>

## Why

"C: is almost full" does not tell you what to do. spacehound measures your drive, sorts everything into categories, then goes further: it shows **which folder is really taking the space**, says **whether it is safe to remove and why**, and **clears it safely**, with the Recycle Bin as a safety net.

## Features

| Feature | What it does |
| --- | --- |
| **Finds the culprit** | Under every big folder it shows where the space actually is, following the biggest subfolder down: `└ mostly in app\node_modules\  31.2 GB · 77%  junk`. One key or click takes you there. |
| **Labels with reasons** | Each item is tagged `junk`, `unused`, `system` or `installed app`, or left as yours, with a one-line reason: *rebuilds with npm install*, *installer · not needed once installed*, *hibernation file · powercfg /h off (as administrator) removes it*. |
| **Last used** | Every item shows when it was last opened or changed, so a folder nobody has touched in two years stands out. A folder is dated by the newest change inside it, and an app's folder by when you last started the app. |
| **Every drive** | C:, your other internal drives and USB drives each get their own scan. |
| **Opens at once** | Each drive's last scan is kept, so the apps show it right away (*results from 2 hours ago · refreshing*) while a fresh scan runs. Nothing can be removed until the fresh scan is in. |
| **Search, sort, types** | Search any list by name, sort it by size, last used or name, and show only videos, archives, installers, disk images or folders. The desktop app also draws the list as a map of boxes sized by what they hold. |
| **Caches inside apps** | Finds the caches inside app folders and lists each under its app's name: *CapCut cache*, *Discord cache*, *npm cache*. The app stays; only its cache is cleared. |
| **System data explained** | Splits System data into its parts (page file, hibernation file, previous Windows, Windows Update cache, restore points and more), each with its size and the official way to shrink it. |
| **Developer quick wins** | Lists the project folders that rebuild (`node_modules`, `target`, `.venv`, build caches) biggest first, and the WSL and Docker disks with the steps to shrink them. |
| **Clears safely** | Caches and the Recycle Bin are cleared for good. Everything else goes to the Recycle Bin, so you can restore it, and spacehound reminds you that the space comes back once the bin is emptied. Nothing is removed until you confirm: a second keypress in the terminal, a dialog in the desktop app. |
| **Several at once** | Mark items in the terminal (`m`, then `x`) or tick them into the desktop app's basket, confirm once, and see how much space the drive got back. |
| **A next step everywhere** | Installed apps get an **Uninstall** button that opens their own uninstaller. Unreadable folders get **Restart as administrator**, and System data opens Storage Sense or Disk Cleanup. |
| **Terminal or window** | A keyboard-and-mouse terminal app, and a desktop app with an installer. Both use the same core and the same safety rules. |
| **English and French** | Both apps follow the Windows display language, or `--lang en` / `--lang fr`. The desktop app follows the Windows light or dark theme, or keeps your choice from Settings; the terminal app has `--light`. |
| **Small and quick** | The terminal app is one `.exe` with no runtime to install. Folders are measured in parallel. |
| **Scriptable** | `--plain` prints a text summary and `--json` prints it as JSON, for scripts and reports. |
| **Try it without risk** | `--demo` opens a made-up PC; `--dry-run` scans your real disk but only pretends to clear. |

## Terminal app

Unzip `spacehound-<version>-windows-x64.zip`, open a terminal in that folder and run `.\spacehound.exe`, or double-click it. To run it from anywhere as `spacehound`, put `spacehound.exe` in a folder on your `PATH`. It looks best in [Windows Terminal](https://aka.ms/terminal) and works in the classic console window too.

```powershell
spacehound              # scan your system drive and open the interactive view
spacehound --dry-run    # same, but clearing only pretends: nothing is deleted
spacehound --demo       # a made-up PC, to try the interface; reads and deletes nothing
spacehound --plain      # print a text summary and exit
spacehound --json       # print the summary as JSON and exit
spacehound --drives     # list the drives and exit
spacehound --drive D    # start on drive D: (its number, letter, label or any path on it)
spacehound --light      # colors for a light terminal background
spacehound --lang fr    # words in French (en for English); without it, the Windows language
spacehound --help       # show the options
spacehound --version    # show the version
```

### Keys

| Key | In the category list | In the list |
| --- | --- | --- |
| `↑` `↓` / `k` `j` | pick a category | move |
| `PgUp` `PgDn` / `Home` `End` | | move faster / jump to the top or bottom |
| `→` / `l` / `Enter` | look inside | open the folder |
| `←` / `h` / `Esc` | | go up a level |
| `g` | | jump to the culprit |
| `f` | show only junk and unused | show only junk and unused |
| `/` | | search names: type, `Enter` keeps it, `Esc` clears it |
| `s` | | sort by size, last used (oldest first) or name |
| `t` | | show one type only: videos, archives, installers, disk images or folders |
| `o` / `Space` | | show in Explorer |
| `Del` / `Backspace` / `d` | | move to the Recycle Bin, or delete for good in Caches and the Recycle Bin (press twice). A cache is deleted for good wherever it is opened from |
| `m` | | mark or unmark the item |
| `x` | remove everything marked (press twice) | remove everything marked (press twice) |
| `u` | | uninstall an installed app with its own uninstaller, or open *Settings › Apps* (press twice) |
| `s` / `n` | | open Storage Sense / Disk Cleanup, in System data's parts, on a part that names it |
| `a` | start again as administrator, when some folders could not be read (press twice) | the same |
| `c` | clear Caches or empty the Recycle Bin (press twice) | the same, while the list shows Caches or the Recycle Bin itself (not a folder inside) |
| `v` / `V` / `1`–`9` | next / previous / drive 1–9 | next / previous / drive 1–9 |
| `Tab` | switch panes | switch panes |
| `r` | rescan | rescan |
| `?` | show every key | show every key |
| `q` / `Ctrl+C` | quit | quit |

Drives are numbered as `spacehound --drives` lists them.

The mouse works too: the drive names, the disk meter, categories, rows, the breadcrumb and every action on screen are clickable, and the wheel scrolls.

At start and when you switch drives, the terminal app shows the drive's last scan at once (*results from 2 hours ago · refreshing*) and measures again behind it. Until the new scan is in, removing and clearing are refused. `r` always measures afresh.

On a light terminal background, start with `--light`. It is picked on its own when the terminal sets `COLORFGBG`; Windows Terminal does not, so there you need the flag.

## Desktop app

<p align="center">
  <img src="docs/screenshots/desktop.png" width="100%" alt="The spacehound desktop app on the demo PC, in its dark theme: the drives on the left, the disk bar and categories at the top, and Documents open with its biggest items, their labels and last-used dates, three of them ticked into the basket (3 items, 50.5 GB) with a Review and remove button.">
</p>

<p align="center">
  <img src="docs/screenshots/desktop-light.png" width="49%" alt="The desktop app in its light theme, showing Developer as a map of boxes sized by what each folder holds: Docker, Android, .android, .rustup, .cargo, .nuget and .gradle.">
  &nbsp;
  <img src="docs/screenshots/desktop-confirm.png" width="49%" alt="The desktop app asking before it removes anything: Remove 3 items, 50.5 GB? The dialog lists each item, says each goes to the Recycle Bin, and offers Cancel or Remove.">
</p>

Run the setup `.exe` and open **spacehound** from the Start menu. It shows the same scan as the terminal app, in a window. If its usual size does not fit your screen, it opens maximized. Click a drive on the left, then a category or a block of the disk bar. Click an item to see its details and actions; double-click a folder, or press **Open**, to look inside. Each item has **Show in Explorer**, folders also have **Open**, and when an item may be removed there is **Move to Recycle Bin** (or **Delete for good** in Caches and the Recycle Bin). The **Junk & unused** filter hides everything else, and the green button at the top clears everything that is safe to clear.

- Tick the box beside items, in any list, to put them in the basket under the list. **Review and remove** shows everything in it, where each item goes and the total, and after one confirmation removes them all and says how much free space the drive got back.
- Installed apps have an **Uninstall** button, which opens the app's own uninstaller (or *Settings › Apps*) after you confirm. Rescan once it is done.
- Selecting **System data** shows its parts instead of files, each with what it is and how to shrink it, and a button for Storage Sense or Disk Cleanup where they help.
- Selecting **Developer** shows the quick wins first: project folders that rebuild, to tick, and the WSL and Docker disks with **How to shrink**.
- When folders could not be read, the banner has **Restart as administrator**. After something goes to the Recycle Bin, a banner says how much is in it, with **Empty Recycle Bin**.
- Above every list, search by name, pick an order in **Sort** (size, last used or name) and click the chips to show only videos, archives, installers, disk images or folders. **Map** draws the list as boxes sized by what they hold; click a folder to open it.
- The first time it shows a drive, the app opens with that drive's last scan and an amber banner (*Results from 2 hours ago · refreshing*). Ticking and removing wait until the fresh scan is in.
- The gear opens **Settings**: the theme (*System* follows Windows, or *Light* or *Dark*) and the language (English or Français). Without a choice, the language follows Windows.
- A short tour explains the labels and what is never touched on first launch. The **?** button opens it again.
- Every removal opens a confirmation dialog first. *Cancel* has the focus.
- The **Dry run** checkbox makes removals only pretend, and a banner stays at the top while it is on. Started with `--dry-run`, dry run stays on for the whole session.
- To try it on the demo PC, run `& "$env:LOCALAPPDATA\spacehound\spacehound-desktop.exe" --demo` in PowerShell (that is where the setup `.exe` installs it).
- `↑` `↓` move through the list, `Home` `End` jump to the first or last item, and `Enter` opens one. `Ctrl+F` jumps to the search, and on the disk bar the arrow keys move between categories. Every button has a name for screen readers.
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
| System data | the page file, hibernation file, `Windows.old`, other accounts, Store apps, and everything not measured | no, Windows manages it: each part says how to shrink it |
| Caches | `%TEMP%`, npm, pip, Yarn, pnpm, NuGet and Go caches, browser caches, the caches inside apps (CapCut, Discord, VS Code and other Electron apps), shader caches, logs, crash dumps | **yes** |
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

### Caches inside apps

Before a scan starts, spacehound looks inside app folders in `AppData` for their cache folders: `Cache`, `Code Cache`, `GPUCache` and the like in Electron and Chromium apps, and their logs and crash reports. Each one becomes a Caches item named after its app (*CapCut cache*). The app's folder stays in Apps, measured without its caches, so nothing is counted twice; it is still dated by what changed inside them. Clearing a cache empties it and keeps the folder. Folders that hold your data (`Local Storage`, `IndexedDB`, cookies), source code, `.git`, links, installed programs and installer caches are never taken for caches.

### System data

System data is split into its parts: the page file, the hibernation file, the swap file, a previous Windows (`Windows.old`), upgrade leftovers, the Windows Update cache, restore points, the component store (`WinSxS`), other accounts, other system files, and what could not be measured. Each part shows its size, one line on what it is and the official way to shrink it, such as Storage Sense, Disk Cleanup or `powercfg /h off`. Restore points need administrator rights to measure, and the component store shares most of its files with Windows, so neither is given a size. spacehound removes none of it.

### Shrinking WSL and Docker disks

WSL distributions and Docker Desktop keep everything in one virtual disk file (`ext4.vhdx`, `docker_data.vhdx`). It grows as Linux or Docker writes and keeps its size when files inside are deleted, so deleting inside frees nothing on Windows until the file is compacted. Developer lists these disks with these steps; spacehound runs none of them for you.

**A WSL distribution**

1. Delete what you no longer need inside the distribution.
2. Run `wsl --shutdown` so the disk is not in use.
3. On WSL 2.0 or later, `wsl --manage <distro> --set-sparse true` gives space back on its own from then on.
4. Or compact the file in an administrator terminal: `diskpart`, then `select vdisk file="<path to ext4.vhdx>"`, `attach vdisk readonly`, `compact vdisk`, `detach vdisk`.
5. To remove the distribution and its disk for good: `wsl --unregister <distro>`.

**Docker Desktop**

1. Run `docker system prune` to remove stopped containers, unused networks, dangling images and build cache; add `-a` for every unused image.
2. Quit Docker Desktop, then run `wsl --shutdown`.
3. Compact the file with `diskpart` as above.
4. *Docker Desktop › Troubleshoot › Clean / Purge data* empties it completely.

### Culprits

For a folder, spacehound measures every subfolder once, then follows the biggest child down for as long as that child holds at least half of its parent. It stops at things that are one unit to you, like `node_modules` or a virtual disk, and ends at a single file if one file is most of the folder. When no one thing dominates, it shows the three biggest instead (*spread out*). Sizes measured along the way are reused, so opening those folders afterwards is instant.

## Safety

spacehound deletes files, so the rules are strict. Both apps share them, because they live in the core.

**What it removes, and how**

- **Caches and Recycle Bin items** are deleted for good. Apps rebuild caches when they need them. Files an app is still using are left alone. A cache inside an app is emptied and its folder kept, wherever it is opened from.
- **Everything else** goes to the Recycle Bin, the same way Explorer's Delete does, so you can restore it. If Windows would have to delete something for good (for example, too big for the bin), it asks first. The space comes back once the bin is emptied, and both apps say so.
- Every removal needs a second keypress or a click in a confirmation dialog, and every item is checked again right before it is removed. Removing several items at once confirms once for all, with each item listed.
- While the apps show a drive's last scan from an earlier run, nothing can be removed or cleared: they wait for the fresh scan, so nothing is removed on the strength of old sizes.

**What it opens, and only when you ask**

- An installed app's own uninstaller, or *Settings › Apps*, after you confirm. The uninstaller asks you again before it removes anything.
- Storage Sense and Disk Cleanup, from the parts of System data they can shrink.
- spacehound itself as administrator, when some folders could not be read. Windows asks first. In `--demo` these only say what they would open.

**What it never removes**

- System data, and anything inside `C:\Windows`, `ProgramData\Microsoft` or Store app data (`AppData\Local\Packages`).
- Anything inside these sealed folders, or the folders themselves: `.ssh` and `.gnupg` (also `%APPDATA%\gnupg`), the profile folders of Chrome, Edge, Brave, Vivaldi, Chromium and Opera, Firefox's `Mozilla` folder in `AppData\Roaming`, and the `Microsoft` folders in `AppData\Local` and `AppData\Roaming`. The one exception is a cache folder spacehound clears on its own inside them (the browsers' `Cache` and `Code Cache`, Windows' `INetCache`).
- Your `AppData` folder itself. Leftover folders of uninstalled apps inside `AppData\Local` and `AppData\Roaming` can still be moved to the Recycle Bin after you confirm, so look before you remove.
- Installed programs and Store apps: `Program Files`, `Program Files (x86)`, `WindowsApps` and similar folders, **on every drive**. Uninstall them in *Settings › Apps*.
- Apps installed elsewhere, such as in `AppData` (CapCut, Discord and the like), and any folder that holds one. spacehound finds them in Windows' list of installed programs. Uninstall them with their own uninstaller (the **Uninstall** button, or `u` in the terminal) or in *Settings › Apps*. Their cache folders can still be cleared.
- WSL and Docker disks. Developer lists them with the steps to shrink them, but spacehound never shrinks or deletes them.
- Installer caches (`Package Cache`), which programs need to repair or uninstall themselves.
- Folders a tool manages: Docker's disk, Scoop apps, rustup toolchains and programs installed in `AppData\Local\Programs`. The reason says what to use instead.
- The folders the scan starts from, such as Documents or Downloads themselves, and any folder above them or above a protected folder. It only removes items inside them.
- Other accounts' Recycle Bins. Only your own is ever emptied, even when you run as administrator.
- Anything reached through a junction or symbolic link. Links are never followed, so nothing is counted twice or deleted through a link.
- Names ending in a dot or a space, which Windows would read as a different name.
- Anything on a read-only drive, or on a drive that holds another Windows install.

`--dry-run` and `--demo` never touch the disk.

spacehound makes no network requests of its own: it sends no telemetry and does not check for updates. The desktop app's window is only allowed to talk to the app itself.

On your PC, it reads (and never changes) Windows' list of installed programs and their uninstall commands, the Start menu's record of when each program was last started, to label and date app folders, and the list of WSL distributions, to find their disks. It keeps a few small files of its own in `%LOCALAPPDATA%\spacehound`: `scans.json`, which keeps how long the last scan of each drive took and how much it measured; one `scan-<volume serial>.json` per drive with that drive's last finished scan (sizes, and the names and paths of its biggest items), so the apps can open with it at once; and, for the desktop app, `settings.json` with the theme, the language and whether the tour was seen. Deleting them is safe: spacehound just starts afresh.

## FAQ

<details>
<summary><b>Is it safe to use?</b></summary>

It is built to be careful: only caches and the Recycle Bin are deleted for good, everything else goes to the Recycle Bin, and every removal asks first. See [Safety](#safety) for the full list of what it will not touch. If you want to look first, start with `--dry-run`.
</details>

<details>
<summary><b>Why is System data so big?</b></summary>

System data is everything the drive reports as used that spacehound did not measure or that Windows manages: Windows itself, the page file, the hibernation file, restore points, other accounts and folders your account cannot read. Select it to see its parts and their sizes, each with the official way to shrink it, for example `powercfg /h off` for the hibernation file, and a button for Storage Sense or Disk Cleanup where they help. See [System data](#system-data).
</details>

<details>
<summary><b>Do I need to run it as administrator?</b></summary>

No. Run it as yourself. Running as administrator only lets it measure folders your account cannot read, so less ends up in System data. When some folders could not be read, press `a` in the terminal or **Restart as administrator** in the desktop app to start it again that way. The safety rules are the same either way.
</details>

<details>
<summary><b>Does it work on other drives and USB sticks?</b></summary>

Yes. Every internal drive, USB stick and memory card gets its own scan. In the terminal app, press `v` or `1`–`9`, or start with `--drive D`. In the desktop app, click the drive on the left. Read-only drives and drives that hold another Windows install are shown, but nothing on them can be removed.
</details>

<details>
<summary><b>Why does Windows warn me when I install it?</b></summary>

The installers are not code-signed yet, so SmartScreen does not recognize them. See [Download](#download) for what to click and how to check the checksum.
</details>

<details>
<summary><b>How is the desktop app different from the terminal app?</b></summary>

They show the same scan, categories, labels and culprits, and follow the same safety rules. The terminal app is a single `.exe` that runs in any terminal and adds `--plain`, `--json` and `--drives` for scripts. The desktop app has an installer, a window, a map view, a light theme that follows Windows, and confirmation dialogs instead of a second keypress.
</details>

## Uninstall

- **Desktop app:** *Settings › Apps › Installed apps › spacehound › Uninstall*.
- **Terminal app:** delete `spacehound.exe`.
- Both keep a few small files in `%LOCALAPPDATA%\spacehound`: the last scan of each drive and the desktop app's settings. Delete that folder too to leave nothing behind.

## Roadmap

- **History and restore:** a list of everything spacehound removed, with *Put back* for what is still in the Recycle Bin.
- **Watching in the background**, off unless you turn it on: a tray icon, an alert when a drive is 90% full, and a monthly reminder.
- **One installer for both apps**, adding the `spacehound` command to your `PATH`.
- **winget and Scoop** packages, and code-signed downloads.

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
    apps.rs        installed apps outside Program Files, and their uninstallers
    appcaches.rs   the caches inside app folders
    system_data.rs what System data is made of, and how to shrink each part
    developer.rs   project folders that rebuild, WSL and Docker disks
    launches.rs    when each program was last started
    history.rs     how long the last scan of each drive took
    saved.rs       each drive's last finished scan, to open with at once
    i18n.rs        English and French words (the catalogs are in i18n/)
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
    launch.rs      opening uninstallers, Settings and spacehound as administrator
  desktop/         the desktop app (Tauri)
    src/           the Rust side, calling into core
      main.rs      the commands the window may call
      engine.rs    state and actions, mirroring the terminal app
      engine/      the view the window draws, the basket, search and sort
      shell.rs     opening uninstallers, Settings and spacehound as administrator
      settings.rs  the theme, language and tour, kept between runs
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
