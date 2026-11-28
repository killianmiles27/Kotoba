//! File ingestion + knowledge-base extraction (pure Rust, no new crates).
//!
//! Uses only `std` + the already-declared `zip` / `serde` / `serde_json`
//! crates. Hand-rolled base64 (RFC 4648) so no extra dependency is needed.
//!
//! Provides:
//! - [`ExtractedFile`] + [`extract_file_from_path`] for `.txt/.md/.csv/.tsv/
//!   .json/.xml/.html/.htm` (UTF-8 lossy, HTML tag stripping), `.docx`
//!   (`word/document.xml`), `.xlsx` (`xl/sharedStrings.xml` + sheets TSV),
//!   `.pptx` (`<a:t>` per slide), `.pdf` (lightweight Tj/TJ scan with
//!   graceful fallback), and images (base64 for multimodal providers).
//! - [`chunk_text`] paragraph/sentence-aware chunking (~1200/150 defaults).
//! - [`scan_folder_files`] recursive, pruned folder scan for mounts.

use std::io::Read;
use std::path::{Path, PathBuf};

/// Default chunk size for [`chunk_text`] callers (characters).
pub const DEFAULT_CHUNK_CHARS: usize = 1200;
/// Default overlap for [`chunk_text`] callers (characters).
pub const DEFAULT_OVERLAP: usize = 150;
/// Maximum image payload that is base64-encoded (4 MiB).
pub const MAX_IMAGE_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum single file considered during a folder scan (8 MiB).
pub const MAX_SCAN_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Cap for text/office/PDF extraction reads (16 MiB) to avoid OOM on huge files.
const MAX_TEXT_READ_BYTES: u64 = 16 * 1024 * 1024;

/// Extraction result for a single file. `byte_size` is the on-disk size.
/// `image_base64` is only populated for bounded images (see [`MAX_IMAGE_BYTES`]).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct ExtractedFile {
    pub filename: String,
    pub mime_type: String,
    pub extracted_text: String,
    pub image_base64: Option<String>,
    pub byte_size: usize,
}

/// MIME type for a (lower-cased) extension, `None` when unsupported.
fn mime_for_extension(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "txt" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "json" => "application/json",
        "xml" => "application/xml",
        "html" | "htm" => "text/html",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        _ => return None,
    })
}

/// True when the extension (lower-cased, no dot) yields extractable document text.
pub fn is_supported_doc_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "txt" | "md" | "csv" | "tsv" | "json" | "xml" | "html" | "htm" | "docx" | "xlsx"
            | "pptx" | "pdf"
    )
}

/// Human-readable list of supported extensions (for errors).
const SUPPORTED_EXTENSIONS: &str =
    "txt, md, csv, tsv, json, xml, html, htm, docx, xlsx, pptx, pdf, png, jpg, jpeg, webp";

/// Extract text / image payload from `path`. Pure file I/O, no UI dependencies.
pub fn extract_file_from_path(path: &Path) -> Result<ExtractedFile, String> {
    let filename = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let ext = path
        .extension()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let mime_type = mime_for_extension(&ext).ok_or_else(|| {
        if ext.is_empty() {
            format!("no extension: cannot determine file type for {filename}")
        } else {
            format!(
                "unsupported file type: .{ext} (supported: {SUPPORTED_EXTENSIONS})"
            )
        }
    })?;
    let byte_size = std::fs::metadata(path)
        .map(|m| m.len() as usize)
        .unwrap_or(0);

    let extracted_text = match ext.as_str() {
        "txt" | "md" | "csv" | "tsv" | "json" | "xml" => {
            let bytes = read_file_bytes(path, MAX_TEXT_READ_BYTES)?;
            String::from_utf8_lossy(&bytes).into_owned()
        }
        "html" | "htm" => {
            let bytes = read_file_bytes(path, MAX_TEXT_READ_BYTES)?;
            strip_html(&String::from_utf8_lossy(&bytes))
        }
        "docx" => extract_docx_text(path)?,
        "xlsx" => extract_xlsx_text(path)?,
        "pptx" => extract_pptx_text(path)?,
        "pdf" => {
            let bytes = read_file_bytes(path, MAX_TEXT_READ_BYTES)?;
            let text = extract_pdf_text_from_bytes(&bytes);
            if text.trim().is_empty() {
                pdf_fallback_message()
            } else {
                text
            }
        }
        "png" | "jpg" | "jpeg" | "webp" => {
            // Images carry no extractable text; the base64 payload is what
            // multimodal providers inspect. `extracted_text` stays empty.
            String::new()
        }
        _ => unreachable!("mime checked above"),
    };

    // Image base64 payload (bounded): kept separate so large images never
    // bloat the DB or the prompt. Oversized images yield `None` (not an
    // error) so the attachment row can still be stored without the payload.
    let image_base64 = if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
        if (byte_size as u64) > MAX_IMAGE_BYTES {
            None
        } else {
            let bytes = read_file_bytes(path, MAX_IMAGE_BYTES)?;
            Some(base64_encode(&bytes))
        }
    } else {
        None
    };

    Ok(ExtractedFile {
        filename,
        mime_type: mime_type.to_string(),
        extracted_text,
        image_base64,
        byte_size,
    })
}

