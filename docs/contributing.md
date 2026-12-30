---
description: >-
  What a pull request to Haul needs: one topic, a test, the sources, docs, and the checks that run before a merge.
---

# Contributing

Bug reports, hosters and improvements are welcome, by hand or with an AI agent. How to build and test Haul is in
[Development](development.md), how to write a hoster in [Hoster plugins](plugins.md).

For anything larger than a fix or a hoster, open an issue first, so that you do not build something Haul will not
take.

## What belongs in a pull request

- **One topic**, and a description that says what changes for the user, what you tested and what you did not.
- **A test for what changes.** A bug fix starts with a test that fails without the fix.
- **Sources:** where a detail of a foreign system comes from. For a hoster that is the current code of
  [JDownloader](https://github.com/mycodedoesnotcompile2/jdownloader_mirror) *and*
  [pyLoad](https://github.com/pyload/pyload), for anything else the official documentation. Say where they differ.
- **Docs** in the same pull request, if the behaviour they describe changes.
- **Texts** in German, English and Simplified Chinese (`ui/messages`); plugins in German and English.
- **Screenshots** before and after, if the look changes.
- **No secrets:** no account data, cookies or private links, not in fixtures either.

## Which checks a pull request needs

| It changes | Check | Skill |
|---|---|---|
| anything | Do we want it, does it follow the sources, is it the simplest way? | `contribution-check` |
| code | Independent review: only bugs proven by a failing test | `tdd-review` |
| login, API, Click'n'Load, files and paths, extraction, scripts, plugin sandbox, extension, secrets, dependencies, Docker, workflows | Security: only holes proven by an attack test | `security-check` |
| the look of the UI | Design and accessibility | `design-review` |
| a hoster | Compare with JDownloader and pyLoad | `hoster-plugin` |

The skills are in [`.agents/skills`](https://github.com/firsttris/haul/tree/main/.agents/skills) and can be read by
people and other agents too. `contribution-check` comes first, the others can run side by side. Reviews are done by
someone who did not write the code, or by a fresh agent that has not seen how it came about. The results are posted
as a comment on the pull request. A change to the docs alone needs only `contribution-check`.

You need not run them yourself: what is missing is done by the maintainer before the merge.

## Merge

The maintainer merges, or an agent they asked to, once the checks above are done, every finding is fixed and CI is
green on the latest commit. A release needs the maintainer's explicit OK.
