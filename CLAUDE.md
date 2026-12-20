# Haul

Self-hosted download manager: Rust server (`crates/haul`), React UI (`ui`), hoster plugins in
TypeScript (`plugins/*`, SDK in `packages/plugin-sdk`). Docs for developers: `docs/architecture.md`,
`docs/plugins.md`, `docs/development.md`.

- Hoster plugins (new hoster, broken plugin, custom plugin for `/config/plugins`): follow the
  `hoster-plugin` skill in `.claude/skills/hoster-plugin/SKILL.md`. For a browser (login, captcha,
  uploads) start the developer profile yourself with the `browser-profile` skill; the Playwright
  MCP servers `haul-browser` and `haul-headless` come from `.mcp.json`.
- Checks: `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo fmt --all --check`, `bun run test`, `bun run typecheck`, `bun run lint` (Biome with `bun run format` to fix, and
  `checks`: a file past 400 lines gets split, a function past 80, no import rings between modules,
  no `let`; Knip: no unused files, exports or dependencies).
- Reviewing the UI's design (a whole area or a pull request that changes the look): follow the
  `design-review` skill in `.claude/skills/design-review/SKILL.md`.
- Texts the user sees are always German and English (`ui/messages/{de,en}.json`, `bilingual()`
  in plugins).
