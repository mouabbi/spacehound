# Safety

spacehound deletes files, so the rules are strict. They live in `spacehound-core`, so the terminal and desktop apps share them.

## What it removes, and how

- **Caches and Recycle Bin items** are deleted for good: apps rebuild caches. Files in use are left alone. A cache inside an app is emptied and its folder kept, wherever it is opened from.
- **Everything else** goes to the Recycle Bin, like Explorer's Delete, so you can restore it. If Windows would have to delete something for good (too big for the bin), it asks first. A path longer than 260 characters cannot go to the bin; spacehound says so and leaves it. The space comes back once the bin is emptied; both apps say so.
- Every removal needs a second keypress or a confirmation dialog, and every item is **checked again right before** it is removed. Removing several items confirms once, with each item listed.
- While a drive's last scan from an earlier run is on screen, nothing can be removed or cleared until the fresh scan is in.
- `--dry-run` and `--demo` never touch the disk.

## What it opens, only when you ask

- An installed app's own uninstaller, or *Settings › Apps*, after you confirm. The uninstaller asks again.
- Storage Sense and Disk Cleanup, from the System data parts they can shrink.
- spacehound itself as administrator, when folders could not be read. Windows asks first.
- In `--demo` these only say what they would open.

## What it never removes

- System data, and anything inside `C:\Windows`, `ProgramData\Microsoft` or Store app data (`AppData\Local\Packages`).
- **Sealed folders**, and anything inside them: `.ssh`, `.gnupg` (and `%APPDATA%\gnupg`), the profile folders of Chrome, Edge, Brave, Vivaldi, Chromium and Opera, Firefox's `Mozilla` folder in `AppData\Roaming`, and the `Microsoft` folders in `AppData\Local` and `AppData\Roaming`. Only exception: cache folders spacehound clears on its own inside them (the browsers' `Cache` and `Code Cache`, Windows' `INetCache`).
- Your `AppData` folder itself. Leftover folders of uninstalled apps in `AppData\Local` and `AppData\Roaming` can still go to the Recycle Bin after you confirm, so look first.
- Installed programs and Store apps: `Program Files`, `Program Files (x86)`, `WindowsApps` and similar, **on every drive**. Uninstall them in *Settings › Apps*.
- Apps installed elsewhere (CapCut, Discord in `AppData`), found in Windows' list of installed programs, and any folder holding one. Use **Uninstall** / `u` or *Settings › Apps*. Their caches can still be cleared.
- WSL and Docker disks. Developer lists them with the steps to shrink them; spacehound never shrinks or deletes them.
- Installer caches (`Package Cache`), which programs need to repair or uninstall themselves.
- Folders a tool manages: Docker's disk, Scoop apps, rustup toolchains, programs in `AppData\Local\Programs`. The reason says what to use instead.
- The folders a scan starts from (Documents, Downloads…), and any folder above them or above a protected folder. Only items inside them.
- Other accounts' Recycle Bins, even as administrator.
- Anything reached through a junction or symbolic link. Links are never followed, so nothing is counted twice or deleted through a link. If a folder above an item cannot be checked, the item stays.
- Paths that go up with `..` or use a device form (`\\.\`, `\\?\GLOBALROOT`), which could point somewhere other than they seem.
- Names ending in a dot or a space, which Windows would read as a different name.
- Anything on a read-only drive, or on a drive that holds another Windows install.
- **What you asked to always keep**, anything inside it, and any folder holding it. The list is read again right before each removal, so what one app keeps, the other leaves alone too. If the list is there but cannot be read, nothing at all is removed until it is repaired or deleted. Things are kept by path: a folder you move, or a drive that comes back under another letter, is no longer covered.

## Privacy and files it keeps

- No network requests of its own: no telemetry, no update checks. The programs it opens (Explorer, Disk Cleanup, `MsiExec.exe`) are started from the Windows folder by full path, never found through the PATH. The desktop window may only talk to the app itself.
- It reads, never changes: Windows' list of installed programs and their uninstall commands, the Start menu's record of when programs last started, and the list of WSL distributions.
- It keeps small files in `%LOCALAPPDATA%\spacehound`: `scans.json` (how long each drive's last scan took and how much it measured), `scan-<volume serial>.json` per drive (its last finished scan: sizes, names and paths of its biggest items), `before-<volume serial>.json` per drive (at most two earlier scans, to say what grew), `keep.json` (the paths you asked to always keep) and, for the desktop app, `settings.json` (theme, language, tour seen). Your own changes to the last two are saved in a dry run too. The desktop app's WebView2 data is in `%LOCALAPPDATA%\io.github.mouabbi.spacehound`. Deleting either folder is safe, but forgets what you asked to always keep.

## Rules for code changes

A bug here can cost someone their work. These must stay true (the code-level version is in [AGENTS.md](../AGENTS.md#deletion-safety-invariants)):

1. Nothing is removed without a second confirmation.
2. Only caches and Recycle Bin items are deleted for good; everything else goes to the Recycle Bin, and Windows asks before deleting for good.
3. Every item is checked again at the moment it is removed: inside the category's folders, not protected, not taking anything protected with it.
4. Never follow or delete through a junction or symbolic link; what cannot be checked is not removed.
5. Leave names ending in a dot or a space, and paths with `..` or device forms, alone.
6. Protected places, and what the person asked to always keep, are never removed (the list above). A keep list that cannot be read refuses everything and is never written over.
7. Only this account's Recycle Bin.
8. `--dry-run` and `--demo` never touch the disk.
9. Labels stay conservative: when unsure, leave an item unlabelled rather than `junk`.

The checks live in `crates/core/src/browse.rs`, `clean.rs`, `kept.rs`, `recycle.rs`, `layout.rs` and `sys.rs`. A change touching them or any delete command:

- adds tests showing the unsafe case is **refused**, not only that the safe case works;
- tests only use folders they create under `std::env::temp_dir()` (`test_util` in `crates/core/src/lib.rs`) and clean up;
- never runs spacehound on real folders except with `--demo` or `--dry-run`;
- says so in the pull request, which gets the `safety` label and extra review.

Found a way to make spacehound delete something it should not? Report it privately: [SECURITY.md](../SECURITY.md).
