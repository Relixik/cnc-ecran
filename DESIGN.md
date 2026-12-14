---
version: alpha
name: cnc-ecran
description: >-
  Workshop-signage control surface for a CNC router, shared by the 1024x600 touchscreen (Slint) and the web
  interface (HTML/CSS): graphite ground, ISO 7010 safety colours, the machine state as a full-width sign band.
  Same tokens and components on both; only layout and pointer behaviour differ.
---

# cnc-ecran design system

## Overview

**Identity: workshop signage.** The interface borrows the language every workshop already reads on its walls: the
ISO 7010 safety colours and DIN-style lettering. It lends four things only, as an Operate surface should: type,
palette, density and one signature move. Navigation, panels and controls stay standard.

The scene: one person standing at arm's length of a 7-inch 1024 x 600 touch panel next to a running spindle, in a
lit, dusty workshop, glancing between the bit and the screen. The web serves preparation at a desk and monitoring
from a phone in the workshop. Hence a dark graphite ground (no glare next to the work, quiet on a cheap LCD all
day), colours that mean exactly what the signs on the wall mean, and large condensed type.

- **Colour carries meaning, never decoration**: red is STOP, alarm and destruction only; yellow is caution (hold,
  door, an armed confirmation); green is safe (idle, contact); blue is the machine running. Information and
  selection are black and white, as on a sign.
- **Signature move: the state band.** The whole top bar, from the rail to the commands, takes the machine state
  colour with the state name in large type. It reads from across the workshop. STOP sits beside it as an
  emergency-stop plate: red on a yellow frame (ISO 13850).
- **Industrial, calm and unambiguous**: flat graphite layers, sharp 2 px corners, condensed medium/bold type,
  numbers that do not jump.

One system, two front ends that look and behave the same:

- **Screen**: Slint 1.19 on a fixed 1024 x 600 touchscreen. Tokens `@ui/theme.slint`, components
  `@ui/widgets.slint`, shell `@ui/main.slint`, pages under `ui/pages/`.
- **Web**: plain HTML/CSS/JS on a desktop browser or a phone. Tokens `@web/app.css` (`:root`), DOM built in
  `@web/app.js`, toolpath view `@web/view3d.js`.

The tokens below are normative for both. The palette is copied by hand in `ui/theme.slint` and `web/app.css`
(identical values): change both together. Where the code still departs from this file, the Do's and Don'ts list the
current exceptions.

Safety comes before style and is part of the system: STOP is always visible and never covered, every enabled state
mirrors the Rust guards (`actions::check`), PAUSE and STOP are distinct, the screen locks during a job.

## Colors

Graphite surfaces stacked by lightness, a white selection, the four ISO 7010 safety colours, a violet for manual
motion, three axis colours.

- **Surfaces** (`bg` → `surface` → `header` → `field` → `btn`): each layer a little lighter; no shadows.
- **Text**: `text` for content, `dim` for labels and captions, `faint` for disabled text and the disconnected
  state. Light tints (`error-text`, `success-text`, `warning-text`, `info-text`) carry state text on graphite. On a
  solid `success`, `info`, `error` or `purple` fill, text is `on-color` (white); on `warning` and `primary` it is
  `bg`.
- **Selection** `primary` (warm white) with `bg` text: the selected segment, the active navigation item and the main
  action of a view. White is the sign's information colour; it never competes with a safety colour.
- **Safety colours**, one meaning each, the same on both front ends:
  - `error` red: STOP, alarm, destructive actions. Nothing else is red.
  - `warning` yellow: hold, door, armed two-tap confirmation, the hold-to-confirm fill, job warnings, the STOP
    frame.
  - `success` green: idle, connect, start, probe contact.
  - `info` blue: running (a job).
  - `purple` violet: manual motion (jog), homing and check mode, outside the ISO set on purpose so it never reads
    as an order.
  - `faint`: disconnected.
- **Axes**: `ax-x` red, `ax-y` green, `ax-z` blue for axis letters and plates, jog arrows and the toolpath view. They are
  lighter than the safety colours and only ever appear with their axis letter.
