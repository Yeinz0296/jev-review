//! Default questions and targets (embedded from questions.json at the repo root),
//! and the config merge.

use serde_json::Value;
use std::fmt;

const DEFAULTS_JSON: &str = include_str!("../questions.json");

pub const JEV_URL: &str = "https://api.typesafe.ai/v1/systemone";
pub const MODEL: &str = "jev-latest";
pub const MAX_SECTIONS: usize = 12;
/// USD per million input tokens, as of Dec 2026. Output is free.
pub const PRICE_PER_MTOK: f64 = 0.042;

/// Anything that should end the run with exit code 2.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewError(pub String);

impl fmt::Display for ReviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

pub fn err<T>(msg: impl Into<String>) -> Result<T, ReviewError> {
    Err(ReviewError(msg.into()))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Score {
    pub label: String,
    pub instructions: String,
    pub criteria: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub label: String,
    pub instructions: String,
}

/// A number in the config means "at least", {"max": n} means "at most".
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Min(f64),
    Max(f64),
}

impl Target {
    pub fn limit(self) -> f64 {
        match self {
            Target::Min(n) | Target::Max(n) => n,
        }
    }

    pub fn text(self) -> String {
        match self {
            Target::Min(n) => format!(">= {n}"),
            Target::Max(n) => format!("<= {n}"),
        }
    }
}

/// An insertion-ordered list of (key, value): config and output keep the order the keys were given in.
pub type Ordered<T> = Vec<(String, T)>;

