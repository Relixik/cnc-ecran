# Contributing

Thanks for dropping by! This is a hobby project, so nothing formal here. French or English, both are fine.

## Found a bug, have an idea or a question?

[Open an issue](https://github.com/Relixik/cnc-ecran/issues/new/choose). No need to fill in everything: what you
did, what happened and what you expected is already great. A screenshot or the G-code file helps a lot.

If the machine moved in a way it should not have, please say so in the title: those come first.

## Want to change something?

1. For anything big, open an issue first so we can talk about it. Small fixes: just send the pull request.
2. Fork, make a branch, and run `cargo run`: it starts with a built-in GRBL simulator, no CNC needed.
3. Before sending:

   ```sh
   cargo fmt --all
   cargo clippy --workspace --all-targets --all-features -- -D warnings
   cargo test --workspace --all-features
   ```

4. Open the pull request and tell in a few words what it changes, and whether you tried it on a real machine.

Good to know:

- Code and commits are in English, the interface and the manual are in French.
- Commit messages look like `feat(web): add file upload`. `git config core.hooksPath .githooks` checks it for you.
- Touching the interface? Have a look at [DESIGN.md](DESIGN.md): the screen and the web page share the same design.
- Anything that moves the machine goes through the checks in `src/actions/`, whichever interface it comes from.

Other machines, other boards, translations: all welcome. I only have a Genmitsu 4040-PRO MAX to test on.

By contributing, you agree that your work is shared under the project's licence (GPL-3.0-or-later).
