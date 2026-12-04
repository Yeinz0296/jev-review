# jev-review

jev-review scores a draft article the way an editor would: headline, opening, clarity and whether a reader gets to the end. It also runs yes/no checks, such as "reads as AI-written" and "long stretch with no heading, image or code". The scoring is done by Jev, TypeSafe's System One model, in one cheap API call per run. It is a single Python file with no dependencies.

## Install

```sh
pipx install git+https://github.com/Yeinz0296/jev-review
uvx --from git+https://github.com/Yeinz0296/jev-review jev-review article.md
```

Or download `jev_review.py` and run `python jev_review.py article.md`. Python 3.9 or newer.

## Rust version

The same tool also exists in Rust, in the `rust/` folder. It takes the same flags, sends the same questions and prints the same output, so use whichever language you already have installed. The Python file is still the one to pick if you only want a single file to download.

```sh
cargo install --git https://github.com/Yeinz0296/jev-review jev-review
```

To build from source:

```sh
cd rust && cargo build --release
```

The binary ends up in `rust/target/release/jev-review`. Both versions read their default questions and targets from `questions.json` at the root of the repo. The Rust build embeds that file, and the Python file keeps its own copy so it still works as a single download. A Python test checks that the two match.

## API key

Get a key at [typesafe.ai](https://typesafe.ai). jev-review reads `JEV_API_KEY` from the environment. If it is not set, it looks for the nearest `.env` file, walking up from the current directory, and reads only the `JEV_API_KEY=` line. `.env.example` shows the format. Keep the key out of git.

## Usage

```sh
jev-review article.md                      # one call, scores, checks, per-section table
jev-review article.md --runs 3             # three calls, mean and min-max per metric
jev-review article.md --headline "Alt title one" --headline "Alt title two"
jev-review --compare v1.md v2.md --runs 3  # one table, a column per file
jev-review article.md --log notes.md --label "after cutting the intro"
jev-review article.md --config examples/config.json
jev-review article.md --no-targets         # scores only, always exit 0
jev-review article.md --json
jev-review article.md --title "Title" --subtitle "Deck"
jev-review article.md --price 0.05         # USD per million input tokens, for the cost line
```

Frontmatter (`title`, `subtitle`) is read from the top of the file. It handles quoted values, `[a, b]` lists and `- item` lists, and skips anything else. With no frontmatter title, the first `# ` heading becomes the title and is dropped from the body. `--title` and `--subtitle` override both.

`--log FILE` appends a Markdown block (`## label`, then the text output in a fenced block) and never rewrites the file. It works with a single file and with `--compare`.

`--config FILE.json` can set `targets`, `scores` and `checks`. A target is a number ("at least") or `{"max": n}` ("at most"); `null` drops a built-in target. A score is `[label, instructions, [criteria...]]` and a check is `[label, instructions]`. `examples/config.json` has a stricter target set and one extra check.

Exit codes: 0 when the targets are met, 1 when any is missed, 2 for a usage, config or API error. With `--compare`, it exits 0 if at least one file meets every target, and 1 if none does.

### Example output

This is an example, not a real article:

```text
3 runs: mean (min-max)
Headline                                      6.7/10 (6.5-6.8)         MISS (target >= 7) borderline  Specific and intriguing; ...
Opening                                       7.5/10 (7.3-7.8)         ok  A strong start: ...
Clarity                                       7.2/10 (7.0-7.5)         ok  Clear throughout; ...
Read to the end                               7.0/10 (6.8-7.3)         ok  Most interested readers would finish
Opening says what the reader gets             82% yes (78-85)          ok
Long stretch with no heading, image or code   35% yes (30-42)          MISS (target <= 30) borderline
Ends with a clear point or next step          74% yes (70-80)          ok
Reads as AI-written                           41% yes (35-48)          ok

Sections (would keep reading /10, clarity /10, wall % yes):
  keep  6.1  clarity  6.5  wall  72%  Why I built it
  keep  7.0  clarity  7.5  wall  18%  How it works

MISSED:
  Headline: 6.7 (target >= 7) (borderline)
  Long stretch with no heading, image or code: 35 (target <= 30) (borderline)
Borderline (target inside the min-max range): Headline, Long stretch with no heading, image or code

run 1: input tokens 12,345 · about $0.0005 at $0.042 per million input tokens (output is free)
run 2: input tokens 12,345 · about $0.0005 at $0.042 per million input tokens (output is free)
run 3: input tokens 12,345 · about $0.0005 at $0.042 per million input tokens (output is free)
total: input tokens 37,035 · about $0.0016 at $0.042 per million input tokens (output is free)
```

The price in the cost line is as of December 2026. Check [docs.typesafe.ai/models](https://docs.typesafe.ai/models) for the current one, or pass `--price`.

## Questions and targets

Scores come back from Jev as 0 to 4 and are shown out of 10. Checks are the probability of "yes", shown as a percentage. Targets are judged on the mean over runs.

| Metric | Kind | Target |
|---|---|---|
| Headline | score | at least 7 |
| Opening | score | at least 7 |
| Clarity | score | at least 7 |
| Read to the end | score | at least 7 |
| Opening says what the reader gets | check | at least 70% |
| Long stretch with no heading, image or code | check | at most 30% |
| Ends with a clear point or next step | check | at least 70% |
| Reads as AI-written | check | at most 60% |

Each section also gets three answers in the same call: would a reader keep reading through it (score), how clear it is (score), and whether it is a wall of plain paragraphs (check). The question wording is in `jev_review.py` and `questions.json`.

## Runs

Jev scores move a few points between identical runs, so one number can sit on either side of a target by chance. `--runs N` calls Jev N times and reports the mean with the min-max spread. A metric is marked borderline when its target falls inside that range, which usually means the draft needs a second look more than a rewrite.

## Tests

```sh
python -m unittest discover -s tests -v
```

The tests make no network calls. For the Rust version, run `cargo test` in `rust/`; it makes no network calls either.

## Background

This is a Python port of the copy-review panel on my own site. The article [I hired an intern for my AI agents](https://hazrien.com/articles/jev-cutting-coding-agent-tokens) was written and scored with it. TypeSafe's docs are at [docs.typesafe.ai](https://docs.typesafe.ai).

## Licence

MIT.