fn read_file_bytes(path: &Path, max_bytes: u64) -> Result<Vec<u8>, String> {
    let mut file = std::fs::File::open(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    let limit = max_bytes.saturating_add(1).min(usize::MAX as u64) as usize;
    file.take(limit as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if (bytes.len() as u64) > max_bytes {
        return Err(format!(
            "file too large (>{max_bytes} bytes): {}",
            path.display()
        ));
    }
    Ok(bytes)
}

// ---------------------------------------------------------------------------
// Text / HTML helpers
// ---------------------------------------------------------------------------

/// Strip HTML to clean text: drop script/style, map block boundaries to
/// newlines, remove tags, unescape entities, collapse whitespace.
fn strip_html(html: &str) -> String {
    // Remove <script>…</script> and <style>…</style> (case-insensitive).
    let mut s = remove_tag_block_until(html, "script");
    s = remove_tag_block_until(&s, "style");

    // Block boundaries become newlines so paragraphs survive stripping.
    for tag in [
        "<br>", "<br/>", "<br />", "</p>", "</div>", "</li>", "</tr>", "</h1>", "</h2>",
        "</h3>", "</h4>", "</h5>", "</h6>", "</blockquote>", "</pre>", "</section>",
        "</article>", "</header>", "</footer>",
    ] {
        s = replace_case_insensitive(&s, tag, "\n");
    }
    for tag in ["<p>", "<p >", "<div>", "<li>", "<h1>", "<h2>", "<h3>", "<h4>", "<h5>"] {
        s = replace_case_insensitive(&s, tag, "\n");
    }

    let no_tags = strip_xml_tags(&s);
    let decoded = unescape_html(&no_tags);
    collapse_whitespace(&decoded)
}

fn remove_tag_block_until(html: &str, tag: &str) -> String {
    // Simple case-insensitive scan for <tag ...> ... </tag>.
    let lower = html.to_ascii_lowercase();
    let open_pat = format!("<{tag}");
    let close_pat = format!("</{tag}>");
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;
    loop {
        if let Some(open_rel) = lower[cursor..].find(&open_pat) {
            let open = cursor + open_rel;
            if let Some(close_rel) = lower[open..].find(&close_pat) {
                out.push_str(&html[cursor..open]);
                let after = open + close_rel + close_pat.len();
                cursor = after;
                continue;
            }
        }
        out.push_str(&html[cursor..]);
        break;
    }
    out
}

fn replace_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    let lower_h = haystack.to_ascii_lowercase();
    let lower_n = needle.to_ascii_lowercase();
    if !lower_h.contains(&lower_n) {
        return haystack.to_string();
    }
    let mut out = String::with_capacity(haystack.len());
    let mut cursor = 0usize;
    while let Some(rel) = lower_h[cursor..].find(&lower_n) {
        let idx = cursor + rel;
        out.push_str(&haystack[cursor..idx]);
        out.push_str(replacement);
        cursor = idx + needle.len();
    }
    out.push_str(&haystack[cursor..]);
    out
}

/// Remove every `<…>` tag, preserving the text between tags.
fn strip_xml_tags(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut in_tag = false;
    for ch in xml.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

/// Unescape the common XML/HTML entities plus numeric character references.
fn unescape_html(s: &str) -> String {
    let mut out = s.to_string();
    out = out.replace("&nbsp;", " ");
    out = out.replace("&lt;", "<");
    out = out.replace("&gt;", ">");
    out = out.replace("&quot;", "\"");
    out = out.replace("&apos;", "'");
    out = out.replace("&#39;", "'");
    out = out.replace("&amp;", "&");
    unescape_numeric_refs(&out)
}

fn unescape_numeric_refs(s: &str) -> String {
    // Handle &#123; and &#x1F600; / &#X…;
    if !s.contains("&#") {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("&#") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..]; // after "&#"
        let is_hex = after.starts_with('x') || after.starts_with('X');
        let digits: &str = if is_hex { &after[1..] } else { after };
        let Some(semi) = digits.find(';') else {
            // Malformed (no ';'): emit the "&#" literally and keep scanning.
            out.push_str("&#");
            rest = after;
            continue;
        };
        // `consumed` is relative to `digits`; map it back onto `after`.
        let prefix_len = if is_hex { 1 } else { 0 };
        let consumed_in_after = prefix_len + semi + 1; // +1 for ';'
        let num = &digits[..semi];
        let parsed = if num.is_empty() {
            None
        } else if is_hex {
            u32::from_str_radix(num, 16).ok()
        } else {
            num.parse::<u32>().ok()
        };
        if let Some(chr) = parsed.and_then(char::from_u32) {
            out.push(chr);
            rest = &after[consumed_in_after..];
            continue;
        }
        // Not a valid ref: emit literally up to and including ';'.
        let literal_end = consumed_in_after; // index into `after`
        out.push_str("&#");
        out.push_str(&after[..literal_end]);
        rest = &after[literal_end..];
    }
    out.push_str(rest);
    out
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut empty_lines = 0usize;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            empty_lines += 1;
            if empty_lines <= 1 {
                out.push('\n');
            }
            continue;
        }
        empty_lines = 0;
        // Collapse runs of spaces inside a line.
        let mut last_ws = false;
        for ch in trimmed.chars() {
            if ch.is_whitespace() {
                if !last_ws {
                    out.push(' ');
                }
                last_ws = true;
            } else {
                out.push(ch);
                last_ws = false;
            }
        }
        out.push('\n');
    }
    // Trim leading/trailing blank lines.
    while out.starts_with('\n') {
        out.remove(0);
    }
    while out.ends_with('\n') {
        out.pop();
    }
    out
}

// ---------------------------------------------------------------------------
// OOXML (.docx / .xlsx / .pptx) via zip
// ---------------------------------------------------------------------------

