# Haul

Self-hosted download manager: Rust server (`crates/haul`), React UI (`ui`), hoster plugins in
TypeScript (`plugins/*`, SDK in `packages/plugin-sdk`). Docs for developers: `docs/architecture.md`,
`docs/plugins.md`, `docs/development.md`, `docs/contributing.md`.

The skills are in `.agents/skills` (`.claude/skills` links there); without support for skills, read the `SKILL.md`.

- Hoster plugins (new hoster, broken plugin, custom plugin for `/config/plugins`): follow the
  `hoster-plugin` skill in `.agents/skills/hoster-plugin/SKILL.md`. For a browser (login, captcha,
  uploads) start the developer profile yourself with the `browser-profile` skill; the Playwright
  MCP servers `haul-browser` and `haul-headless` come from `.mcp.json`.
- Sources for hoster plugins: before writing, changing or reviewing one (pull requests too), always
  compare it with the current code of both, the skill says how to read them:
  - JDownloader, GitHub mirror: <https://github.com/mycodedoesnotcompile2/jdownloader_mirror>
    (`svn_trunk/src/jd/plugins/hoster/`, base classes in `svn_trunk/src/org/jdownloader/plugins/components/`)
  - pyLoad: <https://github.com/pyload/pyload> (`src/pyload/plugins/{downloaders,accounts,decrypters}/`)

  Follow the way they use now, not one they have turned off or marked as deprecated. Where they
  differ, or lack something (a domain, an error), say so in the pull request.
- Checks: `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo fmt --all --check`, `bun run test`, `bun run typecheck`, `bun run lint` (Biome with `bun run format` to fix, and
  `checks`: a file past 400 lines gets split, a function past 80, no import rings between modules,
  no `let`; Knip: no unused files, exports or dependencies).
- Reviewing the UI's design (a whole area or a pull request that changes the look): follow the
  `design-review` skill in `.agents/skills/design-review/SKILL.md`.
- Every pull request, your own or someone else's: the rules and the table of the checks it needs are in
  `docs/contributing.md`. Start with the skill `contribution-check`, then the ones from the table (`tdd-review`,
  `security-check`, `design-review`, `hoster-plugin`), and post the result as an English comment.
- Merge only when the maintainer asked for it, the checks are done and CI is green.
- A bug whose cause is not obvious: `narrow-down-bug`. A new version: `release`, only on the maintainer's OK.
- The docs are `docs/`, built by `website/` (@speicherstadt/docs): as much as needed, as little as possible. Start
  page and overview exist in English and German (`docs/de/`), both change in the same pull request. Every change to
  Markdown gets the `docs-review` skill.
- Texts the user sees are always German, English and Simplified Chinese (`ui/messages/{de,en,zh}.json`); in
  plugins German and English (`bilingual()`).
