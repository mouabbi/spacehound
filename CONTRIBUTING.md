# Contributing to spacehound

Bug reports, new label rules ([`classify.rs`](crates/core/src/classify.rs)), fixes, and docs are welcome. Open an issue first for large changes. By participating you agree to the [Code of Conduct](CODE_OF_CONDUCT.md).

## Setup & Run

Requires Windows 10/11 (64-bit), stable [Rust](https://rustup.rs), and Visual Studio Build Tools (*Desktop development with C++*). Desktop builds also use WebView2 (already on Windows 11/current Windows 10); Node.js is only needed for installers.

```powershell
git clone https://github.com/mouabbi/spacehound.git
cd spacehound
cargo run -p spacehound -- --demo          # terminal app (safe demo)
cargo run -p spacehound-desktop -- --demo  # desktop app (safe demo)
```

Always develop with `--demo` or `--dry-run`.

## Before Opening a PR

```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Safety Rules (Critical)

If you touch deletion or protection code (`browse.rs`, `clean.rs`, `recycle.rs`, `layout.rs`, `sys.rs`):

- Follow [docs/SAFETY.md](docs/SAFETY.md#rules-for-code-changes).
- Add tests proving the **unsafe case is refused**, using only `test_util::temp_folder`.
- Note it in your PR so it receives the `safety` label and extra review.

## Pull Requests

- Keep PRs small and focused from a branch (`git switch -c fix-cache-label`).
- Put shared logic in `crates/core` (no UI code in `core`).
- Add one user-facing line in [CHANGELOG.md](CHANGELOG.md) under `## [Unreleased]` (skip for tests, CI, or refactors).
- Use a short present-tense PR title (PRs are squash-merged onto `main`).

More: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) · [AGENTS.md](AGENTS.md) · [good first issues](https://github.com/mouabbi/spacehound/labels/good%20first%20issue)