fn open_zip(path: &Path) -> Result<zip::ZipArchive<std::fs::File>, String> {
    let file = std::fs::File::open(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    zip::ZipArchive::new(file).map_err(|e| format!("invalid zip archive {}: {e}", path.display()))
}

fn read_zip_entry(archive: &mut zip::ZipArchive<std::fs::File>, name: &str) -> Option<String> {
    let mut entry = archive.by_name(name).ok()?;
    let mut s = String::new();
    entry.read_to_string(&mut s).ok()?;
    Some(s)
}

fn zip_entry_exists(archive: &mut zip::ZipArchive<std::fs::File>, name: &str) -> bool {
    archive.by_name(name).is_ok()
}

/// Extract `word/document.xml` as paragraphs, preserving `<w:p>` breaks.
fn extract_docx_text(path: &Path) -> Result<String, String> {
    let mut archive = open_zip(path)?;
    let xml = read_zip_entry(&mut archive, "word/document.xml")
        .ok_or_else(|| "invalid docx: missing word/document.xml".to_string())?;
    Ok(docx_document_xml_to_text(&xml))
}

fn docx_document_xml_to_text(xml: &str) -> String {
    let with_breaks = xml
        .replace("</w:p>", "\n\n")
        .replace("<w:tab/>", "\t")
        .replace("<w:tab />", "\t")
        .replace("<w:br/>", "\n")
        .replace("<w:br />", "\n");
    let text = unescape_html(&strip_xml_tags(&with_breaks));
    collapse_whitespace(&text)
}

/// Extract an `.xlsx` as clean tab-separated rows per sheet.
fn extract_xlsx_text(path: &Path) -> Result<String, String> {
    let mut archive = open_zip(path)?;
    let shared = read_zip_entry(&mut archive, "xl/sharedStrings.xml")
        .map(|xml| parse_xlsx_shared_strings(&xml))
        .unwrap_or_default();

    // Collect sheet names in index order.
    let mut sheet_names: Vec<String> = Vec::new();
    for idx in 0..archive.len() {
        if let Ok(entry) = archive.by_index(idx) {
            let name = entry.name().to_string();
            if name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml") {
                sheet_names.push(name);
            }
        }
    }
    // Include the conventional + workbook fallback in case of odd names.
    if sheet_names.is_empty() && zip_entry_exists(&mut archive, "xl/worksheets/sheet1.xml") {
        sheet_names.push("xl/worksheets/sheet1.xml".to_string());
    }
    sheet_names.sort();
    if sheet_names.is_empty() {
        return Err("invalid xlsx: no worksheets found (xl/worksheets/sheet*.xml)".to_string());
    }

    let mut out_parts: Vec<String> = Vec::new();
    for (i, name) in sheet_names.iter().enumerate() {
        let xml = read_zip_entry(&mut archive, name)
            .ok_or_else(|| format!("cannot read {name} in xlsx"))?;
        let tsv = xlsx_sheet_xml_to_tsv(&xml, &shared);
        if tsv.trim().is_empty() {
            continue;
        }
        if out_parts.len() > 1 || i > 0 {
            out_parts.push(format!("--- Sheet {} ---\n{}", i + 1, tsv));
        } else {
            out_parts.push(tsv);
        }
    }
    if out_parts.is_empty() {
        return Ok(String::new());
    }
    Ok(out_parts.join("\n\n").trim_end().to_string())
}

/// Parse `xl/sharedStrings.xml` into the indexed string table.
fn parse_xlsx_shared_strings(xml: &str) -> Vec<String> {
    let mut table = Vec::new();
    let mut rest = xml;
    while let Some(si_start) = rest.find("<si>") {
        let after_si = &rest[si_start + 4..];
        let Some(si_rel_end) = after_si.find("</si>") else {
            break;
        };
        let si_block = &after_si[..si_rel_end];
        // Concatenate every <t>…</t> inside the <si> (rich-text runs).
        let mut combined = String::new();
        let mut inner = si_block;
        loop {
            let Some(t_open) = inner.find("<t") else {
                break;
            };
            let Some(gt_rel) = inner[t_open..].find('>') else {
                break;
            };
            let text_start = t_open + gt_rel + 1;
            let Some(t_close) = inner[text_start..].find("</t>") else {
                break;
            };
            combined.push_str(&inner[text_start..text_start + t_close]);
            inner = &inner[text_start + t_close + 4..];
        }
        table.push(unescape_html(&combined));
        rest = &after_si[si_rel_end + 5..];
    }
    table
}

/// Convert one worksheet XML sheet to tab-separated rows.
fn xlsx_sheet_xml_to_tsv(xml: &str, shared: &[String]) -> String {
    let mut rows: Vec<String> = Vec::new();
    let mut rest = xml;
    while let Some(row_open) = rest.find("<row") {
        let after_open = &rest[row_open..];
        let Some(gt) = after_open.find('>') else {
            break;
        };
        let row_start = row_open + gt + 1;
        let Some(close_rel) = rest[row_start..].find("</row>") else {
            break;
        };
        let row_xml = &rest[row_start..row_start + close_rel];
        if let Some(line) = xlsx_row_xml_to_tsv_line(row_xml, shared) {
            rows.push(line);
        }
        rest = &rest[row_start + close_rel + 6..];
    }
    rows.join("\n")
}

fn xlsx_row_xml_to_tsv_line(row_xml: &str, shared: &[String]) -> Option<String> {
    let cells = parse_xlsx_row_cells(row_xml, shared);
    if cells.is_empty() {
        return None;
    }
    Some(cells.join("\t"))
}

