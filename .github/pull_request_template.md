## What this changes

<!-- A short description. If it fixes an issue, write "Fixes #123". -->

## How I tested it

<!-- For example: new tests, `cargo run -p spacehound -- --demo`, or a dry run on my own PC. -->

## Checklist

- [ ] `cargo fmt --all` is run and `cargo clippy --workspace --all-targets -- -D warnings` shows no warnings
- [ ] `cargo test --workspace` passes, and new behaviour has tests
- [ ] `CHANGELOG.md` has a line under **Unreleased**, in Added, Changed, Fixed or Removed (not needed for changes users do not see, such as tests or CI)
- [ ] `README.md` / `docs/USAGE.md` are updated if keys, options or behaviour changed

## Deletion safety

<!-- Only needed if this touches code that removes files: browse.rs, clean.rs, recycle.rs, layout.rs, sys.rs or the delete commands of the apps. Delete this section otherwise. -->

- [ ] I read the safety rules in [docs/SAFETY.md](https://github.com/mouabbi/spacehound/blob/main/docs/SAFETY.md#rules-for-code-changes)
- [ ] Every new way of removing something is checked again right before it deletes
- [ ] Tests show the unsafe case is refused (links, protected folders, names ending in a dot or space, paths outside the category)
- [ ] Tests only use folders they create in the temp folder
