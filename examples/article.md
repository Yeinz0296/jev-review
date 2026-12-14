---
title: "I built a command-line editor that scores my drafts for a tenth of a cent"
subtitle: "jev-review is a Rust tool that grades Markdown articles with TypeSafe's Jev model in one API call, flags weak sections and AI phrasing, and logs every revision."
---

By the time I finish a technical post, I am too close to the draft to tell whether the opening pulls a reader in or whether section three turns into a slog. Asking a chat AI to review the file usually brings back polite paragraphs of generic advice and a different verdict every time. I built `jev-review`, an open-source Rust command-line tool, for a fast, repeatable markup instead: scores out of 10, yes/no checks, and a table for every section, all in one call to TypeSafe's Jev model for less than a tenth of a cent. In this post I cover why I built it, how to install it, what the main flags do, and how to read the output without chasing noise.

## Why I built jev-review

`jev-review` started as the "Score copy" panel in my site's admin page. While drafting [I hired an intern for my AI agents](https://lakarteduh.com/article/jev-cutting-coding-agent-tokens/), I rebuilt that check as a single Python script (`jev_review.py`) to run straight from the terminal. Scoring the drafts of that post used 99,248 input tokens (about $0.004 in total), and having the check beside my editor proved useful enough that I ported it to Rust and released it under the MIT licence.

The scoring comes from Jev, a hosted System One model from TypeSafe. Jev refuses to write replies or explanations. You send it structured input (TypeSafe calls it the state) and typed questions, and it returns calibrated numbers:

- Score questions rate the input on ordered levels (Jev scores 0 to 4 here, and `jev-review` scales them to 0 to 10).
- Noul questions (short for Bernoulli, a yes/no trial in statistics) return a yes/no probability, printed as a percentage.

Instead of sending separate web requests for the title, intro, and each heading, `jev-review` splits your Markdown file at its headings (up to 12 sections) and packs every question into one call. In TypeSafe's own test, batching 13 questions over one long document was 12.2x cheaper and 11.8x faster than making 13 separate calls, with identical answers.

## Installing jev-review and setting up your key

Install Rust once from [rustup.rs](https://rustup.rs). Most of the setup time goes to installing Rust and compiling; after that, `jev-review` starts right away.

```sh
cargo install --git https://github.com/Yeinz0296/jev-review
```

To build from a local checkout instead, run `cargo build --release`. That writes `target/release/jev-review` with the default `questions.json` baked into the binary, and `cargo test` runs offline with no network calls.

Next, get an API key at [typesafe.ai](https://typesafe.ai). `jev-review` looks for `JEV_API_KEY` in two places, in order:

1. Your shell environment (`export JEV_API_KEY=...`).
2. The nearest `.env` file, walking up from your current folder one level at a time.

It reads only the `JEV_API_KEY=` line and ignores the rest of `.env`. Keep `.env` out of git so you never commit a key.

## Everyday flags: runs, comparisons, headlines, and logs

Run a single review with default settings by passing a Markdown file:

```sh
jev-review article.md
```

The tool reads `title` and `subtitle` from the frontmatter (the metadata block between `---` lines at the top of the file). With no frontmatter title, it promotes the first `# ` heading and strips that line from the body. You can override either field with `--title` and `--subtitle`.

Four flags cover most day-to-day editing:

```sh
jev-review article.md --runs 3
jev-review --compare v1.md v2.md --runs 3
jev-review article.md --headline "Alt title one" --headline "Alt title two"
jev-review article.md --log scorefile.md --label "first draft"
```

What each flag does:

- `--runs N` calls Jev N times and prints the mean plus the min-max spread. Jev's numbers shift by a few tenths between identical calls, so one run near a cutoff can land on either side by luck.
- `--compare FILE...` scores several drafts and prints one side-by-side table with a column per file, useful when comparing an edited draft against the original.
- `--headline TEXT` tests alternative titles against the same draft in the same call. Pass it up to five times; any extras are ignored.
- `--log FILE` appends the text report to a Markdown file inside a fenced block under a `##` heading set by `--label` (defaulting to the filename). Earlier runs stay untouched, and it works with `--compare` too.

## Custom rules and scripts: --config and --json

Because `questions.json` is embedded in the binary, `--config FILE.json` lets you adjust targets or add questions without rebuilding. The repo includes `examples/config.json`, which tightens the defaults and adds a jargon check:

```json
{
  "targets": {
    "headline": 8,
    "opening": 8,
    "clarity": 7.5,
    "finish": 7,
    "promise": 80,
    "wall": { "max": 20 },
    "ending": 70,
    "ai": { "max": 40 },
    "jargon": { "max": 30 }
  },
  "checks": {
    "jargon": [
      "Leans on jargon",
      "Does `article` use jargon or acronyms without explaining them the first time they appear?"
    ]
  }
}
```

A plain number means "at least", `{"max": n}` means "at most", and `null` drops a built-in target. Override or add scores as `[label, instructions, [criteria...]]` and checks as `[label, instructions]`.

For scripts or publishing checks, `--json` prints structured JSON (`model`, `runs`, `metrics`, `sections`, `headlines`, `misses`, `borderline`, and `cost`) instead of text. Use `--no-targets` to print raw scores and always exit 0, or branch on the exit codes:

- `0`: all targets met (with `--compare`: at least one file meets every target).
- `1`: one or more targets missed (with `--compare`: no file passes).
- `2`: usage, config, or API error.

## How to read the output

The report opens with four scores out of 10 and four yes/no checks, judged on the mean across runs against the default targets:

| Metric | Target |
|---|---|
| Headline (/10) | at least 7 |
| Opening (/10) | at least 7 |
| Clarity (/10) | at least 7 |
| Read to the end (/10) | at least 7 |
| Opening says what the reader gets | at least 70% |
| Long stretch with no heading, image or code | at most 30% |
| Ends with a clear point or next step | at least 70% |
| Reads as AI-written | at most 60% |

Next to each score, `jev-review` prints the matching criteria sentence from `questions.json`, so you see what a `7.5/10` means without memorising the rubric.

Below that sits the per-section table. Every `#`, `##`, or `###` heading (up to 12, ignoring hashes inside code fences) gets three numbers in the same call: `keep` (would a reader keep reading, /10), `clarity` (/10), and `wall` (% yes for a wall of plain paragraphs). That table is where I start editing: I go straight to the heading where `keep` dips or `wall` spikes.

Then comes `TARGETS MET` or a `MISSED:` list, plus a `Borderline` line whenever `--runs` is greater than 1. A metric is marked `borderline` (or `~` in `--compare` tables) when the target falls inside the min-max range. Treat a borderline miss as a reason to reread that section before rewriting anything.

At the bottom sits the cost line: input tokens per run (and total for multiple runs) plus estimated USD at `$0.042` per million input tokens (TypeSafe's December 2026 rate, with output free). Check [docs.typesafe.ai/models](https://docs.typesafe.ai/models) for current pricing, or pass `--price` to override it.

## Try it on your next draft

`jev-review` checks structure and readability; verifying facts and testing code still stay on you. Within that scope, it gives you a cheap, repeatable check on what readers notice first: the headline, the opening, walls of text, AI phrasing, and sections that drag.

If you write technical posts in Markdown, install it with `cargo install --git https://github.com/Yeinz0296/jev-review`, add a key from [typesafe.ai](https://typesafe.ai), and run `jev-review draft.md --runs 3 --log scorefile.md` before you publish. Check the section table first, fix the one or two spots that sag, and ignore borderline numbers when you wrote a line that way on purpose.
