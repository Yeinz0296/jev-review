//! Reading an article: frontmatter, the `#` heading fallback, and splitting into sections.

use crate::questions::{err, ReviewError, MAX_SECTIONS};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Meta {
    Text(String),
    List(Vec<String>),
}

impl Meta {
    fn as_text(&self) -> String {
        match self {
            Meta::Text(s) => s.clone(),
            Meta::List(v) => v.join(", "),
        }
    }
}

pub fn unquote(v: &str) -> String {
    let v = v.trim();
    let b = v.as_bytes();
    if b.len() >= 2 && b[0] == b[b.len() - 1] && (b[0] == b'\'' || b[0] == b'"') {
        return v[1..v.len() - 1].to_string();
    }
    v.to_string()
}

fn split_inline(s: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in s.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else if ch == ',' {
            items.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    items.push(cur.trim().to_string());
    items.into_iter().filter(|i| !i.is_empty()).collect()
}

/// `key: value` with a key like `[A-Za-z_][\w-]*`. Returns (key, trimmed value).
fn key_value(line: &str) -> Option<(&str, &str)> {
    let first = line.chars().next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    let end = line.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-')).unwrap_or(line.len());
    let rest = line[end..].trim_start().strip_prefix(':')?;
    Some((&line[..end], rest.trim()))
}

fn is_list_item(line: &str) -> bool {
    match line.trim_start().strip_prefix('-') {
        Some(rest) => rest.is_empty() || rest.starts_with(char::is_whitespace),
        None => false,
    }
}

/// Return (meta, body). Handles `key: value`, quoted values, [a, b] and `- item` lists.
/// Lines it cannot parse are ignored.
pub fn parse_frontmatter(text: &str) -> (HashMap<String, Meta>, String) {
    let text = text.trim_start_matches('\u{feff}');
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() || lines[0].trim() != "---" {
        return (HashMap::new(), text.to_string());
    }
    let Some(end) = (1..lines.len()).find(|&i| lines[i].trim() == "---") else {
        return (HashMap::new(), text.to_string());
    };
    let block = &lines[1..end];
    let mut meta = HashMap::new();
    let mut i = 0;
    while i < block.len() {
        let line = block[i];
        i += 1;
        let Some((key, val)) = key_value(line) else { continue };
        if val.is_empty() {
            let mut items = Vec::new();
            while i < block.len() && is_list_item(block[i]) {
                let item = block[i].trim_start().trim_start_matches('-').trim_start();
                items.push(unquote(item));
                i += 1;
            }
            let items: Vec<String> = items.into_iter().filter(|x| !x.is_empty()).collect();
            meta.insert(key.to_string(), if items.is_empty() { Meta::Text(String::new()) } else { Meta::List(items) });
        } else if val.starts_with('[') && val.ends_with(']') {
            meta.insert(key.to_string(), Meta::List(split_inline(&val[1..val.len() - 1])));
        } else {
            meta.insert(key.to_string(), Meta::Text(unquote(val)));
        }
    }
    (meta, lines[end + 1..].join("\n"))
}

pub fn fence_line(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```") || t.starts_with("~~~")
}

/// A heading of 1..=max_level hashes: the heading text without the closing hashes.
fn heading(line: &str, max_level: usize) -> Option<String> {
    let level = line.chars().take_while(|&c| c == '#').count();
    if level == 0 || level > max_level {
        return None;
    }
    let rest = &line[level..];
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let content = rest.trim();
    if content.is_empty() {
        return None;
    }
    let text = content.trim_end_matches('#').trim_end();
    if text.is_empty() {
        // "# ###": the title is a lone hash, as the regex reads it
        return Some("#".to_string());
    }
    Some(text.to_string())
}

/// First `# ` heading outside code fences: (title, body without that line).
pub fn pull_heading(body: &str) -> (String, String) {
    let lines: Vec<&str> = body.split('\n').collect();
    let mut fenced = false;
    for (i, line) in lines.iter().enumerate() {
        if fence_line(line) {
            fenced = !fenced;
        }
        if !fenced {
            if let Some(title) = heading(line, 1) {
                let mut rest = lines[..i].to_vec();
                rest.extend_from_slice(&lines[i + 1..]);
                return (title, rest.join("\n"));
            }
        }
    }
    (String::new(), body.to_string())
}

/// An article as Jev reads it: the title and subtitle, and the Markdown body after them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Article {
    pub title: String,
    pub subtitle: String,
    pub body: String,
}

/// Flags win over frontmatter. With no title, the first `# ` heading becomes the title
/// and leaves the body.
pub fn read_article(path: &str, title: Option<&str>, subtitle: Option<&str>) -> Result<Article, ReviewError> {
    let bytes = std::fs::read(path).map_err(|e| ReviewError(format!("{path}: {e}")))?;
    let text = match String::from_utf8(bytes) {
        Ok(t) => t.replace("\r\n", "\n"),
        Err(_) => return err(format!("{path}: not valid UTF-8")),
    };
    Ok(article_from_text(&text, title, subtitle))
}

pub fn article_from_text(text: &str, title: Option<&str>, subtitle: Option<&str>) -> Article {
    let (meta, mut body) = parse_frontmatter(text);
    let text_of = |k: &str| meta.get(k).map(Meta::as_text).unwrap_or_default();
    let mut t = match title {
        Some(t) if !t.is_empty() => t.to_string(),
        _ => text_of("title"),
    };
    if t.is_empty() {
        let (h, b) = pull_heading(&body);
        t = h;
        body = b;
    }
    let sub = match subtitle {
        Some(s) => s.to_string(),
        None => text_of("subtitle"),
    };
    Article { title: t, subtitle: sub, body }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub heading: String,
    pub text: String,
}

/// Text before the first #/##/### heading, and the sections after it (not inside code fences).
pub fn split_sections(body: &str) -> (String, Vec<Section>) {
    let mut intro: Vec<&str> = Vec::new();
    let mut sections: Vec<(String, Vec<&str>)> = Vec::new();
    let mut fenced = false;
    for line in body.split('\n') {
        if fence_line(line) {
            fenced = !fenced;
        }
        let h = if fenced { None } else { heading(line, 3) };
        match h {
            Some(h) if sections.len() < MAX_SECTIONS => sections.push((h, Vec::new())),
            _ => match sections.last_mut() {
                Some(cur) => cur.1.push(line),
                None => intro.push(line),
            },
        }
    }
    let secs = sections
        .into_iter()
        .map(|(heading, text)| Section { heading, text: text.join("\n").trim().to_string() })
        .collect();
    (intro.join("\n").trim().to_string(), secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_and_plain() {
        let (meta, body) = parse_frontmatter("---\ntitle: \"Hello: world\"\nsubtitle: 'Sub'\nslug: plain\n---\nBody");
        assert_eq!(meta["title"], Meta::Text("Hello: world".into()));
        assert_eq!(meta["subtitle"], Meta::Text("Sub".into()));
        assert_eq!(meta["slug"], Meta::Text("plain".into()));
        assert_eq!(body, "Body");
    }

    #[test]
    fn inline_and_block_lists() {
        let (meta, _) = parse_frontmatter("---\ntags: [a, \"b, c\", 'd']\neditions:\n  - full-stack\n  - \"hardware\"\n---\nx");
        assert_eq!(meta["tags"], Meta::List(vec!["a".into(), "b, c".into(), "d".into()]));
        assert_eq!(meta["editions"], Meta::List(vec!["full-stack".into(), "hardware".into()]));
    }

    #[test]
    fn unparseable_lines_ignored() {
        let (meta, _) = parse_frontmatter("---\n# comment\nnot a pair\ntitle: ok\n  indented: nope\n---\nx");
        assert_eq!(meta.len(), 1);
        assert_eq!(meta["title"], Meta::Text("ok".into()));
    }

    #[test]
    fn no_frontmatter_or_unclosed() {
        let (m, b) = parse_frontmatter("# Hi\ntext");
        assert!(m.is_empty());
        assert_eq!(b, "# Hi\ntext");
        assert!(parse_frontmatter("---\ntitle: x\nno end").0.is_empty());
    }

    #[test]
    fn heading_fallback_and_overrides() {
        let text = "# My Heading\n\nIntro\n\n## Part\n\ntext\n";
        let Article { title: t, subtitle: s, body } = article_from_text(text, None, None);
        assert_eq!((t.as_str(), s.as_str()), ("My Heading", ""));
        assert!(!body.contains("My Heading"));
        assert!(body.contains("## Part"));
        let Article { title: t, subtitle: s, .. } = article_from_text(text, Some("Flag"), Some("Sub"));
        assert_eq!((t.as_str(), s.as_str()), ("Flag", "Sub"));
    }

    #[test]
    fn frontmatter_title_keeps_h1() {
        let Article { title: t, body, .. } = article_from_text("---\ntitle: FM\n---\n# Heading\ntext", None, None);
        assert_eq!(t, "FM");
        assert!(body.contains("# Heading"));
    }

    #[test]
    fn heading_in_code_fence_not_title() {
        let (title, body) = pull_heading("```\n# not a title\n```\n# Real\n");
        assert_eq!(title, "Real");
        assert!(body.contains("# not a title"));
    }

    #[test]
    fn closing_hashes_and_non_headings() {
        assert_eq!(heading("## Title ##", 3).as_deref(), Some("Title"));
        assert_eq!(heading("#tag", 3), None);
        assert_eq!(heading("#### deep", 3), None);
        assert_eq!(heading("## ", 3), None);
    }

    #[test]
    fn intro_and_sections() {
        let (intro, secs) = split_sections("Intro\n\n## A\n\none\n\n### B\n\ntwo");
        assert_eq!(intro, "Intro");
        assert_eq!(secs.iter().map(|s| s.heading.as_str()).collect::<Vec<_>>(), ["A", "B"]);
        assert_eq!(secs[1].text, "two");
    }

    #[test]
    fn code_fence_hashes_ignored() {
        let (_, secs) = split_sections("## A\n\n```sh\n# comment\n## also\n```\n\nafter");
        assert_eq!(secs.len(), 1);
        assert!(secs[0].text.contains("# comment"));
    }

    #[test]
    fn more_than_twelve_sections() {
        let body: Vec<String> = (0..15).map(|i| format!("## H{i}\ntext{i}")).collect();
        let (_, secs) = split_sections(&body.join("\n"));
        assert_eq!(secs.len(), MAX_SECTIONS);
        assert!(secs.last().unwrap().text.contains("## H14"));
    }
}
