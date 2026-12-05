# Maintaining spacehound

A guide for the maintainer: how to set up the repository on GitHub once, and how
to handle pull requests, issues and dependency updates day to day.

## How pull requests work

Anyone can **fork** spacehound (make their own copy), change it, and open a
**pull request** asking you to take the change into `main`.

- Only people with **write access** can merge into `main`. That is you, unless
  you invite collaborators. So an outside pull request can never reach `main`
  without you clicking **Merge**.
- CI runs on every pull request. With the ruleset below, the merge button stays
  disabled until all checks pass.
- The ruleset also applies to you: you work on a branch and merge through a pull
  request too. That way CI checks every change, and `main` always builds.

## One-time setup on GitHub

Do these in order after the first push.

### 1. Push the repository

Create an empty repository named `spacehound` on GitHub (**+** > **New
repository**, public, no README, no license, no .gitignore: they already exist
here). Then:

```powershell
git remote add origin https://github.com/mouabbi/spacehound.git
git push -u origin main
```

Open the **Actions** tab and wait for the **CI** run to finish. The checks have to
run once before GitHub lets you pick them in the ruleset.

### 2. Keep your email private

On GitHub, click your picture > **Settings** > **Emails**:

- tick **Keep my email addresses private**;
- tick **Block command line pushes that expose my email**.

The page shows your private address, like `12345678+mouabbi@users.noreply.github.com`.
Use it for git commits so your real address never appears in the history:

```powershell
git config --global user.name "Mohamed Ouabbi"
git config --global user.email "12345678+mouabbi@users.noreply.github.com"   # copy yours from the page
```

A setting made inside one repository wins over the global one. This spacehound
folder may already have its own address (the older form, without the number).
Inside the folder, set the same private address for it too, then check:

```powershell
git config user.email "12345678+mouabbi@users.noreply.github.com"   # same address, without --global
git config user.email                                               # shows the address commits will use
```

The form with the number is the one GitHub links to your profile for accounts
made after July 2017.

### 3. Protect main with a ruleset

Repository **Settings** > **Rules** > **Rulesets** > **New ruleset** > **New branch ruleset**.

| Setting | Value |
| --- | --- |
| Ruleset name | `Protect main` |
| Enforcement status | **Active** |
| Bypass list | Leave empty. (Optional: add **Repository admin** with **For pull requests only**, so in an emergency you can merge a pull request whose checks fail. You can never push straight to `main` either way.) |
| Target branches | **Add target** > **Include default branch** |
| **Restrict deletions** | On |
| **Block force pushes** | On |
| **Require a pull request before merging** | On |
| Required approvals | **0** (see below) |
| Dismiss stale pull request approvals when new commits are pushed | On |
| Require review from Code Owners | Off |
| Require approval of the most recent reviewable push | Off |
| Require conversation resolution before merging | On |
| Allowed merge methods | **Squash** only |
| **Require status checks to pass** | On |
| Require branches to be up to date before merging | Off (fewer clicks; turn on later if you like) |
| Status checks | **Add checks** and add exactly: `fmt`, `clippy`, `test`, `desktop build` (source: GitHub Actions) |

Click **Create**.

**Why 0 required approvals?** GitHub never lets you approve your own pull request.
If the ruleset required 1 approval and you work alone, you could not merge your
own changes. Outside pull requests are still safe: only you can press **Merge**,
and you review before you do. If you later have a co-maintainer, set required
approvals to 1 and turn on **Require review from Code Owners**.

The status check names come from the job names in
[`.github/workflows/ci.yml`](../.github/workflows/ci.yml). If a job is ever renamed,
update the ruleset, or pull requests will wait forever for a check that no longer exists.

### 4. Pull request settings

**Settings** > **General** > **Pull Requests**:

- untick **Allow merge commits** and **Allow rebase merging**;
- keep **Allow squash merging**, with default message **Pull request title and description**;
- tick **Always suggest updating pull request branches**;
- tick **Automatically delete head branches**.

### 5. Actions settings

**Settings** > **Actions** > **General**:

- **Approval for running fork pull request workflows from contributors**: choose
  **Require approval for first-time contributors**. A newcomer's first pull request
  then waits for you to click **Approve and run** before CI starts, so nobody can
  use your CI minutes for something else. Read the changes first, especially to
  `.github/workflows`.
- **Workflow permissions**: keep **Read repository contents and packages permissions**.
  The release workflow asks for write access on its own.
- Leave **Allow GitHub Actions to create and approve pull requests** off.

