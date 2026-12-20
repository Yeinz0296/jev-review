# Resume Review Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add `jev-review resume` supporting Markdown and PDF resumes, standalone and `--jd`/`--role` scoring, and `--layout` visual PDF page checks while keeping article mode backward compatible.

**Architecture:** Embed a dedicated `resume_questions.json` rubric loaded by `Questions::resume_defaults(with_jd)`. Add a focused `src/resume.rs` module for Markdown/PDF text extraction (`pdf-extract`), PDF page rendering (`pdftoppm` + `images::normalize`), and Jev payload construction, reusing `review::parse_run`, `review::aggregate`, `items`, `grade`, and `report`. Wire `Command::Resume` into `src/main.rs` via `clap` subcommands while preserving bare `jev-review <article.md>`.

**Tech Stack:** Rust 2021, `clap` 4, `serde_json` 1, `image` 0.25, `ureq` 3, `pdf-extract` 0.12, external `pdftoppm` (optional, `--layout` only).

**Spec:** `docs/superpowers/specs/2026-12-20-resume-review-design.md`

## Global Constraints

- Keep `jev-review <article.md>` and all 80 existing tests passing with zero behavior change.
- Pure-Rust PDF text extraction (`pdf-extract`); no native C/C++ library bindings.
- Exit codes remain: `0` targets met, `1` targets missed, `2` usage/config/API/PDF error.
- Never panic on malformed, encrypted, or scanned PDFs; return `ReviewError` (exit code 2).
- Tests make zero network calls.

## Review Focus

- **Scanned / image-only PDF without selectable text:** `read_resume` returns a clear `ReviewError` telling the user the PDF has no selectable text rather than sending empty text to Jev. (Tested in Task 2.)
- **`--layout` passed on a Markdown resume:** `review_resume` or CLI validation rejects `--layout` with a clear exit-code-2 message (`--layout requires a PDF resume`). (Tested in Task 5.)
- **`pdftoppm` missing on PATH when `--layout` is used:** `render_pdf_pages` returns a clear `ReviewError` naming `pdftoppm` and how to install Poppler instead of panicking. (Tested in Task 3.)
- **PDF resume with ALL-CAPS plain-text headings (no `#`/`##` Markdown):** `parse_resume_text` still detects standard resume sections (`PROFILE`, `WORK EXPERIENCE`, `SKILLS`, `EDUCATION`, etc.) so per-section scores populate. (Tested in Task 2.)
- **Relative path collision with subcommand name:** passing `./resume.md` or `article.md` still routes to article mode without triggering `Command::Resume`. (Tested in Task 5.)

---

### Task 1: Add `resume_questions.json` and `Questions::resume_defaults`

**Files:**
- Create: `resume_questions.json`
- Modify: `src/questions.rs`
- Modify: `src/items.rs`

**Interfaces:**
- Produces in `src/questions.rs`: `pub fn Questions::resume_defaults(with_jd: bool) -> Questions`
- Consumes in `src/items.rs`: `levels(criteria, q)` resolves `Criteria::From` from `q.scores` (already works; verify with test).

- [ ] **Step 1: Write failing tests in `src/questions.rs`**

Add tests `resume_defaults_standalone_and_with_jd` and `resume_config_overrides_work`:
- `Questions::resume_defaults(false)` has scores `["scan", "impact", "clarity", "structure"]`, checks `["duties", "wall", "ai"]`, item kinds `["section", "page"]`, and targets for all 7 standalone metrics (`duties` max 40, `wall` max 30, `ai` max 50, scores min 7).
- `Questions::resume_defaults(true)` appends JD scores `["jd_fit", "ats"]`, JD checks `["missing_req", "summary_fit"]`, and JD targets (`jd_fit` min 7, `ats` min 7, `summary_fit` min 70).
- `Questions::resume_defaults(true).with_config(&json!({"targets": {"page.layout": 7, "jd_fit": 8}}))` succeeds and updates targets.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --manifest-path /home/hazrien/Desktop/Project/Personal/jev-review/Cargo.toml resume_defaults`
Expected: FAIL (`resume_defaults` not found).

- [ ] **Step 3: Create `resume_questions.json` and implement `Questions::resume_defaults(with_jd: bool)`**

Create `resume_questions.json` at repo root with `scores`, `checks`, `jd_scores`, `jd_checks`, `items` (`section` with `impact`/`clarity`/`dense`; `page` with `layout`/`crowded`, `hide_when_empty: true`, `compare: true`), `targets`, and `jd_targets`.
Embed it in `src/questions.rs` via `include_str!("../resume_questions.json")` and implement `Questions::resume_defaults(with_jd: bool) -> Questions` sharing the existing JSON parsing helpers.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --manifest-path /home/hazrien/Desktop/Project/Personal/jev-review/Cargo.toml`
Expected: PASS (all existing + new tests green).

