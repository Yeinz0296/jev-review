# Make jev-review Rust-only

## Intent

The Rust port in `rust/` already has the same flags, questions and output as the Python tool, and its 44 tests pass. The owner wants Rust to be the only implementation from now on, so there is one codebase to maintain.

## Goals

- Remove the Python implementation: `jev_review.py`, `pyproject.toml`, `tests/`.
- Move the crate from `rust/` to the repo root, so `cargo install --git https://github.com/Yeinz0296/jev-review` works and `cargo build` runs from the top.
- Keep `questions.json` at the root as the source of the default questions and targets. The crate embeds it with `include_str!("../questions.json")`.
- Before deleting the Python tests, port the two that have no Rust counterpart:
  - `test_frontmatter_title_keeps_h1`: a frontmatter title wins, and the body keeps its `# Heading`.
  - `test_review_makes_one_call_per_run`: `runs=3` makes three HTTP calls, the model is `jev-latest`, and the mean is computed.
- Rewrite the README for Rust only: install with `cargo install`, build from source, and no Python or pipx/uvx lines.
- Clean up `.gitignore`: `rust/target/` becomes `target/`, and the Python entries go.

## Non-goals

- No change in behavior, flags, output format or exit codes.
- No new features and no dependency upgrades.

## Anti-goals

- Changing the output. The Rust code copies Python's rounding and number formatting (`round` with ties to even, `7.0` for scores). That behavior stays. Only the comments and test names that mention Python are reworded (for example `target_text_matches_python` becomes `target_text_format`).

## Approaches

1. **Move the crate to the root and delete Python (chosen).** Install and build are simplest, and the repo layout is a normal Cargo layout.
2. Keep the crate in `rust/` and delete only the Python. This is less churn, but every command needs `cd rust` or `--manifest-path`, and that suits a repo with more than one language. Rejected.
3. Keep Python and mark it deprecated. Rejected: the owner wants one codebase.

## Left to the builder

- The order of the git moves. Use `git mv` so file history follows.
- Release-profile settings in `Cargo.toml`. Leave them as they are unless something breaks.
