# CLAUDE.md

Read [AGENTS.md](AGENTS.md) first: project map, commands, and the deletion-safety invariants. It is the source of truth; this file only adds:

- **Never run anything destructive on real user paths.** spacehound deletes files. Tests use temp folders from `crate::test_util::temp_folder` (`crates/core/src/lib.rs`); manual runs use `--demo` (reads and deletes nothing) or `--dry-run`.
- **Before finishing, always run** and fix everything they report:

  ```powershell
  cargo fmt --all
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  ```

  Add `cargo build -p spacehound-desktop` when you touched `crates/desktop` or anything it uses in `core`.
- Keep `crates/core` free of UI code; put shared logic there, not in both apps.
- New user-visible text needs keys in both `crates/core/src/i18n/en.txt` and `fr.txt`.
