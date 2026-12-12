# Maintaining spacehound

Only people with write access (the maintainer) can merge into `main`; everyone else forks and opens a pull request. The ruleset applies to the maintainer too: every change goes through a pull request and CI.

## One-time GitHub setup

1. **Push**: create an empty public repo `spacehound` (no README/license/.gitignore), then `git remote add origin https://github.com/mouabbi/spacehound.git` and `git push -u origin main`. Wait for the first **CI** run: checks must run once before the ruleset can require them.
2. **Private email**: *Settings › Emails*: tick **Keep my email addresses private** and **Block command line pushes that expose my email**. Use the shown `12345678+mouabbi@users.noreply.github.com` address with `git config --global user.email …` **and** `git config user.email …` inside this repo (a repo setting beats the global one; check with `git config user.email`).
3. **Ruleset**: *Settings › Rules › Rulesets › New branch ruleset*:

   | Setting | Value |
   | --- | --- |
   | Name / enforcement | `Protect main` / **Active** |
   | Bypass list | empty (optional: *Repository admin*, *For pull requests only*, for emergencies; direct pushes stay blocked) |
   | Target | **Include default branch** |
   | Restrict deletions, Block force pushes | On |
   | Require a pull request | On, **0** approvals, dismiss stale approvals On, Code Owners Off, most-recent-push approval Off |
   | Require conversation resolution | On |
   | Allowed merge methods | **Squash** only |
   | Require status checks | On; up to date Off; checks exactly `fmt`, `clippy`, `test`, `desktop build` (GitHub Actions) |

   **0 approvals** because GitHub never lets you approve your own PR; outside PRs are still safe since only you can merge. With a co-maintainer: 1 approval + Code Owners. Check names are the job names in [`ci.yml`](../.github/workflows/ci.yml): rename a job → update the ruleset, or PRs wait forever. (`sandbox-cli` and `audit` can be added once they have proven stable.)
4. **Pull requests** (*Settings › General*): untick merge commits and rebase merging; keep squash with default message *Pull request title and description*; tick **Always suggest updating pull request branches** and **Automatically delete head branches**.
5. **Actions** (*Settings › Actions › General*): **Require approval for first-time contributors** (read their changes, especially `.github/workflows`, before **Approve and run**); workflow permissions **Read**; leave *Allow GitHub Actions to create and approve pull requests* off.
6. **Security** (*Settings › Advanced Security*): enable **Private vulnerability reporting** (the button [SECURITY.md](../SECURITY.md) points to), **Dependabot alerts**, **Dependabot security updates**, and **Secret Protection / Push protection** if offered.
7. **Reported content** (*Settings › Moderation options*): accept reports from **all users** (how Code of Conduct issues reach you privately).
8. **Labels**: add `safety` for anything touching deleting code: `gh label create safety --color B60205 --description "Touches code that deletes files"`. Use `good first issue` on small, well-described issues.
9. **About** (gear on the main page): description, topics `rust windows disk-usage disk-cleanup tui tauri`, tick **Releases**.

## Reviewing a pull request

1. One clear change? Linked issue?
2. Checks waiting for approval (first-time contributor)? Read the diff first, then **Approve and run**.
3. *Files changed*: comment on lines, then **Review changes** › Comment / Approve / Request changes.
4. CHANGELOG line under Unreleased, right group. Small wording fixes: push to their branch (*Allow edits by maintainers* is on by default).
5. Touches deleting code? Add `safety` and try it:

   ```powershell
   gh pr checkout 12
   cargo test --workspace
   cargo run -p spacehound -- --dry-run
   ```

   Check the [rules for code changes](SAFETY.md#rules-for-code-changes) hold and tests cover the unsafe cases.
6. **Squash and merge**; edit the title into one good history line, e.g. `Label Unity's Library folder as junk (#12)`.

Saying no kindly, or taking a few days, is fine.

## Dependabot

Weekly: one grouped PR for minor/patch Rust updates, separate PRs for majors and for `0.x` crates (e.g. `ratatui`, listed under `exclude-patterns` in [`dependabot.yml`](../.github/dependabot.yml): add every new `0.x` dependency there), and one for GitHub Actions (it also bumps the pinned SHAs and their `# vX.Y.Z` comments).

- Green, small: read the notes, **Squash and merge**. No CHANGELOG line unless users notice.
- Red: fix on the Dependabot branch, or close and comment `@dependabot ignore this major version`.
- A grouped PR broke: `@dependabot ignore <crate> minor version` (the group is remade without it); update that crate yourself later, then `@dependabot unignore <crate>`.
- Conflicts or out of date: `@dependabot rebase`.
- Not covered by Dependabot: the `@tauri-apps/cli` version pinned in `release.yml` (see [RELEASING.md](RELEASING.md#good-to-know)).

## Quick reference

| I want to… | Do this |
| --- | --- |
| Change something myself | Branch, push, pull request, merge when green |
| Accept a contribution | Review, **Squash and merge** |
| Release | [RELEASING.md](RELEASING.md) |
| See why CI failed / rerun | **Details** on the red check / *Actions › Re-run failed jobs* |
| Answer a security report | **Security › Advisories** |
