## What changed

<!-- Short summary. If it closes an issue, write "Fixes #123". -->

## Tested with

<!-- e.g. `cargo test --workspace`, `--demo`, or `--dry-run`. -->

## Checklist

- [ ] `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` pass
- [ ] Added 1 line to `CHANGELOG.md` under `## [Unreleased]` (skip for tests, CI, or refactors)
- [ ] Updated `README.md` / `docs/` if user-visible behavior changed

## Safety (only if touching deletion or protection code)

- [ ] Follows [docs/SAFETY.md](docs/SAFETY.md#rules-for-code-changes)
- [ ] Tests prove the unsafe case is refused using `test_util::temp_folder`
