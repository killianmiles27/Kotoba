//! Pre-import safety gate for Office archives.
//!
//! Office files are ZIP containers (or legacy OLE compound files) that can
//! carry executable macros, embedded OLE objects, external relationships and
//! decompression bombs. Nothing in this module executes or renders a file: it
//! only inspects bytes and marks the artifact for quarantine. The original
//! bytes are never modified; [`quarantine_copy`] writes a separate sidecar so
//! an operator can still forensically examine the rejected input.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

/// Hard cap on the sum of uncompressed ZIP entry sizes (512 MiB).
pub const MAX_TOTAL_UNCOMPRESSED_BYTES: u64 = 512 * 1024 * 1024;
/// Hard cap on a single uncompressed ZIP entry (128 MiB).
pub const MAX_SINGLE_ENTRY_BYTES: u64 = 128 * 1024 * 1024;
/// `uncompressed / compressed` ratio above which an entry is a bomb.
pub const MAX_COMPRESSION_RATIO: f64 = 200.0;
/// Central-directory entry cap; huge directories are themselves a DoS vector.
pub const MAX_ENTRIES: usize = 100_000;
/// Per-part inspection cap. Small XML parts still fit comfortably.
pub const MAX_SCAN_BYTES_PER_PART: u64 = 4 * 1024 * 1024;

