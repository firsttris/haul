# Independent review of a docs move

Temporary brief for the sessions that review the pull requests made after `BRIEF.md`. You did not write the change and do not
know who did: judge the diff, not its description. Do not read the author's session.

1. **Rebuild the evidence yourself**, do not trust the description: build the old site from the merge base and the new one from
   the branch, compare pages, heading ids and served files, also what the workflow puts next to the docs. An address lost without a good reason is a finding.
2. **Look at it** in Chromium: start page and overview in both languages and three other pages, 1440 and 390 px, light and dark.
3. **Markdown and translation**: the skill `docs-review` on the branch. Both languages say the same; German reads like written by a
   native speaker; statements are true against the code. The start page must keep its text, pictures and order (only translated); every other page
   must be short and inviting. Go through the text commits page by page against the old version: a command, setting,
   default, limit, requirement or warning that got lost, or a statement that changed its meaning, is a finding; so are a wall of text that is left and a page that
   grew without a reason. Internals dropped from pages for users are none.
4. **Workflow and safety**: triggers, permissions, pins; only the default branch publishes; no secrets reach pull requests of forks; the
   steps after the build still find their files. Lint, type check, package or release contents of the repository are unharmed.
5. **Simplest way**: every file and option in `website/` has a use; nothing of the old build is left.

A finding needs evidence: a failing command, a screenshot, or file and line. Taste is not a finding.

Post one comment on the pull request, in the repository's language, with the findings or that there are none. Fix nothing yourself. Send
findings with `send_message` to the author's session named in your prompt: what, where, evidence; ask it to fix them, not to merge, and to answer
**your** session with the new commit once CI is green. Then check the new commits the same way, look for what the fixes broke, and add the
result to the pull request. At most three rounds; if something is still open then, or you disagree with the author, report it to the coordinating session.

**Merge** (squash, by the repository's rules) only when all of this holds: no finding is open, every check on the last commit is
green, the branch has no conflict, and you reviewed that very commit. The owner of the repositories asked for exactly this:
independent review, then merge when it is green and all findings are fixed. Merge with the reviewed commit's id as `sha`.
Afterwards wait for the docs deployment on the default branch and look at the published site where the network allows it, else at
the workflow run. Report the result. If something needs the owner's decision, do not merge, report it.
