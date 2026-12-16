# View B: technical audit (/20) & Web Interface Guidelines

The basis of view B in `design-review` – it joins the 5-dimension audit from `audit.md`
([pbakaus/impeccable](https://github.com/pbakaus/impeccable)) with the complete rule set of the
**Web Interface Guidelines**
([vercel-labs/web-interface-guidelines](https://github.com/vercel-labs/web-interface-guidelines)).
Every finding names `file:line`, category, impact and a concrete fix.

---

## Part 1: technical audit (5 dimensions, 0–4 each → /20)

| # | Dimension | What to check | Scale 0–4 |
| --- | --- | --- | --- |
| 1 | **Accessibility (a11y)** | Text contrast (< 4.5:1 / large text < 3:1), control borders WCAG 1.4.11 (< 3:1), a sensible `prefers-reduced-motion` (no blanket `0.01ms` kill that destroys status feedback), ARIA roles and states, keyboard navigation & focus rings, semantic HTML, alt texts, form labels & error messages | 0 misses WCAG A · 1 big gaps · 2 partly · 3 WCAG AA largely met · 4 WCAG AA fully met |
| 2 | **Performance** | Layout thrashing (DOM reads and writes mixed), expensive animations (`width`/`top`/`left`, unbounded blur or shadows), `will-change` overused at rest, images without dimensions or lazy loading, needless re-renders, large lists not virtualised (> 50 entries) | 0 severe · 1 big slowdowns · 2 partly optimised · 3 good · 4 lean & fast |
| 3 | **Theming** | Hard-coded colours instead of design tokens, a broken dark mode (`<select>`/`<option>`, canvas/SVG, contrast), inconsistent tokens, no reaction to a theme switch, `<meta name="theme-color">` (with a manual choice, before the media-query metas in `<head>`) | 0 no theming · 1 hardly any tokens · 2 mixed · 3 good · 4 fully clean in light and dark |
| 4 | **Responsive design** | Fixed pixel widths, touch targets (< 44×44 px on mobile; WCAG 2.5.8 at least 24×24 px or spacing), real touch interaction (drag, sliders, menus with `touch-action`, no getting stuck on cancel/lostpointercapture, no triggering while scrolling), horizontal overflow, text scaling, **RTL check** (see below) | 0 desktop only · 1 many breaks · 2 rough edges · 3 good · 4 fluid on every size (−1 for RTL errors throughout) |
| 5 | **Implementation integrity** | Repeated shortcuts, drift away from `DESIGN.md` or the component library, decorative ballast, false alarms filtered from detector findings (when `impeccable detect` or axe runs, listed apart) | 0 systemic drift · 1 heavy repetition · 2 several findings · 3 isolated small things · 4 coherent & deliberate |

**Rating bands (/20):** **18–20** excellent · **14–17** good · **10–13** acceptable · **6–9** weak ·
**0–5** critical.

### RTL rules (only for pages with `dir="rtl"` on `<html>` or `<body>`)

- Check physical direction properties (`margin-left/right`, `padding-left/right`,
  `text-align: left/right`, `border-left/right`, `left`/`right`) in favour of logical CSS properties
  (`margin-inline-start/end`, `padding-inline-start/end`, `text-align: start/end`,
  `border-inline-start/end`, `inset-inline-start/end`) – report only what actually renders wrong.
- Exception: `left: 50%; transform: translateX(-50%)` is direction-neutral; switching it to
  `inset-inline-start` breaks the centring.
- Check that direction icons (arrows, chevrons) and calendar arrow keys mirror correctly; report the
  `lang` of an RTL language (`ar`, `he`, `fa`, `ur` …) without `dir="rtl"`.
- Protect times, numbers, balances and codes with `dir="ltr"`.

---

## Part 2: Web Interface Guidelines (16 categories + anti-patterns)

### 1. Accessibility
- Icon-only buttons need `aria-label`; form fields need a `<label>` or `aria-label`.
- Interactive elements need keyboard handlers; `<button>` for actions, `<a>`/`<Link>` for navigation
  (never `<div onClick>`).
- Images need `alt` (or `alt=""` when decorative); decorative icons `aria-hidden="true"`.
- Asynchronous messages (toasts, errors, status) need `aria-live="polite"` / `role="alert"`.
- Semantic HTML before ARIA; a clean heading hierarchy `<h1>`–`<h6>`; a skip link to the main content
  (`#main`); `scroll-margin-top` on anchored headings.
- WCAG 2.5.3 (label in name): no `aria-label` that overrides a button's visible text; content of
  closed popovers must not leak into the accessibility tree needlessly.

### 2. Focus states
- Visible focus (`focus-visible:outline-*` / `ring-*`); never `outline-none` without a replacement.
- `:focus-visible` instead of `:focus` (no ring on mouse click); `:focus-within` for compound fields.
- Sticky headers, footers and overlays must not cover the focused element.
- Dialogs and full-screen layers make the background `inert` (or use `showModal()`), move focus in,
  and on Esc or close back to the trigger.

### 3. Forms
- Fitting `autocomplete`, `name`, `type` (`email`, `tel`, `url`, `number`) and `inputmode`.
- Never block pasting (`onPaste` + `preventDefault`).
- Clickable labels (`for`/`htmlFor` or wrapping); checkbox and radio share one click area without
  dead zones.
- Spell check off on emails, identifiers and codes (`spellcheck="false"`, as a string where
  frameworks drop a boolean `false`) and `autocapitalize="off"`.
- The submit button stays enabled until clicked, and is disabled or shows progress while the request
  runs (no double submit).
- Errors inline at the field; focus the first error on submit; placeholders with `…` and an example
  pattern; `autocomplete="off"` on non-auth fields against false password-manager triggers; a warning
  for unsaved changes.

### 4. Animation
- Respect `prefers-reduced-motion` (a reduced variant, or turned off without losing status).
- Only GPU-friendly properties (`transform`, `opacity`); never `transition: all`, name the properties
  explicitly.
- A correct `transform-origin`; for SVG on `<g>` with `transform-box: fill-box;
  transform-origin: center`.
- Animations can be interrupted; movement running > 5 s next to content can be paused or stopped;
  decorative endless loops stop under `prefers-reduced-motion`.

### 5. Typography
- Typographic characters: `…` instead of `...`, curly quotes (`“…”`), non-breaking spaces
  (`10&nbsp;MB`, `⌘&nbsp;K`).
- Loading states end in `…` ("Loading…", "Saving…").
- `font-variant-numeric: tabular-nums` for number columns, times and comparisons.
- `text-wrap: balance` / `text-pretty` on headings.

### 6. Content handling
- Catch long texts (`truncate`, `line-clamp-*`, `break-words`); flex children need `min-w-0` for
  `truncate`.
- Handle empty states cleanly (no broken UI for `""`/`[]`); think of short, medium and extremely long
  user input.

### 7. Images
- Explicit `width` and `height` on `<img>` against CLS; `loading="lazy"` below the fold, prioritise
  critical hero images.

### 8. Performance
- Virtualise large lists (> 50 entries) or use `content-visibility: auto`.
- No layout reads during render (`getBoundingClientRect`, `offsetHeight`, `scrollTop`); batch DOM
  reads and writes; the top-layer Popover API + CSS anchor positioning instead of manual scroll
  listeners.
- Uncontrolled or cheap controlled inputs; `<link rel="preconnect">` for external assets; critical
  fonts with `font-display: swap`; `<video autoplay muted loop playsinline>` instead of an animated
  GIF.

### 9. Navigation & state
- Mirror state (filters, tabs, time range, pages) in the URL where possible; real `<a>`/`<Link>` for
  Cmd/Ctrl and middle click.
- Destructive actions (delete, remove) always with a confirmation dialog or undo – never at once
  without protection.
- Horizontal `overflow-x-auto` tables scrollable by keyboard with `tabindex="0"` and a focus ring.

### 10. Touch & interaction
- `touch-action: manipulation` against the 300 ms zoom delay; a deliberate
  `-webkit-tap-highlight-color`.
- `overscroll-behavior: contain` in dialogs, menus, popovers and full-screen layers.
- Hide hover-only elements (`+`, handles, row actions) only behind `@media (hover: hover)`.
- Option lists choose on `click` (with `onMouseDown` against losing focus), not on `pointerdown`
  (that picks on right click and touch scrolling).
- Drag and swipe gestures need a tap and keyboard alternative; turn off text selection while
  dragging; use `autoFocus` sparingly and never force it on mobile.

### 11. Safe areas & layout
- Edge-to-edge layouts respect `env(safe-area-inset-*)`; fix unwanted scrollbars instead of clipping
  them; flex and grid instead of measuring the layout in JavaScript.

### 12. Dark mode & theming
- `color-scheme: dark` on `<html>` in the dark theme; a `<meta name="theme-color">` matching the
  surface; explicit colours on native `<select>`/`<option>`.

### 13. Locale & i18n
- Dates, times, numbers and currencies through `Intl.DateTimeFormat` / `Intl.NumberFormat` /
  `Intl.DisplayNames` instead of hard-coded formats; every language file complete.
- Protect brand names, codes and identifiers with `translate="no"`.

### 14. Hydration & framework safety
- Wire controlled fields consistently; dates and times without a mismatch between server and client;
  mind framework quirks (for example boolean versus string attributes).

### 15. Hover & interactive states
- Buttons and links need visible `hover:` feedback; interactive states (`hover`/`active`/`focus`)
  raise the contrast over the resting state.

### 16. Content & copy
- Active, direct voice; concrete action names on buttons ("Save booking" instead of "Continue");
  digits for counts; error messages name the cause and the next step.

### 14 anti-patterns (always report)

1. `user-scalable=no` or `maximum-scale=1` (zoom blocked)
2. `onPaste` with `preventDefault`
3. `transition: all`
4. `outline-none` without a `focus-visible` replacement
5. `onClick` navigation without `<a>`/`<Link>`
6. `<div>` or `<span>` with a click handler instead of `<button>`
7. `<img>` without dimensions
8. Large arrays without virtualisation
9. Form fields without a label
10. Icon buttons without `aria-label`
11. Hard-coded date and number formats instead of `Intl.*`
12. Unjustified `autoFocus` (especially on mobile)
13. Animated GIFs instead of video or a still image
14. A gesture-only action without a tap and keyboard alternative

---

## Output format of view B

1. **Audit health score (`/20`)** as a 5-row table + rating band.
2. **Systemic patterns** (recurring problems across several files) & **positive findings**.
3. **Automatic checks** (detector, axe, accessibility tests: what ran, counts, false alarms).
4. **Compact `file:line` list** (grouped by file, short & actionable):

```text
## path/to/Component.tsx

path/to/Component.tsx:42 - [P1] Icon button without aria-label
path/to/Component.tsx:67 - [P2] transition: all -> name the properties explicitly
```
