//! File ingestion + knowledge-base extraction (pure Rust, no new crates).
//!
//! Uses only `std` + the already-declared `zip` / `serde` / `serde_json` /
//! `flate2`
//! crates. Hand-rolled base64 (RFC 4648) so no extra dependency is needed.
//!
//! Provides:
//! - [`ExtractedFile`] + [`extract_file_from_path`] for `.txt/.md/.csv/.tsv/
//!   .json/.xml/.html/.htm` (UTF-8 lossy, HTML tag stripping), `.docx`
//!   (`word/document.xml`), `.xlsx` (`xl/sharedStrings.xml` + sheets TSV),
//!   `.pptx` (`<a:t>` per slide), `.pdf` (FlateDecode-aware BT..ET / Tj / TJ
//!   scan; literal escapes + UTF-16BE hex; `Err` when no text extractable),
//!   and images (base64 for multimodal providers).
//! - [`chunk_text`] paragraph/sentence-aware chunking (~1200/150 defaults).
//! - [`scan_folder_files`] recursive, pruned folder scan for mounts.
//! - Offline hybrid vector RAG helpers: [`LOCAL_EMBED_DIM`],
//!   [`embed_local_text`], [`encode_embedding`], [`decode_embedding`],
//!   [`cosine_similarity`], [`rrf_fuse_ids`] (zero external deps).

use std::collections::{HashMap, HashSet};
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
/// Cap for a single decompressed ZIP entry (64 MiB), mirroring
/// `evidence::ingest::MAX_ZIP_ENTRY_BYTES`. A tiny compressed entry can
/// otherwise inflate to gigabytes and OOM the process (zip bomb).
const MAX_ZIP_ENTRY_BYTES: u64 = 64 * 1024 * 1024;
/// Cap for one inflated PDF stream (32 MiB).
const MAX_PDF_STREAM_BYTES: u64 = 32 * 1024 * 1024;

/// Extraction result for a single file. `byte_size` is the on-disk size.
/// `image_base64` is populated for validated images within [`MAX_IMAGE_BYTES`].
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct ExtractedFile {
    pub filename: String,
    pub mime_type: String,
    pub extracted_text: String,
    pub image_base64: Option<String>,
    pub byte_size: usize,
}

/// True when `mime` identifies an image MIME type.
pub fn is_image_mime(mime: &str) -> bool {
    mime.trim().to_ascii_lowercase().starts_with("image/")
}

/// Actionable error message for an image that exceeds [`MAX_IMAGE_BYTES`].
pub fn image_too_large_error(filename: &str, bytes: u64) -> String {
    let max_mib = MAX_IMAGE_BYTES / (1024 * 1024);
    if bytes > MAX_IMAGE_BYTES {
        let actual_mib = (bytes as f64) / (1024.0 * 1024.0);
        if actual_mib < (max_mib as f64) + 0.05 {
            format!(
                "Image '{filename}' is {bytes} bytes, which exceeds the {max_mib} MiB ({MAX_IMAGE_BYTES} byte) limit. Resize or compress the image and try again."
            )
        } else {
            format!(
                "Image '{filename}' is {actual_mib:.1} MiB, which exceeds the {max_mib} MiB limit. Resize or compress the image and try again."
            )
        }
    } else {
        format!(
            "Image '{filename}' exceeds the {max_mib} MiB limit. Resize or compress the image and try again."
        )
    }
}

/// Detect the image MIME type from file header magic bytes.
fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        Some("image/png")
    } else if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        Some("image/gif")
    } else {
        None
    }
}

/// Validate image size, non-emptiness, and magic bytes against `expected_mime`.
pub fn validate_image_bytes(
    bytes: &[u8],
    expected_mime: &str,
    filename: &str,
) -> Result<(), String> {
    if bytes.is_empty() {
        return Err(format!(
            "Image '{filename}' is empty — choose a valid PNG, JPEG, or WebP file."
        ));
    }
    if (bytes.len() as u64) > MAX_IMAGE_BYTES {
        return Err(image_too_large_error(filename, bytes.len() as u64));
    }
    let normalized_expected = expected_mime.trim().to_ascii_lowercase();
    let expected = if normalized_expected == "image/jpg" {
        "image/jpeg"
    } else {
        normalized_expected.as_str()
    };
    let Some(detected) = detect_image_mime(bytes) else {
        return Err(format!(
            "Image '{filename}' is corrupted, unreadable, or not a valid PNG, JPEG, or WebP image."
        ));
    };
    if is_image_mime(expected) && detected != expected {
        return Err(format!(
            "Image '{filename}' has mismatched format: expected {expected}, but file contents are {detected}."
        ));
    }
    Ok(())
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
        "txt"
            | "md"
            | "csv"
            | "tsv"
            | "json"
            | "xml"
            | "html"
            | "htm"
            | "docx"
            | "xlsx"
            | "pptx"
            | "pdf"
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
            format!("unsupported file type: .{ext} (supported: {SUPPORTED_EXTENSIONS})")
        }
    })?;
    let byte_size = std::fs::metadata(path)
        .map(|m| m.len() as usize)
        .unwrap_or(0);

    let is_image = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp");
    if is_image && (byte_size as u64) > MAX_IMAGE_BYTES {
        return Err(image_too_large_error(&filename, byte_size as u64));
    }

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
            // Propagate Err: never return/index a fallback sentence as
            // searchable document content.
            extract_pdf_text_from_bytes(&bytes)?
        }
        "png" | "jpg" | "jpeg" | "webp" => {
            // Images carry no extractable text; the base64 payload is what
            // multimodal providers inspect. `extracted_text` stays empty.
            String::new()
        }
        _ => unreachable!("mime checked above"),
    };

    // Image base64 payload (bounded & validated): never store an attachment row
    // with an empty or unreadable image payload as if it were ready.
    let image_base64 = if is_image {
        let bytes = match read_file_bytes(path, MAX_IMAGE_BYTES) {
            Ok(bytes) => bytes,
            Err(err) if err.starts_with("file too large") => {
                return Err(image_too_large_error(&filename, byte_size as u64));
            }
            Err(err) => return Err(err),
        };
        validate_image_bytes(&bytes, mime_type, &filename)?;
        let encoded = base64_encode(&bytes);
        if encoded.is_empty() {
            return Err(format!("Image '{filename}' produced an empty payload."));
        }
        Some(encoded)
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
    let file =
        std::fs::File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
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
        "<br>",
        "<br/>",
        "<br />",
        "</p>",
        "</div>",
        "</li>",
        "</tr>",
        "</h1>",
        "</h2>",
        "</h3>",
        "</h4>",
        "</h5>",
        "</h6>",
        "</blockquote>",
        "</pre>",
        "</section>",
        "</article>",
        "</header>",
        "</footer>",
    ] {
        s = replace_case_insensitive(&s, tag, "\n");
    }
    for tag in [
        "<p>", "<p >", "<div>", "<li>", "<h1>", "<h2>", "<h3>", "<h4>", "<h5>",
    ] {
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
    let file =
        std::fs::File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    zip::ZipArchive::new(file).map_err(|e| format!("invalid zip archive {}: {e}", path.display()))
}

