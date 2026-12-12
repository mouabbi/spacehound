<div align="center">

<img src="crates/desktop/icons/128x128.png" width="88" height="88" alt="spacehound icon">

# spacehound

**Windows-friendly disk cleanup — see what's filling your drive, spot the real culprit, and clear what's safe.**

*Built in Rust for Windows 10 & 11. Native Recycle Bin, zero runtime to install, zero telemetry.*

[![Created by @mouabbi](https://img.shields.io/badge/created%20by-@mouabbi-181717?logo=github)](https://github.com/mouabbi)
[![CI](https://github.com/mouabbi/spacehound/actions/workflows/ci.yml/badge.svg)](https://github.com/mouabbi/spacehound/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/mouabbi/spacehound?include_prereleases&label=release&color=4ade80)](https://github.com/mouabbi/spacehound/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Windows 10 | 11](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D6?logo=windows&logoColor=white)

<br>

<img src="docs/screenshots/desktop.png" width="100%" alt="spacehound desktop app showing C: at 84% full, categories, Documents items with labels and last-used dates, and three items ticked in the cleanup basket.">

</div>

## Why

When `C:` turns red, Windows tells you it's full — not what's eating it, or what won't break your PC if you remove it.

- **Finds the real culprit:** Follows the biggest subfolder down so `app\node_modules\  31.2 GB · junk` stands out in one glance.
- **Labels with reasons:** Marks `junk`, `unused`, `system`, or `installed app`, with why (*rebuilds with npm install*) and when it was last used.
- **Explains System data:** Breaks down hibernation, page file, `Windows.old`, and update caches with the official Windows way to shrink each one.
- **Clears safely:** Caches and the Recycle Bin are deleted for good; everything else goes to the Recycle Bin, always after you confirm.
- **Desktop or terminal:** Same Rust core, English & French, every drive, `--plain` / `--json` for scripts, plus `--demo` and `--dry-run` to try without risk.

## Download

Grab the [latest release](https://github.com/mouabbi/spacehound/releases/latest):

| File | What it is |
| --- | --- |
| `spacehound-desktop_<version>_x64-setup.exe` | **Desktop app** installer (most users). |
| `spacehound-desktop_<version>_x64.msi` | **Desktop app** `.msi` for managed PCs. |
| `spacehound-<version>-windows-x64.zip` | **Terminal app** — single `spacehound.exe`, portable. |
| `SHA256SUMS.txt` | Checksums: `(Get-FileHash .\<file>).Hash.ToLower()` |

Needs only Windows 10 or 11 (64-bit) — no Visual C++ runtime. The desktop app uses WebView2 (already on Windows 11 and current Windows 10; fetched by the installer if missing).

> [!NOTE]
> Builds are not code-signed yet, so SmartScreen may say **"Windows protected your PC"**.
> Click **More info → Run anyway**, or verify the hash against `SHA256SUMS.txt` first.

From source (Rust 1.88+ & Visual Studio C++ build tools): `cargo install --locked --git https://github.com/mouabbi/spacehound spacehound`

## Desktop & Terminal

<p align="center">
  <img src="docs/screenshots/desktop-light.png" width="49%" alt="Desktop app in light theme showing Developer folders as a proportional treemap.">
  &nbsp;
  <img src="docs/screenshots/desktop-confirm.png" width="49%" alt="Desktop confirmation dialog listing three items going to the Recycle Bin.">
</p>

Open **spacehound** from the Start menu, pick a drive, filter by **Junk & unused**, tick items into the basket, or click **Clear caches & Recycle Bin**. Switch between list and treemap, search, or sort by size or last used.

### Terminal app

<p align="center">
  <img src="docs/screenshots/terminal.png" width="100%" alt="spacehound terminal app showing dot-matrix disk meter, categories, and Documents items with labels.">
</p>

```powershell
spacehound --demo       # try on a made-up PC (reads & deletes nothing)
spacehound --dry-run    # scan your real disk; removals only pretend
spacehound              # scan & clear interactively (always asks first)
spacehound --drive D    # start on drive D:
spacehound --json       # JSON summary for scripts
```

Press `?` for all keys. Full guide, keys, categories, labels, and WSL/Docker shrink steps: **[docs/USAGE.md](docs/USAGE.md)**.

## Safety

- **Recycle Bin first:** Only caches and the Recycle Bin are deleted for good; everything else moves to your Recycle Bin.
- **Double confirmation:** Every removal requires a confirmation dialog or second keypress, and every path is re-checked right before acting.
- **Off-limits by design:** Never removes Windows, installed apps, Store apps, `AppData` itself, `.ssh`, `.gnupg`, browser profiles, WSL/Docker disks, or other users' Recycle Bins.
- **No links, no network:** Junctions and symlinks are never followed, and spacehound makes zero network requests.

Full rules: **[docs/SAFETY.md](docs/SAFETY.md)** · Report a safety bug privately: **[SECURITY.md](SECURITY.md)**.

## Uninstall

- **Desktop:** *Settings › Apps › Installed apps › spacehound › Uninstall*. **Terminal:** delete `spacehound.exe`.
- Optional cleanup: delete `%LOCALAPPDATA%\spacehound` (saved scans, settings) and `%LOCALAPPDATA%\io.github.mouabbi.spacehound` (WebView2 data).

## Contributing & License

Ideas, label rules, bug reports, and PRs are welcome — see [CONTRIBUTING.md](CONTRIBUTING.md), [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [CHANGELOG.md](CHANGELOG.md), and our [Code of Conduct](CODE_OF_CONDUCT.md).

Design, labels, and safety model adapted from [fix-storage](https://github.com/govijr/fix-storage) (MIT). Released under the [MIT License](LICENSE).