pub fn get<'a, T>(list: &'a Ordered<T>, key: &str) -> Option<&'a T> {
    list.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn upsert<T>(list: &mut Ordered<T>, key: &str, value: T) {
    match list.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = value,
        None => list.push((key.to_string(), value)),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SectionQuestions {
    pub keep: String,
    pub wall: String,
    pub clarity: String,
    pub headline: String,
}

/// Wording for --images. IID is the image id; WHERE is the path of the part it appears in.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageQuestions {
    pub fits: String,
    pub alt: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Questions {
    pub scores: Ordered<Score>,
    pub checks: Ordered<Check>,
    pub targets: Ordered<Target>,
    pub section_levels: Vec<String>,
    pub section_questions: SectionQuestions,
    pub image_questions: ImageQuestions,
}

fn str_of(v: &Value, what: &str) -> String {
    v.as_str().unwrap_or_else(|| panic!("questions.json: {what} is not a string")).to_string()
}

fn str_list(v: &Value, what: &str) -> Vec<String> {
    v.as_array()
        .unwrap_or_else(|| panic!("questions.json: {what} is not a list"))
        .iter()
        .map(|x| str_of(x, what))
        .collect()
}

fn target_of(v: &Value) -> Option<Target> {
    if v.is_number() {
        return v.as_f64().map(Target::Min);
    }
    let obj = v.as_object()?;
    if obj.len() == 1 {
        if let Some(n) = obj.get("max").filter(|n| n.is_number()) {
            return n.as_f64().map(Target::Max);
        }
    }
    None
}

impl Questions {
    /// The built-in defaults from the embedded questions.json.
    pub fn defaults() -> Questions {
        let root: Value = serde_json::from_str(DEFAULTS_JSON).expect("questions.json is valid JSON");
        let scores = root["scores"]
            .as_object()
            .expect("questions.json: scores")
            .iter()
            .map(|(k, v)| {
                let s = Score {
                    label: str_of(&v["label"], k),
                    instructions: str_of(&v["instructions"], k),
                    criteria: str_list(&v["criteria"], k),
                };
                (k.clone(), s)
            })
            .collect();
        let checks = root["checks"]
            .as_object()
            .expect("questions.json: checks")
            .iter()
            .map(|(k, v)| {
                let c = Check { label: str_of(&v["label"], k), instructions: str_of(&v["instructions"], k) };
                (k.clone(), c)
            })
            .collect();
        let targets = root["targets"]
            .as_object()
            .expect("questions.json: targets")
            .iter()
            .map(|(k, v)| (k.clone(), target_of(v).unwrap_or_else(|| panic!("questions.json: target {k}"))))
            .collect();
        let sq = &root["section_questions"];
        let iq = &root["image_questions"];
        Questions {
            scores,
            checks,
            targets,
            section_levels: str_list(&root["section_levels"], "section_levels"),
            section_questions: SectionQuestions {
                keep: str_of(&sq["keep"], "keep"),
                wall: str_of(&sq["wall"], "wall"),
                clarity: str_of(&sq["clarity"], "clarity"),
                headline: str_of(&sq["headline"], "headline"),
            },
            image_questions: ImageQuestions { fits: str_of(&iq["fits"], "fits"), alt: str_of(&iq["alt"], "alt") },
        }
    }

    /// Return a copy with the config merged over it. A null target drops a built-in one.
    pub fn with_config(&self, cfg: &Value) -> Result<Questions, ReviewError> {
        let mut q = self.clone();
        let obj = match cfg.as_object() {
            Some(o) => o,
            None => return err("config: top level must be a JSON object"),
        };
        for (k, v) in section(obj.get("scores"), "scores")? {
            q.upsert_score(k, v)?;
        }
        for (k, v) in section(obj.get("checks"), "checks")? {
            q.upsert_check(k, v)?;
        }
        for (k, v) in section(obj.get("targets"), "targets")? {
            if v.is_null() {
                q.targets.retain(|(key, _)| key != k);
            } else {
                match target_of(v) {
                    Some(t) => upsert(&mut q.targets, k, t),
                    None => return err(format!("config: target \"{k}\" must be a number or {{\"max\": number}}")),
                }
            }
        }
        for (k, _) in &q.targets {
            let image_target = crate::grade::IMAGE_TARGETS.iter().any(|(key, _)| key == k);
            if !image_target && get(&q.scores, k).is_none() && get(&q.checks, k).is_none() {
                return err(format!("config: target \"{k}\" matches no score or check"));
            }
        }
        Ok(q)
    }

    fn upsert_score(&mut self, k: &str, v: &Value) -> Result<(), ReviewError> {
        let parts: Vec<&Value> = match v {
            Value::Object(o) => ["label", "instructions", "criteria"].iter().map(|f| o.get(*f).unwrap_or(&Value::Null)).collect(),
            Value::Array(a) => a.iter().collect(),
            _ => Vec::new(),
        };
        let bad = || err(format!("config: score \"{k}\" needs label, instructions and at least two criteria"));
        if parts.len() != 3 {
            return bad();
        }
        let (Some(label), Some(ins), Some(crit)) = (parts[0].as_str(), parts[1].as_str(), parts[2].as_array()) else {
            return bad();
        };
        let criteria: Vec<String> = crit.iter().filter_map(|c| c.as_str().map(String::from)).collect();
        if criteria.len() != crit.len() || criteria.len() < 2 {
            return bad();
        }
        upsert(&mut self.scores, k, Score { label: label.into(), instructions: ins.into(), criteria });
        Ok(())
    }

    fn upsert_check(&mut self, k: &str, v: &Value) -> Result<(), ReviewError> {
        let parts: Vec<&Value> = match v {
            Value::Object(o) => ["label", "instructions"].iter().map(|f| o.get(*f).unwrap_or(&Value::Null)).collect(),
            Value::Array(a) => a.iter().collect(),
            _ => Vec::new(),
        };
        if parts.len() == 2 {
            if let (Some(label), Some(ins)) = (parts[0].as_str(), parts[1].as_str()) {
                upsert(&mut self.checks, k, Check { label: label.into(), instructions: ins.into() });
                return Ok(());
            }
        }
        err(format!("config: check \"{k}\" needs label and instructions"))
    }
}

/// The entries of one config section; a missing or null section is empty.
fn section<'a>(v: Option<&'a Value>, name: &str) -> Result<Vec<(&'a String, &'a Value)>, ReviewError> {
    match v {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Object(o)) => Ok(o.iter().collect()),
        Some(_) => err(format!("config: \"{name}\" must be a JSON object")),
    }
}

