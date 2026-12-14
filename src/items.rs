//! Items: the sections, other headlines and images that each get the same set of questions.
//! This module owns the item questions from questions.json, the question keys sent to Jev,
//! reading the answers, and the Metrics of each item. Nothing else knows the key format.

use crate::questions::{get, Ordered, Questions, ReviewError};
use crate::review::{answer, stat, to_ten, Kind, Metric};
use serde_json::{Map, Value};

/// Where a score question gets its levels.
#[derive(Clone, Debug, PartialEq)]
pub enum Criteria {
    List(Vec<String>),
    /// The levels of this article-level score, as the config sets them.
    From(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ItemQuestion {
    /// The long label, used in misses: "Image fits its section".
    pub label: String,
    /// The short label, used in the table: "fits".
    pub column: String,
    pub kind: Kind,
    /// ID is the item id. WHERE is the part of the article that the item is in.
    pub instructions: String,
    /// Only for a score.
    pub criteria: Option<Criteria>,
    /// The name in --json, when it is not the question key.
    pub json: Option<String>,
    /// Ask only when this item field is not empty.
    pub only_if: Option<String>,
}

/// One kind of item and its questions.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemKind {
    /// Table title, such as "Sections". No title: the rows follow the table before.
    pub title: Option<String>,
    pub legend: String,
    /// The name of the item's name in --json: "heading", "text" or "src".
    pub name: String,
    /// Leave the list out of --json when there are no items of this kind.
    pub hide_when_empty: bool,
    /// Show the table for each file in --compare.
    pub compare: bool,
    pub questions: Ordered<ItemQuestion>,
}

/// One section, other headline or image. `metrics` is empty until the runs are aggregated.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub kind: String,
    pub id: String,
    /// The heading, headline text or image src.
    pub name: String,
    /// More fields shown in --json, such as the image's alt text.
    pub extra: Ordered<String>,
    /// The part of the article the item is in, for WHERE.
    pub place: Option<String>,
    pub metrics: Ordered<Metric>,
}

impl Item {
    pub fn new(kind: &str, id: &str, name: &str) -> Item {
        Item { kind: kind.into(), id: id.into(), name: name.into(), extra: Vec::new(), place: None, metrics: Vec::new() }
    }

    pub fn with(mut self, field: &str, value: &str) -> Item {
        self.extra.push((field.into(), value.into()));
        self
    }

    pub fn at(mut self, place: &str) -> Item {
        self.place = Some(place.into());
        self
    }
}

/// The item kinds in questions.json, in file order.
pub fn parse_kinds(v: &Value) -> Ordered<ItemKind> {
    let text = |v: &Value, field: &str| v.get(field).and_then(Value::as_str).map(String::from);
    let kinds = v.as_object().expect("questions.json: items");
    kinds
        .iter()
        .map(|(name, k)| {
            let questions = k["questions"]
                .as_object()
                .unwrap_or_else(|| panic!("questions.json: items.{name}.questions"))
                .iter()
                .map(|(key, qv)| {
                    let need = |field: &str| text(qv, field).unwrap_or_else(|| panic!("questions.json: items.{name}.{key}.{field}"));
                    let kind = match need("type").as_str() {
                        "score" => Kind::Score,
                        "check" => Kind::Check,
                        other => panic!("questions.json: items.{name}.{key}.type \"{other}\""),
                    };
                    let criteria = match (qv.get("criteria").and_then(Value::as_array), text(qv, "criteria_from")) {
                        (Some(list), _) => Some(Criteria::List(list.iter().filter_map(Value::as_str).map(String::from).collect())),
                        (None, Some(from)) => Some(Criteria::From(from)),
                        (None, None) if kind == Kind::Score => panic!("questions.json: items.{name}.{key} needs criteria"),
                        (None, None) => None,
                    };
                    let question = ItemQuestion {
                        label: need("label"),
                        column: need("column"),
                        kind,
                        instructions: need("instructions"),
                        criteria,
                        json: text(qv, "json"),
                        only_if: text(qv, "only_if"),
                    };
                    (key.clone(), question)
                })
                .collect();
            let kind = ItemKind {
                title: text(k, "title"),
                legend: text(k, "legend").unwrap_or_default(),
                name: text(k, "name").unwrap_or_else(|| panic!("questions.json: items.{name}.name")),
                hide_when_empty: k["hide_when_empty"].as_bool().unwrap_or(false),
                compare: k["compare"].as_bool().unwrap_or(false),
                questions,
            };
            (name.clone(), kind)
        })
        .collect()
}

