---
title: "I built a command-line editor that scores my drafts for a tenth of a cent"
subtitle: "jev-review is a Rust tool that grades Markdown articles with TypeSafe's Jev model in one API call, flags weak sections and AI phrasing, and logs every revision."
---

By the time I finish a technical post, I am too close to the draft to tell whether the opening pulls a reader in or whether section three turns into a slog. Asking a chat AI to review the file usually brings back polite paragraphs of generic advice and a different verdict every time. So I built `jev-review`, an open-source Rust command-line tool. It gives the same kind of markup every time: scores out of 10, yes/no checks, and a table for every section, from one call to TypeSafe's Jev model for less than a tenth of a cent.

By the end of this post you will be able to install it, score your own draft, and tell which numbers to act on and which to ignore.

## Why I built jev-review

`jev-review` started as the "Score copy" panel in my site's admin page. While drafting [I hired an intern for my AI agents](https://lakarteduh.com/article/jev-cutting-coding-agent-tokens/), I rebuilt that check as a single Python script (`jev_review.py`) to run straight from the terminal. Scoring the drafts of that post used 99,248 input tokens (about $0.004 in total), and having the check beside my editor proved useful enough that I ported it to Rust and released it under the MIT licence.

The scoring comes from Jev, a hosted model from TypeSafe. Jev does not write text. You send it your article and a list of questions, and it sends back numbers. `jev-review` asks two kinds of question:

- A score question picks a level from 0 to 4. `jev-review` shows it out of 10.
- A yes/no question returns the probability of "yes". `jev-review` shows it as a percentage.

`jev-review` splits your Markdown file at its headings, up to 12 sections. Then it sends every question about the title, the intro and each section in one request. In TypeSafe's own test, batching 13 questions over one long document was 12.2x cheaper and 11.8x faster than making 13 separate calls, with identical answers.

## Installing jev-review and setting up your key

The quickest way in is a prebuilt binary. Download the file for your system from the [Releases page](https://github.com/Yeinz0296/jev-review/releases/latest), unpack it, and put `jev-review` on your `PATH`. There are builds for Linux, macOS and Windows.

If you already have Rust, install it from crates.io instead:

```sh
cargo install jev-review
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
- `--images` also sends the PNG and JPEG images in the article, and asks whether each one fits its section and whether its alt text describes it. TypeSafe marks image support as experimental.
- `--log FILE` appends the text report to a Markdown file inside a fenced block under a `##` heading set by `--label` (defaulting to the filename). Earlier runs stay untouched, and it works with `--compare` too.

## Custom rules and scripts: --config and --json

The default questions and targets are built into the binary. To change them, write a small JSON file and pass it with `--config FILE.json`. You only list what you want to change. The repo's `examples/config.json` raises most targets and adds one new check for jargon:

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

How to read that file:

- `"headline": 8` means the headline must score at least 8.
- `{"max": 20}` means the value must be 20% or lower.
- `null` in place of a number removes that target.
- A new check is a label plus the question Jev should answer.

For scripts or publishing checks, `--json` prints structured JSON (`model`, `runs`, `metrics`, `sections`, `headlines`, `misses`, `borderline`, and `cost`) instead of text. Use `--no-targets` to print raw scores and always exit 0, or branch on the exit codes:

- `0`: all targets met (with `--compare`: at least one file meets every target).
- `1`: one or more targets missed (with `--compare`: no file passes).
- `2`: usage, config, or API error.

## How to read the output

This is the report for the draft of this post, three runs:

![Terminal output of jev-review on this article: eight metrics with their scores, two marked MISS in red, then a table with one row per section](images/report.png)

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

![The section table from the same run: keep, clarity and wall for each of the six sections. "Installing jev-review" has the lowest clarity at 5.8](images/sections.png)

In this draft, "Installing jev-review and setting up your key" has the lowest clarity, 5.8, so that is the section I would rewrite first.

Then comes `TARGETS MET` or a `MISSED:` list, plus a `Borderline` line whenever `--runs` is greater than 1. A metric is marked `borderline` (or `~` in `--compare` tables) when the target falls inside the min-max range. Treat a borderline miss as a reason to reread that section before rewriting anything.

At the bottom sits the cost line: input tokens per run (and total for multiple runs) plus estimated USD at `$0.042` per million input tokens (TypeSafe's December 2026 rate, with output free). Check [docs.typesafe.ai/models](https://docs.typesafe.ai/models) for current pricing, or pass `--price` to override it.

## Try it on your next draft

`jev-review` checks structure and readability. It does not check your facts or test your code. That part is still on you.

If you write technical posts in Markdown, try it on your next draft:

1. Download a binary from the [Releases page](https://github.com/Yeinz0296/jev-review/releases/latest).
2. Add a key from [typesafe.ai](https://typesafe.ai) to `.env`.
3. Run `jev-review draft.md --runs 3 --log scorefile.md`.
4. Open the section table and fix the one or two sections that score lowest.
