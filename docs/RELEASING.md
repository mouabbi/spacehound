# Releasing spacehound

A release is made by pushing a tag such as `v0.2.0`. GitHub Actions then builds
everything and publishes the release page for you. This page walks through it
step by step.

## What the Release workflow does

When a tag `vX.Y.Z` is pushed, [`.github/workflows/release.yml`](../.github/workflows/release.yml):

1. checks that the tag points to a commit on `main`;
2. checks that the tag matches `version` in `Cargo.toml` (tag `v0.2.0` needs version `0.2.0`);
3. copies the `## [0.2.0]` section of `CHANGELOG.md` to use as the release notes;
4. builds the terminal app and zips it as `spacehound-0.2.0-windows-x64.zip`
   (with the README and LICENSE);
5. builds the desktop installers: `spacehound-desktop_0.2.0_x64-setup.exe` and
   `spacehound-desktop_0.2.0_x64.msi`;
6. writes `SHA256SUMS.txt` so people can check their download;
7. publishes the release **spacehound 0.2.0** with those files attached.

If a check fails, nothing is published and the log says what to fix.

## Trying a release without publishing it

You can run the same workflow by hand, without a tag, to check that the
installers still build on GitHub. Nothing is published.

1. Open the **Actions** tab, click **Release** on the left, then **Run workflow**.
2. Pick the branch (usually `main`) and click the green **Run workflow** button.
3. When the run is done, its page has a download named
   `spacehound-<version>-trial` with the same files a release would have.
   It is kept for 7 days.

The trial uses the version in `Cargo.toml` and its `CHANGELOG.md` section, so
both must be in place. It skips only the "tag is on main" check.

**Do a trial run before the very first release**, and again after a big change
to the desktop app or to `release.yml`. The desktop installers are built on
GitHub's Windows Server machines, which differ from a normal PC; a trial shows
problems there before anyone sees a tag. If the first real release fails anyway,
see [When something goes wrong](#when-something-goes-wrong): delete the tag,
fix, and tag again.

## Choosing the version number

spacehound uses [Semantic Versioning](https://semver.org): `MAJOR.MINOR.PATCH`.

- **PATCH** (0.2.0 to 0.2.1): only bug fixes.
- **MINOR** (0.2.1 to 0.3.0): new features; existing ones keep working.
- **MAJOR** (0.x to 1.0.0, 1.x to 2.0.0): something that worked before now works
  differently, such as a removed option or a changed `--json` format.

While the version starts with `0.`, the rules are looser: bump MINOR for new
features *or* anything that changes how things work, and PATCH for fixes.
Go to 1.0.0 when you feel the app is stable.

A **pre-release** to let people test first gets a number after a dash, such as
`v0.3.0-1`, then `v0.3.0-2`. It is marked as a pre-release on GitHub. Use only
digits after the dash: the `.msi` installer cannot handle words like `-beta`,
so the Release workflow refuses such tags straight away.

## Step by step

The example releases `0.2.0` on 10 January 2027. Replace the numbers with yours.

### 1. Start a release branch

```powershell
git switch main
git pull
git switch -c release-0.2.0
```

### 2. Update CHANGELOG.md

Move everything under `## [Unreleased]` into a new section with the version and
today's date (`YYYY-MM-DD`), and leave an empty `Unreleased` section on top:

```markdown
## [Unreleased]

### Added

### Changed

### Fixed

### Removed

## [0.2.0] - 2027-01-10

### Added

- Label Unity's Library folder as junk.

### Fixed

- The culprit line for folders with one big file.

## [0.1.0] - 2026-12-05
...
```

In the new section, delete the headings that have no lines under them.

At the bottom of the file, update the links: `Unreleased` now compares from the
new tag, and the new version gets its own line.

```markdown
[Unreleased]: https://github.com/mouabbi/spacehound/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/mouabbi/spacehound/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/mouabbi/spacehound/releases/tag/v0.1.0
```

### 3. Bump the version

In the root `Cargo.toml`, change the version under `[workspace.package]`. All
crates take their version from there.

```toml
[workspace.package]
version = "0.2.0"
```

A few lines below, under `[workspace.dependencies]`, set the same version for
`spacehound-core`. The terminal app needs it there to be published on crates.io
some day; if you forget, `cargo build` stops with "failed to select a version".

```toml
[workspace.dependencies]
spacehound-core = { path = "crates/core", version = "0.2.0" }
```

Then refresh `Cargo.lock` and run the tests:

```powershell
cargo build
cargo test --workspace
```

`Cargo.lock` now shows the new version too. Commit it along with the rest.

### 4. Open a pull request and merge it

```powershell
git add CHANGELOG.md Cargo.toml Cargo.lock
git commit -m "Release 0.2.0"
git push -u origin release-0.2.0
```

Open the pull request on GitHub (the page offers a button after the push). Wait
until all checks are green, then **Squash and merge**.

### 5. Tag main and push the tag

```powershell
git switch main
git pull
git tag v0.2.0
git push origin v0.2.0
```

Make sure `git pull` brought in your release commit before tagging: `git log -1`
should show "Release 0.2.0".

### 6. Watch the Release workflow

Open the **Actions** tab on GitHub and click the **Release** run. It takes around
15 to 30 minutes, mostly building the desktop app.

### 7. Check the release page

Open the **Releases** page (on the right of the repository's main page). Check that:

- the title is **spacehound 0.2.0** and the notes match the changelog;
- there are four files: the setup `.exe`, the `.msi`, the zip and `SHA256SUMS.txt`
  (plus the source code archives GitHub adds by itself);
- the installer and the zip work on your PC (try `spacehound --demo`).

You can still edit the notes on the release page by hand if something reads badly.

## When something goes wrong

**The workflow failed because of a network hiccup or a GitHub problem.**
Open the failed run and click **Re-run failed jobs**. No need to touch the tag.

**A check failed (wrong version, missing changelog section, tag not on main) or
the build failed.** Nothing was published. Fix the problem with a normal pull
request and merge it. Then delete the tag and make it again on the fixed `main`:

```powershell
git tag -d v0.2.0                 # delete the tag on your PC
git push origin --delete v0.2.0   # delete the tag on GitHub
git switch main
git pull
git tag v0.2.0
git push origin v0.2.0
```

**The release was published but something is wrong with it.**
If nobody has had time to download it yet, delete the release on its page
(**Delete** in the top right), delete and re-create the tag as above.
If people may already have it, leave it and release a fixed `0.2.1` instead:
a version number should always mean the same files.

## Good to know

- The builds are not code-signed, so Windows SmartScreen shows "Windows protected
  your PC" the first time. The README tells users to click **More info**, then
  **Run anyway**. Signing certificates cost money; this can come later.
- Only people with write access can push tags, so only you can start a release.
- The release notes come only from `CHANGELOG.md`. Whatever you write there is
  what people read on the release page.
