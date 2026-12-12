---
version: alpha
name: cnc-ecran
description: >-
  Dark, high-contrast control surface for a CNC router, shared by the 1024x600 touchscreen (Slint) and the web
  interface (HTML/CSS). Same tokens and components on both; only layout and pointer behaviour differ.
---

# cnc-ecran design system

## Overview

A workshop control panel, read at arm's length with dusty fingers, next to a running spindle. It must feel
**industrial, calm and unambiguous**: dark surfaces, one red accent, state colors that mean the same thing
everywhere, large targets, numbers that do not jump.

One system, two front ends that should look and behave the same:

- **Screen**: Slint 1.19 on a fixed 1024 x 600 touchscreen. Tokens `@ui/theme.slint`, components
  `@ui/widgets.slint`, shell `@ui/main.slint`, pages under `ui/pages/`.
- **Web**: plain HTML/CSS/JS on a desktop browser or tablet. Tokens `@web/app.css` (`:root`), DOM built in
  `@web/app.js`, toolpath view `@web/view3d.js`.

The tokens below are normative for both. Today the palette is copied by hand in `ui/theme.slint:3-23` and
`web/app.css:5-10` (identical values): change both together. Where the code still departs from this file, the
Do's and Don'ts list the current exceptions; the UI/UX redesign removes them.

Safety comes before style and is part of the system: STOP is always visible and never covered, every enabled state
mirrors the Rust guards (`actions::check`), PAUSE and STOP are distinct, the screen locks during a job.

## Colors

Dark neutral surfaces stacked by lightness, a single brand red, five state colors, three axis colors.

- **Surfaces** (`bg` → `surface` → `header` → `field` → `btn`): each layer a little lighter; no shadows.
- **Text**: `text` for content, `dim` for labels and captions, `faint` for disabled text and the disconnected
  state. Light tints (`error-text`, `success-text`, `warning-text`, `info-text`) carry state text on dark
  backgrounds. On a solid fill, text is `on-color` (white), except on `warning`, where it is `bg`.
- **Primary red** `#d41216`: brand, selection, the main action of a view, active navigation. Never a warning.
- **State colors**: `success` idle, `info` running, `warning` hold / door / armed confirmation, `error` alarm and
  STOP, `purple` jog / homing / check mode, `faint` disconnected. The machine state pill uses exactly this mapping on
  both front ends.
- **Axes**: `ax-x` red, `ax-y` green, `ax-z` blue, for axis letters, jog arrows and the toolpath view.
- **Toolpath**: the `path` group is the palette of the toolpath renderers (`src/job/toolpath.rs:439-446` for the
  screen, `web/view3d.js:5-9` for the web); cuts shade from `cut-low` (deep) to `cut-high` (shallow).
- **Scrim**: the backdrop behind a dialog on the screen.

```yaml
colors:
  bg: "#121212"
  surface: "#1e1e1e"
  header: "#272727"
  field: "#2a2a2a"
  btn: "#363636"
  disabled: "#242424"
  line: "#2e2e2e"
  text: "#e8e8e8"
  dim: "#9e9e9e"
  faint: "#616161"
  on-color: "#ffffff"
  primary: "#d41216"
  success: "#2e7d32"
  warning: "#fb8c00"
  info: "#1565c0"
  error: "#d32f2f"
  purple: "#8e24aa"
  error-text: "#ff8a80"
  success-text: "#a5d6a7"
  warning-text: "#ffcc80"
  info-text: "#90caf9"
  scrim: "#000000b0"
  ax-x: "#ef5350"
  ax-y: "#66bb6a"
  ax-z: "#42a5f5"
  path:
    bg: "#161616"
    grid: "#555555"
    rapid: "#808080"
    done: "#ffa726"
    cut-low: "#1e6fd0"
    cut-high: "#9ce0ff"
    tool: "#d41216"
```

## Typography

Roboto everywhere (Regular 400, Medium 500, Bold 700), bundled with the screen (`ui/main.slint:6-8`) and served
to the web (`web/app.css:1-3`). Medium is the working weight for labels, buttons and values; Bold is reserved for
STOP, the brand and axis letters. DejaVu Sans Mono for G-code, the console and `$$` settings, with
`ui-monospace, Consolas` as the web fallback.

Body text is 15 px on both front ends. Coordinates and other live numbers use tabular figures so digits do not
shift while the machine moves.

