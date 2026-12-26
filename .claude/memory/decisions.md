# Decisions

<!-- Template:
## YYYY-MM-DD — <decision>
What: ...
Why: ...
-->

## 2026-12-08 — Web interface built into `cnc-ecran`
What: replace CNCjs with a web UI served by the `cnc-ecran` binary (tiny_http + SSE + POST, canvas 2D 3D view).
Shared access like Mainsail/KlipperScreen: both UIs drive the machine, the machine state arbitrates, using the
screen's existing guard rules. PAUSE/STOP always allowed. Port 80 on the CB1.
Why: one process owns the serial port; CNCjs costs 94 MB RAM and cannot share the port. Budget 15–20 MB total.

## 2026-12-08 — The browser parses G-code, the CB1 only serves files
What: previews, the job view and the file list's dimensions/durations are computed in the browser
(`web/gcode.js`, cached in localStorage); the CB1 streams raw files. The screen keeps its own Rust parse of the
loaded file (display, time left, out-of-limits check). The page locates progress by cleaned-line index.
Why: server-side whole-file parses on web threads made RSS climb to 70 MB (glibc per-thread arenas).
Cost: the parser exists in Rust and JS; keep them in step.

## 2026-12-08 — RAM above the 20 MB target is accepted
What: the spec's 15–20 MB budget (an anti-goal above 20 MB) is waived. Measured on the CB1 with a 100k-line job and
2 browsers: 33.0 MB (peak 35.7); idle 13.2, file loaded 24.0, previews do not grow it. No further RAM work.
Why: the CB1 has plenty of free RAM, so the gain is not worth reworking the screen. Most of the excess is the
screen's own copies of the loaded file (lines 5.2 + toolpath 5.1 + `lines.clone()` 4.1 MB at job start), which
predate the web interface.

## 2026-12-10 — Safety guards from the audit
What: START/resume need the travel known and, when `$22=1`, homing done since connecting (homed state is lost
on disconnect, on any alarm but 4/5, and when the board boots into alarm). With `$22=0` the limits check is
impossible: the start is allowed with a notice. G53 moves need the axis homed. 3 s without any byte from GRBL
closes the link, except while `$H` is in flight (GRBL ignores `?` during homing). During an M6 suspension: no `$`,
homing or X/Y zero. Lines over 79 useful characters refused at load/MDI/macro. RESET refused in Run/Jog/Home.
Why: the audit found the limits check failed open and G53 moves meaningless without homing.

## 2026-12-10 — One modal G-code parser
What: `src/job/gcode.rs` is the modal-state reader for the M6 resume, the resume at a line, the toolpath and the
autoleveling. `web/gcode.js` has its own.
Why: the M6 resume lost the program's modal state (a bare Z plunge ran at rapid speed after probing).

## 2026-12-10 — Autoleveling design choices
What: after an M6 with a map active, the
usual plate probe works anywhere inside the grid (`G10 L20 P0 Z<plate + h(x,y)>`); the autoleveling panel goes
on both the screen and the web, with the same guards. Autoleveling is for PCB only (copper, clip on the copper,
direct bit contact); no wood/plastic mode.
Why: wood and plastic get flat by surfacing both faces, not by following the surface.

## 2026-12-11 — Autoleveling and surfacing as built
What: the probed grid covers the cut zone (moves below Z0) plus a margin, serpentine, double touch (F50 then
F20). The first point gets `G10 L20 P0 Z0`, so heights are relative to it and the probe offset cancels out. The
map (`config/carte-hauteurs.json`) stores the work offset X/Y and is valid only while it matches. It is never
applied on its own: the user turns it on, and it is off after a restart or a new grid. Only points below Z1 are
corrected; lines are split into ≤ 1 mm segments only where the surface is not linear; other lines are sent
verbatim. Refused: G2/G3, G93, G38, G43.1/G49, G10/G28/G30/G53/G92. |h| ≥ 1 mm refuses the map; spread > 0.15 mm
is a warning. With a map, Zero Z and the plate probe add h(x,y) and are refused outside the map. Surfacing: rows
along X, overshoot radius + 1 mm, plunge outside the part, passes to the total depth, file written to the
gcodes folder and loaded.
Why: prior-art survey (bCNC, Candle, OpenCNCPilot…) kept to what a hobby PCB needs.

