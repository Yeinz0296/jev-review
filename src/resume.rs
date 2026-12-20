//! Reading Markdown and PDF resumes, optional PDF page rendering, and building Jev resume reviews.

use crate::article::{fence_line, parse_frontmatter, Section};
use crate::images::{normalize, Prepared};
use crate::questions::{err, ReviewError, MAX_SECTIONS};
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
    let trimmed = line.trim().trim_end_matches(':').trim();
    if trimmed.is_empty() || trimmed.len() > 48 {
        return None;
    }
    let upper = trimmed.to_ascii_uppercase();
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
        return Some(trimmed.to_string());
    }
    None
}

/// Split a Markdown or plain-text PDF resume into header + sections (up to MAX_SECTIONS).
pub fn parse_resume_text(text: &str, is_pdf: bool) -> Resume {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let body = if is_pdf {
        normalized.trim().to_string()
    } else {
        let (_, b) = parse_frontmatter(&normalized);
        b.trim().to_string()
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

pub fn collect_rendered_pages(dir: &Path) -> Result<(Vec<Prepared>, Vec<String>), ReviewError> {
    let mut entries: Vec<(u32, PathBuf)> = std::fs::read_dir(dir)
        .map_err(|e| ReviewError(format!("reading rendered pages: {e}")))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter_map(|p| page_number(&p).map(|n| (n, p)))
        .collect();
    entries.sort_by_key(|(n, _)| *n);
    if entries.is_empty() {
        return err("pdftoppm produced no page images");
    }
    let mut pages = Vec::new();
    let mut warnings = Vec::new();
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
    let out = Command::new(cmd)
        .args(["-png", "-r", "150", "-f", "1", "-l", &max_pages.to_string(), path])
        .arg(&prefix)
        .output();
    let result = match out {
        Ok(o) if o.status.success() => collect_rendered_pages(&dir),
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
        let (pages, warnings) = collect_rendered_pages(&d).unwrap();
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
}
