---
name: "security-check"
description: "Independent security check of Haul that reports a hole only with an attack test that fails. Alongside tdd-review when a pull request touches the login, tokens, the API, Click'n'Load, file names and paths, extraction, scripts, the plugin sandbox, the browser extension, secrets, new dependencies, Docker or workflows; otherwise on request as an audit of an area or the whole project."
---

# Security check

An independent reviewer looks for holes an attacker can use and reports **only what an attack test proves**: a
test that carries out the attack and fails on the checked state because the attack works. Procedure, fixes and
merge are those of `tdd-review`; this skill adds where and how to look.

## 0. When and who?

- **Pull request:** when the diff touches one of these:
  - login, sessions, setup code, API tokens, forward auth (`auth*`, `api_tokens*`, `login_limit.rs`)
  - data from outside: API routes, Click'n'Load (`cnl.rs`), hoster pages, link containers, uploads
  - file names and paths, extraction (`engine/extract.rs`, `engine/extract/`), calls of other programs (7-Zip, unrar, yt-dlp,
    ffmpeg), scripts
  - the plugin runtime (`plugins/`) and what `ctx` offers a plugin
  - secrets (`crypto.rs`), logs, error messages
  - the browser extension and the userscript
  - new dependencies, `docker/`, `scripts/install.sh`, `.github/workflows/`

  If it touches none of them, say "not needed, because …" in the review.
- **Audit:** only on request. Agree on the area and the commit first, list the ways in, check them one trust
  boundary at a time (one subagent each, if available), what needs no login first. The report goes to the
  maintainer, not into a public issue.
- **Independent:** as in `tdd-review`, step 0.

## 1. Understand the attack surface

Note briefly, only for the target:

- **Who attacks?** Someone in the same network without a login; any website open in the user's browser; a
  hoster, or whoever uploaded a file there; the author of a pull request.
- **Trust boundaries:** no login → login; website → Haul's API or Click'n'Load; hoster → file system; plugin →
  server; fork → repository with secrets.
- **What is at stake:** hoster accounts, API tokens, files outside the download folder, running programs on the
  server.
- **What protects already:** `require_auth`, the login lock, `headers.rs`, the QuickJS sandbox, the checks on
  names and folders. A hole is where a way leads past them.

**Meant to be so, not a hole:** Click'n'Load takes links without a login, as link sites expect (publish the port
on `127.0.0.1` only). Someone who is logged in may add links to any address and run their own scripts and
plugins. There is one user with all rights.

## 2. Search

- Follow every way from an input to a dangerous place, also through functions outside the diff.
- The questions for each area are in [references/checklist.md](references/checklist.md); read only what applies.
- Look at what the diff **removes or loosens**: a check, a wider rule, a new default, a test that no longer
  covers a protection.
- Nothing out of habit: a missing header or rate limit without a concrete way to harm is not a hole.

## 3. Prove it with an attack test

- One test per suspicion that attacks the way an attacker could and expects the safe result: a request without a
  session is refused, `../` stays in the folder, the secret is in no answer and no log.
- Best through the real router or engine (see `auth/tests.rs` and the engine's tests). A unit test only if
  the hole is in pure logic.
- **Only a test that is red on the checked state is a finding.** Green: the suspicion is refuted.
- What cannot be tested automatically (a workflow, the Dockerfile) needs the attack step by step with file and
  line. Mark it **shown without a test**.
- Attack only your own test environment, never a hoster, someone's server or a running installation.

## 4. Look for variants

Name the pattern ("joins a name from the hoster to a folder without a check") and search the whole repository
for it. Every further place gets its own test.

## 5. Report and fix

- For each finding: title, severity, file and line, the attack in two sentences, name and red output of the test.
  - **critical:** usable without a login, or opens accounts, secrets or other files
  - **high:** needs a login, or a click by the user on a prepared page
  - **medium:** needs unusual circumstances
- **The repository is public.** A hole that is already on `main` goes neither into a pull request, an issue nor
  a public branch: the test and the fix give it away as much as a description. Tell only the maintainer, who can
  open a security advisory on GitHub and fix it in its private fork. A hole that only the pull request brings in
  is fixed there as usual.
- Fix the cause, not just the tested case. Critical and high block the merge.

## Report back

What was checked as attack surface, findings with severity and state, variants, dropped suspicions in a sentence
each, and what was not checked.