- [ ] **Step 5: Commit**

```bash
git add resume_questions.json src/questions.rs
git commit -m "Add resume rubric and Questions::resume_defaults"
```

---

### Task 2: Add `pdf-extract` and Markdown/PDF resume reader in `src/resume.rs`

**Files:**
- Modify: `Cargo.toml`
- Create: `src/resume.rs`
- Modify: `src/main.rs` (add `mod resume;`)

**Interfaces:**
- Produces in `src/resume.rs`:
  - `pub struct Resume { pub header: String, pub sections: Vec<Section>, pub body: String, pub is_pdf: bool }`
  - `pub fn parse_resume_text(text: &str, is_pdf: bool) -> Resume`
  - `pub fn read_resume(path: &str) -> Result<Resume, ReviewError>`
  - `pub fn read_jd(path: &str) -> Result<String, ReviewError>`

- [ ] **Step 1: Add `pdf-extract = "0.12"` to `Cargo.toml` and write failing tests in `src/resume.rs`**

Add unit tests:
- `parses_markdown_resume_header_and_sections`: parses `# Name\nRole\n\n## PROFILE\ntext\n\n## WORK EXPERIENCE\n### Role\n- bullet` into `header` containing `# Name` and 2 sections (`PROFILE`, `WORK EXPERIENCE` keeping `### Role` inside it).
- `parses_plain_pdf_text_all_caps_sections`: parses plain text with `PROFILE`, `WORK EXPERIENCE`, `SKILLS`, `EDUCATION` standalone lines into `header` + 4 sections, capped at `MAX_SECTIONS`.
- `rejects_empty_or_scanned_pdf`: given a minimal valid PDF with no text (or empty extracted text), `read_resume` returns `Err` containing `"no selectable text"`.
- `extracts_text_from_minimal_pdf`: given a minimal valid PDF containing `"HAZRIEN\nPROFILE\nBuilt backend APIs"`, `read_resume` extracts text and sets `is_pdf: true`.
- `read_jd_reads_utf8_and_errors_on_empty`: reads a `.md`/`.txt` JD file and errors if empty/whitespace.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --manifest-path /home/hazrien/Desktop/Project/Personal/jev-review/Cargo.toml resume::tests`
Expected: FAIL (`parse_resume_text` / `read_resume` / `read_jd` not implemented).

- [ ] **Step 3: Implement `parse_resume_text`, `read_resume`, and `read_jd` in `src/resume.rs`**

Detect PDF by `.pdf` extension (case-insensitive) or `%PDF-` header bytes. Wrap `pdf_extract::extract_text_from_mem(&bytes)` in `std::panic::catch_unwind` and map panics/errors to `ReviewError`. For Markdown, split top-level `## ` headings (keeping `###` roles inside their parent section so sections stay clean and under `MAX_SECTIONS`). For PDF plain text, match standalone uppercase/known section headings (`PROFILE`, `SUMMARY`, `WORK EXPERIENCE`, `EXPERIENCE`, `EMPLOYMENT`, `FREELANCE`, `PROJECTS`, `SKILLS`, `TECHNICAL SKILLS`, `EDUCATION`, `CERTIFICATIONS`, `CERTIFICATES`, `PUBLICATIONS`, `AWARDS`, `VOLUNTEER`, `AI & AUTOMATION`).

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --manifest-path /home/hazrien/Desktop/Project/Personal/jev-review/Cargo.toml`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml Cargo.lock src/resume.rs src/main.rs
git commit -m "Add Markdown and PDF resume reader with pdf-extract"
```

