//! Content-addressed ingestion of PDF, DOCX, XLSX, PPTX, and URL sources.
//!
//! Ingestion never mutates a source: bytes are hashed once, text is extracted
//! deterministically, and every indexed span carries a stable format anchor.
//! The store is partitioned by matter, so a hash in one matter never grants
//! visibility into another matter's pool.

use super::{
    classification_allows, normalize_classification, sha256_hex, EvidenceError, ImmutableSource,
    IndexedSpan, SourceAnchor,
};
use chrono::Utc;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read, Seek};
use zip::ZipArchive;

const MAX_ZIP_ENTRY_BYTES: u64 = 64 * 1024 * 1024;

/// Inputs required to fingerprint and index one immutable source.
#[derive(Debug, Clone)]
pub struct IngestRequest {
    pub matter_id: String,
    pub classification: String,
    pub filename: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
    /// Set for a mounted/fetched URL so anchors are URL + byte offset.
    pub url: Option<String>,
    /// When present, this text is indexed instead of parsing `bytes` as an
    /// Office/PDF container. Used by callers that already have extracted text.
    pub text_override: Option<String>,
    pub is_html: bool,
}

impl IngestRequest {
    pub fn new_bytes(
        matter_id: impl Into<String>,
        classification: impl Into<String>,
        filename: impl Into<String>,
        mime_type: impl Into<String>,
        bytes: Vec<u8>,
    ) -> Self {
        Self {
            matter_id: matter_id.into(),
            classification: classification.into(),
            filename: filename.into(),
            mime_type: mime_type.into(),
            bytes,
            url: None,
            text_override: None,
            is_html: false,
        }
    }

    pub fn text(
        matter_id: impl Into<String>,
        classification: impl Into<String>,
        filename: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        let text = text.into();
        Self {
            bytes: text.as_bytes().to_vec(),
            mime_type: "text/plain".into(),
            text_override: Some(text),
            ..Self::new_bytes(matter_id, classification, filename, "text/plain", Vec::new())
        }
    }

    pub fn url(
        matter_id: impl Into<String>,
        classification: impl Into<String>,
        url: impl Into<String>,
        body: impl Into<String>,
        is_html: bool,
    ) -> Self {
        let url = url.into();
        let body = body.into();
        Self {
            bytes: body.as_bytes().to_vec(),
            mime_type: if is_html {
                "text/html".into()
            } else {
                "text/plain".into()
            },
            url: Some(url.clone()),
            text_override: Some(body),
            is_html,
            ..Self::new_bytes(matter_id, classification, url, "text/plain", Vec::new())
        }
    }
}

impl From<&EvidenceStore> for EvidenceStore {
    fn from(store: &EvidenceStore) -> Self {
        store.clone()
    }
}

/// Matter-partitioned, immutable evidence pool.
#[derive(Debug, Clone, Default)]
pub struct EvidenceStore {
    sources_by_matter: HashMap<String, HashMap<String, ImmutableSource>>,
    /// Optional allowlist per matter. When absent, every ingested source in
    /// the matter is in the matter's permitted pool.
    permitted_by_matter: HashMap<String, HashSet<String>>,
}

