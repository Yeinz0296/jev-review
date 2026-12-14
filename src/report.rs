//! Text, compare and JSON output, and the log file.

use crate::questions::{get, Ordered, ReviewError, Target};
use crate::review::{check_targets, image_misses, judge_all, Aggregate, Kind, Metric, Stat};
use serde_json::{json, Map, Value};
use std::io::Write;

fn fmt_stat(m: &Metric, spread: bool, short: bool) -> String {
    let s = &m.stat;
    let (main, sp) = match m.kind {
        Kind::Score => (
            format!("{:.1}{}", s.mean, if short { "" } else { "/10" }),
            format!(" ({:.1}-{:.1})", s.min, s.max),
        ),
        Kind::Check => (
            format!("{:.0}%{}", s.mean, if short { "" } else { " yes" }),
            format!(" ({:.0}-{:.0})", s.min, s.max),
        ),
    };
    if spread {
        main + &sp
    } else {
        main
    }
}

/// 12345 -> "12,345"
fn thousands(n: i64) -> String {
    let digits = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        out.insert(0, '-');
    }
    out
}

fn cost_line(tokens: i64, price: f64) -> String {
    format!(
        "input tokens {} · about ${:.4} at ${} per million input tokens (output is free)",
        thousands(tokens),
        tokens as f64 * price / 1e6,
        price
    )
}

fn tokens_of(result: &Aggregate) -> Vec<i64> {
    result.input_tokens.iter().flatten().cloned().collect()
}

fn cost_lines(result: &Aggregate, price: f64) -> Vec<String> {
    let toks = tokens_of(result);
    match toks.len() {
        0 => vec![],
        1 => vec![cost_line(toks[0], price)],
        _ => {
            let mut lines: Vec<String> = toks.iter().enumerate().map(|(i, t)| format!("run {}: {}", i + 1, cost_line(*t, price))).collect();
            lines.push(format!("total: {}", cost_line(toks.iter().sum(), price)));
            lines
        }
    }
}

/// The Images table, empty when no images were sent. Misses are marked when targets are set.
fn image_lines(result: &Aggregate, targets: Option<&Ordered<Target>>, title: &str) -> Vec<String> {
    if result.images.is_empty() {
        return Vec::new();
    }
    let mark = |st: &Stat, key: &str| if image_misses(st, key, targets) { " MISS" } else { "" };
    let mut lines = vec![format!("\n{title} (fits its section % yes, alt text matches % yes):")];
    for i in &result.images {
        let alt = i.alt_matches.map_or_else(|| "alt none".to_string(), |a| format!("alt {:>3.0}%{}", a.mean, mark(&a, "imagealt")));
        lines.push(format!("  fits {:>3.0}%{}  {alt}  {}", i.fits.mean, mark(&i.fits, "imagefit"), i.src));
    }
    lines
}

pub fn format_report(result: &Aggregate, targets: Option<&Ordered<Target>>, price: f64) -> String {
    let n = result.runs;
    let judged = targets.map(|t| judge_all(&result.metrics, t)).unwrap_or_default();
    let mut lines: Vec<String> = Vec::new();
    if n > 1 {
        lines.push(format!("{n} runs: mean (min-max)"));
    }
    for (k, m) in &result.metrics {
        let mut mark = String::new();
        if let Some(j) = judged.iter().find(|j| &j.key == k) {
            mark = if j.ok { "ok".to_string() } else { format!("MISS (target {})", j.target.text()) };
            if j.borderline {
                mark += " borderline";
            }
        }
        let line = format!("{:<45} {:<24} {}", m.label, fmt_stat(m, n > 1, false), mark);
        let mut line = line.trim_end().to_string();
        if let (Kind::Score, Some(level)) = (m.kind, &m.level) {
            line += &format!("  {level}");
        }
        lines.push(line.trim_end().to_string());
    }
    if !result.sections.is_empty() {
        lines.push("\nSections (would keep reading /10, clarity /10, wall % yes):".to_string());
        for s in &result.sections {
            lines.push(format!(
                "  keep {:>4.1}  clarity {:>4.1}  wall {:>3.0}%  {}",
                s.keep.mean, s.clarity.mean, s.wall.mean, s.heading
            ));
        }
    }
    for h in &result.headlines {
        lines.push(format!("  headline {:>5.1}  {}", h.stat.mean, h.text));
    }
    lines.extend(image_lines(result, targets, "Images"));
    if let Some(targets) = targets {
        let misses = check_targets(result, targets);
        if misses.is_empty() {
            lines.push("\nTARGETS MET".to_string());
        } else {
            lines.push(format!("\nMISSED:\n  {}", misses.join("\n  ")));
        }
        let border: Vec<&str> = judged
            .iter()
            .filter(|j| j.borderline)
            .filter_map(|j| get(&result.metrics, &j.key).map(|m| m.label.as_str()))
            .collect();
        if !border.is_empty() {
            lines.push(format!("Borderline (target inside the min-max range): {}", border.join(", ")));
        }
    }
    let cl = cost_lines(result, price);
    if !cl.is_empty() {
        lines.push(String::new());
        lines.extend(cl);
    }
    lines.join("\n")
}