/// Parse `<c>` cells with optional column refs (`r="C5"`) and `t` types.
fn parse_xlsx_row_cells(row_xml: &str, shared: &[String]) -> Vec<String> {
    let mut positioned: Vec<(usize, String)> = Vec::new();
    let mut fallback_col = 0usize;
    let mut rest = row_xml;
    loop {
        let Some(c_open) = rest.find("<c") else {
            break;
        };
        let after_open = &rest[c_open..];
        let Some(gt) = after_open.find('>') else {
            break;
        };
        let header = &after_open[2..gt];
        let is_self_closing = header.trim_end().ends_with('/');
        // Cell type: t="s" (shared), t="str"/"inlineStr", t="b" (bool), else number.
        let cell_type = attr_value(header, "t").unwrap_or("n").to_string();
        let (cell_body, rest_after) = if is_self_closing {
            ("".to_string(), &rest[c_open + gt + 1..])
        } else {
            match rest[c_open + gt + 1..].find("</c>") {
                Some(close_rel) => (
                    rest[c_open + gt + 1..c_open + gt + 1 + close_rel].to_string(),
                    &rest[c_open + gt + 1 + close_rel + 4..],
                ),
                None => break,
            }
        };
        let r_attr = attr_value(header, "r").map(|s| s.to_string());
        let col = r_attr
            .as_deref()
            .and_then(column_ref_to_index)
            .unwrap_or(fallback_col);
        fallback_col = col + 1;

        let value = if cell_type == "s" {
            // <v>index</v> into shared strings.
            let raw = extract_tag_inner(&cell_body, "v").unwrap_or_default();
            raw.trim()
                .parse::<usize>()
                .ok()
                .and_then(|idx| shared.get(idx).cloned())
                .unwrap_or_default()
        } else if cell_type == "inlineStr" {
            extract_tag_inner(&cell_body, "t").map(|s| unescape_html(&s)).unwrap_or_default()
        } else {
            let raw = extract_tag_inner(&cell_body, "v").unwrap_or_default();
            let trimmed = raw.trim();
            if cell_type == "b" {
                if trimmed == "1" {
                    "TRUE".to_string()
                } else if trimmed == "0" {
                    "FALSE".to_string()
                } else {
                    trimmed.to_string()
                }
            } else {
                unescape_html(trimmed)
            }
        };
        positioned.push((col, value));
        rest = rest_after;
    }
    if positioned.is_empty() {
        return Vec::new();
    }
    let max_col = positioned.iter().map(|(c, _)| *c).max().unwrap_or(0);
    let mut cells = vec![String::new(); max_col + 1];
    for (c, v) in positioned {
        if c < cells.len() {
            cells[c] = v;
        }
    }
    // Trim trailing empty cells (keep internal gaps as empty tabs).
    while cells.last().is_some_and(|s| s.is_empty()) {
        cells.pop();
    }
    cells
}

fn attr_value<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    // Very small XML attr scan: `attr="value"` or `attr='value'`.
    let mut cursor = 0usize;
    while let Some(rel) = tag[cursor..].find(attr) {
        let idx = cursor + rel;
        let before_ok = idx == 0 || tag.as_bytes()[idx - 1].is_ascii_whitespace();
        if !before_ok {
            cursor = idx + attr.len();
            continue;
        }
        let mut pos = idx + attr.len();
        // Skip whitespace and `=`.
        while pos < tag.len() && (tag.as_bytes()[pos].is_ascii_whitespace() || tag.as_bytes()[pos] == b'=') {
            pos += 1;
        }
        if pos >= tag.len() {
            return None;
        }
        let quote = tag.as_bytes()[pos];
        if quote != b'"' && quote != b'\'' {
            cursor = pos;
            continue;
        }
        let start = pos + 1;
        let Some(end_rel) = tag[start..].find(quote as char) else {
            return None;
        };
        return Some(&tag[start..start + end_rel]);
    }
    None
}

/// `A` → 0, `B` → 1, …, `Z` → 25, `AA` → 26, … (case-insensitive).
fn column_ref_to_index(cell_ref: &str) -> Option<usize> {
    let letters: String = cell_ref
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    if letters.is_empty() {
        return None;
    }
    let mut n = 0usize;
    for ch in letters.to_ascii_uppercase().chars() {
        let v = (ch as u8 - b'A') as usize + 1;
        n = n.saturating_mul(26).saturating_add(v);
    }
    Some(n.saturating_sub(1))
}

fn extract_tag_inner(xml: &str, tag: &str) -> Option<String> {
    let open_pat = format!("<{tag}");
    let close_pat = format!("</{tag}>");
    let start = xml.find(&open_pat)?;
    let after_open = &xml[start + open_pat.len()..];
    let gt = after_open.find('>')?;
    let text_start = start + open_pat.len() + gt + 1;
    let end_rel = xml[text_start..].find(&close_pat)?;
    Some(xml[text_start..text_start + end_rel].to_string())
}

