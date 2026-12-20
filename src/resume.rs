//! Reading Markdown and PDF resumes, optional PDF page rendering, and building Jev resume reviews.

use crate::article::{fence_line, parse_frontmatter, Section};
use crate::http::{post_jev, Http};
use crate::images::{base64, normalize, Prepared};
use crate::items::{self, Item};
use crate::questions::{err, Questions, ReviewError, MAX_SECTIONS, MODEL};
use crate::review::{aggregate, parse_run, Built, Reviewed};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

pub const MAX_LAYOUT_PAGES: usize = 3;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Resume {
    pub header: String,
    pub sections: Vec<Section>,
    pub body: String,
    pub is_pdf: bool,
}

fn is_pdf_bytes(path: &str, bytes: &[u8]) -> bool {
    path.to_ascii_lowercase().ends_with(".pdf") || bytes.starts_with(b"%PDF-")
}

fn extract_pdf_text(path: &str, bytes: &[u8]) -> Result<String, ReviewError> {
    let extracted = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(bytes))
        .map_err(|_| ReviewError(format!("{path}: could not read PDF (malformed or unsupported PDF)")))?
        .map_err(|e| ReviewError(format!("{path}: could not extract PDF text: {e}")))?;
    let text = extracted.replace("\r\n", "\n").replace('\r', "\n");
    if text.trim().is_empty() {
        return err(format!(
            "{path}: no selectable text found in PDF; pass a Markdown resume or a text-based PDF"
        ));
    }
    Ok(text)
}

fn md_h2(line: &str) -> Option<String> {
    let rest = line.strip_prefix("##")?;
    if rest.starts_with('#') || !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let text = rest.trim().trim_end_matches('#').trim_end();
    (!text.is_empty()).then(|| text.to_string())
}

fn pdf_section_heading(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.ends_with(':') || trimmed.len() > 48 {
        return None;
    }
    let collapsed: String = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    let upper = collapsed.to_ascii_uppercase();
    const KNOWN: &[&str] = &[
        "PROFILE",
        "SUMMARY",
        "ABOUT",
        "OBJECTIVE",
        "PROFESSIONAL SUMMARY",
        "EXECUTIVE SUMMARY",
        "WORK EXPERIENCE",
        "EXPERIENCE",
        "PROFESSIONAL EXPERIENCE",
        "EMPLOYMENT",
        "EMPLOYMENT HISTORY",
        "FREELANCE",
        "FREELANCE AND CONSULTING",
        "FREELANCE & CONSULTING",
        "CONSULTING",
        "PROJECTS",
        "KEY PROJECTS",
        "SELECTED PROJECTS",
        "FEATURED PROJECTS",
        "AI & AUTOMATION",
        "AI AND AUTOMATION",
        "SKILLS",
        "TECHNICAL SKILLS",
        "CORE SKILLS",
        "CORE COMPETENCIES",
        "EDUCATION",
        "CERTIFICATIONS",
        "CERTIFICATES",
        "LICENSES & CERTIFICATIONS",
        "PUBLICATIONS",
        "AWARDS",
        "VOLUNTEER",
        "VOLUNTEER EXPERIENCE",
        "LANGUAGES",
        "REFERENCES",
    ];
    if KNOWN.contains(&upper.as_str()) {
        return Some(collapsed);
    }
    None
}

fn strip_yaml_frontmatter(text: &str) -> String {
    let clean = text.trim_start_matches('\u{feff}');
    let lines: Vec<&str> = clean.lines().collect();
    if lines.is_empty() || lines[0].trim() != "---" {
        return clean.to_string();
    }
    let Some(end) = (1..lines.len()).find(|&i| lines[i].trim() == "---") else {
        return clean.to_string();
    };
    let block = &lines[1..end];
    let looks_like_yaml = block.iter().all(|line| {
        let t = line.trim();
        t.is_empty()
            || t.starts_with('#')
            || t.starts_with("- ")
            || t.split_once(':').is_some_and(|(k, _)| {
                !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            })
    });
    if !looks_like_yaml {
        return clean.to_string();
    }
    let (meta, body) = parse_frontmatter(clean);
    if meta.is_empty() { clean.to_string() } else { body }
}

