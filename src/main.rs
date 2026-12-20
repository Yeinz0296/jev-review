//! Score a Markdown article with Jev (TypeSafe's System One model), in one call per run.
//!
//! The key comes from JEV_API_KEY in the environment, else from the nearest .env file
//! (walking up from the current directory).

mod article;
mod env;
mod grade;
mod http;
mod images;
mod items;
mod questions;
mod report;
mod resume;
mod review;

use clap::{Parser, Subcommand};
use grade::Grade;
use http::{Http, UreqHttp};
use questions::{err, load_config, Ordered, Questions, ReviewError, Target, PRICE_PER_MTOK};
use std::io::Write;
use std::path::Path;

const EXIT_HELP: &str = "Exit codes: 0 targets met (with --compare: at least one file meets every target), \
1 targets missed, 2 usage or API error.";

#[derive(Subcommand, Debug)]
enum Command {
    /// Score a Markdown or PDF resume (standalone, or against a job description)
    Resume(ResumeCli),
}

#[derive(Parser, Debug, Default)]
#[command(about = "Score a Markdown or PDF resume with Jev, in one call per run", after_help = EXIT_HELP)]
struct ResumeCli {
    /// Resume file (.md or .pdf)
    file: Option<String>,
    /// Score several resumes and print one table
    #[arg(long, num_args = 1.., value_name = "FILE")]
    compare: Option<Vec<String>>,
    /// Job description file (.md, .txt, or .pdf) to compare against
    #[arg(long, value_name = "FILE")]
    jd: Option<String>,
    /// Target role title (used standalone or alongside --jd)
    #[arg(long)]
    role: Option<String>,
    /// Calls per file; report mean and min-max
    #[arg(long, default_value_t = 1, allow_negative_numbers = true)]
    runs: i64,
    /// Render up to 3 PDF pages via pdftoppm and score visual layout (PDF only)
    #[arg(long)]
    layout: bool,
    /// JSON with targets, scores, checks to override or add
    #[arg(long, value_name = "FILE.json")]
    config: Option<String>,
    /// Print scores only, no pass/miss; exit 0
    #[arg(long)]
    no_targets: bool,
    /// USD per million input tokens, for the cost line
    #[arg(long, default_value_t = PRICE_PER_MTOK)]
    price: f64,
    /// Append the text output to FILE as a Markdown block
    #[arg(long, value_name = "FILE")]
    log: Option<String>,
    /// Heading for the --log block (default: the file name)
    #[arg(long)]
    label: Option<String>,
    /// Print JSON instead of text
    #[arg(long)]
    json: bool,
}

#[derive(Parser, Debug, Default)]
#[command(
    name = "jev-review",
    version,
    about = "Score a Markdown article (or resume) with Jev, in one call per run",
    after_help = EXIT_HELP,
    args_conflicts_with_subcommands = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// Markdown article (frontmatter title/subtitle is read)
    file: Option<String>,
    /// Score several files and print one table
    #[arg(long, num_args = 1.., value_name = "FILE")]
    compare: Option<Vec<String>>,
    /// Calls per file; report mean and min-max
    #[arg(long, default_value_t = 1, allow_negative_numbers = true)]
    runs: i64,
    /// Alternative headline to score (up to 5)
    #[arg(long)]
    headline: Vec<String>,
    /// Override the title
    #[arg(long)]
    title: Option<String>,
    /// Override the subtitle
    #[arg(long)]
    subtitle: Option<String>,
    /// JSON with targets, scores, checks to override or add
    #[arg(long, value_name = "FILE.json")]
    config: Option<String>,
    /// Print scores only, no pass/miss; exit 0
    #[arg(long)]
    no_targets: bool,
    /// USD per million input tokens, for the cost line
    #[arg(long, default_value_t = PRICE_PER_MTOK)]
    price: f64,
    /// Append the text output to FILE as a Markdown block
    #[arg(long, value_name = "FILE")]
    log: Option<String>,
    /// Heading for the --log block (default: the file name)
    #[arg(long)]
    label: Option<String>,
    /// Print JSON instead of text
    #[arg(long)]
    json: bool,
    /// Send the article's PNG/JPEG images to Jev and check each one (TypeSafe marks images experimental)
    #[arg(long)]
    images: bool,
    /// Site URL for image paths that start with / (needs --images)
    #[arg(long, value_name = "URL")]
    image_base: Option<String>,
}