/// The key Jev answers under: "section_keep_s1".
fn key(item: &Item, question: &str) -> String {
    format!("{}_{question}_{}", item.kind, item.id)
}

/// The questions this item gets: all of its kind's, less those whose `only_if` field is empty.
fn questions_for<'a>(item: &Item, q: &'a Questions) -> Vec<(&'a str, &'a ItemQuestion)> {
    let Some(kind) = get(&q.items, &item.kind) else { return Vec::new() };
    let wanted = |iq: &ItemQuestion| iq.only_if.as_ref().is_none_or(|f| get(&item.extra, f).is_some_and(|v| !v.is_empty()));
    kind.questions.iter().filter(|(_, iq)| wanted(iq)).map(|(k, iq)| (k.as_str(), iq)).collect()
}

fn levels(criteria: &Criteria, q: &Questions) -> Vec<String> {
    match criteria {
        Criteria::List(list) => list.clone(),
        Criteria::From(score) => get(&q.scores, score)
            .map(|s| s.criteria.clone())
            .or_else(|| get(&Questions::defaults().scores, score).map(|s| s.criteria.clone()))
            .unwrap_or_default(),
    }
}

/// The question to ask Jev for every item, keyed as Jev will answer it.
pub fn ask(items: &[Item], q: &Questions) -> Map<String, Value> {
    let mut asked = Map::new();
    for item in items {
        for (k, iq) in questions_for(item, q) {
            let instructions = iq.instructions.replace("ID", &item.id).replace("WHERE", item.place.as_deref().unwrap_or("`article`"));
            let question = match (&iq.kind, &iq.criteria) {
                (Kind::Score, Some(c)) => serde_json::json!({"type": "score", "instructions": instructions, "criteria": levels(c, q)}),
                _ => serde_json::json!({"type": "noul", "instructions": instructions}),
            };
            asked.insert(key(item, k), question);
        }
    }
    asked
}

/// One run's answers: for each item, (question key, value). Scores out of 10, checks as whole percents.
pub fn read(answers: &Value, items: &[Item], q: &Questions) -> Result<Vec<Ordered<f64>>, ReviewError> {
    let answers = &answers["answers"];
    items
        .iter()
        .map(|item| {
            questions_for(item, q)
                .into_iter()
                .map(|(k, iq)| {
                    let value = match (&iq.kind, &iq.criteria) {
                        (Kind::Score, Some(c)) => to_ten(answer(answers, &key(item, k), "score")?, levels(c, q).len()),
                        _ => (answer(answers, &key(item, k), "noul")? * 100.0).round_ties_even(),
                    };
                    Ok((k.to_string(), value))
                })
                .collect()
        })
        .collect()
}