/// Split a Markdown or plain-text PDF resume into header + sections (up to MAX_SECTIONS).
pub fn parse_resume_text(text: &str, is_pdf: bool) -> Resume {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let body = if is_pdf {
        normalized.trim().to_string()
    } else {
        strip_yaml_frontmatter(&normalized).trim().to_string()
    };

    let mut header_lines: Vec<&str> = Vec::new();
    let mut sections: Vec<(String, Vec<&str>)> = Vec::new();
    let mut fenced = false;

    for line in body.split('\n') {
        if !is_pdf && fence_line(line) {
            fenced = !fenced;
        }
        let heading = if is_pdf {
            pdf_section_heading(line)
        } else if fenced {
            None
        } else {
            md_h2(line)
        };
        match heading {
            Some(h) if sections.len() < MAX_SECTIONS => sections.push((h, Vec::new())),
            _ => match sections.last_mut() {
                Some(cur) => cur.1.push(line),
                None => header_lines.push(line),
            },
        }
    }

    let secs = sections
        .into_iter()
        .map(|(heading, lines)| Section { heading, text: lines.join("\n").trim().to_string() })
        .collect();
    Resume {
        header: header_lines.join("\n").trim().to_string(),
        sections: secs,
        body,
        is_pdf,
    }
}

/// Read a Markdown or PDF resume from disk.
pub fn read_resume(path: &str) -> Result<Resume, ReviewError> {
    let bytes = std::fs::read(path).map_err(|e| ReviewError(format!("{path}: {e}")))?;
    if is_pdf_bytes(path, &bytes) {
        let text = extract_pdf_text(path, &bytes)?;
        return Ok(parse_resume_text(&text, true));
    }
    let text = String::from_utf8(bytes).map_err(|_| ReviewError(format!("{path}: not valid UTF-8")))?;
    if text.trim().is_empty() {
        return err(format!("{path}: resume file is empty"));
    }
    Ok(parse_resume_text(&text, false))
}

/// Read a job description file (UTF-8 Markdown/text or PDF).
pub fn read_jd(path: &str) -> Result<String, ReviewError> {
    let bytes = std::fs::read(path).map_err(|e| ReviewError(format!("--jd {path}: {e}")))?;
    let text = if is_pdf_bytes(path, &bytes) {
        extract_pdf_text(path, &bytes)?
    } else {
        String::from_utf8(bytes).map_err(|_| ReviewError(format!("--jd {path}: not valid UTF-8")))?
    };
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        return err(format!("--jd {path}: job description file is empty"));
    }
    Ok(trimmed)
}

fn page_number(path: &Path) -> Option<u32> {
    let name = path.file_name()?.to_str()?;
    let stem = name.strip_prefix("page-")?.strip_suffix(".png")?;
    stem.parse().ok()
}

pub fn collect_rendered_pages(dir: &Path, max_pages: usize) -> Result<(Vec<Prepared>, Vec<String>), ReviewError> {
    let mut entries: Vec<(u32, PathBuf)> = std::fs::read_dir(dir)
        .map_err(|e| ReviewError(format!("reading rendered pages: {e}")))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter_map(|p| page_number(&p).map(|n| (n, p)))
        .collect();
    entries.sort_by_key(|(n, _)| *n);
    if entries.is_empty() {
        return err("pdftoppm produced no page images");
    }
    let mut warnings = Vec::new();
    if entries.len() > max_pages {
        warnings.push(format!("skipped extra pages: only the first {max_pages} pages are sent"));
        entries.truncate(max_pages);
    }
    let mut pages = Vec::new();
    for (num, path) in entries {
        let label = format!("page {num}");
        let bytes = std::fs::read(&path).map_err(|e| ReviewError(format!("{label}: {e}")))?;
        match normalize(&bytes) {
            Ok((format, data, note)) => {
                if let Some(note) = note {
                    let verb = if note.starts_with("converted") { "converted" } else { "resized" };
                    warnings.push(format!("{verb} {label}: {}", note.trim_start_matches(verb).trim_start()));
                }
                pages.push(Prepared { src: label, alt: String::new(), format, data });
            }
            Err(why) => warnings.push(format!("skipped {label}: {why}")),
        }
    }
    if pages.is_empty() {
        return err("no rendered PDF pages fit Jev's image limits");
    }
    Ok((pages, warnings))
}

fn layout_temp_dir() -> Result<PathBuf, ReviewError> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("jev-review-layout-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| ReviewError(format!("creating temp dir: {e}")))?;
    Ok(dir)
}