impl EvidenceStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Hash, extract, and store one source.
    pub fn ingest(&mut self, request: IngestRequest) -> Result<ImmutableSource, EvidenceError> {
        let matter_id = request.matter_id.trim();
        if matter_id.is_empty() {
            return Err(EvidenceError::EmptyMatterId);
        }
        let source_hash = sha256_hex(&request.bytes);
        let (content_text, anchors) = extract_source(&request)?;
        let source = ImmutableSource {
            source_hash,
            matter_id: matter_id.to_string(),
            classification: normalize_classification(&request.classification),
            filename: if request.filename.trim().is_empty() {
                "source".to_string()
            } else {
                request.filename.clone()
            },
            mime_type: if request.mime_type.trim().is_empty() {
                infer_mime(&request).to_string()
            } else {
                request.mime_type.clone()
            },
            ingested_at_utc: Utc::now().to_rfc3339(),
            content_text,
            anchors,
        };
        self.insert(source.clone())?;
        Ok(source)
    }

    pub fn ingest_bytes(
        &mut self,
        matter_id: impl Into<String>,
        classification: impl Into<String>,
        filename: impl Into<String>,
        mime_type: impl Into<String>,
        bytes: Vec<u8>,
    ) -> Result<ImmutableSource, EvidenceError> {
        self.ingest(IngestRequest::new_bytes(
            matter_id,
            classification,
            filename,
            mime_type,
            bytes,
        ))
    }

    pub fn ingest_text(
        &mut self,
        matter_id: impl Into<String>,
        classification: impl Into<String>,
        filename: impl Into<String>,
        text: impl Into<String>,
    ) -> Result<ImmutableSource, EvidenceError> {
        self.ingest(IngestRequest::text(matter_id, classification, filename, text))
    }

    pub fn ingest_url_text(
        &mut self,
        matter_id: impl Into<String>,
        classification: impl Into<String>,
        url: impl Into<String>,
        body: impl Into<String>,
        is_html: bool,
    ) -> Result<ImmutableSource, EvidenceError> {
        self.ingest(IngestRequest::url(
            matter_id,
            classification,
            url,
            body,
            is_html,
        ))
    }

    /// Insert a prebuilt snapshot. Rejects duplicate hashes in the same matter;
    /// identical public bytes may exist in separate matters but remain isolated.
    pub fn insert(&mut self, source: ImmutableSource) -> Result<(), EvidenceError> {
        if source.matter_id.trim().is_empty() {
            return Err(EvidenceError::EmptyMatterId);
        }
        if source.source_hash.trim().is_empty() {
            return Err(EvidenceError::EmptySourceHash);
        }
        let matter = self
            .sources_by_matter
            .entry(source.matter_id.clone())
            .or_default();
        if matter.contains_key(&source.source_hash) {
            return Err(EvidenceError::DuplicateSource(
                source.source_hash.clone(),
                source.matter_id.clone(),
            ));
        }
        matter.insert(source.source_hash.clone(), source);
        Ok(())
    }

    pub fn insert_source(&mut self, source: ImmutableSource) -> Result<(), EvidenceError> {
        self.insert(source)
    }

    pub fn add_source(&mut self, source: ImmutableSource) -> Result<(), EvidenceError> {
        self.insert(source)
    }

    /// Matter-scoped lookup. This is the only path a claim verifier uses.
    pub fn get(&self, matter_id: &str, source_hash: &str) -> Option<&ImmutableSource> {
        self.sources_by_matter
            .get(matter_id)?
            .get(source_hash)
    }

    pub fn source(&self, matter_id: &str, source_hash: &str) -> Option<&ImmutableSource> {
        self.get(matter_id, source_hash)
    }

    pub fn get_source(&self, matter_id: &str, source_hash: &str) -> Option<&ImmutableSource> {
        self.get(matter_id, source_hash)
    }

    /// Hash lookup that deliberately crosses matter boundaries; used only by
    /// leak detection, never by claim verification.
    pub fn get_any(&self, source_hash: &str) -> Option<&ImmutableSource> {
        self.sources_by_matter
            .values()
            .find_map(|sources| sources.get(source_hash))
    }

    pub fn contains(&self, matter_id: &str, source_hash: &str) -> bool {
        self.get(matter_id, source_hash).is_some()
    }

    pub fn contains_anywhere(&self, source_hash: &str) -> bool {
        self.get_any(source_hash).is_some()
    }

    /// Whether `source_hash` is in `matter_id`'s permitted evidence pool.
    pub fn is_permitted(&self, matter_id: &str, source_hash: &str) -> bool {
        if self.get(matter_id, source_hash).is_none() {
            return false;
        }
        self.permitted_by_matter
            .get(matter_id)
            .map(|allowed| allowed.contains(source_hash))
            .unwrap_or(true)
    }

    /// Explicitly narrow a matter's pool. Hashes not ingested into the matter
    /// remain unavailable even when permit_source is called.
    pub fn restrict_pool(
        &mut self,
        matter_id: impl Into<String>,
        hashes: impl IntoIterator<Item = impl Into<String>>,
    ) {
        let allowed: HashSet<String> = hashes.into_iter().map(Into::into).collect();
        self.permitted_by_matter.insert(matter_id.into(), allowed);
    }

    pub fn permit_source(&mut self, matter_id: impl Into<String>, source_hash: impl Into<String>) {
        self.permitted_by_matter
            .entry(matter_id.into())
            .or_default()
            .insert(source_hash.into());
    }

    pub fn clear_pool_restriction(&mut self, matter_id: &str) {
        self.permitted_by_matter.remove(matter_id);
    }

    /// Deterministically ordered snapshot list for one matter.
    pub fn sources_for_matter(&self, matter_id: &str) -> Vec<&ImmutableSource> {
        let mut sources: Vec<&ImmutableSource> = self
            .sources_by_matter
            .get(matter_id)
            .map(|sources| sources.values().collect())
            .unwrap_or_default();
        sources.sort_by(|left, right| left.source_hash.cmp(&right.source_hash));
        sources
    }

    /// All matters, for leak scanning only.
    pub fn all_sources(&self) -> Vec<&ImmutableSource> {
        let mut sources: Vec<&ImmutableSource> = self
            .sources_by_matter
            .values()
            .flat_map(|sources| sources.values())
            .collect();
        sources.sort_by(|left, right| {
            left.matter_id
                .cmp(&right.matter_id)
                .then_with(|| left.source_hash.cmp(&right.source_hash))
        });
        sources
    }

    pub fn len_for_matter(&self, matter_id: &str) -> usize {
        self.sources_by_matter
            .get(matter_id)
            .map(HashMap::len)
            .unwrap_or(0)
    }

    pub fn len(&self) -> usize {
        self.sources_by_matter
            .values()
            .map(HashMap::len)
            .sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// True when a source's classification is at or below the authorized
    /// ceiling and the caller's matter matches the source.
    pub fn source_is_authorized(
        &self,
        matter_id: &str,
        source_hash: &str,
        authorized_classification: &str,
    ) -> bool {
        self.get(matter_id, source_hash)
            .map(|source| {
                classification_allows(&source.classification, authorized_classification)
            })
            .unwrap_or(false)
    }
}