/// The items with their Metrics over all runs.
pub fn aggregate(items: &[Item], runs: &[Vec<Ordered<f64>>], q: &Questions) -> Vec<Item> {
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let mut done = item.clone();
            done.metrics = questions_for(item, q)
                .into_iter()
                .map(|(k, iq)| {
                    let values: Vec<f64> = runs.iter().filter_map(|r| get(&r[i], k).copied()).collect();
                    let metric = Metric { label: iq.label.clone(), kind: iq.kind, level: None, stat: stat(&values, iq.kind == Kind::Check) };
                    (k.to_string(), metric)
                })
                .collect();
            done
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn items() -> Vec<Item> {
        vec![
            Item::new("section", "s1", "Setup"),
            Item::new("headline", "h1", "Alt"),
            Item::new("image", "i1", "chart.png").with("alt", "A chart").at("`article.sections.s1`"),
            Item::new("image", "i2", "top.png").with("alt", "").at("`article.intro`"),
        ]
    }

    /// Answers for every question asked: score `raw`, check `noul`.
    fn answers(asked: &Map<String, Value>, raw: f64, noul: f64) -> Value {
        let a: Map<String, Value> = asked
            .iter()
            .map(|(k, v)| (k.clone(), if v["type"] == "score" { json!({"score": raw}) } else { json!({"noul": noul}) }))
            .collect();
        json!({"answers": a})
    }

    #[test]
    fn kinds_come_from_questions_json() {
        let q = Questions::defaults();
        let names: Vec<&str> = q.items.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(names, ["section", "headline", "image"]);
        let section = get(&q.items, "section").unwrap();
        let keys: Vec<&str> = section.questions.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["keep", "clarity", "wall"]);
        assert_eq!(get(&section.questions, "wall").unwrap().kind, Kind::Check);
        let image = get(&q.items, "image").unwrap();
        assert!(image.hide_when_empty && image.compare);
        assert_eq!(get(&image.questions, "alt").unwrap().json.as_deref(), Some("altMatches"));
        assert_eq!(get(&q.items, "headline").unwrap().title, None);
    }

    #[test]
    fn asks_each_question_once_per_item() {
        let q = Questions::defaults();
        let asked = ask(&items(), &q);
        let keys: Vec<&str> = asked.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            ["section_keep_s1", "section_clarity_s1", "section_wall_s1", "headline_score_h1", "image_fits_i1", "image_alt_i1", "image_fits_i2"],
            "no alt text, no alt question"
        );
        assert_eq!(
            asked["section_wall_s1"],
            json!({"type": "noul", "instructions": "Is `article.sections.s1` a long run of plain paragraphs with no list, image, table or code block to break it up?"})
        );
        assert_eq!(asked["section_keep_s1"]["criteria"].as_array().unwrap().len(), 5);
        assert_eq!(asked["section_clarity_s1"]["criteria"], json!(get(&q.scores, "clarity").unwrap().criteria));
        assert_eq!(asked["headline_score_h1"]["criteria"], json!(get(&q.scores, "headline").unwrap().criteria));
        assert!(asked["image_fits_i2"]["instructions"].as_str().unwrap().contains("`article.images.i2.src` is shown in `article.intro`"));
    }

    #[test]
    fn read_and_aggregate_give_each_item_its_metrics() {
        let q = Questions::defaults();
        let its = items();
        let asked = ask(&its, &q);
        let runs: Vec<_> = [(2.0, 0.2), (4.0, 0.6)].iter().map(|(s, n)| read(&answers(&asked, *s, *n), &its, &q).unwrap()).collect();
        assert_eq!(runs[0][0], vec![("keep".to_string(), 5.0), ("clarity".to_string(), 5.0), ("wall".to_string(), 20.0)]);
        let done = aggregate(&its, &runs, &q);
        let keep = &get(&done[0].metrics, "keep").unwrap();
        assert_eq!((keep.stat.min, keep.stat.mean, keep.stat.max), (5.0, 7.5, 10.0));
        assert_eq!(keep.label, "Section keeps the reader");
        let wall = &get(&done[0].metrics, "wall").unwrap();
        assert_eq!((wall.kind, wall.stat.mean), (Kind::Check, 40.0));
        assert_eq!(get(&done[1].metrics, "score").unwrap().stat.mean, 7.5);
        assert!(get(&done[2].metrics, "alt").is_some());
        assert!(get(&done[3].metrics, "alt").is_none(), "no alt text, no alt metric");
        assert_eq!(done[2].extra, vec![("alt".to_string(), "A chart".to_string())]);
    }

    #[test]
    fn a_missing_answer_names_its_key() {
        let q = Questions::defaults();
        let its = vec![Item::new("section", "s1", "Setup")];
        let e = read(&json!({"answers": {}}), &its, &q).unwrap_err();
        assert!(e.0.contains("\"section_keep_s1\""), "{}", e.0);
    }

    #[test]
    fn criteria_follow_the_config() {
        let cfg = json!({"scores": {"clarity": {"label": "C", "instructions": "x", "criteria": ["bad", "ok", "good"]}}});
        let q = Questions::defaults().with_config(&cfg).unwrap();
        let its = vec![Item::new("section", "s1", "Setup")];
        let asked = ask(&its, &q);
        assert_eq!(asked["section_clarity_s1"]["criteria"], json!(["bad", "ok", "good"]));
        let run = read(&answers(&asked, 1.0, 0.0), &its, &q).unwrap();
        assert_eq!(get(&run[0], "clarity"), Some(&5.0), "1 of levels 0-2 is 5/10");
    }
}