/// Extract `.pptx` slide text, one section per slide.
fn extract_pptx_text(path: &Path) -> Result<String, String> {
    let mut archive = open_zip(path)?;
    let mut slide_names: Vec<String> = Vec::new();
    for idx in 0..archive.len() {
        if let Ok(entry) = archive.by_index(idx) {
            let name = entry.name().to_string();
            if name.starts_with("ppt/slides/slide") && name.ends_with(".xml") {
                slide_names.push(name);
            }
        }
    }
    slide_names.sort();
    if slide_names.is_empty() {
        return Err("invalid pptx: no slides found (ppt/slides/slide*.xml)".to_string());
    }
    let mut parts: Vec<String> = Vec::new();
    for (i, name) in slide_names.iter().enumerate() {
        let xml = read_zip_entry(&mut archive, name)
            .ok_or_else(|| format!("cannot read {name} in pptx"))?;
        let text = pptx_slide_xml_to_text(&xml);
        if text.trim().is_empty() {
            continue;
        }
        if parts.is_empty() {
            parts.push(text);
        } else {
            parts.push(format!("--- Slide {} ---\n{}", i + 1, text));
        }
    }
    let joined = parts.join("\n\n").trim_end().to_string();
    if joined.trim().is_empty() {
        return Ok(String::new());
    }
    Ok(joined)
}

/// Extract `<a:t>…</a:t>` runs from one slide XML.
fn pptx_slide_xml_to_text(xml: &str) -> String {
    let mut runs: Vec<String> = Vec::new();
    let mut rest = xml;
    loop {
        let Some(open) = rest.find("<a:t>") else {
            break;
        };
        let after = &rest[open + 5..];
        let Some(close) = after.find("</a:t>") else {
            break;
        };
        let text = unescape_html(&after[..close]);
        let trimmed = text.trim().to_string();
        if !trimmed.is_empty() {
            runs.push(trimmed);
        }
        rest = &after[close + 6..];
    }
    runs.join(" ")
}

// ---------------------------------------------------------------------------
// PDF (lightweight Tj/TJ scan)
// ---------------------------------------------------------------------------

fn pdf_fallback_message() -> String {
    "[PDF text extraction: no extractable text found — this file may be image-only, scanned, or use compressed (FlateDecode) streams that the lightweight extractor cannot decode. Consider attaching a .docx/.txt version.]".to_string()
}

/// Lightweight PDF text extraction: scans literal `(…) Tj` / `[…] TJ` and
/// hex `<…> Tj` strings in uncompressed content, decoding PDF escapes.
/// Returns an empty string when nothing is found (caller shows the fallback).
fn extract_pdf_text_from_bytes(bytes: &[u8]) -> String {
    let lossy = String::from_utf8_lossy(bytes).into_owned();
    let mut fragments: Vec<String> = Vec::new();

    // Tj / TJ literal strings: (… ) Tj and (… ) '
    collect_pdf_literal_strings(&lossy, &mut fragments);

    // Hex strings <…> Tj.
    collect_pdf_hex_strings(&lossy, &mut fragments);

    // Deduplicate leading/trailing whitespace, skip pure-black garbage.
    let cleaned: Vec<String> = fragments
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| s.chars().any(|c| c.is_alphanumeric() || c.is_whitespace()) && s.len() > 1)
        .collect();
    if cleaned.is_empty() {
        return String::new();
    }
    let joined = cleaned.join(" ");
    collapse_whitespace(&joined)
}

fn collect_pdf_literal_strings(haystack: &str, out: &mut Vec<String>) {
    let bytes = haystack.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'(' {
            if let Some((inner, next)) = read_pdf_literal(bytes, i) {
                // Only keep strings that are followed (within a few chars,
                // possibly through whitespace) by a text-showing operator, or
                // that sit inside a TJ array. We approximate by also keeping
                // standalone strings in text sections; the final filter drops
                // junk. To avoid metadata garbage (titles/authors), require
                // either Tj/TJ/Td/T* adjacency OR accept all literals and rely
                // on dedup. Simpler + robust: collect every literal with
                // alphanumeric content; metadata strings are short and harmless.
                out.push(decode_pdf_literal(&inner));
                i = next;
                continue;
            }
        }
        i += 1;
    }
}

/// Read a balanced `(…)` literal starting at `start` (which must be `(`).
/// Returns the raw inner bytes and the index just past the closing `)`.
fn read_pdf_literal(bytes: &[u8], start: usize) -> Option<(Vec<u8>, usize)> {
    debug_assert_eq!(bytes[start], b'(');
    let mut depth = 1usize;
    let mut inner = Vec::new();
    let mut i = start + 1;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            inner.push(b);
            escaped = false;
            i += 1;
            continue;
        }
        match b {
            b'\\' => {
                inner.push(b);
                escaped = true;
            }
            b'(' => {
                depth += 1;
                inner.push(b);
            }
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some((inner, i + 1));
                }
                inner.push(b);
            }
            _ => inner.push(b),
        }
        i += 1;
    }
    None
}

fn decode_pdf_literal(raw: &[u8]) -> String {
    // Decode PDF escapes: \( \) \\ \n \r \t \b \f and \ddd octal, \<newline>.
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < raw.len() {
        match raw[i] {
            b'\\' if i + 1 < raw.len() => {
                let nxt = raw[i + 1];
                match nxt {
                    b'n' => {
                        out.push('\n');
                        i += 2;
                    }
                    b'r' => {
                        out.push('\r');
                        i += 2;
                    }
                    b't' => {
                        out.push('\t');
                        i += 2;
                    }
                    b'b' => {
                        out.push('\u{0008}');
                        i += 2;
                    }
                    b'f' => {
                        out.push('\u{000C}');
                        i += 2;
                    }
                    b'(' | b')' | b'\\' => {
                        out.push(nxt as char);
                        i += 2;
                    }
                    b'0'..=b'7' => {
                        // Up to 3 octal digits.
                        let mut val = 0u32;
                        let mut count = 0usize;
                        while count < 3 && i + 1 + count < raw.len() {
                            let d = raw[i + 1 + count];
                            if !(b'0'..=b'7').contains(&d) {
                                break;
                            }
                            val = val * 8 + (d - b'0') as u32;
                            count += 1;
                        }
                        out.push(char::from_u32(val).unwrap_or(' '));
                        i += 1 + count;
                    }
                    b'\n' | b'\r' => i += 2, // line continuation
                    _ => {
                        out.push(nxt as char);
                        i += 2;
                    }
                }
            }
            b => {
                // PDF strings are typically PDFDocEncoding / Latin-1-ish. Map
                // bytes >= 128 conservatively as Latin-1 for ASCII-safe text.
                if b >= 128 {
                    out.push(char::from_u32(b as u32).unwrap_or(' '));
                } else {
                    out.push(b as char);
                }
                i += 1;
            }
        }
    }
    out
}

