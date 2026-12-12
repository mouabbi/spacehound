# Releasing spacehound

Pushing a tag `vX.Y.Z` runs [`release.yml`](../.github/workflows/release.yml):

1. **build**: checks the tag is on `main` and matches `version` in `Cargo.toml`, takes the `## [X.Y.Z]` section of `CHANGELOG.md` as release notes, builds (static C runtime) `spacehound-X.Y.Z-windows-x64.zip` (exe + README + LICENSE), `spacehound-desktop_X.Y.Z_x64-setup.exe`, `spacehound-desktop_X.Y.Z_x64.msi`, and `SHA256SUMS.txt`.
2. **verify-sandbox** (Windows Server 2022 and 2025): checks every file against `SHA256SUMS.txt`, runs the CLI in a clean Server Core container (no VC++ runtime; `--demo`, `--json`, and a real `--dry-run` scan that must change nothing), installs the `.msi` silently, starts the app with `--demo`, and uninstalls it. `msiexec` logs are uploaded on failure.
3. **publish**: only if both verify jobs pass, publishes **spacehound X.Y.Z** with the four files.

Any failure → nothing is published; the log says what to fix.

## Trial run (no tag, nothing published)

*Actions › Release › Run workflow* on `main`. It builds and verifies the version in `Cargo.toml` (its CHANGELOG section must exist), skips only the tag-on-main check, and keeps `spacehound-<version>-trial` on the run page for 7 days. Do one before the first release and after big changes to the desktop app or `release.yml`.

## Version numbers

[SemVer](https://semver.org): PATCH = fixes; MINOR = features; MAJOR = something works differently (removed option, changed `--json` format). While at `0.x`: MINOR for features *or* behaviour changes, PATCH for fixes. Pre-releases: `v0.3.0-1`, `v0.3.0-2` (digits only after the dash: the `.msi` refuses words like `-beta`, so the workflow rejects them).

## Steps (example: 0.2.0)

1. **Branch**: `git switch main; git pull; git switch -c release-0.2.0`
2. **CHANGELOG.md**: move everything under `## [Unreleased]` into `## [0.2.0] - YYYY-MM-DD`, drop empty headings, leave an empty `Unreleased` (with `### Added/Changed/Fixed/Removed`) on top. Update the links at the bottom:

   ```markdown
   [Unreleased]: https://github.com/mouabbi/spacehound/compare/v0.2.0...HEAD
   [0.2.0]: https://github.com/mouabbi/spacehound/compare/v0.1.0...v0.2.0
   ```

3. **Version**: in the root `Cargo.toml` set `version = "0.2.0"` under `[workspace.package]` **and** `spacehound-core = { path = "crates/core", version = "0.2.0" }` under `[workspace.dependencies]` (else `cargo build` fails with "failed to select a version"). Then `cargo build; cargo test --workspace` to refresh `Cargo.lock`.
4. **Pull request**: `git add CHANGELOG.md Cargo.toml Cargo.lock; git commit -m "Release 0.2.0"; git push -u origin release-0.2.0`, open the PR, **Squash and merge** when green.
5. **Tag main**: `git switch main; git pull; git log -1` (must show "Release 0.2.0"), then `git tag v0.2.0; git push origin v0.2.0`.
6. **Watch** *Actions › Release* (about 20–40 minutes, mostly the desktop build and verify jobs).
7. **Check the release page**: title **spacehound 0.2.0**, notes match the changelog, four files (plus GitHub's source archives); try the installer and `spacehound --demo`. Notes can be edited by hand.

## crates.io (optional, not automated)

Publish in dependency order, after the tag: `cargo publish -p spacehound-core`, then `cargo publish -p spacehound`. The desktop crate has `publish = false`. The matching `spacehound-core` version in `[workspace.dependencies]` (step 3) is what makes the second step work.

## When something goes wrong

- **Network or GitHub hiccup**: *Re-run failed jobs*; leave the tag.
- **A check or build failed** (nothing published): fix via a normal PR, then re-tag the fixed `main`:

  ```powershell
  git tag -d v0.2.0; git push origin --delete v0.2.0
  git switch main; git pull; git tag v0.2.0; git push origin v0.2.0
  ```

- **Published but wrong**: if nobody could have downloaded it, delete the release (page › **Delete**) and re-tag as above. Otherwise release `0.2.1`: a version must always mean the same files.

## Good to know

- Builds are not code-signed: SmartScreen warns on first run (the README explains **More info › Run anyway**). Signing can come later.
- Only people with write access can push tags, so only the maintainer can release.
- Release notes come only from `CHANGELOG.md`.
- `@tauri-apps/cli` is pinned to an exact version in `release.yml` (currently `2.11.5`, matching `tauri 2.11.x` in `Cargo.lock`). Dependabot does not update it: when a Dependabot PR moves the `tauri` crate to a new minor version, bump the CLI to the matching release (`npm view @tauri-apps/cli versions`) and do a trial run.