```yaml
typography:
  caption:
    fontFamily: Roboto
    fontSize: 12px
    fontWeight: 400
  label:
    fontFamily: Roboto
    fontSize: 13px
    fontWeight: 500
  body:
    fontFamily: Roboto
    fontSize: 15px
    fontWeight: 400
  button:
    fontFamily: Roboto
    fontSize: 15px
    fontWeight: 500
  button-lg:
    fontFamily: Roboto
    fontSize: 17px
    fontWeight: 500
  title:
    fontFamily: Roboto
    fontSize: 18px
    fontWeight: 500
  value-md:
    fontFamily: Roboto
    fontSize: 24px
    fontWeight: 500
    fontFeature: "tnum"
  value-lg:
    fontFamily: Roboto
    fontSize: 28px
    fontWeight: 500
    fontFeature: "tnum"
  stop:
    fontFamily: Roboto
    fontSize: 18px
    fontWeight: 700
    letterSpacing: 1px
  mono:
    fontFamily: DejaVu Sans Mono
    fontSize: 13px
    fontWeight: 400
```

## Layout

Spacing follows a 2 px step up to 12 and then 16: gaps between related controls 4–8 px, inside panels 8–12 px,
between panels 12 px.

- **Screen** (fixed 1024 x 600, `ui/main.slint:24-25`): navigation rail 88 px on the left (`:216`), top bar 60 px
  holding the machine state, lock, PAUSE and STOP; the page fills the rest. Dialogs start at y = 60 so the top bar,
  and STOP, stay reachable (`ui/main.slint:634`).
- **Web** (`web/app.css:35`): header with the state, link controls and STOP; three columns — controls
  (`clamp(340px, 21vw, 420px)`), job and toolpath (`1fr`), files / console / camera (`clamp(440px, 27vw, 540px)`) —
  12 px gap and padding. Below 1200 px: one column, the header sticks to the top so STOP stays on screen
  (`web/app.css:186-189`).
- Same task, same name and same grouping on both: a panel called « Palpage Z » holds the same fields in the same
  order on the screen page and in the web column.

Touch targets: 44 px minimum on both; 48 px for machine commands (jog, zero, run, probe); STOP 56 px high.

```yaml
spacing:
  xxs: 2px
  xs: 4px
  sm: 6px
  md: 8px
  md-lg: 10px
  lg: 12px
  xl: 16px
  size:
    target-min: 44px
    target: 48px
    stop: 56px
    panel-header: 44px
    top-bar: 60px
    nav-rail: 88px
```

## Elevation & Depth

Flat. Hierarchy comes from tonal layers (`bg` < `surface` < `header` < `field` < `btn`), not shadows. A dialog on
the screen sits on the `scrim`; the only shadow is under web pop-up menus (`web/app.css:130`).

## Shapes

One radius: 4 px for buttons, fields, panels, menus and dialogs. Pills (machine state, badges) and round lights
(probe contact, pin lights) are fully rounded.

```yaml
rounded:
  sm: 4px
  full: 9999px
```

## Motion & Micro-interaction

Almost nothing moves. Feedback is immediate: a pressed or hovered button brightens (`brighter(0.35)` on the
screen, `ui/widgets.slint:29`; `brightness(1.2)` on web hover, `web/app.css:53`) with no transition. Two deliberate
motions:

- **Hold to confirm**: the button fills with `warning` over 1.2 s and fires at the end; releasing early empties it
  in 120 ms (`ui/widgets.slint`, `HoldBtn`).
- **Progress**: the job progress bar eases to its new width in 300 ms (`web/app.css:115`).

An armed two-tap confirmation stays armed 4 s (`ui/main.slint:593-624`), then disarms.

```yaml
motion:
  hold-confirm:
    duration: 1200ms
    delay: 0ms
    timingFunction: linear
  hold-release:
    duration: 120ms
    delay: 0ms
    timingFunction: linear
  progress:
    duration: 300ms
    delay: 0ms
    timingFunction: ease
```

## Voice & Content Strategy

