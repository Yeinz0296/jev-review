//! Text, compare and JSON output, and the log file.

use crate::questions::{get, ReviewError};
use crate::grade::Grade;
use crate::items::ItemKind;
use crate::review::{Aggregate, Kind, Metric, Stat};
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

/// One item's row, such as "  keep  6.1  clarity  6.5  wall  72%  Setup".
/// A score is "label 6.1", a check "label 72%", a question it did not get "label none".
/// A graded value gets " MISS" and " borderline" marks.
fn item_row(result: &Aggregate, index: usize, kind: &ItemKind, grade: Option<&Grade>) -> String {
    let item = &result.items[index];
    let cells: Vec<String> = kind
        .questions
        .iter()
        .map(|(k, iq)| {
            let Some(m) = get(&item.metrics, k) else { return format!("{} none", iq.column) };
            let mark = match grade.and_then(|g| g.item(&format!("{}.{k}", item.kind), index)) {
                Some(t) => format!("{}{}", if t.met { "" } else { " MISS" }, if t.borderline { " borderline" } else { "" }),
                None => String::new(),
            };
            match m.kind {
                Kind::Score => format!("{} {:>4.1}{mark}", iq.column, m.stat.mean),
                Kind::Check => format!("{} {:>3.0}%{mark}", iq.column, m.stat.mean),
            }
        })
        .collect();
    format!("  {}  {}", cells.join("  "), item.name)
}

/// A table for each item kind that has items. With `file` (--compare), only the kinds marked for compare.
fn item_lines(result: &Aggregate, grade: Option<&Grade>, file: Option<&str>) -> Vec<String> {
    let mut lines = Vec::new();
    for (name, kind) in &result.kinds {
        if file.is_some() && !kind.compare {
            continue;
        }
        let rows: Vec<String> =
            result.items.iter().enumerate().filter(|(_, it)| &it.kind == name).map(|(i, _)| item_row(result, i, kind, grade)).collect();
        if rows.is_empty() {
            continue;
        }
        if let Some(title) = &kind.title {
            let title = file.map_or_else(|| title.clone(), |f| format!("{title} in {f}"));
            lines.push(format!("\n{title} {}", kind.legend));
        }
        lines.extend(rows);
    }
    lines
}