const OLE_MAGIC: &[u8] = &[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SafetyFindingKind {
    /// VBA project (`.docm`, `.xlsm`, `vbaProject.bin`, macro content types).
    Macro,
    /// OLE compound file or embedded OLE object stream.
    OleObject,
    /// External relationship, template/workbook link, or external link part.
    ExternalLink,
    /// Hidden or very-hidden worksheet.
    HiddenSheet,
    /// Compression ratio / declared size / entry count cap exceeded.
    ArchiveBomb,
    /// Encrypted OOXML container (`EncryptedPackage`) cannot be inspected.
    EncryptedContainer,
    /// Container claims to be an archive but its directory is unreadable.
    MalformedArchive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SafetyFinding {
    pub kind: SafetyFindingKind,
    pub part: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ArchiveInspection {
    /// SHA-256 of the exact bytes inspected. Binds this verdict to the blob.
    pub sha256: String,
    pub size_bytes: u64,
    pub entries: usize,
    pub uncompressed_bytes: u64,
    pub compressed_bytes: u64,
    pub max_compression_ratio: f64,
    pub findings: Vec<SafetyFinding>,
    /// `true` when the artifact must not be opened/edited/exported.
    pub quarantine: bool,
    /// Human-readable summary of every finding.
    pub reason: String,
}

impl ArchiveInspection {
    pub fn is_safe(&self) -> bool {
        !self.quarantine && self.findings.is_empty()
    }

    pub fn has_finding(&self, kind: SafetyFindingKind) -> bool {
        self.findings.iter().any(|finding| finding.kind == kind)
    }

    /// Stable file suffix for a forensic copy of a quarantined blob.
    pub fn quarantine_tag(&self) -> String {
        format!("quarantined-{}", &self.sha256[..self.sha256.len().min(16)])
    }
}

/// Inspect an Office blob. This is the shared interface contract entry point.
pub fn inspect_office_archive(bytes: &[u8]) -> ArchiveInspection {
    inspect_office_archive_named(bytes, None)
}

/// Variant that also considers the original filename extension (`.docm`,
/// `.xlsm`, `.pptm`). Callers that only have bytes can use
/// [`inspect_office_archive`]; content-type detection still catches macro
/// payloads in mislabeled files.
pub fn inspect_office_archive_named(bytes: &[u8], filename: Option<&str>) -> ArchiveInspection {
    let sha256 = hex_digest(bytes);
    let mut report = ArchiveInspection {
        sha256,
        size_bytes: bytes.len() as u64,
        entries: 0,
        uncompressed_bytes: 0,
        compressed_bytes: 0,
        max_compression_ratio: 0.0,
        findings: Vec::new(),
        quarantine: false,
        reason: String::new(),
    };

    if let Some(name) = filename {
        let lower = name.to_ascii_lowercase();
        for (ext, what) in [
            (".docm", "macro-enabled Word document"),
            (".dotm", "macro-enabled Word template"),
            (".xlsm", "macro-enabled workbook"),
            (".xltm", "macro-enabled workbook template"),
            (".pptm", "macro-enabled presentation"),
            (".potm", "macro-enabled presentation template"),
        ] {
            if lower.ends_with(ext) {
                push(&mut report, SafetyFindingKind::Macro, name, format!("{what} extension"));
            }
        }
    }

    if bytes.starts_with(OLE_MAGIC) {
        push(
            &mut report,
            SafetyFindingKind::OleObject,
            "<root>",
            "legacy OLE compound file (D0CF11E0) cannot be safely parsed here",
        );
        if contains_ascii_case_insensitive(bytes, b"vbaproject") {
            push(&mut report, SafetyFindingKind::Macro, "<root>", "VBA project inside OLE compound file");
        }
        return finalize(report);
    } else if !bytes.starts_with(b"PK\x03\x04") && !bytes.starts_with(b"PK\x05\x06") {
        // Plain text / PDF / arbitrary blobs are simply not Office archives.
        // Only flag an explicitly named Office file as malformed.
        let looks_office = filename.is_some_and(|name| {
            let lower = name.to_ascii_lowercase();
            [".docx", ".xlsx", ".pptx", ".docm", ".xlsm", ".pptm"]
                .iter()
                .any(|ext| lower.ends_with(ext))
        });
        if looks_office && !bytes.is_empty() {
            push(&mut report, SafetyFindingKind::MalformedArchive, "<root>", "missing ZIP local-file signature");
        }
        return finalize(report);
    }

    let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(bytes)) else {
        push(&mut report, SafetyFindingKind::MalformedArchive, "<root>", "ZIP central directory unreadable");
        return finalize(report);
    };
    report.entries = archive.len();
    if archive.len() > MAX_ENTRIES {
        push(&mut report, SafetyFindingKind::ArchiveBomb, "<root>", format!("{} entries exceeds cap {MAX_ENTRIES}", archive.len()));
    }

    // Structural heuristics (e.g. `xl/externalLinks/`) only make sense once we
    // know this is an Office package: either the caller supplied an Office
    // filename, or the ZIP carries OOXML package parts. An anonymous, bare
    // ZIP must not be quarantined purely for a lookalike part name.
    let named_office = filename.is_some_and(|name| {
        let lower = name.to_ascii_lowercase();
        [".docx", ".xlsx", ".pptx", ".docm", ".xlsm", ".pptm", ".dotm", ".xltm", ".potm"]
            .iter()
            .any(|ext| lower.ends_with(ext))
    });
    let package_office = (0..archive.len()).any(|index| {
        archive.by_index(index).map(|file| {
            let name = file.name().map(|n| n.to_ascii_lowercase()).unwrap_or_default();
            matches!(name.as_str(), "[content_types].xml" | "xl/workbook.xml" | "word/document.xml" | "ppt/presentation.xml")
        }).unwrap_or(false)
    });
    let structural_office = named_office || package_office;

    let mut parts: Vec<(String, Vec<u8>)> = Vec::new();
    for index in 0..archive.len() {
        let Ok(mut file) = archive.by_index(index) else {
            push(&mut report, SafetyFindingKind::MalformedArchive, "<index>", "ZIP entry unreadable");
            continue;
        };
        let name = match file.name() {
            Ok(name) => name.into_owned(),
            Err(_) => {
                push(&mut report, SafetyFindingKind::MalformedArchive, "<index>", "ZIP entry name unreadable");
                continue;
            }
        };
        let lower = name.to_ascii_lowercase();
        let size = file.size();
        let compressed = file.compressed_size();
        report.uncompressed_bytes = report.uncompressed_bytes.saturating_add(size);
        report.compressed_bytes = report.compressed_bytes.saturating_add(compressed);
        if compressed > 0 {
            let ratio = size as f64 / compressed as f64;
            if ratio > report.max_compression_ratio {
                report.max_compression_ratio = ratio;
            }
            if ratio > MAX_COMPRESSION_RATIO {
                push(&mut report, SafetyFindingKind::ArchiveBomb, &name, format!("compression ratio {ratio:.0}:1 exceeds cap {MAX_COMPRESSION_RATIO}:1"));
            }
        }
        if size > MAX_SINGLE_ENTRY_BYTES {
            push(&mut report, SafetyFindingKind::ArchiveBomb, &name, format!("uncompressed size {size} exceeds cap {MAX_SINGLE_ENTRY_BYTES}"));
        }
        if report.uncompressed_bytes > MAX_TOTAL_UNCOMPRESSED_BYTES {
            push(&mut report, SafetyFindingKind::ArchiveBomb, &name, format!("aggregate uncompressed size exceeds cap {MAX_TOTAL_UNCOMPRESSED_BYTES}"));
        }
        if !file.is_file() {
            continue;
        }

        let mut head = [0u8; 8];
        let head_len = read_head(&mut file, &mut head);
        if head[..head_len] == OLE_MAGIC[..head_len] && head_len == OLE_MAGIC.len() {
            push(&mut report, SafetyFindingKind::OleObject, &name, "embedded OLE compound file stream");
        }
        if lower.ends_with("vbaproject.bin") || lower.contains("/vba/") {
            push(&mut report, SafetyFindingKind::Macro, &name, "VBA project part");
        }
        if lower.contains("/embeddings/") || lower.ends_with("oleobject.bin") || lower.contains("oleobject") {
            push(&mut report, SafetyFindingKind::OleObject, &name, "embedded OLE object part");
        }
        if structural_office && (lower.contains("external link") || lower.contains("externallink") || lower.contains("connectedquery") || lower.contains("webquery")) {
            push(&mut report, SafetyFindingKind::ExternalLink, &name, "external data/link part");
        }
        if lower.contains("encryptedpackage") {
            push(&mut report, SafetyFindingKind::EncryptedContainer, &name, "encrypted package cannot be inspected");
        }

        let mut buf = Vec::new();
        let _ = file.take(MAX_SCAN_BYTES_PER_PART).read_to_end(&mut buf);
        parts.push((name, buf));
    }

    for (name, buf) in &parts {
        let text = String::from_utf8_lossy(buf);
        let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
        if compact.contains("targetmode=\"external\"") || compact.contains("targetmode='external'") {
            push(&mut report, SafetyFindingKind::ExternalLink, name, "relationship TargetMode=\"External\"");
        }
        if compact.contains("macroenabled") || compact.contains("vbaproject") || compact.contains("officesoftware") && compact.contains("vba") {
            if !report.findings.iter().any(|f| f.kind == SafetyFindingKind::Macro && f.part == *name) {
                push(&mut report, SafetyFindingKind::Macro, name, "macro-enabled content type or VBA reference");
            }
        }
        if compact.contains("/oleobject") || compact.contains("application/x-ole") {
            push(&mut report, SafetyFindingKind::OleObject, name, "OLE object content type");
        }
        if name.to_ascii_lowercase().ends_with("workbook.xml") {
            for tag in xml_tags(&text, "sheet") {
                let tag_lower = tag.to_ascii_lowercase();
                if tag_lower.contains("state=\"hidden\"") || tag_lower.contains("state='hidden'") || tag_lower.contains("state=\"veryhidden\"") || tag_lower.contains("state='veryhidden'") {
                    push(&mut report, SafetyFindingKind::HiddenSheet, name, format!("hidden worksheet: {tag}"));
                }
            }
        }
    }

    finalize(report)
}

fn read_head<R: Read>(reader: &mut R, head: &mut [u8; 8]) -> usize {
    let mut filled = 0usize;
    while filled < head.len() {
        match reader.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(_) => break,
        }
    }
    filled
}

fn push(report: &mut ArchiveInspection, kind: SafetyFindingKind, part: &str, detail: impl Into<String>) {
    let finding = SafetyFinding { kind, part: part.to_string(), detail: detail.into() };
    if !report.findings.contains(&finding) {
        report.findings.push(finding);
    }
}

fn finalize(mut report: ArchiveInspection) -> ArchiveInspection {
    report.quarantine = !report.findings.is_empty();
    report.reason = report
        .findings
        .iter()
        .map(|finding| format!("{:?}({}): {}", finding.kind, finding.part, finding.detail))
        .collect::<Vec<_>>()
        .join(" | ");
    report
}

fn hex_digest(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn contains_ascii_case_insensitive(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|window| window.iter().zip(needle).all(|(a, b)| a.eq_ignore_ascii_case(b)))
}

/// Extract `<sheet ...>` / `<sheet ...>`-like tags, ignoring `<sheets>`.
fn xml_tags(text: &str, local_name: &str) -> Vec<String> {
    let needle = format!("<{local_name}");
    let mut out = Vec::new();
    let mut offset = 0usize;
    while let Some(found) = text[offset..].find(&needle) {
        let start = offset + found;
        let after = start + needle.len();
        let next = text[after..].chars().next();
        if next.is_some_and(|c| c.is_ascii_whitespace() || c == '>') {
            if let Some(end) = text[after..].find('>') {
                out.push(text[start..after + end + 1].to_string());
                offset = after + end + 1;
                continue;
            }
        }
        offset = after;
    }
    out
}

/// Refuse to process an unsafe artifact. Safe inputs return their report.
pub fn assert_safe(bytes: &[u8]) -> Result<ArchiveInspection, String> {
    let report = inspect_office_archive(bytes);
    if report.quarantine {
        return Err(format!("office artifact quarantined: {}", report.reason));
    }
    Ok(report)
}

/// Copy a quarantined artifact to a separate file next to the original.
/// Returns `Ok(None)` for clean inputs. The source is never modified or moved.
pub fn quarantine_copy(source: &Path, inspection: &ArchiveInspection) -> Result<Option<PathBuf>, String> {
    if !inspection.quarantine {
        return Ok(None);
    }
    let file_name = source.file_name().and_then(|s| s.to_str()).unwrap_or("artifact");
    let destination = source.with_file_name(format!("{file_name}.{}", inspection.quarantine_tag()));
    std::fs::copy(source, &destination).map_err(|e| format!("quarantine copy: {e}"))?;
    let report_path = destination.with_extension(format!("{}.json", inspection.quarantine_tag()));
    let json = serde_json::to_vec_pretty(inspection).map_err(|e| format!("quarantine report: {e}"))?;
    std::fs::write(&report_path, json).map_err(|e| format!("quarantine report write: {e}"))?;
    Ok(Some(destination))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_bytes(files: Vec<(&str, Vec<u8>)>, deflate: bool) -> Vec<u8> {
        let cursor = Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(cursor);
        let options = zip::write::SimpleFileOptions::default().compression_method(if deflate {
            zip::CompressionMethod::Deflated
        } else {
            zip::CompressionMethod::Stored
        });
        for (name, content) in files {
            zip.start_file(name, options).unwrap();
            zip.write_all(&content).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn clean_native_docx_is_not_quarantined() {
        let bytes = crate::office::export_doc_to_docx_bytes("Clean", "<p>Body copy.</p>").unwrap();
        let report = inspect_office_archive(&bytes);
        assert!(report.is_safe(), "{:?}", report.findings);
        assert!(report.sha256.len() == 64);
        assert_eq!(report.entries, 7);
        assert!(assert_safe(&bytes).is_ok());
    }

    #[test]
    fn detects_vba_macro_parts_and_macro_content_types() {
        let bytes = zip_bytes(
            vec![
                ("[Content_Types].xml", br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/word/vbaProject.bin" ContentType="application/vnd.ms-office.vbaProject"/></Types>"#.to_vec()),
                ("word/vbaProject.bin", b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1 VBA".to_vec()),
            ],
            false,
        );
        let report = inspect_office_archive_named(&bytes, Some("invoice.docm"));
        assert!(report.has_finding(SafetyFindingKind::Macro), "{:?}", report.findings);
        assert!(report.has_finding(SafetyFindingKind::OleObject));
        assert!(report.quarantine);
    }

    #[test]
    fn detects_external_links_and_hidden_sheets() {
        let workbook = br#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Visible" sheetId="1" r:id="rId1"/><sheet name="Ledger" sheetId="2" state="veryHidden" r:id="rId2"/><sheet name="Temp" sheetId="3" state="hidden" r:id="rId3"/></sheets></workbook>"#;
        let rels = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalLink" Target="http://attacker.example/evil.xlsx" TargetMode="External"/></Relationships>"#;
        let bytes = zip_bytes(vec![("xl/workbook.xml", workbook.to_vec()), ("xl/_rels/workbook.xml.rels", rels.to_vec())], false);
        let report = inspect_office_archive(&bytes);
        assert!(report.has_finding(SafetyFindingKind::ExternalLink), "{:?}", report.findings);
        assert!(report.has_finding(SafetyFindingKind::HiddenSheet));
        assert_eq!(report.findings.iter().filter(|f| f.kind == SafetyFindingKind::HiddenSheet).count(), 2);
    }

    #[test]
    fn detects_embedded_ole_objects() {
        let bytes = zip_bytes(vec![("word/embeddings/oleObject1.bin", OLE_MAGIC.to_vec())], false);
        let report = inspect_office_archive(&bytes);
        assert!(report.has_finding(SafetyFindingKind::OleObject), "{:?}", report.findings);
        assert!(report.quarantine);
    }

    #[test]
    fn detects_compression_bomb_by_ratio() {
        // 8 MiB of zeroes compresses to a few KiB: a textbook zip bomb.
        let payload = vec![0u8; 8 * 1024 * 1024];
        let bytes = zip_bytes(vec![("bomb.txt", payload)], true);
        let report = inspect_office_archive(&bytes);
        assert!(report.has_finding(SafetyFindingKind::ArchiveBomb), "{:?}", report.findings);
        assert!(report.max_compression_ratio > MAX_COMPRESSION_RATIO);
        assert!(report.quarantine);
    }

    #[test]
    fn detects_raw_ole_compound_file() {
        let mut bytes = OLE_MAGIC.to_vec();
        bytes.extend_from_slice(b"VBAProject\x00\x01");
        let report = inspect_office_archive(&bytes);
        assert!(report.has_finding(SafetyFindingKind::OleObject));
        assert!(report.has_finding(SafetyFindingKind::Macro));
    }

    #[test]
    fn quarantine_copy_leaves_original_intact_and_writes_report() {
        let bytes = zip_bytes(vec![("xl/externalLinks/externalLink1.xml", b"<externalLink/>".to_vec())], false);
        let dir = std::env::temp_dir().join(format!("kotoba-safety-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("book.xlsx");
        std::fs::write(&source, &bytes).unwrap();
        let inspection = inspect_office_archive_named(&bytes, Some("book.xlsx"));
        let copy = quarantine_copy(&source, &inspection).unwrap().expect("quarantined copy");
        assert!(copy.exists());
        assert!(copy.to_string_lossy().contains("quarantined-"));
        assert_eq!(std::fs::read(&source).unwrap(), bytes, "original was mutated");
        let report_path = copy.with_extension(format!("{}.json", inspection.quarantine_tag()));
        let saved: ArchiveInspection = serde_json::from_slice(&std::fs::read(report_path).unwrap()).unwrap();
        assert_eq!(saved.sha256, inspection.sha256);
        assert_eq!(quarantine_copy(&source, &inspect_office_archive(&bytes)).unwrap(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
