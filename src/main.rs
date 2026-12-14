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
mod review;

use clap::Parser;
use grade::Grade;
use http::{Http, UreqHttp};
use questions::{err, load_config, Questions, ReviewError, PRICE_PER_MTOK};
use serde_json::json;
use std::io::Write;
use std::path::Path;

const EXIT_HELP: &str = "Exit codes: 0 targets met (with --compare: at least one file meets every target), \
1 targets missed, 2 usage or API error.";

#[derive(Parser, Debug, Default)]
#[command(name = "jev-review", version, about = "Score a Markdown article with Jev, in one call per run", after_help = EXIT_HELP)]
struct Cli {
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

fn run(
    args: &Cli,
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
    let headlines: Vec<String> = args.headline.iter().take(5).cloned().collect();
    let mut results = Vec::new();
    for (article, f) in articles.iter().zip(&files) {
        let mut imgs = Vec::new();
        if args.images {
            let dir = Path::new(f).parent().unwrap_or(Path::new("."));
            let (ok, warnings) = images::prepare(&article.2, dir, args.image_base.as_deref(), http);
            for w in &warnings {
                eprintln!("jev-review: {f}: {w}");
            }
            if ok.is_empty() && warnings.is_empty() {
                eprintln!("jev-review: {f}: --images found no images");
            }
            imgs = ok;
        }
        let result = review::review(http, &key, article, &headlines, args.runs as usize, &q, &imgs)?;
        for img in &imgs {
            if !result.items.iter().any(|it| it.kind == "image" && it.name == img.src) {
                eprintln!("jev-review: {f}: not placed {}: not found outside code blocks", img.src);
            }
        }
        results.push(result);
    }

    let mut names: Vec<String> = files.iter().map(|f| basename(f)).collect();
    let mut unique = names.clone();
    unique.sort();
    unique.dedup();
    if unique.len() < names.len() {
        names = files.clone();
    }
    let grades: Vec<Option<Grade>> = results.iter().map(|r| targets.map(|t| Grade::of(r, t))).collect();
    let code = grade::exit_code(&grades);
    let (text, data);
    if compare.is_some() {
        text = report::format_compare(&names, &results, &grades, args.price);
        let files_json: Vec<_> =
            results.iter().zip(&grades).zip(&files).map(|((r, g), f)| report::result_json(r, g.as_ref(), args.price, Some(f))).collect();
        let passed = match targets {
            Some(_) => json!(grades.iter().map(|g| g.as_ref().is_some_and(Grade::passed)).collect::<Vec<_>>()),
            None => json!(null),
        };
        data = json!({"files": files_json, "passed": passed});
    } else {
        text = report::format_report(&results[0], grades[0].as_ref(), args.price);
        data = report::result_json(&results[0], grades[0].as_ref(), args.price, None);
    }
    let shown = if args.json { serde_json::to_string_pretty(&data).unwrap_or_default() } else { text.clone() };
    writeln!(out, "{shown}").map_err(|e| ReviewError(e.to_string()))?;
    if let Some(log) = &args.log {
        let label = match &args.label {
            Some(l) if !l.is_empty() => l.clone(),
            _ if compare.is_some() => format!("compare: {}", names.join(", ")),
            _ => names[0].clone(),
        };
        report::write_log(log, &label, &text)?;
    }
    Ok(code)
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
}
