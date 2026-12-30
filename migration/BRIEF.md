# Move a project's docs from Zensical/MkDocs to @speicherstadt/docs

Temporary brief for the sessions that migrate the repositories of `firsttris`. Not part of Haul.

## Read first

- The package: <https://github.com/Speicherstadt/bausteine>, `packages/docs/README.md` (options, Markdown, checks) and `packages/docs/example/`.
- A project that uses it, in English with a German start page and overview: <https://github.com/Speicherstadt/stellwerk>
  (`website/`, `docs/de/`, `.github/workflows/docs.yml`). A simpler one: <https://github.com/Speicherstadt/verzweigt>.
- Your repository's `CLAUDE.md`/`AGENTS.md`, contributing page, docs config, `overrides/` and every workflow that builds the docs.

Public repositories can be cloned read-only without being attached.

## Goal

One pull request that replaces the docs build and leaves what readers have:

1. **`website/`** as in the README of the package: `package.json` (own `bun.lock`, exact versions as in stellwerk),
   `astro.config.ts`, `src/nav.ts`, `src/content.config.ts`, `scripts/check-dist.ts`, `tsconfig.json`, `public/favicon.svg`.
   Take title, description, `site`, accent color, logo, footer, social links, preview image and structured data from the old
   config and `overrides/main.html`. Accent readable as text: 4.5:1 on white and on black. No legal pages or links that
   the old site did not have.
2. **Every old address keeps working:** each page (`page.html`), each heading anchor, each picture or file under `docs/` that
   was served, and other things the workflow puts next to the docs (demo, app, generated pages). Links from the old menu order stay.
   If the old site also answered without `.html`, use `shortLinks`.
3. **Languages:** the docs' present language stays first, without a prefix. The **start page and the overview** also exist in the
   other one of German and English (`docs/de/` or `docs/en/`). All other pages stay in one language. If there is no overview,
   write a short one: cards that lead to the pages, one line each. Write the translation as a native speaker would, address
   readers with "du" in German, use the labels the app itself shows in that language, and say once on the overview that the
   linked pages are in the first language.
4. **The documentation gets readable, the start page stays.** The start page keeps its text, pictures and order; it is only translated
   (correct what is false; its front matter stays too, even if the check hints at a long title). **Every other page**, the overview included, is reworked by `docs-review/SKILL.md` next to this file,
   "Is it short?" and "Is it inviting?": as much as needed, as little as possible, no walls of text. Pages for users first, then those for developers.
   - **The text gets shorter, not only rearranged.** Compare the words per page before and after; a page that grew needs a reason in the pull request
     (count without the pipes of tables). Internals that a comment in the code already explains may go from pages for developers too.
     On pages for users, internals go that change nothing for what the reader does or decides (how often a value is read, which window state is ignored);
     if a developer needs them, they belong on a developer page or in a comment in the code.
   - Never lost: commands, settings, defaults, limits, requirements, links, what to do when it fails, warnings about security, law or data loss. Compare the code spans, links and
     numbers of old and new with a script and go through each one that is gone.
   - Check a statement against the code before you rephrase it, and correct what is stale. What is said twice stays once.
     Decision records, licenses, privacy policies and changelogs stay as they are. The README only where the move touches it.
   - Addresses and anchors stay. Do not rename headings (GitHub shows `{ #id }` as text), add subheadings instead; a section that moves goes into
     `movedAnchors` as `page#target-id`.
   - Boxes as plain `> [!NOTE]`, folding ones as `<details>`: `!!!`, `???` and titles behind `[!NOTE]` show as raw text on GitHub. Change old `!!!` boxes only on pages you rework anyway.
     Split a page only where it holds several topics for different readers.
   - Own commits, apart from the move: first the move, then the text, one commit per page or group of pages, so a reviewer can follow.
   - The Markdown must still read well on GitHub.
5. **The rules move in:** copy `docs-review/SKILL.md` to where the repository keeps its skills (none yet:
   `.agents/skills/docs-review/SKILL.md`, with a relative symlink `.claude/skills` → `../.agents/skills`; an existing
   `.claude/skills` stays as it is and gets a link inside). Add at most four lines to `AGENTS.md` (or `CLAUDE.md`, or a new
   `AGENTS.md` that `CLAUDE.md` includes with `@AGENTS.md`): where the docs are, as much as needed and as little as possible, start page and
   overview in both languages in the same pull request, the skill for every change to Markdown. In the repository's language.
6. **Workflow:** the present workflow keeps its triggers, permissions, action pins and other steps; Python and Zensical/MkDocs go,
   `bun install --frozen-lockfile`, `bun run build`, `bun run typecheck` and `bun run check:dist` in `website/` come, with
   `fetch-depth: 0` and `website/**` in the paths. Pull requests build and check, only the default branch publishes.
7. **Nothing old left:** `mkdocs.yml`/`zensical.toml`, `requirements-docs.txt`, `overrides/`, stylesheets only the old theme used,
   `.gitignore` lines, badges with the MkDocs logo, mentions in README, docs, scripts, `justfile`, Renovate config.
   `git grep -i 'mkdocs\|zensical'` finds only what is true (a comparison with another product, a changelog).
   New folders must not break the repository's own lint, type check, knip, package or release contents.

## Lessons from the first project

- Compare the classes in the old stylesheets and the Markdown with those of the package; what the package lacks (cards in three columns, cropped
  pictures, wrapping install command on phones) goes into a small `website/src/styles/start.css`. A class nobody styles goes.
- Do not replace `site/` blindly in workflows, it also hits `website/**`. Read the changed workflow line by line: a wrong path filter stays green.
- "Every served file" means the project's own files, not those of the old theme or generator (`assets/javascripts`, `search.json`).
- Every page needs a `description:` in its front matter; add missing ones.
- Headings in the translation carry the ids of the original (`{ #id }`). If the old config used `pymdownx.slugs.slugify`, set `anchors: "unicode"`.
- Pictures in the translation: `../screenshot.png`, so they also show on GitHub.
- GitHub Pages serves `/page` for `page.html` by itself; `shortLinks` is only for `/page/`.
- Builds and packages that copy the checkout (Flatpak, Docker, `.vscodeignore`, add-on zip) must leave out `website/`.
- `version` in the header only if every release also rebuilds the docs.
- The start page sends visitors to the language of their browser; this is wanted.

## Prove it

- Build the old site from the default branch (`pip install -r requirements-docs.txt`) and the new one. With a script outside the
  repository compare: every old `.html`, every `id` of a heading, every served file exists in the new build. Explain each
  difference in the pull request.
- `bun run build`, `typecheck` and `check:dist` pass; work through the hints of the check.
- Look at the site in the pre-installed Chromium: start page, overview (both languages), the page with the most tables, tabs or
  diagrams; at 1440 px and 390 px, light and dark. No horizontal scrolling, no raw Markdown, pictures there.
- The repository's own checks that your change can touch.

If the package cannot do something the docs need, do not patch around it with a lot of code: do the smallest thing in the project and
name the gap in the report. Do not change `Speicherstadt/bausteine`.

## Limits

- Push only your own branch, `claude/docs-website`. Open a pull request against the default branch, in the repository's language and by its rules.
- Do not merge, release, change repository settings or touch other pull requests. Do not weaken a test or a check.
- Something unrelated that is broken: report it, leave it.
