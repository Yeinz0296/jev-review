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

/// Images in one piece of text: (start, end, alt, src) for `![alt](src)` and `<img>` tags,
/// in order. `end` is just past the image's closing `)` or `>`.
pub fn image_spans(text: &str) -> Vec<(usize, usize, String, String)> {
    let mut spans = Vec::new();
    // Markdown: ![alt](src "title")
    let mut from = 0;
    while let Some(start) = text[from..].find("![").map(|i| from + i) {
        let rest = &text[start + 2..];
        let Some(close) = rest.find("](") else { break };
        let after = start + 2 + close + 2;
        let Some(end) = text[after..].find(')').map(|i| after + i + 1) else { break };
        let alt = &rest[..close];
        let inside = &text[after..end - 1];
        if alt.contains('\n') || inside.contains('\n') {
            from = start + 2; // not one image; a real one may start inside it
            continue;
        }
        // `src "title"`: the src is the first word.
        let src = inside.split_whitespace().next().unwrap_or("");
        if !src.is_empty() {
            spans.push((start, end, alt.trim().to_string(), src.to_string()));
        }
        from = end;
    }
    // HTML: <img src="..." alt="...">, any attribute order, either quote, any case
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(start) = lower[from..].find("<img").map(|i| from + i) {
        let Some(end) = lower[start..].find('>').map(|i| start + i + 1) else { break };
        let tag = &text[start..end];
        if let Some(src) = html_attr(tag, "src").filter(|s| !s.is_empty()) {
            spans.push((start, end, html_attr(tag, "alt").unwrap_or_default(), src));
        }
        from = end;
    }
    spans.sort_by_key(|s| s.0);
    spans
}

/// The value of attribute `name` in an HTML tag, quoted with " or ' or unquoted.
fn html_attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(&format!("{name}=")).map(|i| from + i) {
        from = i + name.len() + 1;
        if !lower[..i].ends_with(|c: char| c.is_whitespace()) {
            continue;
        }
        let rest = &tag[from..];
        return Some(match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or("").to_string(),
            _ => rest.split(|c: char| c.is_whitespace() || c == '>' || c == '/').next().unwrap_or("").to_string(),
        });
    }
    None
}

/// Byte ranges of `text` outside code fences. Fence lines are in no range.
fn prose_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut fenced = false;
    let (mut start, mut pos) = (0, 0);
    for line in text.split('\n') {
        let end = pos + line.len();
        if fence_line(line) {
            if !fenced && pos > start {
                ranges.push((start, pos));
            }
            fenced = !fenced;
            start = (end + 1).min(text.len());
        }
        pos = end + 1;
    }
    if !fenced && start < text.len() {
        ranges.push((start, text.len()));
    }
    ranges
}

/// `image_spans` of the whole text, outside code fences, with offsets into `text`.
fn prose_spans(text: &str) -> Vec<(usize, usize, String, String)> {
    prose_ranges(text)
        .into_iter()
        .flat_map(|(a, b)| image_spans(&text[a..b]).into_iter().map(move |(s, e, alt, src)| (a + s, a + e, alt, src)))
        .collect()
}

/// `![alt](src)` and `<img>` images in Markdown text, outside code fences, in order.
pub fn find_images(text: &str) -> Vec<(String, String)> {
    prose_spans(text).into_iter().map(|(_, _, alt, src)| (alt, src)).collect()
}