---

### Task 3: Add PDF page renderer (`pdftoppm`) for `--layout`

**Files:**
- Modify: `src/resume.rs`

**Interfaces:**
- Consumes: `crate::images::{normalize, Prepared}`
- Produces in `src/resume.rs`:
  - `pub const MAX_LAYOUT_PAGES: usize = 3;`
  - `pub fn render_pdf_pages_with(cmd: &str, path: &str, max_pages: usize) -> Result<(Vec<Prepared>, Vec<String>), ReviewError>`
  - `pub fn render_pdf_pages(path: &str, max_pages: usize) -> Result<(Vec<Prepared>, Vec<String>), ReviewError>`

- [ ] **Step 1: Write failing tests in `src/resume.rs`**

Add unit tests:
- `missing_pdftoppm_returns_clear_install_error`: calling `render_pdf_pages_with("jev-review-no-such-pdftoppm", ...)` returns `Err` mentioning `"pdftoppm"` and `"poppler"`.
- `render_pdf_pages_normalizes_rendered_pngs`: using a fake shell helper (or real `pdftoppm` on a tiny valid PDF if present, plus a unit test for PNG collection/sorting/normalization from a temp folder), verifies `Prepared` items are named `"page 1"`, `"page 2"` in numeric order and fit Jev's `280..=1568` limits.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --manifest-path /home/hazrien/Desktop/Project/Personal/jev-review/Cargo.toml resume::tests`
Expected: FAIL (`render_pdf_pages_with` not found).

- [ ] **Step 3: Implement `render_pdf_pages_with` and `render_pdf_pages` in `src/resume.rs`**

Create a unique temp dir, invoke `<cmd> -png -r 150 -f 1 -l <max_pages> <path> <dir>/page`, handle `ErrorKind::NotFound` with an actionable install message, collect and numerically sort generated `page-*.png` files, normalize each with `images::normalize`, always remove the temp dir, and return `(ready, warnings)`.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --manifest-path /home/hazrien/Desktop/Project/Personal/jev-review/Cargo.toml`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/resume.rs
git commit -m "Add pdftoppm PDF page rendering for --layout"
```

---

### Task 4: Build Jev resume payload and `review_resume` pipeline

**Files:**
- Modify: `src/resume.rs`
- Modify: `src/review.rs` (make any needed helper `pub(crate)` if not already `pub`)

**Interfaces:**
- Consumes: `crate::http::{post_jev, Http}`, `crate::images::{base64, Prepared}`, `crate::items::{self, Item}`, `crate::questions::{Questions, ReviewError, MODEL}`, `crate::review::{aggregate, parse_run, Built, Reviewed}`
- Produces in `src/resume.rs`:
  - `pub struct JobTarget { pub role: Option<String>, pub jd: Option<String> }`
  - `pub struct ResumeOptions { pub runs: usize, pub job: Option<JobTarget>, pub layout: bool }`
  - `pub fn build_resume_questions(resume: &Resume, job: Option<&JobTarget>, q: &Questions, pages: &[Prepared]) -> Built`
  - `pub fn review_resume(http: &dyn Http, api_key: &str, resume: &Resume, path: &str, opts: &ResumeOptions, q: &Questions) -> Result<Reviewed, ReviewError>`

- [ ] **Step 1: Write failing tests in `src/resume.rs`**