fn collect_pdf_hex_strings(haystack: &str, out: &mut Vec<String>) {
    // Find <...> where ... is hex (optionally whitespace) followed by Tj/TJ.
    // Byte-wise to stay safe on lossy-decoded binary content.
    let bytes = haystack.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        // Skip << dict starts.
        if bytes[i] == b'<' && (i + 1 >= bytes.len() || bytes[i + 1] != b'<') {
            // Look for the closing '>'.
            let gt_rel = (i + 1..bytes.len()).find(|&j| bytes[j] == b'>');
            if let Some(gt) = gt_rel {
                let inner_bytes = &bytes[i + 1..gt];
                let is_hex = !inner_bytes.is_empty()
                    && inner_bytes.iter().all(|b| b.is_ascii_hexdigit() || b.is_ascii_whitespace());
                if is_hex {
                    // Require a trailing Tj/TJ after optional whitespace.
                    let mut j = gt + 1;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    let is_tj = j + 1 < bytes.len() && bytes[j] == b'T' && (bytes[j + 1] == b'j' || bytes[j + 1] == b'J');
                    if is_tj {
                        let inner = String::from_utf8_lossy(inner_bytes).into_owned();
                        if let Some(s) = decode_pdf_hex(&inner) {
                            out.push(s);
                        }
                    }
                }
                i = gt + 1;
                continue;
            }
        }
        i += 1;
    }
}

fn decode_pdf_hex(hex: &str) -> Option<String> {
    let clean: String = hex.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if clean.is_empty() || clean.len() % 2 != 0 {
        return None;
    }
    let mut bytes = Vec::with_capacity(clean.len() / 2);
    let chars: Vec<char> = clean.chars().collect();
    for pair in chars.chunks(2) {
        let s: String = pair.iter().collect();
        bytes.push(u8::from_str_radix(&s, 16).ok()?);
    }
    // Try UTF-8 first, else Latin-1 mapping.
    if let Ok(s) = String::from_utf8(bytes.clone()) {
        return Some(s);
    }
    Some(bytes.iter().map(|b| char::from_u32(*b as u32).unwrap_or(' ')).collect())
}

// ---------------------------------------------------------------------------
// Base64 (RFC 4648, standard alphabet, pure std)
// ---------------------------------------------------------------------------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

// ---------------------------------------------------------------------------
// Chunking
// ---------------------------------------------------------------------------

