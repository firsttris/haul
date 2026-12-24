---
name: "narrow-down-bug"
description: "Find the cause of a bug or slowdown in Haul that is not obvious: first a check that turns red on exactly this bug, then guesses, then the fix. When a download stalls or fails, something crashes, is slow or goes wrong only sometimes. For a hoster that changed its pages use hoster-plugin."
---

# Narrow down a bug

Whoever looks for the cause before they can trigger the bug is guessing. So: first a **red check**, then think. An
obvious bug (a typo, the cause in the message) does not need this skill; start with the red test for it.

Replace secrets (tokens, passwords, cookies, private links) with `<REDACTED>` in everything you show or post.

## 1. Build a red check

This is where the work is. You want **one command** that

- runs the way the bug takes and checks **exactly the reported symptom** (the wrong status, the message, the
  duration), not just "no error";
- gives the same result every time;
- finishes in seconds, without a person.

Ways there, roughly in this order:

1. A test at the level that reaches the bug: `cargo test -p haul <name>` (the engine's tests run a local server
   for downloads), `bun --bun vitest run plugins/<name>` with `fakeCtx`, or `ui`.
2. `curl` or a short script against a server of your own: `cargo run -p haul` with `HAUL_CONFIG_DIR`,
   `HAUL_TMP_DIR` and `HAUL_DONE_DIR` in a temporary folder, another `HAUL_LISTEN` and
   `HAUL_CNL_LISTEN=off`. Never against the person's
   running Haul or its data.
3. A real hoster: `haul probe` with one case (`docs/plugins.md`, "Testing on real hosters").
4. A Playwright script that clicks and checks the page, the console or the network.
5. A recorded answer, file or log, redacted, played through the code. `RUST_LOG=info,haul=debug` saves the
   hoster's pages of failed downloads in the tmp folder.
6. The same input through the old and the new version. If it worked before: `git bisect run <command>`.

**It happens only sometimes?** Raise the rate instead of waiting for a clean case: run it a hundred times, in
parallel, under load, with pauses added. Half red is enough to work with, one percent is not.

**It cannot be done?** Stop and say what you tried. Ask for what is missing: Haul's version, the kind of
installation, the redacted log, a screenshot. No guesses without a red check.

**Done when** the command has run and turned red. Keep the command and its output.

## 2. Make it small

- Is it **the reported** bug, or a neighbour? The wrong bug leads to the wrong fix.
- Leave out inputs, settings, data and steps **one at a time** and run it again each time.

**Done when** the check turns green if any remaining part is missing. This small case becomes the regression test.

## 3. Write down guesses

Three to five, the likeliest first, before you check any of them. Each one predicts something:

> If X is the cause, the bug goes away as soon as Y changes.

No prediction, no guess: sharpen it or drop it. Show the person the list; they often know what changed last.

## 4. Look in the right place

- Every measurement belongs to a prediction. Change **one thing at a time**.
- Log only where two guesses differ. Give every debug line the same mark, such as `[DEBUG-a4f2]`, so that one
  `grep` finds them all.
- **Slow?** Measure first (timings, a profiler, `EXPLAIN QUERY PLAN` for SQLite), then narrow down.

## 5. Fix with a regression test

1. Turn the small case into a test and see it red.
2. Fix the cause and see it green.
3. Run the check from step 1 once more with the original, full case.

If no level can hold the test, that is a finding of its own. Say so in the pull request.

## 6. Clean up

- [ ] The check from step 1 is green.
- [ ] The regression test is part of the change, or the pull request says why there is none.
- [ ] `grep` for the debug mark finds nothing, throwaway scripts and folders are gone.
- [ ] The guess that was right is in the pull request's description.