- **Toolpath**: the `path` group is the palette of the toolpath renderers (`src/job/toolpath.rs` for the screen,
  `web/view3d.js` for the web); cuts shade from `cut-low` (deep) to `cut-high` (shallow) in the running blue, the
  part already cut is `done` in the safe green, the tool is white.
- **Scrim**: the backdrop behind a dialog on the screen.

```yaml
colors:
  bg: "#16181a"
  surface: "#202326"
  header: "#272b2f"
  field: "#2a2e32"
  btn: "#33383d"
  disabled: "#232629"
  line: "#3a4047"
  text: "#f2f2ee"
  dim: "#a3a9ae"
  faint: "#70767d"
  on-color: "#ffffff"
  primary: "#f2f2ee"
  success: "#1a7f45"
  warning: "#f5c400"
  info: "#1d5fbf"
  error: "#d7261e"
  purple: "#7546c2"
  error-text: "#ff8f86"
  success-text: "#7fd8a4"
  warning-text: "#ffe07a"
  info-text: "#94bfff"
  scrim: "#000000b0"
  ax-x: "#e5484d"
  ax-y: "#3db46d"
  ax-z: "#3b8beb"
  path:
    bg: "#121416"
    grid: "#4a5057"
    rapid: "#7a8087"
    done: "#7fd8a4"
    cut-low: "#1d5fbf"
    cut-high: "#94bfff"
    tool: "#ffffff"
```

Contrast (WCAG, measured): `text` on `surface` 14.1, `dim` on `btn` 5.0, `on-color` on `success` 5.0, on `error`
5.0, on `info` 6.1, on `purple` 6.2, `bg` on `warning` 10.8, `bg` on `primary` 15.9, `bg` on the axis plates 4.6 or
more. `faint` on `disabled` is 3.3 (disabled text, exempt).

## Typography

**Barlow Semi Condensed**, Medium 500 and Bold 700 only (two weights: the CB1 is a small board), bundled with the
screen and served to the web. A DIN 1451 descendant: the lettering of road and workshop signs, narrow enough to set
large on 1024 x 600. Medium is the working weight for text, labels, buttons; Bold for titles, values, the state
band, STOP and axis letters. DejaVu Sans Mono for G-code, the console and `$$` settings, with `ui-monospace,
Consolas` as the web fallback.

Barlow's default figures are proportional (digit advances 309 to 507 units, measured on
`BarlowSemiCondensed-Medium.ttf` with fontTools) and Slint 1.19 cannot switch OpenType features. The bundled files
are therefore a copy with the `tnum` feature frozen into the default glyphs (fontTools, OFL 1.1 without a reserved
font name), so every number is tabular on both front ends without a feature switch. The web still sets
`font-variant-numeric: tabular-nums`.

Sizes are set for arm's length on a 7-inch panel (body 18 px or more); the condensed face
keeps them at the width of the former 15–16 px Roboto. Body is 18 px on both front ends.

```yaml
typography:
  caption:
    fontFamily: Barlow Semi Condensed
    fontSize: 14px
    fontWeight: 500
  label:
    fontFamily: Barlow Semi Condensed
    fontSize: 15px
    fontWeight: 500
  body:
    fontFamily: Barlow Semi Condensed
    fontSize: 18px
    fontWeight: 500
  button:
    fontFamily: Barlow Semi Condensed
    fontSize: 18px
    fontWeight: 500
  button-lg:
    fontFamily: Barlow Semi Condensed
    fontSize: 20px
    fontWeight: 500
  title:
    fontFamily: Barlow Semi Condensed
    fontSize: 20px
    fontWeight: 700
  value-md:
    fontFamily: Barlow Semi Condensed
    fontSize: 28px
    fontWeight: 700
    fontFeature: "tnum"
  value-lg:
    fontFamily: Barlow Semi Condensed
    fontSize: 34px
    fontWeight: 700
    fontFeature: "tnum"
  state:
    fontFamily: Barlow Semi Condensed
    fontSize: 28px
    fontWeight: 700
    letterSpacing: 0.5px
  stop:
    fontFamily: Barlow Semi Condensed
    fontSize: 24px
    fontWeight: 700
    letterSpacing: 1px
  mono:
    fontFamily: DejaVu Sans Mono
    fontSize: 14px
    fontWeight: 400
```

