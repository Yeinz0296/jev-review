//! Grade: how one article's metrics and images compare with their targets.
//! The report and the exit code read a Grade. Nothing else compares a stat with a target.

use crate::questions::{get, Ordered, Target};
use crate::review::{Aggregate, Kind, Metric, Stat};

/// Targets that apply to each image, with the label each one shows.
pub const IMAGE_TARGETS: [(&str, &str); 2] = [("imagefit", "Image fits its section"), ("imagealt", "Alt text matches the image")];

/// (met, borderline). Borderline: the runs disagree and the target is inside their min-max range.
pub fn grade(s: &Stat, target: Target) -> (bool, bool) {
    let met = match target {
        Target::Max(n) => s.mean <= n,
        Target::Min(n) => s.mean >= n,
    };
    let lim = target.limit();
    (met, s.min < s.max && s.min <= lim && lim <= s.max)
}

/// One target, graded for the whole article or for one image.
pub struct TargetGrade {
    pub key: String,
    /// The image src, for an image target.
    pub image: Option<String>,
    /// "Headline", or "Image fits its section, bad.png".
    pub label: String,
    /// The mean as printed: a score keeps its decimal (7.0), a check is a whole number.
    pub mean: String,
    pub target: Target,
    pub met: bool,
    pub borderline: bool,
}

impl TargetGrade {
    /// The name in `--json`: "wall", or "imagefit:bad.png" for an image.
    pub fn name(&self) -> String {
        match &self.image {
            Some(src) => format!("{}:{src}", self.key),
            None => self.key.clone(),
        }
    }

    fn new(key: &str, image: Option<&str>, label: String, mean: String, stat: &Stat, target: Target) -> TargetGrade {
        let (met, borderline) = grade(stat, target);
        TargetGrade { key: key.to_string(), image: image.map(str::to_string), label, mean, target, met, borderline }
    }
}

pub struct Grade {
    pub targets: Vec<TargetGrade>,
}

impl Grade {
    /// Grade the article's metrics in target order, then each image.
    pub fn of(results: &Aggregate, targets: &Ordered<Target>) -> Grade {
        let mut graded: Vec<TargetGrade> = targets
            .iter()
            .filter_map(|(k, t)| {
                let m = get(&results.metrics, k)?;
                Some(TargetGrade::new(k, None, m.label.clone(), mean_text(m), &m.stat, *t))
            })
            .collect();
        for img in &results.images {
            for (key, label) in IMAGE_TARGETS {
                let stat = if key == "imagefit" { Some(&img.fits) } else { img.alt_matches.as_ref() };
                if let (Some(st), Some(t)) = (stat, get(targets, key)) {
                    let label = format!("{label}, {}", img.src);
                    graded.push(TargetGrade::new(key, Some(&img.src), label, format!("{:.0}", st.mean), st, *t));
                }
            }
        }
        Grade { targets: graded }
    }

    pub fn passed(&self) -> bool {
        self.targets.iter().all(|t| t.met)
    }

    /// The grade of article-level target `key`, if it has one.
    pub fn metric(&self, key: &str) -> Option<&TargetGrade> {
        self.targets.iter().find(|t| t.key == key && t.image.is_none())
    }

    /// The grade of image target `key` for image `src`, if it has one.
    pub fn image(&self, key: &str, src: &str) -> Option<&TargetGrade> {
        self.targets.iter().find(|t| t.key == key && t.image.as_deref() == Some(src))
    }

    /// Misses such as "Opening: 6.4 (target >= 7)", with " (borderline)" when it could go either way.
    pub fn misses(&self) -> Vec<String> {
        self.targets
            .iter()
            .filter(|t| !t.met)
            .map(|t| format!("{}: {} (target {}){}", t.label, t.mean, t.target.text(), if t.borderline { " (borderline)" } else { "" }))
            .collect()
    }

    pub fn borderline_labels(&self) -> Vec<String> {
        self.targets.iter().filter(|t| t.borderline).map(|t| t.label.clone()).collect()
    }

    pub fn borderline_names(&self) -> Vec<String> {
        self.targets.iter().filter(|t| t.borderline).map(TargetGrade::name).collect()
    }
}

/// The exit code for the graded articles: 0 when one or more articles passed or have no grade, else 1.
pub fn exit_code(grades: &[Option<Grade>]) -> i32 {
    let passed = |g: &Option<Grade>| g.as_ref().is_none_or(Grade::passed);
    if grades.iter().any(passed) {
        0
    } else {
        1
    }
}