fn basename(path: &str) -> String {
    Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned())
}

struct Emit<'a> {
    files: &'a [String],
    compare: bool,
    targets: Option<&'a Ordered<Target>>,
    price: f64,
    json: bool,
    log: Option<&'a str>,
    label: Option<&'a str>,
}

fn emit_results(results: &[review::Aggregate], e: &Emit, out: &mut dyn Write) -> Result<i32, ReviewError> {
    let mut names: Vec<String> = e.files.iter().map(|f| basename(f)).collect();
    let mut unique = names.clone();
    unique.sort();
    unique.dedup();
    if unique.len() < names.len() {
        names = e.files.to_vec();
    }
    let grades: Vec<Option<Grade>> = results.iter().map(|r| e.targets.map(|t| Grade::of(r, t))).collect();
    let (text, data) = if e.compare {
        (report::format_compare(&names, results, &grades, e.price), report::compare_json(results, &grades, e.files, e.price))
    } else {
        (
            report::format_report(&results[0], grades[0].as_ref(), e.price),
            report::result_json(&results[0], grades[0].as_ref(), e.price, None),
        )
    };
    let shown = if e.json { serde_json::to_string_pretty(&data).unwrap_or_default() } else { text.clone() };
    writeln!(out, "{shown}").map_err(|err| ReviewError(err.to_string()))?;
    if let Some(log) = e.log {
        let label = match e.label {
            Some(l) if !l.is_empty() => l.to_string(),
            _ if e.compare => format!("compare: {}", names.join(", ")),
            _ => names[0].clone(),
        };
        report::write_log(log, &label, &text)?;
    }
    Ok(grade::exit_code(&grades))
}

fn run_resume(
    args: &ResumeCli,
    http: &dyn Http,
    find_key: &dyn Fn() -> Result<String, ReviewError>,
    out: &mut dyn Write,
) -> Result<i32, ReviewError> {
    let compare = args.compare.as_ref().filter(|c| !c.is_empty());
    if args.file.is_some() == compare.is_some() {
        return err("give one file, or --compare with several files");
    }
    if args.runs < 1 {
        return err("--runs must be 1 or more");
    }
    let role = args.role.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let jd = match &args.jd {
        Some(path) => Some(resume::read_jd(path)?),
        None => None,
    };
    let job = if role.is_some() || jd.is_some() {
        Some(resume::JobTarget { role, jd })
    } else {
        None
    };
    let mut q = Questions::resume_defaults(job.is_some());
    if let Some(path) = &args.config {
        q = q.with_config(&load_config(path)?)?;
    }
    let targets = if args.no_targets { None } else { Some(&q.targets) };
    let files: Vec<String> = match compare {
        Some(c) => c.clone(),
        None => vec![args.file.clone().unwrap_or_default()],
    };
    let mut resumes = Vec::new();
    let mut rendered_pages = Vec::new();
    for f in &files {
        let r = resume::read_resume(f)?;
        if args.layout {
            if !r.is_pdf {
                return err(format!("{f}: --layout requires a PDF resume"));
            }
            rendered_pages.push(resume::render_pdf_pages(f, resume::MAX_LAYOUT_PAGES)?);
        } else {
            rendered_pages.push((Vec::new(), Vec::new()));
        }
        resumes.push(r);
    }
    let key = find_key()?;
    let opts = resume::ResumeOptions { runs: args.runs as usize, job, layout: args.layout };
    let mut results = Vec::new();
    for ((r, f), (pages, page_warnings)) in resumes.iter().zip(&files).zip(rendered_pages) {
        let reviewed = resume::review_resume_with_pages(http, &key, r, &opts, &q, &pages, page_warnings)?;
        for w in &reviewed.warnings {
            eprintln!("jev-review: {f}: {w}");
        }
        results.push(reviewed.result);
    }
    emit_results(
        &results,
        &Emit {
            files: &files,
            compare: compare.is_some(),
            targets,
            price: args.price,
            json: args.json,
            log: args.log.as_deref(),
            label: args.label.as_deref(),
        },
        out,
    )
}

