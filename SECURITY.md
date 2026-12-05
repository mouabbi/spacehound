# Security Policy

spacehound deletes files, so we treat anything that could make it delete the
wrong thing as a security problem.

## Supported versions

Only the latest release gets fixes. Please check that the problem still happens
on the [latest release](https://github.com/mouabbi/spacehound/releases/latest)
or on `main` before reporting.

| Version | Supported |
| --- | --- |
| Latest release | Yes |
| Older releases | No |

## What to report privately

- Anything that could make spacehound **delete, move or change files it should
  not**: outside the category's folders, protected folders, other accounts'
  Recycle Bins, through a junction or symbolic link, or a look-alike name.
- Deleting for good something that should have gone to the Recycle Bin.
- `--dry-run` or `--demo` touching the disk.
- A way for a file or folder name on disk to make spacehound run commands or
  open something unexpected.
- Problems in the release files themselves (installers, zip, checksums).

Ordinary bugs, such as a wrong size or a missing label, can go in a normal
[issue](https://github.com/mouabbi/spacehound/issues/new/choose).

## How to report

Please **do not open a public issue** for a security problem.

1. Go to the [Security tab](https://github.com/mouabbi/spacehound/security) of the repository.
2. Click **Report a vulnerability**.
3. Describe what happens, the steps to reproduce it, and your spacehound and
   Windows versions. A small folder layout that shows the problem helps a lot.

Only the maintainer can see the report. You can also
[open the form directly](https://github.com/mouabbi/spacehound/security/advisories/new).

## What happens next

- You should hear back within a week.
- We work on a fix together in the private report, then release it.
- The fix is listed under **Fixed** in the [changelog](CHANGELOG.md), and you are
  credited in the advisory unless you prefer not to be.

Thank you for helping keep people's files safe.
