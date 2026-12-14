//! Building the questions, reading the answers, and aggregating runs.

use crate::article::{split_sections, Section};
use crate::images::{base64, Prepared};
use crate::http::{post_jev, Http};
use crate::questions::{err, get, Ordered, Questions, ReviewError, Target, MODEL};
use serde_json::{json, Map, Value};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Score,
    Check,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stat {
    pub mean: f64,
    pub min: f64,
    pub max: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Metric {
    pub label: String,
    pub kind: Kind,
    pub level: Option<String>,
    pub stat: Stat,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SectionStat {
    pub heading: String,
    pub keep: Stat,
    pub clarity: Stat,
    pub wall: Stat,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeadlineStat {
    pub text: String,
    pub stat: Stat,
}

/// One image's checks across runs. `alt_matches` is None when the image has no alt text.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageStat {
    pub src: String,
    pub alt: String,
    pub fits: Stat,
    pub alt_matches: Option<Stat>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Aggregate {
    pub model: Option<String>,
    pub runs: usize,
    pub input_tokens: Vec<Option<i64>>,
    pub metrics: Ordered<Metric>,
    pub sections: Vec<SectionStat>,
    pub headlines: Vec<HeadlineStat>,
    pub images: Vec<ImageStat>,
}

pub struct Built {
    pub state: Value,
    pub questions: Map<String, Value>,
    pub sections: Vec<Section>,
    pub sids: Vec<String>,
    pub hids: Vec<String>,
    /// Image id, src, alt text, in article order of the --images list.
    pub images: Vec<(String, String, String)>,
    /// Reference string -> {format, data_base64}, for the request's `assets`.
    pub assets: Map<String, Value>,
}

fn strings(v: &[String]) -> Value {
    Value::Array(v.iter().map(|s| Value::String(s.clone())).collect())
}

/// `text` with ` reference` after the first image whose src is `src`, or None if there is none.
fn inline_image(text: &str, src: &str, reference: &str) -> Option<String> {
    let (_, end, _, _) = crate::images::image_spans(text).into_iter().find(|s| s.3 == src)?;
    Some(format!("{} {reference}{}", &text[..end], &text[end..]))
}

/// A reference string that cannot occur in the article by accident.
fn image_reference(i: usize) -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("jevimg-{:x}{:x}-{i}", std::process::id(), nanos)
}

pub fn build_questions(
    title: &str,
    deck: &str,
    body: &str,
    headlines: &[String],
    q: &Questions,
    images: &[Prepared],
) -> Built {
    let defaults = Questions::defaults();
    let (mut intro, mut sections) = split_sections(body);
    let sids: Vec<String> = (1..=sections.len()).map(|i| format!("s{i}")).collect();
    let hids: Vec<String> = (1..=headlines.len()).map(|i| format!("h{i}")).collect();

    // Each image goes right after its Markdown line, so Jev sees it where the reader does.
    // Its reference appears only there, so the image is sent once.
    let mut image_ids = Vec::new();
    let mut assets = Map::new();
    let mut image_state = Map::new();
    for (n, img) in images.iter().enumerate() {
        let iid = format!("i{}", n + 1);
        let reference = image_reference(n + 1);
        let place = if let Some(t) = inline_image(&intro, &img.src, &reference) {
            intro = t;
            "`article.intro`".to_string()
        } else if let Some((sid, s)) = sids.iter().zip(sections.iter_mut()).find(|(_, s)| inline_image(&s.text, &img.src, &reference).is_some()) {
            s.text = inline_image(&s.text, &img.src, &reference).unwrap_or_default();
            format!("`article.sections.{sid}`")
        } else {
            continue; // not in the text Jev sees (e.g. past the last section); an unreferenced asset is a 400
        };
        image_state.insert(iid.clone(), json!({"src": img.src, "alt": img.alt}));
        assets.insert(reference, json!({"type": "image", "format": img.format.wire_name(), "data_base64": base64(&img.data)}));
        image_ids.push((iid, img.src.clone(), img.alt.clone(), place));
    }
    let mut section_state = Map::new();
    for (sid, s) in sids.iter().zip(&sections) {
        section_state.insert(sid.clone(), json!({"heading": s.heading, "text": s.text}));
    }
    let mut state = Map::new();
    state.insert(
        "article".into(),
        json!({"title": title, "subtitle": deck, "intro": intro, "sections": section_state}),
    );
    if !image_state.is_empty() {
        state["article"]["images"] = Value::Object(image_state);
    }
    if !headlines.is_empty() {
        let mut hs = Map::new();
        for (hid, h) in hids.iter().zip(headlines) {
            hs.insert(hid.clone(), Value::String(h.clone()));
        }
        state.insert("headlines".into(), Value::Object(hs));
    }
    let opening = if !intro.is_empty() || sections.is_empty() { "`article.intro`" } else { "`article.sections.s1.text`" };

    let mut qs = Map::new();
    for (k, s) in &q.scores {
        qs.insert(
            k.clone(),
            json!({"type": "score", "instructions": s.instructions.replace("OPENING", opening), "criteria": strings(&s.criteria)}),
        );
    }
    for (k, c) in &q.checks {
        qs.insert(k.clone(), json!({"type": "noul", "instructions": c.instructions.replace("OPENING", opening)}));
    }
    let clarity = get(&q.scores, "clarity").or_else(|| get(&defaults.scores, "clarity")).map(|s| s.criteria.clone()).unwrap_or_default();
    let headline = get(&q.scores, "headline").or_else(|| get(&defaults.scores, "headline")).map(|s| s.criteria.clone()).unwrap_or_default();
    let sq = &q.section_questions;
    for sid in &sids {
        qs.insert(
            format!("section_{sid}"),
            json!({"type": "score", "criteria": strings(&q.section_levels), "instructions": sq.keep.replace("SID", sid)}),
        );
        qs.insert(format!("sectionwall_{sid}"), json!({"type": "noul", "instructions": sq.wall.replace("SID", sid)}));
        qs.insert(
            format!("sectionclarity_{sid}"),
            json!({"type": "score", "criteria": strings(&clarity), "instructions": sq.clarity.replace("SID", sid)}),
        );
    }
    for hid in &hids {
        qs.insert(
            format!("headline_{hid}"),
            json!({"type": "score", "criteria": strings(&headline), "instructions": sq.headline.replace("HID", hid)}),
        );
    }
    let iq = &q.image_questions;
    for (iid, _, alt, place) in &image_ids {
        qs.insert(format!("imagefit_{iid}"), json!({"type": "noul", "instructions": iq.fits.replace("IID", iid).replace("WHERE", place)}));
        if !alt.is_empty() {
            qs.insert(format!("imagealt_{iid}"), json!({"type": "noul", "instructions": iq.alt.replace("IID", iid).replace("WHERE", place)}));
        }
    }
    let images = image_ids.into_iter().map(|(iid, src, alt, _)| (iid, src, alt)).collect();
    Built { state: Value::Object(state), questions: qs, sections, sids, hids, images, assets }
}

/// round(x, 1): correctly rounded, ties to even on the exact binary value.
pub fn round1(x: f64) -> f64 {
    format!("{x:.1}").parse().unwrap_or(x)
}

fn to_ten(raw: f64, n_levels: usize) -> f64 {
    round1(raw / (n_levels as f64 - 1.0) * 10.0)
}

pub struct SectionRun {
    pub heading: String,
    pub keep: f64,
    pub clarity: f64,
    pub wall: f64,
}

/// One response: scores out of 10, checks as whole percents.
pub struct Run {
    pub model: Option<String>,
    pub input_tokens: Option<i64>,
    pub scores: Vec<f64>,
    pub checks: Vec<f64>,
    pub sections: Vec<SectionRun>,
    pub headlines: Vec<(String, f64)>,
    /// Per image: fits % yes, alt-matches % yes (None without alt text).
    pub images: Vec<(f64, Option<f64>)>,
}

pub fn parse_run(res: &Value, b: &Built, headlines: &[String], q: &Questions) -> Result<Run, ReviewError> {
    let answers = match res.get("answers") {
        Some(a) => a,
        None => return err("Jev response has no answers"),
    };
    let get_num = |k: &str, field: &str| -> Result<f64, ReviewError> {
        let v = &answers[k][field];
        v.as_f64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
            .ok_or_else(|| ReviewError(format!("Jev response is missing {field} for \"{k}\"")))
    };
    let n_crit = |k: &str| b.questions[k]["criteria"].as_array().map_or(0, Vec::len);

    let mut scores = Vec::new();
    for (k, s) in &q.scores {
        scores.push(to_ten(get_num(k, "score")?, s.criteria.len()));
    }
    let mut checks = Vec::new();
    for (k, _) in &q.checks {
        checks.push((get_num(k, "noul")? * 100.0).round_ties_even());
    }
    let mut sections = Vec::new();
    for (s, sid) in b.sections.iter().zip(&b.sids) {
        let ck = format!("sectionclarity_{sid}");
        sections.push(SectionRun {
            heading: s.heading.clone(),
            keep: to_ten(get_num(&format!("section_{sid}"), "score")?, q.section_levels.len()),
            clarity: to_ten(get_num(&ck, "score")?, n_crit(&ck)),
            wall: (get_num(&format!("sectionwall_{sid}"), "noul")? * 100.0).round_ties_even(),
        });
    }
    let mut hl = Vec::new();
    for (h, hid) in headlines.iter().zip(&b.hids) {
        let k = format!("headline_{hid}");
        hl.push((h.clone(), to_ten(get_num(&k, "score")?, n_crit(&k))));
    }
    let mut imgs = Vec::new();
    for (iid, _, alt) in &b.images {
        let fits = (get_num(&format!("imagefit_{iid}"), "noul")? * 100.0).round_ties_even();
        let alt_matches = if alt.is_empty() {
            None
        } else {
            Some((get_num(&format!("imagealt_{iid}"), "noul")? * 100.0).round_ties_even())
        };
        imgs.push((fits, alt_matches));
    }
    Ok(Run {
        model: res.get("model").and_then(Value::as_str).map(String::from),
        input_tokens: res
            .get("usage")
            .and_then(|u| u.get("input_tokens"))
            .and_then(|t| t.as_i64().or_else(|| t.as_f64().map(|f| f as i64))),
        scores,
        checks,
        sections,
        headlines: hl,
        images: imgs,
    })
}

pub fn stat(values: &[f64], pct: bool) -> Stat {
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    Stat {
        mean: if pct { mean.round_ties_even() } else { round1(mean) },
        min: values.iter().cloned().fold(f64::INFINITY, f64::min),
        max: values.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
    }
}

pub fn aggregate(runs: &[Run], q: &Questions) -> Aggregate {
    let mut metrics: Ordered<Metric> = Vec::new();
    for (i, (k, s)) in q.scores.iter().enumerate() {
        let st = stat(&runs.iter().map(|r| r.scores[i]).collect::<Vec<_>>(), false);
        let last = s.criteria.len() as f64 - 1.0;
        let idx = (st.mean / 10.0 * last).round_ties_even().clamp(0.0, last) as usize;
        metrics.push((k.clone(), Metric { label: s.label.clone(), kind: Kind::Score, level: Some(s.criteria[idx].clone()), stat: st }));
    }
    for (i, (k, c)) in q.checks.iter().enumerate() {
        let st = stat(&runs.iter().map(|r| r.checks[i]).collect::<Vec<_>>(), true);
        metrics.push((k.clone(), Metric { label: c.label.clone(), kind: Kind::Check, level: None, stat: st }));
    }
    let sections = runs[0]
        .sections
        .iter()
        .enumerate()
        .map(|(i, s)| SectionStat {
            heading: s.heading.clone(),
            keep: stat(&runs.iter().map(|r| r.sections[i].keep).collect::<Vec<_>>(), false),
            clarity: stat(&runs.iter().map(|r| r.sections[i].clarity).collect::<Vec<_>>(), false),
            wall: stat(&runs.iter().map(|r| r.sections[i].wall).collect::<Vec<_>>(), true),
        })
        .collect();
    let headlines = runs[0]
        .headlines
        .iter()
        .enumerate()
        .map(|(i, (text, _))| HeadlineStat {
            text: text.clone(),
            stat: stat(&runs.iter().map(|r| r.headlines[i].1).collect::<Vec<_>>(), false),
        })
        .collect();
    Aggregate {
        model: runs[0].model.clone(),
        runs: runs.len(),
        input_tokens: runs.iter().map(|r| r.input_tokens).collect(),
        metrics,
        sections,
        headlines,
        images: Vec::new(),
    }
}

/// Per-image stats across runs, matched to the images that were sent.
fn image_stats(runs: &[Run], b: &Built) -> Vec<ImageStat> {
    b.images
        .iter()
        .enumerate()
        .map(|(i, (_, src, alt))| ImageStat {
            src: src.clone(),
            alt: alt.clone(),
            fits: stat(&runs.iter().map(|r| r.images[i].0).collect::<Vec<_>>(), true),
            alt_matches: runs[0].images[i].1.map(|_| stat(&runs.iter().filter_map(|r| r.images[i].1).collect::<Vec<_>>(), true)),
        })
        .collect()
}

pub fn review(
    http: &dyn Http,
    api_key: &str,
    article: &(String, String, String),
    headlines: &[String],
    runs: usize,
    q: &Questions,
    images: &[Prepared],
) -> Result<Aggregate, ReviewError> {
    let (title, deck, body) = article;
    let built = build_questions(title, deck, body, headlines, q, images);
    let mut payload = json!({"model": MODEL, "state": built.state, "questions": built.questions});
    let mut headers: Vec<(&str, &str)> = Vec::new();
    if !built.assets.is_empty() {
        payload["assets"] = Value::Object(built.assets.clone());
        headers.push(("TypeSafe-Danger-Zone-Images", "true"));
    }
    let mut parsed = Vec::new();
    for i in 0..runs {
        if runs > 1 {
            eprintln!("jev-review: run {}/{}", i + 1, runs);
        }
        let res = post_jev(http, api_key, &payload, &headers)?;
        parsed.push(parse_run(&res, &built, headlines, q)?);
    }
    let mut agg = aggregate(&parsed, q);
    agg.images = image_stats(&parsed, &built);
    Ok(agg)
}

// ---------------------------------------------------------------- targets

/// (ok, borderline). Borderline: runs disagree and the target is inside the spread.
pub fn judge(s: &Stat, target: Target) -> (bool, bool) {
    let ok = match target {
        Target::Max(n) => s.mean <= n,
        Target::Min(n) => s.mean >= n,
    };
    let lim = target.limit();
    (ok, s.min < s.max && s.min <= lim && lim <= s.max)
}

pub struct Judged {
    pub key: String,
    pub ok: bool,
    pub borderline: bool,
    pub target: Target,
}

pub fn judge_all(metrics: &Ordered<Metric>, targets: &Ordered<Target>) -> Vec<Judged> {
    targets
        .iter()
        .filter_map(|(k, t)| {
            let m = get(metrics, k)?;
            let (ok, borderline) = judge(&m.stat, *t);
            Some(Judged { key: k.clone(), ok, borderline, target: *t })
        })
        .collect()
}

/// The mean as printed: a score keeps its decimal (7.0), a check is a whole number.
pub fn mean_text(m: &Metric) -> String {
    match m.kind {
        Kind::Score => format!("{:?}", m.stat.mean),
        Kind::Check => format!("{}", m.stat.mean as i64),
    }
}

/// Misses such as "Opening: 6.4 (target >= 7)", with " (borderline)" when it could go either way.
pub const IMAGE_TARGETS: [(&str, &str); 2] = [("imagefit", "Image fits its section"), ("imagealt", "Alt text matches the image")];

pub fn check_targets(result: &Aggregate, targets: &Ordered<Target>) -> Vec<String> {
    let mut misses: Vec<String> = judge_all(&result.metrics, targets)
        .into_iter()
        .filter(|j| !j.ok)
        .map(|j| {
            let m = get(&result.metrics, &j.key).expect("judged metric exists");
            format!("{}: {} (target {}){}", m.label, mean_text(m), j.target.text(), if j.borderline { " (borderline)" } else { "" })
        })
        .collect();
    for img in &result.images {
        for (key, label) in IMAGE_TARGETS {
            let stat = if key == "imagefit" { Some(&img.fits) } else { img.alt_matches.as_ref() };
            if let (Some(st), Some(t)) = (stat, get(targets, key)) {
                let (ok, borderline) = judge(st, *t);
                if !ok {
                    let tail = if borderline { " (borderline)" } else { "" };
                    misses.push(format!("{label}, {}: {:.0} (target {}){tail}", img.src, st.mean, t.text()));
                }
            }
        }
    }
    misses
}

/// Whether image stat `key` ("imagefit"/"imagealt") misses its target, if one is set.
pub fn image_misses(stat: &Stat, key: &str, targets: Option<&Ordered<Target>>) -> bool {
    targets.and_then(|t| get(t, key)).is_some_and(|t| !judge(stat, *t).0)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A Jev-shaped response for whatever questions were sent.
    pub fn fake_response(questions: &Map<String, Value>, score: f64, noul: f64, tokens: i64) -> Value {
        let mut answers = Map::new();
        for (k, q) in questions {
            if q["type"] == "score" {
                answers.insert(k.clone(), json!({"score": score, "confidence": 0.9}));
            } else {
                let n = if k == "promise" || k == "ending" { 0.8 } else { noul };
                answers.insert(k.clone(), json!({"noul": n}));
            }
        }
        json!({"model": "jev-latest", "answers": answers, "usage": {"input_tokens": tokens}})
    }

    fn metric(mean: f64, lo: f64, hi: f64) -> Stat {
        Stat { mean, min: lo, max: hi }
    }

    fn built(body: &str, headlines: &[String]) -> (Built, Questions) {
        let q = Questions::defaults();
        (build_questions("T", "S", body, headlines, &q, &[]), q)
    }

    #[test]
    fn at_least_and_max_misses() {
        let mut metrics: Ordered<Metric> = Vec::new();
        for (k, label, kind, mean) in [("a", "A", Kind::Score, 6.9), ("b", "B", Kind::Check, 25.0), ("c", "C", Kind::Check, 45.0)] {
            metrics.push((k.into(), Metric { label: label.into(), kind, level: None, stat: metric(mean, mean, mean) }));
        }
        let r = Aggregate { model: None, runs: 1, input_tokens: vec![], metrics, sections: vec![], headlines: vec![], images: vec![] };
        let targets = vec![("a".into(), Target::Min(7.0)), ("b".into(), Target::Max(30.0)), ("c".into(), Target::Max(30.0))];
        let misses = check_targets(&r, &targets);
        assert_eq!(misses, ["A: 6.9 (target >= 7)", "C: 45 (target <= 30)"]);
    }

    #[test]
    fn exact_boundary_passes() {
        assert_eq!(judge(&metric(7.0, 7.0, 7.0), Target::Min(7.0)), (true, false));
        assert_eq!(judge(&metric(30.0, 30.0, 30.0), Target::Max(30.0)), (true, false));
    }

    #[test]
    fn borderline() {
        assert_eq!(judge(&metric(6.7, 6.5, 7.2), Target::Min(7.0)), (false, true));
        assert_eq!(judge(&metric(7.4, 7.2, 7.6), Target::Min(7.0)), (true, false));
        assert_eq!(judge(&metric(28.0, 20.0, 35.0), Target::Max(30.0)), (true, true));
    }

    #[test]
    fn borderline_miss_text() {
        let m = Metric { label: "A".into(), kind: Kind::Score, level: None, stat: metric(6.7, 6.5, 7.2) };
        let r = Aggregate { model: None, runs: 3, input_tokens: vec![], metrics: vec![("a".into(), m)], sections: vec![], headlines: vec![], images: vec![] };
        let miss = check_targets(&r, &vec![("a".into(), Target::Min(7.0))]);
        assert!(miss[0].ends_with("(borderline)"));
    }

    #[test]
    fn mean_min_max_across_runs() {
        let (b, q) = built("Intro\n\n## One\n\ntext", &[]);
        let runs: Vec<Run> = [(2.0, 0.2), (3.0, 0.4), (4.0, 0.6)]
            .iter()
            .map(|(s, n)| parse_run(&fake_response(&b.questions, *s, *n, 1000), &b, &[], &q).unwrap())
            .collect();
        let agg = aggregate(&runs, &q);
        let h = &get(&agg.metrics, "headline").unwrap().stat;
        assert_eq!((h.min, h.mean, h.max), (5.0, 7.5, 10.0));
        let w = &get(&agg.metrics, "wall").unwrap().stat;
        assert_eq!((w.min, w.mean, w.max), (20.0, 40.0, 60.0));
        assert_eq!(agg.sections[0].keep.mean, 7.5);
        assert_eq!(agg.runs, 3);
        assert_eq!(get(&agg.metrics, "headline").unwrap().level.as_deref(), Some("Specific and intriguing; a curious reader in the topic would click"));
    }

    #[test]
    fn section_and_headline_questions_added() {
        let (b, _) = built("## A\ntext\n## B\ntext", &["Alt".to_string()]);
        assert_eq!(b.questions["sectionwall_s2"]["type"], "noul");
        assert_eq!(
            b.questions["sectionwall_s1"]["instructions"],
            "Is `article.sections.s1` a long run of plain paragraphs with no list, image, table or code block to break it up?"
        );
        assert_eq!(b.questions["sectionclarity_s1"]["criteria"], b.questions["clarity"]["criteria"]);
        assert_eq!(
            b.questions["headline_h1"]["instructions"],
            "Would someone scrolling a list of articles click on the headline `headlines.h1`, for the article `article`?"
        );
        assert_eq!(b.state["headlines"]["h1"], "Alt");
        // with no intro, the opening questions look at the first section
        assert!(b.questions["opening"]["instructions"].as_str().unwrap().contains("`article.sections.s1.text`"));
        let (b2, _) = built("Intro\n\n## A\ntext", &[]);
        assert!(b2.questions["opening"]["instructions"].as_str().unwrap().contains("`article.intro`"));
    }

    #[test]
    fn question_order() {
        let (b, _) = built("Intro\n\n## A\ntext", &["Alt".to_string()]);
        let keys: Vec<&str> = b.questions.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            ["headline", "opening", "clarity", "finish", "promise", "wall", "ending", "ai", "section_s1", "sectionwall_s1", "sectionclarity_s1", "headline_h1"]
        );
    }

    #[test]
    fn review_makes_one_call_per_run() {
        use crate::http::HttpResponse;
        use std::cell::RefCell;

        struct Fake {
            calls: RefCell<Vec<Value>>,
        }
        impl Http for Fake {
            fn post(&self, _: &str, _: &str, body: &str, _: &[(&str, &str)]) -> Result<HttpResponse, String> {
                let payload: Value = serde_json::from_str(body).unwrap();
                let res = fake_response(payload["questions"].as_object().unwrap(), 3.0, 0.2, 1000);
                self.calls.borrow_mut().push(payload);
                Ok(HttpResponse { status: 200, retry_after: None, body: res.to_string() })
            }
        }

        let fake = Fake { calls: RefCell::new(Vec::new()) };
        let article = ("T".to_string(), "S".to_string(), "Intro\n\n## One\n\ntext".to_string());
        let agg = review(&fake, "key", &article, &[], 3, &Questions::defaults(), &[]).unwrap();
        let calls = fake.calls.borrow();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0]["model"], "jev-latest");
        assert_eq!(get(&agg.metrics, "headline").unwrap().stat.mean, 7.5);
    }

    fn photo(src: &str, alt: &str) -> crate::images::Prepared {
        crate::images::Prepared {
            src: src.into(),
            alt: alt.into(),
            format: crate::images::Format::Png,
            data: crate::images::tests::png(800, 600),
        }
    }

    #[test]
    fn images_go_inline_in_the_text_once() {
        let q = Questions::defaults();
        let body = "Intro ![](top.png)\n\n## One\n\nText ![A chart](chart.png \"t\") after";
        let b = build_questions("T", "S", body, &[], &q, &[photo("chart.png", "A chart"), photo("top.png", "")]);
        assert_eq!(b.assets.len(), 2);
        let text = b.state["article"]["sections"]["s1"]["text"].as_str().unwrap();
        let reference = b.assets.keys().find(|r| text.contains(r.as_str())).expect("chart inline in s1");
        assert!(text.contains(&format!("![A chart](chart.png \"t\") {reference} after")), "{text}");
        assert_eq!(b.assets[reference]["format"], "png");
        assert!(b.assets[reference]["data_base64"].as_str().unwrap().starts_with("iVBORw0KGgo"));
        assert!(b.state["article"]["intro"].as_str().unwrap().starts_with("Intro ![](top.png) jevimg-"));
        assert_eq!(b.state["article"]["images"]["i1"], json!({"src": "chart.png", "alt": "A chart"}));
        assert!(b.questions["imagefit_i1"]["instructions"].as_str().unwrap().contains("`article.sections.s1`"));
        assert!(b.questions["imagefit_i2"]["instructions"].as_str().unwrap().contains("`article.intro`"));
        assert!(b.questions["imagealt_i1"]["instructions"].as_str().unwrap().contains("`article.sections.s1`"));
        assert!(b.questions.get("imagealt_i2").is_none(), "no alt text, no alt question");
        // each reference appears exactly once in the whole request, so each image is sent once
        let all = serde_json::to_string(&json!({"s": b.state, "q": b.questions})).unwrap();
        for r in b.assets.keys() {
            assert_eq!(all.matches(r.as_str()).count(), 1, "{r}");
        }
    }

    #[test]
    fn review_sends_the_header_and_reports_each_image() {
        use crate::http::HttpResponse;
        use std::cell::RefCell;

        struct Fake {
            headers: RefCell<Vec<Vec<(String, String)>>>,
        }
        impl Http for Fake {
            fn post(&self, _: &str, _: &str, body: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, String> {
                let payload: Value = serde_json::from_str(body).unwrap();
                self.headers.borrow_mut().push(headers.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect());
                let res = fake_response(payload["questions"].as_object().unwrap(), 3.0, 0.8, 1000);
                Ok(HttpResponse { status: 200, retry_after: None, body: res.to_string() })
            }
        }
        let fake = Fake { headers: RefCell::new(Vec::new()) };
        let article = ("T".to_string(), "S".to_string(), "Intro\n\n## One\n\n![A chart](chart.png)".to_string());
        let q = Questions::defaults();
        let agg = review(&fake, "key", &article, &[], 2, &q, &[photo("chart.png", "A chart")]).unwrap();
        assert_eq!(fake.headers.borrow()[0], vec![("TypeSafe-Danger-Zone-Images".to_string(), "true".to_string())]);
        assert_eq!(agg.images.len(), 1);
        assert_eq!(agg.images[0].src, "chart.png");
        assert_eq!(agg.images[0].fits.mean, 80.0);
        assert_eq!(agg.images[0].alt_matches.unwrap().mean, 80.0);

        let plain = review(&fake, "key", &article, &[], 1, &q, &[]).unwrap();
        assert!(plain.images.is_empty());
        assert!(fake.headers.borrow()[2].is_empty(), "no images, no header");
    }

    #[test]
    fn html_images_go_inline_after_the_tag() {
        let q = Questions::defaults();
        let body = "## One\n\nText <img src=\"chart.png\" alt=\"A chart\"> after";
        let b = build_questions("T", "S", body, &[], &q, &[photo("chart.png", "A chart")]);
        let text = b.state["article"]["sections"]["s1"]["text"].as_str().unwrap();
        let reference = b.assets.keys().next().unwrap();
        assert!(text.contains(&format!("<img src=\"chart.png\" alt=\"A chart\"> {reference} after")), "{text}");
    }

    #[test]
    fn image_targets_add_misses_per_image() {
        let img = |src: &str, fits: f64, alt: Option<f64>| ImageStat {
            src: src.into(),
            alt: String::new(),
            fits: metric(fits, fits, fits),
            alt_matches: alt.map(|a| metric(a, a, a)),
        };
        let r = Aggregate {
            model: None,
            runs: 1,
            input_tokens: vec![],
            metrics: vec![],
            sections: vec![],
            headlines: vec![],
            images: vec![img("good.png", 90.0, Some(95.0)), img("bad.png", 30.0, Some(40.0)), img("noalt.png", 80.0, None)],
        };
        let t: Ordered<Target> = vec![("imagefit".into(), Target::Min(60.0)), ("imagealt".into(), Target::Min(50.0))];
        assert_eq!(
            check_targets(&r, &t),
            vec![
                "Image fits its section, bad.png: 30 (target >= 60)".to_string(),
                "Alt text matches the image, bad.png: 40 (target >= 50)".to_string(),
            ]
        );
        assert!(check_targets(&r, &vec![]).is_empty(), "no image targets, no image misses");
    }

    #[test]
    fn missing_answer_is_an_error() {
        let (b, q) = built("x", &[]);
        let mut res = fake_response(&b.questions, 3.0, 0.2, 10);
        res["answers"].as_object_mut().unwrap().remove("headline");
        assert!(parse_run(&res, &b, &[], &q).is_err());
        assert_eq!(parse_run(&json!({}), &b, &[], &q).err().unwrap().0, "Jev response has no answers");
    }
}
