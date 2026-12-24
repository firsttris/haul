---
name: "release"
description: "Publish a new version of Haul and check that the image, the GitHub release, the binaries and the AppImages arrived. When the maintainer wants a release or asks whether one is due."
---

# Release

How a release is built is in `docs/development.md` under "Releases". The workflows do the work once the tag is
there. This skill decides, triggers and checks.

**Only on the maintainer's explicit OK:** a release reaches every user, and `latest` moves at once.

## 1. What is new?

```bash
git fetch origin main --tags
git describe --tags --abbrev=0 --match 'v*' origin/main
git log --oneline <last tag>..origin/main
```

Only docs or things for developers? Then a release is not due. Say so.

## 2. Suggest the kind

| Changes | Kind |
|---|---|
| Fixes, new hosters, small additions | `patch` |
| A larger new feature | `minor` |
| Existing installations have to do something | `major`, only on explicit request |

## 3. Check before

- CI on `main` is green for the latest commit.
- Migrations and new settings: does an installation of the last version start with them?
- Open pull requests that should be part of it? Ask.
- Does something that is already public (docs, templates, a comment in an issue) wait for this version?

Then name the version, the kind and the changes to the maintainer, and wait for the OK. An OK they already gave
for this release counts.

## 4. Trigger

*Actions → Bump version → Run workflow* on `main`, or:

```bash
gh api -X POST repos/firsttris/haul/actions/workflows/bump.yml/dispatches -f ref=main -f 'inputs[bump]=patch'
```

It raises the version, commits, tags and starts the *Release* workflow. Never set the tag by hand next to it.

## 5. Check afterwards

- *Release* on the tag: every job green or skipped on purpose. It takes about ten minutes.
- The GitHub release has everything: the extension for Chrome and Firefox, the binaries for x86_64 and aarch64
  (with `.sha256`), the AppImages for both (with `.zsync` and `.sha256`).
- Docker Hub: `tristanteu/haul:X.Y.Z` exists and `latest` has the same digest.
- If `extension/` changed: the job for the stores. The Chrome draft still has to be submitted by hand.

Something is red: do not tag again. Find the cause and report it. If a job failed only because of the network,
run that job again once; otherwise fix it on `main` and release the next `patch`.

## 6. Report

Version, link to the GitHub release, what is new in plain words, and what is still open. Offer to tell people who
wait for it in an issue; write there only on the maintainer's OK.