## 2026-12-11 — Travel guard scope, router on its own switch
What: jogs (step and continuous) are cut to stay 0.01 mm inside the known travel, and "go to X0Y0 / Z0" is
refused when the work zero is outside it. MDI lines and macros are not checked against the travel: GRBL's own
soft limits (`$20=1`) cover them. The 710 W router is on its own switch only: the M6 banner asks to switch it off,
and REPRENDRE needs a confirmation that it spins again.
Why: a host-side check of
MDI targets would be partial (arcs, G28/G30, G53), so it was left to GRBL.

## 2026-12-11 — Spindle panel only with a relay
What: `broche_relais = 0|1` in `reglages.txt` (default 0). Without a relay the screen panel becomes
« Défonceuse » with the feed only and a switch reminder; the web hides its Broche panel and header speed. With
1, the MARCHE / ARRÊT buttons and the spindle state come back. File setting only (no toggle on screen), read at
start. MDI M3/M5 stay allowed either way.
Why: the stock machine has no relay; the spindle panel suggested it controlled the router.

## 2026-12-11 — Code layout after the file rework
What: Rust modules grouped by domain (`machine/`, `job/`, `leveling/`, `web/`, `app/`, `testutil/`), folder
modules use `mod.rs`; unit tests over ≈150 lines go to a `tests.rs` beside the module. `main.rs` only starts the
app; the screen application lives in `app/` (the GRBL event loop extracted into `app/events.rs`; `autolevel.rs`
there too since it drives `App`). Slint: one page per file under `ui/pages/`; each page declares what it uses and
the window binds it (`<=>` for what the page writes) and relays callbacks, so Rust keeps `ui.get/set/on_*`.
A new page property or callback must be declared in the page and bound in `main.slint`.
Why: files over 2000 lines mixed several subjects; bindings keep each page readable without Slint globals.

## 2026-12-11 — Firmware options and the homing switch side
What: the link asks `$I` with `$$` on connect; `[OPT:]` letters drive two things. `H` (single-axis homing): the
« Prise d'origine Z » button and `HomeZ` exist only with it. `Z` (origin forced to 0): without it (or before `$I`
is read) the travel leaves `max($27, 1)` mm on the homing side, and « Z en haut », the resume climb and the M6
resume raise go to that machine Z. MDI and macros stay unchecked against the travel (decision above), but the
console shows an orange warning while `$20=0`.
Why: review against GRBL 1.1h sources (`system.c`, `limits.c`): stock `$HZ` leaves GRBL stuck in
the homing state, and stock homing puts the switch at machine 0, so `G53 Z0` presses it again.