fn run(
    args: &Cli,
    http: &dyn Http,
    find_key: &dyn Fn() -> Result<String, ReviewError>,
    out: &mut dyn Write,
) -> Result<i32, ReviewError> {
    if let Some(Command::Resume(resume_args)) = &args.command {
        return run_resume(resume_args, http, find_key, out);
    }
    let compare = args.compare.as_ref().filter(|c| !c.is_empty());
    if args.file.is_some() == compare.is_some() {
        return err("give one file, or --compare with several files");
    }
    if args.runs < 1 {
        return err("--runs must be 1 or more");
    }
    if compare.is_some() && (!args.headline.is_empty() || args.title.is_some() || args.subtitle.is_some()) {
        return err("--headline, --title and --subtitle work with a single file, not --compare");
    }
    if args.image_base.is_some() && !args.images {
        return err("--image-base needs --images");
    }
    let mut q = Questions::defaults();
    if let Some(path) = &args.config {
        q = q.with_config(&load_config(path)?)?;
    }
    let targets = if args.no_targets { None } else { Some(&q.targets) };
    let files: Vec<String> = match compare {
        Some(c) => c.clone(),
        None => vec![args.file.clone().unwrap_or_default()],
    };
    let mut articles = Vec::new();
    for f in &files {
        articles.push(article::read_article(f, args.title.as_deref(), args.subtitle.as_deref())?);
    }
    let key = find_key()?;
    let mut results = Vec::new();
    for (article, f) in articles.iter().zip(&files) {
        let opts = review::Options {
            headlines: args.headline.iter().take(5).cloned().collect(),
            runs: args.runs as usize,
            images: args.images.then(|| review::ImageSource {
                dir: Path::new(f).parent().unwrap_or(Path::new(".")).to_path_buf(),
                base: args.image_base.clone(),
            }),
        };
        let reviewed = review::review(http, &key, article, &opts, &q)?;
        for w in &reviewed.warnings {
            eprintln!("jev-review: {f}: {w}");
        }
        results.push(reviewed.result);
    }
    emit_results(
        &results,
        &Emit {
            files: &files,
            compare: compare.is_some(),
            targets,
            price: args.price,
            json: args.json,
            log: args.log.as_deref(),
            label: args.label.as_deref(),
        },
        out,
    )
}