pub fn format_compare(names: &[String], results: &[Aggregate], targets: Option<&Ordered<Target>>, price: f64) -> String {
    let cols: Vec<_> = results.iter().map(|r| targets.map(|t| judge_all(&r.metrics, t)).unwrap_or_default()).collect();
    let runs = results.iter().map(|r| r.runs).max().unwrap_or(1);
    let mut header = vec!["Metric".to_string()];
    header.extend(names.iter().cloned());
    if targets.is_some() {
        header.push("Target".to_string());
    }
    let mut rows: Vec<Vec<String>> = Vec::new();
    for (k, m) in &results[0].metrics {
        let mut row = vec![m.label.clone()];
        for (r, judged) in results.iter().zip(&cols) {
            let rm = get(&r.metrics, k).unwrap_or(m);
            let mut cell = fmt_stat(rm, r.runs > 1, true);
            if let Some(j) = judged.iter().find(|j| &j.key == k) {
                cell += " ";
                cell += if j.ok { "ok" } else { "MISS" };
                if j.borderline {
                    cell += "~";
                }
            }
            row.push(cell);
        }
        if let Some(t) = targets {
            row.push(get(t, k).map_or("-".to_string(), |t| t.text()));
        }
        rows.push(row);
    }
    if let Some(t) = targets {
        let mut row = vec!["All targets".to_string()];
        row.extend(results.iter().map(|r| if check_targets(r, t).is_empty() { "PASS" } else { "MISS" }.to_string()));
        row.push(String::new());
        rows.push(row);
    }
    let widths: Vec<usize> = (0..header.len())
        .map(|i| std::iter::once(&header).chain(rows.iter()).map(|r| r[i].chars().count()).max().unwrap_or(0))
        .collect();
    let fmt = |r: &Vec<String>| {
        let cells: Vec<String> = r.iter().zip(&widths).map(|(c, w)| format!("{c:<w$}")).collect();
        cells.join("  ").trim_end().to_string()
    };
    let dashes: Vec<String> = widths.iter().map(|w| "-".repeat(*w)).collect();
    let mut out = vec![fmt(&header), fmt(&dashes)];
    out.extend(rows.iter().map(fmt));
    if runs > 1 {
        out.push("\nValues are the mean over runs, with (min-max). ~ marks a target inside that range.".to_string());
    }
    for (name, r) in names.iter().zip(results) {
        out.extend(image_lines(r, targets, &format!("Images in {name}")));
    }
    for (name, r) in names.iter().zip(results) {
        for line in cost_lines(r, price) {
            out.push(format!("{name}: {line}"));
        }
    }
    out.join("\n")
}

/// Append a Markdown block to the log file; never rewrites it.
pub fn write_log(path: &str, label: &str, text: &str) -> Result<(), ReviewError> {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| ReviewError(format!("{path}: {e}")))?;
    write!(f, "## {label}\n```text\n{text}\n```\n\n").map_err(|e| ReviewError(format!("{path}: {e}")))
}

fn num(kind: Kind, x: f64) -> Value {
    match kind {
        Kind::Check => json!(x as i64),
        Kind::Score => json!(x),
    }
}

fn stat_json(s: &Stat, kind: Kind) -> Value {
    json!({"mean": num(kind, s.mean), "min": num(kind, s.min), "max": num(kind, s.max)})
}

