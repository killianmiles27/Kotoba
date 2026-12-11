//! Byte-preserving DOCX editing with native OOXML Track Changes.
//!
//! An imported document is snapshotted as an immutable SHA-256 blob. Edits are
//! applied to a staged copy: every touched text node is rewritten into
//! `<w:ins>` / `<w:del>` runs, comments are added as a real `word/comments.xml`
//! part, and every unrelated ZIP part is copied verbatim (including existing
//! tracked changes and author metadata).
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read, Write};

const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const REL_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const COMMENTS_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments";

/// A content-addressed, never-mutated source blob.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImmutableOriginal {
    pub sha256: String,
    pub bytes: Vec<u8>,
    pub size: usize,
}

impl ImmutableOriginal {
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let digest = Sha256::digest(bytes);
        let sha256 = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        Self { sha256, bytes: bytes.to_vec(), size: bytes.len() }
    }

    /// Detect any mutation of the preserved bytes after ingestion.
    pub fn verify(&self) -> bool {
        self.bytes.len() == self.size && Self::from_bytes(&self.bytes).sha256 == self.sha256
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RedlineEditKind {
    /// Insert `text` after the target (or at the start of an empty paragraph).
    Insert { text: String },
    /// Mark `text` as deleted without adding a replacement.
    Delete { text: String },
    /// Mark `before` deleted and `after` inserted in one tracked revision.
    Replace { before: String, after: String },
    /// Attach an inline comment anchored to the paragraph.
    Comment { text: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedlineEdit {
    /// Zero-based paragraph index in `word/document.xml` (tables included).
    pub paragraph: usize,
    pub kind: RedlineEditKind,
    /// Overrides the revision author for this edit.
    #[serde(default)]
    pub author: Option<String>,
    /// ISO-8601 revision date; defaults to a deterministic `1970-01-01T00:00:00Z`.
    #[serde(default)]
    pub date: Option<String>,
}

impl RedlineEdit {
    pub fn replace(paragraph: usize, before: impl Into<String>, after: impl Into<String>) -> Self {
        Self { paragraph, kind: RedlineEditKind::Replace { before: before.into(), after: after.into() }, author: None, date: None }
    }
    pub fn insert(paragraph: usize, text: impl Into<String>) -> Self {
        Self { paragraph, kind: RedlineEditKind::Insert { text: text.into() }, author: None, date: None }
    }
    pub fn delete(paragraph: usize, text: impl Into<String>) -> Self {
        Self { paragraph, kind: RedlineEditKind::Delete { text: text.into() }, author: None, date: None }
    }
    pub fn comment(paragraph: usize, text: impl Into<String>) -> Self {
        Self { paragraph, kind: RedlineEditKind::Comment { text: text.into() }, author: None, date: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedlineOutput {
    pub original: ImmutableOriginal,
    /// The staged DOCX. The original blob is left untouched on disk/memory.
    pub bytes: Vec<u8>,
    pub diff: SemanticRedlineDiff,
    pub revisions_applied: usize,
    pub comments_added: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SemanticChangeKind {
    Unchanged,
    Inserted,
    Deleted,
    Modified,
    Moved,
    TableCell,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SemanticChange {
    pub paragraph: usize,
    pub in_table: bool,
    pub kind: SemanticChangeKind,
    pub before: String,
    pub after: String,
    pub inserted_words: Vec<String>,
    pub deleted_words: Vec<String>,
    pub moved_words: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetadataChange {
    pub field: String,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SemanticRedlineDiff {
    pub changes: Vec<SemanticChange>,
    pub metadata_changes: Vec<MetadataChange>,
    pub added_parts: Vec<String>,
    pub removed_parts: Vec<String>,
    pub insertions: usize,
    pub deletions: usize,
    pub moves: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocumentParagraph {
    pub index: usize,
    pub text: String,
    pub in_table: bool,
}

/// Snapshot the original and produce a staged redlined proposal.
pub fn redline_docx(original: &[u8], edits: &[RedlineEdit], author: &str) -> Result<RedlineOutput, String> {
    let original_blob = ImmutableOriginal::from_bytes(original);
    let (bytes, revisions, comments) = apply_tracked_changes(original, edits, author)?;
    let diff = semantic_redline_diff(original, &bytes)?;
    Ok(RedlineOutput { original: original_blob, bytes, diff, revisions_applied: revisions, comments_added: comments })
}

/// Apply native tracked changes and comments to a staged DOCX byte vector.
pub fn apply_tracked_changes(original: &[u8], edits: &[RedlineEdit], author: &str) -> Result<(Vec<u8>, usize, usize), String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(original)).map_err(|e| format!("open docx: {e}"))?;
    let mut parts: Vec<(String, Vec<u8>)> = Vec::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).map_err(|e| format!("read docx entry: {e}"))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(|e| format!("read docx part: {e}"))?;
        let part_name = file.name().map_err(|e| format!("read docx entry name: {e}"))?.into_owned();
        parts.push((part_name, bytes));
    }
    let document_index = parts.iter().position(|(name, _)| name == "word/document.xml").ok_or("missing word/document.xml")?;
    let mut document = String::from_utf8(parts[document_index].1.clone()).map_err(|e| format!("document.xml is not UTF-8: {e}"))?;
    let mut next_revision_id = max_xml_id(&document, &["w:ins", "w:del"]) + 1;
    let mut next_comment_id = 0u32;
    if let Some((_, comments)) = parts.iter().find(|(name, _)| name == "word/comments.xml") {
        let comments = String::from_utf8_lossy(comments);
        next_comment_id = max_xml_id(&comments, &["w:comment"]) + 1;
    }
    let mut revisions = 0usize;
    let mut comments_added = 0usize;

    // Comments are anchored after textual edits so their offsets refer to the
    // final paragraph layout. Multiple comments on one paragraph are allowed.
    let mut text_edits: Vec<&RedlineEdit> = Vec::new();
    let mut comment_edits: Vec<&RedlineEdit> = Vec::new();
    for edit in edits {
        match edit.kind {
            RedlineEditKind::Comment { .. } => comment_edits.push(edit),
            _ => text_edits.push(edit),
        }
    }

    for edit in &text_edits {
        let author = edit.author.as_deref().unwrap_or(author);
        let date = edit.date.as_deref().unwrap_or("1970-01-01T00:00:00Z");
        document = apply_one_text_edit(&document, edit, author, date, &mut next_revision_id)?;
        revisions += 1;
    }
    for edit in &comment_edits {
        let author = edit.author.as_deref().unwrap_or(author);
        let date = edit.date.as_deref().unwrap_or("1970-01-01T00:00:00Z");
        let RedlineEditKind::Comment { text } = &edit.kind else { unreachable!() };
        let comment_id = next_comment_id;
        next_comment_id += 1;
        document = anchor_comment(&document, edit.paragraph, comment_id)?;
        comments_added += 1;
        let comment_xml = format!(
            r#"<w:comment w:id="{comment_id}" w:author="{}" w:date="{}" w:initials="KB"><w:p><w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p></w:comment>"#,
            escape_xml(author), escape_xml(date), escape_xml(text)
        );
        if let Some((_, comments)) = parts.iter_mut().find(|(name, _)| name == "word/comments.xml") {
            let mut text = String::from_utf8(comments.clone()).map_err(|e| format!("comments.xml not UTF-8: {e}"))?;
            insert_before_close(&mut text, "</w:comments>", &comment_xml);
            *comments = text.into_bytes();
        } else {
            parts.push((
                "word/comments.xml".to_string(),
                format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:comments xmlns:w="{W_NS}">{comment_xml}</w:comments>"#).into_bytes(),
            ));
            add_comments_rels_and_content_type(&mut parts);
        }
    }
    parts[document_index].1 = document.into_bytes();

    let cursor = Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(cursor);
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in parts {
        zip.start_file(name, options).map_err(|e| format!("write docx part: {e}"))?;
        zip.write_all(&bytes).map_err(|e| format!("write docx bytes: {e}"))?;
    }
    Ok((zip.finish().map_err(|e| format!("finish docx: {e}"))?.into_inner(), revisions, comments_added))
}

fn apply_one_text_edit(document: &str, edit: &RedlineEdit, author: &str, date: &str, next_id: &mut u32) -> Result<String, String> {
    let spans = paragraph_spans(document);
    let (start, end) = *spans.get(edit.paragraph).ok_or_else(|| format!("paragraph {} out of range ({} paragraphs)", edit.paragraph, spans.len()))?;
    let paragraph = &document[start..end];
    let text_nodes = text_node_spans(paragraph);
    let (before, after) = match &edit.kind {
        RedlineEditKind::Insert { text } => (String::new(), text.clone()),
        RedlineEditKind::Delete { text } => (text.clone(), String::new()),
        RedlineEditKind::Replace { before, after } => (before.clone(), after.clone()),
        RedlineEditKind::Comment { .. } => return Ok(document.to_string()),
    };
    let before_escaped = escape_xml(&before);
    let after_escaped = escape_xml(&after);
    let LocatedText { tag_start, tag_end, text, hit } = locate(&text_nodes, paragraph, &before_escaped)
        .ok_or_else(|| format!("paragraph {}: target text {:?} not found", edit.paragraph, before))?;

    // Rebuild the text node from explicit prefix / matched / suffix slices.
    let (prefix, matched_and_suffix) = text.split_at(hit);
    let (matched, suffix) = matched_and_suffix.split_at(before_escaped.len());
    let mut replacement = String::new();
    if !prefix.is_empty() {
        replacement.push_str(&format!(r#"<w:t xml:space="preserve">{prefix}</w:t>"#));
    }
    if !before.is_empty() {
        let id = *next_id;
        *next_id += 1;
        replacement.push_str(&format!(
            r#"<w:del w:id="{id}" w:author="{}" w:date="{}"><w:r><w:delText xml:space="preserve">{matched}</w:delText></w:r></w:del>"#,
            escape_xml(author), escape_xml(date)
        ));
    }
    if !after.is_empty() {
        let id = *next_id;
        *next_id += 1;
        replacement.push_str(&format!(
            r#"<w:ins w:id="{id}" w:author="{}" w:date="{}"><w:r><w:t xml:space="preserve">{after_escaped}</w:t></w:r></w:ins>"#,
            escape_xml(author), escape_xml(date)
        ));
    }
    if !suffix.is_empty() {
        replacement.push_str(&format!(r#"<w:t xml:space="preserve">{suffix}</w:t>"#));
    }
    if replacement.is_empty() {
        replacement.push_str("<w:t xml:space=\"preserve\"></w:t>");
    }
    let mut new_paragraph = String::with_capacity(paragraph.len() + replacement.len());
    new_paragraph.push_str(&paragraph[..tag_start]);
    new_paragraph.push_str(&replacement);
    new_paragraph.push_str(&paragraph[tag_end..]);
    let mut out = String::with_capacity(document.len() + 64);
    out.push_str(&document[..start]);
    out.push_str(&new_paragraph);
    out.push_str(&document[end..]);
    Ok(out)
}

fn anchor_comment(document: &str, paragraph_index: usize, comment_id: u32) -> Result<String, String> {
    let spans = paragraph_spans(document);
    let (start, end) = *spans.get(paragraph_index).ok_or_else(|| format!("paragraph {paragraph_index} out of range"))?;
    let paragraph = &document[start..end];
    let nodes = text_node_spans(paragraph);
    let Some(first) = nodes.first() else { return Err(format!("paragraph {paragraph_index} has no text to comment on")) };
    let mut new_paragraph = String::with_capacity(paragraph.len() + 120);
    new_paragraph.push_str(&paragraph[..first.tag_start]);
    new_paragraph.push_str(&format!(r#"<w:commentRangeStart w:id="{comment_id}"/>"#));
    new_paragraph.push_str(&paragraph[first.tag_start..]);
    let close_at = new_paragraph.rfind("</w:p>").unwrap_or(new_paragraph.len());
    new_paragraph.insert_str(
        close_at,
        &format!(r#"<w:commentRangeEnd w:id="{comment_id}"/><w:r><w:commentReference w:id="{comment_id}"/></w:r>"#),
    );
    let mut out = String::with_capacity(document.len() + 120);
    out.push_str(&document[..start]);
    out.push_str(&new_paragraph);
    out.push_str(&document[end..]);
    Ok(out)
}

struct LocatedText<'a> {
    tag_start: usize,
    tag_end: usize,
    text: &'a str,
    /// Byte offset of the match within `text`.
    hit: usize,
}

/// Find `needle` in one paragraph's text nodes and return offsets relative to
/// the paragraph. Cross-node matches are deliberately rejected: splitting a
/// revision across unrelated runs would lose formatting metadata.
fn locate<'a>(nodes: &[TextNode], paragraph: &'a str, needle: &str) -> Option<LocatedText<'a>> {
    for node in nodes {
        let text = &paragraph[node.inner_start..node.inner_end];
        if let Some(hit) = text.find(needle) {
            return Some(LocatedText {
                tag_start: node.tag_start,
                tag_end: node.tag_end,
                text,
                hit,
            });
        }
    }
    None
}

struct TextNode {
    tag_start: usize,
    tag_end: usize,
    inner_start: usize,
    inner_end: usize,
}

fn text_node_spans(paragraph: &str) -> Vec<TextNode> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    while let Some(found) = paragraph[offset..].find("<w:t") {
        let start = offset + found;
        let after = start + 4;
        let next = paragraph[after..].chars().next();
        if !next.is_some_and(|c| c.is_ascii_whitespace() || c == '>') {
            offset = after;
            continue;
        }
        let Some(open_end) = paragraph[after..].find('>') else { break };
        let inner_start = after + open_end + 1;
        let Some(close) = paragraph[inner_start..].find("</w:t>") else { break };
        let inner_end = inner_start + close;
        let tag_end = inner_end + "</w:t>".len();
        out.push(TextNode { tag_start: start, tag_end, inner_start, inner_end });
        offset = tag_end;
    }
    out
}

/// Byte spans of `<w:p>` elements, excluding `<w:pPr>` / `<w:pStyle>`.
fn paragraph_spans(document: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    while let Some(found) = document[offset..].find("<w:p") {
        let start = offset + found;
        let after = start + 4;
        if !document[after..].chars().next().is_some_and(|c| c.is_ascii_whitespace() || c == '>') {
            offset = after;
            continue;
        }
        let Some(open_end) = document[after..].find('>') else { break };
        if document.as_bytes().get(after + open_end - 1) == Some(&b'/') {
            out.push((start, after + open_end + 1));
            offset = after + open_end + 1;
            continue;
        }
        let Some(close) = document[after + open_end + 1..].find("</w:p>") else { break };
        let end = after + open_end + 1 + close + "</w:p>".len();
        out.push((start, end));
        offset = end;
    }
    out
}

fn add_comments_rels_and_content_type(parts: &mut Vec<(String, Vec<u8>)>) {
    if let Some((_, content_types)) = parts.iter_mut().find(|(name, _)| name == "[Content_Types].xml") {
        let mut text = String::from_utf8(content_types.clone()).unwrap_or_default();
        if !text.contains("comments+xml") {
            insert_before_close(&mut text, "</Types>", r#"<Override PartName="/word/comments.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"/>"#);
            *content_types = text.into_bytes();
        }
    } else {
        parts.push(("[Content_Types].xml".to_string(), format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/comments.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"/></Types>"#).into_bytes()));
    }
    if let Some((_, rels)) = parts.iter_mut().find(|(name, _)| name == "word/_rels/document.xml.rels") {
        let mut text = String::from_utf8(rels.clone()).unwrap_or_default();
        if !text.contains("comments.xml") {
            let id = max_relationship_id(&text) + 1;
            insert_before_close(&mut text, "</Relationships>", &format!(r#"<Relationship Id="rId{id}" Type="{COMMENTS_REL}" Target="comments.xml"/>"#));
            *rels = text.into_bytes();
        }
    } else {
        parts.push(("word/_rels/document.xml.rels".to_string(), format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{REL_NS}"><Relationship Id="rId1" Type="{COMMENTS_REL}" Target="comments.xml"/></Relationships>"#).into_bytes()));
    }
}

fn insert_before_close(text: &mut String, close: &str, fragment: &str) {
    if let Some(at) = text.rfind(close) {
        text.insert_str(at, fragment);
    } else {
        text.push_str(fragment);
    }
}

fn max_xml_id(xml: &str, _tags: &[&str]) -> u32 {
    let mut max = 0u32;
    let mut offset = 0usize;
    while let Some(at) = xml[offset..].find("w:id=\"") {
        let start = offset + at + 6;
        let end = xml[start..].find('"').map(|i| start + i).unwrap_or(xml.len());
        if let Ok(id) = xml[start..end].parse::<u32>() {
            max = max.max(id);
        }
        offset = end.saturating_add(1);
    }
    max
}

fn max_relationship_id(xml: &str) -> u32 {
    let mut max = 0u32;
    let mut offset = 0usize;
    while let Some(at) = xml[offset..].find("rId") {
        let start = offset + at + 3;
        let digits = xml[start..].chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 {
            if let Ok(id) = xml[start..start + digits].parse::<u32>() {
                max = max.max(id);
            }
        }
        offset = start + digits.max(1);
    }
    max
}

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

fn unescape_xml(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// Extract paragraph text (tables included) from a DOCX blob.
pub fn extract_paragraphs(docx: &[u8]) -> Result<Vec<DocumentParagraph>, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(docx)).map_err(|e| format!("open docx: {e}"))?;
    let mut document = String::new();
    archive.by_name("word/document.xml").map_err(|e| format!("document.xml: {e}"))?.read_to_string(&mut document).map_err(|e| e.to_string())?;
    let table_spans = element_spans(&document, "<w:tbl", "</w:tbl>");
    Ok(paragraph_spans(&document)
        .into_iter()
        .enumerate()
        .map(|(index, (start, end))| {
            let paragraph = &document[start..end];
            let mut text = String::new();
            for node in text_node_spans(paragraph) {
                text.push_str(&unescape_xml(&paragraph[node.inner_start..node.inner_end]));
            }
            DocumentParagraph {
                index,
                text,
                in_table: table_spans.iter().any(|(a, b)| start >= *a && end <= *b),
            }
        })
        .collect())
}

fn element_spans(document: &str, open: &str, close: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    while let Some(found) = document[offset..].find(open) {
        let start = offset + found;
        let after = start + open.len();
        if !document[after..].chars().next().is_some_and(|c| c.is_ascii_whitespace() || c == '>') {
            offset = after;
            continue;
        }
        let Some(end_rel) = document[after..].find(close) else { break };
        let end = after + end_rel + close.len();
        out.push((start, end));
        offset = end;
    }
    out
}

/// Compare core-properties fields between two DOCX blobs.
pub fn extract_metadata(docx: &[u8]) -> Result<BTreeMap<String, String>, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(docx)).map_err(|e| format!("open docx: {e}"))?;
    let Ok(mut file) = archive.by_name("docProps/core.xml") else { return Ok(BTreeMap::new()) };
    let mut xml = String::new();
    file.read_to_string(&mut xml).map_err(|e| e.to_string())?;
    let mut out = BTreeMap::new();
    let mut offset = 0usize;
    while let Some(at) = xml[offset..].find('<') {
        let start = offset + at;
        let Some(gt) = xml[start..].find('>') else { break };
        let tag = &xml[start + 1..start + gt];
        let after_open = start + gt + 1;
        if tag.starts_with('?') || tag.starts_with('!') || tag.starts_with('/') || tag.ends_with('/') {
            // XML declaration, processing instruction, comment, or empty element.
            offset = after_open;
            continue;
        }
        // Attribute values may contain `>`-free text but the element name is
        // always the first whitespace-delimited token.
        let name = tag.split_ascii_whitespace().next().unwrap_or(tag);
        let close_tag = format!("</{name}>");
        let Some(close_at) = xml[after_open..].find(&close_tag) else { break };
        let value_start = after_open;
        let value_end = after_open + close_at;
        let tag_end = value_end + close_tag.len();
        let inner = &xml[value_start..value_end];
        if name.contains(':') && !inner.contains('<') {
            out.insert(name.to_string(), unescape_xml(inner).trim().to_string());
            offset = tag_end;
        } else {
            // Container element (e.g. `cp:coreProperties`): descend into its
            // children instead of skipping the whole subtree.
            offset = after_open;
        }
    }
    Ok(out)
}

/// Side-by-side semantic redline report: paragraphs, table cells, metadata
/// fields, and added/removed ZIP parts.
pub fn semantic_redline_diff(before: &[u8], after: &[u8]) -> Result<SemanticRedlineDiff, String> {
    let before_paragraphs = extract_paragraphs(before)?;
    let after_paragraphs = extract_paragraphs(after)?;
    let mut diff = SemanticRedlineDiff::default();
    let max = before_paragraphs.len().max(after_paragraphs.len());
    for index in 0..max {
        let a = before_paragraphs.get(index);
        let b = after_paragraphs.get(index);
        let before_text = a.map(|p| p.text.as_str()).unwrap_or("");
        let after_text = b.map(|p| p.text.as_str()).unwrap_or("");
        if before_text == after_text {
            continue;
        }
        let (inserted, deleted) = word_diff(before_text, after_text);
        let moved: Vec<String> = deleted.iter().filter(|word| inserted.contains(word)).cloned().collect();
        let kind = if a.is_none() {
            SemanticChangeKind::Inserted
        } else if b.is_none() {
            SemanticChangeKind::Deleted
        } else if !moved.is_empty() {
            SemanticChangeKind::Moved
        } else if a.is_some_and(|p| p.in_table) || b.is_some_and(|p| p.in_table) {
            SemanticChangeKind::TableCell
        } else {
            SemanticChangeKind::Modified
        };
        diff.insertions += inserted.len();
        diff.deletions += deleted.len();
        diff.moves += moved.len();
        diff.changes.push(SemanticChange {
            paragraph: index,
            in_table: a.is_some_and(|p| p.in_table) || b.is_some_and(|p| p.in_table),
            kind,
            before: before_text.to_string(),
            after: after_text.to_string(),
            inserted_words: inserted,
            deleted_words: deleted,
            moved_words: moved,
        });
    }
    let before_meta = extract_metadata(before)?;
    let after_meta = extract_metadata(after)?;
    let mut fields: BTreeSet<&str> = BTreeSet::new();
    fields.extend(before_meta.keys().map(String::as_str));
    fields.extend(after_meta.keys().map(String::as_str));
    for field in fields {
        let before_value = before_meta.get(field).cloned().unwrap_or_default();
        let after_value = after_meta.get(field).cloned().unwrap_or_default();
        if before_value != after_value {
            diff.metadata_changes.push(MetadataChange { field: field.to_string(), before: before_value, after: after_value });
        }
    }
    let before_names = part_names(before)?;
    let after_names = part_names(after)?;
    diff.added_parts = after_names.difference(&before_names).cloned().collect();
    diff.removed_parts = before_names.difference(&after_names).cloned().collect();
    Ok(diff)
}

fn part_names(docx: &[u8]) -> Result<BTreeSet<String>, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(docx)).map_err(|e| format!("open docx: {e}"))?;
    Ok((0..archive.len()).map(|i| archive.by_index(i).map(|f| f.name().map(|n| n.into_owned()).unwrap_or_default()).unwrap_or_default()).filter(|s| !s.is_empty()).collect())
}

/// LCS-based word-level diff, deterministic for equal-cost paths.
fn word_diff(before: &str, after: &str) -> (Vec<String>, Vec<String>) {
    let a: Vec<&str> = before.split_whitespace().collect();
    let b: Vec<&str> = after.split_whitespace().collect();
    if a.len() * b.len() > 4_000_000 {
        let removed = a.iter().map(|s| s.to_string()).collect();
        let added = b.iter().map(|s| s.to_string()).collect();
        return (added, removed);
    }
    let mut dp = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for (i, word) in a.iter().enumerate() {
        for (j, other) in b.iter().enumerate() {
            dp[i + 1][j + 1] = if word == other {
                dp[i][j] + 1
            } else {
                dp[i][j + 1].max(dp[i + 1][j])
            };
        }
    }
    let (mut i, mut j) = (a.len(), b.len());
    let mut removed = Vec::new();
    let mut added = Vec::new();
    while i > 0 || j > 0 {
        if i > 0 && j > 0 && a[i - 1] == b[j - 1] {
            i -= 1;
            j -= 1;
        } else if j > 0 && (i == 0 || dp[i][j - 1] >= dp[i - 1][j]) {
            j -= 1;
            added.push(b[j].to_string());
        } else {
            i -= 1;
            removed.push(a[i].to_string());
        }
    }
    added.reverse();
    removed.reverse();
    (added, removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn read_part(docx: &[u8], name: &str) -> String {
        let mut archive = zip::ZipArchive::new(Cursor::new(docx)).unwrap();
        let mut text = String::new();
        archive.by_name(name).unwrap().read_to_string(&mut text).unwrap();
        text
    }

    fn fixture() -> Vec<u8> {
        crate::office::export_doc_to_docx_bytes(
            "Redline Report",
            "<p>The contract value is <b>one million</b> dollars.</p><p>Second paragraph stays intact.</p>",
        )
        .unwrap()
    }

    #[test]
    fn original_blob_is_immutable_and_hash_is_stable() {
        let bytes = fixture();
        let original = ImmutableOriginal::from_bytes(&bytes);
        assert!(original.verify());
        assert_eq!(original.size, bytes.len());
        let mut tampered = original.clone();
        tampered.bytes[0] ^= 0xff;
        assert!(!tampered.verify());
        let output = redline_docx(&bytes, &[RedlineEdit::replace(1, "one million", "two million")], "Reviewer").unwrap();
        assert_eq!(output.original.sha256, original.sha256);
        assert!(output.original.verify());
        assert_eq!(output.original.bytes, bytes, "source blob was mutated");
    }

    #[test]
    fn replacement_creates_native_ins_and_del_runs() {
        let bytes = fixture();
        let (staged, revisions, comments) = apply_tracked_changes(
            &bytes,
            &[RedlineEdit::replace(1, "one million", "two million"), RedlineEdit::delete(2, " intact")],
            "A. Reviewer",
        )
        .unwrap();
        assert_eq!((revisions, comments), (2, 0));
        let xml = read_part(&staged, "word/document.xml");
        assert!(xml.contains(r#"<w:del w:id="1" w:author="A. Reviewer""#), "missing deletion: {xml}");
        assert!(xml.contains(r#"<w:ins w:id="2" w:author="A. Reviewer""#), "missing insertion: {xml}");
        assert!(xml.contains("<w:delText xml:space=\"preserve\">one million</w:delText>"));
        assert!(xml.contains("<w:t xml:space=\"preserve\">two million</w:t>"));
        assert!(xml.contains("<w:delText xml:space=\"preserve\"> intact</w:delText>"));
        // Unrelated parts remain byte-identical.
        assert_eq!(read_part(&bytes, "word/styles.xml"), read_part(&staged, "word/styles.xml"));
    }

    #[test]
    fn comments_are_a_real_ooxml_part_with_relationships() {
        let bytes = fixture();
        let output = redline_docx(&bytes, &[RedlineEdit::comment(0, "Confirm consideration.")], "Counsel").unwrap();
        assert_eq!(output.comments_added, 1);
        let comments = read_part(&output.bytes, "word/comments.xml");
        assert!(comments.contains(r#"w:author="Counsel""#));
        assert!(comments.contains("Confirm consideration."));
        let xml = read_part(&output.bytes, "word/document.xml");
        assert!(xml.contains("<w:commentRangeStart w:id=\"0\"/>"));
        assert!(xml.contains("<w:commentReference w:id=\"0\"/>"));
        let rels = read_part(&output.bytes, "word/_rels/document.xml.rels");
        assert!(rels.contains("Target=\"comments.xml\""));
        let types = read_part(&output.bytes, "[Content_Types].xml");
        assert!(types.contains("wordprocessingml.comments+xml"));
        assert!(output.diff.added_parts.contains(&"word/comments.xml".to_string()));
    }

    #[test]
    fn preserves_existing_track_changes_and_authors() {
        let base = fixture();
        let mut archive = zip::ZipArchive::new(Cursor::new(&base)).unwrap();
        let mut parts = Vec::new();
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).unwrap();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            parts.push((file.name().unwrap().into_owned(), bytes));
        }
        for (name, bytes) in &mut parts {
            if name == "word/document.xml" {
                let mut xml = String::from_utf8(bytes.clone()).unwrap();
                xml = xml.replacen(
                    "<w:p>",
                    r#"<w:p><w:ins w:id="42" w:author="Legacy" w:date="2020-01-01T00:00:00Z"><w:r><w:t>legacy insertion</w:t></w:r></w:ins>"#,
                    1,
                );
                *bytes = xml.into_bytes();
            }
        }
        let cursor = Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(cursor);
        let options = zip::write::SimpleFileOptions::default();
        for (name, bytes) in parts {
            zip.start_file(name, options).unwrap();
            zip.write_all(&bytes).unwrap();
        }
        let with_legacy = zip.finish().unwrap().into_inner();
        let (staged, _, _) = apply_tracked_changes(&with_legacy, &[RedlineEdit::insert(1, "Added sentence. ")], "New").unwrap();
        let xml = read_part(&staged, "word/document.xml");
        assert!(xml.contains(r#"w:id="42" w:author="Legacy""#), "legacy author metadata lost: {xml}");
        assert!(xml.contains("<w:t>legacy insertion</w:t>"));
        assert!(xml.contains("Added sentence."));
    }

    #[test]
    fn semantic_diff_reports_text_metadata_and_move() {
        let before = fixture();
        let (after, _, _) = apply_tracked_changes(
            &before,
            &[RedlineEdit::replace(1, "contract value", "value of contract")],
            "Reviewer",
        )
        .unwrap();
        let diff = semantic_redline_diff(&before, &after).unwrap();
        assert_eq!(diff.changes.len(), 1);
        assert_eq!(diff.changes[0].paragraph, 1);
        assert_eq!(diff.changes[0].kind, SemanticChangeKind::Moved);
        assert!(diff.moves > 0, "{diff:?}");
        let paragraphs = extract_paragraphs(&before).unwrap();
        assert_eq!(paragraphs.len(), 3); // title + two body paragraphs
        assert!(paragraphs.iter().all(|p| !p.in_table));
    }

    #[test]
    fn missing_target_text_is_an_error_not_a_silent_skip() {
        let bytes = fixture();
        let error = apply_tracked_changes(&bytes, &[RedlineEdit::delete(0, "not present")], "Reviewer").unwrap_err();
        assert!(error.contains("not found"), "{error}");
        assert!(apply_tracked_changes(&bytes, &[RedlineEdit::replace(99, "a", "b")], "Reviewer").is_err());
    }

    #[test]
    fn extracts_metadata_fields_from_core_properties() {
        let meta = extract_metadata(&fixture()).unwrap();
        assert_eq!(meta.get("dc:creator").map(String::as_str), Some("Apsis"));
        assert_eq!(meta.get("dc:title").map(String::as_str), Some("Redline Report"));
    }

    #[test]
    fn table_cell_edits_are_tagged_as_table_changes() {
        let base = fixture();
        let mut archive = zip::ZipArchive::new(Cursor::new(&base)).unwrap();
        let mut parts = Vec::new();
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).unwrap();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            parts.push((file.name().unwrap().into_owned(), bytes));
        }
        for (name, bytes) in &mut parts {
            if name == "word/document.xml" {
                let xml = String::from_utf8(bytes.clone()).unwrap();
                let table = r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>old cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#;
                *bytes = xml.replacen("<w:sectPr>", &format!("{table}<w:sectPr>"), 1).into_bytes();
            }
        }
        let cursor = Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(cursor);
        let options = zip::write::SimpleFileOptions::default();
        for (name, bytes) in parts {
            zip.start_file(name, options).unwrap();
            zip.write_all(&bytes).unwrap();
        }
        let with_table = zip.finish().unwrap().into_inner();
        let paragraphs = extract_paragraphs(&with_table).unwrap();
        assert!(paragraphs.iter().any(|p| p.in_table && p.text == "old cell"), "{paragraphs:?}");
        let (after, _, _) = apply_tracked_changes(&with_table, &[RedlineEdit::replace(paragraphs.len() - 1, "old cell", "new cell")], "Reviewer").unwrap();
        let diff = semantic_redline_diff(&with_table, &after).unwrap();
        assert!(diff.changes.iter().any(|c| c.kind == SemanticChangeKind::TableCell), "{diff:?}");
    }
}