### 6. Security settings

**Settings** > **Advanced Security** (called **Code security** on some accounts):

- **Private vulnerability reporting**: **Enable**. This adds the **Report a
  vulnerability** button that [SECURITY.md](../SECURITY.md) points to.
- **Dependabot alerts**: **Enable**.
- **Dependabot security updates**: **Enable**.
- **Secret Protection** / **Push protection**: enable if offered (free for public repositories).

Weekly dependency updates need nothing more: [`.github/dependabot.yml`](../.github/dependabot.yml) turns them on.

### 7. Reported content

**Settings** > **Moderation options** > **Reported content**: accept content
reports from **all users**. This is how people report Code of Conduct problems to
you privately (see [CODE_OF_CONDUCT.md](../CODE_OF_CONDUCT.md)).

### 8. Labels

**Issues** > **Labels**. GitHub already makes `bug`, `enhancement`,
`good first issue`, `help wanted`, `documentation` and `question`. Add one more:

| Label | Use it for |
| --- | --- |
| `safety` | Anything that touches code that deletes files. Review these with extra care. |

With the [GitHub CLI](https://cli.github.com):

```powershell
gh label create safety --color B60205 --description "Touches code that deletes files"
```

Put `good first issue` on small, well-described issues: it is the main way new
contributors find something to start with.

### 9. Repository details

On the main page, click the gear next to **About**: add the description, the
topics `rust`, `windows`, `disk-usage`, `disk-cleanup`, `tui`, `tauri`, and tick
**Releases**.

## Reviewing a pull request

1. **Read the description.** Is it one clear change? Is there an issue for it?
2. **Look at the checks** at the bottom. If they wait for approval (first-time
   contributor), look at the changes first, then click **Approve and run**.
3. **Open Files changed.** Click a line number to comment on it. When done, click
   **Review changes** and pick **Comment**, **Approve** or **Request changes**.
4. **Check the CHANGELOG line** under Unreleased, in the right group
   (Added, Changed, Fixed, Removed). For small wording fixes you can push to the
   contributor's branch yourself when **Allow edits by maintainers** is ticked on
   the pull request (it is by default).
5. **If it touches deleting code**, add the `safety` label and try it yourself:

   ```powershell
   gh pr checkout 12          # or: git fetch origin pull/12/head:pr-12; git switch pr-12
   cargo test --workspace
   cargo run -p spacehound -- --dry-run
   ```

   Check that the rules in [CONTRIBUTING.md](../CONTRIBUTING.md#deletion-safety)
   still hold and that tests cover the unsafe cases.
6. **Merge** with **Squash and merge**. Edit the title so it reads well as one
   line in the history, for example `Label Unity's Library folder as junk (#12)`.
   The branch is deleted for you.

It is fine to say no, kindly. Thank people for their time, explain why, and close
the pull request. It is also fine to take a few days to answer.

## Dependabot pull requests

Dependabot opens up to a few pull requests a week to update dependencies:
one grouped pull request for small Rust updates, separate ones for big (major)
updates, and one for GitHub Actions.

Crates whose version still starts with `0.`, such as `ratatui`, may change how
they work in any update, so they come in their own pull requests, not in the
group. When you add a new `0.x` dependency, add its name under
`exclude-patterns` in [`.github/dependabot.yml`](../.github/dependabot.yml).
If a grouped pull request fails anyway, find the update that broke it in the
pull request's list, comment `@dependabot ignore <crate name> minor version` to
leave that one out, and Dependabot remakes the group without it. Update that
crate yourself on a branch later, then comment `@dependabot unignore <crate name>`
so Dependabot watches it again.

- **Green checks, small update**: read the notes Dependabot includes, then
  **Squash and merge**.
- **Red checks**: the update broke something. Fix it on the Dependabot branch, or
  close the pull request and comment `@dependabot ignore this major version` to
  skip that version.
- **Conflicts or out of date**: comment `@dependabot rebase`.

Dependency updates do not need a CHANGELOG line unless users notice the change.

## Releases

See [RELEASING.md](RELEASING.md).

## Quick reference

| I want to... | Do this |
| --- | --- |
| Change something myself | Branch, commit, push, open a pull request, merge when green |
| Accept a contribution | Review, then **Squash and merge** |
| Release a version | [RELEASING.md](RELEASING.md) |
| See why CI failed | Click **Details** next to the red check, open the failed step |
| Run CI again | Open the run in **Actions** > **Re-run failed jobs** |
| Answer a security report | **Security** tab > **Advisories** |