/// Puts a reference right after the first image of each src, outside code fences, so Jev
/// sees each image where the reader does. Returns the marked body and one reference per
/// src, or None for a src with no image. A reference never occurs in `taken`.
pub fn mark(body: &str, srcs: &[&str], taken: &str) -> (String, Vec<Option<String>>) {
    let spans = prose_spans(body);
    let mut inserts: Vec<(usize, String)> = Vec::new();
    let mut refs = Vec::new();
    for (i, src) in srcs.iter().enumerate() {
        let Some(span) = spans.iter().find(|s| s.3 == *src) else {
            refs.push(None);
            continue;
        };
        // two digits, so no reference is the start of another
        let mut reference = format!("jevimg-{:02}", i + 1);
        while taken.contains(&reference) || body.contains(&reference) {
            reference.push_str("-x");
        }
        inserts.push((span.1, reference.clone()));
        refs.push(Some(reference));
    }
    inserts.sort_by_key(|(at, _)| *at);
    let mut marked = String::with_capacity(body.len() + inserts.len() * 12);
    let mut from = 0;
    for (at, reference) in inserts {
        marked.push_str(&body[from..at]);
        marked.push(' ');
        marked.push_str(&reference);
        from = at;
    }
    marked.push_str(&body[from..]);
    (marked, refs)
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

/// The size to send a `w` x `h` image at: shrunk to fit 1568, small sides raised to 280,
/// same proportions. None when no size fits (a very long, thin image).
pub fn fit(w: u32, h: u32) -> Option<(u32, u32)> {
    if w == 0 || h == 0 {
        return None;
    }
    let (min, max) = (f64::from(MIN_SIDE), f64::from(MAX_SIDE));
    let (mut nw, mut nh) = (f64::from(w), f64::from(h));
    let shrink = (max / nw).min(max / nh).min(1.0);
    nw *= shrink;
    nh *= shrink;
    let grow = (min / nw).max(min / nh).max(1.0);
    let (nw, nh) = ((nw * grow).round() as u32, (nh * grow).round() as u32);
    let ok = |side: u32| (MIN_SIDE..=MAX_SIDE).contains(&side);
    (ok(nw) && ok(nh)).then_some((nw, nh))
}

/// Make `data` sendable: unchanged if it already fits Jev's limits, else decoded, resized
/// and encoded again (JPEG stays JPEG, everything else becomes PNG). The note says what changed.
pub fn normalize(data: &[u8]) -> Result<(Format, Vec<u8>, Option<String>), String> {
    use image::ImageFormat as F;
    if let Ok(format) = check(data) {
        return Ok((format, data.to_vec(), None));
    }
    let source = image::guess_format(data).ok();
    let name = match source {
        Some(F::Png) => "PNG",
        Some(F::Jpeg) => "JPEG",
        Some(F::Gif) => "GIF",
        Some(F::WebP) => "WebP",
        _ => return Err("not a PNG, JPEG, GIF or WebP file".to_string()),
    };
    let img = image::load_from_memory(data).map_err(|e| format!("cannot read this {name}: {e}"))?;
    let (w, h) = (img.width(), img.height());
    let (nw, nh) = fit(w, h).ok_or_else(|| format!("{w}x{h} pixels, too long and thin to fit {MIN_SIDE} to {MAX_SIDE} on each side"))?;
    let img = if (nw, nh) == (w, h) { img } else { img.resize_exact(nw, nh, image::imageops::FilterType::Lanczos3) };
    let mut out = Vec::new();
    let format = if source == Some(F::Jpeg) {
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90);
        img.to_rgb8().write_with_encoder(encoder).map_err(|e| e.to_string())?;
        Format::Jpeg
    } else {
        img.write_to(&mut std::io::Cursor::new(&mut out), F::Png).map_err(|e| e.to_string())?;
        Format::Png
    };
    if out.len() > MAX_BYTES {
        return Err(format!("still over 16 MiB at {nw}x{nh}"));
    }
    let note = match (source, format) {
        (Some(F::Png), Format::Png) | (Some(F::Jpeg), Format::Jpeg) => format!("resized {w}x{h} to {nw}x{nh}"),
        _ => format!("converted {name} {w}x{h} to PNG {nw}x{nh}"),
    };
    Ok((format, out, Some(note)))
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

/// Load every image in `body` and make it sendable. Returns the images to send, and one
/// message per image that was skipped ("skipped src: why") or changed ("resized src: ...").
pub fn prepare(body: &str, article_dir: &Path, base: Option<&str>, http: &dyn Http) -> (Vec<Prepared>, Vec<String>) {
    let mut found = find_images(body);
    let mut seen = std::collections::HashSet::new();
    found.retain(|(_, src)| seen.insert(src.clone()));
    let mut warnings = Vec::new();
    if found.len() > MAX_IMAGES {
        warnings.push(format!("skipped {} images: {} found, only the first {MAX_IMAGES} are sent", found.len() - MAX_IMAGES, found.len()));
        found.truncate(MAX_IMAGES);
    }
    let mut ready = Vec::new();
    for (alt, src) in found {
        let loaded = resolve(&src, article_dir, base).and_then(|source| match source {
            Source::File(path) => std::fs::read(&path).map_err(|e| e.to_string()),
            Source::Url(url) => http.get(&url),
        });
        match loaded.and_then(|data| normalize(&data)) {
            Ok((format, data, note)) => {
                if let Some(note) = note {
                    let verb = if note.starts_with("converted") { "converted" } else { "resized" };
                    warnings.push(format!("{verb} {src}: {}", note.trim_start_matches(verb).trim_start()));
                }
                ready.push(Prepared { src, alt, format, data });
            }
            Err(why) => warnings.push(format!("skipped {src}: {why}")),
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

    /// A real, decodable image of `w` x `h` in `format`.
    fn encoded(w: u32, h: u32, format: image::ImageFormat) -> Vec<u8> {
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(w, h, image::Rgb([200, 60, 40])));
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), format).unwrap();
        out
    }

    #[test]
    fn fit_shrinks_raises_or_gives_up() {
        assert_eq!(fit(800, 600), Some((800, 600)));
        assert_eq!(fit(4032, 3024), Some((1568, 1176)));
        assert_eq!(fit(3000, 1000), Some((1568, 523)));
        assert_eq!(fit(100, 100), Some((280, 280)));
        assert_eq!(fit(200, 400), Some((280, 560)));
        assert_eq!(fit(100, 3000), None);
        assert_eq!(fit(0, 10), None);
    }

    #[test]
    fn normalize_keeps_images_that_already_fit() {
        let png = encoded(800, 600, image::ImageFormat::Png);
        let (format, data, note) = normalize(&png).unwrap();
        assert_eq!((format, note), (Format::Png, None));
        assert_eq!(data, png, "sent byte for byte");
    }

    #[test]
    fn normalize_resizes_and_converts() {
        let (format, data, note) = normalize(&encoded(2000, 1000, image::ImageFormat::Png)).unwrap();
        assert_eq!(format, Format::Png);
        assert_eq!(dimensions(&data), Some((Format::Png, 1568, 784)));
        assert_eq!(note.as_deref(), Some("resized 2000x1000 to 1568x784"));

        let (format, data, _) = normalize(&encoded(3000, 2000, image::ImageFormat::Jpeg)).unwrap();
        assert_eq!(dimensions(&data), Some((Format::Jpeg, 1568, 1045)), "JPEG stays JPEG");
        assert_eq!(format, Format::Jpeg);

        let (format, data, note) = normalize(&encoded(100, 120, image::ImageFormat::Gif)).unwrap();
        assert_eq!(dimensions(&data), Some((Format::Png, 280, 336)));
        assert_eq!(format, Format::Png);
        assert_eq!(note.as_deref(), Some("converted GIF 100x120 to PNG 280x336"));

        assert!(normalize(&encoded(60, 2000, image::ImageFormat::Png)).unwrap_err().contains("60x2000"));
        assert!(normalize(b"not an image").is_err());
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
    fn finds_multi_line_img_tags_and_skips_broken_markdown() {
        let text = "<img\n  src=\"a.png\"\n  alt=\"A\">\n![broken\n![ok](b.png)";
        assert_eq!(find_images(text), vec![("A".to_string(), "a.png".to_string()), ("ok".to_string(), "b.png".to_string())]);
    }

    #[test]
    fn mark_skips_code_fences_and_names_references_in_order() {
        let body = "```\n![](a.png)\n```\nText ![A](a.png) end\n\n<img src=\"b.png\">";
        let (marked, refs) = mark(body, &["b.png", "a.png", "gone.png"], "");
        assert_eq!(refs, vec![Some("jevimg-01".to_string()), Some("jevimg-02".to_string()), None]);
        assert_eq!(marked, "```\n![](a.png)\n```\nText ![A](a.png) jevimg-02 end\n\n<img src=\"b.png\"> jevimg-01");
    }

    #[test]
    fn mark_avoids_references_already_in_the_text() {
        let (marked, refs) = mark("jevimg-01 ![](a.png)", &["a.png"], "title jevimg-01-x");
        assert_eq!(refs, vec![Some("jevimg-01-x-x".to_string())]);
        assert_eq!(marked, "jevimg-01 ![](a.png) jevimg-01-x-x");
    }

    #[test]
    fn finds_html_img_tags() {
        let text = "<p>See <img src=\"a.png\" alt=\"Chart A\"> and <IMG alt='B' src='https://x.test/b.jpg' /></p>\n<img class=\"x\">";
        assert_eq!(
            find_images(text),
            vec![("Chart A".to_string(), "a.png".to_string()), ("B".to_string(), "https://x.test/b.jpg".to_string())]
        );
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
        std::fs::write(d.join("broken.png"), png(100, 100)).unwrap();
        std::fs::write(d.join("huge.png"), encoded(2000, 1000, image::ImageFormat::Png)).unwrap();
        let body = "![Big](big.png)\n![Broken](broken.png)\n![Gone](gone.png)\n![Web](https://x.test/ok.png)\n![Site](/s.png)\n![Huge](huge.png)";
        let (ok, warnings) = prepare(body, &d, None, &Web);
        assert_eq!(ok.iter().map(|p| p.src.as_str()).collect::<Vec<_>>(), ["big.png", "https://x.test/ok.png", "huge.png"]);
        assert_eq!(ok[0].alt, "Big");
        assert_eq!(dimensions(&ok[2].data), Some((Format::Png, 1568, 784)));
        assert_eq!(warnings.len(), 4, "{warnings:?}");
        assert!(warnings[0].starts_with("skipped broken.png: cannot read this PNG"), "{warnings:?}");
        assert!(warnings[1].starts_with("skipped gone.png: "), "{warnings:?}");
        assert!(warnings[2].starts_with("skipped /s.png: a site path"), "{warnings:?}");
        assert_eq!(warnings[3], "resized huge.png: 2000x1000 to 1568x784");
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