Add unit tests:
- `builds_standalone_resume_questions_and_sections`: verifies `state["resume"]["header"]`, `state["resume"]["sections"]["s1"]`, `state["job"]` absent, standalone questions + `section_impact_s1` / `section_clarity_s1` / `section_dense_s1` present.
- `builds_jd_resume_questions_when_job_provided`: verifies `state["job"]["role"]` and `state["job"]["description"]`, plus `jd_fit`, `ats`, `missing_req`, `summary_fit` questions present.
- `builds_page_layout_assets_and_questions`: passes 2 `Prepared` pages, verifies `assets` has `jevpage-01` and `jevpage-02` each appearing once in `state["resume"]["pages"]`, and `page_layout_p1` / `page_crowded_p1` questions exist.
- `review_resume_rejects_layout_on_markdown`: calling `review_resume` with `layout: true` on `is_pdf: false` returns `Err` containing `"--layout requires a PDF"`.
- `review_resume_makes_one_call_per_run_and_aggregates`: fake `Http` confirms `runs: 2` makes 2 calls, returns aggregated scores/checks/sections, and sends `TypeSafe-Danger-Zone-Images: true` only when `pages` exist.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --manifest-path /home/hazrien/Desktop/Project/Personal/jev-review/Cargo.toml resume::tests`
Expected: FAIL (`build_resume_questions` / `review_resume` not found).

- [ ] **Step 3: Implement `build_resume_questions` and `review_resume` in `src/resume.rs`**

Construct `state["resume"]`, optional `state["job"]`, `section` items, optional `page` items + `assets`, ask via `items::ask`, call `post_jev` `opts.runs` times, parse with `parse_run`, and aggregate with `aggregate`.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --manifest-path /home/hazrien/Desktop/Project/Personal/jev-review/Cargo.toml`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/resume.rs src/review.rs
git commit -m "Add resume Jev payload builder and review_resume"
```

---

### Task 5: Wire `jev-review resume` subcommand in `src/main.rs`, integration tests, and docs

**Files:**
- Modify: `src/main.rs`
- Modify: `tests/exit_codes.rs`
- Modify: `README.md`
- Modify: `GLOSSARY.md`

**Interfaces:**
- Consumes: `crate::resume::{read_jd, read_resume, review_resume, JobTarget, ResumeOptions}`, `crate::questions::Questions::resume_defaults`
- Produces: CLI subcommand `jev-review resume [FILE | --compare FILE...] [--jd FILE] [--role ROLE] [--layout] [--runs N] [--config FILE.json] [--no-targets] [--price USD] [--log FILE] [--label TEXT] [--json]`

- [ ] **Step 1: Write failing unit & CLI tests in `src/main.rs` and `tests/exit_codes.rs`**

Add tests:
- `resume_single_and_compare_cli`: runs `resume` on Markdown resume standalone, with `--jd` + `--role`, and with `--compare`, verifying exit codes (`0`/`1`), text report sections, and `--json` shape.
- `resume_layout_on_markdown_exits_2`: CLI returns `Err` / exit code 2 when `--layout` is passed on a `.md` resume.
- `article_mode_unchanged_with_subcommand_present`: `jev-review article.md` and `./resume.md` still parse as article mode.
- In `tests/exit_codes.rs`: `jev-review resume` (missing file) exits 2, `jev-review resume missing.pdf` exits 2, `jev-review resume --runs 0 a.md` exits 2.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --manifest-path /home/hazrien/Desktop/Project/Personal/jev-review/Cargo.toml`
Expected: FAIL (subcommand not wired yet).

- [ ] **Step 3: Add `Command::Resume(ResumeCli)` to `src/main.rs` and update `README.md` + `GLOSSARY.md`**

Wire `Command::Resume` cleanly, sharing report/compare/json/log/exit-code formatting with article mode so there is no duplicated output logic. Document `jev-review resume` (Markdown, PDF, `--jd`, `--role`, `--layout`, `--compare`, and default resume targets) in `README.md` and `GLOSSARY.md`.

- [ ] **Step 4: Run full test suite and release build check**

Run: `cargo test --manifest-path /home/hazrien/Desktop/Project/Personal/jev-review/Cargo.toml && cargo build --release --manifest-path /home/hazrien/Desktop/Project/Personal/jev-review/Cargo.toml`
Expected: All unit + integration tests PASS with 0 failures and 0 warnings; release binary builds cleanly.

- [ ] **Step 5: Smoke-test the built binary on real resumes in `/home/hazrien/Desktop/Project/Personal/Resume/updated/` (offline `--help` and optional live check if `JEV_API_KEY` is present)**

Run: `/home/hazrien/Desktop/Project/Personal/jev-review/target/release/jev-review resume --help`
Expected: Clean help output listing `--jd`, `--role`, `--layout`, `--compare`, `--runs`, `--config`, `--json`, `--log`.

- [ ] **Step 6: Commit**

```bash
git add src/main.rs tests/exit_codes.rs README.md GLOSSARY.md
git commit -m "Add jev-review resume subcommand and documentation"
```