fn extract_source(request: &IngestRequest) -> Result<(String, Vec<IndexedSpan>), EvidenceError> {
    if let Some(text) = &request.text_override {
        if let Some(url) = &request.url {
            let text = if request.is_html {
                strip_html(text)
            } else {
                normalize_newlines(text)
            };
            return Ok(index_plain_text(
                &text,
                |_block, start, _end, _| SourceAnchor::Url {
                    url: url.clone(),
                    offset: start,
                },
            ));
        }
        let text = normalize_newlines(text);
        return Ok(index_plain_text(&text, |_, start, _end, _| SourceAnchor::Url {
            url: request.filename.clone(),
            offset: start,
        }));
    }

    let filename = request.filename.to_ascii_lowercase();
    let mime = request.mime_type.to_ascii_lowercase();
    if mime.contains("pdf") || filename.ends_with(".pdf") {
        extract_pdf(&request.bytes)
    } else if mime.contains("wordprocessingml") || filename.ends_with(".docx") {
        extract_docx(&request.bytes)
    } else if mime.contains("spreadsheetml") || filename.ends_with(".xlsx") {
        extract_xlsx(&request.bytes)
    } else if mime.contains("presentationml") || filename.ends_with(".pptx") {
        extract_pptx(&request.bytes)
    } else {
        let text = normalize_newlines(&String::from_utf8_lossy(&request.bytes));
        Ok(index_plain_text(&text, |_, start, _end, _| SourceAnchor::Url {
            url: request.filename.clone(),
            offset: start,
        }))
    }
}

fn infer_mime(request: &IngestRequest) -> &'static str {
    let filename = request.filename.to_ascii_lowercase();
    if filename.ends_with(".pdf") {
        "application/pdf"
    } else if filename.ends_with(".docx") {
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    } else if filename.ends_with(".xlsx") {
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    } else if filename.ends_with(".pptx") {
        "application/vnd.openxmlformats-officedocument.presentationml.presentation"
    } else {
        "text/plain"
    }
}

fn normalize_newlines(value: &str) -> String {
    value.replace("\r\n", "\n").replace('\r', "\n")
}

/// Split text into anchored paragraph blocks while preserving byte offsets
/// into the original (newline-normalized) text.
fn paragraph_blocks(text: &str) -> Vec<(usize, String)> {
    let mut blocks = Vec::new();
    let mut current = String::new();
    let mut current_start = 0_usize;
    let mut offset = 0_usize;
    let flush = |blocks: &mut Vec<(usize, String)>, current: &mut String, start: usize| {
        if !current.trim().is_empty() {
            blocks.push((start, std::mem::take(current)));
        } else {
            current.clear();
        }
    };
    for line in text.split_inclusive('\n') {
        let line_start = offset;
        offset += line.len();
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(&mut blocks, &mut current, current_start);
            continue;
        }
        let leading = line.len() - line.trim_start().len();
        if current.is_empty() {
            current_start = line_start + leading;
        } else {
            current.push('\n');
        }
        current.push_str(trimmed);
    }
    flush(&mut blocks, &mut current, current_start);
    blocks
}

fn index_plain_text(
    text: &str,
    anchor: impl Fn(&str, usize, usize, usize) -> SourceAnchor,
) -> (String, Vec<IndexedSpan>) {
    let mut content = String::new();
    let mut spans = Vec::new();
    for (paragraph_index, (start, block)) in paragraph_blocks(text).into_iter().enumerate() {
        let end = start + block.len();
        let span_anchor = anchor(&block, start, end, paragraph_index);
        push_span(&mut content, &mut spans, span_anchor, block);
    }
    (content, spans)
}

fn push_span(
    content: &mut String,
    spans: &mut Vec<IndexedSpan>,
    anchor: SourceAnchor,
    text: String,
) {
    if !content.is_empty() {
        content.push('\n');
    }
    let start_byte = content.len();
    let (numeric_value, inferred_unit) = infer_numeric(&text);
    let unit = inferred_unit.or_else(|| match &anchor {
        SourceAnchor::Xlsx { .. } => Some(String::new()),
        _ => None,
    });
    content.push_str(&text);
    spans.push(IndexedSpan {
        anchor,
        text,
        start_byte,
        end_byte: content.len(),
        numeric_value,
        unit,
    });
}

