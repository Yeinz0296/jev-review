//! --images: find the images in an article, load them, and check them against Jev's limits.
//!
//! Jev reads PNG and JPEG with each side from 280 to 1568 pixels. One bad image fails the
//! whole request, so an image outside the limits is skipped with a warning instead.

use crate::article::fence_line;
use crate::http::Http;
use std::path::{Path, PathBuf};

pub const MAX_IMAGES: usize = 10;
pub const MIN_SIDE: u32 = 280;
pub const MAX_SIDE: u32 = 1568;
pub const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Format {
    Png,
    Jpeg,
}

impl Format {
    pub fn wire_name(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpeg => "jpg",
        }
    }
}

/// An image ready to send: where it came from, its alt text, and its bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    pub src: String,
    pub alt: String,
    pub format: Format,
    pub data: Vec<u8>,
}

/// Standard base64 with `=` padding, as Jev's `data_base64` wants it.
pub fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// `![alt](src)` images in Markdown text, outside code fences, in order.
pub fn find_images(text: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut fenced = false;
    for line in text.split('\n') {
        if fence_line(line) {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let mut rest = line;
        while let Some(start) = rest.find("![") {
            rest = &rest[start + 2..];
            let Some(close) = rest.find("](") else { break };
            let alt = &rest[..close];
            let after = &rest[close + 2..];
            let Some(end) = after.find(')') else { break };
            // `src "title"`: the src is the first word.
            let src = after[..end].split_whitespace().next().unwrap_or("");
            if !src.is_empty() {
                found.push((alt.trim().to_string(), src.to_string()));
            }
            rest = &after[end + 1..];
        }
    }
    found
}

/// Format and size in pixels, read from the file header.
pub fn dimensions(data: &[u8]) -> Option<(Format, u32, u32)> {
    let be16 = |i: usize| data.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    if data.starts_with(b"\x89PNG\r\n\x1a\n") && data.get(12..16) == Some(b"IHDR") {
        let w = u32::from_be_bytes(data.get(16..20)?.try_into().ok()?);
        let h = u32::from_be_bytes(data.get(20..24)?.try_into().ok()?);
        return Some((Format::Png, w, h));
    }
    if !data.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    // Walk the JPEG segments to the first start-of-frame marker.
    let mut i = 2;
    while i + 4 <= data.len() {
        if data[i] != 0xFF {
            return None;
        }
        let marker = data[i + 1];
        if marker == 0xFF {
            i += 1;
            continue;
        }
        let len = be16(i + 2)? as usize;
        let is_sof = matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if is_sof {
            let h = be16(i + 5)?;
            let w = be16(i + 7)?;
            return Some((Format::Jpeg, u32::from(w), u32::from(h)));
        }
        i += 2 + len;
    }
    None
}

/// The format if the image is within Jev's limits, else why it is not.
pub fn check(data: &[u8]) -> Result<Format, String> {
    if data.len() > MAX_BYTES {
        return Err(format!("{} MiB, Jev takes at most 16 MiB", data.len() / (1024 * 1024)));
    }
    let Some((format, w, h)) = dimensions(data) else {
        return Err("not a PNG or JPEG file".to_string());
    };
    let ok = |side: u32| (MIN_SIDE..=MAX_SIDE).contains(&side);
    if !ok(w) || !ok(h) {
        return Err(format!("{w}x{h} pixels, Jev needs {MIN_SIDE} to {MAX_SIDE} on each side"));
    }
    Ok(format)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    File(PathBuf),
    Url(String),
}

/// Where to load `src` from. Site paths (`/x.png`) need `base`.
pub fn resolve(src: &str, article_dir: &Path, base: Option<&str>) -> Result<Source, String> {
    if src.starts_with("http://") || src.starts_with("https://") {
        return Ok(Source::Url(src.to_string()));
    }
    if src.starts_with("//") || src.contains(':') {
        return Err("only files, http(s) URLs and site paths are supported".to_string());
    }
    if src.starts_with('/') {
        return match base {
            Some(b) => Ok(Source::Url(format!("{}{src}", b.trim_end_matches('/')))),
            None => Err("a site path; pass --image-base https://your-site to load it".to_string()),
        };
    }
    Ok(Source::File(article_dir.join(src)))
}

/// Load and check every image in `body`. Returns the usable images and one warning per skipped one.
pub fn prepare(body: &str, article_dir: &Path, base: Option<&str>, http: &dyn Http) -> (Vec<Prepared>, Vec<String>) {
    let mut found = find_images(body);
    let mut seen = std::collections::HashSet::new();
    found.retain(|(_, src)| seen.insert(src.clone()));
    let mut warnings = Vec::new();
    if found.len() > MAX_IMAGES {
        warnings.push(format!("{} images found, only the first {MAX_IMAGES} are sent", found.len()));
        found.truncate(MAX_IMAGES);
    }
    let mut ready = Vec::new();
    for (alt, src) in found {
        let loaded = resolve(&src, article_dir, base).and_then(|source| match source {
            Source::File(path) => std::fs::read(&path).map_err(|e| e.to_string()),
            Source::Url(url) => http.get(&url),
        });
        match loaded.and_then(|data| check(&data).map(|format| (format, data))) {
            Ok((format, data)) => ready.push(Prepared { src, alt, format, data }),
            Err(why) => warnings.push(format!("{src}: {why}")),
        }
    }
    (ready, warnings)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::http::HttpResponse;

    /// A PNG header claiming `w` x `h` pixels; enough for `dimensions`.
    pub fn png(w: u32, h: u32) -> Vec<u8> {
        let mut d = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
        d.extend(w.to_be_bytes());
        d.extend(h.to_be_bytes());
        d.extend([8, 2, 0, 0, 0]);
        d
    }

    /// A JPEG with an APP0 segment, then an SOF0 for `w` x `h`.
    fn jpeg(w: u16, h: u16) -> Vec<u8> {
        let mut d = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00];
        d.extend([0xFF, 0xC0, 0x00, 0x11, 0x08]);
        d.extend(h.to_be_bytes());
        d.extend(w.to_be_bytes());
        d.extend([0x03; 12]);
        d
    }

    #[test]
    fn base64_matches_the_standard_alphabet() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(&[0xFB, 0xFF, 0xBF]), "+/+/");
    }

    #[test]
    fn finds_images_outside_code_fences() {
        let text = "Intro ![A cat](cat.png) and ![](b.jpg \"title\")\n```\n![not](code.png)\n```\n![Dog](https://x.test/d.jpg)";
        assert_eq!(
            find_images(text),
            vec![
                ("A cat".to_string(), "cat.png".to_string()),
                (String::new(), "b.jpg".to_string()),
                ("Dog".to_string(), "https://x.test/d.jpg".to_string()),
            ]
        );
        assert!(find_images("a [link](x.png) and !not an image").is_empty());
    }

    #[test]
    fn reads_png_and_jpeg_sizes() {
        assert_eq!(dimensions(&png(800, 600)), Some((Format::Png, 800, 600)));
        assert_eq!(dimensions(&jpeg(1024, 768)), Some((Format::Jpeg, 1024, 768)));
        assert_eq!(dimensions(b"GIF89a......"), None);
        assert_eq!(dimensions(&[0xFF, 0xD8, 0xFF]), None);
    }

    #[test]
    fn checks_jev_limits() {
        assert_eq!(check(&png(280, 1568)), Ok(Format::Png));
        assert!(check(&png(279, 600)).unwrap_err().contains("279x600"));
        assert!(check(&png(600, 1569)).is_err());
        assert!(check(b"GIF89a......").unwrap_err().contains("PNG or JPEG"));
    }

    #[test]
    fn resolves_files_urls_and_site_paths() {
        let dir = Path::new("/posts");
        assert_eq!(resolve("img/a.png", dir, None), Ok(Source::File(PathBuf::from("/posts/img/a.png"))));
        assert_eq!(resolve("https://cdn.test/a.png", dir, None), Ok(Source::Url("https://cdn.test/a.png".into())));
        assert!(resolve("/images/a.png", dir, None).unwrap_err().contains("--image-base"));
        assert_eq!(
            resolve("/images/a.png", dir, Some("https://site.test/")),
            Ok(Source::Url("https://site.test/images/a.png".into()))
        );
        assert!(resolve("data:image/png;base64,xx", dir, None).is_err());
    }

    struct Web;
    impl Http for Web {
        fn post(&self, _: &str, _: &str, _: &str, _: &[(&str, &str)]) -> Result<HttpResponse, String> {
            unreachable!()
        }
        fn get(&self, url: &str) -> Result<Vec<u8>, String> {
            match url {
                "https://x.test/ok.png" => Ok(png(800, 600)),
                _ => Err("404".into()),
            }
        }
    }

    #[test]
    fn prepare_keeps_good_images_and_warns_on_the_rest() {
        let d = crate::env::tests::temp_dir("images");
        std::fs::write(d.join("big.png"), png(1000, 700)).unwrap();
        std::fs::write(d.join("tiny.png"), png(100, 100)).unwrap();
        let body = "![Big](big.png)\n![Tiny](tiny.png)\n![Gone](gone.png)\n![Web](https://x.test/ok.png)\n![Site](/s.png)";
        let (ok, warnings) = prepare(body, &d, None, &Web);
        assert_eq!(ok.iter().map(|p| p.src.as_str()).collect::<Vec<_>>(), ["big.png", "https://x.test/ok.png"]);
        assert_eq!(ok[0].alt, "Big");
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings[0].starts_with("tiny.png: "));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn prepare_caps_the_count_and_skips_repeats() {
        let d = crate::env::tests::temp_dir("images-cap");
        std::fs::write(d.join("a.png"), png(800, 600)).unwrap();
        let body: String = (0..MAX_IMAGES + 2).map(|_| "![x](a.png)\n").collect();
        let (ok, warnings) = prepare(&body, &d, None, &Web);
        assert_eq!(ok.len(), 1, "the same src is sent once");
        assert!(warnings.is_empty(), "{warnings:?}");
        let body: String = (0..MAX_IMAGES + 2).map(|i| format!("![x](https://x.test/ok.png?{i})\n")).collect();
        let (_, warnings) = prepare(&body, &d, None, &Web);
        assert!(warnings.iter().any(|w| w.contains("only the first 10")), "{warnings:?}");
        std::fs::remove_dir_all(d).unwrap();
    }
}