## Layout

Spacing follows a 2 px step up to 12 and then 16: gaps between related controls 4–8 px, inside panels 8–12 px,
between panels 8 px. Density stays high: one main task per screen, nothing scrolls on the screen's main task.

- **Screen** (`screen 1024×600 touch native`, fixed, `ui/main.slint`): navigation rail 88 px on the left, top bar
  60 px. Brand « CNC » above the rail; the state band fills the top bar from the rail to the commands (lock, homing,
  PAUSE / Reprise, STOP plate). Dialogs start at y = 60 so the top bar, and STOP, stay reachable. Seen with
  `cargo test screen_snapshots -- --ignored`.
- **Desktop web** (`desktop 1440×900 mouse web`): the header is the state band, with the link controls and the STOP
  plate at its right; three columns below — controls (`clamp(340px, 21vw, 420px)`), job and toolpath (`1fr`),
  files / console / camera (`clamp(440px, 27vw, 540px)`) — 8 px gap and padding. Hover brightens like a press.
- **Mobile web** (`mobile 390×844 touch web`): one column; the state band sticks to the top with the state name
  (`title` size) and the STOP plate, so STOP stays on screen while the page scrolls. Touch sizes as on the screen.
- Same task, same name and same grouping on both: a panel called « Palpage Z » holds the same fields in the same
  order on the screen page and in the web column.

Touch targets (touch only, dusty fingers): 48 px minimum with 8 px between targets; 56 px
for machine commands (jog, zero, start, probe); STOP 56 px including its 5 px frame.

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
    target-min: 48px
    target: 56px
    stop: 56px
    stop-frame: 5px
    panel-header: 48px
    top-bar: 60px
    nav-rail: 88px
    axis-plate: 36px
```

## Elevation & Depth

Flat. Hierarchy comes from tonal layers (`bg` < `surface` < `header` < `field` < `btn`) and 1 px `line` rules, not
shadows. A dialog on the screen sits on the `scrim`; the only shadow is under web pop-up menus (offset and blur,
no halo). The STOP frame is a solid border, not a glow.

## Shapes

Sharp, like a sign plate: 2 px for buttons, fields, panels, menus, dialogs, badges and axis plates; 0 for the state
band and the navigation rail. Only round lights (probe contact, pin lights) are fully round. No pills.

```yaml
rounded:
  none: 0px
  sm: 2px
  full: 9999px
```

## Motion & Micro-interaction

Almost nothing moves; nothing animates while idle (the CB1 redraws only on change). Feedback is immediate: a
pressed or hovered control brightens its own colour (`brighter(0.35)` on the screen, `brightness(1.2)` on the web)
with no transition. The state band changes colour at once, never with a fade. Two deliberate motions:

- **Hold to confirm**: the button fills with `warning` over 1.2 s and fires at the end; releasing early empties it
  in 120 ms (`HoldBtn`).
- **Progress**: the job progress bar eases to its new width in 300 ms (web).

An armed two-tap confirmation stays armed 4 s, then disarms.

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
    timingFunction: ease-out
```

## Voice & Content Strategy