fn read_zip_text<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
) -> Result<Option<String>, EvidenceError> {
    let Ok(mut file) = archive.by_name(name) else {
        return Ok(None);
    };
    if file.size() > MAX_ZIP_ENTRY_BYTES {
        return Err(EvidenceError::Invalid(format!(
            "ZIP entry {name} exceeds the {MAX_ZIP_ENTRY_BYTES} byte ingestion cap"
        )));
    }
    let mut bytes = Vec::with_capacity(file.size() as usize);
    file.read_to_end(&mut bytes)?;
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

fn xml_unescape(value: &str) -> String {
    let replaced = value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&");
    let entity = Regex::new(r"&#(x[0-9a-fA-F]+|[0-9]+);").expect("valid entity regex");
    entity
        .replace_all(&replaced, |captures: &regex::Captures| {
            let raw = &captures[1];
            let code = if let Some(hex) = raw.strip_prefix('x') {
                u32::from_str_radix(hex, 16).ok()
            } else {
                raw.parse::<u32>().ok()
            };
            code.and_then(char::from_u32)
                .map(|character| character.to_string())
                .unwrap_or_default()
        })
        .into_owned()
}

fn strip_xml_tags(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut in_tag = false;
    for character in value.chars() {
        match character {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(character),
            _ => {}
        }
    }
    xml_unescape(&out)
}

fn xml_text_nodes(fragment: &str, tag: &str) -> Vec<String> {
    let pattern = format!(r"(?s)<{tag}(?:\s[^>]*)?>(.*?)</{tag}>");
    let regex = Regex::new(&pattern).expect("valid XML tag regex");
    regex
        .captures_iter(fragment)
        .map(|captures| strip_xml_tags(&captures[1]))
        .collect()
}

fn attribute_value(attributes: &str, name: &str) -> Option<String> {
    let pattern = format!(r#"{name}\s*=\s*"([^"]*)"|{name}\s*=\s*'([^']*)'"#);
    let regex = Regex::new(&pattern).expect("valid attribute regex");
    let captures = regex.captures(attributes)?;
    Some(
        captures
            .get(1)
            .or_else(|| captures.get(2))
            .map(|value| value.as_str().to_string())
            .unwrap_or_default(),
    )
}

fn extract_docx(bytes: &[u8]) -> Result<(String, Vec<IndexedSpan>), EvidenceError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let Some(xml) = read_zip_text(&mut archive, "word/document.xml")? else {
        return Err(EvidenceError::Invalid("DOCX has no word/document.xml".into()));
    };
    let paragraph_regex =
        Regex::new(r"(?s)<w:p(?:\s[^>]*)?>(.*?)</w:p>").expect("valid paragraph regex");
    let style_regex = Regex::new(r#"<w:pStyle\s+w:val="([^"]+)"#).expect("valid style regex");
    let mut content = String::new();
    let mut spans = Vec::new();
    let mut section: Option<String> = None;
    for (paragraph_index, captures) in paragraph_regex.captures_iter(&xml).enumerate() {
        let paragraph = &captures[1];
        let mut text = xml_text_nodes(paragraph, "w:t").join("");
        text = text
            .replace("<w:tab/>", " ")
            .replace("<w:br/>", "\n")
            .replace("<w:cr/>", "\n");
        text = strip_xml_tags(&text);
        if let Some(style) = style_regex.captures(paragraph).map(|captures| captures[1].to_string()) {
            if style.to_ascii_lowercase().contains("heading") && !text.trim().is_empty() {
                section = Some(text.trim().to_string());
            }
        }
        if text.trim().is_empty() {
            continue;
        }
        push_span(
            &mut content,
            &mut spans,
            SourceAnchor::Docx {
                paragraph_idx: paragraph_index as u32,
                section: section.clone(),
            },
            text.trim().to_string(),
        );
    }
    Ok((content, spans))
}

fn extract_xlsx(bytes: &[u8]) -> Result<(String, Vec<IndexedSpan>), EvidenceError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let workbook_xml = read_zip_text(&mut archive, "xl/workbook.xml")?.unwrap_or_default();
    let rels_xml = read_zip_text(&mut archive, "xl/_rels/workbook.xml.rels")?.unwrap_or_default();
    let shared_strings = read_shared_strings(&mut archive)?;
    let style_units = read_style_units(&mut archive)?;

    let sheet_regex = Regex::new(r#"(?s)<sheet\b([^>]*?)/?>"#).expect("valid sheet regex");
    let rel_regex = Regex::new(r#"(?s)<Relationship\b([^>]*?)/?>"#).expect("valid rel regex");
    let mut relationships = HashMap::new();
    for captures in rel_regex.captures_iter(&rels_xml) {
        if let (Some(id), Some(target)) = (
            attribute_value(&captures[1], "Id"),
            attribute_value(&captures[1], "Target"),
        ) {
            relationships.insert(id, normalize_zip_target(&target));
        }
    }

    let mut sheets: Vec<(String, String)> = Vec::new();
    for captures in sheet_regex.captures_iter(&workbook_xml) {
        let name = attribute_value(&captures[1], "name").unwrap_or_else(|| {
            format!("Sheet{}", sheets.len() + 1)
        });
        let path = attribute_value(&captures[1], "r:id")
            .and_then(|id| relationships.get(&id).cloned())
            .unwrap_or_else(|| format!("xl/worksheets/sheet{}.xml", sheets.len() + 1));
        sheets.push((name, path));
    }
    if sheets.is_empty() {
        sheets.push(("Sheet1".into(), "xl/worksheets/sheet1.xml".into()));
    }

    let cell_regex = Regex::new(r"(?s)<c\b([^>]*)>(.*?)</c>").expect("valid cell regex");
    let value_regex = Regex::new(r"(?s)<v>(.*?)</v>").expect("valid value regex");
    let mut content = String::new();
    let mut spans = Vec::new();
    for (sheet_index, (sheet_name, sheet_path)) in sheets.iter().enumerate() {
        let Some(sheet_xml) = read_zip_text(&mut archive, sheet_path)? else {
            continue;
        };
        for captures in cell_regex.captures_iter(&sheet_xml) {
            let attributes = &captures[1];
            let inner = &captures[2];
            let Some(cell_reference) = attribute_value(attributes, "r") else {
                continue;
            };
            let cell_type = attribute_value(attributes, "t").unwrap_or_default();
            let raw_value = value_regex
                .captures_iter(inner)
                .last()
                .map(|value| strip_xml_tags(&value[1]))
                .unwrap_or_default();
            let text = if cell_type == "s" {
                raw_value
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| shared_strings.get(index).cloned())
                    .unwrap_or_default()
            } else if cell_type == "inlineStr" {
                xml_text_nodes(inner, "t").join("")
            } else {
                raw_value.clone()
            };
            if text.trim().is_empty() {
                continue;
            }
            let numeric_value = if cell_type == "s" || cell_type == "inlineStr" || cell_type == "str" {
                None
            } else {
                parse_number(&raw_value)
            };
            let style_index = attribute_value(attributes, "s")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(usize::MAX);
            let unit = style_units
                .get(&style_index)
                .cloned()
                .or_else(|| infer_numeric(&text).1);
            let mut span = IndexedSpan::new(
                SourceAnchor::Xlsx {
                    sheet: if sheet_name.is_empty() {
                        format!("Sheet{}", sheet_index + 1)
                    } else {
                        sheet_name.clone()
                    },
                    cell_range: cell_reference,
                },
                text,
                0,
                0,
            );
            span.numeric_value = numeric_value;
            span.unit = unit;
            push_span_with_offsets(&mut content, &mut spans, span);
        }
    }
    Ok((content, spans))
}

fn push_span_with_offsets(
    content: &mut String,
    spans: &mut Vec<IndexedSpan>,
    mut span: IndexedSpan,
) {
    if !content.is_empty() {
        content.push('\n');
    }
    span.start_byte = content.len();
    content.push_str(&span.text);
    span.end_byte = content.len();
    spans.push(span);
}

fn normalize_zip_target(target: &str) -> String {
    let target = target.trim();
    if let Some(rest) = target.strip_prefix('/') {
        rest.to_string()
    } else if target.starts_with("xl/") {
        target.to_string()
    } else {
        format!("xl/{}", target.trim_start_matches("../"))
    }
}

fn read_shared_strings(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
) -> Result<Vec<String>, EvidenceError> {
    let Some(xml) = read_zip_text(archive, "xl/sharedStrings.xml")? else {
        return Ok(Vec::new());
    };
    let item_regex = Regex::new(r"(?s)<si>(.*?)</si>").expect("valid shared string regex");
    Ok(item_regex
        .captures_iter(&xml)
        .map(|captures| {
            xml_text_nodes(&captures[1], "t")
                .join("")
                .trim()
                .to_string()
        })
        .collect())
}

fn read_style_units(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
) -> Result<HashMap<usize, String>, EvidenceError> {
    let Some(xml) = read_zip_text(archive, "xl/styles.xml")? else {
        return Ok(HashMap::new());
    };
    let mut custom = HashMap::new();
    let num_fmt_regex = Regex::new(r#"(?s)<numFmt\b([^>]*?)/?>"#).expect("valid numFmt regex");
    for captures in num_fmt_regex.captures_iter(&xml) {
        if let (Some(id), Some(code)) = (
            attribute_value(&captures[1], "numFmtId"),
            attribute_value(&captures[1], "formatCode"),
        ) {
            if let (Ok(id), Some(unit)) = (id.parse::<usize>(), number_format_unit(&code)) {
                custom.insert(id, unit);
            }
        }
    }
    let mut units = HashMap::new();
    let xf_regex = Regex::new(r#"(?s)<xf\b([^>]*?)(?:/>|>)"#).expect("valid xf regex");
    for (index, captures) in xf_regex.captures_iter(&xml).enumerate() {
        let Some(id) = attribute_value(&captures[1], "numFmtId")
            .and_then(|value| value.parse::<usize>().ok())
        else {
            continue;
        };
        if let Some(unit) = custom
            .get(&id)
            .cloned()
            .or_else(|| builtin_number_format_unit(id))
        {
            units.insert(index, unit);
        }
    }
    Ok(units)
}

fn number_format_unit(code: &str) -> Option<String> {
    let compact = code.to_ascii_lowercase();
    if compact.contains('%') {
        Some("%".into())
    } else if compact.contains('$') || compact.contains("usd") {
        Some("usd".into())
    } else if compact.contains('€') || compact.contains("eur") {
        Some("eur".into())
    } else if compact.contains('£') || compact.contains("gbp") {
        Some("gbp".into())
    } else if compact.contains("yyyy") || compact.contains("mm/dd") {
        Some("date".into())
    } else {
        None
    }
}

fn builtin_number_format_unit(id: usize) -> Option<String> {
    match id {
        9 | 10 => Some("%".into()),
        44 | 45 | 164..=166 => Some("usd".into()),
        _ => None,
    }
}

fn extract_pptx(bytes: &[u8]) -> Result<(String, Vec<IndexedSpan>), EvidenceError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let mut slide_paths: Vec<String> = archive
        .file_names()
        .filter_map(|name| name.ok())
        .filter(|name| {
            name.starts_with("ppt/slides/slide")
                && name.ends_with(".xml")
                && !name.contains("_rels")
        })
        .map(|name| name.into_owned())
        .collect();
    slide_paths.sort_by_key(|path| {
        path.trim_start_matches("ppt/slides/slide")
            .trim_end_matches(".xml")
            .parse::<u32>()
            .unwrap_or(u32::MAX)
    });
    let shape_regex = Regex::new(r"(?s)<p:sp(?:\s[^>]*)?>(.*?)</p:sp>").expect("valid shape regex");
    let shape_id_regex = Regex::new(r#"<p:cNvPr\b[^>]*\bid="([^"]+)""#).expect("valid shape id regex");
    let mut content = String::new();
    let mut spans = Vec::new();
    for (slide_index, path) in slide_paths.iter().enumerate() {
        let Some(xml) = read_zip_text(&mut archive, path)? else {
            continue;
        };
        for captures in shape_regex.captures_iter(&xml) {
            let shape_id = shape_id_regex
                .captures(&captures[1])
                .map(|captures| captures[1].to_string())
                .unwrap_or_else(|| "unknown".into());
            let text = xml_text_nodes(&captures[1], "a:t").join(" ").trim().to_string();
            if text.is_empty() {
                continue;
            }
            push_span(
                &mut content,
                &mut spans,
                SourceAnchor::Pptx {
                    slide_idx: slide_index as u32,
                    shape_id,
                },
                text,
            );
        }
    }
    Ok((content, spans))
}

fn extract_pdf(bytes: &[u8]) -> Result<(String, Vec<IndexedSpan>), EvidenceError> {
    let raw = String::from_utf8_lossy(bytes);
    let page_regex = Regex::new(r"/Type\s*/Page\b").expect("valid PDF page regex");
    let page_starts: Vec<usize> = page_regex.find_iter(&raw).map(|mat| mat.start()).collect();
    let mut content = String::new();
    let mut spans = Vec::new();
    if page_starts.is_empty() {
        let strings = extract_pdf_literal_strings(bytes.as_ref());
        let text = if strings.is_empty() {
            normalize_newlines(&raw)
        } else {
            strings.join("\n")
        };
        return Ok(index_plain_text(&text, |_block, _start, _end, paragraph_idx| {
            SourceAnchor::Pdf {
                page: 1,
                paragraph_idx: paragraph_idx as u32,
                bbox: None,
            }
        }));
    }
    for (page_index, start) in page_starts.iter().enumerate() {
        let end = page_starts.get(page_index + 1).copied().unwrap_or(raw.len());
        let page_bytes = &bytes[*start..end];
        let strings = extract_pdf_literal_strings(page_bytes);
        let text = strings.join("\n");
        for (paragraph_index, (_, block)) in paragraph_blocks(&text).into_iter().enumerate() {
            push_span(
                &mut content,
                &mut spans,
                SourceAnchor::Pdf {
                    page: page_index as u32 + 1,
                    paragraph_idx: paragraph_index as u32,
                    bbox: None,
                },
                block,
            );
        }
    }
    Ok((content, spans))
}

fn extract_pdf_literal_strings(bytes: &[u8]) -> Vec<String> {
    let mut strings = Vec::new();
    let mut index = 0_usize;
    while index < bytes.len() {
        if bytes[index] != b'(' {
            index += 1;
            continue;
        }
        index += 1;
        let mut depth = 1_usize;
        let mut decoded = Vec::new();
        while index < bytes.len() && depth > 0 {
            match bytes[index] {
                b'\\' if index + 1 < bytes.len() => {
                    index += 1;
                    match bytes[index] {
                        b'n' => decoded.push(b'\n'),
                        b'r' => decoded.push(b'\r'),
                        b't' => decoded.push(b'\t'),
                        b'b' => decoded.push(8),
                        b'f' => decoded.push(12),
                        byte @ (b'(' | b')' | b'\\') => decoded.push(byte),
                        byte @ b'0'..=b'7' => {
                            let mut value = (byte - b'0') as u16;
                            let mut consumed = 1;
                            while consumed < 3
                                && index + 1 < bytes.len()
                                && (b'0'..=b'7').contains(&bytes[index + 1])
                            {
                                index += 1;
                                value = value * 8 + (bytes[index] - b'0') as u16;
                                consumed += 1;
                            }
                            decoded.push((value & 0xff) as u8);
                        }
                        byte => decoded.push(byte),
                    }
                    index += 1;
                }
                b'(' => {
                    depth += 1;
                    decoded.push(b'(');
                    index += 1;
                }
                b')' => {
                    depth -= 1;
                    if depth > 0 {
                        decoded.push(b')');
                    }
                    index += 1;
                }
                byte => {
                    decoded.push(byte);
                    index += 1;
                }
            }
        }
        let text: String = decoded.iter().map(|byte| *byte as char).collect();
        let trimmed = text.trim();
        if trimmed.chars().count() >= 2 && trimmed.chars().any(char::is_alphanumeric) {
            strings.push(trimmed.to_string());
        }
    }
    strings
}

fn strip_html(value: &str) -> String {
    let value = value.replace("\r\n", "\n").replace('\r', "\n");
    // The regex crate has no backreferences, so strip the two container
    // types with separate expressions.
    let value = Regex::new(r"(?is)<script\b[^>]*>.*?</script>").expect("valid script regex")
        .replace_all(&value, " ")
        .into_owned();
    let value = Regex::new(r"(?is)<style\b[^>]*>.*?</style>").expect("valid style regex")
        .replace_all(&value, " ")
        .into_owned();
    let mut out = String::with_capacity(value.len());
    let mut in_tag = false;
    for character in value.chars() {
        match character {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(character),
            _ => {}
        }
    }
    decode_html_entities(&out)
}

fn decode_html_entities(value: &str) -> String {
    // Decode in one pass so an entity in decoded text (for example `&amp;lt;`)
    // is not decoded a second time.
    let entity = Regex::new(r"&(#(?:[xX][0-9a-fA-F]+|[0-9]+)|[A-Za-z][A-Za-z0-9]*);")
        .expect("valid HTML entity regex");
    entity
        .replace_all(value, |captures: &regex::Captures| {
            let raw = &captures[1];
            let decoded = if let Some(hex) = raw
                .strip_prefix("#x")
                .or_else(|| raw.strip_prefix("#X"))
            {
                u32::from_str_radix(hex, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .map(|character| character.to_string())
            } else if let Some(decimal) = raw.strip_prefix('#') {
                decimal
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|character| character.to_string())
            } else {
                named_html_entity(raw).map(str::to_string)
            };
            decoded.unwrap_or_else(|| captures[0].to_string())
        })
        .into_owned()
}

fn named_html_entity(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "amp" => Some("&"),
        "lt" => Some("<"),
        "gt" => Some(">"),
        "quot" => Some("\""),
        "apos" => Some("'"),
        "nbsp" => Some(" "),
        "pound" => Some("£"),
        "euro" => Some("€"),
        "cent" => Some("¢"),
        "yen" => Some("¥"),
        "copy" => Some("©"),
        "reg" => Some("®"),
        "trade" => Some("™"),
        "mdash" => Some("—"),
        "ndash" => Some("–"),
        "hellip" => Some("…"),
        "lsquo" => Some("‘"),
        "rsquo" => Some("’"),
        "ldquo" => Some("“"),
        "rdquo" => Some("”"),
        "bull" => Some("•"),
        "sect" => Some("§"),
        "para" => Some("¶"),
        "deg" => Some("°"),
        "plusmn" => Some("±"),
        "times" => Some("×"),
        "divide" => Some("÷"),
        "frac12" => Some("½"),
        "frac14" => Some("¼"),
        "frac34" => Some("¾"),
        _ => None,
    }
}

fn parse_number(value: &str) -> Option<f64> {
    let trimmed = value.trim().replace(',', "");
    trimmed.parse::<f64>().ok()
}

/// Best-effort numeric hint for prose and table text. Parentheses and a
/// leading minus are both treated as negative signs.
pub(crate) fn infer_numeric(text: &str) -> (Option<f64>, Option<String>) {
    let bytes = text.as_bytes();
    let mut index = 0_usize;
    while index < bytes.len() {
        let mut negative = false;
        let mut cursor = index;
        if bytes[cursor] == b'(' {
            cursor += 1;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if cursor < bytes.len() && bytes[cursor] == b'-' {
                negative = true;
                cursor += 1;
            }
        } else if bytes[cursor] == b'-' {
            negative = true;
            cursor += 1;
        }
        if cursor >= bytes.len() || !bytes[cursor].is_ascii_digit() {
            index += 1;
            continue;
        }
        let number_start = cursor;
        while cursor < bytes.len()
            && (bytes[cursor].is_ascii_digit() || bytes[cursor] == b',' || bytes[cursor] == b'.')
        {
            cursor += 1;
        }
        let raw = &text[number_start..cursor];
        if let Ok(mut value) = raw.replace(',', "").parse::<f64>() {
            let remainder = text[cursor..].trim_start();
            let after_number = remainder.strip_prefix(')').unwrap_or(remainder).trim_start();
            if remainder.starts_with(')') && !negative {
                negative = true;
            }
            if negative {
                value = -value;
            }
            let unit = numeric_unit_hint(after_number);
            return (Some(value), unit);
        }
        index += 1;
    }
    (None, None)
}

fn numeric_unit_hint(remainder: &str) -> Option<String> {
    let lower = remainder.trim_start().to_ascii_lowercase();
    if lower.starts_with('%') || lower.starts_with("percent") || lower.starts_with("pct") {
        Some("%".into())
    } else if lower.starts_with('$') || lower.starts_with("usd") || lower.starts_with("dollar") {
        Some("usd".into())
    } else if lower.starts_with('€') || lower.starts_with("eur") || lower.starts_with("euro") {
        Some("eur".into())
    } else if lower.starts_with('£') || lower.starts_with("gbp") || lower.starts_with("pound") {
        Some("gbp".into())
    } else if lower.starts_with("million") || lower.starts_with("mn") {
        Some("million".into())
    } else if lower.starts_with("billion") || lower.starts_with("bn") {
        Some("billion".into())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::{ClaimBinding, ClaimStatus, ClaimVerifier};

    #[test]
    fn ingest_text_is_content_addressed_and_anchored() {
        let mut store = EvidenceStore::new();
        let source = store
            .ingest_text("matter-a", "internal", "brief.txt", "Alpha line.\n\nBeta line.")
            .unwrap();
        assert_eq!(
            source.source_hash,
            sha256_hex(b"Alpha line.\n\nBeta line."),
            "the digest covers the original immutable bytes"
        );
        assert_eq!(source.classification, "internal");
        assert_eq!(source.anchors.len(), 2);
        assert_eq!(source.anchors[0].text, "Alpha line.");
        assert!(matches!(
            source.anchors[1].anchor,
            SourceAnchor::Url { offset, .. } if offset == 13
        ));
        assert!(store.get("matter-a", &source.source_hash).is_some());
        assert!(store.get("matter-b", &source.source_hash).is_none());
    }

    #[test]
    fn duplicate_hash_in_same_matter_is_rejected_but_other_matter_is_isolated() {
        let mut store = EvidenceStore::new();
        let first = store.ingest_text("alpha", "public", "a.txt", "same bytes").unwrap();
        assert!(matches!(
            store.ingest_text("alpha", "public", "b.txt", "same bytes"),
            Err(EvidenceError::DuplicateSource(..))
        ));
        let second = store.ingest_text("beta", "public", "b.txt", "same bytes").unwrap();
        assert_eq!(first.source_hash, second.source_hash);
        assert_eq!(store.len_for_matter("alpha"), 1);
        assert_eq!(store.len_for_matter("beta"), 1);
        assert!(store.get("alpha", &first.source_hash).is_some());
        assert!(store.get("beta", &first.source_hash).is_some());
    }

    #[test]
    fn permitted_pool_can_narrow_access() {
        let mut store = EvidenceStore::new();
        let allowed = store.ingest_text("m", "public", "a.txt", "allowed").unwrap();
        let denied = store.ingest_text("m", "public", "b.txt", "denied").unwrap();
        store.restrict_pool("m", [allowed.source_hash.clone()]);
        assert!(store.is_permitted("m", &allowed.source_hash));
        assert!(!store.is_permitted("m", &denied.source_hash));
        let verifier = ClaimVerifier::new("m", "internal", store);
        let claim = ClaimBinding::new(
            "c1",
            "denied",
            denied.source_hash,
            SourceAnchor::Url {
                url: "b.txt".into(),
                offset: 0,
            },
        );
        assert_eq!(verifier.verify(&claim).status, ClaimStatus::MissingSource);
    }

    #[test]
    fn url_html_is_extracted_with_stable_offsets() {
        let mut store = EvidenceStore::new();
        let source = store
            .ingest_url_text(
                "m",
                "public",
                "https://example.com/report",
                "<html><script>bad()</script><body><p>Revenue was &pound;42 million.</p></body></html>",
                true,
            )
            .unwrap();
        assert!(source.content_text.contains("Revenue was £42 million."));
        assert!(!source.content_text.contains("bad()"));
        let anchor = match &source.anchors[0].anchor {
            SourceAnchor::Url { url, offset } => SourceAnchor::Url {
                url: url.clone(),
                offset: *offset,
            },
            other => panic!("unexpected anchor: {other:?}"),
        };
        assert_eq!(source.spans_at(&anchor).len(), 1);
    }

    #[test]
    fn docx_zip_paragraphs_and_sections_are_indexed() {
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        archive
            .start_file("word/document.xml", options)
            .unwrap();
        use std::io::Write;
        archive
            .write_all(
                br#"<?xml version="1.0"?><w:document><w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Introduction</w:t></w:r></w:p>
                <w:p><w:r><w:t>The contract term is 24 months.</w:t></w:r></w:p>
                </w:body></w:document>"#,
            )
            .unwrap();
        let bytes = archive.finish().unwrap().into_inner();
        let mut store = EvidenceStore::new();
        let source = store
            .ingest_bytes("m", "confidential", "contract.docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document", bytes)
            .unwrap();
        assert_eq!(source.anchors.len(), 2);
        assert_eq!(
            source.anchors[1].anchor,
            SourceAnchor::Docx {
                paragraph_idx: 1,
                section: Some("Introduction".into()),
            }
        );
        assert_eq!(
            source.anchors[1].numeric_value,
            Some(24.0),
            "numeric hints are indexed for prose tie-outs"
        );
    }

    #[test]
    fn xlsx_zip_cells_keep_numeric_values_and_units() {
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        use std::io::Write;
        archive.start_file("xl/workbook.xml", options).unwrap();
        archive
            .write_all(br#"<workbook><sheets><sheet name="Budget" sheetId="1" r:id="rId1"/></sheets></workbook>"#)
            .unwrap();
        archive.start_file("xl/_rels/workbook.xml.rels", options).unwrap();
        archive
            .write_all(br#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#)
            .unwrap();
        archive.start_file("xl/sharedStrings.xml", options).unwrap();
        archive
            .write_all(br#"<sst><si><t>Revenue</t></si></sst>"#)
            .unwrap();
        archive.start_file("xl/styles.xml", options).unwrap();
        archive
            .write_all(br#"<styleSheet><cellXfs><xf numFmtId="44"/></cellXfs></styleSheet>"#)
            .unwrap();
        archive.start_file("xl/worksheets/sheet1.xml", options).unwrap();
        archive
            .write_all(br#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" s="0"><v>1250.5</v></c></row></sheetData></worksheet>"#)
            .unwrap();
        let bytes = archive.finish().unwrap().into_inner();
        let mut store = EvidenceStore::new();
        let source = store
            .ingest_bytes("m", "confidential", "budget.xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", bytes)
            .unwrap();
        assert_eq!(source.anchors.len(), 2);
        assert_eq!(
            source.anchors[1].anchor,
            SourceAnchor::Xlsx {
                sheet: "Budget".into(),
                cell_range: "B1".into(),
            }
        );
        assert_eq!(source.anchors[1].numeric_value, Some(1250.5));
        assert_eq!(source.anchors[1].unit.as_deref(), Some("usd"));
    }

    #[test]
    fn pptx_zip_shapes_are_indexed_by_slide_and_shape_id() {
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        use std::io::Write;
        archive.start_file("ppt/slides/slide1.xml", options).unwrap();
        archive
            .write_all(br#"<p:sld><p:sp><p:nvSpPr><p:cNvPr id="7" name="Title"/><p:cNvSpPr/></p:nvSpPr><p:txBody><a:p><a:r><a:t>Q3 revenue</a:t></a:r></a:p></p:txBody></p:sp></p:sld>"#)
            .unwrap();
        let bytes = archive.finish().unwrap().into_inner();
        let mut store = EvidenceStore::new();
        let source = store
            .ingest_bytes("m", "internal", "deck.pptx", "application/vnd.openxmlformats-officedocument.presentationml.presentation", bytes)
            .unwrap();
        assert_eq!(
            source.anchors[0].anchor,
            SourceAnchor::Pptx {
                slide_idx: 0,
                shape_id: "7".into(),
            }
        );
        assert_eq!(source.content_text, "Q3 revenue");
    }

    #[test]
    fn numeric_hints_handle_parentheses_and_currency() {
        assert_eq!(
            infer_numeric("Adjusted EBITDA was ($1,250.75) USD."),
            (Some(-1250.75), Some("usd".into()))
        );
        assert_eq!(
            infer_numeric("Margin improved 12.5% year over year."),
            (Some(12.5), Some("%".into()))
        );
    }
}
