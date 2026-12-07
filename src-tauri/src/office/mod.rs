//! OfficeCLI sidecar detection + native OOXML `.docx` / Markdown export.
//! The native writer is pure-Rust OOXML (zip crate) so export ALWAYS
//! succeeds even when `officecli` is not on PATH.
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};

// Wave 1 office subsystems. These are additive: every pre-existing public
// export in this module remains unchanged.
pub mod docx_redline;
pub mod safety;
pub mod xlsx_engine;

pub use safety::inspect_office_archive;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportResult {
    pub path: String,
    pub format: String,
    pub bytes_written: usize,
    pub engine: String,
}

/// True when an `officecli` executable resolves on PATH, next to the
/// running binary, or in CWD. (Part 1 of 3; OOXML writer is appended below)
pub fn officecli_available() -> bool {
    fn on_path(name: &str) -> bool {
        if let Ok(paths) = std::env::var("PATH") {
            for dir in std::env::split_paths(&paths) {
                if dir.join(name).exists() { return true; }
            }
        }
        false
    }
    if on_path("officecli") || on_path("officecli.exe") { return true; }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if dir.join("officecli").exists() || dir.join("officecli.exe").exists() { return true; }
        }
    }
    PathBuf::from("officecli").exists() || PathBuf::from("officecli.exe").exists()
}

#[derive(Debug, Clone, PartialEq)]
enum Block {
    Heading1(String),
    Heading2(String),
    Heading3(String),
    Paragraph(String),
    Quote(String),
    Bullet(String),
    /// Inline image captured from the app (already base64-decoded bytes).
    /// `is_jpeg` distinguishes a JPEG that PDF can embed directly via
    /// `/DCTDecode` from a PNG. OOXML (docx/pptx) embeds PNG parts only, so
    /// JPEG blocks are filtered out there.
    Image { png: Vec<u8>, alt: String, caption: String, is_jpeg: bool },
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\u{9}' | '\u{a}' | '\u{d}' | '\u{20}'..='\u{d7ff}' |
            '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}' => out.push(c),
            _ => {}
        }
    }
    out
}

fn html_unescape(s: &str) -> String {
    s.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&nbsp;", " ")
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c { '<' => in_tag = true, '>' => in_tag = false, _ => { if !in_tag { out.push(c); } } }
    }
    html_unescape(out.trim())
}
fn extract_blocks(input: &str) -> Vec<Block> {
    let trimmed = input.trim();
    if trimmed.is_empty() { return vec![Block::Paragraph(String::new())]; }
    let mut text = trimmed.to_string();
    if trimmed.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if let Some(html) = v.get("html").and_then(|x| x.as_str()) { text = html.to_string(); }
            else if let Some(t) = v.get("text").and_then(|x| x.as_str()) { text = t.to_string(); }
            else if let Some(c) = v.get("content").and_then(|x| x.as_str()) { text = c.to_string(); }
        }
    }
    let mut blocks: Vec<Block> = Vec::new();
    if text.contains('<') && text.contains('>') {
        // A bare `<img>` is paired with the `<figcaption>` that follows it. Any
        // other block in between means the image stands alone, so it is flushed
        // first to keep document order intact.
        let mut pending_image: Option<(Vec<u8>, String, bool)> = None;
        for chunk in split_html_blocks(&text) {
            let lower = chunk.to_lowercase();
            if lower.starts_with("<img") {
                flush_pending_image(&mut pending_image, &mut blocks);
                if let Some((png, alt, is_jpeg)) = image_from_tag(&chunk) {
                    pending_image = Some((png, alt, is_jpeg));
                }
                continue;
            }
            if lower.starts_with("<figcaption") {
                let caption = strip_tags(&chunk);
                match pending_image.take() {
                    Some((png, alt, is_jpeg)) => blocks.push(Block::Image { png, alt, caption, is_jpeg }),
                    None => {
                        if !caption.is_empty() {
                            blocks.push(Block::Quote(caption));
                        }
                    }
                }
                continue;
            }
            flush_pending_image(&mut pending_image, &mut blocks);
            if lower.starts_with("<figure") {
                push_figure_blocks(&chunk, &mut blocks);
            } else if lower.starts_with("<h1") { blocks.push(Block::Heading1(strip_tags(&chunk))); }
            else if lower.starts_with("<h2") { blocks.push(Block::Heading2(strip_tags(&chunk))); }
            else if lower.starts_with("<h3") { blocks.push(Block::Heading3(strip_tags(&chunk))); }
            else if lower.starts_with("<blockquote") { blocks.push(Block::Quote(strip_tags(&chunk))); }
            else if lower.starts_with("<li") { blocks.push(Block::Bullet(strip_tags(&chunk))); }
            else if lower.starts_with("<p") || lower.starts_with("<div") { let t = strip_tags(&chunk); if !t.is_empty() { blocks.push(Block::Paragraph(t)); } }
            else { let t = strip_tags(&chunk); if !t.is_empty() { blocks.push(Block::Paragraph(t)); } }
        }
        // A screenshot that closes the document has no figcaption to follow it.
        flush_pending_image(&mut pending_image, &mut blocks);
        if blocks.is_empty() { blocks.push(Block::Paragraph(strip_tags(&text))); }
        return blocks;
    }
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() { continue; }
        if let Some(rest) = line.strip_prefix("# ") { blocks.push(Block::Heading1(rest.trim().to_string())); }
        else if let Some(rest) = line.strip_prefix("## ") { blocks.push(Block::Heading2(rest.trim().to_string())); }
        else if let Some(rest) = line.strip_prefix("### ") { blocks.push(Block::Heading3(rest.trim().to_string())); }
        else if line.starts_with('>') { blocks.push(Block::Quote(line.trim_start_matches('>').trim().to_string())); }
        else if line.starts_with("- ") || line.starts_with("* ") { blocks.push(Block::Bullet(line[2..].trim().to_string())); }
        else { blocks.push(Block::Paragraph(line.to_string())); }
    }
    if blocks.is_empty() { blocks.push(Block::Paragraph(text)); }
    blocks
}

pub(crate) fn document_word_count(html: &str) -> usize {
    extract_blocks(html)
        .iter()
        .map(|block| match block {
            Block::Heading1(text)
            | Block::Heading2(text)
            | Block::Heading3(text)
            | Block::Paragraph(text)
            | Block::Quote(text)
            | Block::Bullet(text) => text.split_whitespace().count(),
            Block::Image { alt, caption, .. } => {
                alt.split_whitespace().count() + caption.split_whitespace().count()
            }
        })
        .sum()
}

/// Lowercase ASCII letters only, leaving every other byte as-is so the result
/// has the same byte length and offsets as `text`.
///
/// Used to search case-insensitively: callers slice the *original* string at
/// offsets found here, so a length-changing lowercase (e.g. `İ` → `i̇`) would
/// shift the match, lose trailing text or split a UTF-8 char boundary.
fn ascii_lowercase_mirror(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for byte in text.bytes() {
        out.push(byte.to_ascii_lowercase());
    }
    out
}

/// Byte offset of the first case-insensitive `needle` in `haystack`.
/// `needle` must be lowercase ASCII; `mirror` is `ascii_lowercase_mirror(haystack)`.
fn find_ascii_case_insensitive(mirror: &[u8], needle: &str) -> Option<usize> {
    let needle = needle.as_bytes();
    if needle.is_empty() || needle.len() > mirror.len() {
        return None;
    }
    mirror
        .windows(needle.len())
        .position(|window| window == needle)
}

fn split_html_blocks(html: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut rest = html.trim();
    // Case-insensitive scan over a length-preserving ASCII mirror of the whole
    // document (built once) instead of lowercasing the whole tail per block.
    // Offsets index both strings identically. Pushes are delayed until `rest`
    // is re-borrowed below, so the mirror cannot share a borrow with a push.
    let mirror = ascii_lowercase_mirror(rest);
    // Start of `rest` within `mirror`; `rest` is always a suffix of `html.trim()`.
    let mut base = 0usize;
    loop {
        let lt = match rest.find('<') { Some(i) => i, None => { if !rest.trim().is_empty() { chunks.push(rest.to_string()); } break; } };
        let text_len = lt;
        if lt > 0 && !rest[..lt].trim().is_empty() { chunks.push(rest[..lt].to_string()); }
        rest = &rest[lt..];
        base += text_len;
        let tag_open_end = match rest.find('>') { Some(i) => i, None => break };
        let tag_name: String = rest[1..tag_open_end].split_whitespace().next().unwrap_or("").trim_end_matches('/').to_lowercase();
        let block_tags = ["h1", "h2", "h3", "p", "li", "blockquote", "div", "ul", "ol", "figure", "figcaption", "img"];
        if !block_tags.contains(&tag_name.as_str()) { base += tag_open_end + 1; rest = &rest[tag_open_end + 1..]; continue; }
        // `<img>` is a void element and is captured whole as its own chunk.
        if tag_name == "img" {
            chunks.push(rest[..tag_open_end + 1].to_string());
            base += tag_open_end + 1;
            rest = &rest[tag_open_end + 1..];
            continue;
        }
        let close = format!("</{}", tag_name);
        if let Some(ci) = find_ascii_case_insensitive(&mirror[base..], &close) {
            let close_end = rest[ci..].find('>').map(|i| ci + i + 1).unwrap_or(rest.len());
            if tag_name == "ul" || tag_name == "ol" {
                let inner = &rest[tag_open_end + 1..ci];
                for li in inner.split("<li") {
                    let li_text = li.split_once('>').map(|(_, rest)| rest).unwrap_or(li);
                    let cleaned = li_text.split("</li").next().unwrap_or(li_text);
                    if !cleaned.trim().is_empty() { chunks.push(format!("<li>{}</li>", cleaned)); }
                }
            } else { chunks.push(rest[..close_end].to_string()); }
            base += close_end;
            rest = &rest[close_end..];
        } else { chunks.push(rest.to_string()); break; }
    }
    chunks
}

/// Flush a screenshot that was not followed by a `<figcaption>`.
fn flush_pending_image(pending: &mut Option<(Vec<u8>, String, bool)>, blocks: &mut Vec<Block>) {
    if let Some((png, alt, is_jpeg)) = pending.take() {
        blocks.push(Block::Image { png, alt, caption: String::new(), is_jpeg });
    }
}

/// Read one quoted attribute from a single HTML start tag. Scans every
/// attribute with a name boundary so `alt` is found after `src`, and so a
/// `srcset` never satisfies a request for `src`.
fn attribute_value<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    loop {
        let at = rest.find(name)?;
        let before = rest[..at].chars().next_back();
        let after = &rest[at + name.len()..];
        if before.map_or(true, |c| c.is_ascii_whitespace()) {
            let value = after.trim_start();
            if let Some(value) = value.strip_prefix('=') {
                let value = value.trim_start();
                let quote = value.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
                return value[1..].split_once(quote).map(|(value, _)| value);
            }
        }
        rest = after;
    }
}

/// Decode an image carried inline in an
/// `<img src="data:image/png;base64,…">` or `data:image/jpeg;base64,…` tag.
/// Returns `None` for remote or non-image sources so nothing is fetched.
/// The bool is `true` for JPEG, `false` for PNG.
fn image_from_tag(tag: &str) -> Option<(Vec<u8>, String, bool)> {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine as _;
    const PNG_PREFIX: &str = "data:image/png;base64,";
    const JPEG_PREFIX: &str = "data:image/jpeg;base64,";
    const JPG_PREFIX: &str = "data:image/jpg;base64,";
    let source = attribute_value(tag, "src")?.trim();
    let (payload, is_jpeg) = if let Some(p) = source.strip_prefix(PNG_PREFIX) {
        (p, false)
    } else if let Some(p) = source.strip_prefix(JPEG_PREFIX) {
        (p, true)
    } else if let Some(p) = source.strip_prefix(JPG_PREFIX) {
        (p, true)
    } else {
        return None;
    };
    let bytes = STANDARD.decode(payload).ok()?;
    if is_jpeg {
        if !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            return None;
        }
    } else if !bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) {
        return None;
    }
    let alt = attribute_value(tag, "alt")
        .map(|alt| html_unescape(alt.trim()))
        .unwrap_or_default();
    Some((bytes, alt, is_jpeg))
}

/// Flatten one `<figure>…</figure>` block into an image block plus its caption.
fn push_figure_blocks(figure: &str, blocks: &mut Vec<Block>) {
    let lower = figure.to_lowercase();
    let tag_start = figure.find("<img").map(|at| &figure[at..]).unwrap_or_default();
    let tag_end = tag_start.find('>').map_or(tag_start.len(), |end| end + 1);
    let caption = lower.find("<figcaption").and_then(|at| {
        let inner = &figure[at..];
        let open_end = inner.find('>')? + 1;
        let close = inner.to_lowercase().find("</figcaption>")?;
        Some(strip_tags(&inner[open_end..close]))
    });
    match image_from_tag(&tag_start[..tag_end]) {
        Some((png, alt, is_jpeg)) => blocks.push(Block::Image {
            png,
            alt,
            caption: caption.unwrap_or_default(),
            is_jpeg,
        }),
        None => {
            if let Some(caption) = caption.filter(|caption| !caption.is_empty()) {
                blocks.push(Block::Quote(caption));
            }
        }
    }
}
const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/></Types>"#;
const RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/></Relationships>"#;
const DOCUMENT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/></Relationships>"#;
const NUMBERING_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#;
fn styles_xml() -> String {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/><w:color w:val="000000"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/><w:pPr><w:spacing w:after="160" w:line="480" w:lineRule="auto"/></w:pPr><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:sz w:val="24"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/><w:basedOn w:val="Normal"/><w:qFormat/><w:pPr><w:spacing w:after="240"/></w:pPr><w:rPr><w:rFonts w:ascii="Georgia" w:hAnsi="Georgia"/><w:b/><w:sz w:val="40"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="360" w:after="120"/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:rFonts w:ascii="Georgia" w:hAnsi="Georgia"/><w:b/><w:sz w:val="32"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="280" w:after="80"/><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:rFonts w:ascii="Georgia" w:hAnsi="Georgia"/><w:b/><w:sz w:val="28"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="240" w:after="80"/><w:outlineLvl w:val="2"/></w:pPr><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:b/><w:i/><w:sz w:val="26"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Quote"><w:name w:val="Quote"/><w:basedOn w:val="Normal"/><w:qFormat/><w:pPr><w:ind w:left="720" w:right="720"/><w:spacing w:after="160"/></w:pPr><w:rPr><w:i/><w:color w:val="444444"/></w:rPr></w:style></w:styles>"#.to_string()
}
fn core_props_xml(title: &str) -> String {
    format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{}</dc:title><dc:creator>Apsis</dc:creator></cp:coreProperties>"#, xml_escape(title))
}

/// Pixel size of a PNG, read from its IHDR chunk (`bytes 16..24`, big-endian).
fn png_dimensions(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || !png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) {
        return None;
    }
    let width = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let height = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    (width > 0 && height > 0).then_some((width, height))
}

/// One `<w:drawing>` inline picture. EMUs are 914400 per inch; the picture is
/// fitted to 5.5in wide (inside 1in page margins) and its aspect ratio is kept.
fn inline_picture_xml(relationship_id: u32, image_id: u32, png: &[u8], alt: &str) -> String {
    const MAX_EMU: u64 = 5_032_500; // 5.5in
    let (width_px, height_px) = png_dimensions(png).unwrap_or((960, 540));
    let width_px = u64::from(width_px);
    let height_px = u64::from(height_px);
    let cx = MAX_EMU.min(width_px * 9_525);
    let cy = (cx * height_px / width_px).max(1);
    let alt = xml_escape(alt);
    format!(
        r#"<w:p><w:pPr><w:spacing w:before="120" w:after="120"/><w:jc w:val="center"/></w:pPr><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="{image_id}" name="Picture {image_id}" descr="{alt}"/><wp:cNvGraphicFramePr><a:graphicFrameLocks xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" noChangeAspect="1"/></wp:cNvGraphicFramePr><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:nvPicPr><pic:cNvPr id="{image_id}" name="image{image_id}.png" descr="{alt}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId{relationship_id}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#
    )
}

/// Images in write order. Relationship ids are `index + 3`: the document part
/// already spends `rId1` on styles and `rId2` on numbering, and
/// `docx_document_rels` allocates image relationships from the same base.
fn embedded_images(blocks: &[Block]) -> Vec<&Block> {
    // OOXML media parts are PNG; JPEG blocks are PDF-only. Keep the filter in
    // sync with `document_xml`'s drawing branch so image numbering matches.
    blocks
        .iter()
        .filter(|block| matches!(block, Block::Image { is_jpeg: false, .. }))
        .collect()
}