fn read_zip_entry(archive: &mut zip::ZipArchive<std::fs::File>, name: &str) -> Option<String> {
    // `Read::take` consumes the entry, so it needs no mutable binding.
    let entry = archive.by_name(name).ok()?;
    // Reject oversized entries before inflating them, then read through a
    // hard cap as a second line of defence (entry.size() can lie).
    if entry.size() > MAX_ZIP_ENTRY_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    entry
        .take(MAX_ZIP_ENTRY_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_ZIP_ENTRY_BYTES {
        return None;
    }
    String::from_utf8(bytes).ok()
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
            let name = entry.name().map(|n| n.into_owned()).unwrap_or_default();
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
            extract_tag_inner(&cell_body, "t")
                .map(|s| unescape_html(&s))
                .unwrap_or_default()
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
        while pos < tag.len()
            && (tag.as_bytes()[pos].is_ascii_whitespace() || tag.as_bytes()[pos] == b'=')
        {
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
            let name = entry.name().map(|n| n.into_owned()).unwrap_or_default();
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
// PDF (FlateDecode-aware BT..ET / Tj / TJ scan)
// ---------------------------------------------------------------------------

/// Clean error returned (never indexed as content) when a PDF yields no text.
fn pdf_no_text_error() -> String {
    "no extractable text found in PDF: file may be image-only, scanned, or its text streams could not be decoded".to_string()
}

/// PDF text extraction: decompresses FlateDecode streams (zlib, with raw
/// deflate fallback), then scans `BT..ET` blocks for `Tj` / `TJ` / `'` / `"`
/// text-showing operators, decoding PDF literal escapes and UTF-16BE hex
/// strings. Returns `Err` when no text is extractable - callers must never
/// index a fallback sentence as document content.
fn extract_pdf_text_from_bytes(bytes: &[u8]) -> Result<String, String> {
    let mut fragments: Vec<String> = Vec::new();
    // Preferred source: (decompressed) stream contents.
    for content in pdf_stream_contents(bytes) {
        fragments.extend(pdf_fragments_from_content(&content));
    }
    // Fallback: scan the whole file (uncompressed / stream-less PDFs and
    // simple hand-written fixtures whose text is not wrapped in streams).
    if fragments.iter().all(|f| f.trim().is_empty()) {
        fragments.extend(pdf_fragments_from_content(bytes));
    }
    let cleaned: Vec<String> = fragments
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s.chars().any(|c| c.is_alphanumeric()))
        .collect();
    if cleaned.is_empty() {
        return Err(pdf_no_text_error());
    }
    Ok(collapse_whitespace(&cleaned.join(" ")))
}

fn find_subslice(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() || from > haystack.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| from + p)
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    find_subslice(haystack, needle, 0).is_some()
}

/// Try zlib inflation, falling back to raw deflate. Returns `None` on error
/// or empty output.
fn try_inflate(data: &[u8]) -> Option<Vec<u8>> {
    use flate2::read::{DeflateDecoder, ZlibDecoder};
    // Bounded inflation: a small compressed stream can otherwise expand to
    // gigabytes in RAM (zip-bomb style). Reading stops at cap+1 and an
    // over-cap result is discarded.
    let mut out = Vec::new();
    if ZlibDecoder::new(data)
        .take(MAX_PDF_STREAM_BYTES + 1)
        .read_to_end(&mut out)
        .is_ok()
        && !out.is_empty()
        && (out.len() as u64) <= MAX_PDF_STREAM_BYTES
    {
        return Some(out);
    }
    let mut out = Vec::new();
    if DeflateDecoder::new(data)
        .take(MAX_PDF_STREAM_BYTES + 1)
        .read_to_end(&mut out)
        .is_ok()
        && !out.is_empty()
        && (out.len() as u64) <= MAX_PDF_STREAM_BYTES
    {
        return Some(out);
    }
    None
}

/// Heuristic: does `data` look like PDF content-stream text (not binary
/// garbage produced by inflating an uncompressed stream)?
fn looks_like_pdf_text(data: &[u8]) -> bool {
    if data.is_empty() {
        return false;
    }
    let printable = data
        .iter()
        .filter(|&&b| b == b'\n' || b == b'\r' || b == b'\t' || (0x20..=0x7e).contains(&b))
        .count();
    if printable * 10 < data.len() * 9 {
        return false;
    }
    contains_subslice(data, b"Tj")
        || contains_subslice(data, b"TJ")
        || contains_subslice(data, b"BT")
        || contains_subslice(data, b"ET")
}

/// Extract `stream..endstream` payloads, inflating FlateDecode streams.
/// Streams without a FlateDecode filter are tried opportunistically but
/// only accepted when the inflated bytes look like PDF text, so plain
/// uncompressed streams are never mangled into garbage.
fn pdf_stream_contents(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut cursor = 0usize;
    while let Some(pos) = find_subslice(bytes, b"stream", cursor) {
        // Skip the `stream` inside `endstream`.
        if pos >= 3 && bytes[pos - 3..pos] == [b'e', b'n', b'd'] {
            cursor = pos + 6;
            continue;
        }
        let mut data_start = pos + 6;
        // Stream data starts after CRLF or LF (a single CR is also tolerated).
        if bytes.get(data_start) == Some(&b'\r') {
            data_start += 1;
            if bytes.get(data_start) == Some(&b'\n') {
                data_start += 1;
            }
        } else if bytes.get(data_start) == Some(&b'\n') {
            data_start += 1;
        }
        let Some(end_pos) = find_subslice(bytes, b"endstream", data_start) else {
            break;
        };
        let mut data_end = end_pos;
        while data_end > data_start && matches!(bytes[data_end - 1], b'\n' | b'\r') {
            data_end -= 1;
        }
        let raw = &bytes[data_start..data_end];
        let dict_window_start = pos.saturating_sub(1024);
        let declares_flate = contains_subslice(&bytes[dict_window_start..pos], b"FlateDecode");
        if declares_flate {
            match try_inflate(raw) {
                Some(decompressed) => out.push(decompressed),
                None => out.push(raw.to_vec()),
            }
        } else if let Some(decompressed) = try_inflate(raw) {
            if looks_like_pdf_text(&decompressed) {
                out.push(decompressed);
            } else {
                out.push(raw.to_vec());
            }
        } else {
            out.push(raw.to_vec());
        }
        cursor = end_pos + 9;
    }
    out
}

fn is_pdf_token_boundary(bytes: &[u8], pos: usize, len: usize) -> bool {
    let before_ok = pos == 0 || {
        let b = bytes[pos - 1];
        b.is_ascii_whitespace()
            || matches!(
                b,
                b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
            )
    };
    let after = pos + len;
    let after_ok = after >= bytes.len() || {
        let b = bytes[after];
        b.is_ascii_whitespace()
            || matches!(
                b,
                b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
            )
    };
    before_ok && after_ok
}

/// Byte ranges of `BT .. ET` text blocks (token-boundary aware).
fn find_bt_et_blocks(bytes: &[u8]) -> Vec<(usize, usize)> {
    let mut blocks = Vec::new();
    let mut cursor = 0usize;
    while let Some(bt) = find_subslice(bytes, b"BT", cursor) {
        if !is_pdf_token_boundary(bytes, bt, 2) {
            cursor = bt + 2;
            continue;
        }
        let mut search_from = bt + 2;
        let mut found: Option<usize> = None;
        while let Some(et) = find_subslice(bytes, b"ET", search_from) {
            if is_pdf_token_boundary(bytes, et, 2) {
                found = Some(et);
                break;
            }
            search_from = et + 2;
        }
        match found {
            Some(et) => {
                blocks.push((bt, et + 2));
                cursor = et + 2;
            }
            None => break,
        }
    }
    blocks
}

/// Collect shown-text fragments from one content payload, preferring
/// `BT..ET` blocks when present.
fn pdf_fragments_from_content(content: &[u8]) -> Vec<String> {
    let mut fragments = Vec::new();
    let blocks = find_bt_et_blocks(content);
    if blocks.is_empty() {
        collect_pdf_fragments_in_slice(content, false, &mut fragments);
    } else {
        for (start, end) in blocks {
            collect_pdf_fragments_in_slice(&content[start..end], true, &mut fragments);
        }
    }
    fragments
}

/// Single left-to-right pass collecting literal `(...)` and hex `<...>`
/// strings in reading order. Inside `BT..ET` every literal/hex string is
/// shown text; outside, literals are accepted and hex strings require a
/// nearby `Tj`/`TJ` so dictionary hex IDs are not collected as text.
fn collect_pdf_fragments_in_slice(slice: &[u8], in_text_block: bool, out: &mut Vec<String>) {
    let mut i = 0usize;
    while i < slice.len() {
        if slice[i] == b'(' {
            if let Some((inner, next)) = read_pdf_literal(slice, i) {
                let decoded = decode_pdf_literal(&inner);
                if !decoded.trim().is_empty() {
                    out.push(decoded);
                }
                i = next;
                continue;
            }
        } else if slice[i] == b'<' && slice.get(i + 1) != Some(&b'<') {
            if let Some(gt_rel) = (i + 1..slice.len()).find(|&j| slice[j] == b'>') {
                let inner_bytes = &slice[i + 1..gt_rel];
                let is_hex = !inner_bytes.is_empty()
                    && inner_bytes
                        .iter()
                        .all(|b| b.is_ascii_hexdigit() || b.is_ascii_whitespace());
                if is_hex {
                    let accept = if in_text_block {
                        true
                    } else {
                        let window_end = (gt_rel + 1).min(slice.len());
                        let look_end = (window_end + 64).min(slice.len());
                        contains_subslice(&slice[window_end..look_end], b"Tj")
                            || contains_subslice(&slice[window_end..look_end], b"TJ")
                    };
                    if accept {
                        if let Some(s) = decode_pdf_hex(&String::from_utf8_lossy(inner_bytes)) {
                            if !s.trim().is_empty() {
                                out.push(s);
                            }
                        }
                    }
                }
                i = gt_rel + 1;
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

/// True when `raw` looks like UTF-16BE text: even length, at least half
/// of the high bytes are zero and some low byte is non-zero.
fn looks_like_utf16be(raw: &[u8]) -> bool {
    if raw.len() < 4 || raw.len() % 2 != 0 {
        return false;
    }
    let pairs = raw.len() / 2;
    let zero_high = (0..pairs).filter(|&i| raw[2 * i] == 0).count();
    let any_low = (0..pairs).any(|i| raw[2 * i + 1] != 0);
    any_low && zero_high * 2 >= pairs
}

/// Decode UTF-16BE bytes (with surrogate-pair handling), skipping NULs.
fn decode_utf16be(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .collect();
    let mut out = String::with_capacity(units.len());
    let mut i = 0usize;
    while i < units.len() {
        let u = units[i];
        if u == 0 {
            i += 1;
            continue;
        }
        if (0xD800..0xDC00).contains(&u) && i + 1 < units.len() {
            let v = units[i + 1];
            if (0xDC00..0xE000).contains(&v) {
                let code = 0x10000u32 + (((u as u32) - 0xD800) << 10) + ((v as u32) - 0xDC00);
                if let Some(ch) = char::from_u32(code) {
                    out.push(ch);
                }
                i += 2;
                continue;
            }
        }
        if let Some(ch) = char::from_u32(u as u32) {
            out.push(ch);
        }
        i += 1;
    }
    out
}

fn decode_pdf_literal(raw: &[u8]) -> String {
    // UTF-16BE literal strings carry a FE FF BOM (or the zero-high-byte
    // pattern); decode those before the escape/Latin-1 path.
    if raw.starts_with(&[0xFEu8, 0xFFu8]) {
        return decode_utf16be(&raw[2..]);
    }
    if looks_like_utf16be(raw) {
        return decode_utf16be(raw);
    }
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

fn decode_pdf_hex(hex: &str) -> Option<String> {
    let mut clean: String = hex.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if clean.is_empty() {
        return None;
    }
    // PDF pads an odd final nibble with a trailing zero.
    if clean.len() % 2 != 0 {
        clean.push('0');
    }
    let mut bytes = Vec::with_capacity(clean.len() / 2);
    let chars: Vec<char> = clean.chars().collect();
    for pair in chars.chunks(2) {
        let s: String = pair.iter().collect();
        bytes.push(u8::from_str_radix(&s, 16).ok()?);
    }
    // UTF-16BE: explicit FE FF BOM, or the zero-high-byte pattern.
    if bytes.starts_with(&[0xFEu8, 0xFFu8]) {
        return Some(decode_utf16be(&bytes[2..]));
    }
    if looks_like_utf16be(&bytes) {
        return Some(decode_utf16be(&bytes));
    }
    if bytes.contains(&0) {
        // Embedded NULs without a clear pattern: UTF-16BE is the best guess
        // for even-length data, otherwise strip NULs below via UTF-8 path.
        if bytes.len() % 2 == 0 {
            let decoded = decode_utf16be(&bytes);
            if !decoded.is_empty() {
                return Some(decoded);
            }
        }
    }
    // Try UTF-8 first, else Latin-1 mapping.
    if let Ok(s) = String::from_utf8(bytes.clone()) {
        return Some(s);
    }
    Some(
        bytes
            .iter()
            .filter(|&&b| b != 0)
            .map(|b| char::from_u32(*b as u32).unwrap_or(' '))
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// Offline hybrid vector RAG helpers (pure Rust, zero external deps)
// ---------------------------------------------------------------------------

/// Dimension of vectors produced by [`embed_local_text`].
pub const LOCAL_EMBED_DIM: usize = 256;

/// FNV-1a 64-bit hash: deterministic across runs/platforms (unlike
/// `std::collections::hash_map::DefaultHasher`, whose keys are random).
fn fnv1a_hash(bytes: &[u8]) -> u64 {
    const OFFSET: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x100000001b3;
    let mut hash = OFFSET;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

fn hash_bucket_and_sign(hash: u64) -> (usize, f32) {
    let bucket = (hash % LOCAL_EMBED_DIM as u64) as usize;
    // Sign from a high bit so it is ~independent of the low bucket bits.
    let sign = if (hash >> 63) & 1 == 1 { -1.0 } else { 1.0 };
    (bucket, sign)
}

/// Embed `text` into an L2-normalized [`LOCAL_EMBED_DIM`]-dim vector using
/// signed feature hashing over words and character trigrams.
///
/// - Words are lower-cased alphanumeric tokens (weight 1.0 each).
/// - Each word's char trigrams contribute weight 0.5, so fuzzy/typo
///   variants sharing trigrams still land near each other.
/// - Deterministic and 100% offline: no model, no network, no crates.
/// - Empty / whitespace-only input yields the zero vector (norm 0).
pub fn embed_local_text(text: &str) -> Vec<f32> {
    let mut vec = vec![0.0f32; LOCAL_EMBED_DIM];
    let lowered = text.to_lowercase();
    for word in lowered
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        let (bucket, sign) = hash_bucket_and_sign(fnv1a_hash(word.as_bytes()));
        vec[bucket] += sign * 1.0;
        let chars: Vec<char> = word.chars().collect();
        if chars.len() >= 3 {
            for window in chars.windows(3) {
                let trigram: String = window.iter().collect();
                let (b, s) = hash_bucket_and_sign(fnv1a_hash(trigram.as_bytes()));
                vec[b] += s * 0.5;
            }
        }
    }
    let norm = vec.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm == 0.0 || !norm.is_finite() {
        return vec![0.0f32; LOCAL_EMBED_DIM];
    }
    for v in &mut vec {
        *v /= norm;
    }
    vec
}

/// Serialize a vector as little-endian `f32` bytes (4 bytes per element).
pub fn encode_embedding(vec: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(vec.len() * 4);
    for value in vec {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// Deserialize little-endian `f32` bytes from [`encode_embedding`].
/// A trailing partial chunk (length not a multiple of 4) is ignored.
pub fn decode_embedding(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

/// Cosine similarity of two vectors (0.0 for empty/zero-norm input).
/// Uses the overlapping prefix when lengths differ; result is clamped
/// to `[-1.0, 1.0]` to absorb floating-point drift.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let len = a.len().min(b.len());
    let mut dot = 0.0f32;
    let mut norm_a = 0.0f32;
    let mut norm_b = 0.0f32;
    for i in 0..len {
        dot += a[i] * b[i];
        norm_a += a[i] * a[i];
        norm_b += b[i] * b[i];
    }
    if norm_a == 0.0 || norm_b == 0.0 {
        return 0.0;
    }
    let denom = norm_a.sqrt() * norm_b.sqrt();
    if denom == 0.0 || !denom.is_finite() {
        return 0.0;
    }
    (dot / denom).clamp(-1.0, 1.0)
}

/// Reciprocal Rank Fusion of two ranked id lists (FTS + vector):
/// `score(id) = sum over lists of 1 / (k + rank)` with 1-based ranks.
/// Duplicate ids within one list count only at their first (best) rank.
/// Results are sorted by descending score, ties broken by id (ascending)
/// so output is deterministic. A non-finite or negative `k` falls back
/// to 60.0; `k = 0.0` is honoured (top hit scores 1.0 per list).
pub fn rrf_fuse_ids(fts_ids: &[String], vec_ids: &[String], k: f32) -> Vec<(String, f32)> {
    let k = if k.is_finite() && k >= 0.0 { k } else { 60.0 };
    let mut scores: HashMap<String, f32> = HashMap::new();
    for list in [fts_ids, vec_ids] {
        let mut seen: HashSet<&str> = HashSet::new();
        for (rank, id) in list.iter().enumerate() {
            if !seen.insert(id.as_str()) {
                continue;
            }
            let add = 1.0 / (k + (rank + 1) as f32);
            *scores.entry(id.clone()).or_insert(0.0) += add;
        }
    }
    let mut fused: Vec<(String, f32)> = scores.into_iter().collect();
    fused.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    fused
}

// ---------------------------------------------------------------------------
// C05 scored project-knowledge retrieval (pure, offline, no new crates)
// ---------------------------------------------------------------------------
/// Fold common Latin diacritics + lowercase so e.g. `santé`, `sueno`
/// (sueño) and `groß` compare equal to their ASCII forms.
fn fold_latin_char(c: char, out: &mut String) {
    // Lowercase first so uppercase accented letters (È, À…) also fold.
    let c = c.to_lowercase().next().unwrap_or(c);
    match c {
        'à'|'á'|'â'|'ã'|'ä'|'å'|'ā'|'ă'|'ą' => out.push('a'),
        'è'|'é'|'ê'|'ë'|'ē'|'ĕ'|'ė'|'ę'|'ě' => out.push('e'),
        'ì'|'í'|'î'|'ï'|'ĩ'|'ī'|'ĭ'|'į'|'ı' => out.push('i'),
        'ò'|'ó'|'ô'|'õ'|'ö'|'ø'|'ō'|'ŏ'|'ő' => out.push('o'),
        'ù'|'ú'|'û'|'ü'|'ũ'|'ū'|'ŭ'|'ů'|'ű'|'ų' => out.push('u'),
        'ý'|'ÿ' => out.push('y'), 'ñ'|'ń'|'ņ'|'ň' => out.push('n'),
        'ç'|'ć'|'ĉ'|'ċ'|'č' => out.push('c'), 'ß' => out.push_str("ss"),
        'æ' => out.push_str("ae"), 'œ' => out.push_str("oe"),
        'ś'|'ŝ'|'ş'|'š' => out.push('s'), 'ź'|'ż'|'ž' => out.push('z'),
        'ğ'|'ĝ'|'ġ'|'ģ' => out.push('g'), 'ĺ'|'ļ'|'ľ'|'ŀ'|'ł' => out.push('l'),
        'ŕ'|'ŗ'|'ř' => out.push('r'), 'ď'|'đ'|'ð' => out.push('d'),
        'ť'|'ŧ' => out.push('t'), 'ķ' => out.push('k'), 'ĥ'|'ħ' => out.push('h'),
        'ĵ' => out.push('j'),
        _ => { for lc in c.to_lowercase() { out.push(lc); } }
    }
}
pub fn normalize_knowledge_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() { fold_latin_char(c, &mut out); }
    out
}
fn knowledge_tokens(text: &str) -> Vec<String> {
    normalize_knowledge_text(text).split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).map(str::to_string).collect()
}
fn is_knowledge_stopword(t: &str) -> bool {
    matches!(t, "the"|"a"|"an"|"and"|"or"|"of"|"to"|"in"|"on"|"is"|"are"|"was"|"were"|"how"|"what"|"why"|"when"|"where"|"which"|"who"|"do"|"does"|"did"|"le"|"la"|"les"|"de"|"des"|"du"|"et"|"est"|"un"|"une"|"au"|"aux"|"el"|"los"|"las"|"en"|"y"|"es"|"una"|"uno"|"der"|"die"|"das"|"und"|"ist"|"ein"|"eine"|"il"|"lo"|"gli"|"di"|"e"|"o")
}
fn content_tokens(text: &str) -> Vec<String> {
    let all = knowledge_tokens(text);
    let kept: Vec<String> = all.iter().filter(|t| t.chars().count() >= 2 && !is_knowledge_stopword(t)).cloned().collect();
    if kept.is_empty() { all } else { kept }
}
/// Small multilingual synonym map: token -> canonical token. Deliberately
/// narrow and deterministic; unknown tokens map to themselves.
pub fn synonym_canonical(token: &str) -> &str {
    match token {
        "buy"|"buys"|"buying"|"bought"|"purchase"|"purchasing"|"purchased"|"acheter"|"achete"|"comprar"|"compra"|"kaufen"|"kauft"|"acquistare"|"acquista" => "buy",
        "food"|"foods"|"groceries"|"grocery"|"aliment"|"aliments"|"nourriture"|"comida"|"essen"|"lebensmittel"|"alimento"|"cibo" => "food",
        "sleep"|"sleeping"|"sleeps"|"asleep"|"somnolence"|"sommeil"|"dormir"|"dort"|"sueno"|"schlaf"|"schlafen"|"schlaft"|"sonno"|"dormire" => "sleep",
        "memory"|"memories"|"memoire"|"memoria"|"recuerdo"|"erinnerung"|"gedachtnis" => "memory",
        "price"|"pricing"|"priced"|"cost"|"costs"|"costing"|"prix"|"precio"|"kosten"|"preis"|"tarif"|"prezzo" => "price",
        "doctor"|"doctors"|"physician"|"medecin"|"medico"|"arzt"|"docteur"|"dottore" => "doctor",
        "child"|"children"|"enfant"|"enfants"|"nino"|"ninos"|"kind"|"kinder"|"kid"|"kids"|"bambino" => "child",
        "work"|"working"|"works"|"travail"|"trabajo"|"arbeit"|"arbeitet"|"lavoro" => "work",
        "study"|"studying"|"studies"|"learn"|"learning"|"learned"|"etudier"|"estudiar"|"lernen"|"lernt"|"apprendre"|"aprendiz"|"studiare"|"imparare" => "study",
        "fast"|"rapid"|"rapide"|"rapido"|"rapida"|"schnell"|"veloce" => "fast",
        "health"|"healthy"|"sante"|"salud"|"gesundheit"|"gesund"|"salute" => "health",
        "home"|"house"|"maison"|"casa"|"haus"|"hogar"|"zuhause" => "home",
        "help"|"helps"|"helping"|"aide"|"aider"|"ayuda"|"hilfe"|"aiuto"|"assistance" => "help",
        "big"|"large"|"grand"|"grande"|"gros"|"grosse"|"gross"|"gran" => "big",
        "expensive"|"cheres"|"chere"|"caro"|"teuer" => "expensive",
        other => other,
    }
}
fn knowledge_trigrams(text: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    for tok in content_tokens(text) {
        let padded = format!("#{tok}#"); let chars: Vec<char> = padded.chars().collect();
        if chars.len() >= 3 { for w in chars.windows(3) { out.insert(w.iter().collect()); } } else { out.insert(padded); }
    }
    out
}
fn set_f1(query: &HashSet<String>, doc: &HashSet<String>) -> f64 {
    if query.is_empty() || doc.is_empty() { return 0.0; }
    let inter = query.intersection(doc).count() as f64;
    let p = inter / doc.len() as f64; let r = inter / query.len() as f64;
    if p + r == 0.0 { 0.0 } else { 2.0 * p * r / (p + r) }
}
/// Component scores for one (query, text) pair (C05).
#[derive(Debug, Clone, PartialEq)]
pub struct KnowledgeTextScore {
    pub combined: f64, pub keyword_score: f64, pub trigram_score: f64,
    pub synonym_score: f64, pub embedding_score: f64,
}
pub fn score_knowledge_text(query: &str, text: &str) -> KnowledgeTextScore {
    let q_raw: HashSet<String> = content_tokens(query).into_iter().collect();
    let d_raw: HashSet<String> = content_tokens(text).into_iter().collect();
    let q_can: HashSet<String> = q_raw.iter().map(|t| synonym_canonical(t).to_string()).collect();
    let d_can: HashSet<String> = d_raw.iter().map(|t| synonym_canonical(t).to_string()).collect();
    let keyword = set_f1(&q_can, &d_can);
    let synonym = if q_can.is_empty() { 0.0 } else { q_can.intersection(&d_can).count() as f64 / q_can.len() as f64 };
    let qt = knowledge_trigrams(query); let dt = knowledge_trigrams(text);
    let trigram = if qt.is_empty() || dt.is_empty() { 0.0 } else { qt.intersection(&dt).count() as f64 / qt.union(&dt).count() as f64 };
    let raw_f1 = set_f1(&q_raw, &d_raw);
    let embedding = cosine_similarity(&embed_local_text(query), &embed_local_text(text)).clamp(0.0, 1.0) as f64;
    // Canonical (synonym-expanded) keyword dominates; trigrams carry
    // typos/paraphrase morphology; embedding is a weak fuzzy tie-break.
    let combined = (0.45 * keyword + 0.15 * raw_f1 + 0.25 * trigram + 0.15 * embedding).clamp(0.0, 1.0);
    KnowledgeTextScore { combined, keyword_score: keyword, trigram_score: trigram, synonym_score: synonym, embedding_score: embedding }
}
/// One chunk to index/search. `byte_start`/`byte_end` are source-passage
/// offsets (bytes into the file's extracted text); 0..content.len() when
/// the source text is unknown.
#[derive(Debug, Clone, PartialEq)]
pub struct KnowledgeChunkInput {
    pub chunk_id: String, pub project_id: String, pub file_id: String,
    pub filename: String, pub chunk_index: i64, pub content: String,
    pub byte_start: usize, pub byte_end: usize,
}
impl KnowledgeChunkInput {
    pub fn new(chunk_id: impl Into<String>, project_id: impl Into<String>, file_id: impl Into<String>, filename: impl Into<String>, chunk_index: i64, content: impl Into<String>) -> Self {
        let content = content.into(); let end = content.len();
        Self { chunk_id: chunk_id.into(), project_id: project_id.into(), file_id: file_id.into(), filename: filename.into(), chunk_index, content, byte_start: 0, byte_end: end }
    }
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct KnowledgeCitation {
    pub filename: String, pub chunk_index: i64,
    pub byte_start: usize, pub byte_end: usize,
    pub char_start: usize, pub char_end: usize,
    pub label: String,
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ScoredKnowledgeHit {
    pub chunk_id: String, pub project_id: String, pub file_id: String,
    pub filename: String, pub chunk_index: i64, pub content: String, pub snippet: String,
    pub score: f64, pub keyword_score: f64, pub trigram_score: f64, pub synonym_score: f64, pub embedding_score: f64,
    pub byte_start: usize, pub byte_end: usize, pub citation: KnowledgeCitation,
}
#[derive(Debug, Clone, PartialEq)]
pub struct LocatedChunk { pub content: String, pub byte_start: usize, pub byte_end: usize, pub char_start: usize, pub char_end: usize }
/// Locate each chunk in `source` sequentially (byte + char offsets).
/// Chunks not found verbatim get the cursor position (still monotonic).
pub fn locate_chunks(source: &str, chunks: &[String]) -> Vec<LocatedChunk> {
    let mut cursor = 0usize; let mut out = Vec::with_capacity(chunks.len());
    for chunk in chunks {
        let (bs, be) = match source[cursor..].find(chunk.as_str()) {
            Some(rel) => (cursor + rel, cursor + rel + chunk.len()),
            None => match source.find(chunk.as_str()) { Some(p) => (p, p + chunk.len()), None => (cursor.min(source.len()), cursor.min(source.len())) },
        };
        let cs = source[..bs.min(source.len())].chars().count();
        let ce = source[..be.min(source.len())].chars().count();
        cursor = be;
        out.push(LocatedChunk { content: chunk.clone(), byte_start: bs, byte_end: be, char_start: cs, char_end: ce });
    }
    out
}
pub fn find_passage_offset(source: &str, passage: &str) -> (usize, usize) {
    match source.find(passage) { Some(p) => (p, p + passage.len()), None => (0, passage.len().min(source.len())) }
}
fn knowledge_snippet(content: &str, query: &str) -> String {
    let chars: Vec<char> = content.chars().collect();
    if chars.len() <= 240 { return content.to_string(); }
    let lower = normalize_knowledge_text(content);
    let mut best = 0usize;
    for tok in content_tokens(query) {
        if let Some(pos) = lower.find(&tok) { best = lower[..pos].chars().count(); break; }
    }
    let start = best.saturating_sub(80); let end = (start + 240).min(chars.len());
    let mut s: String = chars[start..end].iter().collect();
    if start > 0 { s = format!("...{s}"); } if end < chars.len() { s.push_str("..."); }
    s
}
fn make_hit(chunk: &KnowledgeChunkInput, score: &KnowledgeTextScore) -> ScoredKnowledgeHit {
    let byte_start = chunk.byte_start; let byte_end = chunk.byte_end.max(byte_start);
    let cs = byte_start_to_char(chunk, byte_start); let ce = byte_start_to_char(chunk, byte_end);
    let citation = KnowledgeCitation { filename: chunk.filename.clone(), chunk_index: chunk.chunk_index, byte_start, byte_end, char_start: cs, char_end: ce, label: format!("{}#chunk {} [{}..{}]", chunk.filename, chunk.chunk_index, byte_start, byte_end) };
    ScoredKnowledgeHit { chunk_id: chunk.chunk_id.clone(), project_id: chunk.project_id.clone(), file_id: chunk.file_id.clone(), filename: chunk.filename.clone(), chunk_index: chunk.chunk_index, content: chunk.content.clone(), snippet: knowledge_snippet(&chunk.content, ""), score: score.combined, keyword_score: score.keyword_score, trigram_score: score.trigram_score, synonym_score: score.synonym_score, embedding_score: score.embedding_score, byte_start, byte_end, citation }
}
fn byte_start_to_char(chunk: &KnowledgeChunkInput, byte_offset: usize) -> usize {
    // When offsets are chunk-local (byte_start at 0 for a fresh chunk) this
    // is exact; for source offsets it is clamped into the chunk span.
    let local = byte_offset.saturating_sub(chunk.byte_start).min(chunk.content.len());
    chunk.content[..local].chars().count()
}
/// Stateless scored search over a slice. Strictly filters to `project_id`:
/// a chunk from any other project can never be returned.
pub fn search_knowledge_chunks(chunks: &[KnowledgeChunkInput], project_id: &str, query: &str, limit: usize) -> Vec<ScoredKnowledgeHit> {
    if limit == 0 || query.trim().is_empty() { return Vec::new(); }
    let mut hits: Vec<ScoredKnowledgeHit> = Vec::new();
    for chunk in chunks.iter().filter(|c| c.project_id == project_id) {
        let score = score_knowledge_text(query, &chunk.content);
        if score.combined <= 0.03 { continue; }
        let mut hit = make_hit(chunk, &score);
        hit.snippet = knowledge_snippet(&chunk.content, query);
        hits.push(hit);
    }
    hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.chunk_index.cmp(&b.chunk_index)).then_with(|| a.chunk_id.cmp(&b.chunk_id)));
    hits.truncate(limit);
    hits
}
/// Stateful per-project index (C05). Keyed by (project_id, chunk_id), so
/// the same chunk/file id in two projects never collides. Removal deletes
/// the entry outright — forgotten chunks cannot resurface, including
/// after another project's file is refreshed.
#[derive(Debug, Default, Clone)]
pub struct ProjectKnowledgeIndex { chunks: HashMap<(String, String), KnowledgeChunkInput> }
impl ProjectKnowledgeIndex {
    pub fn new() -> Self { Self::default() }
    pub fn len(&self) -> usize { self.chunks.len() }
    pub fn is_empty(&self) -> bool { self.chunks.is_empty() }
    pub fn upsert_chunk(&mut self, chunk: KnowledgeChunkInput) {
        self.chunks.insert((chunk.project_id.clone(), chunk.chunk_id.clone()), chunk);
    }
    /// Replace ALL chunks of one file in one project (refresh). Chunks of
    /// the same file id in OTHER projects are untouched. Chunk ids are
    /// deterministic (`{file_id}:{index}`) within the project.
    pub fn refresh_file(&mut self, project_id: &str, file_id: &str, filename: &str, chunks: &[String]) -> usize {
        self.remove_file(project_id, file_id);
        for (i, content) in chunks.iter().enumerate() {
            self.upsert_chunk(KnowledgeChunkInput::new(format!("{file_id}:{i}"), project_id, file_id, filename, i as i64, content.clone()));
        }
        chunks.len()
    }
    /// Index a file from its full source text + chunks, recording the
    /// source byte/char passage offsets of every chunk.
    pub fn refresh_file_from_source(&mut self, project_id: &str, file_id: &str, filename: &str, source: &str, chunks: &[String]) -> usize {
        self.remove_file(project_id, file_id);
        for (i, loc) in locate_chunks(source, chunks).iter().enumerate() {
            let mut c = KnowledgeChunkInput::new(format!("{file_id}:{i}"), project_id, file_id, filename, i as i64, loc.content.clone());
            c.byte_start = loc.byte_start; c.byte_end = loc.byte_end;
            self.upsert_chunk(c);
        }
        chunks.len()
    }
    pub fn remove_file(&mut self, project_id: &str, file_id: &str) -> usize {
        let before = self.chunks.len();
        self.chunks.retain(|(pid, _), c| !(pid == project_id && c.file_id == file_id));
        before - self.chunks.len()
    }
    pub fn remove_project(&mut self, project_id: &str) -> usize {
        let before = self.chunks.len();
        self.chunks.retain(|(pid, _), _| pid != project_id);
        before - self.chunks.len()
    }
    pub fn clear(&mut self) { self.chunks.clear(); }
    pub fn search_project(&self, project_id: &str, query: &str, limit: usize) -> Vec<ScoredKnowledgeHit> {
        let scoped: Vec<KnowledgeChunkInput> = self.chunks.values().filter(|c| c.project_id == project_id).cloned().collect();
        search_knowledge_chunks(&scoped, project_id, query, limit)
    }
}
// ---------------------------------------------------------------------------
// Base64 (RFC 4648, standard alphabet, pure std)
// ---------------------------------------------------------------------------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[n as usize & 63] as char
        } else {
            '='
        });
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
            let cand_len =
                tail.chars().count() + (if tail.is_empty() { 0 } else { sep_len }) + piece_len;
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
                nxt.is_whitespace() || matches!(nxt, '"' | '\'' | ')' | ']' | '}' | '”' | '’')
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
    chars
        .chunks(max_chars)
        .map(|c| c.iter().collect())
        .collect()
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
    tail_chars
        .iter()
        .collect::<String>()
        .trim_start()
        .to_string()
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
        let mut entries: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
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
            assert!(
                c.chars().count() <= 1200,
                "chunk too long: {}",
                c.chars().count()
            );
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
        let dir =
            std::env::temp_dir().join(format!("kotoba-knowledge-test-{}", std::process::id()));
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
            zip.start_file(
                "word/document.xml",
                zip::write::SimpleFileOptions::default(),
            )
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
        // Octal + standard escapes.
        assert_eq!(decode_pdf_literal(br"\050Hi\051"), "(Hi)");
        assert_eq!(decode_pdf_literal(b"a\\nb"), "a\nb");
        // UTF-16BE hex with BOM (FEFF + 'Hi') and without BOM.
        assert_eq!(decode_pdf_hex("FEFF00480069"), Some("Hi".to_string()));
        assert_eq!(decode_pdf_hex("00480069"), Some("Hi".to_string()));
        assert_eq!(
            decode_pdf_hex("FEFF00480065006C006C006F"),
            Some("Hello".to_string())
        );
        let bytes = b"%PDF-1.4\nstream\n(Hello PDF) Tj\nendstream\n%%EOF";
        let text = extract_pdf_text_from_bytes(bytes).unwrap();
        assert!(text.contains("Hello PDF"), "got: {text}");
    }

    fn zlib_compress(data: &[u8]) -> Vec<u8> {
        use flate2::write::ZlibEncoder;
        use flate2::Compression;
        use std::io::Write;
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(data).unwrap();
        enc.finish().unwrap()
    }

    fn deflate_compress(data: &[u8]) -> Vec<u8> {
        use flate2::write::DeflateEncoder;
        use flate2::Compression;
        use std::io::Write;
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(data).unwrap();
        enc.finish().unwrap()
    }

    fn make_flate_pdf(content: &[u8], compressed: &[u8]) -> Vec<u8> {
        let _ = content;
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n1 0 obj\n<< /Length ");
        pdf.extend_from_slice(compressed.len().to_string().as_bytes());
        pdf.extend_from_slice(b" /Filter /FlateDecode >>\nstream\n");
        pdf.extend_from_slice(compressed);
        pdf.extend_from_slice(b"\nendstream\nendobj\n%%EOF");
        pdf
    }

    #[test]
    fn pdf_flate_decode_zlib_extraction() {
        // BT..ET block with Tj, a TJ array, and a UTF-16BE hex string.
        let content: &[u8] = b"BT /F1 12 Tf (Hello Flate) Tj [(Second ) 120 (Line)] TJ <FEFF00480065 004C006C006F> Tj ET";
        let pdf = make_flate_pdf(content, &zlib_compress(content));
        let text = extract_pdf_text_from_bytes(&pdf).unwrap();
        assert!(text.contains("Hello Flate"), "got: {text}");
        assert!(text.contains("Second"), "got: {text}");
        assert!(text.contains("Line"), "got: {text}");
        assert!(text.contains("Hello"), "utf16 hex missing, got: {text}");
    }

    #[test]
    fn pdf_flate_decode_raw_deflate_fallback() {
        let content: &[u8] = b"BT (Raw Deflate Works) Tj ET";
        let pdf = make_flate_pdf(content, &deflate_compress(content));
        let text = extract_pdf_text_from_bytes(&pdf).unwrap();
        assert!(text.contains("Raw Deflate Works"), "got: {text}");
    }

    #[test]
    fn pdf_bt_et_uncompressed_and_utf16be_hex() {
        let bytes: &[u8] = b"%PDF-1.4\nstream\nBT (Plain Text) Tj <0048006900200074006800650072 0065> Tj ET\nendstream\n%%EOF";
        let text = extract_pdf_text_from_bytes(bytes).unwrap();
        assert!(text.contains("Plain Text"), "got: {text}");
        assert!(text.contains("Hi there"), "got: {text}");
    }

    #[test]
    fn pdf_empty_or_unextractable_returns_err() {
        // Empty, header-only, BT..ET with no strings, and garbage streams.
        assert!(extract_pdf_text_from_bytes(b"").is_err());
        assert!(extract_pdf_text_from_bytes(b"%PDF-1.4\n%%EOF").is_err());
        assert!(extract_pdf_text_from_bytes(b"%PDF-1.4\nstream\nBT ET\nendstream").is_err());
        let content: &[u8] = b"BT ET";
        let pdf = make_flate_pdf(content, &zlib_compress(content));
        assert!(extract_pdf_text_from_bytes(&pdf).is_err());
        // The error must be clean and must not be the old fallback sentence.
        let err = extract_pdf_text_from_bytes(b"").unwrap_err();
        assert!(err.contains("no extractable text"), "got: {err}");
        assert!(!err.contains("PDF text extraction:"), "got: {err}");
        assert!(!err.contains("Consider attaching"), "got: {err}");
    }

    #[test]
    fn pdf_via_extract_file_and_unextractable_file_err() {
        let dir = std::env::temp_dir().join(format!("kotoba-pdf-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let content: &[u8] = b"BT (File Level PDF) Tj ET";
        let good = dir.join("good.pdf");
        std::fs::write(&good, make_flate_pdf(content, &zlib_compress(content))).unwrap();
        let extracted = extract_file_from_path(&good).unwrap();
        assert!(extracted.extracted_text.contains("File Level PDF"));
        assert_eq!(extracted.mime_type, "application/pdf");
        // Unextractable PDF surfaces Err, never a fallback sentence as text.
        let bad = dir.join("bad.pdf");
        std::fs::write(&bad, b"%PDF-1.4\n%%EOF").unwrap();
        let err = extract_file_from_path(&bad).unwrap_err();
        assert!(err.contains("no extractable text"), "got: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn embed_local_text_dim_norm_deterministic() {
        let v = embed_local_text("Hello world, hello knowledge base!");
        assert_eq!(v.len(), LOCAL_EMBED_DIM);
        assert_eq!(LOCAL_EMBED_DIM, 256);
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-5, "norm={norm}");
        assert!(v.iter().all(|x| x.is_finite()));
        // Deterministic and case/punctuation-insensitive.
        assert_eq!(v, embed_local_text("Hello world, hello knowledge base!"));
        assert_eq!(v, embed_local_text("HELLO WORLD HELLO KNOWLEDGE BASE"));
        // Empty input is the zero vector.
        assert_eq!(embed_local_text(""), vec![0.0f32; LOCAL_EMBED_DIM]);
        assert_eq!(embed_local_text("  !!!  "), vec![0.0f32; LOCAL_EMBED_DIM]);
    }

    #[test]
    fn embed_local_text_similar_beats_dissimilar_and_fuzzy() {
        let query = embed_local_text("the quick brown fox jumps over");
        let similar = embed_local_text("quick brown fox jumps");
        let dissimilar = embed_local_text("quantum astrophysics lecture notes");
        assert!(cosine_similarity(&query, &similar) > cosine_similarity(&query, &dissimilar));
        assert!(cosine_similarity(&query, &similar) > 0.3);
        // Char trigrams: a typo variant still matches its source word.
        let a = embed_local_text("retrieval augmented generation");
        let typo = embed_local_text("retrival augmented generation");
        let unrelated = embed_local_text("banana bread recipe oven");
        assert!(cosine_similarity(&a, &typo) > cosine_similarity(&a, &unrelated));
        assert!(cosine_similarity(&a, &typo) > 0.2);
    }

    #[test]
    fn embedding_encode_decode_roundtrip() {
        let v = vec![0.0f32, 1.0, -1.0, 3.14159, -2.5, 1e-6];
        let bytes = encode_embedding(&v);
        assert_eq!(bytes.len(), v.len() * 4);
        let back = decode_embedding(&bytes);
        assert_eq!(back.len(), v.len());
        for (x, y) in v.iter().zip(back.iter()) {
            assert!((x - y).abs() < 1e-6, "{x} vs {y}");
        }
        assert!(encode_embedding(&[]).is_empty());
        assert!(decode_embedding(&[]).is_empty());
        // Trailing partial chunk is ignored, not a panic.
        let mut truncated = bytes.clone();
        truncated.extend_from_slice(&[0xFF, 0xFF]);
        assert_eq!(decode_embedding(&truncated).len(), v.len());
        // Roundtrip through a real embedding.
        let emb = embed_local_text("roundtrip me please");
        let back = decode_embedding(&encode_embedding(&emb));
        assert_eq!(back.len(), LOCAL_EMBED_DIM);
        for (x, y) in emb.iter().zip(back.iter()) {
            assert!((x - y).abs() < 1e-6);
        }
    }

    #[test]
    fn cosine_similarity_cases() {
        assert!((cosine_similarity(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
        assert!((cosine_similarity(&[1.0, 0.0], &[-1.0, 0.0]) + 1.0).abs() < 1e-6);
        assert!(cosine_similarity(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-6);
        assert_eq!(cosine_similarity(&[], &[1.0]), 0.0);
        assert_eq!(cosine_similarity(&[0.0, 0.0], &[1.0, 1.0]), 0.0);
        // Mismatched lengths use the overlapping prefix.
        assert!((cosine_similarity(&[1.0, 0.0, 99.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
        // Self-similarity of a real embedding is 1.
        let e = embed_local_text("cosine of itself");
        assert!((cosine_similarity(&e, &e) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn rrf_fusion_orders_and_scores() {
        let fts = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let vec_ids = vec!["b".to_string(), "a".to_string(), "d".to_string()];
        let fused = rrf_fuse_ids(&fts, &vec_ids, 60.0);
        assert_eq!(fused.len(), 4);
        // a and b appear in both lists, so they outrank c and d.
        assert!((fused[0].0.as_str() == "a" || fused[0].0.as_str() == "b"));
        assert!((fused[1].0.as_str() == "a" || fused[1].0.as_str() == "b"));
        assert!(fused[0].1 > fused[2].1 && fused[1].1 > fused[2].1);
        // a == b score (1/61 + 1/62), deterministic tie-break by id.
        assert_eq!(fused[0].0, "a");
        assert_eq!(fused[1].0, "b");
        assert!((fused[0].1 - (1.0 / 61.0 + 1.0 / 62.0)).abs() < 1e-6);
        // Single-list ordering is preserved.
        let only = rrf_fuse_ids(&fts, &[], 60.0);
        assert_eq!(
            only.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
            vec!["a", "b", "c"]
        );
        assert!((only[0].1 - 1.0 / 61.0).abs() < 1e-6);
        // Empty inputs fuse to nothing; k=0 gives a top score of 1.0.
        assert!(rrf_fuse_ids(&[], &[], 60.0).is_empty());
        let zero_k = rrf_fuse_ids(&["x".to_string()], &[], 0.0);
        assert!((zero_k[0].1 - 1.0).abs() < 1e-6);
        // Duplicates within one list count once (first rank only).
        let dup = rrf_fuse_ids(
            &["a".to_string(), "a".to_string(), "b".to_string()],
            &[],
            60.0,
        );
        let a_score = dup.iter().find(|(id, _)| id == "a").unwrap().1;
        assert!(
            (a_score - 1.0 / 61.0).abs() < 1e-6,
            "dup double-counted: {a_score}"
        );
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

    #[test]
    fn zip_entry_cap_rejects_oversized_entries() {
        // A small compressed entry that inflates past the cap must be
        // refused by read_zip_entry rather than materialized in RAM.
        let dir = std::env::temp_dir().join(format!("kotoba-zip-cap-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bomb.docx");
        {
            use std::io::Write;
            let file = std::fs::File::create(&path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            zip.start_file(
                "word/document.xml",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            // > MAX_ZIP_ENTRY_BYTES of highly compressible zeros.
            let chunk = [0u8; 1024 * 1024];
            for _ in 0..(MAX_ZIP_ENTRY_BYTES as usize / chunk.len() + 1) {
                zip.write_all(&chunk).unwrap();
            }
            zip.finish().unwrap();
        }
        let mut archive = open_zip(&path).unwrap();
        assert!(read_zip_entry(&mut archive, "word/document.xml").is_none());
        let err = extract_file_from_path(&path).unwrap_err();
        assert!(err.contains("missing word/document.xml"), "got: {err}");
        let compressed = std::fs::metadata(&path).unwrap().len();
        assert!(
            compressed < MAX_ZIP_ENTRY_BYTES / 10,
            "fixture should stay tiny on disk, got {compressed}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn try_inflate_caps_oversized_streams() {
        // A stream that inflates past the PDF cap is discarded (None), and
        // pdf_stream_contents then falls back to the raw compressed bytes.
        let payload = vec![b'A'; (MAX_PDF_STREAM_BYTES as usize) + 1024 * 1024];
        let compressed = zlib_compress(&payload);
        assert!(compressed.len() < payload.len() / 10);
        assert!(try_inflate(&compressed).is_none());
        // Under the cap the same helper still inflates correctly.
        let small = zlib_compress(b"BT (ok) Tj ET");
        assert_eq!(try_inflate(&small).unwrap(), b"BT (ok) Tj ET");
    }

    fn png_bytes(total_len: usize) -> Vec<u8> {
        let header = b"\x89PNG\r\n\x1a\n";
        let mut buf = header.to_vec();
        buf.resize(total_len.max(header.len()), 0);
        buf
    }

    fn jpeg_bytes(total_len: usize) -> Vec<u8> {
        let header = b"\xFF\xD8\xFF\xE0";
        let mut buf = header.to_vec();
        buf.resize(total_len.max(header.len()), 0);
        buf
    }

    fn webp_bytes(total_len: usize) -> Vec<u8> {
        let mut buf = Vec::with_capacity(total_len.max(12));
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(b"WEBP");
        buf.resize(total_len.max(12), 0);
        buf
    }

    #[test]
    fn image_validation_accepts_valid_png_jpeg_webp() {
        assert!(validate_image_bytes(&png_bytes(16), "image/png", "a.png").is_ok());
        assert!(validate_image_bytes(&jpeg_bytes(16), "image/jpeg", "b.jpg").is_ok());
        assert!(validate_image_bytes(&jpeg_bytes(16), "image/jpg", "b.jpg").is_ok());
        assert!(validate_image_bytes(&webp_bytes(16), "image/webp", "c.webp").is_ok());
    }

    #[test]
    fn image_validation_rejects_empty_corrupt_and_mismatched() {
        let empty = validate_image_bytes(b"", "image/png", "empty.png").unwrap_err();
        assert!(empty.contains("empty"), "got: {empty}");

        let corrupt = validate_image_bytes(b"not really a png", "image/png", "bad.png").unwrap_err();
        assert!(corrupt.contains("corrupted") || corrupt.contains("not a valid"), "got: {corrupt}");

        let wrong_ext = validate_image_bytes(&jpeg_bytes(16), "image/png", "lies.png").unwrap_err();
        assert!(wrong_ext.contains("mismatched format"), "got: {wrong_ext}");
        assert!(wrong_ext.contains("image/jpeg"), "got: {wrong_ext}");

        let gif_as_png = validate_image_bytes(b"GIF89a\x01\x00", "image/png", "anim.png").unwrap_err();
        assert!(gif_as_png.contains("image/gif"), "got: {gif_as_png}");
    }

    #[test]
    fn image_extract_below_at_and_above_max_bytes() {
        let dir = std::env::temp_dir().join(format!("kotoba-image-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let below = dir.join("below.png");
        std::fs::write(&below, png_bytes(1024)).unwrap();
        let extracted_below = extract_file_from_path(&below).unwrap();
        assert_eq!(extracted_below.mime_type, "image/png");
        assert!(extracted_below.image_base64.as_deref().is_some_and(|s| !s.is_empty()));

        let exact = dir.join("exact.png");
        std::fs::write(&exact, png_bytes(MAX_IMAGE_BYTES as usize)).unwrap();
        let extracted_exact = extract_file_from_path(&exact).unwrap();
        assert_eq!(extracted_exact.byte_size, MAX_IMAGE_BYTES as usize);
        assert!(extracted_exact.image_base64.as_deref().is_some_and(|s| !s.is_empty()));

        let over = dir.join("over.png");
        std::fs::write(&over, png_bytes(MAX_IMAGE_BYTES as usize + 1)).unwrap();
        let err = extract_file_from_path(&over).unwrap_err();
        assert!(err.contains("4 MiB"), "got: {err}");
        assert!(err.to_ascii_lowercase().contains("resize"), "got: {err}");
        assert!(err.to_ascii_lowercase().contains("compress"), "got: {err}");

        let empty = dir.join("empty.jpg");
        std::fs::write(&empty, b"").unwrap();
        let err = extract_file_from_path(&empty).unwrap_err();
        assert!(err.contains("empty"), "got: {err}");

        let corrupt = dir.join("corrupt.webp");
        std::fs::write(&corrupt, b"corrupt webp bytes").unwrap();
        let err = extract_file_from_path(&corrupt).unwrap_err();
        assert!(err.contains("corrupted") || err.contains("not a valid"), "got: {err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn c05_paraphrase_synonym_and_trigram_scoring() {
        // Multilingual paraphrase: French query vs English chunk.
        let s = score_knowledge_text("acheter de la nourriture à Paris", "buy food in Paris at the market");
        assert!(s.synonym_score > 0.5, "synonym: {s:?}");
        assert!(s.combined > 0.25, "combined: {s:?}");
        let unrelated = score_knowledge_text("acheter de la nourriture à Paris", "quantum chromodynamics lecture notes");
        assert!(s.combined > unrelated.combined);
        // Typo resilience comes from trigrams.
        let typo = score_knowledge_text("retrival augmented", "retrieval augmented generation");
        assert!(typo.trigram_score > 0.2, "trigram: {typo:?}");
        assert!(typo.combined > 0.2);
        // Diacritic folding.
        assert_eq!(normalize_knowledge_text("Santé CRÈME"), "sante creme");
        assert_eq!(synonym_canonical("sommeil"), "sleep");
    }

    #[test]
    fn c05_index_offsets_citations_and_removal_isolation() {
        let mut idx = ProjectKnowledgeIndex::new();
        let source_a = "Intro sentence. Buying groceries in Paris is costly in August. Outro.";
        let chunks_a = vec!["Buying groceries in Paris is costly in August.".to_string()];
        idx.refresh_file_from_source("proj-a", "file-1", "paris.md", source_a, &chunks_a);
        idx.refresh_file("proj-b", "file-1", "paris.md", &["Quantum computing lecture notes".to_string()]);
        let hits = idx.search_project("proj-a", "acheter nourriture Paris", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].project_id, "proj-a");
        assert_eq!(&source_a[hits[0].citation.byte_start..hits[0].citation.byte_end], chunks_a[0].as_str());
        assert!(hits[0].citation.label.contains("paris.md") && hits[0].citation.label.contains("chunk 0"));
        assert!(hits[0].score > 0.0);
        // Cross-project: B never sees A's chunk and vice versa.
        assert!(idx.search_project("proj-b", "acheter nourriture Paris", 10).iter().all(|h| h.project_id == "proj-b"));
        assert!(idx.search_project("proj-b", "quantum computing", 10).iter().all(|h| h.content.contains("Quantum")));
        // Removal in A: gone forever, B unaffected (same file id).
        assert_eq!(idx.remove_file("proj-a", "file-1"), 1);
        assert!(idx.search_project("proj-a", "acheter nourriture Paris", 10).is_empty());
        assert!(!idx.search_project("proj-b", "quantum computing", 10).is_empty());
        // Refreshing B does not resurrect A's removed file.
        idx.refresh_file("proj-b", "file-1", "paris.md", &["Quantum computing lecture notes v2".to_string()]);
        assert!(idx.search_project("proj-a", "acheter nourriture Paris", 10).is_empty());
        assert!(idx.search_project("proj-b", "quantum computing lecture", 10).iter().all(|h| h.content.contains("v2")));
        // Stateless helper enforces the same project filter.
        let slice = vec![KnowledgeChunkInput::new("c1", "proj-a", "f", "x.md", 0, "buy food in paris"), KnowledgeChunkInput::new("c1", "proj-b", "f", "x.md", 0, "buy food in paris")];
        let only_b = search_knowledge_chunks(&slice, "proj-b", "buy food paris", 10);
        assert_eq!(only_b.len(), 1); assert_eq!(only_b[0].project_id, "proj-b");
    }
}
