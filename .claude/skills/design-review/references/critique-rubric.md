# View A: design critique rubric & craft floor

The basis of view A in `design-review` – derived from `critique.md`, `critique-rubric.md` and
`craft-floor.md` of [pbakaus/impeccable](https://github.com/pbakaus/impeccable). View A scores
without knowing view B.

## 1. Place the surface mode

The yardstick follows the purpose of the concrete surface (not of the whole product):

- **Operate** (app UI, dashboards, editors, forms, settings, tools): scannability, consistency, few
  errors and the real working situation come before decoration. Quality shows in precision and
  restraint.
- **Read** (docs, guides, changelogs): reading flow, structure and typography come first.
- **Persuade** (landing page, marketing, pricing): a clear stance, a tangible benefit, strong visual
  guidance.
- **Experience** (showcase, portfolio): the work leads the first viewport, the UI steps back.

## 2. Nielsen's 10 usability heuristics (0–4 each)

Score honestly: **4** means truly excellent; most real interfaces land between **20 and 32 of 40**.
If a heuristic demonstrably does not fit the mode (for example 7 or 10 on a pure landing page), enter
`n/a` with a one-sentence reason and adjust the maximum (for example `/32` instead of `/40`).

| # | Heuristic | What to check | Scale 0–4 |
| --- | --- | --- | --- |
| 1 | **Visibility of system status** | Loading states, confirmation after actions, progress in multi-step flows, the active place in the navigation (sub-routes too), inline validation | 0 no feedback · 1 rarely · 2 partly, big gaps · 3 good, small gaps · 4 every action clearly confirmed |
| 2 | **Match with the real world** | Everyday language instead of technical jargon, natural order, unambiguous icons and metaphors, fitting domain language | 0 pure jargon · 1 mostly confusing · 2 mixed · 3 mostly natural · 4 clear throughout |
| 3 | **User control and freedom** | Undo/cancel in dialogs and forms, clear back/Esc, filters and selections easy to reset, never stuck | 0 trapped · 1 hard way out · 2 main paths yes, edge cases no · 3 good control · 4 a clear way out everywhere |
| 4 | **Consistency and standards** | The same terms, the same behaviour for the same actions, platform conventions, consistent colours, type and spacing | 0 thrown together · 1 many breaks · 2 core fits, details drift · 3 largely coherent · 4 fully coherent |
| 5 | **Error prevention** | Confirmation before destructive actions, input aids (pickers, selects), sensible defaults, clear labels, no double submit | 0 no guard rails · 1 hardly any protection · 2 common errors caught · 3 well protected · 4 errors hardly possible |
| 6 | **Recognition rather than recall** | Visible options instead of hidden menus, context hints, recently used items, labelled icons | 0 memorising needed · 1 mostly hidden · 2 core visible, rest buried · 3 easy to find · 4 everything recognisable at once |
| 7 | **Flexibility and efficiency** | Keyboard shortcuts, quick ways to repeat, bulk actions, power-user paths without overloading beginners | 0 one rigid path · 1 hardly any shortcuts · 2 basic keyboard · 3 good accelerators · 4 very flexible |
| 8 | **Aesthetics and minimalism** | Only the information each step needs, clear hierarchy (one primary action), purposeful colour, no visual noise | 0 cluttered · 1 restless · 2 core fine, edges loud · 3 mostly calm · 4 every pixel earns its place |
| 9 | **Recognise, understand, recover from errors** | Plain language instead of error codes, names the cause and the next step, errors next to the field, input kept | 0 cryptic or no text · 1 vague ("Error") · 2 names the problem, not the fix · 3 clear with a fix · 4 perfect and lossless |
| 10 | **Help and documentation** | Easy to find, task-related, brief help in context (hints, tooltips, links to the docs) without losing context | 0 no help · 1 hard to find · 2 basic docs, not in context · 3 easy to search · 4 exactly in the right place |

**Rating bands:** **36–40** (≥ 90 %) excellent · **28–35** (≥ 70 %) good · **20–27** (≥ 50 %)
acceptable · **12–19** (≥ 30 %) weak · **0–11** (< 30 %) critical.

## 3. Cognitive load & working memory

Tell three kinds apart: **intrinsic** (the task's complexity → structure it), **extraneous** (poor
design → cut it without mercy), **germane** (learning effort → support it with consistent patterns).

### 8-point checklist (0–1 failures = low, 2–3 = medium, 4+ = high/critical)

- [ ] **One focus:** can the main task be done without competing elements?
- [ ] **Chunking:** information in digestible groups (≤ 4 items per group)?
- [ ] **Grouping:** related things clearly joined by proximity, a frame or a surface?
- [ ] **Visual hierarchy:** is it obvious at once what matters most?
- [ ] **One thing at a time:** one decision after the other?
- [ ] **Few choices:** at most **4 visible options** per decision point (working-memory rule after
  Miller/Cowan: ≤ 4 good, 5–7 borderline, 8+ overloaded)?
- [ ] **Nothing to remember across screens:** no information from the previous screen needed in
  your head?
- [ ] **Progressive disclosure:** does complexity appear only when it is needed?

### Name the 8 typical cognitive-load violations

1. **Wall of options:** 10+ equally weighted options at once → group them / a menu.
2. **Memory bridge:** information from step 1 missing in step 3 → keep it visible.
3. **Hidden navigation:** the current place is unclear → active state / breadcrumb.
4. **Jargon barrier:** technical terms without explanation → everyday language.
5. **Visual noise floor:** everything equally loud → 1 main element, 2–3 secondary, the rest calm.
6. **Inconsistent pattern:** the same action looks or works differently elsewhere → unify it.
7. **Multi-task demand:** reading, deciding and navigating forced at once → sequence them.
8. **Context switch:** jumping between tabs or modals for one decision → bring it together.

## 4. Persona walkthroughs

Choose 2–3 fitting personas (plus 1–2 project-specific ones from `DESIGN.md` or `PRODUCT.md`, if
there are any) and play through the **main flow** concretely. Report only real breaks, with element
names; no platitudes.

| Persona | Type | Typical red flags |
| --- | --- | --- |
| **Alex** | Impatient power user | Forced onboarding, no keyboard paths or Esc, too many clicks, needless confirmations for harmless actions, no bulk actions |
| **Jordan** | Unsure first-time user | Icon-only navigation without text, jargon, an unclear first step (> 5 s), no success confirmation, no visible back or help |
| **Sam** | Keyboard & screen reader / low vision | Actions reachable only by mouse or hover, no focus ring, colour as the only signal, unlabelled fields or buttons, breaks when zoomed up to 200 % |
| **Riley** | Stress tester (edge cases) | 0 or 1,000 entries, very long names or translations, a page reload mid-flow, silent errors without feedback, inconsistency between views |
| **Casey** | Distracted on the phone (one hand) | Main action out of thumb reach, touch targets < 44 px, too many toolbar rows, typing instead of choosing, state lost when switching apps |

**Choosing:** app/dashboard/admin → Alex, Sam (+ Casey on mobile) · form/wizard → Jordan, Sam,
Casey · landing page → Jordan, Riley, Casey · data/tables → Alex, Sam.

## 5. Craft floor (Verify & Refuse)

Derived from `craft-floor.md` – checks whether the UI is crafted or glued together from a generic AI
or kit pattern (the project's `DESIGN.md` always wins for intended choices):

- **Verify:**
  - Contrast (body text and placeholders ≥ 4.5:1, large text ≥ 3:1; secondary text on coloured
    surfaces taken from the hue or foreground, no dead grey).
  - Spacing (tight groups, clear separation, more space *above* than *below* headings).
  - Typography (line length ~65–75 characters for body text, balanced headings, real steps of size
    and weight, real texts on all breakpoints).
  - States (hover, disabled, loading, error, empty) and browser surfaces (focus ring, scrollbar,
    `tabular-nums`, selection colour, `<select>`).
  - Language (the product's language, action names on buttons, errors that name the cause and the
    fix).
- **Refuse (question generic defaults unless `DESIGN.md` gives a reason for them):**
  - **Hard exclusions:** kickers/eyebrows above headings and **nested cards**.
  - Uniform icon + heading + text cards as the page structure; meaningless section numbers
    (`01 / 02 / 03`).
  - The generic hero-metric template (big number + small label + a decorative accent without
    meaning).
  - Modals for tasks that need neither an interruption nor a protected focus.
  - Gradient text, decorative glassmorphism or blur, **one-sided coloured bars** on rounded boxes,
    hard block shadows outside styles that call for them, monospace as a mere "tech costume",
    Unicode emoji instead of a consistent icon system.

## 6. Severities (P0–P3)

- **P0 – blocking:** the main task cannot be finished, data loss or total failure → fix at once.
- **P1 – major:** considerable confusion, a breach of `DESIGN.md` or WCAG AA → fix before the release
  or merge.
- **P2 – annoying:** noticeable friction with a workaround → next round.
- **P3 – polish:** a small improvement without a hard block for users → keep these few, so they do
  not bury P0/P1.

*Rule of thumb:* would a user write to support because of it? If so, at least **P1**.