pub fn result_json(result: &Aggregate, targets: Option<&Ordered<Target>>, price: f64, path: Option<&str>) -> Value {
    let judged = targets.map(|t| judge_all(&result.metrics, t)).unwrap_or_default();
    let mut metrics = Map::new();
    for (k, m) in &result.metrics {
        let mut o = Map::new();
        o.insert("label".into(), json!(m.label));
        o.insert("kind".into(), json!(if m.kind == Kind::Score { "score" } else { "check" }));
        if let Some(level) = &m.level {
            o.insert("level".into(), json!(level));
        }
        if let Value::Object(s) = stat_json(&m.stat, m.kind) {
            o.extend(s);
        }
        metrics.insert(k.clone(), Value::Object(o));
    }
    let sections: Vec<Value> = result
        .sections
        .iter()
        .map(|s| {
            json!({"heading": s.heading, "keep": stat_json(&s.keep, Kind::Score),
                   "clarity": stat_json(&s.clarity, Kind::Score), "wall": stat_json(&s.wall, Kind::Check)})
        })
        .collect();
    let headlines: Vec<Value> = result
        .headlines
        .iter()
        .map(|h| {
            let mut o = Map::new();
            o.insert("text".into(), json!(h.text));
            if let Value::Object(s) = stat_json(&h.stat, Kind::Score) {
                o.extend(s);
            }
            Value::Object(o)
        })
        .collect();
    let total: i64 = tokens_of(result).iter().sum();
    let mut out = Map::new();
    if let Some(p) = path {
        out.insert("file".into(), json!(p));
    }
    out.insert("model".into(), json!(result.model));
    out.insert("runs".into(), json!(result.runs));
    out.insert("metrics".into(), Value::Object(metrics));
    out.insert("sections".into(), Value::Array(sections));
    out.insert("headlines".into(), Value::Array(headlines));
    if !result.images.is_empty() {
        let images: Vec<Value> = result
            .images
            .iter()
            .map(|i| {
                json!({"src": i.src, "alt": i.alt, "fits": stat_json(&i.fits, Kind::Check),
                       "altMatches": i.alt_matches.as_ref().map(|a| stat_json(a, Kind::Check))})
            })
            .collect();
        out.insert("images".into(), Value::Array(images));
    }
    out.insert("misses".into(), json!(targets.map(|t| check_targets(result, t)).unwrap_or_default()));
    out.insert("borderline".into(), json!(judged.iter().filter(|j| j.borderline).map(|j| j.key.clone()).collect::<Vec<_>>()));
    out.insert(
        "cost".into(),
        json!({"inputTokens": result.input_tokens, "totalInputTokens": total, "pricePerMillion": price,
               "usd": (total as f64 * price / 1e6 * 1e6).round_ties_even() / 1e6}),
    );
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::questions::Questions;
    use crate::review::{HeadlineStat, ImageStat, SectionStat};

    fn st(mean: f64, spread: f64) -> Stat {
        Stat { mean, min: mean - spread, max: mean + spread }
    }

    fn make_result(score: f64, runs: usize, spread: f64) -> Aggregate {
        let q = Questions::defaults();
        let mut metrics: Ordered<Metric> = Vec::new();
        for (k, s) in &q.scores {
            metrics.push((k.clone(), Metric { label: s.label.clone(), kind: Kind::Score, level: Some(s.criteria[3].clone()), stat: st(score, spread) }));
        }
        for (k, c) in &q.checks {
            let v = if k == "promise" || k == "ending" { 80.0 } else { 20.0 };
            metrics.push((k.clone(), Metric { label: c.label.clone(), kind: Kind::Check, level: None, stat: st(v, 0.0) }));
        }
        Aggregate {
            model: Some("jev-latest".into()),
            runs,
            input_tokens: vec![Some(12345); runs],
            metrics,
            sections: vec![SectionStat { heading: "One".into(), keep: st(6.1, 0.0), clarity: st(6.5, 0.0), wall: st(72.0, 0.0) }],
            headlines: vec![HeadlineStat { text: "Alt".into(), stat: st(6.0, 0.0) }],
            images: vec![],
        }
    }

    fn targets() -> Ordered<Target> {
        Questions::defaults().targets
    }

    #[test]
    fn report_text() {
        let t = targets();
        let text = format_report(&make_result(7.5, 3, 0.2), Some(&t), 0.042);
        assert!(text.contains("7.5/10 (7.3-7.7)"));
        assert!(text.contains("keep  6.1  clarity  6.5  wall  72%  One"));
        assert!(text.contains("  headline   6.0  Alt"));
        assert!(text.contains("TARGETS MET"));
        assert!(text.contains("3 runs: mean (min-max)"));
        assert!(text.contains("total: input tokens 37,035"));
        let single = format_report(&make_result(7.5, 1, 0.0), Some(&t), 0.042);
        assert!(single.contains("input tokens 12,345 · about $0.0005 at $0.042 per million input tokens (output is free)"));
    }

    #[test]
    fn report_miss_and_no_targets() {
        let t = targets();
        let text = format_report(&make_result(5.0, 1, 0.0), Some(&t), 0.042);
        assert!(text.contains("MISSED:"));
        assert!(text.contains("MISS (target >= 7)"));
        assert!(text.contains("  Headline: 5.0 (target >= 7)"));
        let plain = format_report(&make_result(5.0, 1, 0.0), None, 0.042);
        assert!(!plain.contains("MISSED"));
        assert!(!plain.contains("TARGETS MET"));
    }

    #[test]
    fn report_borderline_line() {
        let t = targets();
        let text = format_report(&make_result(7.0, 3, 0.5), Some(&t), 0.042);
        assert!(text.contains("ok borderline"));
        assert!(text.contains("Borderline (target inside the min-max range): Headline"));
    }

    #[test]
    fn compare_table() {
        let t = targets();
        let names = vec!["a.md".to_string(), "b.md".to_string()];
        let table = format_compare(&names, &[make_result(8.0, 1, 0.0), make_result(6.0, 1, 0.0)], Some(&t), 0.042);
        let first = table.lines().next().unwrap();
        assert!(first.starts_with("Metric"));
        assert!(first.contains("a.md"));
        assert!(first.trim_end().ends_with("Target"));
        assert!(table.contains("8.0 ok"));
        assert!(table.contains("6.0 MISS"));
        assert!(table.contains(">= 7"));
        assert!(table.contains("<= 30"));
        let last = table.lines().find(|l| l.starts_with("All targets")).unwrap();
        assert!(last.contains("PASS") && last.contains("MISS"));
        assert!(table.contains("a.md: input tokens 12,345"));
    }

    #[test]
    fn compare_without_targets_has_no_target_column() {
        let names = vec!["a.md".to_string()];
        let table = format_compare(&names, &[make_result(8.0, 1, 0.0)], None, 0.042);
        assert!(!table.contains("Target"));
        assert!(!table.contains("All targets"));
    }

    #[test]
    fn log_appends() {
        let d = crate::env::tests::temp_dir("log");
        let p = d.join("log.md");
        std::fs::write(&p, "# existing\n").unwrap();
        let path = p.to_str().unwrap();
        write_log(path, "draft 1", "line one\nline two").unwrap();
        write_log(path, "draft 2", "other").unwrap();
        let content = std::fs::read_to_string(&p).unwrap();
        assert!(content.starts_with("# existing\n"));
        assert!(content.contains("## draft 1\n```text\nline one\nline two\n```\n\n## draft 2\n"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn json_shape() {
        let t = targets();
        let v = result_json(&make_result(8.0, 2, 0.0), Some(&t), 0.042, None);
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["model", "runs", "metrics", "sections", "headlines", "misses", "borderline", "cost"]);
        assert_eq!(v["metrics"]["headline"]["mean"], 8.0);
        assert_eq!(v["metrics"]["wall"]["mean"], 20);
        assert_eq!(v["cost"]["totalInputTokens"], 24690);
        assert_eq!(v["cost"]["usd"], 0.001037);
        let with_file = result_json(&make_result(8.0, 1, 0.0), None, 0.042, Some("a.md"));
        assert_eq!(with_file.as_object().unwrap().keys().next().unwrap(), "file");
        assert_eq!(with_file["misses"].as_array().unwrap().len(), 0);
    }

    fn with_images() -> Aggregate {
        let mut r = make_result(8.0, 1, 0.0);
        r.images = vec![
            ImageStat { src: "chart.png".into(), alt: "A chart".into(), fits: st(80.0, 0.0), alt_matches: Some(st(90.0, 0.0)) },
            ImageStat { src: "https://x.test/b.jpg".into(), alt: String::new(), fits: st(35.0, 0.0), alt_matches: None },
        ];
        r
    }

    #[test]
    fn images_table_and_json() {
        let text = format_report(&with_images(), None, 0.042);
        assert!(text.contains("\nImages (fits its section % yes, alt text matches % yes):"), "{text}");
        assert!(text.contains("  fits  80%  alt  90%  chart.png"), "{text}");
        assert!(text.contains("  fits  35%  alt none  https://x.test/b.jpg"), "{text}");
        assert!(!format_report(&make_result(8.0, 1, 0.0), None, 0.042).contains("Images ("));

        let v = result_json(&with_images(), None, 0.042, None);
        assert_eq!(v["images"][0]["src"], "chart.png");
        assert_eq!(v["images"][0]["fits"]["mean"], 80);
        assert_eq!(v["images"][0]["altMatches"]["mean"], 90);
        assert!(v["images"][1]["altMatches"].is_null());
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["model", "runs", "metrics", "sections", "headlines", "images", "misses", "borderline", "cost"]);
    }

    #[test]
    fn images_in_compare_and_marked_misses() {
        let t: Ordered<Target> = vec![("imagefit".into(), Target::Min(50.0))];
        let text = format_report(&with_images(), Some(&t), 0.042);
        assert!(text.contains("  fits  35% MISS  alt none  https://x.test/b.jpg"), "{text}");
        assert!(text.contains("  fits  80%  alt  90%  chart.png"), "{text}");
        let table = format_compare(&["a.md".into(), "b.md".into()], &[with_images(), make_result(8.0, 1, 0.0)], None, 0.042);
        assert!(table.contains("\nImages in a.md (fits its section % yes, alt text matches % yes):"), "{table}");
        assert!(table.contains("  fits  80%  alt  90%  chart.png"), "{table}");
        assert!(!table.contains("Images in b.md"), "{table}");
    }

    #[test]
    fn thousands_separator() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(1234567), "1,234,567");
    }
}
