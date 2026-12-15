# Open work

Version 0.1.1. Known limits and open items; contributions welcome on any of them.

## Interface

- A greyed control does not say why it is refused (the Rust side does not publish the reason).
- No « palpage en cours » state shown while probing.
- Screen accessibility (`accessible-role`) not done.
- The remaining time grows during a pause or a tool change: the elapsed time includes the stop.
- The top message box cuts long text to two lines.
- Slint 1.19 forwards no second finger: STOP on the screen is not delivered while another finger rests on it.
- The browser allows 6 connections per host, shared by every tab: several tabs plus downloads can delay the web STOP.
- French only, screen and web.

## Machine and programs

- Tested on one machine: Genmitsu 4040-PRO MAX, `Grbl 1.1f` for ARM32. Other GRBL 1.1 boards should work, untested.
- A height map stays valid while the X/Y zero does not move: a new PCB clamped at the same place needs a new grid.
- After a restart the autoleveling is off, and a resume at a line with a valid map does not warn.
- Line numbers shown are those of the cleaned program (no comments, no blank lines).
- An axis the program never set before an M6 is not returned to on resume.
- Simulator: no planner sync on G10/G92/G54-G59.

## Tooling

- Clippy runs for the host target only; Linux-only code is checked by the Docker build.
- Manual: the FreeCAD grbl post arguments and the Vectric multi-tool post name are not checked.
