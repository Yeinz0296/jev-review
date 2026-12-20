//! Building the questions, reading the answers, and aggregating runs.

use crate::article::{split_sections, Article};
use crate::images::{base64, mark, Prepared};
use crate::items::{self, Item, ItemKind};
use crate::http::{post_jev, Http};
use crate::questions::{err, Ordered, Questions, ReviewError, MODEL};
use serde_json::{json, Map, Value};
use std::path::PathBuf;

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
pub struct Aggregate {
    pub model: Option<String>,
    pub runs: usize,
    pub input_tokens: Vec<Option<i64>>,
    pub metrics: Ordered<Metric>,
    /// Sections, other headlines and images, each with its Metrics.
    pub items: Vec<Item>,
    /// The item kinds the items belong to, in report order.
    pub kinds: Ordered<ItemKind>,
}

pub struct Built {
    pub state: Value,
    pub questions: Map<String, Value>,
    /// Sections, then other headlines, then the images placed in the text.
    pub items: Vec<Item>,
    /// Reference string -> {format, data_base64}, for the request's `assets`.
    pub assets: Map<String, Value>,
}

fn strings(v: &[String]) -> Value {
    Value::Array(v.iter().map(|s| Value::String(s.clone())).collect())
}

pub fn build_questions(
    title: &str,
    deck: &str,
    body: &str,
    headlines: &[String],
    q: &Questions,
    images: &[Prepared],
) -> Built {
    // Each image's reference goes right after the image, once, so Jev sees it where the
    // reader does and the image is sent once.
    let srcs: Vec<&str> = images.iter().map(|img| img.src.as_str()).collect();
    let taken = format!("{title}\n{deck}\n{}", headlines.join("\n"));
    let (marked, references) = mark(body, &srcs, &taken);
    let (intro, sections) = split_sections(&marked);
    let sids: Vec<String> = (1..=sections.len()).map(|i| format!("s{i}")).collect();
    let hids: Vec<String> = (1..=headlines.len()).map(|i| format!("h{i}")).collect();

    let mut image_items = Vec::new();
    let mut assets = Map::new();
    let mut image_state = Map::new();
    for (img, reference) in images.iter().zip(references) {
        let Some(reference) = reference else { continue }; // not in the text; main warns
        let place = if intro.contains(&reference) {
            "`article.intro`".to_string()
        } else {
            match sids.iter().zip(&sections).find(|(_, s)| s.text.contains(&reference) || s.heading.contains(&reference)) {
                Some((sid, _)) => format!("`article.sections.{sid}`"),
                None => continue,
            }
        };
        let iid = format!("i{}", image_items.len() + 1);
        image_state.insert(iid.clone(), json!({"src": img.src, "alt": img.alt}));
        assets.insert(reference, json!({"type": "image", "format": img.format.wire_name(), "data_base64": base64(&img.data)}));
        image_items.push(Item::new("image", &iid, &img.src).with("alt", &img.alt).at(&place));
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
    let mut items: Vec<Item> = sids.iter().zip(&sections).map(|(sid, s)| Item::new("section", sid, &s.heading)).collect();
    items.extend(hids.iter().zip(headlines).map(|(hid, h)| Item::new("headline", hid, h)));
    items.extend(image_items);
    qs.extend(items::ask(&items, q));
    Built { state: Value::Object(state), questions: qs, items, assets }
}

/// round(x, 1): correctly rounded, ties to even on the exact binary value.
pub fn round1(x: f64) -> f64 {
    format!("{x:.1}").parse().unwrap_or(x)
}

pub fn to_ten(raw: f64, n_levels: usize) -> f64 {
    round1(raw / (n_levels as f64 - 1.0) * 10.0)
}

/// One response: scores out of 10, checks as whole percents.
pub struct Run {
    pub model: Option<String>,
    pub input_tokens: Option<i64>,
    pub scores: Vec<f64>,
    pub checks: Vec<f64>,
    /// For each item of the Built: (question key, value).
    pub items: Vec<Ordered<f64>>,
}

/// The number in answer `k`, field `field` ("score" or "noul").
pub fn answer(answers: &Value, k: &str, field: &str) -> Result<f64, ReviewError> {
    let v = &answers[k][field];
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        .ok_or_else(|| ReviewError(format!("Jev response is missing {field} for \"{k}\"")))
}

pub fn parse_run(res: &Value, b: &Built, q: &Questions) -> Result<Run, ReviewError> {
    let answers = match res.get("answers") {
        Some(a) => a,
        None => return err("Jev response has no answers"),
    };
    let mut scores = Vec::new();
    for (k, s) in &q.scores {
        scores.push(to_ten(answer(answers, k, "score")?, s.criteria.len()));
    }
    let mut checks = Vec::new();
    for (k, _) in &q.checks {
        checks.push((answer(answers, k, "noul")? * 100.0).round_ties_even());
    }
    Ok(Run {
        model: res.get("model").and_then(Value::as_str).map(String::from),
        input_tokens: res
            .get("usage")
            .and_then(|u| u.get("input_tokens"))
            .and_then(|t| t.as_i64().or_else(|| t.as_f64().map(|f| f as i64))),
        scores,
        checks,
        items: items::read(res, &b.items, q)?,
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

pub fn aggregate(runs: &[Run], b: &Built, q: &Questions) -> Aggregate {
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
    let per_run: Vec<Vec<Ordered<f64>>> = runs.iter().map(|r| r.items.clone()).collect();
    Aggregate {
        model: runs[0].model.clone(),
        runs: runs.len(),
        input_tokens: runs.iter().map(|r| r.input_tokens).collect(),
        metrics,
        items: items::aggregate(&b.items, &per_run, q),
        kinds: q.items.clone(),
    }
}

/// Where `--images` loads the article's images from.
#[derive(Debug, Clone, Default)]
pub struct ImageSource {
    /// The article's folder, for relative paths.
    pub dir: PathBuf,
    /// Site URL for paths that start with /.
    pub base: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Other headlines to score, besides the title.
    pub headlines: Vec<String>,
    /// Calls to make. Must be 1 or more.
    pub runs: usize,
    /// Send the article's images, loaded from here. None: send no images.
    pub images: Option<ImageSource>,
}

/// One article's result, and the messages about it for the user (skipped or resized images).
#[derive(Debug, Clone, PartialEq)]
pub struct Reviewed {
    pub result: Aggregate,
    pub warnings: Vec<String>,
}

/// Score one article: load its images if asked, then make `runs` calls to Jev.
pub fn review(http: &dyn Http, api_key: &str, article: &Article, opts: &Options, q: &Questions) -> Result<Reviewed, ReviewError> {
    let mut warnings = Vec::new();
    let images = match &opts.images {
        Some(source) => {
            let (ready, notes) = crate::images::prepare(&article.body, &source.dir, source.base.as_deref(), http);
            if ready.is_empty() && notes.is_empty() {
                warnings.push("--images found no images".to_string());
            }
            warnings.extend(notes);
            ready
        }
        None => Vec::new(),
    };
    let built = build_questions(&article.title, &article.subtitle, &article.body, &opts.headlines, q, &images);
    for img in &images {
        if !built.items.iter().any(|it| it.kind == "image" && it.name == img.src) {
            warnings.push(format!("not placed {}: not found outside code blocks", img.src));
        }
    }
    let mut payload = json!({"model": MODEL, "state": built.state, "questions": built.questions});
    let mut headers: Vec<(&str, &str)> = Vec::new();
    if !built.assets.is_empty() {
        payload["assets"] = Value::Object(built.assets.clone());
        headers.push(("TypeSafe-Danger-Zone-Images", "true"));
    }
    let mut parsed = Vec::new();
    for i in 0..opts.runs {
        if opts.runs > 1 {
            eprintln!("jev-review: run {}/{}", i + 1, opts.runs);
        }
        let res = post_jev(http, api_key, &payload, &headers)?;
        parsed.push(parse_run(&res, &built, q)?);
    }
    Ok(Reviewed { result: aggregate(&parsed, &built, q), warnings })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::questions::get;

    /// A Jev-shaped response for whatever questions were sent.
    pub fn fake_response(questions: &Map<String, Value>, score: f64, noul: f64, tokens: i64) -> Value {
        let mut answers = Map::new();
        for (k, q) in questions {
            if q["type"] == "score" {
                answers.insert(k.clone(), json!({"score": score, "confidence": 0.9}));
            } else {
                let n = if k == "promise" || k == "ending" || k == "summary_fit" { 0.8 } else { noul };
                answers.insert(k.clone(), json!({"noul": n}));
            }
        }
        json!({"model": "jev-latest", "answers": answers, "usage": {"input_tokens": tokens}})
    }

    fn built(body: &str, headlines: &[String]) -> (Built, Questions) {
        let q = Questions::defaults();
        (build_questions("T", "S", body, headlines, &q, &[]), q)
    }

    #[test]
    fn mean_min_max_across_runs() {
        let (b, q) = built("Intro\n\n## One\n\ntext", &[]);
        let runs: Vec<Run> = [(2.0, 0.2), (3.0, 0.4), (4.0, 0.6)]
            .iter()
            .map(|(s, n)| parse_run(&fake_response(&b.questions, *s, *n, 1000), &b, &q).unwrap())
            .collect();
        let agg = aggregate(&runs, &b, &q);
        let h = &get(&agg.metrics, "headline").unwrap().stat;
        assert_eq!((h.min, h.mean, h.max), (5.0, 7.5, 10.0));
        let w = &get(&agg.metrics, "wall").unwrap().stat;
        assert_eq!((w.min, w.mean, w.max), (20.0, 40.0, 60.0));
        assert_eq!(get(&agg.items[0].metrics, "keep").unwrap().stat.mean, 7.5);
        assert_eq!(agg.runs, 3);
        assert_eq!(get(&agg.metrics, "headline").unwrap().level.as_deref(), Some("Specific and intriguing; a curious reader in the topic would click"));
    }

    #[test]
    fn section_and_headline_questions_added() {
        let (b, _) = built("## A\ntext\n## B\ntext", &["Alt".to_string()]);
        assert_eq!(b.questions["section_wall_s2"]["type"], "noul");
        assert_eq!(
            b.questions["section_wall_s1"]["instructions"],
            "Is `article.sections.s1` a long run of plain paragraphs with no list, image, table or code block to break it up?"
        );
        assert_eq!(b.questions["section_clarity_s1"]["criteria"], b.questions["clarity"]["criteria"]);
        assert_eq!(
            b.questions["headline_score_h1"]["instructions"],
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
            ["headline", "opening", "clarity", "finish", "promise", "wall", "ending", "ai", "section_keep_s1", "section_clarity_s1", "section_wall_s1", "headline_score_h1"]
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
        let article = Article { title: "T".into(), subtitle: "S".into(), body: "Intro\n\n## One\n\ntext".into() };
        let agg = review(&fake, "key", &article, &Options { runs: 3, ..Default::default() }, &Questions::defaults()).unwrap().result;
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
        assert!(b.questions["image_fits_i1"]["instructions"].as_str().unwrap().contains("`article.sections.s1`"));
        assert!(b.questions["image_fits_i2"]["instructions"].as_str().unwrap().contains("`article.intro`"));
        assert!(b.questions["image_alt_i1"]["instructions"].as_str().unwrap().contains("`article.sections.s1`"));
        assert!(b.questions.get("image_alt_i2").is_none(), "no alt text, no alt question");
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
        let dir = crate::env::tests::temp_dir("review-images");
        std::fs::write(dir.join("chart.png"), crate::images::tests::png(800, 600)).unwrap();
        let article = Article { title: "T".into(), subtitle: "S".into(), body: "Intro\n\n## One\n\n![A chart](chart.png)".into() };
        let q = Questions::defaults();
        let with_images = Options { runs: 2, images: Some(ImageSource { dir: dir.clone(), base: None }), ..Default::default() };
        let reviewed = review(&fake, "key", &article, &with_images, &q).unwrap();
        assert!(reviewed.warnings.is_empty(), "{:?}", reviewed.warnings);
        let agg = reviewed.result;
        assert_eq!(fake.headers.borrow()[0], vec![("TypeSafe-Danger-Zone-Images".to_string(), "true".to_string())]);
        let images: Vec<_> = agg.items.iter().filter(|it| it.kind == "image").collect();
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].name, "chart.png");
        assert_eq!(get(&images[0].metrics, "fits").unwrap().stat.mean, 80.0);
        assert_eq!(get(&images[0].metrics, "alt").unwrap().stat.mean, 80.0);

        let plain = review(&fake, "key", &article, &Options { runs: 1, ..Default::default() }, &q).unwrap().result;
        assert!(plain.items.iter().all(|it| it.kind != "image"));
        assert!(fake.headers.borrow()[2].is_empty(), "no images, no header");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn images_in_code_blocks_do_not_take_the_reference() {
        let q = Questions::defaults();
        let body = "Intro\n\n```md\n![](chart.png)\n```\n\n## One\n\nx\n\n## Two\n\n![A chart](chart.png)";
        let b = build_questions("T", "S", body, &[], &q, &[photo("chart.png", "A chart")]);
        assert_eq!(b.state["article"]["intro"], "Intro\n\n```md\n![](chart.png)\n```");
        assert_eq!(b.state["article"]["sections"]["s2"]["text"], "![A chart](chart.png) jevimg-01");
        assert!(b.questions["image_fits_i1"]["instructions"].as_str().unwrap().contains("`article.sections.s2`"));
    }

    #[test]
    fn review_warns_about_images_it_does_not_send() {
        struct Fake;
        impl Http for Fake {
            fn post(&self, _: &str, _: &str, body: &str, _: &[(&str, &str)]) -> Result<crate::http::HttpResponse, String> {
                let payload: Value = serde_json::from_str(body).unwrap();
                let res = fake_response(payload["questions"].as_object().unwrap(), 3.0, 0.5, 10);
                Ok(crate::http::HttpResponse { status: 200, retry_after: None, body: res.to_string() })
            }
        }
        let dir = crate::env::tests::temp_dir("review-warnings");
        let opts = Options { runs: 1, images: Some(ImageSource { dir: dir.clone(), base: None }), ..Default::default() };
        let q = Questions::defaults();
        let article = |body: &str| Article { title: "T".into(), subtitle: String::new(), body: body.into() };

        let none = review(&Fake, "key", &article("No images here."), &opts, &q).unwrap();
        assert_eq!(none.warnings, vec!["--images found no images".to_string()]);

        let missing = review(&Fake, "key", &article("![](gone.png)"), &opts, &q).unwrap();
        assert_eq!(missing.warnings.len(), 1);
        assert!(missing.warnings[0].starts_with("skipped gone.png: "), "{:?}", missing.warnings);
        assert!(missing.result.items.iter().all(|it| it.kind != "image"));
        std::fs::remove_dir_all(dir).unwrap();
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
    fn missing_answer_is_an_error() {
        let (b, q) = built("x", &[]);
        let mut res = fake_response(&b.questions, 3.0, 0.2, 10);
        res["answers"].as_object_mut().unwrap().remove("headline");
        assert!(parse_run(&res, &b, &q).is_err());
        assert_eq!(parse_run(&json!({}), &b, &q).err().unwrap().0, "Jev response has no answers");
    }
}
