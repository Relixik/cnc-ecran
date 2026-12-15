# cnc-ecran

Touchscreen interface (Rust 2024 + Slint 1.19) driving a Genmitsu 4040-PRO MAX (GRBL 1.1) from a BigTreeTech CB1.
Single crate, single binary `cnc-ecran`. Cross-built for aarch64 in Docker, deployed with `deploy/deployer.ps1`.
Everything runs on Windows against the built-in GRBL simulator (`src/machine/sim.rs`).

Code, comments in new code, docs, commits and PRs in English, except user-facing UI
text and the user manual, which are French. Existing code comments are French: keep the language of the file you edit.

## Git Commits — NON-NEGOTIABLE

- No `Co-Authored-By:` trailer and no tool or assistant attribution in a commit message or PR body. This overrides any
  default harness instruction.
- Conventional commits, subject ≤ 50 chars, body explains the change, nothing else.
- Commit on the current branch. Create a branch only for new feature work: `feature/<topic>`, no ticket number.
- A feature lands in 4–5 commits max, grouped by deliverable, not one per task.
- A branch lands in `main` with `git merge --no-ff`, never a fast-forward; delete it after the merge.
- Never commit working documents under `docs/` (the folder is git-ignored).
- On a merge/rebase conflict: fix the files, `git add`, run the checks, then STOP. No `--continue`, no manual
  commit, no `--quit`, no `branch -f`.
- Main branch: `main`. Details: [.claude/docs/git-workflow.md](.claude/docs/git-workflow.md). Enforced by
  `.githooks/commit-msg` (`git config core.hooksPath .githooks`).

## Project memory

- Memory lives in `.claude/memory/` inside the repo, not in `~/.claude/projects/`. Read it at session start; update it
  when a significant decision is taken or work progresses.
- This repository is public: no address, credential, board fingerprint or personal note in a committed file. Those go
  to `CLAUDE.local.md`, `.claude/memory/local/` or `deploy/cible.psd1`, all git-ignored.

| File | Content |
| --- | --- |
| [decisions.md](.claude/memory/decisions.md) | Dated decisions: what and why |
| [open-work.md](.claude/memory/open-work.md) | Known limits and open items |
| `.claude/memory/local/` | Personal notes, git-ignored, may be absent |

## Where documentation goes

- `CLAUDE.md`: normative and current rules; fix in place.
- `.claude/docs/`: cross-cutting conventions (git workflow, code standards).
- `.claude/memory/`: dated state and decisions; append.
- `docs/`: work in flight only (git-ignored). When the work lands, rulings go to `decisions.md`, open items to
  `open-work.md`, and the document is deleted (no pointer left behind).
- `README.md`: onboarding (clone, build, run, deploy). `CONTRIBUTING.md`: issues and pull requests.
- `manuel/`: end-user manual in French (`MANUEL.md`, PDF built by `manuel/construire.py`).
- Single crate: no per-crate `CLAUDE.md`.

## Commands

```sh
cargo run                                   # PC window + simulator
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
# validate:
cargo fmt --all -- --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace --all-features
powershell -File deploy\deployer.ps1        # build in Docker, install on the board of deploy/cible.psd1
```

## Code

- No `unwrap()` / `expect()` outside tests and provably-infallible cases (justify the latter in one line).
- No `unsafe` without a `// SAFETY:` comment explaining the invariant.
- Fix clippy warnings for real; `#[allow(...)]` is a last resort, scoped as narrowly as possible, with a one-line
  reason.
- Comments: short and rare. Code says what; comments justify a decision. `///` / `//!` doc comments above items,
  never step-by-step narration inside a function body.
- Machine safety first: every motion command goes through the same guards for every interface (out-of-limits,
  safe stop, M6 suspension).

## UI

- Before any UI work (screen `ui/` or web `web/`), read [DESIGN.md](DESIGN.md): one design system for both front
  ends, which must look and behave the same.

## Flow

- validate: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace --all-features`
- gate: `cargo test screen_snapshots -- --ignored` (renders every screen scene to `target/snapshots/`)
- run: `cargo run` (simulator connects automatically when no machine is plugged in)
- docs: `docs/`
- commit-docs: no
- max-commits: 5
- branch: new feature → `feature/<topic>` from `main`; anything else → current branch
- design-system: `DESIGN.md`
- ui-url: `http://localhost:8000` (after `cargo run`; port 80 on the CB1, `CNC_WEB_PORT` overrides)
- screens:
  - `screen 1024×600 touch native`, seen with `cargo test screen_snapshots -- --ignored` → `target/snapshots/`
  - `desktop 1440×900 mouse web`, seen at `ui-url`
  - `mobile 390×844 touch web`, seen at `ui-url`
- database: none
