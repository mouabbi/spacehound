# Using spacehound

[Terminal app](#terminal-app) · [Desktop app](#desktop-app) · [How it works](#how-it-works) · [FAQ](#faq)

Safety rules: [SAFETY.md](SAFETY.md). Shrinking WSL and Docker disks: [below](#shrinking-wsl-and-docker-disks).

## Terminal app

Unzip `spacehound-<version>-windows-x64.zip` and run `.\spacehound.exe` (or double-click it). Put it in a folder on your `PATH` to run it as `spacehound`. Best in [Windows Terminal](https://aka.ms/terminal); the classic console works too.

```powershell
spacehound              # scan the system drive, open the interactive view
spacehound --dry-run    # same, but clearing only pretends
spacehound --demo       # a made-up PC: reads and deletes nothing
spacehound --plain      # print a text summary and exit
spacehound --json       # print the summary as JSON and exit
spacehound --drives     # list the drives and exit
spacehound --drive D    # start on drive D: (number, letter, label or a path on it)
spacehound --light      # colours for a light terminal background
spacehound --lang fr    # French (en for English); default: the Windows language
spacehound --help       # the options
spacehound --version    # the version
```

### Keys

| Key | Category list | Item list |
| --- | --- | --- |
| `↑` `↓` / `k` `j` | pick a category | move |
| `PgUp` `PgDn` / `Home` `End` | | move faster / top or bottom |
| `→` / `l` / `Enter` | look inside | open the folder |
| `←` / `h` / `Esc` | | up a level |
| `g` | | jump to the culprit |
| `f` | only junk and unused | only junk and unused |
| `b` | the largest files of the drive, or back | the same |
| `/` | | search names: type, `Enter` keeps it, `Esc` clears it |
| `s` | | sort by size, last used (oldest first) or name |
| `t` | | one type only: videos, archives, installers, disk images or folders |
| `o` / `Space` | | show in Explorer |
| `Del` / `Backspace` / `d` | | to the Recycle Bin, or delete for good in Caches and the Recycle Bin (press twice). A cache is deleted for good wherever it is opened from |
| `m` | | mark or unmark |
| `x` | remove everything marked (press twice) | the same |
| `p` | | always keep this item; press twice to stop keeping it |
| `u` | | uninstall an installed app with its own uninstaller, or open *Settings › Apps* (press twice) |
| `s` / `n` | | in System data's parts: open Storage Sense / Disk Cleanup, on a part that names it |
| `a` | restart as administrator when folders could not be read (press twice) | the same |
| `c` | clear Caches or empty the Recycle Bin (press twice) | the same, while the list shows Caches or the Recycle Bin itself |
| `v` / `V` / `1`–`9` | next / previous / drive 1–9 | the same |
| `Tab` | switch panes | switch panes |
| `r` | rescan | rescan |
| `?` | every key | every key |
| `q` / `Ctrl+C` | quit | quit |

- Drives are numbered as `spacehound --drives` lists them.
- The mouse works: drive names, the disk meter, categories, rows, the breadcrumb and every on-screen action are clickable; the wheel scrolls.
- At start and on a drive switch, the drive's last scan shows at once (*results from 2 hours ago · refreshing*) while it measures again. Removing and clearing are refused until the new scan is in. `r` always measures afresh.
- `--light` is picked automatically when the terminal sets `COLORFGBG`. Windows Terminal does not, so pass the flag there.

## Desktop app

Run the setup `.exe` and open **spacehound** from the Start menu. Same scan as the terminal app, in a window (maximized if its usual size does not fit).

<p align="center">
  <img src="screenshots/desktop-light.png" width="49%" alt="The desktop app in its light theme, showing Developer as a map of boxes sized by what each folder holds: Docker, Android, .android, .rustup, .cargo, .nuget and .gradle.">
  &nbsp;
  <img src="screenshots/desktop-confirm.png" width="49%" alt="The desktop app asking before it removes anything: Remove 3 items, 50.5 GB? The dialog lists each item, says each goes to the Recycle Bin, and offers Cancel or Remove.">
</p>

- Click a drive on the left, then a category or a block of the disk bar. Click an item for its details and actions; double-click a folder, or press **Open**, to look inside.
- Actions: **Show in Explorer**, **Open** (folders), **Move to Recycle Bin**, or **Delete for good** in Caches and the Recycle Bin. **Junk & unused** hides everything else; the green button at the top clears everything safe to clear.
- Tick items in any list to put them in the basket. **Review and remove** lists each item, where it goes and the total, removes them after one confirmation, and says how much space came back.
- **Always keep** on an item: spacehound will not remove it, what is in it, or a folder holding it. The list is under **Settings**, with **Stop keeping** for each.
- **Largest files**, under the categories: the 150 biggest files of the drive, from every category. Each follows its own category's rules: Windows' files stay, a cache file is deleted for good, yours go to the Recycle Bin.
- Installed apps have **Uninstall**: their own uninstaller (or *Settings › Apps*) after you confirm. Rescan once it is done.
- **System data** shows its parts, each with what it is and how to shrink it, and a Storage Sense or Disk Cleanup button where they help.
- **Developer** shows quick wins first: project folders that rebuild, to tick, and WSL and Docker disks with **How to shrink**.
- Banners: **Restart as administrator** when folders could not be read; after removing, how much is in the Recycle Bin, with **Empty Recycle Bin**.
- Above every list: search by name, **Sort** (size, last used, name), type chips (videos, archives, installers, disk images, folders). **Map** draws the list as boxes sized by what they hold.
- A drive's last scan shows first with an amber banner (*Results from 2 hours ago · refreshing*); ticking and removing wait for the fresh scan.
- The gear opens **Settings**: theme (*System*, *Light*, *Dark*), language (English, Français; default: Windows) and what is always kept.
- A short tour on first launch explains the labels and what is never touched; **?** opens it again.
- Every removal opens a confirmation dialog; *Cancel* has the focus.
- **Dry run** makes removals pretend, with a banner while it is on. Started with `--dry-run`, it stays on all session.
- Demo PC: `& "$env:LOCALAPPDATA\spacehound\spacehound-desktop.exe" --demo` (where the setup `.exe` installs it; the `.msi` installs to `C:\Program Files\spacehound`).
- Keyboard: `↑` `↓` move, `Home` `End` jump, `Enter` opens, `Ctrl+F` searches, arrow keys move between categories on the disk bar, `Backspace` or `Alt+←` goes up a folder. (In the terminal app `Backspace` removes; use `←` or `Esc` there.) Every button has a screen-reader name.

## How it works

### Sizes

The headline and disk meter use the drive's own usage figures; categories come from measuring files. Whatever the drive reports as used beyond what was measured (Windows, restore points, unreadable folders) is *System data*.

### Categories

| Category | What counts | Clearable |
| --- | --- | --- |
| Apps | Program Files, ProgramData, AppData, game libraries at the top of the drive | no, review first |
| Developer | `.cargo`, `.rustup`, `.nuget`, `.gradle`, Android SDK, Docker, npm globals, dot-folders in your home | no, review first |
| Photos / Videos / Music | your Pictures, Videos and Music folders | no, yours |
| Documents | Documents, Desktop, Downloads, OneDrive, the rest of your home, other top-level folders | no, review first |
| System data | page file, hibernation file, `Windows.old`, other accounts, Store apps, everything not measured | no: each part says how to shrink it |
| Caches | `%TEMP%`; npm, pip, Yarn, pnpm, NuGet and Go caches; browser caches; caches inside apps (CapCut, Discord, VS Code, other Electron apps); shader caches; logs; crash dumps | **yes** |
| Recycle Bin | your own Recycle Bin on the drive, by original name | **yes** |

### Labels

| Label | Meaning | Examples |
| --- | --- | --- |
| `junk` | Rebuilds itself or is a leftover; removing it loses nothing. | `node_modules`, `.next`, `__pycache__`, `.vs`, installers (`.msi`, `.iso` and similar anywhere; `*setup*.exe`, `*install*.exe` in Downloads), caches, the Recycle Bin |
| `unused` | Probably not needed; your call. | build output (`target`, `dist`, `build`, `out`, `obj`), `.venv`, archives in Downloads, screenshots and recordings older than two weeks, iPhone backups, anything untouched for a year |
| `system` | A tool manages it; removing it by hand breaks the tool. The reason says what to use instead. | installed programs, Docker and WSL disks, Ollama models, Scoop, rustup toolchains, the page file |
| `installed app` | Installed outside `Program Files`, found in Windows' list of installed programs. Uninstall it; its caches can still be cleared. (Terminal: `app`.) | CapCut or Discord in `AppData` |
| `kept` | You asked to always keep it. | |
| *(none)* | Yours and in use. | everything else |

The rules are in [`crates/core/src/classify.rs`](../crates/core/src/classify.rs), deliberately conservative. New patterns are welcome.

### Dates

- A file shows when it was last changed, or last opened if Windows records that (it can be turned off; then only changes count).
- A folder shows the newest change anywhere inside it, never its own date.
- An app's folder also counts when a program in it was last started, from the Start menu's record (*app opened 3 days ago*).
- By date alone, `unused` needs a year without being opened or changed. A folder not yet measured is never called unused by its own date.

### Progress

Both apps show what was measured out of roughly what the drive uses, and the time taken. From a drive's second scan on, they estimate time left from the last scan. No percent: a few big files measure fast, millions of small ones slowly.

### What grew

Each finished scan is compared with the newest earlier one that is at least a day old, so scanning twice in a row does not hide what grew over the week. Both apps say how much more or less the drive uses than then, and which categories changed most; an open item says it for itself. Nothing is said about an item only one of the two scans lists. When they could not read the same folders (one ran as administrator), only the drive's total is compared. The first comparison comes with the first scan a day after another.

### Caches inside apps

Before a scan, spacehound looks in `AppData` app folders for caches: `Cache`, `Code Cache`, `GPUCache` and the like in Electron and Chromium apps, plus their logs and crash reports. Each becomes a Caches item named after its app (*CapCut cache*). The app's folder stays in Apps, measured without its caches (nothing counted twice) but still dated by them. Clearing a cache empties it and keeps the folder. Never taken for caches: data folders (`Local Storage`, `IndexedDB`, cookies), source code, `.git`, links, installed programs, installer caches.

### System data

Split into parts: page file, hibernation file, swap file, previous Windows (`Windows.old`), upgrade leftovers, Windows Update cache, restore points, component store (`WinSxS`), other accounts, other system files, and what could not be measured. Each shows its size, what it is and the official way to shrink it (Storage Sense, Disk Cleanup, `powercfg /h off`). Restore points need administrator rights to measure and `WinSxS` shares most files with Windows, so neither gets a size. spacehound removes none of it.

### Culprits

For a folder, spacehound measures every subfolder once, then follows the biggest child down while it holds at least half its parent. It stops at things that are one unit to you (`node_modules`, a virtual disk) and ends at a single file if one file is most of the folder. When nothing dominates it shows the three biggest (*spread out*). Sizes measured on the way are reused, so opening those folders is instant.

### Shrinking WSL and Docker disks

WSL and Docker keep everything in one `.vhdx` file that never shrinks on its own. Developer lists them; these steps are yours to run.

**WSL** (`ext4.vhdx`): delete what you no longer need inside the distribution, then `wsl --shutdown`.

- WSL 2.0+: `wsl --manage <distro> --set-sparse true` gives space back on its own from then on.
- Or compact it in an administrator terminal: `diskpart`, then `select vdisk file="<path to ext4.vhdx>"`, `attach vdisk readonly`, `compact vdisk`, `detach vdisk`.
- Remove a distribution and its disk for good: `wsl --unregister <distro>`.

**Docker Desktop** (`docker_data.vhdx`): `docker system prune` (add `-a` for every unused image), quit Docker Desktop, `wsl --shutdown`, then compact with `diskpart` as above. *Troubleshoot › Clean / Purge data* empties it completely.

## FAQ

**Is it safe?** Only caches and the Recycle Bin are deleted for good; everything else goes to the Recycle Bin, and every removal asks first. See [SAFETY.md](SAFETY.md). To look first, use `--dry-run`.

**Why is System data so big?** It is everything the drive reports as used that spacehound did not measure or Windows manages: Windows, page file, hibernation file, restore points, other accounts, unreadable folders. Select it to see its parts, each with the official way to shrink it.

**Do I need administrator rights?** No. As administrator it can measure folders your account cannot read, so less lands in System data. Press `a` (terminal) or **Restart as administrator** (desktop) when prompted. The safety rules are the same.

**Other drives and USB sticks?** Yes, each gets its own scan: `v`, `1`–`9` or `--drive D` in the terminal; click the drive in the desktop app. Read-only drives and drives holding another Windows install are shown, but nothing on them can be removed.

**Why does Windows warn me when I install it?** The downloads are not code-signed yet. See [Download](../README.md#download).

**Terminal or desktop?** Same scan, categories, labels, culprits and safety rules. The terminal app is one `.exe` with `--plain`, `--json` and `--drives` for scripts. The desktop app has an installer, a window, a map view, a light theme that follows Windows, and confirmation dialogs instead of a second keypress.