## 2026-12-11 — Machine-coordinate moves in programs are checked
What: at load, G53 targets and G28/G30 (counted as machine 0, GRBL's stored default) are checked against the
machine travel (same switch margin as the work-coordinate check) and block the start when outside. MDI and
macros stay unchecked (decision above); the default « Parking » macro (`G53 G0 X0 Y0`) is gone, only
« Au-dessus du zéro » ships. A G28.1-stored position elsewhere is reported as out of travel (accepted).
Why: review: with stock GRBL, machine 0 is on a homing switch, and many posts end with `G28` or `G53 Z0`.

## 2026-12-11 — The link resets a board found at rest on connect, and waits for every welcome
What: on connect the link sends only `?` (no more empty resync line). No line leaves before a welcome message:
a board that resets on port open sends its own; otherwise the link resets the board at its first state report at
rest (Idle, Alarm, Check, Hold:0, Sleep), never in Run/Jog/Home/Hold:1, and sends the reset again if no welcome
follows within 1 s; a board that sends nothing at all for 1.5 s after the port opens (ALARM:1/2 loop) gets one
reset too. Every 0x18 the link writes also waits for the welcome. During a stop or before the welcome, a start is
refused (`Ev::JobRefused`), a manual line is refused aloud (`Ev::LineRefused`), and `~` is ignored.
Why: review of the link against grbl 1.1h: GRBL keeps a half-received line (our newline ran it) and reads
nothing in Hold (old lines resumed by `~`, their `ok`s shifted onto new lines); it empties its buffer at the
start of a reset, then runs what comes next. Cost: the reset clears G92, G43.1 and the selected work system
(back to G54) on every reconnect, as a board that resets on open already did.

## 2026-12-11 — STOP trusts only a report 150 ms after its `!`; manual lines go out cleaned
What: STOP resets on Hold:0, Idle, Check or Alarm only from a report at least 150 ms after its `!` (a report in
flight tells the state from before); it resets at once only after ALARM:1/2 or during `$H`. Manual lines are
cleaned as GRBL does (spaces, comments, uppercase) before they are queued, so the console shows the cleaned text.
`$$`/`$I` are read again after a `$n=` or `$RST=` answered `ok`.
Why: review of the link: a stale Hold:0 or Alarm could reset a machine moving again (ALARM:3); a raw
line with a long comment overflowed the 128-byte buffer in Hold; guards judged on settings changed in MDI.

## 2026-12-11 — Manual lines one at a time; the link waits for every reset GRBL makes
What: a manual line (MDI, macro, probe, tool-change resume) leaves only after the previous manual line was
answered, and job lines wait behind a manual line in flight. A refused manual line drops the queued manual lines
(state reads `$G $$ $I $# $N` kept) with `Ev::LineRefused`; during a tool-change resume it aborts the job. The
resume preamble stays manual lines. 0x85 is sent again after the `ok` of a `$J=` in flight. The end of a job and
the M6 suspension need two reports at rest in a row. `[MSG:Disabled]` (`$C` off), `[MSG:Restoring defaults]` and
ALARM:6–9 make the link wait for the welcome. Connect/Disconnect during a stop wait for its reset. No status
report or welcome within 6.5 s of opening closes the link; the silence watchdog (3 s) runs from the first status
report or welcome, paused during `$H` and after ALARM:1/2; the connect-time reset is sent again 1 s after the last
one only when a report at rest comes. No fallback STOP reset in Door:2/Door:3. The startup lines `$N` are read on
connect and one that moves is reported. After a GRBL restart that left a work system other than G54, START is
blocked by an orange warning until a work system is chosen (the connect-time reset is kept).
Why: review of the link: a macro with a typo, a probe refused with error:9, or a refused resume
raise let the next lines run from the wrong height; GRBL ignores 0x85 outside Jog; GRBL answers `?` between an
`ok` and the cycle start; lines written during GRBL's own resets ran on the fresh board.

## 2026-12-11 — Resume at a line: what it refuses, how it approaches
What: the resume at a line is refused when a G92 or a relative (G91) move comes before the chosen line. On a line
in rapid (G0) the preamble goes to X/Y at the raise height and does not plunge; the program descends itself.
Otherwise the approach is `min(start + 2, program top)`. An arc continued without G2/G3 gets its code back. Every
raise, « Z en haut » and G10 L20 line carries G21; the restore line writes G93/G94. The spindle restart is one
function: without an S in the program it sends a bare M3 (the resume used S10000), as the original run did after
the connect-time reset. Resume at a line asks « la défonceuse tourne ? » like REPRENDRE after M6 (web confirm,
second OK on the screen keypad). During an M6, G92.1, M2 and M30 are refused.
Why: review: G53 retracts made the plunge land before a rapid at cutting depth; G92
and G91 depend on the tool position when GRBL read them; a program in inches left GRBL in G20 for the raise.

## 2026-12-12 — Travel side, origin changes in files, machine moves typed
What: the travel side follows GRBL's rule only: positive space when `$I` has option Z and the `$23` bit is set,
negative otherwise (also before `$I` is read; no more guess from the machine position). Files with G10, G43.1, G92
or G92.1 are refused at load, like `$` lines (G49 allowed: posts write it in their safety line). START and resume
at a line recompute the toolpath from the current position before the check. Manual lines and macros (still
unchecked against the travel) now need homing for G28/G30 as for G53, and `$HX/$HY/$HZ` need option H. With
`$22=0`, machine-coordinate refusals say homing is off. A first report at machine 0 after a welcome, from
elsewhere, drops the origin.
Why: review against grbl 1.1h: stock GRBL at machine 0 looked positive (jog 400 mm into a stop); a G92
in a file shifted the zero the check had used; a G91 program ran from where the bit was at start.

## 2026-12-12 — Probing: approach, depth, Z zeros under a map, check mode
What: the grid and the flatness check travel at Z5 at least (higher if the bit already is) and reach their first
point with the G38.2 itself, no rapid down; after the grid zero, points descend to Z-1.2 (map limit 1 mm + 0.2). While
a map holds, every Z zero adds the map height under the bit (ZÉRO Z, ZÉRO XYZ that keeps X/Y, PALPER Z, position Z =),
and console/macro lines that move the Z origin (G10/G92 with Z, G92.1, G43.1) are refused. In check mode, G10, G28.1
and G30.1 are refused (MDI, macros, TESTER). `reglages.txt` values outside the keypad ranges keep their default.
Why: review against grbl 1.1h: before the first contact the old Z0 is unknown (rapid into the copper);
GRBL writes the EEPROM in check mode without moving; a hand-typed Z zero shifted every leveled depth by h(x, y).

## 2026-12-12 — G92 and G43.1 refused by hand; simulator boots in alarm
What: the console, the web API and macros (run and save) refuse G92 and G43.1 and point to the ZÉRO buttons
(G10 L20, kept in EEPROM); G92.1 and G49 stay allowed. The simulator powers up in Alarm like grbl 1.1h with
`$22=1` and `HOMING_INIT_LOCK` (`cargo run` needs HOME or `$X` first), holds on M0 until `~`, and checks the soft
limits in check mode and for probes.
Why: review against grbl 1.1h: the reset the link sends on every STOP and reconnection clears G92 and
G43.1 without a word, so a zero typed with G92 was lost and the next job ran from the G54 zero. Refusing
them is simpler than detecting the loss after a reset, and files already refuse them.

## 2026-12-12 — The link holds the board on connect
What: on connect the link sends `!` then `?` (was `?` only, decision of 2026-12-11). GRBL ignores `!` in Alarm,
check mode, homing and Sleep; at rest it gives Hold:0, which the planned reset clears; in motion the board brakes to
Hold:0 and is reset there. STOP also resets at once in Sleep. `error:8` to a settings read the link makes itself is
not shown (asked again at rest).
Why: review against grbl 1.1h: the hold `close()` sends after a lost link goes nowhere when the USB port is
dead, so a board that does not reset on port open ran its buffer (or a jog) unwatched after a reconnection.

## 2026-12-12 — Probe feed 100 mm/min at most, unlock after a probe alarm
What: the PALPER Z feed is limited to 1–100 mm/min (keypad, web, `reglages.txt`). After ALARM:4/5, the next `$X`
(screen, web or console) also sends `G90 G80`. The flatness check rises 5 mm between points, the grid 1 mm.
Why: review: GRBL sets the zero where the axis stopped, v²/(2·$122) past the contact
(1.4 mm at 1000 mm/min with $122=100); a failed probe drops the `G90` of its sequence and leaves G91 + G38.2.

## 2026-12-12 — Map height shown at every Z zero, grid refused near the travel top
What: the map height keeps being added to a Z zero while the X/Y origin holds, even with leveling off, but PALPER Z,
ZÉRO Z and « position Z = » now show it with the map age. The grid is refused when the bit starts within 5 mm of the
top of the Z travel: its end can rise 5 mm over the first contact, which may be at the start height.
Why: review: an old map of another PCB shifted the zero unseen; the travel check was done in
the frame before the grid zero, and an ALARM:2 at the end lost the map.

## 2026-12-12 — A reset that moves the work offset Z drops the map
What: the work offset Z before each GRBL restart is compared with the first one reported after it; if it moved by
more than 0.01 mm (and the work system did not fall back from G55…), the map is deleted with a message asking for a
new Z zero and grid. The PALPER Z retract is capped as if the contact happened at the start.
Why: review: a G92/G43.1 active at the grid zero is cleared by the reset, so Z0 leaves the
map's frame while the X/Y origin that validates the map stays.

## 2026-12-12 — M6 resume returns to the M6 point; no relative M6, no G92/G43.1 by hand
What: REPRENDRE after an M6 sends the raise, then a rapid to the X/Y the program was at (mm, G90, program's work
system; an axis never set or moved by G53/G28/G30 is left alone), then the restore line and the spindle. A file whose
M6 follows relative X/Y moves, or whose first move after the M6 is relative, is refused at load. G92 and G43.1 are refused in console and macros at all times, not only with a map. PALPER Z is `G21 G90 G94`, `G38.2 Z<z - depth>`,
`G10 L20 P0 Z<plate>`, `G0 Z<plate + retract>` from the bit's work Z, depth and retract capped by the travel, and is
refused with `$13=1`. The resume at a line does not plunge when a machine move on Z comes after
the last tracked move.
Why: review: the user moves the machine during a change, so the plunge after the M6 landed
on the plate or a clamp; GRBL clears G92/G43.1 on every reset, so a resume after STOP cut by the tool length
difference; G38.2 read F20 as inverse time under G93 and a failed probe left G91.

## 2026-12-12 — Resume: unhomed machine retracts refused, F in mm/min, point tied to content
What: without Z homing, the resume at a line is refused when the program has a machine move on Z (G53/G28/G30).
A resumed line with G10/G28/G30/G53/G92 is never prefixed with G2/G3. `Modal.feed` holds mm/min as GRBL does
(inverse time as written); the restore line converts it back under G20. `reprise.txt` holds `empreinte=` (FNV-1a 64
of the file text); a file whose content changed gets no proposed line, an old point without it keeps the old rule.
Why: review: with `$22=0` the work-Z raise passed just above the stock where the program
cleared its clamps in machine Z; `G2G91G28Z0` is error:24 after the plunge; G21 F500 then G20 restored 500 in/min; a
file regenerated under the same name was offered a line in another part of the program.

## 2026-12-12 — M6: state reset at suspension, G0 before G28/G30, unhomed raise
What: at an M6 suspension the link sends `M5 G21 G90 G94`; the resume restores the program state. The restore line
takes the next program line: after an arc or a probe mode it writes G0 (not G80) before a G28/G30 line with an axis
word and no motion word. Without Z homing, REPRENDRE after an M6 raises in machine Z to the higher of the bit's
machine Z at the suspension and the program's top in the current work frame. The default macro sets `G21 G90`.
A STOP during a tool change saves the M6 line as the resume point; the travel is checked again before REPRENDRE
(new Z zero); a resume at a line whose preamble follows a machine retract and an X/Y move stays up.
Why: review: G80 then `G91G28Z0` is error:31 (GRBL refuses any axis word under G80, G28
included), which aborted the resume; manual jogs and macros ran in inches/relative after a G20/G91 program; the
work-Z raise after the new tool's probe crossed the clamps lower than the program had cleared them in G53.

## 2026-12-12 — One check for each rule
What: (1) G92/G43.1 typed by hand: one check for the console, the web and macros (run and saved). (2) Before
REPRENDRE during an M6, only the travel part of the start check runs. (3) PALPER Z uses absolute targets capped by the
travel. (4) The default macro sets `G21 G90` before its `G53 G0 Z-1`. (5) After the `G90 G80` sent on `$X`/`$H`
following ALARM:4/5, the link reads `$G` again.
Why: (2) the full check would add the G91 warning and refuse the resume of a G91 program; (4) in G20 the move would be
25.4 mm; (5) the screen kept the G91 read at the alarm and refused the next start.

## 2026-12-12 — STOP always stops; deploy refuses during a job
What: (1) STOP is a full stop on every interface, locked screen included; PAUSE is a pause. The screen lock must
never turn STOP into a pause. (2) `deploy/deployer.ps1` checks the CB1 state before restarting
the service and aborts if a job is running.
Why: (1) stop and pause are two different things. (2) Restarting the service drops the serial link mid-job.

## 2026-12-12 — PAUSE whenever connected; one closing rule
What: (1) PAUSE is enabled whenever the machine is connected, on the screen as on the web; locked, only the resume
needs unlocking. (2) The app refuses to close the serial port (disconnect, connect, restart, power-off) during a
job, a move, or while the router runs on the relay; the snapshot publishes that rule as `closing_refused` and
`deployer.ps1` reads it. (3) The probed zone and the leveling's off-map count both stop at Z0.
Why: (1) GRBL reports Idle during a G4 and until the report after a send; `!` at rest only gives a Hold:0 to resume.
(2) Three copies of the rule (Rust, PowerShell, bash) had drifted; the spindle flag alone stayed set once unplugged.
(3) A diagonal retract counted whole made the grid reach a parking point off the board.

## 2026-12-12 — One design system for screen and web (`DESIGN.md`)
What: a single `DESIGN.md` (Google DESIGN.md format, linted with `npx @google/design.md lint`) for both front ends;
`CLAUDE.md` says to read it before any UI work. Sentence-case labels (STOP excepted), armed two-tap confirmation instead of
`confirm()`/`prompt()`.
Why: both drive the same machine; what is learnt on one must hold on the other.

## 2026-12-12 — « tu » everywhere, one STOP on the web
What: the whole interface says « tu » (screen, web, Rust messages). The web has one STOP, in the header, and Pause /
Reprise is one control as on the screen.
Why: one tone and one place for each action.

## 2026-12-12 — Visual identity: workshop signage (`DESIGN.md`)
What: graphite ground, ISO 7010
colours with one meaning each (red STOP/alarm/destructive only, yellow caution, green safe, blue running, violet jog),
`primary` is now warm white (selection, active nav, main action), the machine state is a full-width band in the top
bar, STOP is a red plate on a 5 px yellow frame, Barlow Semi Condensed 500/700 replaces Roboto (body 18 px), radius
2 px, targets 48/56 px, no side stripes.
Why: the Material defaults used near-identical reds for selection and STOP. Barlow's default
digits are proportional and Slint cannot enable `tnum`: the bundled files get `tnum` frozen in with fontTools (OFL
1.1, no reserved font name).

## 2026-12-12 — Identity applied: layout rulings
What: the web follows the screen's layout — Pause in the header next to STOP, the header slot holds Déverrouiller
and the armed tool-change Reprendre (removed from the job box and the Reprendre… menu), Réinitialiser moved from
the header to a « Contrôleur » panel, armed and last. One message line on the web (local refusals merged with the
server's message, no buttons in it; « Recharger et reprendre » moved to the interrupted file's menu). File delete
is an armed menu item; upload « Remplacer » stays a dialog focused on Annuler.
Why: the same action was placed differently on the screen and the web.

## 2026-12-13 — One source for the manual
What: the user manual has one source, `manuel/MANUEL.md`; `manuel/construire.py` renders it to HTML/PDF
(no second copy of the text).
Why: the HTML copy in `construire.py` drifted from `MANUEL.md`.

## 2026-12-15 — Open source under GPL-3.0-or-later
What: the project is public under GPL-3.0-or-later, first tagged version 0.1.0. The board's address and credentials
live in `deploy/cible.psd1`, git-ignored.
Why: Slint is GPL-3.0, royalty-free or commercial, and its royalty-free licence excludes embedded devices such as the
CB1. A GPL project can use it as is.

## 2026-12-17 — Durations follow GRBL's planner, folders on the screen
What: the estimate (`Toolpath::remaining_times`, `duration` in `web/gcode.js`, kept identical) computes the junction
speed from `$11`, the acceleration limits forwards and backwards over the whole path, arcs from `$12`, and adds G4.
Pauses and tool changes no longer count in the correction of the time left. The screen lists one folder at a time
(was: three levels flattened) and can create, rename and move; the USB tab opens, on the screen and the web, on the
first folder holding anything other than a single folder (`files::start_folder`). A move is a rename to another
folder; names are checked in `job/files.rs` for both front ends.
Why: on a machine at 20 mm/s², four real jobs of 699, 700, 305 and 945 s were announced 613, 607, 286 and 521 s; the
new model gives 693, 694, 303 and 937 s. A folder could not be created from the screen, and on the web Enter in the
name dialog pressed « Annuler », the form's first submit button.

## 2026-12-24 — Comments stripped strictly, file line numbers everywhere
What: one cleaner, `grbl::clean_line` (mirrored by `web/gcode.js::clean`), strips `( … )` up to the first `)`
and everything after a `;` outside parentheses; an unclosed `(` or a stray `)` refuses the file with its line
number instead of guessing. `job::program::Program` reads a file once: cleaned lines plus the file line of each.
Every check, the 79-character limit included, runs on the cleaned line. Inside the job (toolpath, resume, link)
lines are indexed by cleaned line; everything the user reads or types (errors, progress, « Reprendre… », the
saved resume point, the history) uses file lines. The resume point key became `ligne_fichier=` and history lines
end with a `f` field: points and lines written by 0.1.2 counted cleaned lines and are no longer offered. The web
action sends the line as `file_line`, so a page still running the 0.1.2 script is refused instead of resuming one
line early. G43 is refused at load: GRBL 1.1 has no tool table and would stop the job at that line (error:20),
maybe with the bit in the stock; files from a Fanuc or Mach3 post that loaded under 0.1.2 must be regenerated.
Why: a parenthesis inside a comment turned the end of the comment into G-code and refused the file with a
misleading message, and a resume typed from the line an editor shows started elsewhere once comments preceded it.