- **Language**: all UI text is French. Code, comments and this file are English.
- **Address**: « tu » everywhere, screen, web and Rust messages alike (« Choisis un fichier »).
- **Tone**: short, factual, workshop vocabulary. Say what happens to the machine (« La broche s'arrête »), never
  blame the user, no exclamation marks.
- **Capitalization**: sentence case on both front ends for buttons, titles, menus and the state band (« Prêt »,
  « En pause », « Zéro XY », « Fermer »). Only **STOP** is uppercase.
- **Terminology**: one word per concept, the same on both: « Usinage » (job), « Palpage » (probing),
  « Autonivelage » (leveling), « Surfaçage » (surfacing), « Repère de travail » (G54–G59), « Broche » with a
  relay, « Défonceuse » without, « Déverrouiller ($X) », « Démarrer » (a job), « Palper Z », « Réinitialiser le
  contrôleur », « Annuler » (a manual move; only STOP is called STOP), « Verrouiller » / « Libérer l'écran ». GRBL
  codes appear in parentheses after the French label.
- **Buttons**: a verb or an outcome (« Lancer le palpage Z », « Aller à X0 Y0 »); « … » when a dialog or a further
  choice follows.
- **Refusals and errors**: say why and what to do next, in one sentence (« Broche en marche : arrête-la
  d'abord… »). The same text comes from Rust for both front ends.
- **Numbers and units**: millimetres with 3 decimals for positions, a space before the unit (« 1 200 mm/min »),
  `%` for overrides.

## Components

Shared components live in `@ui/widgets.slint` for the screen; the web builds the same ones in `@web/app.js` and
styles them in `@web/app.css`.

- **State band** — the top bar (screen) / header (web) filled with the state colour: `success` « Prêt », `info`
  running, `warning` hold, door and tool change (« Changement d'outil », `bg` text), `error` alarm, `purple` jog / homing / check mode, `faint`
  disconnected. State name in `state` type, then the work system and the port in `label` type. Replaces the state
  pill everywhere.
- **STOP plate** — `error` fill, 5 px `warning` frame, Bold 24 px « STOP » with the stop icon, fires on press (not
  on release), at the right of the state band, always enabled while connected.
- **PAUSE / Reprise** — one control; « Pause » on `warning` (`bg` text), « Reprise » on `success`. Pause fires on
  press, resume on release and only if the press started on « Reprise ».
- **Button** — screen `Btn`, web `button`. Variants by role: `button` (default, `btn`), `button-primary` (main action
  of a view: `primary` fill, `bg` text), `button-success` (start, connect, contact), `button-danger` (destructive at
  rest: `surface` fill, `error-text`, 1 px `error` border all round), `button-danger-armed` (second tap pending:
  `warning` fill, `bg` text, « Appuie encore… »), `button-toggle-on` (independent toggle that is on: 2 px `primary`
  border all round), `button-stop`. Disabled: `disabled` fill, `faint` text, never hidden.
- **Segmented** — exclusive choice; the selected segment is `primary` with `bg` text, Bold. Screen `Segmented` and
  `WcsRow`, web `.seg`, `.modes`, `.choice` and tabs.
- **Panel** — `surface` block; its title line (icon in `dim` + `title` + optional action) sits on the same
  `surface` with a 1 px `line` rule under it, no filled header bar. Screen `Panel`; web `.panel` / `foldPanel`.
- **Field** — label over value + unit, 56 px, `field` fill, 1 px `line` border all round; focused or editing: 2 px
  `primary` border. On the screen a press opens the keypad, on the web a numeric `input`.
- **Axis readout** — read like a dimension on a drawing, flat on the panel: axis letter in `value-lg` Bold in its
  axis colour (no plate), the value in `value-lg` between two `dim` dimension half-lines (`|<- 12.500 ->|`), the
  machine position centred under it in `caption`, the zero button at the right; rows split by a 1 px `line` rule, no
  `field` fill (a press tints the row `field`). Screen `DimLine`; web `.dim`. Compact strip (job page) and the probe
  page keep 28 / 36 px axis plates.
- **Select row** — list item (ports, files, history): `field` fill; selected: `primary` tint at 14 % and a 2 px
  `primary` border all round.
- **Stat** — `caption` label over a value; web `.kv`, `.stats`.
- **Pin lights** — X, Y, Z limit, probe, door: round, `field` when off, `warning` when on, `success` for the probe.
- **Feedback** — one message line per front end for results and refusals: `surface` with a 1 px border all round in
  the state colour and the matching `-text` tint (`error` when refused); lost link: a full `error` band; job
  warnings: `warning` box with `bg` text; tool changes: `info` box. The leveling map state uses the same bordered
  box (`success` / `warning` / `error`).
- **Dialogs** — screen only today: macros, GRBL settings, work offset, keypad, lock notice, on the `scrim`, below
  the top bar.
- **Navigation** — screen rail `NavItem`: active item filled with `primary`, icon and label in `bg`; web columns +
  tabs (`nav#tabs`), active tab the same.
- **Icons** — Material Design Icons paths (`ui/icons.slint`), one 24 px grid, filled; the web draws the same paths.

```yaml
components:
  state-band:
    textColor: "{colors.on-color}"
    typography: "{typography.state}"
    rounded: "{rounded.none}"
    height: "{spacing.size.top-bar}"
  state-band-idle:
    backgroundColor: "{colors.success}"
  state-band-run:
    backgroundColor: "{colors.info}"
  state-band-hold:
    backgroundColor: "{colors.warning}"
    textColor: "{colors.bg}"
  state-band-alarm:
    backgroundColor: "{colors.error}"
  state-band-jog:
    backgroundColor: "{colors.purple}"
  state-band-disconnected:
    backgroundColor: "{colors.faint}"
  button:
    backgroundColor: "{colors.btn}"
    textColor: "{colors.text}"
    typography: "{typography.button}"
    rounded: "{rounded.sm}"
    padding: 12px
    height: "{spacing.size.target-min}"
  button-primary:
    backgroundColor: "{colors.primary}"
    textColor: "{colors.bg}"
  button-success:
    backgroundColor: "{colors.success}"
    textColor: "{colors.on-color}"
  button-danger:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.error-text}"
  button-danger-armed:
    backgroundColor: "{colors.warning}"
    textColor: "{colors.bg}"
  button-toggle-on:
    backgroundColor: "{colors.btn}"
    textColor: "{colors.text}"
  button-disabled:
    backgroundColor: "{colors.disabled}"
    textColor: "{colors.faint}"
  button-machine:
    height: "{spacing.size.target}"
    typography: "{typography.button-lg}"
  button-pause:
    backgroundColor: "{colors.warning}"
    textColor: "{colors.bg}"
    typography: "{typography.button-lg}"
  button-resume:
    backgroundColor: "{colors.success}"
    textColor: "{colors.on-color}"
    typography: "{typography.button-lg}"
  button-stop:
    backgroundColor: "{colors.error}"
    textColor: "{colors.on-color}"
    typography: "{typography.stop}"
    height: "{spacing.size.stop}"
    rounded: "{rounded.sm}"
  stop-frame:
    backgroundColor: "{colors.warning}"
    width: "{spacing.size.stop-frame}"
  segmented:
    backgroundColor: "{colors.btn}"
    textColor: "{colors.text}"
    typography: "{typography.button}"
    height: "{spacing.size.target-min}"
    rounded: "{rounded.sm}"
  segmented-selected:
    backgroundColor: "{colors.primary}"
    textColor: "{colors.bg}"
  panel:
    backgroundColor: "{colors.surface}"
    rounded: "{rounded.sm}"
    padding: "{spacing.md}"
  panel-title:
    backgroundColor: "{colors.surface}"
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
  axis-plate-x:
    backgroundColor: "{colors.ax-x}"
    textColor: "{colors.bg}"
    rounded: "{rounded.sm}"
    size: "{spacing.size.axis-plate}"
  axis-plate-y:
    backgroundColor: "{colors.ax-y}"
    textColor: "{colors.bg}"
    rounded: "{rounded.sm}"
    size: "{spacing.size.axis-plate}"
  axis-plate-z:
    backgroundColor: "{colors.ax-z}"
    textColor: "{colors.bg}"
    rounded: "{rounded.sm}"
    size: "{spacing.size.axis-plate}"
  axis-value:
    textColor: "{colors.text}"
    typography: "{typography.value-lg}"
  select-row:
    backgroundColor: "{colors.field}"
    textColor: "{colors.text}"
    height: "{spacing.size.target-min}"
    rounded: "{rounded.sm}"
  light-off:
    backgroundColor: "{colors.field}"
    rounded: "{rounded.full}"
  light-on:
    backgroundColor: "{colors.warning}"
    rounded: "{rounded.full}"
  light-contact:
    backgroundColor: "{colors.success}"
    rounded: "{rounded.full}"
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
    backgroundColor: "{colors.primary}"
    textColor: "{colors.bg}"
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
  message-error:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.error-text}"
    rounded: "{rounded.sm}"
  message-success:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.success-text}"
    rounded: "{rounded.sm}"
  message-warning:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.warning-text}"
    rounded: "{rounded.sm}"
  message-info:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.info-text}"
    rounded: "{rounded.sm}"
  menu:
    backgroundColor: "{colors.header}"
    textColor: "{colors.text}"
    rounded: "{rounded.sm}"
```

## Do's and Don'ts

- Do take every colour, size, radius and duration from the tokens above, on both front ends (`Pal`, `Type`, `Space`
  in `ui/theme.slint`; `:root` in `web/app.css`).
- Do give the same task the same name, fields and order on the screen and on the web.
- Do keep STOP visible on every view: never under a dialog, a menu or a scrolled area. Web dialogs are not modal
  and sit below the header.
- Do show the machine state as the state band on every target; never as a small pill.
- Do grey a control when Rust would refuse it, and show Rust's refusal text when it does; never hide it.
- Do use tabular figures for positions, feeds and times (the bundled Barlow files have them by default).
- Do fire STOP and Pause on the press on both front ends.
- Do draw every icon from `ui/icons.slint` paths, on the web too.
- Don't use red (`error`) for anything but STOP, alarm and destructive actions. Selection, navigation and the main
  action are `primary` white; the brand « CNC » is `text`.
- Don't use yellow (`warning`) for anything but caution: hold, door, armed confirmation, hold-to-confirm, job
  warnings, the STOP frame.
- Don't use a hard-coded hex colour in a page or a script. Remaining exception: the toolpath colours in
  `src/job/toolpath.rs` (Rust renderer), kept equal to the `path` tokens by hand.
- Don't use font sizes outside the scale, or a weight other than 500 and 700 (DejaVu Sans Mono 400 excepted).
- Don't use fixed pressed colours: brighten the control's own colour.
- Don't use 5, 14 px spacing, or radii other than 0, 2 px and full.
- Don't make a touch target smaller than 48 px, or a machine command smaller than 56 px.
- Don't write button labels in uppercase; only STOP.
- Don't confirm with the browser's `confirm()` / `prompt()`: use the armed two-tap pattern (`ArmedBtn` on the
  screen, `armed()` on the web), or a dialog for a typed value.
- Don't mark a toggle's "on" state with a fill (that means "selected among several"): outline it with `primary`.

Generic patterns measured on 2026-12-12 and banned; each one still in the code is a gap to close:

- Don't ship the framework's default palette: the Material Design swatches (`#121212`, `#1e1e1e`, `#2e7d32`,
  `#fb8c00`, `#1565c0`, `#d32f2f`, `#8e24aa`, the 200/400 tints) in `ui/theme.slint:4-37` and `web/app.css:8-14`.
- Don't use Roboto, the Android/Material default face (`ui/main.slint:6-8`, `:27`; `web/app.css:1-3`), nor bundle a
  third weight.
- Don't use two near-identical reds for two meanings (former red `primary` `#d41216` for selection beside `error`
  for STOP; `primary` is white now).
- Don't put a coloured bar down one side of a box, in any colour or state: use a full border, a tint or the axis
  plate. Found: `NavItem` (`ui/widgets.slint:264`), `SelectRow` (`ui/widgets.slint:494`), axis readouts
  (`ui/pages/dashboard.slint:96`, `ui/pages/probe.slint:61`, `ui/pages/probe.slint:130`,
  `ui/pages/leveling.slint:88`), `.file.sel` (`web/app.css:198`), `.map-state` (`web/app.css:252-255`), the
  bottom-border notice (`web/app.css:46`).
- Don't use the Material "filled field" underline (`web/app.css:128`, `:135`): bordered field instead.
- Don't use Unicode glyphs as icons: `✕` (`web/index.html:26`, `:30`, `web/app.js:1001`), `⋯` (`web/app.js:659`),
  `↑`/`↓` sort marks (`web/app.js:645`), `−`/`+` zoom buttons (`web/app.js:1456`, `ui/pages/job.slint:66`). Text
  minus signs in labels (« X− », « −10 ») stay: they are text.
- Don't give every panel a filled header bar: one `line` rule under the title is enough.
- Don't pick light or dark by category habit: the dark ground is chosen for the scene (glare next to the work, an
  LCD on all day) and stays.
- Leave as is: the panel structure per task (an Operate screen, not a card grid), the mono face for G-code and the
  console only, the single menu shadow, the Material Design Icons paths (a real library, one grid).