pub fn format_report(result: &Aggregate, grade: Option<&Grade>, price: f64) -> String {
    let n = result.runs;
    let mut lines: Vec<String> = Vec::new();
    if n > 1 {
        lines.push(format!("{n} runs: mean (min-max)"));
    }
    for (k, m) in &result.metrics {
        let mut mark = String::new();
        if let Some(j) = grade.and_then(|g| g.metric(k)) {
            mark = if j.met { "ok".to_string() } else { format!("MISS (target {})", j.target.text()) };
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
    lines.extend(item_lines(result, grade, None));
    if let Some(grade) = grade {
        let misses = grade.misses();
        if misses.is_empty() {
            lines.push("\nTARGETS MET".to_string());
        } else {
            lines.push(format!("\nMISSED:\n  {}", misses.join("\n  ")));
        }
        let border = grade.borderline_labels();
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

pub fn format_compare(names: &[String], results: &[Aggregate], grades: &[Option<Grade>], price: f64) -> String {
    let first = grades.iter().flatten().next();
    let runs = results.iter().map(|r| r.runs).max().unwrap_or(1);
    let mut header = vec!["Metric".to_string()];
    header.extend(names.iter().cloned());
    if first.is_some() {
        header.push("Target".to_string());
    }
    let mut rows: Vec<Vec<String>> = Vec::new();
    for (k, m) in &results[0].metrics {
        let mut row = vec![m.label.clone()];
        for (r, g) in results.iter().zip(grades) {
            let rm = get(&r.metrics, k).unwrap_or(m);
            let mut cell = fmt_stat(rm, r.runs > 1, true);
            if let Some(j) = g.as_ref().and_then(|g| g.metric(k)) {
                cell += " ";
                cell += if j.met { "ok" } else { "MISS" };
                if j.borderline {
                    cell += "~";
                }
            }
            row.push(cell);
        }
        if let Some(g) = first {
            row.push(g.metric(k).map_or("-".to_string(), |t| t.target.text()));
        }
        rows.push(row);
    }
    if first.is_some() {
        let mut row = vec!["All targets".to_string()];
        row.extend(grades.iter().map(|g| match g {
            Some(g) if g.passed() => "PASS".to_string(),
            Some(_) => "MISS".to_string(),
            None => String::new(),
        }));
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
    for ((name, r), g) in names.iter().zip(results).zip(grades) {
        out.extend(item_lines(r, g.as_ref(), Some(name)));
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

/// One item in --json: its name, its extra fields, then each question's stat (null when not asked).
/// A kind with one question puts that stat on the item itself.
fn item_json(item: &crate::items::Item, kind: &ItemKind) -> Value {
    let mut o = Map::new();
    o.insert(kind.name.clone(), json!(item.name));
    for (f, v) in &item.extra {
        o.insert(f.clone(), json!(v));
    }
    if let [(k, _)] = kind.questions.as_slice() {
        if let Some(Value::Object(s)) = get(&item.metrics, k).map(|m| stat_json(&m.stat, m.kind)) {
            o.extend(s);
        }
    } else {
        for (k, iq) in &kind.questions {
            let v = get(&item.metrics, k).map_or(Value::Null, |m| stat_json(&m.stat, m.kind));
            o.insert(iq.json.clone().unwrap_or_else(|| k.clone()), v);
        }
    }
    Value::Object(o)
}

/// The `--compare --json` output: one `result_json` per file, and whether each file meets
/// every target (null when there are no grades).
pub fn compare_json(results: &[Aggregate], grades: &[Option<Grade>], files: &[String], price: f64) -> Value {
    let each: Vec<Value> =
        results.iter().zip(grades).zip(files).map(|((r, g), f)| result_json(r, g.as_ref(), price, Some(f))).collect();
    let passed = if grades.iter().all(Option::is_none) {
        Value::Null
    } else {
        json!(grades.iter().map(|g| g.as_ref().is_some_and(Grade::passed)).collect::<Vec<_>>())
    };
    json!({"files": each, "passed": passed})
}

pub fn result_json(result: &Aggregate, grade: Option<&Grade>, price: f64, path: Option<&str>) -> Value {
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
    let total: i64 = tokens_of(result).iter().sum();
    let mut out = Map::new();
    if let Some(p) = path {
        out.insert("file".into(), json!(p));
    }
    out.insert("model".into(), json!(result.model));
    out.insert("runs".into(), json!(result.runs));
    out.insert("metrics".into(), Value::Object(metrics));
    for (name, kind) in &result.kinds {
        let items: Vec<_> = result.items.iter().filter(|it| &it.kind == name).collect();
        if items.is_empty() && kind.hide_when_empty {
            continue;
        }
        let list: Vec<Value> = items.iter().map(|it| item_json(it, kind)).collect();
        out.insert(format!("{name}s"), Value::Array(list));
    }
    out.insert("misses".into(), json!(grade.map(Grade::misses).unwrap_or_default()));
    out.insert("borderline".into(), json!(grade.map(Grade::borderline_names).unwrap_or_default()));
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
    use crate::questions::{Ordered, Questions, Target};
    use crate::items::Item;

    fn st(mean: f64, spread: f64) -> Stat {
        Stat { mean, min: mean - spread, max: mean + spread }
    }

    /// An item with (question key, kind, mean) metrics, labelled as in questions.json.
    fn item(kind: &str, name: &str, metrics: &[(&str, Kind, f64)]) -> Item {
        let mut it = Item::new(kind, "x1", name);
        let q = Questions::defaults();
        let label = |k: &str| get(&get(&q.items, kind).unwrap().questions, k).unwrap().label.clone();
        it.metrics = metrics.iter().map(|(k, kd, v)| (k.to_string(), Metric { label: label(k), kind: *kd, level: None, stat: st(*v, 0.0) })).collect();
        it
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
            items: vec![
                item("section", "One", &[("keep", Kind::Score, 6.1), ("clarity", Kind::Score, 6.5), ("wall", Kind::Check, 72.0)]),
                item("headline", "Alt", &[("score", Kind::Score, 6.0)]),
            ],
            kinds: q.items.clone(),
        }
    }

    fn targets() -> Ordered<Target> {
        Questions::defaults().targets
    }

    /// The text report of `r`, graded against `t` when given.
    fn report_of(r: &Aggregate, t: Option<&Ordered<Target>>) -> String {
        format_report(r, t.map(|t| Grade::of(r, t)).as_ref(), 0.042)
    }

    fn json_of(r: &Aggregate, t: Option<&Ordered<Target>>, path: Option<&str>) -> Value {
        result_json(r, t.map(|t| Grade::of(r, t)).as_ref(), 0.042, path)
    }

    fn table(names: &[String], rs: &[Aggregate], t: Option<&Ordered<Target>>) -> String {
        let grades: Vec<Option<Grade>> = rs.iter().map(|r| t.map(|t| Grade::of(r, t))).collect();
        format_compare(names, rs, &grades, 0.042)
    }

    #[test]
    fn report_text() {
        let t = targets();
        let text = report_of(&make_result(7.5, 3, 0.2), Some(&t));
        assert!(text.contains("7.5/10 (7.3-7.7)"));
        assert!(text.contains("keep  6.1  clarity  6.5  wall  72%  One"));
        assert!(text.contains("  headline  6.0  Alt"), "{text}");
        assert!(text.contains("TARGETS MET"));
        assert!(text.contains("3 runs: mean (min-max)"));
        assert!(text.contains("total: input tokens 37,035"));
        let single = report_of(&make_result(7.5, 1, 0.0), Some(&t));
        assert!(single.contains("input tokens 12,345 · about $0.0005 at $0.042 per million input tokens (output is free)"));
    }

    #[test]
    fn report_miss_and_no_targets() {
        let t = targets();
        let text = report_of(&make_result(5.0, 1, 0.0), Some(&t));
        assert!(text.contains("MISSED:"));
        assert!(text.contains("MISS (target >= 7)"));
        assert!(text.contains("  Headline: 5.0 (target >= 7)"));
        let plain = report_of(&make_result(5.0, 1, 0.0), None);
        assert!(!plain.contains("MISSED"));
        assert!(!plain.contains("TARGETS MET"));
    }

    #[test]
    fn report_borderline_line() {
        let t = targets();
        let text = report_of(&make_result(7.0, 3, 0.5), Some(&t));
        assert!(text.contains("ok borderline"));
        assert!(text.contains("Borderline (target inside the min-max range): Headline"));
    }

    #[test]
    fn compare_table() {
        let t = targets();
        let names = vec!["a.md".to_string(), "b.md".to_string()];
        let table = table(&names, &[make_result(8.0, 1, 0.0), make_result(6.0, 1, 0.0)], Some(&t));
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
        let table = table(&names, &[make_result(8.0, 1, 0.0)], None);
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
        let v = json_of(&make_result(8.0, 2, 0.0), Some(&t), None);
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["model", "runs", "metrics", "sections", "headlines", "misses", "borderline", "cost"]);
        assert_eq!(v["metrics"]["headline"]["mean"], 8.0);
        assert_eq!(v["metrics"]["wall"]["mean"], 20);
        assert_eq!(v["cost"]["totalInputTokens"], 24690);
        assert_eq!(v["cost"]["usd"], 0.001037);
        let with_file = json_of(&make_result(8.0, 1, 0.0), None, Some("a.md"));
        assert_eq!(with_file.as_object().unwrap().keys().next().unwrap(), "file");
        assert_eq!(with_file["misses"].as_array().unwrap().len(), 0);
    }

    fn with_images() -> Aggregate {
        let mut r = make_result(8.0, 1, 0.0);
        r.items.push(item("image", "chart.png", &[("fits", Kind::Check, 80.0), ("alt", Kind::Check, 90.0)]).with("alt", "A chart"));
        r.items.push(item("image", "https://x.test/b.jpg", &[("fits", Kind::Check, 35.0)]).with("alt", ""));
        r
    }

    #[test]
    fn images_table_and_json() {
        let text = report_of(&with_images(), None);
        assert!(text.contains("\nImages (fits its section % yes, alt text matches % yes):"), "{text}");
        assert!(text.contains("  fits  80%  alt  90%  chart.png"), "{text}");
        assert!(text.contains("  fits  35%  alt none  https://x.test/b.jpg"), "{text}");
        assert!(!report_of(&make_result(8.0, 1, 0.0), None).contains("Images ("));

        let v = json_of(&with_images(), None, None);
        assert_eq!(v["images"][0]["src"], "chart.png");
        assert_eq!(v["images"][0]["alt"], "A chart");
        assert_eq!(v["sections"][0], json!({"heading": "One", "keep": {"mean": 6.1, "min": 6.1, "max": 6.1}, "clarity": {"mean": 6.5, "min": 6.5, "max": 6.5}, "wall": {"mean": 72, "min": 72, "max": 72}}));
        assert_eq!(v["headlines"][0], json!({"text": "Alt", "mean": 6.0, "min": 6.0, "max": 6.0}));
        assert_eq!(v["images"][0]["fits"]["mean"], 80);
        assert_eq!(v["images"][0]["altMatches"]["mean"], 90);
        assert!(v["images"][1]["altMatches"].is_null());
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["model", "runs", "metrics", "sections", "headlines", "images", "misses", "borderline", "cost"]);
    }

    #[test]
    fn images_in_compare_and_marked_misses() {
        let t: Ordered<Target> = vec![("image.fits".into(), Target::Min(50.0))];
        let text = report_of(&with_images(), Some(&t));
        assert!(text.contains("  fits  35% MISS  alt none  https://x.test/b.jpg"), "{text}");
        assert!(text.contains("  fits  80%  alt  90%  chart.png"), "{text}");
        let table = table(&["a.md".into(), "b.md".into()], &[with_images(), make_result(8.0, 1, 0.0)], None);
        assert!(table.contains("\nImages in a.md (fits its section % yes, alt text matches % yes):"), "{table}");
        assert!(table.contains("  fits  80%  alt  90%  chart.png"), "{table}");
        assert!(!table.contains("Images in b.md"), "{table}");
    }

    #[test]
    fn image_borderline_in_table_text_and_json() {
        let mut r = with_images();
        r.items[3].metrics[0].1.stat = Stat { mean: 48.0, min: 40.0, max: 60.0 };
        let t: Ordered<Target> = vec![("image.fits".into(), Target::Min(50.0))];
        let out = report_of(&r, Some(&t));
        assert!(out.contains("  fits  48% MISS borderline  alt none  https://x.test/b.jpg"), "{out}");
        assert!(out.contains("Borderline (target inside the min-max range): Image fits its section, https://x.test/b.jpg"), "{out}");
        assert_eq!(json_of(&r, Some(&t), None)["borderline"], json!(["image.fits:https://x.test/b.jpg"]));
    }

    #[test]
    fn thousands_separator() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(1234567), "1,234,567");
    }
}
