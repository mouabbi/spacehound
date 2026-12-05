# Contributing to spacehound

Thanks for wanting to help. Bug reports, ideas, new label rules, fixes and docs
are all welcome, and you do not need to be a Rust expert to start.

By taking part you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Ways to help

- **Report a bug** or **suggest an idea** with the [issue forms](https://github.com/mouabbi/spacehound/issues/new/choose).
- **Teach spacehound a new folder.** Most label rules are a line or two in
  [`crates/core/src/classify.rs`](crates/core/src/classify.rs): a cache it does
  not know yet, a build folder, a tool that manages its own files.
- **Pick up an issue** labelled
  [`good first issue`](https://github.com/mouabbi/spacehound/labels/good%20first%20issue)
  or [`help wanted`](https://github.com/mouabbi/spacehound/labels/help%20wanted).
  Leave a comment so others know you are on it.
- **Improve the docs**: if something confused you, it will confuse the next person too.

For a bigger change, please open an issue first so we can agree on the idea
before you spend time on code.

## What you need

spacehound is a Windows app, so you need Windows 10 or 11 (64-bit).

- **Rust**, installed with [rustup](https://rustup.rs). The stable version is fine.
- **Visual Studio Build Tools** with the **Desktop development with C++** workload
  ([download](https://visualstudio.microsoft.com/visual-cpp-build-tools/)). Rust
  needs its linker on Windows. rustup offers to install it for you.
- **WebView2 Runtime**, only for the desktop app. It is already installed on
  Windows 11 and on most up-to-date Windows 10 PCs; if not, get it from
  [Microsoft](https://developer.microsoft.com/microsoft-edge/webview2/).
- **Node.js**, only if you want to build the desktop installers yourself. Normal
  development does not need it.

## Build, test and run

```powershell
git clone https://github.com/mouabbi/spacehound.git
cd spacehound

cargo build                                  # the core and the terminal app
cargo test --workspace                       # all tests, including the desktop crate
cargo run -p spacehound -- --demo            # the terminal app on a made-up PC
cargo run -p spacehound-desktop -- --demo    # the desktop app on a made-up PC
```

Plain `cargo build` and `cargo test` skip the desktop crate, because it is much
slower to compile. Add `-p spacehound-desktop` or `--workspace` to include it.

Use `--demo` or `--dry-run` while you work. `--demo` reads and deletes nothing;
`--dry-run` scans your real disk but clearing only pretends.

Before you open a pull request, run the same checks as CI:

```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

> [!TIP]
> Build output can take a few GB. If your C: drive is tight, create
> `.cargo/config.toml` in the repository (it is ignored by git) with:
>
> ```toml
> [build]
> target-dir = "D:/spacehound-target"
> ```

## How the code is laid out

```
crates/
  core/      spacehound-core: scanning, labels, culprits and safe removal.
             Knows nothing about the screen.
  cli/       spacehound: the terminal app (ratatui).
  desktop/   spacehound-desktop: the desktop app (Tauri). The Rust side calls
             into core; the window is plain HTML, CSS and JavaScript in ui/.
```

The [README](README.md#development) lists what each file in `core` and `cli` does.
Anything both apps need belongs in `core`, so a fix reaches both at once.

## Deletion safety

spacehound deletes files on other people's computers. A bug here can cost
someone their work, so changes to anything that removes files are held to a
higher bar. These rules must stay true:

1. **Nothing is removed without a second confirmation** from the user.
2. **Only caches and Recycle Bin items are deleted for good.** Everything else
   goes to the Recycle Bin, where it can be restored. If Windows would have to
   delete something for good (too big for the bin), ask first.
3. **Check again right before deleting.** Whatever the scan said, every item is
   checked once more at the moment it is removed: that it is inside the
   category's folders, not protected, and would not take anything protected with it.
4. **Never follow or delete through a junction or symbolic link.** An item
   reached through a link is skipped.
5. **Leave names ending in a dot or a space alone.** Windows drops those
   characters when it reads a path, so `backup ` would act on `backup`.
6. **Protected places are never removed**: System data, `C:\Windows`, installed
   programs, Store app data, AppData, browser profiles, `.ssh`, the top-level
   folders the scan measures, and anything outside them.
7. **Only this account's Recycle Bin.** Other accounts' bins are never touched.
8. **`--dry-run` and `--demo` never touch the disk.**
9. **Labels stay conservative.** When unsure, leave an item unlabelled rather
   than calling it `junk`.

The checks live in `crates/core/src/browse.rs`, `clean.rs`, `recycle.rs`,
`layout.rs` and `sys.rs`. If your change touches these files or any delete
command in the apps:

- add tests that show the unsafe case is **refused**, not only that the safe case works;
- tests must only use folders they create themselves under `std::env::temp_dir()`
  (see `test_util` in `crates/core/src/lib.rs`), and clean up after themselves;
- never run spacehound against real folders while testing, except with `--demo` or `--dry-run`;
- say so in the pull request. The maintainer will add the `safety` label and
  review it with extra care.

## Pull requests

1. **Fork** the repository on GitHub and clone your fork.
2. **Create a branch** for your change: `git switch -c fix-cache-label`.
3. **Make the change**, with tests, and run the checks above.
4. **Add a line to [CHANGELOG.md](CHANGELOG.md)** under `## [Unreleased]`, in the
   right group:
   - `Added` for new features,
   - `Changed` for changes in existing behaviour,
   - `Fixed` for bug fixes,
   - `Removed` for features that are gone.

   Write it for users, in one line: `- Label Unity's Library folder as junk.`
   Changes users do not see (tests, CI, refactoring) do not need a line.
5. **Push** your branch and **open a pull request** against `main`. The template
   has a short checklist.
6. **CI runs** formatting, clippy, the tests and a desktop build. All must pass.
   If this is your first pull request, the maintainer has to approve the CI run first.
7. **The maintainer reviews** and may ask for changes. Push more commits to the
   same branch; the pull request updates by itself. Once approved, the
   maintainer merges it. Only the maintainer can merge into `main`.

Small pull requests are reviewed faster. One change per pull request, please.

### Commit messages

No strict format. A short summary in the present tense works well:

```
Label Unity's Library folder as junk
Fix the culprit line for folders with one big file
```

Pull requests are squash-merged, so the pull request title becomes the commit
on `main`. Make the title read like one of the lines above.

## Code style

- `cargo fmt` decides the formatting (see `rustfmt.toml`).
- No compiler or clippy warnings.
- Short doc comments in plain words, small functions, clear names.
- Keep `core` free of interface code.

## Questions

Open an issue and ask. There are no silly questions.