pub fn load_config(path: &str) -> Result<Value, ReviewError> {
    let text = std::fs::read_to_string(path).map_err(|e| ReviewError(format!("config {path}: {e}")))?;
    serde_json::from_str(&text).map_err(|e| ReviewError(format!("config {path}: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_load_in_order() {
        let q = Questions::defaults();
        let keys: Vec<&str> = q.scores.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["headline", "opening", "clarity", "finish"]);
        assert_eq!(q.checks.len(), 4);
        assert_eq!(q.section_levels.len(), 5);
        assert_eq!(get(&q.targets, "wall"), Some(&Target::Max(30.0)));
        assert_eq!(get(&q.targets, "headline"), Some(&Target::Min(7.0)));
    }

    #[test]
    fn config_merge() {
        let base = Questions::defaults();
        let cfg = json!({
            "targets": {"headline": 8, "wall": {"max": 20}, "ai": null, "jargon": {"max": 30}},
            "checks": {"jargon": ["Jargon", "Does `article` use jargon?"]},
            "scores": {"tone": {"label": "Tone", "instructions": "Is the tone friendly?", "criteria": ["no", "mid", "yes"]}}
        });
        let q = base.with_config(&cfg).unwrap();
        assert_eq!(get(&q.targets, "headline"), Some(&Target::Min(8.0)));
        assert_eq!(get(&q.targets, "wall"), Some(&Target::Max(20.0)));
        assert_eq!(get(&q.targets, "ai"), None);
        assert_eq!(get(&q.targets, "opening"), Some(&Target::Min(7.0)));
        assert!(get(&q.checks, "jargon").is_some());
        assert!(get(&q.scores, "tone").is_some());
        // the base is untouched
        assert!(get(&base.checks, "jargon").is_none());
        assert!(get(&base.targets, "ai").is_some());
    }

    #[test]
    fn config_overrides_keep_position() {
        let cfg = json!({"scores": {"opening": ["Op", "Is it good?", ["a", "b"]]}});
        let q = Questions::defaults().with_config(&cfg).unwrap();
        assert_eq!(q.scores[1].0, "opening");
        assert_eq!(q.scores[1].1.label, "Op");
    }

    #[test]
    fn image_targets_are_allowed_in_config() {
        let q = Questions::defaults().with_config(&serde_json::json!({"targets": {"imagefit": 60, "imagealt": {"max": 90}}})).unwrap();
        assert_eq!(get(&q.targets, "imagefit"), Some(&Target::Min(60.0)));
        assert_eq!(get(&q.targets, "imagealt"), Some(&Target::Max(90.0)));
        assert!(get(&Questions::defaults().targets, "imagefit").is_none(), "off by default");
    }

    #[test]
    fn config_errors() {
        let base = Questions::defaults();
        assert!(base.with_config(&json!({"targets": {"headline": "high"}})).is_err());
        assert!(base.with_config(&json!({"targets": {"nothing": 5}})).is_err());
        assert!(base.with_config(&json!({"targets": {"wall": {"max": 1, "min": 2}}})).is_err());
        assert!(base.with_config(&json!({"scores": {"x": ["a", "b", ["only one"]]}})).is_err());
        assert!(base.with_config(&json!({"checks": {"x": ["only label"]}})).is_err());
        assert!(base.with_config(&json!([1, 2])).is_err());
    }

    #[test]
    fn example_config_loads() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/config.json");
        let q = Questions::defaults().with_config(&load_config(path).unwrap()).unwrap();
        assert!(get(&q.checks, "jargon").is_some());
        assert_eq!(get(&q.targets, "ai"), Some(&Target::Max(40.0)));
    }

    #[test]
    fn target_text_format() {
        assert_eq!(Target::Min(7.0).text(), ">= 7");
        assert_eq!(Target::Max(30.0).text(), "<= 30");
        assert_eq!(Target::Min(7.5).text(), ">= 7.5");
    }
}