- **Language**: all UI text is French. Code, comments and this file are English.
- **Address**: « tu » everywhere, screen, web and Rust messages alike (« Choisis un fichier »).
- **Tone**: short, factual, workshop vocabulary. Say what happens to the machine (« La broche s'arrête »), never
  blame the user, no exclamation marks.
- **Capitalization**: sentence case on both front ends for buttons, titles and menus (« Zéro XY », « Fermer »).
  Only **STOP** is uppercase.
- **Terminology**: one word per concept, the same on both: « Usinage » (job), « Palpage » (probing),
  « Autonivelage » (leveling), « Surfaçage » (surfacing), « Repère de travail » (G54–G59), « Broche » with a
  relay, « Défonceuse » without, « Déverrouiller ($X) », « Démarrer » (a job), « Palper Z », « Réinitialiser le
  contrôleur », « Annuler » (a manual move; only STOP is called STOP), « Verrouiller » / « Libérer l'écran ». GRBL codes appear in parentheses after the French label.
- **Buttons**: a verb or an outcome (« Lancer le palpage Z », « Aller à X0 Y0 »); « … » when a dialog or a further
  choice follows.
- **Refusals and errors**: say why and what to do next, in one sentence (« Broche en marche : arrête-la
  d'abord… »). The same text comes from Rust for both front ends.
- **Numbers and units**: millimetres with 3 decimals for positions, a space before the unit (« 1 200 mm/min »),
  `%` for overrides.

## Components

Shared components live in `@ui/widgets.slint` for the screen; the web builds the same ones in `@web/app.js` and
styles them in `@web/app.css`.

- **Button** — screen `Btn`, web `button`. Variants by role: `button` (default, `btn`), `button-primary` (main
  action of a view), `button-success` (start, connect, contact), `button-danger` (destructive at rest: red text,
  red outline on the web), `button-danger-armed` (second tap pending), `button-toggle-on` (independent toggle
  that is on), `button-stop`. Disabled: `disabled` fill, `faint` text, never hidden.
- **STOP** — red fill, 2 px white border, Bold 18 px, fires on press (not on release), in the top bar / header,
  always enabled while connected (`ui/main.slint:382-396`, `web/app.css:59-61`).
- **PAUSE / Reprise** — one control; pause fires on press, resume on release and only if the press started on
  « Reprise » (`ui/main.slint:356-379`).
- **Segmented** — exclusive choice; the selected segment is `primary`. Screen `Segmented` and `WcsRow`, web `.seg`,
  `.modes`, `.choice` and tabs.
- **Panel** — `surface` card with a `header` title bar (icon + title + optional action). Screen `Panel`
  (`ui/widgets.slint:99-147`); web `.panel` / `foldPanel`.
- **Field** — label over value + unit, 56 px; on the screen a press opens the keypad (`Field`), on the web a
  numeric `input`.
- **Stat** — `caption` label over a value; web `.kv`, `.stats`.
- **Machine state pill** — solid state color, `on-color` text.
- **Pin lights** — X, Y, Z limit, probe, door: `field` when off, `warning` when on, `success` for the probe.
- **Feedback** — one message line per front end for results and refusals (`error` when refused); `banner` in
  `error` for a lost link; `warning` box for job warnings; `info` box for tool changes.
- **Dialogs** — screen only today: macros, GRBL settings, work offset, keypad, lock notice, on the `scrim`, below
  the top bar.
- **Navigation** — screen rail `NavItem`: active item gets a 3 px `primary` bar and a `primary` tint; web
  columns + tabs (`nav#tabs`).

```yaml
components:
  button:
    backgroundColor: "{colors.btn}"
    textColor: "{colors.text}"
    typography: "{typography.button}"
    rounded: "{rounded.sm}"
    padding: 12px
    height: "{spacing.size.target-min}"
  button-primary:
    backgroundColor: "{colors.primary}"
    textColor: "{colors.on-color}"
  button-success:
    backgroundColor: "{colors.success}"
    textColor: "{colors.on-color}"
  button-danger:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.error-text}"
  button-danger-armed:
    backgroundColor: "{colors.error}"
    textColor: "{colors.on-color}"
  button-toggle-on:
    backgroundColor: "{colors.btn}"
    textColor: "{colors.text}"
  button-disabled:
    backgroundColor: "{colors.disabled}"
    textColor: "{colors.faint}"
  button-machine:
    height: "{spacing.size.target}"
    typography: "{typography.button-lg}"
  button-stop:
    backgroundColor: "{colors.error}"
    textColor: "{colors.on-color}"
    typography: "{typography.stop}"
    height: "{spacing.size.stop}"
    rounded: "{rounded.sm}"
  segmented:
    backgroundColor: "{colors.btn}"
    textColor: "{colors.text}"
    typography: "{typography.button}"
    height: "{spacing.size.target-min}"
    rounded: "{rounded.sm}"
  segmented-selected:
    backgroundColor: "{colors.primary}"
    textColor: "{colors.on-color}"
  panel:
    backgroundColor: "{colors.surface}"
    rounded: "{rounded.sm}"
    padding: "{spacing.lg}"
  panel-header:
    backgroundColor: "{colors.header}"
    textColor: "{colors.text}"
    typography: "{typography.title}"
    height: "{spacing.size.panel-header}"
  field:
    backgroundColor: "{colors.field}"
    textColor: "{colors.text}"
    typography: "{typography.value-md}"
    rounded: "{rounded.sm}"
    height: 56px
  field-label:
    textColor: "{colors.dim}"
    typography: "{typography.caption}"
  state-pill:
    textColor: "{colors.on-color}"
    typography: "{typography.label}"
    rounded: "{rounded.full}"
  state-pill-idle:
    backgroundColor: "{colors.success}"
  state-pill-run:
    backgroundColor: "{colors.info}"
  state-pill-hold:
    backgroundColor: "{colors.warning}"
    textColor: "{colors.bg}"
  state-pill-alarm:
    backgroundColor: "{colors.error}"
  state-pill-jog:
    backgroundColor: "{colors.purple}"
  state-pill-disconnected:
    backgroundColor: "{colors.faint}"
  light-on:
    backgroundColor: "{colors.success}"
    textColor: "{colors.on-color}"
  axis-x:
    textColor: "{colors.ax-x}"
  axis-y:
    textColor: "{colors.ax-y}"
  axis-z:
    textColor: "{colors.ax-z}"
  divider:
    backgroundColor: "{colors.line}"
    height: 1px
  dialog-scrim:
    backgroundColor: "{colors.scrim}"
  toolpath-view:
    backgroundColor: "{colors.path.bg}"
  toolpath-grid:
    backgroundColor: "{colors.path.grid}"
  toolpath-rapid:
    backgroundColor: "{colors.path.rapid}"
  toolpath-done:
    backgroundColor: "{colors.path.done}"
  toolpath-cut-deep:
    backgroundColor: "{colors.path.cut-low}"
  toolpath-cut-shallow:
    backgroundColor: "{colors.path.cut-high}"
  toolpath-tool:
    backgroundColor: "{colors.path.tool}"
  nav-item:
    textColor: "{colors.dim}"
    typography: "{typography.caption}"
    height: 76px
  nav-item-active:
    textColor: "{colors.text}"
  banner-error:
    backgroundColor: "{colors.error}"
    textColor: "{colors.on-color}"
  notice-warning:
    backgroundColor: "{colors.warning}"
    textColor: "{colors.bg}"
    rounded: "{rounded.sm}"
  notice-info:
    backgroundColor: "{colors.info}"
    textColor: "{colors.on-color}"
    rounded: "{rounded.sm}"
```

## Do's and Don'ts

- Do take every color, size, radius and duration from the tokens above, on both front ends (`Pal`, `Type`, `Space`
  in `ui/theme.slint`; `:root` in `web/app.css`).
- Do give the same task the same name, fields and order on the screen and on the web.
- Do keep STOP visible on every view: never under a dialog, a menu or a scrolled area. Web dialogs are not modal
  and sit below the header.
- Do grey a control when Rust would refuse it, and show Rust's refusal text when it does; never hide it.
- Do use tabular figures for positions, feeds and times.
- Do fire STOP and Pause on the press on both front ends.
- Don't use red (`primary` or `error`) for anything but the brand, selection, destructive actions and STOP.
- Don't use a hard-coded hex color in a page or a script. Remaining exception: the toolpath colors in
  `src/job/toolpath.rs:439-446` (Rust renderer), kept equal to the `path` tokens by hand.
- Don't use font sizes outside the scale.
- Don't use fixed pressed colors: brighten the control's own color.
- Don't use 5, 14 px spacing or radii other than 4 px and full.
- Don't make a target smaller than 44 px.
- Don't write button labels in uppercase; only STOP.
- Don't use a tinted state pill: solid fill.
- Don't confirm with the browser's `confirm()` / `prompt()`: use the armed two-tap pattern (`ArmedBtn` on the
  screen, `armed()` on the web), or a dialog for a typed value.
- Don't mark a toggle's "on" state with a fill (that means "selected among several"): outline it with `primary`.