/// Clean paragraph/sentence-aware chunking.
///
/// - Splits on newlines into paragraphs, then into sentences.
/// - Greedily packs units into `max_chars` windows with `overlap`-character
///   context carried from the tail of the previous chunk.
/// - Character-safe (never splits a UTF-8 glyph); every output chunk is
///   at most `max_chars` characters (overlap tail may precede a unit that
///   fills the window, so the budget is still respected).
///
/// Callers typically use `chunk_text(text, 1200, 150)` ([`DEFAULT_CHUNK_CHARS`],
/// [`DEFAULT_OVERLAP`]).
pub fn chunk_text(text: &str, max_chars: usize, overlap: usize) -> Vec<String> {
    if max_chars == 0 || text.trim().is_empty() {
        return Vec::new();
    }
    let overlap = if overlap >= max_chars {
        max_chars / 4
    } else {
        overlap
    };
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");

    // 1) Paragraphs → sentences as atomic units.
    let mut units: Vec<String> = Vec::new();
    for para in normalized.split('\n') {
        let para = para.trim();
        if para.is_empty() {
            continue;
        }
        for sentence in split_into_sentences(para) {
            let sentence = sentence.trim();
            if !sentence.is_empty() {
                units.push(sentence.to_string());
            }
        }
    }
    if units.is_empty() {
        return Vec::new();
    }

    // 2) Hard-split any unit longer than the window.
    let mut pieces: Vec<String> = Vec::new();
    for unit in units {
        if unit.chars().count() <= max_chars {
            pieces.push(unit);
        } else {
            for part in hard_split_chars(&unit, max_chars) {
                let part = part.trim().to_string();
                if !part.is_empty() {
                    pieces.push(part);
                }
            }
        }
    }

    // 3) Greedy pack with overlap tail.
    let mut chunks: Vec<String> = Vec::new();
    let mut current = String::new();
    for piece in pieces {
        let piece_len = piece.chars().count();
        if current.is_empty() {
            current = piece;
            continue;
        }
        let cur_len = current.chars().count();
        let sep_len = 1usize; // single space separator
        if cur_len + sep_len + piece_len <= max_chars {
            current.push(' ');
            current.push_str(&piece);
        } else {
            chunks.push(current.clone());
            let tail = overlap_tail(&current, overlap);
            // Ensure progress: if tail + piece still overflows, drop tail.
            let cand_len = tail.chars().count() + (if tail.is_empty() { 0 } else { sep_len }) + piece_len;
            if !tail.is_empty() && cand_len <= max_chars {
                current = format!("{tail} {piece}");
            } else {
                current = piece;
            }
        }
    }
    if !current.trim().is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Split a paragraph into sentences on `.`/`!`/`?` followed by space or end.
fn split_into_sentences(paragraph: &str) -> Vec<String> {
    let chars: Vec<char> = paragraph.chars().collect();
    let mut sentences = Vec::new();
    let mut start = 0usize;
    for i in 0..chars.len() {
        let ch = chars[i];
        if matches!(ch, '.' | '!' | '?') {
            // Sentence ends here if next is end, space, or quote-then-space.
            let next_is_boundary = if i + 1 >= chars.len() {
                true
            } else {
                let nxt = chars[i + 1];
                nxt.is_whitespace()
                    || matches!(nxt, '"' | '\'' | ')' | ']' | '}' | '”' | '’')
            };
            if next_is_boundary {
                let piece: String = chars[start..=i].iter().collect();
                if !piece.trim().is_empty() {
                    sentences.push(piece);
                }
                start = i + 1;
            }
        }
    }
    if start < chars.len() {
        let piece: String = chars[start..].iter().collect();
        if !piece.trim().is_empty() {
            sentences.push(piece);
        }
    }
    if sentences.is_empty() {
        sentences.push(paragraph.to_string());
    }
    sentences
}

/// Hard-split `s` into `max_chars`-character pieces on char boundaries.
fn hard_split_chars(s: &str, max_chars: usize) -> Vec<String> {
    if max_chars == 0 {
        return Vec::new();
    }
    let chars: Vec<char> = s.chars().collect();
    chars.chunks(max_chars).map(|c| c.iter().collect()).collect()
}

/// Last `overlap` characters of `chunk`, trimmed forward to the next
/// space/punctuation boundary when possible (avoids mid-word tails).
fn overlap_tail(chunk: &str, overlap: usize) -> String {
    if overlap == 0 {
        return String::new();
    }
    let chars: Vec<char> = chunk.chars().collect();
    if chars.len() <= overlap {
        return chunk.to_string();
    }
    let tail_chars = chars[chars.len() - overlap..].to_vec();
    // Advance past the first partial word: look for a separator in the first
    // half of the tail, otherwise start exactly at the cut (rare).
    let search_until = (overlap / 2).max(1).min(tail_chars.len());
    if let Some(pos) = tail_chars[..search_until]
        .iter()
        .position(|c| c.is_whitespace() || matches!(c, '.' | '!' | '?' | '\n'))
    {
        let trimmed: String = tail_chars[pos + 1..].iter().collect();
        let trimmed = trimmed.trim_start().to_string();
        if !trimmed.is_empty() {
            return trimmed;
        }
    }
    tail_chars.iter().collect::<String>().trim_start().to_string()
}

// ---------------------------------------------------------------------------
// Folder scan (local mount)
// ---------------------------------------------------------------------------

/// Recursively collect supported document files under `folder`.
///
/// - Skips hidden dirs (leading `.`), `.git`, `node_modules`, `target`, `dist`.
/// - Skips symlinked dirs (avoids cycles) and files > 8 MiB (see
///   [`MAX_SCAN_FILE_BYTES`]).
/// - Keeps only document extensions (text/Office/PDF), not images.
/// - Returns at most `max_files` paths (sorted for determinism).
pub fn scan_folder_files(folder: &Path, max_files: usize) -> Result<Vec<PathBuf>, String> {
    if !folder.exists() {
        return Err(format!("folder not found: {}", folder.display()));
    }
    if !folder.is_dir() {
        return Err(format!("not a directory: {}", folder.display()));
    }
    if max_files == 0 {
        return Ok(Vec::new());
    }
    let mut out: Vec<PathBuf> = Vec::new();
    let mut stack: Vec<PathBuf> = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if out.len() >= max_files {
            break;
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue, // Skip unreadable dirs silently (permission).
        };
        let mut entries: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        entries.sort();
        // Process in reverse so `pop()` yields alphabetical order (DFS).
        for path in entries.into_iter().rev() {
            if out.len() >= max_files {
                break;
            }
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let ft = match std::fs::symlink_metadata(&path) {
                Ok(m) => m.file_type(),
                Err(_) => continue,
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                if is_skipped_dir(&name) {
                    continue;
                }
                stack.push(path);
            } else if ft.is_file() {
                let ext = path
                    .extension()
                    .map(|s| s.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                if !is_supported_doc_extension(&ext) {
                    continue;
                }
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                if size > MAX_SCAN_FILE_BYTES {
                    continue;
                }
                out.push(path);
            }
        }
    }
    out.sort();
    out.truncate(max_files);
    Ok(out)
}

fn is_skipped_dir(name: &str) -> bool {
    if name.starts_with('.') {
        return true;
    }
    matches!(name, ".git" | "node_modules" | "target" | "dist")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_text_short_is_single_chunk() {
        let chunks = chunk_text("Hello world. This is a test.", 1200, 150);
        assert_eq!(chunks.len(), 1);
        assert!(chunks[0].contains("Hello world"));
    }

    #[test]
    fn chunk_text_respects_max_and_overlap() {
        let long = "Sentence one. ".repeat(400); // ~5200 chars
        let chunks = chunk_text(&long, 1200, 150);
        assert!(chunks.len() >= 3);
        for c in &chunks {
            assert!(c.chars().count() <= 1200, "chunk too long: {}", c.chars().count());
        }
        // Every sentence survives somewhere (no loss).
        let joined = chunks.join(" ");
        assert!(joined.contains("Sentence one."));
        // Overlap: consecutive chunks share a tail sentence fragment.
        assert!(chunks.len() >= 2);
        let first_tail = overlap_tail(&chunks[0], 150);
        assert!(chunks[1].contains(first_tail.trim_end_matches(|c: char| c.is_whitespace())));
    }

    #[test]
    fn chunk_text_empty_and_zero() {
        assert!(chunk_text("   ", 1200, 150).is_empty());
        assert!(chunk_text("hello", 0, 150).is_empty());
        // Overlap >= max must not loop; clamped internally.
        let out = chunk_text(&"a ".repeat(1000), 100, 500);
        assert!(!out.is_empty());
        for c in &out {
            assert!(c.chars().count() <= 100);
        }
    }

    #[test]
    fn html_strip_removes_tags_and_script() {
        let html = "<style>.x{}</style><p>Hello <b>world</b></p><script>bad()</script><p>Second &amp; third</p>";
        let text = strip_html(html);
        assert!(text.contains("Hello world"));
        assert!(text.contains("Second & third"));
        assert!(!text.contains("bad"));
        assert!(!text.contains("<p>"));
    }

    #[test]
    fn docx_xml_preserves_paragraphs() {
        let xml = r#"<?xml version="1.0"?><w:document><w:body><w:p><w:r><w:t>Hello world</w:t></w:r></w:p><w:p><w:r><w:t>Second paragraph</w:t></w:r></w:p></w:body></w:document>"#;
        let text = docx_document_xml_to_text(xml);
        assert!(text.contains("Hello world"));
        assert!(text.contains("Second paragraph"));
        // Paragraph break survives as blank line.
        assert!(text.contains("Hello world\n\nSecond paragraph"));
    }

    #[test]
    fn xlsx_shared_strings_and_tsv_rows() {
        let shared_xml = r#"<?xml version="1.0"?><sst><si><t>Name</t></si><si><t>Value</t></si><si><t>Alice</t></si><si><t>42</t></si></sst>"#;
        let table = parse_xlsx_shared_strings(shared_xml);
        assert_eq!(table, vec!["Name", "Value", "Alice", "42"]);
        let sheet = r#"<?xml version="1.0"?><worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row><row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2" t="s"><v>3</v></c></row></sheetData></worksheet>"#;
        let tsv = xlsx_sheet_xml_to_tsv(sheet, &table);
        assert_eq!(tsv, "Name\tValue\nAlice\t42");
    }

    #[test]
    fn pptx_slide_extracts_a_t_runs() {
        let xml = r#"<?xml version="1.0"?><p:sld><p:txBody><a:p><a:r><a:t>Quarterly</a:t></a:r></a:p><a:p><a:r><a:t>Revenue up</a:t></a:r></a:p></p:txBody></p:sld>"#;
        let text = pptx_slide_xml_to_text(xml);
        assert_eq!(text, "Quarterly Revenue up");
    }

    #[test]
    fn csv_text_via_extract_file() {
        let dir = std::env::temp_dir().join(format!("kotoba-knowledge-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("data.csv");
        std::fs::write(&path, "a,b,c\n1,2,3\n").unwrap();
        let extracted = extract_file_from_path(&path).unwrap();
        assert_eq!(extracted.filename, "data.csv");
        assert_eq!(extracted.mime_type, "text/csv");
        assert!(extracted.extracted_text.contains("1,2,3"));
        assert!(extracted.image_base64.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn docx_via_extract_file_with_zip() {
        let dir = std::env::temp_dir().join(format!("kotoba-docx-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notes.docx");
        {
            let file = std::fs::File::create(&path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            use std::io::Write;
            zip.start_file("word/document.xml", zip::write::FileOptions::<()>::default())
                .unwrap();
            zip.write_all(b"<?xml version=\"1.0\"?><w:document><w:body><w:p><w:r><w:t>Alpha beta</w:t></w:r></w:p></w:body></w:document>")
                .unwrap();
            zip.finish().unwrap();
        }
        let extracted = extract_file_from_path(&path).unwrap();
        assert!(extracted.extracted_text.contains("Alpha beta"));
        assert_eq!(
            extracted.mime_type,
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pdf_hex_and_literal_decode() {
        let s = decode_pdf_literal(b"Hello \\(world\\)");
        assert_eq!(s, "Hello (world)");
        assert_eq!(decode_pdf_hex("48656c6c6f"), Some("Hello".to_string()));
        let bytes = b"%PDF-1.4\nstream\n(Hello PDF) Tj\nendstream\n%%EOF";
        let text = extract_pdf_text_from_bytes(bytes);
        assert!(text.contains("Hello PDF"), "got: {text}");
    }

    #[test]
    fn base64_encode_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn scan_skips_hidden_and_limits() {
        let root = std::env::temp_dir().join(format!("kotoba-scan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::fs::write(root.join("docs/a.txt"), "hello").unwrap();
        std::fs::write(root.join(".git/ignored.txt"), "no").unwrap();
        std::fs::write(root.join("node_modules/ignored.txt"), "no").unwrap();
        std::fs::write(root.join("skip.bin"), "no").unwrap();
        let found = scan_folder_files(&root, 60).unwrap();
        assert_eq!(found.len(), 1);
        assert!(found[0].to_string_lossy().contains("a.txt"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