/// The mean as printed: a score keeps its decimal (7.0), a check is a whole number.
fn mean_text(m: &Metric) -> String {
    match m.kind {
        Kind::Score => format!("{:?}", m.stat.mean),
        Kind::Check => format!("{}", m.stat.mean as i64),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::ImageStat;

    fn stat(mean: f64, lo: f64, hi: f64) -> Stat {
        Stat { mean, min: lo, max: hi }
    }

    fn results(metrics: &[(&str, &str, Kind, Stat)], images: Vec<ImageStat>) -> Aggregate {
        Aggregate {
            model: None,
            runs: 1,
            input_tokens: vec![],
            metrics: metrics.iter().map(|(k, l, kind, s)| (k.to_string(), Metric { label: l.to_string(), kind: *kind, level: None, stat: *s })).collect(),
            sections: vec![],
            headlines: vec![],
            images,
        }
    }

    fn image(src: &str, fits: Stat, alt: Option<Stat>) -> ImageStat {
        ImageStat { src: src.into(), alt: String::new(), fits, alt_matches: alt }
    }

    fn flat(x: f64) -> Stat {
        stat(x, x, x)
    }

    #[test]
    fn at_least_and_max_misses() {
        let r = results(&[("a", "A", Kind::Score, flat(6.9)), ("b", "B", Kind::Check, flat(25.0)), ("c", "C", Kind::Check, flat(45.0))], vec![]);
        let t = vec![("a".into(), Target::Min(7.0)), ("b".into(), Target::Max(30.0)), ("c".into(), Target::Max(30.0))];
        let g = Grade::of(&r, &t);
        assert_eq!(g.misses(), ["A: 6.9 (target >= 7)", "C: 45 (target <= 30)"]);
        assert!(!g.passed());
        assert!(g.metric("b").unwrap().met);
        assert!(g.metric("z").is_none());
    }

    #[test]
    fn exact_boundary_passes() {
        assert_eq!(grade(&flat(7.0), Target::Min(7.0)), (true, false));
        assert_eq!(grade(&flat(30.0), Target::Max(30.0)), (true, false));
    }

    #[test]
    fn borderline() {
        assert_eq!(grade(&stat(6.7, 6.5, 7.2), Target::Min(7.0)), (false, true));
        assert_eq!(grade(&stat(7.4, 7.2, 7.6), Target::Min(7.0)), (true, false));
        assert_eq!(grade(&stat(28.0, 20.0, 35.0), Target::Max(30.0)), (true, true));
    }

    #[test]
    fn borderline_miss_text() {
        let r = results(&[("a", "A", Kind::Score, stat(6.7, 6.5, 7.2))], vec![]);
        let g = Grade::of(&r, &vec![("a".into(), Target::Min(7.0))]);
        assert_eq!(g.misses(), ["A: 6.7 (target >= 7) (borderline)"]);
        assert_eq!(g.borderline_labels(), ["A"]);
        assert_eq!(g.borderline_names(), ["a"]);
    }

    #[test]
    fn image_targets_grade_each_image() {
        let images = vec![
            image("good.png", flat(90.0), Some(flat(95.0))),
            image("bad.png", flat(30.0), Some(flat(40.0))),
            image("noalt.png", flat(80.0), None),
        ];
        let r = results(&[], images);
        let t: Ordered<Target> = vec![("imagefit".into(), Target::Min(60.0)), ("imagealt".into(), Target::Min(50.0))];
        let g = Grade::of(&r, &t);
        assert_eq!(
            g.misses(),
            ["Image fits its section, bad.png: 30 (target >= 60)", "Alt text matches the image, bad.png: 40 (target >= 50)"]
        );
        assert!(g.image("imagefit", "good.png").unwrap().met);
        assert!(g.image("imagealt", "noalt.png").is_none(), "no alt text, no alt grade");
        assert!(g.metric("imagefit").is_none(), "image targets are not article-level");
        assert!(Grade::of(&r, &vec![]).passed(), "no image targets, nothing to miss");
    }

    #[test]
    fn image_borderline_is_listed() {
        let r = results(&[], vec![image("bad.png", stat(48.0, 40.0, 60.0), None)]);
        let g = Grade::of(&r, &vec![("imagefit".into(), Target::Min(50.0))]);
        assert_eq!(g.borderline_labels(), ["Image fits its section, bad.png"]);
        assert_eq!(g.borderline_names(), ["imagefit:bad.png"]);
        assert_eq!(g.misses(), ["Image fits its section, bad.png: 48 (target >= 50) (borderline)"]);
    }

    #[test]
    fn exit_code_rules() {
        let pass = || Some(Grade::of(&results(&[("a", "A", Kind::Score, flat(8.0))], vec![]), &vec![("a".into(), Target::Min(7.0))]));
        let fail = || Some(Grade::of(&results(&[("a", "A", Kind::Score, flat(5.0))], vec![]), &vec![("a".into(), Target::Min(7.0))]));
        assert_eq!(exit_code(&[None]), 0, "no targets");
        assert_eq!(exit_code(&[pass()]), 0);
        assert_eq!(exit_code(&[fail()]), 1);
        assert_eq!(exit_code(&[fail(), pass()]), 0, "--compare: one file passed");
        assert_eq!(exit_code(&[fail(), fail()]), 1, "--compare: no file passed");
    }
}