/// Render up to `max_pages` pages of a PDF as PNGs using `cmd` (typically `pdftoppm`).
pub fn render_pdf_pages_with(cmd: &str, path: &str, max_pages: usize) -> Result<(Vec<Prepared>, Vec<String>), ReviewError> {
    let dir = layout_temp_dir()?;
    let prefix = dir.join("page");
    let probe_last = max_pages.saturating_add(1).to_string();
    let out = Command::new(cmd)
        .args(["-png", "-scale-to", "1568", "-f", "1", "-l", &probe_last, "--", path])
        .arg(&prefix)
        .output();
    let result = match out {
        Ok(o) if o.status.success() => collect_rendered_pages(&dir, max_pages),
        Ok(o) => {
            let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
            err(format!("{cmd} failed on {path}: {}", if stderr.is_empty() { "unknown error" } else { &stderr }))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => err(format!(
            "{cmd} not found; install poppler-utils (Linux) or poppler (macOS/Windows) to use --layout"
        )),
        Err(e) => err(format!("running {cmd}: {e}")),
    };
    let _ = std::fs::remove_dir_all(&dir);
    result
}

pub fn render_pdf_pages(path: &str, max_pages: usize) -> Result<(Vec<Prepared>, Vec<String>), ReviewError> {
    render_pdf_pages_with("pdftoppm", path, max_pages)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct JobTarget {
    pub role: Option<String>,
    pub jd: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ResumeOptions {
    pub runs: usize,
    pub job: Option<JobTarget>,
    pub layout: bool,
}

fn strings(v: &[String]) -> Value {
    Value::Array(v.iter().map(|s| Value::String(s.clone())).collect())
}

pub fn build_resume_questions(
    resume: &Resume,
    job: Option<&JobTarget>,
    q: &Questions,
    pages: &[Prepared],
) -> Built {
    let sids: Vec<String> = (1..=resume.sections.len()).map(|i| format!("s{i}")).collect();
    let mut section_state = Map::new();
    for (sid, s) in sids.iter().zip(&resume.sections) {
        section_state.insert(sid.clone(), json!({"heading": s.heading, "text": s.text}));
    }

    let taken = format!(
        "{}\n{}\n{}",
        resume.body,
        job.and_then(|j| j.role.as_deref()).unwrap_or(""),
        job.and_then(|j| j.jd.as_deref()).unwrap_or("")
    );

    let mut assets = Map::new();
    let mut page_state = Map::new();
    let mut page_items = Vec::new();
    for (idx, page) in pages.iter().enumerate() {
        let pid = format!("p{}", idx + 1);
        let mut reference = format!("jevpage-{:02}", idx + 1);
        while taken.contains(&reference) || assets.contains_key(&reference) {
            reference.push_str("-x");
        }
        page_state.insert(pid.clone(), json!({"page": page.src, "image": reference}));
        assets.insert(
            reference,
            json!({"type": "image", "format": page.format.wire_name(), "data_base64": base64(&page.data)}),
        );
        page_items.push(Item::new("page", &pid, &page.src).at(&format!("`resume.pages.{pid}.image`")));
    }

    let mut resume_obj = Map::new();
    resume_obj.insert("header".into(), json!(resume.header));
    resume_obj.insert("sections".into(), Value::Object(section_state));
    if !page_state.is_empty() {
        resume_obj.insert("pages".into(), Value::Object(page_state));
    }

    let mut state = Map::new();
    state.insert("resume".into(), Value::Object(resume_obj));
    if let Some(target) = job {
        let mut job_obj = Map::new();
        if let Some(role) = &target.role {
            job_obj.insert("role".into(), json!(role));
        }
        if let Some(jd) = &target.jd {
            job_obj.insert("description".into(), json!(jd));
        }
        if !job_obj.is_empty() {
            state.insert("job".into(), Value::Object(job_obj));
        }
    }

    let mut qs = Map::new();
    for (k, s) in &q.scores {
        qs.insert(k.clone(), json!({"type": "score", "instructions": s.instructions, "criteria": strings(&s.criteria)}));
    }
    for (k, c) in &q.checks {
        qs.insert(k.clone(), json!({"type": "noul", "instructions": c.instructions}));
    }

    let mut items: Vec<Item> = sids
        .iter()
        .zip(&resume.sections)
        .map(|(sid, s)| Item::new("section", sid, &s.heading))
        .collect();
    items.extend(page_items);
    qs.extend(items::ask(&items, q));

    Built { state: Value::Object(state), questions: qs, items, assets }
}

/// Score one resume using pre-rendered page images (if any).
pub fn review_resume_with_pages(
    http: &dyn Http,
    api_key: &str,
    resume: &Resume,
    opts: &ResumeOptions,
    q: &Questions,
    pages: &[Prepared],
    warnings: Vec<String>,
) -> Result<Reviewed, ReviewError> {
    let built = build_resume_questions(resume, opts.job.as_ref(), q, pages);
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

/// Score one resume (Markdown or PDF), optionally comparing with a job target and/or visual PDF layout.
#[cfg_attr(not(test), allow(dead_code))]
pub fn review_resume(
    http: &dyn Http,
    api_key: &str,
    resume: &Resume,
    path: &str,
    opts: &ResumeOptions,
    q: &Questions,
) -> Result<Reviewed, ReviewError> {
    let (pages, warnings) = if opts.layout {
        if !resume.is_pdf {
            return err(format!("{path}: --layout requires a PDF resume"));
        }
        render_pdf_pages(path, MAX_LAYOUT_PAGES)?
    } else {
        (Vec::new(), Vec::new())
    };
    review_resume_with_pages(http, api_key, resume, opts, q, &pages, warnings)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Build a minimal valid 1-page PDF containing optional text lines.
    pub fn minimal_pdf(lines: &[&str]) -> Vec<u8> {
        let mut stream = String::from("BT\n/F1 12 Tf\n72 720 Td\n16 TL\n");
        for (i, line) in lines.iter().enumerate() {
            let escaped = line.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)");
            if i == 0 {
                stream.push_str(&format!("({escaped}) Tj\n"));
            } else {
                stream.push_str(&format!("T* ({escaped}) Tj\n"));
            }
        }
        stream.push_str("ET\n");
        let objs = vec![
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
            "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_string(),
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n".to_string(),
            "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_string(),
            format!("5 0 obj\n<< /Length {} >>\nstream\n{}endstream\nendobj\n", stream.len(), stream),
        ];
        let mut out = Vec::from(b"%PDF-1.4\n".as_slice());
        let mut offsets = vec![0usize];
        for obj in &objs {
            offsets.push(out.len());
            out.extend_from_slice(obj.as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for off in &offsets[1..] {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
        out
    }

    #[test]
    fn parses_markdown_resume_header_and_sections() {
        let md = "# HAZRIEN BIN NAZMAN\nBackend Engineer\n\n## PROFILE\nBuilt Node.js APIs.\n\n## WORK EXPERIENCE\n### Lead Dev | T05\n- Built payment gateways.\n";
        let r = parse_resume_text(md, false);
        assert!(!r.is_pdf);
        assert!(r.header.contains("# HAZRIEN BIN NAZMAN"));
        assert_eq!(r.sections.len(), 2);
        assert_eq!(r.sections[0].heading, "PROFILE");
        assert_eq!(r.sections[1].heading, "WORK EXPERIENCE");
        assert!(r.sections[1].text.contains("### Lead Dev | T05"));
    }

    #[test]
    fn parses_plain_pdf_text_all_caps_sections() {
        let text = "HAZRIEN BIN NAZMAN\nBackend Engineer\n\nPROFILE\nBuilt Node.js APIs.\n\nWORK EXPERIENCE\nLead Dev at T05\n- Shipped 5 products\n\nSKILLS\nRust, Node.js\n\nEDUCATION\nB.Eng Electronics\n";
        let r = parse_resume_text(text, true);
        assert!(r.is_pdf);
        assert!(r.header.contains("HAZRIEN BIN NAZMAN"));
        let heads: Vec<&str> = r.sections.iter().map(|s| s.heading.as_str()).collect();
        assert_eq!(heads, ["PROFILE", "WORK EXPERIENCE", "SKILLS", "EDUCATION"]);
    }

    #[test]
    fn rejects_empty_or_scanned_pdf() {
        let d = crate::env::tests::temp_dir("resume-empty-pdf");
        let p = d.join("scan.pdf");
        std::fs::write(&p, minimal_pdf(&[])).unwrap();
        let err = read_resume(p.to_str().unwrap()).unwrap_err();
        assert!(err.0.contains("no selectable text"), "{}", err.0);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn extracts_text_from_minimal_pdf() {
        let d = crate::env::tests::temp_dir("resume-pdf");
        let p = d.join("cv.pdf");
        std::fs::write(&p, minimal_pdf(&["HAZRIEN", "PROFILE", "Built backend APIs"])).unwrap();
        let r = read_resume(p.to_str().unwrap()).unwrap();
        assert!(r.is_pdf);
        assert!(r.body.contains("HAZRIEN"), "{}", r.body);
        assert!(r.body.contains("Built backend APIs"), "{}", r.body);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn read_jd_reads_utf8_and_errors_on_empty() {
        let d = crate::env::tests::temp_dir("resume-jd");
        let ok = d.join("jd.txt");
        let empty = d.join("empty.txt");
        std::fs::write(&ok, "Backend Engineer\nNode.js and MongoDB").unwrap();
        std::fs::write(&empty, "   \n  ").unwrap();
        assert!(read_jd(ok.to_str().unwrap()).unwrap().contains("Node.js"));
        assert!(read_jd(empty.to_str().unwrap()).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn missing_pdftoppm_returns_clear_install_error() {
        let d = crate::env::tests::temp_dir("resume-no-pdftoppm");
        let p = d.join("cv.pdf");
        std::fs::write(&p, minimal_pdf(&["HAZRIEN"])).unwrap();
        let err = render_pdf_pages_with("jev-review-no-such-pdftoppm", p.to_str().unwrap(), MAX_LAYOUT_PAGES).unwrap_err();
        assert!(err.0.contains("pdftoppm"), "{}", err.0);
        assert!(err.0.to_ascii_lowercase().contains("poppler"), "{}", err.0);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn collects_and_normalizes_rendered_pages_in_numeric_order() {
        let d = crate::env::tests::temp_dir("resume-pages-collect");
        let png_big = {
            let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(1800, 1200, image::Rgb([255, 255, 255])));
            let mut out = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
            out
        };
        std::fs::write(d.join("page-2.png"), &png_big).unwrap();
        std::fs::write(d.join("page-1.png"), &png_big).unwrap();
        let (pages, warnings) = collect_rendered_pages(&d, MAX_LAYOUT_PAGES).unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].src, "page 1");
        assert_eq!(pages[1].src, "page 2");
        assert_eq!(crate::images::dimensions(&pages[0].data), Some((crate::images::Format::Png, 1568, 1045)));
        assert_eq!(warnings.len(), 2);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn render_pdf_pages_renders_minimal_pdf_when_pdftoppm_exists() {
        if std::process::Command::new("pdftoppm").arg("-v").output().is_err() {
            return;
        }
        let d = crate::env::tests::temp_dir("resume-pdftoppm-live");
        let p = d.join("cv.pdf");
        std::fs::write(&p, minimal_pdf(&["HAZRIEN", "PROFILE", "Built backend APIs"])).unwrap();
        let (pages, _) = render_pdf_pages(p.to_str().unwrap(), MAX_LAYOUT_PAGES).unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].src, "page 1");
        assert!(crate::images::check(&pages[0].data).is_ok());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn builds_standalone_resume_questions_and_sections() {
        let r = parse_resume_text("# HAZRIEN\n\n## PROFILE\nBuilt APIs.\n\n## SKILLS\nRust, Node.js", false);
        let q = crate::questions::Questions::resume_defaults(false);
        let b = build_resume_questions(&r, None, &q, &[]);
        assert_eq!(b.state["resume"]["header"], "# HAZRIEN");
        assert_eq!(b.state["resume"]["sections"]["s1"]["heading"], "PROFILE");
        assert!(b.state.get("job").is_none());
        assert!(b.questions.contains_key("scan"));
        assert!(b.questions.contains_key("section_impact_s1"));
        assert!(b.questions.contains_key("section_clarity_s1"));
        assert!(b.questions.contains_key("section_dense_s1"));
        assert!(!b.questions.contains_key("jd_fit"));
    }

    #[test]
    fn builds_jd_resume_questions_when_job_provided() {
        let r = parse_resume_text("# HAZRIEN\n\n## PROFILE\nBuilt APIs.", false);
        let q = crate::questions::Questions::resume_defaults(true);
        let job = JobTarget { role: Some("Backend Engineer".into()), jd: Some("Node.js and MongoDB".into()) };
        let b = build_resume_questions(&r, Some(&job), &q, &[]);
        assert_eq!(b.state["job"]["role"], "Backend Engineer");
        assert_eq!(b.state["job"]["description"], "Node.js and MongoDB");
        assert!(b.questions.contains_key("jd_fit"));
        assert!(b.questions.contains_key("ats"));
        assert!(b.questions.contains_key("missing_req"));
        assert!(b.questions.contains_key("summary_fit"));
    }

    #[test]
    fn builds_page_layout_assets_and_questions() {
        let r = parse_resume_text("HAZRIEN\nPROFILE\nBuilt APIs.", true);
        let q = crate::questions::Questions::resume_defaults(false);
        let pages = vec![
            Prepared { src: "page 1".into(), alt: String::new(), format: crate::images::Format::Png, data: crate::images::tests::png(800, 1100) },
            Prepared { src: "page 2".into(), alt: String::new(), format: crate::images::Format::Png, data: crate::images::tests::png(800, 1100) },
        ];
        let b = build_resume_questions(&r, None, &q, &pages);
        assert_eq!(b.assets.len(), 2);
        let all = serde_json::to_string(&serde_json::json!({"s": b.state, "q": b.questions})).unwrap();
        for reference in b.assets.keys() {
            assert_eq!(all.matches(reference.as_str()).count(), 1, "{reference}");
        }
        assert!(b.questions.contains_key("page_layout_p1"));
        assert!(b.questions.contains_key("page_crowded_p1"));
        assert!(b.questions.contains_key("page_layout_p2"));
    }

    #[test]
    fn review_resume_rejects_layout_on_markdown() {
        struct Unused;
        impl crate::http::Http for Unused {
            fn post(&self, _: &str, _: &str, _: &str, _: &[(&str, &str)]) -> Result<crate::http::HttpResponse, String> {
                unreachable!()
            }
        }
        let r = parse_resume_text("# HAZRIEN\n\n## PROFILE\nBuilt APIs.", false);
        let q = crate::questions::Questions::resume_defaults(false);
        let opts = ResumeOptions { runs: 1, job: None, layout: true };
        let err = review_resume(&Unused, "key", &r, "cv.md", &opts, &q).unwrap_err();
        assert!(err.0.contains("--layout requires a PDF"), "{}", err.0);
    }

    #[test]
    fn review_resume_makes_one_call_per_run_and_aggregates() {
        use std::cell::RefCell;
        struct Fake {
            headers: RefCell<Vec<Vec<(String, String)>>>,
        }
        impl crate::http::Http for Fake {
            fn post(&self, _: &str, _: &str, body: &str, headers: &[(&str, &str)]) -> Result<crate::http::HttpResponse, String> {
                let payload: serde_json::Value = serde_json::from_str(body).unwrap();
                self.headers.borrow_mut().push(headers.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect());
                let res = crate::review::tests::fake_response(payload["questions"].as_object().unwrap(), 3.2, 0.2, 1200);
                Ok(crate::http::HttpResponse { status: 200, retry_after: None, body: res.to_string() })
            }
        }
        let fake = Fake { headers: RefCell::new(Vec::new()) };
        let r = parse_resume_text("# HAZRIEN\n\n## PROFILE\nBuilt APIs.", false);
        let q = crate::questions::Questions::resume_defaults(false);
        let opts = ResumeOptions { runs: 2, job: None, layout: false };
        let reviewed = review_resume(&fake, "key", &r, "cv.md", &opts, &q).unwrap();
        assert_eq!(fake.headers.borrow().len(), 2);
        assert!(fake.headers.borrow()[0].is_empty());
        assert_eq!(crate::questions::get(&reviewed.result.metrics, "scan").unwrap().stat.mean, 8.0);
    }

    #[test]
    fn review_resume_layout_sends_image_header_and_reports_pages() {
        if std::process::Command::new("pdftoppm").arg("-v").output().is_err() {
            return;
        }
        use std::cell::RefCell;
        struct Fake {
            headers: RefCell<Vec<Vec<(String, String)>>>,
        }
        impl crate::http::Http for Fake {
            fn post(&self, _: &str, _: &str, body: &str, headers: &[(&str, &str)]) -> Result<crate::http::HttpResponse, String> {
                let payload: serde_json::Value = serde_json::from_str(body).unwrap();
                self.headers.borrow_mut().push(headers.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect());
                let res = crate::review::tests::fake_response(payload["questions"].as_object().unwrap(), 3.0, 0.2, 1200);
                Ok(crate::http::HttpResponse { status: 200, retry_after: None, body: res.to_string() })
            }
        }
        let d = crate::env::tests::temp_dir("resume-layout-review");
        let p = d.join("cv.pdf");
        std::fs::write(&p, minimal_pdf(&["HAZRIEN", "PROFILE", "Built backend APIs"])).unwrap();
        let r = read_resume(p.to_str().unwrap()).unwrap();
        let q = crate::questions::Questions::resume_defaults(false);
        let fake = Fake { headers: RefCell::new(Vec::new()) };
        let opts = ResumeOptions { runs: 1, job: None, layout: true };
        let reviewed = review_resume(&fake, "key", &r, p.to_str().unwrap(), &opts, &q).unwrap();
        assert_eq!(fake.headers.borrow()[0], vec![("TypeSafe-Danger-Zone-Images".to_string(), "true".to_string())]);
        let pages: Vec<_> = reviewed.result.items.iter().filter(|it| it.kind == "page").collect();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].name, "page 1");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn pdf_headings_collapse_whitespace_and_ignore_colon_sublabels() {
        let text = "HAZRIEN\n\nWORK   EXPERIENCE\n- Built APIs\n\nSKILLS\nLanguages:\nRust, Node.js\nProjects:\nNIoTMS\n";
        let r = parse_resume_text(text, true);
        let heads: Vec<&str> = r.sections.iter().map(|s| s.heading.as_str()).collect();
        assert_eq!(heads, ["WORK EXPERIENCE", "SKILLS"]);
        assert!(r.sections[1].text.contains("Languages:"));
    }

    #[test]
    fn resume_without_sections_does_not_duplicate_body_in_state() {
        let r = parse_resume_text("HAZRIEN\nBuilt Node.js APIs for 5 years.", false);
        assert!(r.sections.is_empty());
        let q = crate::questions::Questions::resume_defaults(false);
        let b = build_resume_questions(&r, None, &q, &[]);
        assert_eq!(b.state["resume"]["header"], "HAZRIEN\nBuilt Node.js APIs for 5 years.");
        assert!(b.state["resume"].get("text").is_none());
    }

    #[test]
    fn markdown_horizontal_rules_do_not_drop_header() {
        let md = "---\n# HAZRIEN BIN NAZMAN\nBackend Engineer\n---\n\n## PROFILE\nBuilt APIs.\n";
        let r = parse_resume_text(md, false);
        assert!(r.header.contains("# HAZRIEN BIN NAZMAN"), "{}", r.header);
        assert_eq!(r.sections.len(), 1);
    }

    #[test]
    fn collect_rendered_pages_warns_when_more_than_max_pages() {
        let d = crate::env::tests::temp_dir("resume-pages-truncate");
        let png_ok = {
            let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(800, 1100, image::Rgb([255, 255, 255])));
            let mut out = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
            out
        };
        for i in 1..=4 {
            std::fs::write(d.join(format!("page-{i}.png")), &png_ok).unwrap();
        }
        let (pages, warnings) = collect_rendered_pages(&d, MAX_LAYOUT_PAGES).unwrap();
        assert_eq!(pages.len(), 3);
        assert!(warnings.iter().any(|w| w.contains("only the first 3 pages")), "{warnings:?}");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn rendered_a4_pdf_fits_without_resize_warning() {
        if std::process::Command::new("pdftoppm").arg("-v").output().is_err() {
            return;
        }
        let d = crate::env::tests::temp_dir("resume-a4-no-resize");
        let p = d.join("cv.pdf");
        std::fs::write(&p, minimal_pdf(&["HAZRIEN", "PROFILE", "Built backend APIs"])).unwrap();
        let (pages, warnings) = render_pdf_pages(p.to_str().unwrap(), MAX_LAYOUT_PAGES).unwrap();
        assert_eq!(pages.len(), 1);
        assert!(warnings.is_empty(), "expected no resize warnings, got: {warnings:?}");
        std::fs::remove_dir_all(d).unwrap();
    }
}