fn document_xml(title: &str, blocks: &[Block]) -> String {
    let mut body = String::new();
    body.push_str(&format!(r#"<w:p><w:pPr><w:pStyle w:val="Title"/></w:pPr><w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#, xml_escape(title)));
    let blocks = match blocks {
        // The title paragraph already carries the document title, so a leading
        // duplicate H1 is dropped. It can only ever be a heading, never an
        // image, so image relationship numbering is unaffected.
        [Block::Heading1(heading), rest @ ..] if heading.trim() == title.trim() => rest,
        _ => blocks,
    };
    // Picture order matches `embedded_images`/`docx_document_rels`, which both
    // index every image block in this same, already-trimmed slice.
    let mut image_number = 0u32;
    for block in blocks {
        match block {
            Block::Heading1(t) => { body.push_str(&format!(r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#, xml_escape(t))); }
            Block::Heading2(t) => { body.push_str(&format!(r#"<w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#, xml_escape(t))); }
            Block::Heading3(t) => { body.push_str(&format!(r#"<w:p><w:pPr><w:pStyle w:val="Heading3"/></w:pPr><w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#, xml_escape(t))); }
            Block::Quote(t) => { body.push_str(&format!(r#"<w:p><w:pPr><w:pStyle w:val="Quote"/></w:pPr><w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#, xml_escape(t))); }
            Block::Bullet(t) => { body.push_str(&format!(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#, xml_escape(t))); }
            Block::Paragraph(t) => { if t.is_empty() { body.push_str(r#"<w:p/>"#); } else { body.push_str(&format!(r#"<w:p><w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#, xml_escape(t))); } }
            Block::Image { png, alt, caption, is_jpeg } => {
                if *is_jpeg {
                    // A JPEG has no PNG media part in docx; keep its text
                    // reachable as a quote paragraph instead of a broken drawing.
                    let label = if !caption.trim().is_empty() { caption.trim() } else { alt.trim() };
                    if !label.is_empty() {
                        body.push_str(&format!(r#"<w:p><w:pPr><w:pStyle w:val="Quote"/></w:pPr><w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#, xml_escape(label)));
                    }
                } else {
                    image_number += 1;
                    body.push_str(&inline_picture_xml(image_number + 2, image_number, png, alt));
                    if !caption.trim().is_empty() {
                        body.push_str(&format!(r#"<w:p><w:pPr><w:spacing w:after="240"/><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:i/><w:color w:val="444444"/><w:sz w:val="20"/></w:rPr><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#, xml_escape(caption.trim())));
                    }
                }
            }
        }
    }
    format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><w:body>{}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#, body)
}
fn blocks_to_markdown(title: &str, blocks: &[Block]) -> String {
    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", title));
    for block in blocks {
        match block {
            Block::Heading1(t) => out.push_str(&format!("# {}\n\n", t)),
            Block::Heading2(t) => out.push_str(&format!("## {}\n\n", t)),
            Block::Heading3(t) => out.push_str(&format!("### {}\n\n", t)),
            Block::Quote(t) => out.push_str(&format!("> {}\n\n", t)),
            Block::Bullet(t) => out.push_str(&format!("- {}\n", t)),
            Block::Paragraph(t) => { if !t.is_empty() { out.push_str(&format!("{}\n\n", t)); } else { out.push('\n'); } }
            Block::Image { png, alt, caption, is_jpeg } => {
                // Only a real, embeddable image reaches Markdown; a placeholder
                // block would otherwise print a broken image link. The mime
                // follows the bytes so a JPEG never advertises itself as PNG.
                if png.is_empty() {
                    if !alt.trim().is_empty() {
                        out.push_str(&format!("*{}*\n\n", alt.trim()));
                    }
                    continue;
                }
                use base64::engine::general_purpose::STANDARD;
                use base64::Engine as _;
                let mime = if *is_jpeg { "jpeg" } else { "png" };
                out.push_str(&format!("![{}](data:image/{};base64,{})\n\n", alt, mime, STANDARD.encode(png)));
                if !caption.trim().is_empty() {
                    out.push_str(&format!("{}\n\n", caption.trim()));
                }
            }
        }
    }
    out
}

fn docx_content_types(images: usize) -> String {
    let mut xml = CONTENT_TYPES.replace("</Types>", "");
    if images > 0 {
        xml.push_str(r#"<Default Extension="png" ContentType="image/png"/>"#);
    }
    xml.push_str("</Types>");
    xml
}

fn docx_document_rels(images: usize) -> String {
    let mut xml = DOCUMENT_RELS.replace("</Relationships>", "");
    for index in 1..=images {
        let relationship = index + 2;
        xml.push_str(&format!(r#"<Relationship Id="rId{relationship}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image{index}.png"/>"#));
    }
    xml.push_str("</Relationships>");
    xml
}

pub fn export_doc_to_docx_bytes(title: &str, html_or_markdown: &str) -> Result<Vec<u8>, String> {
    let blocks = extract_blocks(html_or_markdown);
    let doc = document_xml(title, &blocks);
    let images = embedded_images(&blocks);
    let cursor = Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(cursor);
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("[Content_Types].xml", options).map_err(|e| e.to_string())?;
    zip.write_all(docx_content_types(images.len()).as_bytes()).map_err(|e| e.to_string())?;
    zip.start_file("_rels/.rels", options).map_err(|e| e.to_string())?;
    zip.write_all(RELS.as_bytes()).map_err(|e| e.to_string())?;
    zip.start_file("word/_rels/document.xml.rels", options).map_err(|e| e.to_string())?;
    zip.write_all(docx_document_rels(images.len()).as_bytes()).map_err(|e| e.to_string())?;
    zip.start_file("word/styles.xml", options).map_err(|e| e.to_string())?;
    zip.write_all(styles_xml().as_bytes()).map_err(|e| e.to_string())?;
    zip.start_file("word/numbering.xml", options).map_err(|e| e.to_string())?;
    zip.write_all(NUMBERING_XML.as_bytes()).map_err(|e| e.to_string())?;
    zip.start_file("docProps/core.xml", options).map_err(|e| e.to_string())?;
    zip.write_all(core_props_xml(title).as_bytes()).map_err(|e| e.to_string())?;
    zip.start_file("word/document.xml", options).map_err(|e| e.to_string())?;
    zip.write_all(doc.as_bytes()).map_err(|e| e.to_string())?;
    for (index, block) in images.iter().enumerate() {
        let Block::Image { png, .. } = block else { continue };
        zip.start_file(format!("word/media/image{}.png", index + 1), options).map_err(|e| e.to_string())?;
        zip.write_all(png).map_err(|e| e.to_string())?;
    }
    Ok(zip.finish().map_err(|e| e.to_string())?.into_inner())
}
fn sanitize_filename(title: &str) -> String {
    let mut raw = String::new();
    for c in title.chars() { if c.is_alphanumeric() || c == '-' || c == '_' { raw.push(c); } else { raw.push('-'); } }
    let mut out = String::with_capacity(raw.len());
    let mut last_dash = false;
    for c in raw.chars() { if c == '-' { if !last_dash { out.push('-'); } last_dash = true; } else { out.push(c); last_dash = false; } }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() { "document".to_string() } else { trimmed }
}
fn default_export_dir() -> PathBuf {
    if std::env::var("APP_QA_MODE").map(|v| v == "1").unwrap_or(false) { return std::env::temp_dir(); }
    if let Ok(profile) = std::env::var("USERPROFILE") { if !profile.trim().is_empty() { let d = PathBuf::from(profile).join("Downloads"); if d.exists() { return d; } } }
    if let Ok(home) = std::env::var("HOME") { if !home.trim().is_empty() { let d = PathBuf::from(home).join("Downloads"); if d.exists() { return d; } } }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty()) {
        return PathBuf::from(local).join("kotoba").join("exports");
    }
    std::env::temp_dir()
}

/// Never overwrite an existing user file: same-title exports become
/// `Title (1).ext`, `Title (2).ext`, and so on.
fn deduplicate_export_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("export");
    let ext = path.extension().and_then(|s| s.to_str()).filter(|ext| !ext.is_empty());
    for n in 1..=9999u32 {
        let file_name = match ext {
            Some(ext) => format!("{stem} ({n}).{ext}"),
            None => format!("{stem} ({n})"),
        };
        let candidate = parent.join(file_name);
        if !candidate.exists() {
            return candidate;
        }
    }
    let fallback = match ext {
        Some(ext) => format!("{stem}-{}.{ext}", uuid::Uuid::new_v4().simple()),
        None => format!("{stem}-{}", uuid::Uuid::new_v4().simple()),
    };
    parent.join(fallback)
}
// ---------------------------------------------------------------------------
// M3: Slides (.pptx), Sheets (.xlsx/.csv), Design/Whiteboard raw (.svg/.html)
// ---------------------------------------------------------------------------

fn zip_write_all(files: Vec<(String, String)>) -> Result<Vec<u8>, String> {
    let cursor = Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(cursor);
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, content) in files {
        zip.start_file(name.as_str(), options).map_err(|e| e.to_string())?;
        zip.write_all(content.as_bytes()).map_err(|e| e.to_string())?;
    }
    Ok(zip.finish().map_err(|e| e.to_string())?.into_inner())
}

fn zip_write_bytes(files: Vec<(String, Vec<u8>)>) -> Result<Vec<u8>, String> {
    let cursor = Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(cursor);
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, content) in files {
        zip.start_file(name.as_str(), options).map_err(|e| e.to_string())?;
        zip.write_all(&content).map_err(|e| e.to_string())?;
    }
    Ok(zip.finish().map_err(|e| e.to_string())?.into_inner())
}

fn json_string(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Null | serde_json::Value::Array(_) | serde_json::Value::Object(_) => String::new(),
    }
}

fn html_text_lines(html: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for chunk in split_html_blocks(html) {
        let t = strip_tags(&chunk);
        if !t.trim().is_empty() {
            out.push(t.trim().to_string());
        }
    }
    if out.is_empty() {
        let t = strip_tags(html);
        if !t.trim().is_empty() {
            out.push(t.trim().to_string());
        }
    }
    out
}

#[derive(Default)]
struct ExportSlide {
    title: String,
    kicker: String,
    subtitle: String,
    stat: String,
    stat_label: String,
    bullets: Vec<String>,
    notes: String,
    /// Inline images in source order: (bytes, alt, is_jpeg). PPTX writes the
    /// PNG subset to `ppt/media/`; PDF may also embed JPEGs directly.
    images: Vec<(Vec<u8>, String, bool)>,
}

/// Every `<img …>` in `html` decoded via [`image_from_tag`], in order.
fn slide_images_from_html(html: &str) -> Vec<(Vec<u8>, String, bool)> {
    let mut out = Vec::new();
    let mirror = ascii_lowercase_mirror(html);
    let mut base = 0usize;
    loop {
        let Some(at) = find_ascii_case_insensitive(&mirror[base..], "<img") else { break };
        let start = base + at;
        let Some(gt) = html[start..].find('>') else { break };
        let tag = &html[start..start + gt + 1];
        if let Some(img) = image_from_tag(tag) {
            out.push(img);
        }
        base = start + gt + 1;
        if base >= html.len() { break; }
    }
    out
}

/// A bare `data:image/…;base64,…` string from an image field, if present.
fn slide_image_from_data_uri(source: &str) -> Option<(Vec<u8>, String, bool)> {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine as _;
    let source = source.trim();
    let (payload, is_jpeg) = if let Some(p) = source.strip_prefix("data:image/png;base64,") {
        (p, false)
    } else if let Some(p) = source.strip_prefix("data:image/jpeg;base64,") {
        (p, true)
    } else if let Some(p) = source.strip_prefix("data:image/jpg;base64,") {
        (p, true)
    } else {
        return None;
    };
    let bytes = STANDARD.decode(payload).ok()?;
    if is_jpeg && !bytes.starts_with(&[0xff, 0xd8, 0xff]) { return None; }
    if !is_jpeg && !bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) { return None; }
    Some((bytes, String::new(), is_jpeg))
}

/// Images carried by one slide object: every `<img>` in its `html`, plus any
/// bare data-URI in image-ish fields (`image`, `image_src`, `src`, …) and
/// any `images` array entries. Order is html first, then image fields.
fn slide_images(s: &serde_json::Value) -> Vec<(Vec<u8>, String, bool)> {
    let mut out: Vec<(Vec<u8>, String, bool)> = Vec::new();
    if let Some(html) = s.get("html").and_then(|x| x.as_str()) {
        out.extend(slide_images_from_html(html));
    }
    if let Some(content) = s.get("content").and_then(|x| x.as_str()) {
        if content.contains("data:image/") || content.to_lowercase().contains("<img") {
            out.extend(slide_images_from_html(content));
        }
    }
    for key in ["image", "image_src", "src", "picture"] {
        if let Some(src) = s.get(key).and_then(|x| x.as_str()) {
            let t = src.trim();
            if t.to_lowercase().contains("<img") {
                out.extend(slide_images_from_html(t));
            } else if let Some(img) = slide_image_from_data_uri(t) {
                out.push(img);
            }
        }
    }
    if let Some(images) = s.get("images").and_then(|x| x.as_array()) {
        for entry in images {
            if let Some(text) = entry.as_str() {
                let t = text.trim();
                if t.to_lowercase().contains("<img") {
                    out.extend(slide_images_from_html(t));
                } else if let Some(img) = slide_image_from_data_uri(t) {
                    out.push(img);
                }
            }
        }
    }
    out
}

fn parse_slides(title: &str, content_json: &str) -> Vec<ExportSlide> {
    let trimmed = content_json.trim();
    if trimmed.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if let Some(slides) = v.get("slides").and_then(|x| x.as_array()) {
                if !slides.is_empty() {
                    let mut out = Vec::new();
                    for (i, s) in slides.iter().enumerate() {
                        let t = s.get("title").map(json_string).unwrap_or_default();
                        let title_s = if t.trim().is_empty() {
                            format!("Slide {}", i + 1)
                        } else {
                            t
                        };
                        let field = |key| s.get(key).map(json_string).unwrap_or_default();
                        let mut bullets: Vec<String> = Vec::new();
                        match s.get("bullets") {
                            Some(serde_json::Value::Array(arr)) => {
                                for b in arr {
                                    let text = json_string(b);
                                    if !text.trim().is_empty() {
                                        bullets.push(text.trim().to_string());
                                    }
                                }
                            }
                            Some(serde_json::Value::String(txt)) => {
                                for line in txt.lines() {
                                    let line =
                                        line.trim().trim_start_matches(['-', '*', '•']).trim();
                                    if !line.is_empty() {
                                        bullets.push(line.to_string());
                                    }
                                }
                            }
                            _ => {}
                        }
                        if bullets.is_empty() && s["generated_html"] != true {
                            if let Some(html) = s.get("html").and_then(|x| x.as_str()) {
                                bullets = html_text_lines(html);
                            }
                        }
                        out.push(ExportSlide {
                            title: title_s,
                            kicker: field("kicker"),
                            subtitle: field("subtitle"),
                            stat: field("stat"),
                            stat_label: field("stat_label"),
                            notes: field("notes"),
                            bullets,
                            images: slide_images(s),
                        });
                    }
                    return out;
                }
            }
            if let Some(html) = v.get("html").and_then(|x| x.as_str()) {
                let lines = html_text_lines(html);
                let (slide_title, bullets) = if lines.is_empty() {
                    (title.to_string(), vec![html.to_string()])
                } else {
                    (title.to_string(), lines)
                };
                return vec![ExportSlide {
                    title: slide_title,
                    images: slide_images_from_html(html),
                    bullets,
                    ..Default::default()
                }];
            }
            if let Some(txt) = v
                .get("content")
                .and_then(|x| x.as_str())
                .or_else(|| v.get("text").and_then(|x| x.as_str()))
            {
                let bullets: Vec<String> = txt
                    .lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect();
                return vec![ExportSlide {
                    title: title.to_string(),
                    bullets: if bullets.is_empty() {
                        vec![txt.to_string()]
                    } else {
                        bullets
                    },
                    ..Default::default()
                }];
            }
        }
    }
    // plain text / HTML fallback
    let blocks = extract_blocks(content_json);
    let mut slide_title = title.to_string();
    let mut bullets: Vec<String> = Vec::new();
    let mut slide_images_found: Vec<(Vec<u8>, String, bool)> = Vec::new();
    for b in &blocks {
        match b {
            Block::Heading1(t) => {
                if slide_title == title && bullets.is_empty() {
                    slide_title = t.clone();
                    continue;
                }
                bullets.push(t.clone());
            }
            Block::Heading2(t) | Block::Heading3(t) => bullets.push(t.clone()),
            Block::Paragraph(t) | Block::Bullet(t) | Block::Quote(t) => {
                if !t.trim().is_empty() {
                    bullets.push(t.trim().to_string());
                }
            }
            Block::Image { png, caption, alt, is_jpeg } => {
                slide_images_found.push((png.clone(), alt.clone(), *is_jpeg));
                let label = if !caption.trim().is_empty() { caption } else { alt };
                if !label.trim().is_empty() {
                    bullets.push(label.trim().to_string());
                }
            }
        }
    }
    if bullets.is_empty() {
        bullets.push(" ".to_string());
    }
    vec![ExportSlide {
        title: slide_title,
        images: slide_images_found,
        bullets,
        ..Default::default()
    }]
}

fn pptx_content_types(slides: &[ExportSlide]) -> String {
    let mut s = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/><Override PartName="/ppt/slideMasters/slideMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"/><Override PartName="/ppt/slideLayouts/slideLayout1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"/><Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>"#);
    if slides.iter().any(|slide| slide.images.iter().any(|(_, _, is_jpeg)| !*is_jpeg)) {
        s.push_str(r#"<Default Extension="png" ContentType="image/png"/>"#);
    }
    if slides.iter().any(|slide| !slide.notes.trim().is_empty()) {
        s.push_str(r#"<Override PartName="/ppt/notesMasters/notesMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.notesMaster+xml"/>"#);
    }
    for (index, slide) in slides.iter().enumerate() {
        let i = index + 1;
        s.push_str(&format!(r#"<Override PartName="/ppt/slides/slide{}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>"#, i));
        if !slide.notes.trim().is_empty() {
            s.push_str(&format!(r#"<Override PartName="/ppt/notesSlides/notesSlide{i}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml"/>"#));
        }
    }
    s.push_str("</Types>");
    s
}

fn pptx_presentation_xml(n_slides: usize, has_notes: bool) -> String {
    let mut s = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><p:presentation xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst>"#);
    if has_notes {
        s = s.replace("<p:sldIdLst>", r#"<p:notesMasterIdLst><p:notesMasterId r:id="rIdNotes"/></p:notesMasterIdLst><p:sldIdLst>"#);
    }
    for i in 1..=n_slides {
        s.push_str(&format!(r#"<p:sldId id="{}" r:id="rId{}"/>"#, 255 + i, i + 1));
    }
    s.push_str(r#"</p:sldIdLst><p:sldSz cx="12192000" cy="6858000" type="screen16x9"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#);
    s
}

fn pptx_presentation_rels(n_slides: usize, has_notes: bool) -> String {
    let mut s = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="slideMasters/slideMaster1.xml"/>"#);
    if has_notes {
        s.push_str(r#"<Relationship Id="rIdNotes" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesMaster" Target="notesMasters/notesMaster1.xml"/>"#);
    }
    for i in 1..=n_slides {
        s.push_str(&format!(r#"<Relationship Id="rId{}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide{}.xml"/>"#, i + 1, i));
    }
    s.push_str("</Relationships>");
    s
}

const PPTX_ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/></Relationships>"#;

fn pptx_slide_master_xml() -> String {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><p:sldMaster xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:bg><p:bgPr><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill><a:effectLst/></p:bgPr></p:bg><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr gmLOff="0" gmLOff="0"/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr><p:sp><p:nvSpPr><p:cNvPr id="2" name="Title Placeholder 1"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr><a:noFill/><a:ln><a:noFill/></a:ln></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang="en-US"/></a:p></p:txBody></p:sp><p:sp><p:nvSpPr><p:cNvPr id="3" name="Text Placeholder 2"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr><p:spPr><a:noFill/><a:ln><a:noFill/></a:ln></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang="en-US"/></a:p></p:txBody></p:sp></p:spTree></p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/><p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst><p:txStyles><p:titleStyle><a:lvl1pPr algn="l"><a:defRPr sz="3200"/></a:lvl1pPr></p:titleStyle><p:bodyStyle><a:lvl1pPr algn="l"><a:defRPr sz="1800"/></a:lvl1pPr></p:bodyStyle><p:otherStyle><a:defPPr/></p:otherStyle></p:txStyles></p:sldMaster>"#.to_string()
}

const PPTX_SLIDE_MASTER_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="../theme/theme1.xml"/></Relationships>"#;

fn pptx_slide_layout_xml() -> String {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><p:sldLayout xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" type="blank" preserve="1"><p:cSld name="Blank"><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr gmLOff="0" gmLOff="0"/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"#.to_string()
}

const PPTX_SLIDE_LAYOUT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="../slideMasters/slideMaster1.xml"/></Relationships>"#;

fn pptx_theme_xml() -> String {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Apsis Theme"><a:themeElements><a:clrScheme name="Apsis"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="1A1A1C"/></a:dk2><a:lt2><a:srgbClr val="F5F0E6"/></a:lt2><a:accent1><a:srgbClr val="E06C4A"/></a:accent1><a:accent2><a:srgbClr val="4EB89B"/></a:accent2><a:accent3><a:srgbClr val="4C78A8"/></a:accent3><a:accent4><a:srgbClr val="F2CF5B"/></a:accent4><a:accent5><a:srgbClr val="9D6BCE"/></a:accent5><a:accent6><a:srgbClr val="E4572E"/></a:accent6><a:hlink><a:srgbClr val="0563C1"/></a:hlink><a:folHlink><a:srgbClr val="954F72"/></a:folHlink></a:clrScheme><a:fontScheme name="Apsis Fonts"><a:majorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface="Calibri"/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface="Calibri"/></a:minorFont></a:fontScheme><a:fmtScheme name="Apsis Format"><a:fillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:fillStyleLst><a:lnStyleLst><a:ln w="9525"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="solid"/></a:ln><a:ln w="9525"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="solid"/></a:ln><a:ln w="9525"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="solid"/></a:ln></a:lnStyleLst><a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst><a:bgFillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#.to_string()
}

fn pptx_slide_xml(slide: &ExportSlide, pictures: &[(u32, u32, &[u8], &str)]) -> String {
    let mut s = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr gmLOff="0" gmLOff="0"/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>"#,
    );
    if !slide.kicker.trim().is_empty() {
        let kicker = pptx_paragraph(&slide.kicker.trim().to_uppercase(), 1400, "E06C4A", false);
        s.push_str(&pptx_text_box(
            6,
            "Kicker",
            "",
            (640000, 120000, 10912000, 240000),
            &kicker,
        ));
    }
    let title = pptx_paragraph(&slide.title, 3600, "10111A", false);
    s.push_str(&pptx_text_box(
        2,
        "Title",
        "",
        (640000, 390000, 10912000, 1140000),
        &title,
    ));
    let mut top = 1580000;
    if !slide.subtitle.trim().is_empty() {
        let subtitle = pptx_paragraph(&slide.subtitle, 2200, "46546D", false);
        s.push_str(&pptx_text_box(
            3,
            "Subtitle",
            "",
            (640000, top, 10912000, 850000),
            &subtitle,
        ));
        top += 890000;
    }
    if !slide.stat.trim().is_empty() {
        let mut stat = pptx_paragraph(&slide.stat, 3600, "185A85", false);
        if !slide.stat_label.trim().is_empty() {
            stat.push_str(&pptx_paragraph(&slide.stat_label, 1700, "46546D", false));
        }
        s.push_str(&pptx_text_box(
            4,
            "Headline statistic",
            "",
            (640000, top, 10912000, 1200000),
            &stat,
        ));
        top += 1260000;
    }
    if !slide.bullets.is_empty() {
        let bullets = slide
            .bullets
            .iter()
            .map(|b| pptx_paragraph(b, 2000, "10111A", true))
            .collect::<String>();
        // With an image on the slide, bullets shrink to the left column so
        // the picture on the right never overprints the text.
        let bullet_width = if pictures.is_empty() { 10912000 } else { 5600000 };
        let bullet_height = if pictures.is_empty() { 6350000 - top } else { 6350000 - top };
        s.push_str(&pptx_text_box(
            5,
            "Findings",
            "",
            (640000, top, bullet_width, bullet_height),
            &bullets,
        ));
    }
    for (index, (global, rel_id, png, alt)) in pictures.iter().enumerate() {
        s.push_str(&pptx_picture_xml(10 + index as u32, *global, *rel_id, png, alt));
    }
    s.push_str(r#"</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#);
    s
}

/// One DrawingML `<p:pic>` for a slide image. EMUs are 914400 per inch;
/// the picture sits in the right column (after the shrunken bullet box) and
/// keeps its aspect ratio, capped at 4.8M x 3.2M EMU (~5.25in x 3.5in).
fn pptx_picture_xml(shape_id: u32, global: u32, rel_id: u32, png: &[u8], alt: &str) -> String {
    const MAX_CX: u64 = 4_800_000;
    const MAX_CY: u64 = 3_200_000;
    const OFF_X: u64 = 6_600_000;
    const OFF_Y: u64 = 2_300_000;
    let (width_px, height_px) = png_dimensions(png).unwrap_or((400, 300));
    let width_px = u64::from(width_px);
    let height_px = u64::from(height_px);
    let mut cx = MAX_CX.min(width_px * 9_525);
    let mut cy = (cx * height_px / width_px).max(1);
    if cy > MAX_CY {
        cy = MAX_CY;
        cx = (cy * width_px / height_px).max(1);
    }
    let alt = xml_escape(alt);
    format!(
        r#"<p:pic><p:nvPicPr><p:cNvPr id="{shape_id}" name="Picture {global}" descr="{alt}"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId{rel_id}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="{OFF_X}" y="{OFF_Y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>"#
    )
}

fn pptx_paragraph(text: &str, size: u32, color: &str, bullet: bool) -> String {
    let properties = if bullet {
        r#"<a:pPr marL="342900" indent="-285750"><a:spcAft><a:spcPts val="600"/></a:spcAft><a:buChar char="•"/></a:pPr>"#
    } else {
        ""
    };
    format!(
        r#"<a:p>{properties}<a:r><a:rPr lang="en-US" sz="{size}"><a:solidFill><a:srgbClr val="{color}"/></a:solidFill></a:rPr><a:t>{}</a:t></a:r></a:p>"#,
        xml_escape(text)
    )
}

fn pptx_text_box(
    id: u32,
    name: &str,
    placeholder: &str,
    bounds: (u32, u32, u32, u32),
    paragraphs: &str,
) -> String {
    let (x, y, width, height) = bounds;
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr txBox="1"/><p:nvPr>{placeholder}</p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{width}" cy="{height}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln></p:spPr><p:txBody><a:bodyPr wrap="square"><a:normAutofit/></a:bodyPr><a:lstStyle/>{paragraphs}</p:txBody></p:sp>"#
    )
}

fn pptx_notes_xml(notes: Option<&str>) -> String {
    let tag = if notes.is_some() {
        "notes"
    } else {
        "notesMaster"
    };
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><p:{tag} xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>"#
    );
    xml.push_str(&pptx_text_box(
        2,
        "Slide Image",
        r#"<p:ph type="sldImg"/>"#,
        (640000, 600000, 5578000, 3137625),
        "<a:p/>",
    ));
    let paragraphs = notes
        .unwrap_or_default()
        .lines()
        .map(|line| pptx_paragraph(line, 1200, "10111A", false))
        .collect::<String>();
    xml.push_str(&pptx_text_box(
        3,
        "Speaker Notes",
        r#"<p:ph type="body" idx="1"/>"#,
        (640000, 4050000, 5578000, 4370000),
        if paragraphs.is_empty() {
            "<a:p/>"
        } else {
            &paragraphs
        },
    ));
    xml.push_str("</p:spTree></p:cSld>");
    if notes.is_some() {
        xml.push_str("<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>");
    } else {
        xml.push_str(r#"<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>"#);
    }
    xml.push_str(&format!("</p:{tag}>"));
    xml
}

const PPTX_SLIDE_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/></Relationships>"#;

pub fn export_slides_to_pptx_bytes(title: &str, content_json: &str) -> Result<Vec<u8>, String> {
    let slides = parse_slides(title, content_json);
    let n = slides.len();
    let has_notes = slides.iter().any(|slide| !slide.notes.trim().is_empty());
    let mut files: Vec<(String, String)> = Vec::new();
    files.push((
        "[Content_Types].xml".to_string(),
        pptx_content_types(&slides),
    ));
    files.push(("_rels/.rels".to_string(), PPTX_ROOT_RELS.to_string()));
    files.push((
        "ppt/presentation.xml".to_string(),
        pptx_presentation_xml(n, has_notes),
    ));
    files.push((
        "ppt/_rels/presentation.xml.rels".to_string(),
        pptx_presentation_rels(n, has_notes),
    ));
    files.push((
        "ppt/slideMasters/slideMaster1.xml".to_string(),
        pptx_slide_master_xml(),
    ));
    files.push((
        "ppt/slideMasters/_rels/slideMaster1.xml.rels".to_string(),
        PPTX_SLIDE_MASTER_RELS.to_string(),
    ));
    files.push((
        "ppt/slideLayouts/slideLayout1.xml".to_string(),
        pptx_slide_layout_xml(),
    ));
    files.push((
        "ppt/slideLayouts/_rels/slideLayout1.xml.rels".to_string(),
        PPTX_SLIDE_LAYOUT_RELS.to_string(),
    ));
    files.push(("ppt/theme/theme1.xml".to_string(), pptx_theme_xml()));
    if has_notes {
        files.push((
            "ppt/notesMasters/notesMaster1.xml".into(),
            pptx_notes_xml(None),
        ));
        files.push(("ppt/notesMasters/_rels/notesMaster1.xml.rels".into(), r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="../theme/theme1.xml"/></Relationships>"#.into()));
    }
    let mut media: Vec<(String, Vec<u8>)> = Vec::new();
    for (i, slide) in slides.iter().enumerate() {
        let idx = i + 1;
        let mut rels = PPTX_SLIDE_RELS.to_string();
        let mut next_rel_id = 2u32;
        if !slide.notes.trim().is_empty() {
            files.push((
                format!("ppt/notesSlides/notesSlide{idx}.xml"),
                pptx_notes_xml(Some(&slide.notes)),
            ));
            files.push((format!("ppt/notesSlides/_rels/notesSlide{idx}.xml.rels"), format!(r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesMaster" Target="../notesMasters/notesMaster1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="../slides/slide{idx}.xml"/></Relationships>"#)));
            rels = rels.replace("</Relationships>", &format!(r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide{idx}.xml"/></Relationships>"#));
            next_rel_id = 3;
        }
        let mut pictures: Vec<(u32, u32, &[u8], &str)> = Vec::new();
    for (bytes, alt, _) in slide.images.iter().filter(|(_, _, is_jpeg)| !*is_jpeg) {
            let global = media.len() + 1;
            media.push((format!("ppt/media/image{global}.png"), bytes.clone()));
            pictures.push((global as u32, next_rel_id, bytes, alt));
            rels = rels.replace(
                "</Relationships>",
                &format!(r#"<Relationship Id="rId{next_rel_id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image{global}.png"/></Relationships>"#),
            );
            next_rel_id += 1;
        }
        files.push((format!("ppt/slides/slide{idx}.xml"), pptx_slide_xml(slide, &pictures)));
        files.push((format!("ppt/slides/_rels/slide{idx}.xml.rels"), rels));
    }
    let mut all: Vec<(String, Vec<u8>)> = files.into_iter().map(|(name, text)| (name, text.into_bytes())).collect();
    all.extend(media);
    zip_write_bytes(all)
}

fn col_letter(idx: usize) -> String {
    let mut n = idx;
    let mut out: Vec<char> = Vec::new();
    loop {
        let rem = n % 26;
        out.push((b'A' + (rem as u8)) as char);
        if n < 26 { break; }
        n = n / 26 - 1;
    }
    out.iter().rev().collect()
}

/// Best display text for a workbook cell. Studio workbooks store plain
/// strings, but agent/imported payloads can carry formula descriptors like
/// `{ "formula": "=SUM(B2:B3)", "value": "42" }`. Prefer the cached or
/// display value over the formula source so CSV/PDF exports read cleanly.
fn sheet_cell_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Array(items) => items
            .iter()
            .map(sheet_cell_text)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        serde_json::Value::Object(map) => {
            for key in [
                "display", "displayValue", "display_value", "formatted", "text",
                "cached", "cachedValue", "cached_value", "value", "v", "result",
            ] {
                if let Some(inner) = map.get(key) {
                    if inner.is_null() {
                        continue;
                    }
                    let text = sheet_cell_text(inner);
                    // An explicit scalar (even an empty string) is the display
                    // value; only empty containers keep the lookup going.
                    if !text.is_empty() || inner.is_string() || inner.is_number() || inner.is_boolean() {
                        return text;
                    }
                }
            }
            if let Some(formula) = map.get("formula").or_else(|| map.get("f")).and_then(|x| x.as_str()) {
                return formula.to_string();
            }
            if let Some(raw) = map.get("raw").and_then(|x| x.as_str()) {
                return raw.to_string();
            }
            String::new()
        }
    }
}

fn parse_sheets(content_json: &str) -> Vec<(String, Vec<Vec<String>>)> {
    let trimmed = content_json.trim();
    if trimmed.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if let Some(sheets) = v.get("sheets").and_then(|x| x.as_array()) {
                if sheets.is_empty() {
                    return vec![("Sheet1".to_string(), Vec::new())];
                }
                {
                    let mut out: Vec<(String, Vec<Vec<String>>)> = Vec::new();
                    for (i, sh) in sheets.iter().enumerate() {
                        let name = sh.get("name").map(sheet_cell_text).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| format!("Sheet{}", i + 1));
                        let mut rows: Vec<Vec<String>> = Vec::new();
                        if let Some(rows_arr) = sh.get("rows").and_then(|x| x.as_array()) {
                            for r in rows_arr {
                                match r {
                                    serde_json::Value::Array(cells) => {
                                        rows.push(cells.iter().map(sheet_cell_text).collect());
                                    }
                                    _ => rows.push(vec![sheet_cell_text(r)]),
                                }
                            }
                        } else if let Some(data) = sh.get("data").and_then(|x| x.as_array()) {
                            for r in data {
                                match r {
                                    serde_json::Value::Array(cells) => rows.push(cells.iter().map(sheet_cell_text).collect()),
                                    _ => rows.push(vec![sheet_cell_text(r)]),
                                }
                            }
                        }
                        out.push((name, rows));
                    }
                    return out;
                }
            }
            if let Some(rows_arr) = v.get("rows").and_then(|x| x.as_array()) {
                let mut rows: Vec<Vec<String>> = Vec::new();
                for r in rows_arr {
                    match r {
                        serde_json::Value::Array(cells) => rows.push(cells.iter().map(sheet_cell_text).collect()),
                        _ => rows.push(vec![sheet_cell_text(r)]),
                    }
                }
                return vec![("Sheet1".to_string(), rows)];
            }
            if let Some(html) = v.get("html").and_then(|x| x.as_str()) {
                return vec![("Sheet1".to_string(), vec![vec![html.to_string()]])];
            }
        }
    }
    if trimmed.is_empty() {
        return vec![("Sheet1".to_string(), vec![vec![String::new()]])];
    }
    if trimmed.contains('<') && trimmed.contains('>') {
        let lines = html_text_lines(trimmed);
        if !lines.is_empty() {
            return vec![("Sheet1".to_string(), lines.into_iter().map(|l| vec![l]).collect())];
        }
    }
    vec![("Sheet1".to_string(), trimmed.lines().map(|l| vec![l.to_string()]).collect())]
}

fn is_numeric_cell(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() { return false; }
    if !t.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')) { return false; }
    t.parse::<f64>().is_ok() && !t.eq_ignore_ascii_case("nan") && !t.eq_ignore_ascii_case("inf")
}

fn xlsx_content_types(n_sheets: usize) -> String {
    let mut s = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>"#);
    for i in 1..=n_sheets {
        s.push_str(&format!(r#"<Override PartName="/xl/worksheets/sheet{}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#, i));
    }
    s.push_str("</Types>");
    s
}

const XLSX_ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/></Relationships>"#;

fn xlsx_workbook_xml(sheets: &[(String, Vec<Vec<String>>)]) -> String {
    let mut s = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>"#);
    for (i, (name, _)) in sheets.iter().enumerate() {
        s.push_str(&format!(r#"<sheet name="{}" sheetId="{}" r:id="rId{}"/>"#, xml_escape(name), i + 1, i + 1));
    }
    s.push_str("</sheets></workbook>");
    s
}

fn xlsx_workbook_rels(n_sheets: usize) -> String {
    let mut s = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#);
    for i in 1..=n_sheets {
        s.push_str(&format!(r#"<Relationship Id="rId{}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{}.xml"/>"#, i, i));
    }
    s.push_str(&format!(r#"<Relationship Id="rId{}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#, n_sheets + 1));
    s
}

const XLSX_STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><numFmts count="0"/><fonts count="1"><font><sz val="11"/><name val="Calibri"/><family val="2"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#;

fn xlsx_worksheet_xml(rows: &[Vec<String>]) -> String {
    let mut s = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#);
    for (ri, row) in rows.iter().enumerate() {
        let rnum = ri + 1;
        s.push_str(&format!(r#"<row r="{}">"#, rnum));
        for (ci, cell) in row.iter().enumerate() {
            let trimmed = cell.trim();
            if trimmed.is_empty() { continue; }
            let ref_cell = format!("{}{}", col_letter(ci), rnum);
            if let Some(formula) = trimmed.strip_prefix('=') {
                let f = formula.trim();
                s.push_str(&format!(r#"<c r="{}"><f>{}</f><v>0</v></c>"#, ref_cell, xml_escape(f)));
            } else if is_numeric_cell(trimmed) {
                s.push_str(&format!(r#"<c r="{}"><v>{}</v></c>"#, ref_cell, xml_escape(trimmed)));
            } else {
                s.push_str(&format!(r#"<c r="{}" t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#, ref_cell, xml_escape(cell)));
            }
        }
        s.push_str("</row>");
    }
    s.push_str("</sheetData></worksheet>");
    s
}

pub fn export_sheet_to_xlsx_bytes(title: &str, content_json: &str) -> Result<Vec<u8>, String> {
    let sheets = parse_sheets(content_json);
    let n = sheets.len();
    let core = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{}</dc:title><dc:creator>Apsis</dc:creator></cp:coreProperties>"#, xml_escape(title));
    let mut files: Vec<(String, String)> = Vec::new();
    files.push(("[Content_Types].xml".to_string(), xlsx_content_types(n)));
    files.push(("_rels/.rels".to_string(), XLSX_ROOT_RELS.to_string()));
    files.push(("xl/workbook.xml".to_string(), xlsx_workbook_xml(&sheets)));
    files.push(("xl/_rels/workbook.xml.rels".to_string(), xlsx_workbook_rels(n)));
    files.push(("xl/styles.xml".to_string(), XLSX_STYLES.to_string()));
    files.push(("docProps/core.xml".to_string(), core));
    for (i, (_, rows)) in sheets.iter().enumerate() {
        files.push((format!("xl/worksheets/sheet{}.xml", i + 1), xlsx_worksheet_xml(rows)));
    }
    zip_write_all(files)
}

fn csv_field(f: &str) -> String {
    if f.contains('"') || f.contains(',') || f.contains('\n') || f.contains('\r') {
        format!("\"{}\"", f.replace('"', "\"\""))
    } else {
        f.to_string()
    }
}

pub fn export_sheet_to_csv_bytes(content_json: &str) -> Vec<u8> {
    let sheets = parse_sheets(content_json);
    let rows = sheets.first().map(|(_, r)| r.clone()).unwrap_or_default();
    let mut out = String::new();
    for row in &rows {
        // Cells arrive as display text (cached formula values preferred), so
        // quoting only has to protect delimiters and embedded quotes.
        let fields: Vec<String> = row.iter().map(|c| csv_field(c)).collect();
        out.push_str(&fields.join(","));
        out.push_str("\r\n");
    }
    out.into_bytes()
}

/// Wrap an HTML artboard in a valid SVG host. Raw HTML is not valid SVG, so
/// the markup goes inside an XHTML `foreignObject` that browsers and design
/// tools can render.
fn wrap_html_artboard_svg(html: &str) -> String {
    format!(
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="800" viewBox="0 0 1200 800">"#,
            r#"<foreignObject width="100%" height="100%">"#,
            r#"<div xmlns="http://www.w3.org/1999/xhtml">"#,
            "{}",
            r#"</div></foreignObject></svg>"#,
        ),
        html
    )
}

fn starts_with_svg(text: &str) -> bool {
    text.trim_start().get(..4).map(|head| head.eq_ignore_ascii_case("<svg")).unwrap_or(false)
}

/// A real SVG document may be preceded by an XML declaration.
fn is_svg_document(text: &str) -> bool {
    let trimmed = text.trim_start();
    if starts_with_svg(trimmed) {
        return true;
    }
    let is_xml_decl = trimmed.get(..5).map(|head| head.eq_ignore_ascii_case("<?xml")).unwrap_or(false);
    is_xml_decl && trimmed.to_ascii_lowercase().contains("<svg")
}

pub fn export_raw_text_bytes(content_json: &str, format: &str) -> Vec<u8> {
    let fmt = format.trim().to_lowercase();
    let trimmed = content_json.trim();
    let mut svg_field: Option<String> = None;
    let mut html_field: Option<String> = None;
    let mut text_field: Option<String> = None;
    if trimmed.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
            svg_field = v.get("svg").and_then(|x| x.as_str()).map(|s| s.to_string());
            html_field = v.get("html").and_then(|x| x.as_str()).map(|s| s.to_string());
            text_field = v.get("content").and_then(|x| x.as_str()).map(|s| s.to_string()).or_else(|| v.get("text").and_then(|x| x.as_str()).map(|s| s.to_string()));
        }
    }
    if fmt == "svg" {
        if let Some(svg) = svg_field {
            if is_svg_document(&svg) { return svg.into_bytes(); }
            if !svg.trim().is_empty() { return wrap_html_artboard_svg(&svg).into_bytes(); }
        }
        if let Some(html) = html_field {
            if starts_with_svg(&html) { return html.into_bytes(); }
            return wrap_html_artboard_svg(&html).into_bytes();
        }
        if let Some(t) = text_field {
            if is_svg_document(&t) { return t.into_bytes(); }
            return wrap_html_artboard_svg(&t).into_bytes();
        }
        if is_svg_document(trimmed) { return content_json.as_bytes().to_vec(); }
        return wrap_html_artboard_svg(content_json).into_bytes();
    } else {
        if let Some(html) = html_field { return html.into_bytes(); }
        if let Some(svg) = svg_field {
            return format!("<!DOCTYPE html><html><head><meta charset=\"utf-8\"></head><body>{}</body></html>", svg).into_bytes();
        }
        if let Some(t) = text_field { return t.into_bytes(); }
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if let Some(slides) = value["slides"].as_array() {
                let pages = slides.iter().filter_map(|slide| slide["html"].as_str())
                    .collect::<Vec<_>>().join("\n");
                return format!("<!DOCTYPE html><html><head><meta charset=\"utf-8\"></head><body>{pages}</body></html>").into_bytes();
            }
        }
        return content_json.as_bytes().to_vec();
    }
}

// ---------------------------------------------------------------------------
// Native pure-Rust PDF 1.4 export (docs/sheets/design + slides)
// ---------------------------------------------------------------------------
// Hand-rolled PDF 1.4 writer: Type1 Helvetica (/F1) and Helvetica-Bold
// (/F2), a valid xref table and trailer, and `%PDF-1.4` / `%%EOF`
// bookends. Content streams are stored uncompressed so text stays
// searchable; PNG pixel data is zlib-compressed via flate2.

fn pdf_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            '\n' | '\r' | '\t' => out.push(' '),
            '\u{20}'..='\u{7e}' => out.push(c),
            _ => out.push('?'),
        }
    }
    out
}

fn pdf_char_frac(c: char) -> f64 {
    match c {
        ' ' => 0.278,
        'i' | 'l' | 'j' | 'I' | '!' | '.' | ',' | ':' | ';' | '|' => 0.278,
        'f' | 't' | 'r' | '(' | ')' | '-' => 0.333,
        'm' | 'M' => 0.833,
        'w' => 0.722,
        'W' => 0.944,
        '0'..='9' => 0.556,
        _ if c.is_uppercase() => 0.667,
        _ => 0.5,
    }
}

fn pdf_text_width(text: &str, size: f64, bold: bool) -> f64 {
    let factor = if bold { 1.05 } else { 1.0 };
    text.chars().map(|c| pdf_char_frac(c) * factor * size).sum()
}

fn pdf_split_long_word(word: &str, max_width: f64, size: f64, bold: bool) -> Vec<String> {
    let mut chunks: Vec<String> = Vec::new();
    let mut chunk = String::new();
    for c in word.chars() {
        let mut test = chunk.clone();
        test.push(c);
        if pdf_text_width(&test, size, bold) > max_width && !chunk.is_empty() {
            chunks.push(chunk);
            chunk = c.to_string();
        } else {
            chunk = test;
        }
    }
    if !chunk.is_empty() {
        chunks.push(chunk);
    } else if chunks.is_empty() {
        chunks.push(String::new());
    }
    chunks
}

fn pdf_wrap(text: &str, max_width: f64, size: f64, bold: bool) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if current.is_empty() {
            if pdf_text_width(word, size, bold) > max_width {
                let pieces = pdf_split_long_word(word, max_width, size, bold);
                if pieces.len() > 1 {
                    lines.extend(pieces[..pieces.len() - 1].iter().cloned());
                    current = pieces[pieces.len() - 1].clone();
                } else {
                    current = word.to_string();
                }
            } else {
                current = word.to_string();
            }
        } else {
            let test = format!("{current} {word}");
            if pdf_text_width(&test, size, bold) <= max_width {
                current = test;
            } else {
                lines.push(current);
                if pdf_text_width(word, size, bold) > max_width {
                    let pieces = pdf_split_long_word(word, max_width, size, bold);
                    if pieces.len() > 1 {
                        lines.extend(pieces[..pieces.len() - 1].iter().cloned());
                        current = pieces[pieces.len() - 1].clone();
                    } else {
                        current = word.to_string();
                    }
                } else {
                    current = word.to_string();
                }
            }
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// JPEG dimensions (width, height, components) from the SOF segment.
fn jpeg_dimensions(jpeg: &[u8]) -> Option<(u32, u32, u32)> {
    if jpeg.len() < 4 || jpeg[0] != 0xff || jpeg[1] != 0xd8 {
        return None;
    }
    let mut pos = 2usize;
    while pos < jpeg.len() {
        if jpeg[pos] != 0xff {
            pos += 1;
            continue;
        }
        let mut marker_pos = pos + 1;
        while marker_pos < jpeg.len() && jpeg[marker_pos] == 0xff {
            marker_pos += 1;
        }
        if marker_pos >= jpeg.len() {
            break;
        }
        let marker = jpeg[marker_pos];
        pos = marker_pos - 1;
        if marker == 0xd9 || marker == 0xda {
            break;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            pos += 2;
            continue;
        }
        if pos + 3 >= jpeg.len() {
            break;
        }
        let seg_len = ((jpeg[pos + 2] as usize) << 8) + (jpeg[pos + 3] as usize);
        if seg_len < 2 {
            pos += 2;
            continue;
        }
        let is_sof = (0xc0..=0xcf).contains(&marker) && !matches!(marker, 0xc4 | 0xc8 | 0xcc);
        if is_sof {
            if seg_len < 8 || pos + 9 >= jpeg.len() {
                return None;
            }
            let h = ((jpeg[pos + 5] as u32) << 8) + (jpeg[pos + 6] as u32);
            let w = ((jpeg[pos + 7] as u32) << 8) + (jpeg[pos + 8] as u32);
            let comp = jpeg[pos + 9] as u32;
            if w == 0 || h == 0 {
                return None;
            }
            return Some((w, h, comp));
        }
        pos += 2 + seg_len;
    }
    None
}

/// Decode a non-interlaced 8/16-bit PNG to raw RGB bytes. Palette and alpha
/// are composited over white; anything unsupported returns `None` so the
/// caller can draw a framed figure block instead.
fn png_decode_to_rgb(png: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if png.len() < 8 || !png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) {
        return None;
    }
    let mut pos = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut bit_depth = 0u8;
    let mut color_type = 0u8;
    let mut interlace = 0u8;
    let mut has_ihdr = false;
    let mut palette: Vec<u8> = Vec::new();
    let mut idat: Vec<u8> = Vec::new();
    while pos + 8 <= png.len() {
        let len = u32::from_be_bytes([png[pos], png[pos + 1], png[pos + 2], png[pos + 3]]) as usize;
        let chunk_type: [u8; 4] = [png[pos + 4], png[pos + 5], png[pos + 6], png[pos + 7]];
        if pos + 8 + len + 4 > png.len() {
            break;
        }
        let data = &png[pos + 8..pos + 8 + len];
        match &chunk_type {
            b"IHDR" => {
                if len >= 13 {
                    width = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                    height = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
                    bit_depth = data[8];
                    color_type = data[9];
                    interlace = data[12];
                    has_ihdr = true;
                }
            }
            b"PLTE" => { palette = data.to_vec(); }
            b"IDAT" => { idat.extend_from_slice(data); }
            b"IEND" => { break; }
            _ => {}
        }
        pos += 8 + len + 4;
    }
    if !has_ihdr || width == 0 || height == 0 || interlace != 0 {
        return None;
    }
    if width > 8000 || height > 8000 || (width as usize).checked_mul(height as usize).map(|n| n > 20_000_000).unwrap_or(true) {
        return None;
    }
    if bit_depth != 8 && bit_depth != 16 {
        return None;
    }
    let channels: usize = match color_type {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => return None,
    };
    let bytes_per_sample = if bit_depth == 16 { 2usize } else { 1usize };
    use std::io::Read as _;
    let mut decoder = flate2::read::ZlibDecoder::new(&idat[..]);
    let mut raw: Vec<u8> = Vec::new();
    if decoder.read_to_end(&mut raw).is_err() {
        return None;
    }
    let row_bytes = width as usize * channels * bytes_per_sample;
    if raw.len() < height as usize * (1 + row_bytes) {
        return None;
    }
    let bpp = channels * bytes_per_sample;
    let mut unfiltered: Vec<u8> = Vec::with_capacity(width as usize * height as usize * channels * bytes_per_sample);
    let mut prev_row = vec![0u8; row_bytes];
    let mut offset = 0usize;
    for _y in 0..height as usize {
        if offset + 1 + row_bytes > raw.len() {
            return None;
        }
        let filter = raw[offset];
        offset += 1;
        let row = raw[offset..offset + row_bytes].to_vec();
        offset += row_bytes;
        let mut out_row = vec![0u8; row_bytes];
        match filter {
            0 => { out_row.copy_from_slice(&row); }
            1 => {
                for i in 0..row_bytes {
                    let left = if i >= bpp { out_row[i - bpp] } else { 0 };
                    out_row[i] = row[i].wrapping_add(left);
                }
            }
            2 => {
                for i in 0..row_bytes {
                    out_row[i] = row[i].wrapping_add(prev_row[i]);
                }
            }
            3 => {
                for i in 0..row_bytes {
                    let left = if i >= bpp { out_row[i - bpp] as u16 } else { 0 };
                    let up = prev_row[i] as u16;
                    out_row[i] = row[i].wrapping_add(((left + up) / 2) as u8);
                }
            }
            4 => {
                for i in 0..row_bytes {
                    let left = if i >= bpp { out_row[i - bpp] as i32 } else { 0 };
                    let up = prev_row[i] as i32;
                    let up_left = if i >= bpp { prev_row[i - bpp] as i32 } else { 0 };
                    let p = left + up - up_left;
                    let pa = (p - left).abs();
                    let pb = (p - up).abs();
                    let pc = (p - up_left).abs();
                    let pred = if pa <= pb && pa <= pc { left } else if pb <= pc { up } else { up_left };
                    out_row[i] = row[i].wrapping_add(pred as u8);
                }
            }
            _ => return None,
        }
        unfiltered.extend_from_slice(&out_row);
        prev_row = out_row;
    }
    let pixels = width as usize * height as usize;
    let mut rgb: Vec<u8> = Vec::with_capacity(pixels * 3);
    let sample = |pixel: usize, ch: usize| -> u8 {
        let idx = (pixel * channels + ch) * bytes_per_sample;
        unfiltered.get(idx).copied().unwrap_or(0)
    };
    match color_type {
        0 => {
            for p in 0..pixels {
                let g = sample(p, 0);
                rgb.extend_from_slice(&[g, g, g]);
            }
        }
        2 => {
            for p in 0..pixels {
                rgb.push(sample(p, 0));
                rgb.push(sample(p, 1));
                rgb.push(sample(p, 2));
            }
        }
        3 => {
            for p in 0..pixels {
                let pi = sample(p, 0) as usize * 3;
                rgb.push(palette.get(pi).copied().unwrap_or(0));
                rgb.push(palette.get(pi + 1).copied().unwrap_or(0));
                rgb.push(palette.get(pi + 2).copied().unwrap_or(0));
            }
        }
        4 => {
            for p in 0..pixels {
                let g = sample(p, 0) as u32;
                let a = sample(p, 1) as u32;
                let v = ((g * a + 255 * (255 - a) + 127) / 255) as u8;
                rgb.extend_from_slice(&[v, v, v]);
            }
        }
        6 => {
            for p in 0..pixels {
                let r = sample(p, 0) as u32;
                let g = sample(p, 1) as u32;
                let b = sample(p, 2) as u32;
                let a = sample(p, 3) as u32;
                rgb.push(((r * a + 255 * (255 - a) + 127) / 255) as u8);
                rgb.push(((g * a + 255 * (255 - a) + 127) / 255) as u8);
                rgb.push(((b * a + 255 * (255 - a) + 127) / 255) as u8);
            }
        }
        _ => return None,
    }
    Some((width, height, rgb))
}

struct PdfEmbeddedImage {
    name: String,
    width: u32,
    height: u32,
    color_space: &'static str,
    filter: Option<&'static str>,
    data: Vec<u8>,
}

fn pdf_embed_image(bytes: &[u8], is_jpeg: bool, name: String) -> Option<PdfEmbeddedImage> {
    if is_jpeg {
        let (w, h, comp) = jpeg_dimensions(bytes)?;
        let color_space = if comp == 1 { "/DeviceGray" } else { "/DeviceRGB" };
        Some(PdfEmbeddedImage { name, width: w, height: h, color_space, filter: Some("/DCTDecode"), data: bytes.to_vec() })
    } else {
        let (w, h, rgb) = png_decode_to_rgb(bytes)?;
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        use std::io::Write as _;
        enc.write_all(&rgb).ok()?;
        let data = enc.finish().ok()?;
        Some(PdfEmbeddedImage { name, width: w, height: h, color_space: "/DeviceRGB", filter: Some("/FlateDecode"), data })
    }
}

struct PdfPageData {
    width: f64,
    height: f64,
    content: String,
    images: Vec<PdfEmbeddedImage>,
}

fn pdf_format_num(n: f64) -> String {
    if n.fract() == 0.0 {
        format!("{}", n as i64)
    } else {
        format!("{:.2}", n).trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn pdf_text_op(x: f64, y: f64, font: &str, size: f64, r: f64, g: f64, b: f64, text: &str) -> String {
    format!(
        "BT /{} {} Tf {} {} {} rg 1 0 0 1 {} {} Tm ({}) Tj ET\n",
        font,
        pdf_format_num(size),
        pdf_format_num(r),
        pdf_format_num(g),
        pdf_format_num(b),
        pdf_format_num(x),
        pdf_format_num(y),
        pdf_escape(text)
    )
}

fn build_pdf_bytes(pages: &[PdfPageData], title: &str) -> Vec<u8> {
    let mut page_ids: Vec<u32> = Vec::new();
    let mut content_ids: Vec<u32> = Vec::new();
    let mut image_ids: Vec<Vec<u32>> = Vec::new();
    let mut next_id = 5u32;
    for page in pages {
        page_ids.push(next_id);
        next_id += 1;
        content_ids.push(next_id);
        next_id += 1;
        let mut ids: Vec<u32> = Vec::new();
        for _ in &page.images {
            ids.push(next_id);
            next_id += 1;
        }
        image_ids.push(ids);
    }
    let info_id = next_id;
    let total = (next_id + 1) as usize;
    let mut objects: Vec<Vec<u8>> = vec![Vec::new(); total];
    objects[1] = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
    let kids: Vec<String> = page_ids.iter().map(|id| format!("{id} 0 R")).collect();
    objects[2] = format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), pages.len()).into_bytes();
    objects[3] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec();
    objects[4] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>".to_vec();
    for (i, page) in pages.iter().enumerate() {
        let pid = page_ids[i] as usize;
        let cid = content_ids[i] as usize;
        let resources_xobject = if page.images.is_empty() {
            String::new()
        } else {
            let entries: Vec<String> = page.images.iter().zip(image_ids[i].iter()).map(|(img, id)| format!("/{} {} 0 R", img.name, id)).collect();
            format!(" /XObject << {} >>", entries.join(" "))
        };
        objects[pid] = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >>{} >> /Contents {} 0 R >>",
            pdf_format_num(page.width),
            pdf_format_num(page.height),
            resources_xobject,
            content_ids[i]
        ).into_bytes();
        let content_bytes = page.content.as_bytes();
        let mut content_obj = format!("<< /Length {} >>\nstream\n", content_bytes.len()).into_bytes();
        content_obj.extend_from_slice(content_bytes);
        content_obj.extend_from_slice(b"\nendstream");
        objects[cid] = content_obj;
        for (j, img) in page.images.iter().enumerate() {
            let iid = image_ids[i][j] as usize;
            let filter_part = match img.filter {
                Some(f) => format!(" /Filter {}", f),
                None => String::new(),
            };
            let mut image_obj = format!(
                "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {} /BitsPerComponent 8{} /Length {} >>\nstream\n",
                img.width, img.height, img.color_space, filter_part, img.data.len()
            ).into_bytes();
            image_obj.extend_from_slice(&img.data);
            image_obj.extend_from_slice(b"\nendstream");
            objects[iid] = image_obj;
        }
    }
    objects[info_id as usize] = format!("<< /Title ({}) /Creator (Apsis) /Producer (Apsis) >>", pdf_escape(title)).into_bytes();
    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
    let mut offsets: Vec<usize> = vec![0; objects.len()];
    for (id, obj) in objects.iter().enumerate() {
        if id == 0 {
            continue;
        }
        offsets[id] = out.len();
        out.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
        out.extend_from_slice(obj);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref_pos = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", objects.len()).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for id in 1..objects.len() {
        out.extend_from_slice(format!("{:010} 00000 n \n", offsets[id]).as_bytes());
    }
    out.extend_from_slice(format!(
        "trailer\n<< /Size {} /Root 1 0 R /Info {} 0 R >>\nstartxref\n{}\n%%EOF\n",
        objects.len(), info_id, xref_pos
    ).as_bytes());
    out
}

fn pdf_push_page(pages: &mut Vec<PdfPageData>, width: f64, height: f64) {
    pages.push(PdfPageData { width, height, content: String::new(), images: Vec::new() });
}

fn layout_doc_pages(title: &str, blocks: &[Block]) -> Vec<PdfPageData> {
    const PAGE_W: f64 = 612.0;
    const PAGE_H: f64 = 792.0;
    const MARGIN: f64 = 72.0;
    const BOTTOM: f64 = 72.0;
    const TOP: f64 = 720.0;
    const USABLE_W: f64 = 468.0;
    let mut pages: Vec<PdfPageData> = Vec::new();
    pdf_push_page(&mut pages, PAGE_W, PAGE_H);
    let mut y = TOP;
    let mut image_seq = 0usize;
    if !title.trim().is_empty() {
        for line in pdf_wrap(title.trim(), USABLE_W, 24.0, true) {
            if y - 30.0 < BOTTOM {
                pdf_push_page(&mut pages, PAGE_W, PAGE_H);
                y = TOP;
            }
            let op = pdf_text_op(MARGIN, y, "F2", 24.0, 0.0, 0.0, 0.0, &line);
            pages.last_mut().unwrap().content.push_str(&op);
            y -= 29.0;
        }
        y -= 10.0;
    }
    let slice: &[Block] = match blocks {
        [Block::Heading1(heading), rest @ ..] if heading.trim() == title.trim() => rest,
        _ => blocks,
    };
    for block in slice {
        match block {
            Block::Heading1(t) => {
                if y - 34.0 < BOTTOM {
                    pdf_push_page(&mut pages, PAGE_W, PAGE_H);
                    y = TOP;
                }
                if y < TOP - 1.0 {
                    y -= 12.0;
                }
                for line in pdf_wrap(t, USABLE_W, 18.0, true) {
                    if y - 22.0 < BOTTOM {
                        pdf_push_page(&mut pages, PAGE_W, PAGE_H);
                        y = TOP;
                    }
                    let op = pdf_text_op(MARGIN, y, "F2", 18.0, 0.0, 0.0, 0.0, &line);
                    pages.last_mut().unwrap().content.push_str(&op);
                    y -= 22.0;
                }
                y -= 6.0;
            }
            Block::Heading2(t) => {
                if y - 28.0 < BOTTOM {
                    pdf_push_page(&mut pages, PAGE_W, PAGE_H);
                    y = TOP;
                }
                if y < TOP - 1.0 {
                    y -= 10.0;
                }
                for line in pdf_wrap(t, USABLE_W, 14.0, true) {
                    if y - 18.0 < BOTTOM {
                        pdf_push_page(&mut pages, PAGE_W, PAGE_H);
                        y = TOP;
                    }
                    let op = pdf_text_op(MARGIN, y, "F2", 14.0, 0.0, 0.0, 0.0, &line);
                    pages.last_mut().unwrap().content.push_str(&op);
                    y -= 18.0;
                }
                y -= 4.0;
            }
            Block::Heading3(t) => {
                if y - 24.0 < BOTTOM {
                    pdf_push_page(&mut pages, PAGE_W, PAGE_H);
                    y = TOP;
                }
                if y < TOP - 1.0 {
                    y -= 8.0;
                }
                for line in pdf_wrap(t, USABLE_W, 12.0, true) {
                    if y - 15.0 < BOTTOM {
                        pdf_push_page(&mut pages, PAGE_W, PAGE_H);
                        y = TOP;
                    }
                    let op = pdf_text_op(MARGIN, y, "F2", 12.0, 0.0, 0.0, 0.0, &line);
                    pages.last_mut().unwrap().content.push_str(&op);
                    y -= 15.0;
                }
                y -= 4.0;
            }
            Block::Paragraph(t) => {
                if t.trim().is_empty() {
                    y -= 6.0;
                    continue;
                }
                if y < TOP - 1.0 {
                    y -= 2.0;
                }
                for line in pdf_wrap(t, USABLE_W, 11.0, false) {
                    if y - 14.0 < BOTTOM {
                        pdf_push_page(&mut pages, PAGE_W, PAGE_H);
                        y = TOP;
                    }
                    let op = pdf_text_op(MARGIN, y, "F1", 11.0, 0.0, 0.0, 0.0, &line);
                    pages.last_mut().unwrap().content.push_str(&op);
                    y -= 14.0;
                }
                y -= 6.0;
            }
            Block::Bullet(t) => {
                if y - 16.0 < BOTTOM {
                    pdf_push_page(&mut pages, PAGE_W, PAGE_H);
                    y = TOP;
                }
                let bullet_text = format!("- {}", t);
                for line in pdf_wrap(&bullet_text, 450.0, 11.0, false) {
                    if y - 14.0 < BOTTOM {
                        pdf_push_page(&mut pages, PAGE_W, PAGE_H);
                        y = TOP;
                    }
                    let op = pdf_text_op(MARGIN + 18.0, y, "F1", 11.0, 0.0, 0.0, 0.0, &line);
                    pages.last_mut().unwrap().content.push_str(&op);
                    y -= 14.0;
                }
                y -= 2.0;
            }
            Block::Quote(t) => {
                if y - 16.0 < BOTTOM {
                    pdf_push_page(&mut pages, PAGE_W, PAGE_H);
                    y = TOP;
                }
                if y < TOP - 1.0 {
                    y -= 4.0;
                }
                for line in pdf_wrap(t, 432.0, 11.0, false) {
                    if y - 14.0 < BOTTOM {
                        pdf_push_page(&mut pages, PAGE_W, PAGE_H);
                        y = TOP;
                    }
                    let op = pdf_text_op(MARGIN + 36.0, y, "F1", 11.0, 0.35, 0.35, 0.35, &line);
                    pages.last_mut().unwrap().content.push_str(&op);
                    y -= 14.0;
                }
                y -= 8.0;
            }
            Block::Image { png, alt, caption, is_jpeg } => {
                image_seq += 1;
                let name = format!("Im{image_seq}");
                match pdf_embed_image(png, *is_jpeg, name.clone()) {
                    Some(embedded) => {
                        let iw = embedded.width as f64;
                        let ih = embedded.height as f64;
                        let mut disp_w = USABLE_W;
                        let mut disp_h = if iw > 0.0 { disp_w * ih / iw } else { 200.0 };
                        const MAX_H: f64 = 380.0;
                        if disp_h > MAX_H {
                            disp_h = MAX_H;
                            disp_w = if ih > 0.0 { disp_h * iw / ih } else { USABLE_W };
                        }
                        if y - disp_h < BOTTOM {
                            pdf_push_page(&mut pages, PAGE_W, PAGE_H);
                            y = TOP;
                        }
                        let x = MARGIN + (USABLE_W - disp_w) / 2.0;
                        let bottom = y - disp_h;
                        let draw = format!("q {} 0 0 {} {} {} cm /{} Do Q\n", pdf_format_num(disp_w), pdf_format_num(disp_h), pdf_format_num(x), pdf_format_num(bottom), name);
                        let page = pages.last_mut().unwrap();
                        page.content.push_str(&draw);
                        page.images.push(embedded);
                        y = bottom - 6.0;
                        if !caption.trim().is_empty() {
                            for line in pdf_wrap(caption.trim(), USABLE_W, 9.0, false) {
                                if y - 11.0 < BOTTOM {
                                    pdf_push_page(&mut pages, PAGE_W, PAGE_H);
                                    y = TOP;
                                }
                                let w = pdf_text_width(&line, 9.0, false);
                                let cx = MARGIN + (USABLE_W - w) / 2.0;
                                let op = pdf_text_op(cx, y, "F1", 9.0, 0.27, 0.33, 0.43, &line);
                                pages.last_mut().unwrap().content.push_str(&op);
                                y -= 11.0;
                            }
                            y -= 6.0;
                        }
                    }
                    None => {
                        let label = if !caption.trim().is_empty() {
                            caption.trim().to_string()
                        } else if !alt.trim().is_empty() {
                            alt.trim().to_string()
                        } else {
                            "Figure".to_string()
                        };
                        const BOX_H: f64 = 72.0;
                        if y - BOX_H < BOTTOM {
                            pdf_push_page(&mut pages, PAGE_W, PAGE_H);
                            y = TOP;
                        }
                        let fy = y - BOX_H;
                        let fx = MARGIN;
                        let fw = USABLE_W;
                        let rect = format!("0.6 0.6 0.6 RG 1 w {} {} {} {} re S\n", pdf_format_num(fx), pdf_format_num(fy), pdf_format_num(fw), pdf_format_num(BOX_H));
                        pages.last_mut().unwrap().content.push_str(&rect);
                        let mut label_y = fy + BOX_H / 2.0 + 9.0;
                        for line in pdf_wrap(&label, fw - 20.0, 9.0, false) {
                            let w = pdf_text_width(&line, 9.0, false);
                            let cx = MARGIN + (USABLE_W - w) / 2.0;
                            let op = pdf_text_op(cx, label_y, "F1", 9.0, 0.27, 0.33, 0.43, &line);
                            pages.last_mut().unwrap().content.push_str(&op);
                            label_y -= 11.0;
                        }
                        y = fy - 8.0;
                    }
                }
            }
        }
    }
    for (i, page) in pages.iter_mut().enumerate() {
        let label = format!("Page {}", i + 1);
        let w = pdf_text_width(&label, 8.0, false);
        let x = PAGE_W / 2.0 - w / 2.0;
        let op = pdf_text_op(x, 36.0, "F1", 8.0, 0.5, 0.5, 0.5, &label);
        page.content.push_str(&op);
    }
    pages
}

fn layout_slides_pages(slides: &[ExportSlide]) -> Vec<PdfPageData> {
    const PAGE_W: f64 = 792.0;
    const PAGE_H: f64 = 446.0;
    const LEFT: f64 = 48.0;
    const USABLE_W: f64 = 696.0;
    let mut pages: Vec<PdfPageData> = Vec::new();
    for (idx, slide) in slides.iter().enumerate() {
        let mut content = String::new();
        let mut images: Vec<PdfEmbeddedImage> = Vec::new();
        let mut y = PAGE_H - 48.0;
        if !slide.kicker.trim().is_empty() {
            let kicker = slide.kicker.trim().to_uppercase();
            for line in pdf_wrap(&kicker, USABLE_W, 10.0, true) {
                let op = pdf_text_op(LEFT, y, "F2", 10.0, 0.878, 0.424, 0.29, &line);
                content.push_str(&op);
                y -= 14.0;
            }
            y -= 2.0;
        }
        for line in pdf_wrap(&slide.title, USABLE_W, 26.0, true) {
            let op = pdf_text_op(LEFT, y, "F2", 26.0, 0.063, 0.067, 0.102, &line);
            content.push_str(&op);
            y -= 32.0;
        }
        y -= 4.0;
        if !slide.subtitle.trim().is_empty() {
            for line in pdf_wrap(&slide.subtitle, USABLE_W, 14.0, false) {
                let op = pdf_text_op(LEFT, y, "F1", 14.0, 0.275, 0.329, 0.427, &line);
                content.push_str(&op);
                y -= 18.0;
            }
            y -= 6.0;
        }
        if !slide.stat.trim().is_empty() {
            for line in pdf_wrap(&slide.stat, USABLE_W, 22.0, true) {
                let op = pdf_text_op(LEFT, y, "F2", 22.0, 0.094, 0.353, 0.522, &line);
                content.push_str(&op);
                y -= 26.0;
            }
            if !slide.stat_label.trim().is_empty() {
                for line in pdf_wrap(&slide.stat_label, USABLE_W, 11.0, false) {
                    let op = pdf_text_op(LEFT, y, "F1", 11.0, 0.275, 0.329, 0.427, &line);
                    content.push_str(&op);
                    y -= 14.0;
                }
            }
            y -= 8.0;
        }
        let has_image = !slide.images.is_empty();
        let bullet_max = if has_image { 344.0 } else { 680.0 };
        for bullet in &slide.bullets {
            let bullet_text = format!("- {}", bullet);
            for line in pdf_wrap(&bullet_text, bullet_max, 12.0, false) {
                if y - 15.0 < 84.0 {
                    break;
                }
                let op = pdf_text_op(LEFT + 16.0, y, "F1", 12.0, 0.063, 0.067, 0.102, &line);
                content.push_str(&op);
                y -= 16.0;
            }
            if y - 15.0 < 84.0 {
                break;
            }
            y -= 4.0;
        }
        if has_image {
            let (bytes, alt, is_jpeg) = &slide.images[0];
            let name = "Im1".to_string();
            if let Some(embedded) = pdf_embed_image(bytes, *is_jpeg, name.clone()) {
                let iw = embedded.width as f64;
                let ih = embedded.height as f64;
                const MAX_W: f64 = 300.0;
                const MAX_H: f64 = 170.0;
                let mut dw = MAX_W;
                let mut dh = if iw > 0.0 { dw * ih / iw } else { 150.0 };
                if dh > MAX_H {
                    dh = MAX_H;
                    dw = if ih > 0.0 { dh * iw / ih } else { MAX_W };
                }
                let x = PAGE_W - 48.0 - dw;
                let y_bottom = 84.0;
                let draw = format!("q {} 0 0 {} {} {} cm /{} Do Q\n", pdf_format_num(dw), pdf_format_num(dh), pdf_format_num(x), pdf_format_num(y_bottom), name);
                content.push_str(&draw);
                images.push(embedded);
                if !alt.trim().is_empty() {
                    let alt_text = alt.trim().to_string();
                    for (li, line) in pdf_wrap(&alt_text, dw, 8.0, false).iter().take(2).enumerate() {
                        let w = pdf_text_width(line, 8.0, false);
                        let cx = x + (dw - w) / 2.0;
                        let baseline = y_bottom - 10.0 - (li as f64) * 10.0;
                        let op = pdf_text_op(cx, baseline, "F1", 8.0, 0.4, 0.4, 0.4, line);
                        content.push_str(&op);
                    }
                }
            }
        }
        if !slide.notes.trim().is_empty() {
            let notes_text = format!("Notes: {}", slide.notes.trim());
            for (li, line) in pdf_wrap(&notes_text, USABLE_W, 9.0, false).iter().take(2).enumerate() {
                let baseline = 56.0 - (li as f64) * 12.0;
                let op = pdf_text_op(LEFT, baseline, "F1", 9.0, 0.4, 0.4, 0.4, line);
                content.push_str(&op);
            }
        }
        let num_text = format!("{}/{}", idx + 1, slides.len());
        let w = pdf_text_width(&num_text, 9.0, false);
        let op = pdf_text_op(PAGE_W - 48.0 - w, 28.0, "F1", 9.0, 0.4, 0.4, 0.4, &num_text);
        content.push_str(&op);
        pages.push(PdfPageData { width: PAGE_W, height: PAGE_H, content, images });
    }
    if pages.is_empty() {
        pages.push(PdfPageData { width: PAGE_W, height: PAGE_H, content: String::new(), images: Vec::new() });
    }
    pages
}

fn is_slides_content(content_json: &str) -> bool {
    let trimmed = content_json.trim();
    if !trimmed.starts_with('{') {
        return false;
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if let Some(slides) = v.get("slides").and_then(|x| x.as_array()) {
            return !slides.is_empty();
        }
    }
    false
}

// Sheet PDFs are laid out as native tables: a sheet heading, a bold header
// row taken from the first workbook row, and wrapped cells in aligned
// columns. The workbook JSON never reaches the PDF content stream.
const SHEET_PAGE_W: f64 = 612.0;
const SHEET_PAGE_H: f64 = 792.0;
const SHEET_MARGIN: f64 = 54.0;
const SHEET_TOP: f64 = 738.0;
const SHEET_BOTTOM: f64 = 54.0;
const SHEET_USABLE_W: f64 = 504.0;
const SHEET_ROW_SIZE: f64 = 9.5;
const SHEET_LINE_H: f64 = 12.0;
const SHEET_MAX_ALIGNED_COLS: usize = 10;

fn is_sheet_content(content_json: &str) -> bool {
    let trimmed = content_json.trim();
    if !trimmed.starts_with('{') {
        return false;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        return false;
    };
    for key in ["kind", "artifact_kind", "artifactKind", "type"] {
        if let Some(kind) = value.get(key).and_then(|x| x.as_str()) {
            match kind.trim().to_ascii_lowercase().as_str() {
                "sheet" | "spreadsheet" | "workbook" | "csv" => return true,
                "slides" | "deck" | "presentation" | "doc" | "document" | "design" | "whiteboard" => return false,
                _ => {}
            }
        }
    }
    value.get("sheets").and_then(|x| x.as_array()).is_some()
        || value.get("rows").and_then(|x| x.as_array()).is_some()
}

fn sheet_column_count(rows: &[Vec<String>]) -> usize {
    rows.iter().map(|row| row.len()).max().unwrap_or(0)
}

fn sheet_column_widths(rows: &[Vec<String>], ncols: usize) -> Vec<f64> {
    let mut natural = vec![0.0f64; ncols];
    for row in rows {
        for (c, cell) in row.iter().enumerate().take(ncols) {
            let width = pdf_text_width(cell.trim(), SHEET_ROW_SIZE, false);
            if width > natural[c] {
                natural[c] = width;
            }
        }
    }
    // Keep every cell readable: pad each column, enforce a minimum, then
    // either spread the leftover width or scale down to the usable page.
    let raw: Vec<f64> = natural.iter().map(|width| (width + 10.0).max(28.0)).collect();
    let total: f64 = raw.iter().sum();
    if total <= SHEET_USABLE_W {
        let extra = (SHEET_USABLE_W - total) / ncols.max(1) as f64;
        raw.into_iter().map(|width| width + extra).collect()
    } else {
        let scale = SHEET_USABLE_W / total;
        raw.into_iter().map(|width| width * scale).collect()
    }
}

fn pdf_draw_sheet_row(
    pages: &mut Vec<PdfPageData>,
    mut y: f64,
    widths: &[f64],
    cells: &[String],
    header: bool,
    stripe: bool,
) -> f64 {
    let wrapped: Vec<Vec<String>> = widths
        .iter()
        .enumerate()
        .map(|(c, width)| {
            let text = cells.get(c).map(|s| s.trim()).unwrap_or("");
            pdf_wrap(text, (width - 8.0).max(6.0), SHEET_ROW_SIZE, header)
        })
        .collect();
    let line_count = wrapped.iter().map(|lines| lines.len()).max().unwrap_or(1).max(1);
    let needed = line_count as f64 * SHEET_LINE_H + 4.0;
    if y - needed < SHEET_BOTTOM {
        pdf_push_page(pages, SHEET_PAGE_W, SHEET_PAGE_H);
        y = SHEET_TOP;
    }
    if header || stripe {
        let (r, g, b) = if header { (0.93, 0.95, 0.99) } else { (0.975, 0.98, 0.99) };
        let total_w: f64 = widths.iter().sum();
        let fill = format!(
            "{} {} {} rg {} {} {} {} re f\n",
            pdf_format_num(r),
            pdf_format_num(g),
            pdf_format_num(b),
            pdf_format_num(SHEET_MARGIN),
            pdf_format_num(y - needed + 6.0),
            pdf_format_num(total_w),
            pdf_format_num(needed - 2.0)
        );
        pages.last_mut().unwrap().content.push_str(&fill);
    }
    let mut x = SHEET_MARGIN;
    for (c, lines) in wrapped.iter().enumerate() {
        let mut line_y = y;
        for line in lines {
            let op = pdf_text_op(
                x + 4.0,
                line_y,
                if header { "F2" } else { "F1" },
                SHEET_ROW_SIZE,
                0.10,
                0.12,
                0.16,
                line,
            );
            pages.last_mut().unwrap().content.push_str(&op);
            line_y -= SHEET_LINE_H;
        }
        x += widths[c];
    }
    if header {
        let rule_y = y - needed + 6.0;
        let rule = format!(
            "0.72 0.77 0.85 RG 0.8 w {} {} m {} {} l S\n",
            pdf_format_num(SHEET_MARGIN),
            pdf_format_num(rule_y),
            pdf_format_num(SHEET_MARGIN + widths.iter().sum::<f64>()),
            pdf_format_num(rule_y)
        );
        pages.last_mut().unwrap().content.push_str(&rule);
    }
    y -= needed;
    y
}

fn layout_sheet_pages(title: &str, sheets: &[(String, Vec<Vec<String>>)]) -> Vec<PdfPageData> {
    let mut pages: Vec<PdfPageData> = Vec::new();
    pdf_push_page(&mut pages, SHEET_PAGE_W, SHEET_PAGE_H);
    let mut y = SHEET_TOP;
    if !title.trim().is_empty() {
        for line in pdf_wrap(title.trim(), SHEET_USABLE_W, 19.0, true) {
            if y - 24.0 < SHEET_BOTTOM {
                pdf_push_page(&mut pages, SHEET_PAGE_W, SHEET_PAGE_H);
                y = SHEET_TOP;
            }
            let op = pdf_text_op(SHEET_MARGIN, y, "F2", 19.0, 0.06, 0.07, 0.10, &line);
            pages.last_mut().unwrap().content.push_str(&op);
            y -= 24.0;
        }
        y -= 8.0;
    }
    for (sheet_index, (name, rows)) in sheets.iter().enumerate() {
        let label = if name.trim().is_empty() {
            format!("Sheet {}", sheet_index + 1)
        } else {
            name.trim().to_string()
        };
        if y - 60.0 < SHEET_BOTTOM {
            pdf_push_page(&mut pages, SHEET_PAGE_W, SHEET_PAGE_H);
            y = SHEET_TOP;
        }
        if sheet_index > 0 {
            y -= 12.0;
        }
        let accent = format!(
            "0.71 0.44 0.27 rg {} {} 3 15 re f\n",
            pdf_format_num(SHEET_MARGIN),
            pdf_format_num(y - 3.0)
        );
        pages.last_mut().unwrap().content.push_str(&accent);
        for line in pdf_wrap(&label, SHEET_USABLE_W - 10.0, 14.0, true) {
            let op = pdf_text_op(SHEET_MARGIN + 10.0, y, "F2", 14.0, 0.10, 0.12, 0.18, &line);
            pages.last_mut().unwrap().content.push_str(&op);
            y -= 18.0;
        }
        y -= 4.0;
        let ncols = sheet_column_count(rows);
        if ncols == 0 {
            let op = pdf_text_op(SHEET_MARGIN, y, "F1", SHEET_ROW_SIZE, 0.45, 0.47, 0.52, "Empty sheet");
            pages.last_mut().unwrap().content.push_str(&op);
            y -= 18.0;
            continue;
        }
        let header: Vec<String> = (0..ncols)
            .map(|c| rows.first().and_then(|row| row.get(c)).cloned().unwrap_or_default())
            .collect();
        if ncols <= SHEET_MAX_ALIGNED_COLS {
            let widths = sheet_column_widths(rows, ncols);
            y = pdf_draw_sheet_row(&mut pages, y, &widths, &header, true, false);
            for (row_index, row) in rows.iter().skip(1).enumerate() {
                let cells: Vec<String> = (0..ncols)
                    .map(|c| row.get(c).cloned().unwrap_or_default())
                    .collect();
                y = pdf_draw_sheet_row(&mut pages, y, &widths, &cells, false, row_index % 2 == 1);
            }
        } else {
            // Very wide sheets read better as pipe-separated rows than as
            // slivers too narrow to hold a word.
            for (row_index, row) in rows.iter().enumerate() {
                let line = row
                    .iter()
                    .map(|cell| cell.trim())
                    .filter(|cell| !cell.is_empty())
                    .collect::<Vec<_>>()
                    .join("  |  ");
                if line.is_empty() {
                    y -= 6.0;
                    continue;
                }
                let header_row = row_index == 0;
                for line in pdf_wrap(&line, SHEET_USABLE_W, SHEET_ROW_SIZE, header_row) {
                    if y - SHEET_LINE_H < SHEET_BOTTOM {
                        pdf_push_page(&mut pages, SHEET_PAGE_W, SHEET_PAGE_H);
                        y = SHEET_TOP;
                    }
                    let op = pdf_text_op(
                        SHEET_MARGIN,
                        y,
                        if header_row { "F2" } else { "F1" },
                        SHEET_ROW_SIZE,
                        0.10,
                        0.12,
                        0.16,
                        &line,
                    );
                    pages.last_mut().unwrap().content.push_str(&op);
                    y -= SHEET_LINE_H;
                }
                if header_row {
                    let rule_y = y + SHEET_LINE_H - 4.0;
                    let rule = format!(
                        "0.72 0.77 0.85 RG 0.8 w {} {} m {} {} l S\n",
                        pdf_format_num(SHEET_MARGIN),
                        pdf_format_num(rule_y),
                        pdf_format_num(SHEET_MARGIN + SHEET_USABLE_W),
                        pdf_format_num(rule_y)
                    );
                    pages.last_mut().unwrap().content.push_str(&rule);
                }
                y -= 2.0;
            }
        }
        y -= 6.0;
    }
    for (i, page) in pages.iter_mut().enumerate() {
        let label = format!("Page {}", i + 1);
        let width = pdf_text_width(&label, 8.0, false);
        let op = pdf_text_op(SHEET_PAGE_W / 2.0 - width / 2.0, 30.0, "F1", 8.0, 0.5, 0.5, 0.5, &label);
        page.content.push_str(&op);
    }
    pages
}

pub fn export_sheet_to_pdf_bytes(title: &str, content_json: &str) -> Result<Vec<u8>, String> {
    let sheets = parse_sheets(content_json);
    let pages = layout_sheet_pages(title, &sheets);
    Ok(build_pdf_bytes(&pages, title))
}

pub fn export_doc_to_pdf_bytes(title: &str, html_or_markdown: &str) -> Result<Vec<u8>, String> {
    let blocks = extract_blocks(html_or_markdown);
    let pages = layout_doc_pages(title, &blocks);
    Ok(build_pdf_bytes(&pages, title))
}

pub fn export_slides_to_pdf_bytes(title: &str, content_json: &str) -> Result<Vec<u8>, String> {
    let slides = parse_slides(title, content_json);
    let pages = layout_slides_pages(&slides);
    Ok(build_pdf_bytes(&pages, title))
}

pub fn export_artifact_bytes(title: &str, content_json: &str, format: &str) -> Result<Vec<u8>, String> {
    let fmt = format.trim().to_lowercase();
    match fmt.as_str() {
        "pdf" => {
            if is_slides_content(content_json) {
                export_slides_to_pdf_bytes(title, content_json)
            } else if is_sheet_content(content_json) {
                export_sheet_to_pdf_bytes(title, content_json)
            } else {
                export_doc_to_pdf_bytes(title, content_json)
            }
        }
        "docx" => export_doc_to_docx_bytes(title, content_json),
        "pptx" => export_slides_to_pptx_bytes(title, content_json),
        "xlsx" => export_sheet_to_xlsx_bytes(title, content_json),
        "csv" => Ok(export_sheet_to_csv_bytes(content_json)),
        "svg" => Ok(export_raw_text_bytes(content_json, "svg")),
        "html" => Ok(export_raw_text_bytes(content_json, "html")),
        "md" | "markdown" => {
            let blocks = extract_blocks(content_json);
            Ok(blocks_to_markdown(title, &blocks).into_bytes())
        }
        other => Err(format!("unsupported export format: {other} (expected 'docx' | 'pdf' | 'md' | 'pptx' | 'xlsx' | 'csv' | 'svg' | 'html')")),
    }
}

pub(crate) fn export_agent_artifact_to_file(
    title: &str,
    content_json: &str,
    format: &str,
) -> Result<ExportResult, String> {
    let filename: String = sanitize_filename(title).chars().take(50).collect();
    // Agent exports use a fresh filename so a repeated request preserves
    // previous exports and any user files with the same title.
    let id = uuid::Uuid::new_v4().simple().to_string();
    let path = default_export_dir().join(format!("{filename}-{id}.{format}"));
    export_artifact_to_file(
        title,
        content_json,
        format,
        Some(path.to_string_lossy().into_owned()),
    )
}

pub fn export_artifact_to_file(title: &str, content_json: &str, format: &str, output_path: Option<String>) -> Result<ExportResult, String> {
    let fmt = format.trim().to_lowercase();
    let (bytes, ext, engine): (Vec<u8>, &str, String) = match fmt.as_str() {
        "docx" => { let b = export_doc_to_docx_bytes(title, content_json)?; let engine = if officecli_available() { "officecli+native-ooxml".to_string() } else { "native-ooxml".to_string() }; (b, "docx", engine) }
        "md" | "markdown" => { let blocks = extract_blocks(content_json); (blocks_to_markdown(title, &blocks).into_bytes(), "md", "native-markdown".to_string()) }
        "pptx" => { let b = export_slides_to_pptx_bytes(title, content_json)?; (b, "pptx", "native-ooxml".to_string()) }
        "pdf" => { let b = export_artifact_bytes(title, content_json, "pdf")?; (b, "pdf", "native-pdf".to_string()) }
        "xlsx" => { let b = export_sheet_to_xlsx_bytes(title, content_json)?; (b, "xlsx", "native-ooxml".to_string()) }
        "csv" => { let b = export_sheet_to_csv_bytes(content_json); (b, "csv", "native-csv".to_string()) }
        "svg" => { let b = export_raw_text_bytes(content_json, "svg"); (b, "svg", "native-raw".to_string()) }
        "html" => { let b = export_raw_text_bytes(content_json, "html"); (b, "html", "native-raw".to_string()) }
        other => return Err(format!("unsupported export format: {other} (expected 'docx' | 'pdf' | 'md' | 'pptx' | 'xlsx' | 'csv' | 'svg' | 'html')")),
    };
    let requested_path = match output_path.filter(|p| !p.trim().is_empty()) { Some(p) => PathBuf::from(p), None => { let dir = default_export_dir(); std::fs::create_dir_all(&dir).map_err(|e| format!("create export dir: {e}"))?; dir.join(format!("{}.{}", sanitize_filename(title), ext)) } };
    if let Some(parent) = requested_path.parent() { if !parent.as_os_str().is_empty() { std::fs::create_dir_all(parent).map_err(|e| format!("create export dir: {e}"))?; } }
    let path = deduplicate_export_path(&requested_path);
    std::fs::write(&path, &bytes).map_err(|e| format!("write export file: {e}"))?;
    Ok(ExportResult { path: path.to_string_lossy().to_string(), format: ext.to_string(), bytes_written: bytes.len(), engine })
}

pub fn export_doc_to_file(title: &str, html_or_markdown: &str, format: &str, output_path: Option<String>) -> Result<ExportResult, String> {
    export_artifact_to_file(title, html_or_markdown, format, output_path)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    #[test]
    fn docx_bytes_are_valid_zip_with_expected_parts() {
        let html = "<h1>My Title</h1><h2>Abstract</h2><p>Hello <b>world</b> from Apsis.</p><blockquote>A wise quote.</blockquote><ul><li>First point</li><li>Second point</li></ul>";
        let bytes = export_doc_to_docx_bytes("My Title", html).expect("docx bytes");
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("open zip");
        for name in ["[Content_Types].xml", "_rels/.rels", "word/styles.xml", "word/numbering.xml", "word/document.xml"] { assert!(archive.by_name(name).is_ok(), "missing {name}"); }
        let mut document = String::new();
        archive.by_name("word/document.xml").unwrap().read_to_string(&mut document).unwrap();
        assert!(document.contains("Hello"), "body missing: {document}");
        assert!(document.contains("world"));
        assert!(document.contains("Abstract"));
        assert!(document.contains("First point"));
        assert_eq!(document.matches("My Title").count(), 1);
        assert!(document.contains("A wise quote"));
        assert!(document.contains("My Title"));
    }
    #[test]
    fn docx_embeds_png_capture_with_caption() {
        // Real 400x200 PNG so the IHDR parse and 2:1 aspect ratio are exercised.
        const PNG: &str = concat!(
            "iVBORw0KGgoAAAANSUhEUgAAAZAAAADICAIAAABJdyC1AAACBElEQVR42u3UMQ0AAAgEsZeNMPyBCgaSJlVww6V6AF6IBIBhARgWYFgAhgVgWIBhARgWgGEB",
            "hgVgWACGBRgWgGEBGBZgWACGBWBYgGEBGBaAYQGGBWBYAIYFGBaAYQEYFmBYAIYFGJYKgGEBGBZgWACGBWBYgGEBGBaAYQGGBWBYAIYFGBaAYQEYFmBYAIYF",
            "YFiAYQEYFoBhAYYFYFgAhgUYFoBhARgWYFgAhgUYlgqAYQEYFmBYAIYFYFiAYQEYFoBhAYYFYFgAhgUYFoBhARgWYFgAhgVgWIBhARgWgGEBhgVgWACGBRgW",
            "gGEBGBZgWACGBRgWgGEBGBZgWACGBWBYgGEBGBaAYQGGBWBYAIYFGBaAYQEYFmBYAIYFYFiAYQEYFoBhAYYFYFgAhgUYFoBhARgWYFgAhgUYFoBhARgWYFgA",
            "hgVgWIBhARgWgGEBhgVgWACGBRgWgGEBGBZgWACGBWBYgGEBGBaAYQGGBWBYAIYFGBaAYQEYFmBYAIYFGBaAYQEYFmBYAIYFYFiAYQEYFoBhAYYFYFgAhgUY",
            "FoBhARgWYFgAhgVgWIBhARgWgGEBhgVgWACGBRgWgGEBGBZgWACGBRgWgGEBGBZgWACGBWBYgGEBGBaAYQGGBWBYAIYFGBaAYQEYFmBYAIYFYFiAYQEYFoBh",
            "AYYFYFgAhgUYFsCdBZOlpSx7TnxDAAAAAElFTkSuQmCC",
        );
        let html = format!(
            r#"<h1>Figures</h1><p>Evidence below.</p><figure><img src="data:image/png;base64,{PNG}" alt="Recall curve"><figcaption>Figure 1. Recall by hour.</figcaption></figure>"#
        );
        let blocks = extract_blocks(&html);
        assert_eq!(
            blocks.iter().filter(|block| matches!(block, Block::Image { .. })).count(),
            1
        );
        let bytes = export_doc_to_docx_bytes("Figures", &html).expect("docx bytes");
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("open zip");
        let mut media = Vec::new();
        {
            let mut image = archive.by_name("word/media/image1.png").expect("media part");
            image.read_to_end(&mut media).unwrap();
        }
        assert!(media.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]), "media is not a PNG");
        assert_eq!(png_dimensions(&media), Some((400, 200)));
        let mut content_types = String::new();
        archive.by_name("[Content_Types].xml").unwrap().read_to_string(&mut content_types).unwrap();
        assert!(content_types.contains(r#"Extension="png" ContentType="image/png""#));
        let mut rels = String::new();
        archive.by_name("word/_rels/document.xml.rels").unwrap().read_to_string(&mut rels).unwrap();
        assert!(rels.contains(r##"Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png""##), "rels missing image: {rels}");
        let mut document = String::new();
        archive.by_name("word/document.xml").unwrap().read_to_string(&mut document).unwrap();
        assert!(document.contains("<w:drawing>"), "no drawing: {document}");
        assert!(document.contains(r#"r:embed="rId3""#));
        assert!(document.contains("Figure 1. Recall by hour."));
        assert!(document.contains("Recall curve"));
        // A 400px capture keeps its natural width (400 * 9525 EMU) at 2:1.
        assert!(
            document.contains(r#"<wp:extent cx="3810000" cy="1905000"/>"#),
            "bad extent: {document}"
        );
    }

    #[test]
    fn docx_caps_wide_images_at_five_and_a_half_inches() {
        const PNG: &str = concat!(
            "iVBORw0KGgoAAAANSUhEUgAAAZAAAADICAIAAABJdyC1AAACBElEQVR42u3UMQ0AAAgEsZeNMPyBCgaSJlVww6V6AF6IBIBhARgWYFgAhgVgWIBhARgWgGEB",
            "hgVgWACGBRgWgGEBGBZgWACGBWBYgGEBGBaAYQGGBWBYAIYFGBaAYQEYFmBYAIYFGJYKgGEBGBZgWACGBWBYgGEBGBaAYQGGBWBYAIYFGBaAYQEYFmBYAIYF",
            "YFiAYQEYFoBhAYYFYFgAhgUYFoBhARgWYFgAhgUYlgqAYQEYFmBYAIYFYFiAYQEYFoBhAYYFYFgAhgUYFoBhARgWYFgAhgVgWIBhARgWgGEBhgVgWACGBRgW",
            "gGEBGBZgWACGBRgWgGEBGBZgWACGBWBYgGEBGBaAYQGGBWBYAIYFGBaAYQEYFmBYAIYFYFiAYQEYFoBhAYYFYFgAhgUYFoBhARgWYFgAhgUYFoBhARgWYFgA",
            "hgVgWIBhARgWgGEBhgVgWACGBRgWgGEBGBZgWACGBWBYgGEBGBaAYQGGBWBYAIYFGBaAYQEYFmBYAIYFGBaAYQEYFmBYAIYFYFiAYQEYFoBhAYYFYFgAhgUY",
            "FoBhARgWYFgAhgVgWIBhARgWgGEBhgVgWACGBRgWgGEBGBZgWACGBRgWgGEBGBZgWACGBWBYgGEBGBaAYQGGBWBYAIYFGBaAYQEYFmBYAIYFYFiAYQEYFoBh",
            "AYYFYFgAhgUYFsCdBZOlpSx7TnxDAAAAAElFTkSuQmCC",
        );
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let mut png = STANDARD.decode(PNG).unwrap();
        // Pretend the capture is 1600x800 so the 5.5in cap has to clamp it.
        png[16..20].copy_from_slice(&1600u32.to_be_bytes());
        png[20..24].copy_from_slice(&800u32.to_be_bytes());
        let html = format!(
            r#"<p>Wide</p><img src="data:image/png;base64,{}" alt="wide">"#,
            STANDARD.encode(&png)
        );
        let bytes = export_doc_to_docx_bytes("Wide", &html).unwrap();
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut document = String::new();
        archive.by_name("word/document.xml").unwrap().read_to_string(&mut document).unwrap();
        assert!(
            document.contains(r#"<wp:extent cx="5032500" cy="2516250"/>"#),
            "cap missing: {document}"
        );
    }

    #[test]
    fn docx_without_images_keeps_the_original_parts() {
        let html = "<h1>Plain</h1><p>Only text.</p>";
        let bytes = export_doc_to_docx_bytes("Plain", html).unwrap();
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        assert!(archive.by_name("word/media/image1.png").is_err());
        let mut content_types = String::new();
        archive.by_name("[Content_Types].xml").unwrap().read_to_string(&mut content_types).unwrap();
        assert!(!content_types.contains("png"));
        let mut document = String::new();
        archive.by_name("word/document.xml").unwrap().read_to_string(&mut document).unwrap();
        assert!(!document.contains("<w:drawing>"));
        let mut core = String::new();
        archive.by_name("docProps/core.xml").unwrap().read_to_string(&mut core).unwrap();
        assert!(core.contains("<dc:creator>Apsis</dc:creator>"), "creator: {core}");
        assert!(!core.contains("Kotoba"));
    }

    #[test]
    fn export_doc_to_file_writes_docx_and_md() {
        let dir = std::env::temp_dir().join(format!("kotoba-office-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let docx_path = dir.join("out.docx").to_string_lossy().to_string();
        let res = export_doc_to_file("Sample", "<h1>H</h1><p>Body text.</p>", "docx", Some(docx_path.clone())).unwrap();
        assert_eq!(res.format, "docx");
        assert!(res.bytes_written > 0);
        let bytes = std::fs::read(&docx_path).unwrap();
        assert_eq!(bytes.len(), res.bytes_written);
        assert!(zip::ZipArchive::new(Cursor::new(bytes)).is_ok());
        let md_path = dir.join("out.md").to_string_lossy().to_string();
        let res = export_doc_to_file("Sample", "# Heading\n\nSome paragraph.", "md", Some(md_path.clone())).unwrap();
        assert_eq!(res.format, "md");
        let md = std::fs::read_to_string(&md_path).unwrap();
        assert!(md.contains("Heading") && md.contains("Some paragraph"));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn sanitizes_filename_and_handles_markdown() {
        assert_eq!(sanitize_filename("Sleep & Study - Report!"), "Sleep-Study-Report");
        let bytes = export_doc_to_docx_bytes("T", "# Heading\n\nHello markdown.").unwrap();
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut document = String::new();
        archive.by_name("word/document.xml").unwrap().read_to_string(&mut document).unwrap();
        assert!(document.contains("Hello markdown"));
    }
    /// Reference implementation: the original splitter, which lowercased the
    /// whole remaining tail once per block. Kept only so parity can be proven.
    /// Note this version is lossy for length-changing lowercase
    /// (`İ` -> `i̇`), so parity is asserted against the *fixed* expectation:
    /// text is never dropped and all chunks stay one-to-one.
    fn split_html_blocks_reference(html: &str) -> Vec<String> {
        let mut chunks = Vec::new();
        let mut rest = html.trim();
        loop {
            let lt = match rest.find('<') { Some(i) => i, None => { if !rest.trim().is_empty() { chunks.push(rest.to_string()); } break; } };
            if lt > 0 && !rest[..lt].trim().is_empty() { chunks.push(rest[..lt].to_string()); }
            rest = &rest[lt..];
            let tag_open_end = match rest.find('>') { Some(i) => i, None => break };
            let tag_name: String = rest[1..tag_open_end].split_whitespace().next().unwrap_or("").trim_end_matches('/').to_lowercase();
            let block_tags = ["h1", "h2", "h3", "p", "li", "blockquote", "div", "ul", "ol", "figure", "figcaption", "img"];
            if !block_tags.contains(&tag_name.as_str()) { rest = &rest[tag_open_end + 1..]; continue; }
            if tag_name == "img" {
                chunks.push(rest[..tag_open_end + 1].to_string());
                rest = &rest[tag_open_end + 1..];
                continue;
            }
            let close = format!("</{}", tag_name);
            // ASCII-only, length-preserving scan (the old code lowercased the
            // whole tail; same offsets for ASCII, and safe for Unicode).
            let mirror = ascii_lowercase_mirror(rest);
            if let Some(ci) = find_ascii_case_insensitive(&mirror, &close) {
                let close_end = rest[ci..].find('>').map(|i| ci + i + 1).unwrap_or(rest.len());
                if tag_name == "ul" || tag_name == "ol" {
                    let inner = &rest[tag_open_end + 1..ci];
                    for li in inner.split("<li") {
                        let li_text = li.split_once('>').map(|(_, rest)| rest).unwrap_or(li);
                        let cleaned = li_text.split("</li").next().unwrap_or(li_text);
                        if !cleaned.trim().is_empty() { chunks.push(format!("<li>{}</li>", cleaned)); }
                    }
                } else { chunks.push(rest[..close_end].to_string()); }
                rest = &rest[close_end..];
            } else { chunks.push(rest.to_string()); break; }
        }
        chunks
    }

    /// Block-tag soup plus malformed fragments; every case must split
    /// identically to the reference and lose no input text.
    fn splitter_parity_corpus() -> Vec<String> {
        let mut corpus = vec![
            "<h1>My Title</h1><h2>Abstract</h2><p>Hello <b>world</b> from Apsis.</p><blockquote>A wise quote.</blockquote><ul><li>First point</li><li>Second point</li></ul>".to_string(),
            "<p>A</p><p>B</p>".to_string(),
            "<DIV class=\"x\"><P>Upper case tags</P></DIV>".to_string(),
            "<ul><li>One</li></ul><ol><li>Two</li></ol>".to_string(),
            "<P>Upper close</P><p>lower close</p>".to_string(),
            "<span>ignored</span><p>kept</p>".to_string(),
            "<p>unclosed paragraph".to_string(),
            "<p></p><p> </p><p>after empties</p>".to_string(),
            "plain text only, no tags".to_string(),
            "   ".to_string(),
            "".to_string(),
            "<figure><img src=\"x\" alt=\"a\"><figcaption>Cap</figcaption></figure>".to_string(),
            "<p class=\"a\">attr <FIGCAPTION>upper</FIGCAPTION></p>".to_string(),
            "<p>outer <b>bold</b> tail</p>".to_string(),
            "<h1>İstanbul</h1><p>Metin ẞtraße café</p><ul><li>İİ</li></ul>".to_string(),
        ];
        // Non-ASCII cases: these are where tail-lowercasing shifted offsets.
        for text in [
            "İstanbul",
            "İİ",
            "ẞtraße",
            "KELVIN \u{212a}",
            "ﬁle ﬁ",
            "日本語のテキスト",
            "café au lait",
            "Ελληνικά",
            "İİİİİİİİİİİİİİİİİİİİ",
        ] {
            corpus.push(format!("<p>{text}</p><p>tail</p>"));
            corpus.push(format!("<h2>{text}</h2><div>after</div>"));
            corpus.push(format!("<p>lead</p><figcaption>{text}</figcaption>"));
            corpus.push(format!("<ul><li>{text}</li></ul><p>tail</p>"));
        }
        corpus
    }

    #[test]
    fn split_html_blocks_matches_reference_for_every_case() {
        for html in splitter_parity_corpus() {
            let expected = split_html_blocks_reference(&html);
            let actual = split_html_blocks(&html);
            assert_eq!(actual, expected, "chunk mismatch for {html:?}");
        }
    }

    /// The old tail-lowercasing lost text (or split a char boundary) whenever a
    /// length-changing lowercase appeared before the closing tag. Nothing may be
    /// dropped now, and every non-structural character must survive.
    #[test]
    fn split_html_blocks_keeps_unicode_text_intact() {
        for (html, needles) in [
            ("<p>İİ</p><p>tail</p>", ["İİ", "tail"]),
            ("<h1>ẞtraße</h1><p>tail</p>", ["ẞtraße", "tail"]),
            ("<p>İstanbul</p><p>B</p>", ["İstanbul", "B"]),
            ("<div>KELVIN \u{212a}</div><p>after</p>", ["KELVIN", "after"]),
        ] {
            let chunks = split_html_blocks(html);
            let joined = chunks.concat();
            for needle in needles {
                assert!(joined.contains(needle), "lost {needle:?} from {html:?} -> {chunks:?}");
            }
        }
        // A caption with an offset-shifting char must still reach the docx writer.
        let html = "<h1>T</h1><figure><img src=\"x\"><figcaption>İİ</figcaption></figure><p>tail</p>";
        let bytes = export_doc_to_docx_bytes("T", html).expect("docx bytes");
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("open zip");
        let mut document = String::new();
        archive.by_name("word/document.xml").unwrap().read_to_string(&mut document).unwrap();
        assert!(document.contains("İİ"), "caption lost: {document}");
        assert!(document.contains("tail"), "trailing paragraph lost: {document}");
    }

    /// Reproducible large-document benchmark (equal output, real time).
    ///
    /// Run with:
    /// `cargo test --release office::tests::docx_large_paragraph_soup_timing -- --ignored --nocapture`
    ///
    /// It builds a ~2.4 MB HTML body (the size seen in real export fixtures),
    /// checks the new splitter against the reference for the same input, then
    /// times both splitters over the identical string and asserts identical
    /// chunks. The old implementation lowercased the remaining tail per block,
    /// which is quadratic; the printed ratio should be roughly
    /// `paragraphs * cost(lowercase of remaining tail)`.
    #[test]
    #[ignore]
    fn docx_large_paragraph_soup_timing() {
        use std::time::Instant;
        const PARAGRAPHS: usize = 4_000;
        let body = "Lorem ipsum dolor sit amet, consectetur adipiscing elit. \u{0130}d, \u{1e9e}tra\u{00df}e, caf\u{00e9}. ";
        let mut html = String::with_capacity(PARAGRAPHS * body.len() + 4_096);
        html.push_str("<h1>Benchmark Document</h1>");
        for index in 0..PARAGRAPHS {
            html.push_str(&format!("<p>{index}: {body}</p>"));
            if index % 50 == 0 { html.push_str("<ul><li>bullet one</li><li>bullet two</li></ul>"); }
        }
        let bytes_len = html.len();

        let started = Instant::now();
        let reference = split_html_blocks_reference(&html);
        let reference_time = started.elapsed();

        let started = Instant::now();
        let actual = split_html_blocks(&html);
        let actual_time = started.elapsed();

        assert_eq!(actual, reference, "splitter output diverged under load");
        assert!(!actual.is_empty());

        let started = Instant::now();
        let docx = export_doc_to_docx_bytes("Benchmark Document", &html).expect("docx bytes");
        let export_time = started.elapsed();
        assert!(docx.len() > bytes_len / 2, "docx unexpectedly small: {}", docx.len());

        println!(
            "html {:>9} bytes | split reference {:>10?} | split optimized {:>10?} | docx ({:>9} bytes) {:>10?}",
            bytes_len, reference_time, actual_time, docx.len(), export_time
        );
    }

    #[test]
    fn pptx_bytes_are_valid_zip_with_expected_parts() {
        let content = r#"{"theme":"sumi","slides":[{"id":"slide-1","title":"My First Slide","subtitle":"A subtitle","bullets":["One","Two"],"notes":"note","html":"<div>html</div>"},{"id":"slide-2","title":"Second","subtitle":"","bullets":["Alpha"],"notes":"","html":""}]}"#;
        let bytes = export_slides_to_pptx_bytes("My Deck", content).expect("pptx bytes");
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("open zip");
        for name in ["[Content_Types].xml", "_rels/.rels", "ppt/presentation.xml", "ppt/_rels/presentation.xml.rels", "ppt/slideMasters/slideMaster1.xml", "ppt/slideMasters/_rels/slideMaster1.xml.rels", "ppt/slideLayouts/slideLayout1.xml", "ppt/slideLayouts/_rels/slideLayout1.xml.rels", "ppt/theme/theme1.xml", "ppt/slides/slide1.xml", "ppt/slides/slide2.xml", "ppt/slides/_rels/slide1.xml.rels"] { assert!(archive.by_name(name).is_ok(), "missing {name}"); }
        let mut presentation = String::new();
        archive.by_name("ppt/presentation.xml").unwrap().read_to_string(&mut presentation).unwrap();
        assert!(presentation.contains("12192000") && presentation.contains("6858000"), "bad slide size: {presentation}");
        let mut slide1 = String::new();
        archive.by_name("ppt/slides/slide1.xml").unwrap().read_to_string(&mut slide1).unwrap();
        assert!(slide1.contains("My First Slide"), "slide title missing: {slide1}");
        assert!(slide1.contains("A subtitle"));
        assert!(slide1.contains("One") && slide1.contains("Two"));
    }
    #[test]
    fn xlsx_bytes_are_valid_zip_with_formulas_and_numbers() {
        let content = r#"{"sheets":[{"name":"Cohort Data","rows":[["Student","Sleep Hrs","Recall %","Study Hrs"],["A. Sato","8.2","92","3.5"],["Average","=AVERAGE(B2:B2)","=AVERAGE(C2:C2)","=AVERAGE(D2:D2)"]]}]}"#;
        let bytes = export_sheet_to_xlsx_bytes("Experiment Tracker", content).expect("xlsx bytes");
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("open zip");
        for name in ["[Content_Types].xml", "_rels/.rels", "xl/workbook.xml", "xl/_rels/workbook.xml.rels", "xl/styles.xml", "xl/worksheets/sheet1.xml"] { assert!(archive.by_name(name).is_ok(), "missing {name}"); }
        let mut workbook = String::new();
        archive.by_name("xl/workbook.xml").unwrap().read_to_string(&mut workbook).unwrap();
        assert!(workbook.contains("Cohort Data"));
        let mut sheet1 = String::new();
        archive.by_name("xl/worksheets/sheet1.xml").unwrap().read_to_string(&mut sheet1).unwrap();
        assert!(sheet1.contains("<v>8.2</v>"), "numeric missing: {sheet1}");
        assert!(sheet1.contains("<f>AVERAGE(B2:B2)</f>"), "formula missing: {sheet1}");
        assert!(sheet1.contains("<f>AVERAGE(C2:C2)</f>"));
        let content2 = r#"{"sheets":[{"name":"Cohort Data","rows":[["Student","Sleep Hrs"],["A. Sato","8.2"],["M. Chen","6.1"],["Average","=AVERAGE(B2:B3)"]]}]}"#;
        let bytes2 = export_sheet_to_xlsx_bytes("T", content2).expect("xlsx2");
        let mut a2 = zip::ZipArchive::new(Cursor::new(bytes2)).unwrap();
        let mut s2 = String::new();
        a2.by_name("xl/worksheets/sheet1.xml").unwrap().read_to_string(&mut s2).unwrap();
        assert!(s2.contains("<f>AVERAGE(B2:B3)</f>"));
        // CSV
        let csv = export_sheet_to_csv_bytes(content);
        let csv_text = String::from_utf8(csv).unwrap();
        assert!(csv_text.contains("Student,Sleep Hrs"));
        assert!(csv_text.contains("A. Sato,8.2"));
        // raw svg/html
        let raw = r#"{"svg":"<svg><rect/></svg>","html":"<html><body>hi</body></html>"}"#;
        assert_eq!(String::from_utf8(export_raw_text_bytes(raw, "svg")).unwrap(), "<svg><rect/></svg>");
        assert_eq!(String::from_utf8(export_raw_text_bytes(raw, "html")).unwrap(), "<html><body>hi</body></html>");
    }
    #[test]
    fn pdf_export_of_doc_has_header_xref_and_multipage_text() {
        let mut html = String::from("<h1>Research Report</h1><h2>Introduction</h2>");
        for i in 0..120 {
            html.push_str(&format!("<p>Paragraph {i}: Lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor incididunt ut labore et dolore magna aliqua to keep this paragraph long enough to wrap across multiple lines on the PDF page.</p>"));
            if i % 10 == 0 {
                html.push_str("<ul><li>first bullet point</li><li>second bullet point</li></ul>");
            }
            if i % 25 == 0 {
                html.push_str("<blockquote>A quoted observation about sleep and recall.</blockquote>");
            }
        }
        html.push_str("<h3>Detail</h3><p>Final closing paragraph with searchable marker ZQXJ unique.</p>");
        let bytes = export_doc_to_pdf_bytes("Research Report", &html).expect("pdf bytes");
        assert!(bytes.starts_with(b"%PDF-1.4"), "missing header: {:?}", &bytes[..bytes.len().min(16)]);
        let text = String::from_utf8_lossy(&bytes).into_owned();
        assert!(text.contains("%%EOF"), "missing EOF");
        assert!(text.contains("Research Report"), "title missing");
        assert!(text.contains("Introduction"), "heading missing");
        assert!(text.contains("ZQXJ unique"), "body text missing");
        assert!(text.contains("Helvetica"), "font missing");
        assert!(text.contains("xref"), "xref missing");
        assert!(text.contains("/Pages"), "pages tree missing");
        assert!(text.contains("612 792") || text.contains("612"), "letter size missing");
        let page_count = text.matches("/Type /Page ").count();
        assert!(page_count >= 2, "expected multi-page, got {page_count} pages");
        let pages_count_line = text.contains("/Count");
        assert!(pages_count_line, "page count missing");
    }
    #[test]
    fn pdf_export_of_slides_is_landscape_one_slide_per_page() {
        let content = r#"{"slides":[{"title":"Sleep Study Findings","kicker":"RESEARCH","subtitle":"What 120 nights showed","stat":"92%","stat_label":"recall after 8 hours","bullets":["Longer sleep improved recall","Short nights hurt more"],"notes":"Mention the 92 percent headline first","html":""},{"title":"Second Slide","subtitle":"More detail","bullets":["Alpha bullet","Beta bullet"],"notes":"","html":""}]}"#;
        let bytes = export_slides_to_pdf_bytes("My Deck", content).expect("slides pdf");
        assert!(bytes.starts_with(b"%PDF-1.4"), "missing pdf header");
        let text = String::from_utf8_lossy(&bytes).into_owned();
        assert!(text.contains("%%EOF"));
        assert!(text.contains("Sleep Study Findings"), "slide 1 title missing");
        assert!(text.contains("Second Slide"), "slide 2 title missing");
        assert!(text.contains("92%"), "stat missing");
        assert!(text.contains("Mention the 92 percent headline"), "notes footer missing");
        assert!(text.contains("792"), "landscape width missing");
        assert!(text.contains("446"), "landscape height missing");
        assert_eq!(text.matches("/Type /Page ").count(), 2, "one page per slide");
        assert!(text.contains("/MediaBox [0 0 792 446]"), "landscape mediabox missing");
    }
    #[test]
    fn pptx_with_inline_png_writes_media_and_drawing() {
        const PNG: &str = concat!(
            "iVBORw0KGgoAAAANSUhEUgAAAZAAAADICAIAAABJdyC1AAACBElEQVR42u3UMQ0AAAgEsZeNMPyBCgaSJlVww6V6AF6IBIBhARgWYFgAhgVgWIBhARgWgGEB",
            "hgVgWACGBRgWgGEBGBZgWACGBWBYgGEBGBaAYQGGBWBYAIYFGBaAYQEYFmBYAIYFGJYKgGEBGBZgWACGBWBYgGEBGBaAYQGGBWBYAIYFGBaAYQEYFmBYAIYF",
            "YFiAYQEYFoBhAYYFYFgAhgUYFoBhARgWYFgAhgUYlgqAYQEYFmBYAIYFYFiAYQEYFoBhAYYFYFgAhgUYFoBhARgWYFgAhgVgWIBhARgWgGEBhgVgWACGBRgW",
            "gGEBGBZgWACGBRgWgGEBGBZgWACGBWBYgGEBGBaAYQGGBWBYAIYFGBaAYQEYFmBYAIYFYFiAYQEYFoBhAYYFYFgAhgUYFoBhARgWYFgAhgUYFoBhARgWYFgA",
            "hgVgWIBhARgWgGEBhgVgWACGBRgWgGEBGBZgWACGBWBYgGEBGBaAYQGGBWBYAIYFGBaAYQEYFmBYAIYFGBaAYQEYFmBYAIYFYFiAYQEYFoBhAYYFYFgAhgUY",
            "FoBhARgWYFgAhgVgWIBhARgWgGEBhgVgWACGBRgWgGEBGBZgWACGBRgWgGEBGBZgWACGBWBYgGEBGBaAYQGGBWBYAIYFGBaAYQEYFmBYAIYFYFiAYQEYFoBh",
            "AYYFYFgAhgUYFsCdBZOlpSx7TnxDAAAAAElFTkSuQmCC",
        );
        let content = format!(r#"{{"slides":[{{"title":"Chart Deck","subtitle":"Evidence","bullets":["Recall rose"],"notes":"","html":"<div><img src=\"data:image/png;base64,{PNG}\" alt=\"Recall chart\"></div>"}}]}}"#);
        let bytes = export_slides_to_pptx_bytes("Chart Deck", &content).expect("pptx bytes");
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("open zip");
        let mut media = Vec::new();
        {
            let mut image = archive.by_name("ppt/media/image1.png").expect("media part");
            image.read_to_end(&mut media).unwrap();
        }
        assert!(media.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]), "media is not a PNG");
        let mut content_types = String::new();
        archive.by_name("[Content_Types].xml").unwrap().read_to_string(&mut content_types).unwrap();
        assert!(content_types.contains("Extension=\"png\""), "png content type missing: {content_types}");
        assert!(content_types.contains("image/png"), "png mime missing: {content_types}");
        let mut slide_xml = String::new();
        archive.by_name("ppt/slides/slide1.xml").unwrap().read_to_string(&mut slide_xml).unwrap();
        assert!(slide_xml.contains("<p:pic>"), "drawing missing: {slide_xml}");
        assert!(slide_xml.contains("r:embed=\"rId2\""), "embed rel missing: {slide_xml}");
        let mut rels = String::new();
        archive.by_name("ppt/slides/_rels/slide1.xml.rels").unwrap().read_to_string(&mut rels).unwrap();
        assert!(rels.contains("../media/image1.png"), "slide rel missing: {rels}");
        assert!(rels.contains("relationships/image"), "image rel type missing: {rels}");
    }

    #[test]
    fn sheet_pdf_export_renders_cell_text_not_raw_workbook_json() {
        let content = r#"{"sheets":[{"name":"Q1 Budget","rows":[["Item","Amount","Notes"],["Coffee beans","42.5","Wholesale order"],["Total","=SUM(B2:B2)","Auto-calculated"]]}]}"#;
        let bytes = export_artifact_bytes("Budget", content, "pdf").expect("sheet pdf");
        assert!(bytes.starts_with(b"%PDF-1.4"), "missing pdf header");
        let text = String::from_utf8_lossy(&bytes);
        for expected in [
            "Budget",
            "Q1 Budget",
            "Item",
            "Amount",
            "Notes",
            "Coffee beans",
            "42.5",
            "Wholesale order",
            "Auto-calculated",
            "=SUM\\(B2:B2\\)",
        ] {
            assert!(text.contains(expected), "sheet pdf missing {expected:?}");
        }
        assert!(!text.contains("{\"sheets\""), "raw workbook JSON leaked into the PDF");
        assert!(!text.contains('{'), "raw JSON brace leaked into the PDF");
        assert!(!text.contains("\"rows\""), "raw workbook keys leaked into the PDF");
    }

    #[test]
    fn design_svg_export_wraps_html_artboards_in_foreign_object() {
        let content = serde_json::json!({
            "title": "Poster",
            "width": 1200,
            "height": 800,
            "html": "<div class=\"card\"><h1>Hello artboard</h1></div>"
        })
        .to_string();
        let svg = String::from_utf8(export_raw_text_bytes(&content, "svg")).unwrap();
        assert!(
            svg.starts_with(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="800" viewBox="0 0 1200 800">"#
            ),
            "unexpected svg wrapper: {svg}"
        );
        assert!(svg.contains(r#"<foreignObject width="100%" height="100%">"#), "missing foreignObject: {svg}");
        assert!(svg.contains(r#"<div xmlns="http://www.w3.org/1999/xhtml">"#), "missing xhtml div: {svg}");
        assert!(svg.contains("<h1>Hello artboard</h1>"), "artboard HTML missing: {svg}");
        assert!(svg.ends_with("</svg>"), "svg not closed: {svg}");

        // A payload that already carries real SVG is passed through untouched.
        let raw = serde_json::json!({"svg": "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect/></svg>"}).to_string();
        assert_eq!(
            String::from_utf8(export_raw_text_bytes(&raw, "svg")).unwrap(),
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect/></svg>"
        );
    }

    #[test]
    fn export_deduplicates_filenames_instead_of_overwriting() {
        let dir = std::env::temp_dir().join(format!(
            "kotoba-office-dedupe-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let original = dir.join("Report.docx");
        std::fs::write(&original, b"user file").unwrap();

        let requested = original.to_string_lossy().into_owned();
        let first = export_artifact_to_file("Report", "<p>First export</p>", "docx", Some(requested.clone())).unwrap();
        assert!(first.path.ends_with("Report (1).docx"), "first export path: {}", first.path);
        assert_eq!(
            std::fs::read(&original).unwrap().as_slice(),
            b"user file".as_slice(),
            "existing user file was overwritten"
        );
        assert!(Path::new(&first.path).exists());

        let second = export_artifact_to_file("Report", "<p>Second export</p>", "docx", Some(requested)).unwrap();
        assert!(second.path.ends_with("Report (2).docx"), "second export path: {}", second.path);
        assert_ne!(first.path, second.path);
        assert!(Path::new(&second.path).exists());
    }

    #[test]
    fn csv_export_uses_cached_formula_values_and_escapes_quotes_and_commas() {
        let content = serde_json::json!({
            "sheets": [{
                "name": "Costs",
                "rows": [
                    ["Item", "Amount"],
                    ["Coffee, large", {"formula": "=SUM(B3:B4)", "value": "12.5"}],
                    ["Quote \"special\"", {"f": "=B2*2"}]
                ]
            }]
        })
        .to_string();
        let csv = String::from_utf8(export_sheet_to_csv_bytes(&content)).unwrap();
        assert!(csv.contains("\"Coffee, large\",12.5"), "comma/cached formula escaping failed: {csv}");
        assert!(!csv.contains("=SUM(B3:B4)"), "cached formula source leaked: {csv}");
        assert!(csv.contains("\"Quote \"\"special\"\"\",=B2*2"), "quote escaping failed: {csv}");
    }
}


