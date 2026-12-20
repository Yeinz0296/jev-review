# jev-review

jev-review is a command-line tool that reviews a draft article before you publish it. You give it a Markdown file. It prints scores, yes/no checks and a short table for each section, the way an editor would mark up a draft.

The scoring comes from Jev, a hosted System One model from TypeSafe. Jev answers typed questions with probabilities. jev-review sends all its questions in one API call per run, so a typical review costs less than a tenth of a cent.

Score one Markdown article now:

```sh
jev-review article.md
```

New here? Do the 3 steps in "Start here". They take about 5 minutes.

## What it does

- Scores out of 10 for the headline, the opening, clarity and "would a reader finish it".
- Yes/no checks, such as "reads as AI-written" and "long stretch with no heading, image or code".
- A score for each section, so you can see where readers might stop.
- Targets for each metric. The exit code tells you if the draft passed, so you can use it in a script.

## Start here

1. Download the file for your system from [Releases](https://github.com/Yeinz0296/jev-review/releases/latest). Unpack it and put `jev-review` somewhere on your `PATH`.

   | System | File ends in |
   |---|---|
   | Linux, Intel or AMD | `x86_64-unknown-linux-musl.tar.gz` |
   | Linux, ARM | `aarch64-unknown-linux-musl.tar.gz` |
   | macOS, Apple silicon | `aarch64-apple-darwin.tar.gz` |
   | macOS, Intel | `x86_64-apple-darwin.tar.gz` |
   | Windows | `x86_64-pc-windows-msvc.zip` |

   Already have Rust? Run `cargo install jev-review` instead.

2. Get an API key at [typesafe.ai](https://typesafe.ai). Put it in a `.env` file:

   ```sh
   JEV_API_KEY=your-key-here
   ```

3. Run `jev-review article.md`.

## Where the key comes from

1. jev-review reads `JEV_API_KEY` from the environment.
2. If that is empty, it finds the nearest `.env` file. It starts in the current folder and goes up one folder at a time.
3. It reads only the `JEV_API_KEY=` line from that file.

`.env.example` shows the format. Do not commit the key to git.

## Common commands

```sh
jev-review article.md                      # one call, scores, checks, per-section table
jev-review article.md --runs 3             # three calls, mean and min-max per metric
jev-review --compare v1.md v2.md --runs 3  # one table, a column per file
jev-review article.md --json
jev-review article.md --no-targets         # scores only, always exit 0
```

## More options

```sh
jev-review article.md --headline "Alt title one" --headline "Alt title two"
jev-review article.md --log notes.md --label "after cutting the intro"
jev-review article.md --config examples/config.json
jev-review article.md --title "Title" --subtitle "Deck"
jev-review article.md --price 0.05         # USD per million input tokens, for the cost line
```

What each one does:

- `--headline` scores other titles. The tool scores the first 5 and ignores the rest.
- `--log FILE` adds a Markdown block to the end of FILE. It never changes the old text. It works with `--compare` too.
- `--config FILE.json` changes targets, scores and checks. See "Change the targets" below.
- `--title` and `--subtitle` replace the title and subtitle from the file.
- `--price` sets the price for the cost line.

## Check the images (--images)

```sh
jev-review article.md --images
jev-review article.md --images --image-base https://lakarteduh.com
```

With `--images`, Jev also sees the pictures in the article. It answers two questions per image:

1. Does the image fit the part of the article it is in?
2. Does the alt text describe the image? The tool skips this one when there is no alt text.

The answers appear in an "Images" table and in `--json`, also with `--compare`. By default they have no targets, so they do not change the exit code. See "Image targets" below.

Where images come from:

- Both `![alt](src)` and HTML `<img src="..." alt="...">` count.
- A path like `images/a.png` is read from disk, next to the article.
- A full `https://` URL is downloaded.
- A site path like `/images/a.png` needs `--image-base` with your site's URL.

Jev takes PNG or JPEG with each side from 280 to 1568 pixels. The tool fits each image to that before it sends it:

- A bigger image is shrunk. A 4000x3000 photo is sent as 1568x1176.
- A side under 280 pixels is raised to 280.
- GIF and WebP are converted to PNG.
- An image that already fits is sent as it is.

The tool prints one line for each image it changes or skips. It sends up to 10 images. It skips an image it cannot read, or one too long and thin to fit, such as 60x2000.

### Image targets

Add `image.fits` or `image.alt` to the `targets` in a `--config` file. Every image must then meet the target, or the run exits with 1:

```json
{"targets": {"image.fits": 60, "image.alt": 70}}
```

A miss shows as `MISS` in the Images table and in the `MISSED` list. A borderline image shows `borderline` and appears on the Borderline line.

Images can also move the article-level scores. In a test, two screenshots full of terminal text raised "Long stretch with no heading, image or code" from 38% to 79%. Jev reads a text-heavy screenshot as more text. A simple chart in the same places kept it near 40%.

TypeSafe marks image support as experimental. The questions and the scores can change when Jev changes.

## How it finds the title

1. It reads `title` and `subtitle` from the frontmatter at the top of the file.
2. No frontmatter title? The first `# ` heading becomes the title. The tool removes that heading from the body.
3. `--title` and `--subtitle` replace both.

Frontmatter can have quoted values, `[a, b]` lists and `- item` lists. The tool skips all other lines.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | All targets met |
| 1 | One or more targets missed |
| 2 | Usage, config or API error |

With `--compare`: 0 if one or more files meet every target. 1 if no file does.

## Read the output

The output below comes from a made-up article.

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

How to read it:

- Jev returns scores from 0 to 4. The tool shows them out of 10.
- A check shows the probability of "yes" as a percentage.
- The tool compares each target with the mean over all runs.
- "Borderline" means the target falls inside the min-max range. That usually calls for a second look at the draft before any rewrite.

The price in the cost line is from December 2026. Check [docs.typesafe.ai/models](https://docs.typesafe.ai/models) for the current price, or use `--price`.

## Default targets

Scores:

| Metric | Target |
|---|---|
| Headline | at least 7 |
| Opening | at least 7 |
| Clarity | at least 7 |
| Read to the end | at least 7 |

Checks:

| Metric | Target |
|---|---|
| Opening says what the reader gets | at least 70% |
| Long stretch with no heading, image or code | at most 30% |
| Ends with a clear point or next step | at least 70% |
| Reads as AI-written | at most 60% |

Each section also gets 3 answers in the same call:

1. Would a reader keep reading? (score)
2. How clear is it? (score)
3. Is it a wall of plain paragraphs? (check)

Each `--headline` gets one score: would a reader click it?

The question text is in `questions.json`, under `items`.

## Change the targets

Use `--config FILE.json`. The file can set `targets`, `scores` and `checks`.

- A target number means "at least".
- `{"max": n}` means "at most".
- `null` removes a built-in target.
- `kind.question` sets a target for every item of that kind. Every item must meet it.

| Item target | Means |
|---|---|
| `section.keep` | each section keeps the reader (score) |
| `section.clarity` | each section is easy to follow (score) |
| `section.wall` | each section is a wall of text (check, use `{"max": n}`) |
| `headline.score` | each `--headline` gets the click (score) |
| `image.fits`, `image.alt` | see "Image targets" above |

A miss names the item, such as `Section is a wall of text, Setup: 80 (target <= 50)`. In `--json` it is `section.wall:Setup`.
- A score is `[label, instructions, [criteria...]]`.
- A check is `[label, instructions]`.

`examples/config.json` has stricter targets and one extra check.

## Review a resume (`jev-review resume`)

Score a Markdown or PDF resume standalone, or compare it against a job description:

```sh
jev-review resume examples/resume.md
jev-review resume cv.pdf
jev-review resume cv.pdf --jd job.txt --role "Backend Engineer"
jev-review resume cv.pdf --layout              # render up to 3 PDF pages via pdftoppm and score layout
jev-review resume --compare v1.md v2.md --jd job.txt --runs 3
```

What it checks:

- **Standalone (default):** scores 10-second scan, bullet impact, clarity and structure (`>= 7`), checks "reads like a duty list" (`<= 40%`), "dense wall of text" (`<= 30%`) and "reads as AI-written" (`<= 50%`), plus per-section scores (`impact`, `clarity`, `dense`).
- **With `--jd FILE` or `--role TEXT`:** adds JD fit (`>= 7`), ATS keywords (`>= 7`), "summary targets the role" (`>= 70%`) and "missing core requirement".
- **With `--layout` (PDF only):** renders up to 3 pages with `pdftoppm` (`poppler-utils` / `poppler`), resizes them to Jev's limits and scores each page's layout and crowding (`page.layout`, `page.crowded`).

PDF text extraction is built in (pure Rust, no external tools needed). `--layout` needs `pdftoppm` on `PATH`. The default resume questions live in `resume_questions.json` and support `--config` overrides.

## Why use --runs

Jev scores change by a few points between identical runs. One run can fall on either side of a target by chance. `--runs N` calls Jev N times. The tool then shows the mean and the min-max range.

## Build from source

You need Rust from [rustup.rs](https://rustup.rs).

```sh
cargo build --release
```

The binary is `target/release/jev-review`. The build puts `questions.json` and `resume_questions.json` inside the binary. To change the questions without a new build, use `--config`.

## Tests

```sh
cargo test
```

The tests make no network calls.

## Background

This tool is a port of the copy-review panel on my own site. I wrote and scored [I hired an intern for my AI agents](https://lakarteduh.com/article/jev-cutting-coding-agent-tokens/) with it. TypeSafe's docs are at [docs.typesafe.ai](https://docs.typesafe.ai).

Built by Hazrien Nazman: [hazrien.com](https://hazrien.com/) · [lakarteduh.com](https://lakarteduh.com/) · [LinkedIn](https://www.linkedin.com/in/hazrien-nazman-a477b6141/).

## Support this project

If `jev-review` saves you time or tokens, you can support my open-source projects here:

- [Buy Me a Coffee](https://buymeacoffee.com/blokd68)

| DuitNow QR | Touch 'n Go eWallet |
|---|---|
| <img src="https://demo.hazrien.com/pay/duitnow.jpg" alt="DuitNow QR" width="220"> | <img src="https://demo.hazrien.com/pay/tng.jpg" alt="Touch 'n Go eWallet QR" width="220"> |

## Licence

MIT.
