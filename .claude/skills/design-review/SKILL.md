---
name: "design-review"
description: "Review a project's UI from two isolated views: a UX design critique (Nielsen heuristics /40, cognitive load, personas, craft floor after Impeccable) and a technical audit (/20) with the Web Interface Guidelines (Vercel). For audits of a project or an area, and for pull requests that change the UI."
---

# Design review

Combines two proven review methods – **Impeccable** (`critique` + `audit` + `craft-floor`,
[pbakaus/impeccable](https://github.com/pbakaus/impeccable)) and the **Web Interface Guidelines**
([vercel-labs/web-interface-guidelines](https://github.com/vercel-labs/web-interface-guidelines)) –
with the project's design rules (`DESIGN.md`, mockup) and its contribution workflow. It complements
`tdd-review` (code bugs proven with a red test).

Two modes:

- **Audit** (a project, an area or selected screens): the full dual-agent review with scores (`/40`
  and `/20`), `P0`–`P3` priorities, persona red flags, systemic patterns and proposed work packages.
  Issues and pull requests follow only once the person approves.
- **PR review** (one pull request that changes the UI): the same method, focused on the diff, the
  screens it touches, shared components and before/after screenshots.

## Hard rules

- **Two isolated subagents (required when subagents are available):** view A (design critique) and
  view B (technical audit & guidelines) run **in parallel and isolated**, neither knowing the
  other's output. Only then does the main session merge them. That way technical lint hits do not
  colour the visual judgement, and visual impressions do not cut the technical audit short.
- **Degraded banner in a single context:** without a subagent tool (or in a read-only delegation),
  finish view A completely first, only then run view B – and print as the report's very first line:
  `⚠️ DEGRADED: single context (<reason>)`. A silent degradation counts as a failed run.
- **No finding without evidence:** every finding names the concrete screenshot (screen, viewport,
  theme) or `file:line` and the rule it breaks (`DESIGN.md`, heuristic, WCAG or guideline). No vague
  "might be worth checking", no plain taste without evidence.
- **Report first, then concrete questions – never build unasked:** no issues, pull requests or
  commits without being asked. An audit always ends with 2–4 concrete decision questions with
  options (unless there are fewer than 3 priority findings or the run is purely delegated; then
  `Questions skipped: <reason>`).

## 0. Target, context and evidence

1. **Set the target:** a concrete project, route, component or pull request
   (`git diff --name-only origin/main...<branch>`).
2. **Read the design rules:** `DESIGN.md` (and `PRODUCT.md` or a mockup, if there are any). Respect
   intended deviations and fixed requirements of the UI (for example the surface mode **Operate** /
   **Read** / **Persuade** / **Experience** – in work tools, precision, scannability and calm count
   for more than decoration).
3. **Check the visual truth:** look at real screenshots of the project (for example
   `docs/assets/screenshots/` in light and dark, desktop, phone, other viewport sizes) or the running
   app in a browser. For a PR review, use the before/after screenshots from the pull request's
   description.
4. **Take along the project's own checks:** if the project has axe or Playwright accessibility
   tests, or `impeccable detect` is available locally, include their results in view B and say
   clearly what ran and what was missing.

## 1. Run the two isolated views

Start both subagents in parallel (without your own assessment in the prompt):

- **View A – design critique (`references/critique-rubric.md`):**
  - Works on screenshots or the rendered UI, `DESIGN.md` and the mockup (without view B's output).
  - Checks: **design specificity** (made for this product, or interchangeable boilerplate?),
    **Nielsen heuristics 1–10** (0–4 each, total `/40`, rescaled for `n/a`), **cognitive load**
    (8-point checklist, the working-memory rule `≤ 4` and 8 typical violations), the **emotional
    journey** (peak-end, trust at delicate moments), **persona walkthroughs** (2–3 fitting ones from
    Alex, Jordan, Sam, Riley, Casey, plus 1–2 project-specific ones from `DESIGN.md` or
    `PRODUCT.md`) and the **craft floor & anti-slop** (`Verify` / `Refuse`).
- **View B – technical audit & Web Interface Guidelines (`references/audit-and-guidelines.md`):**
  - Checks code, CSS tokens, components and – if there are any – detector or axe runs.
  - Scores the **5 audit dimensions** (0–4 each, total `/20`): accessibility, performance, theming,
    responsive design (touch gestures and RTL rules included) and implementation integrity.
  - Checks the complete **Web Interface Guidelines** (16 categories + 14 anti-patterns) and returns
    compact `file:line` findings as well as **systemic patterns** and **positive findings**.

## 2. Merge and report

Weave both views into **one** coherent report (not just glued one after the other): mark where A and
B agree, what only view B found, and which detector hits are false alarms.

Required structure of the report:

1. **Origin line:** `Method: dual-agent (A: <ID/role> · B: <ID/role>)` or the degraded banner.
2. **Design health score (Nielsen `/40`) & audit health score (`/20`):** both tables with their
   rating band and the main finding per row.
3. **Design specificity & implementation integrity:** a clear verdict whether the UI is built
   coherently out of the product or looks like a kit or drift (including the state of automatic
   scans).
4. **What works well:** 2–3 concrete strengths to keep.
5. **Priority findings (`P0`–`P3`):** the most important findings by severity (`P0` blocking, `P1`
   major/WCAG AA, `P2` annoying with a workaround, `P3` polish), each with **evidence**, **why it
   hurts users** and a **concrete fix**.
6. **Persona red flags:** concrete breaks for each chosen persona along the main flow.
7. **Systemic patterns & `file:line` list:** recurring gaps (for example a missing token, touch
   targets) plus the compact Web Interface Guidelines hits by file.
8. **Provocative questions:** 2–3 pointed questions that open up better solutions.

## 3. Next steps by mode

### Audit mode

After the report, cut the findings into **small, independent work packages** (for example 1.
`P0`/quick wins, 2. base components/accessibility/touch, 3. one complex area, 4. hierarchy &
polish) and let the person decide with **2–4 concrete choice questions** (priority, scope, maybe
the intended tone or areas not to touch).

Only once approved:

- one issue per package;
- one small pull request per package, with a self-review and an independent `tdd-review`;
- after changes to the look, update the screenshots and look at the new images.

### PR review mode

Cut the report down to the pull request's scope and split it into **Before merging (`P0`/`P1`)**,
**Suggestions (`P2`/`P3`)** and **Follow-up issue** (outside the pull request's scope). For a review
nobody asked to post, show it to the person first; do not comment on the pull request unasked.
