# Add resume review to jev-review

## Intent

`jev-review` already scores Markdown articles in one Jev API call per run, with `--runs`, `--compare`, `--json`, `--log`, `--config`, targets, borderline detection, and image checks. The owner wants to review resumes in the same CLI — supporting both Markdown and PDF files, standalone quality by default, optional job-description comparison (`--jd` / `--role`), and optional visual page-layout checks for PDFs (`--layout`).

## Goals

- Keep `jev-review <article.md>` and all existing article flags, output, and exit codes 100% backward compatible.
- Add a `jev-review resume` subcommand accepting `.md` and `.pdf` resumes, plus `--compare`, `--runs`, `--jd`, `--role`, `--layout`, `--config`, `--no-targets`, `--price`, `--log`, `--label`, and `--json`.
- Extract PDF text in pure Rust (`pdf-extract`) so PDF text review works on Linux, macOS, and Windows static releases with no external tools.
- Add `--layout` on PDF resumes to render up to 3 pages via `pdftoppm` into PNGs, normalize them through `images::normalize`, and send them to Jev for visual layout and crowding checks.
- Embed `resume_questions.json` at the repo root with standalone scores/checks/section metrics, plus JD scores/checks/targets enabled when `--jd` or `--role` is given, and `page` item metrics enabled when `--layout` is used.
- Reuse the existing `http`, `items`, `grade`, `report`, `images`, `env`, and `review` parsing/aggregation core.
- Update `README.md` and `GLOSSARY.md` to document `jev-review resume`.

## Non-goals

- Rewriting or editing resume files (this tool scores and grades only).
- Rendering PDFs with native C/C++ libraries (`pdfium`, `poppler` C bindings) that complicate static musl/Windows builds.
- Scoring images embedded inside Markdown resumes (ATS resumes do not use article photos).

## Anti-goals

- Breaking any existing article CLI behavior, JSON keys, exit codes, or tests.
- Letting a malformed or scanned PDF panic the binary; return a clear exit-code-2 error instead.

## Approaches

1. **Pure-Rust PDF text (`pdf-extract`) + optional `pdftoppm` for `--layout` (chosen).** PDF text scoring works out of the box on every platform and keeps static musl release builds clean. Visual page checks reuse `images::normalize` and work whenever `pdftoppm` is installed, with a clear error message when it is missing.
2. **Shell out to `pdftotext` and `pdftoppm` only.** Zero new Cargo dependencies, but fails on machines without Poppler (especially Windows users). Rejected.
3. **Native `pdfium` binding.** Bundles text and rendering, but requires shipping native platform libraries and breaks static musl builds. Rejected.

## Left to the builder

- Exact section-heading heuristics for plain-text PDFs (e.g. ALL-CAPS common resume headings).
- Exact wording of `resume_questions.json` criteria, following the plain, concrete style of `questions.json`.
- Clean placement of shared helpers between `review.rs` and `resume.rs`.