fn main() {
    let args = Cli::parse();
    let find_key = || {
        let start = std::env::current_dir().map_err(|e| ReviewError(e.to_string()))?;
        env::find_api_key(std::env::var("JEV_API_KEY").ok(), &start)
    };
    let stdout = std::io::stdout();
    let code = match run(&args, &UreqHttp::new(), &find_key, &mut stdout.lock()) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("jev-review: {e}");
            2
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HttpResponse;
    use serde_json::Value;
    use std::cell::RefCell;

    const ARTICLE: &str = "---\ntitle: \"Test title\"\nsubtitle: 'A subtitle'\n---\nIntro paragraph.\n\n## One\n\nFirst section text.\n\n## Two\n\nSecond section text.\n";

    /// Answers every question with one score, and counts calls.
    struct Fake {
        scores: Vec<f64>,
        calls: RefCell<usize>,
    }

    impl Http for Fake {
        fn post(&self, _: &str, _: &str, body: &str, _: &[(&str, &str)]) -> Result<HttpResponse, String> {
            let n = *self.calls.borrow();
            *self.calls.borrow_mut() += 1;
            let payload: Value = serde_json::from_str(body).unwrap();
            let questions = payload["questions"].as_object().unwrap();
            let score = self.scores[n % self.scores.len()];
            let res = review::tests::fake_response(questions, score, 0.2, 1000);
            Ok(HttpResponse { status: 200, retry_after: None, body: res.to_string() })
        }
    }

    fn setup(name: &str) -> (std::path::PathBuf, String, String) {
        let d = env::tests::temp_dir(name);
        let a = d.join("a.md");
        let b = d.join("b.md");
        std::fs::write(&a, ARTICLE).unwrap();
        std::fs::write(&b, ARTICLE).unwrap();
        (d, a.to_str().unwrap().to_string(), b.to_str().unwrap().to_string())
    }

    fn go(args: Cli, scores: Vec<f64>) -> (Result<i32, ReviewError>, String, usize) {
        let fake = Fake { scores, calls: RefCell::new(0) };
        let mut out = Vec::new();
        let key = || Ok("test".to_string());
        let res = run(&args, &fake, &key, &mut out);
        let calls = *fake.calls.borrow();
        (res, String::from_utf8(out).unwrap(), calls)
    }

    #[test]
    fn pass_miss_and_no_targets() {
        let (d, a, _) = setup("cli1");
        let (code, out, calls) = go(Cli { file: Some(a.clone()), runs: 1, price: 0.042, ..Default::default() }, vec![3.2]);
        assert_eq!(code, Ok(0));
        assert_eq!(calls, 1);
        assert!(out.contains("TARGETS MET"));
        let (code, _, _) = go(Cli { file: Some(a.clone()), runs: 1, price: 0.042, ..Default::default() }, vec![1.0]);
        assert_eq!(code, Ok(1));
        let (code, out, _) = go(Cli { file: Some(a), runs: 1, price: 0.042, no_targets: true, ..Default::default() }, vec![1.0]);
        assert_eq!(code, Ok(0));
        assert!(!out.contains("MISSED"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn compare_exit_codes() {
        let (d, a, b) = setup("cli2");
        let args = || Cli { compare: Some(vec![a.clone(), b.clone()]), runs: 1, price: 0.042, ..Default::default() };
        let (code, out, calls) = go(args(), vec![1.0, 3.2]);
        assert_eq!(code, Ok(0)); // b passes
        assert_eq!(calls, 2);
        assert!(out.contains("a.md"));
        assert_eq!(go(args(), vec![1.0]).0, Ok(1));
        let (_, out, _) = go(Cli { json: true, ..args() }, vec![1.0, 3.2]);
        let data: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(data["passed"], serde_json::json!([false, true]));
        assert_eq!(data["files"][1]["file"], b.as_str());
        let (_, out, _) = go(Cli { json: true, no_targets: true, ..args() }, vec![1.0]);
        assert!(serde_json::from_str::<Value>(&out).unwrap()["passed"].is_null());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn json_and_log() {
        let (d, a, _) = setup("cli3");
        let log = d.join("log.md").to_str().unwrap().to_string();
        let args = Cli { file: Some(a), runs: 2, price: 0.042, json: true, log: Some(log.clone()), label: Some("v1".into()), ..Default::default() };
        let (code, out, calls) = go(args, vec![3.2]);
        assert_eq!(code, Ok(0));
        assert_eq!(calls, 2);
        let data: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(data["runs"], 2);
        assert_eq!(data["metrics"]["headline"]["mean"], 8.0);
        assert!(data["cost"].is_object());
        assert!(std::fs::read_to_string(log).unwrap().starts_with("## v1\n```text\n"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn usage_errors() {
        let (d, a, _) = setup("cli4");
        assert!(go(Cli { runs: 1, ..Default::default() }, vec![3.0]).0.is_err());
        assert!(go(Cli { file: Some(a.clone()), runs: 0, ..Default::default() }, vec![3.0]).0.is_err());
        assert!(go(Cli { file: Some(a.clone()), compare: Some(vec![a]), runs: 1, ..Default::default() }, vec![3.0]).0.is_err());
        let missing = d.join("nope.md").to_str().unwrap().to_string();
        assert!(go(Cli { file: Some(missing), runs: 1, ..Default::default() }, vec![3.0]).0.is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn images_flag_sends_and_reports_images() {
        let (d, a, _) = setup("cli-images");
        std::fs::write(d.join("chart.png"), images::tests::png(800, 600)).unwrap();
        std::fs::write(&a, format!("{ARTICLE}\n![A chart](chart.png)\n")).unwrap();
        let (res, out, calls) = go(Cli { file: Some(a.clone()), runs: 1, images: true, ..Default::default() }, vec![3.0]);
        assert_eq!(res, Ok(0));
        assert_eq!(calls, 1);
        assert!(out.contains("Images (fits its section"), "{out}");
        assert!(out.contains("chart.png"), "{out}");
        let (_, plain, _) = go(Cli { file: Some(a), runs: 1, ..Default::default() }, vec![3.0]);
        assert!(!plain.contains("Images ("), "off without --images");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn image_base_needs_images() {
        let (d, a, _) = setup("cli-image-base");
        let args = Cli { file: Some(a), runs: 1, image_base: Some("https://site.test".into()), ..Default::default() };
        assert!(go(args, vec![3.0]).0.unwrap_err().0.contains("--images"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn headlines_are_capped_at_five() {
        let (d, a, _) = setup("cli5");
        let headline: Vec<String> = (0..7).map(|i| format!("Title {i}")).collect();
        let (_, out, _) = go(Cli { file: Some(a), runs: 1, price: 0.042, headline, ..Default::default() }, vec![3.2]);
        assert_eq!(out.matches("  headline ").count(), 5);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn resume_single_and_compare_cli() {
        let d = env::tests::temp_dir("cli-resume");
        let r1 = d.join("r1.md");
        let r2 = d.join("r2.md");
        let jd = d.join("jd.txt");
        let cv = "# HAZRIEN\nBackend Engineer\n\n## PROFILE\nBuilt Node.js systems.\n\n## WORK EXPERIENCE\n- Shipped payment APIs.\n";
        std::fs::write(&r1, cv).unwrap();
        std::fs::write(&r2, cv).unwrap();
        std::fs::write(&jd, "Looking for a Node.js Backend Engineer with MongoDB.").unwrap();

        let solo = Cli::try_parse_from(["jev-review", "resume", r1.to_str().unwrap()]).unwrap();
        let (code, out, calls) = go(solo, vec![3.2]);
        assert_eq!(code, Ok(0));
        assert_eq!(calls, 1);
        assert!(out.contains("10-second scan"), "{out}");
        assert!(!out.contains("JD fit"), "{out}");

        let with_jd = Cli::try_parse_from([
            "jev-review",
            "resume",
            r1.to_str().unwrap(),
            "--jd",
            jd.to_str().unwrap(),
            "--role",
            "Backend Engineer",
            "--json",
        ])
        .unwrap();
        let (code, out, _) = go(with_jd, vec![3.2]);
        assert_eq!(code, Ok(0));
        let data: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(data["metrics"]["jd_fit"]["mean"], 8.0);
        assert_eq!(data["metrics"]["ats"]["mean"], 8.0);

        let cmp = Cli::try_parse_from(["jev-review", "resume", "--compare", r1.to_str().unwrap(), r2.to_str().unwrap()]).unwrap();
        let (code, out, calls) = go(cmp, vec![1.0, 3.2]);
        assert_eq!(code, Ok(0));
        assert_eq!(calls, 2);
        assert!(out.contains("r1.md") && out.contains("r2.md"), "{out}");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn resume_layout_on_markdown_exits_2() {
        let d = env::tests::temp_dir("cli-resume-layout-md");
        let r1 = d.join("r1.md");
        std::fs::write(&r1, "# HAZRIEN\n\n## PROFILE\nBuilt APIs.\n").unwrap();
        let args = Cli::try_parse_from(["jev-review", "resume", r1.to_str().unwrap(), "--layout"]).unwrap();
        let err = go(args, vec![3.2]).0.unwrap_err();
        assert!(err.0.contains("--layout requires a PDF"), "{}", err.0);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn article_mode_unchanged_with_subcommand_present() {
        let a = Cli::try_parse_from(["jev-review", "article.md"]).unwrap();
        assert!(a.command.is_none());
        assert_eq!(a.file.as_deref(), Some("article.md"));
        let b = Cli::try_parse_from(["jev-review", "./resume.md"]).unwrap();
        assert!(b.command.is_none());
        assert_eq!(b.file.as_deref(), Some("./resume.md"));
    }

    #[test]
    fn top_level_flags_before_resume_are_rejected() {
        assert!(Cli::try_parse_from(["jev-review", "--runs", "3", "resume", "cv.md"]).is_err());
        assert!(Cli::try_parse_from(["jev-review", "--json", "resume", "cv.md"]).is_err());
        assert!(Cli::try_parse_from(["jev-review", "--no-targets", "resume", "cv.md"]).is_err());
    }
}
