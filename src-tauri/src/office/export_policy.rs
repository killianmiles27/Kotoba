//! D04 (round-trip disclosure before opening/converting Office & PDF files)
//! and D06 (predictable export destinations, atomic writes, and outside-edit
//! detection before overwriting).

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentFormat {
    Docx,
    Xlsx,
    Pptx,
    Csv,
    Pdf,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenIntent {
    AskAboutThis,
    CreateEditableCopy,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisclosureSeverity {
    Info,
    Warning,
    Blocking,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisclosureKind {
    Macro,
    EmbeddedObject,
    Formula,
    UnsupportedLayout,
    ExternalLink,
    TrackedChanges,
    Comment,
    FormControl,
    ChartOrDiagram,
    AnimationOrMedia,
    Encrypted,
    Malformed,
    LossyConversion,
    Encoding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisclosureWarning {
    pub kind: DisclosureKind,
    pub severity: DisclosureSeverity,
    pub message: String,
    pub part: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileFingerprint {
    pub sha256: String,
    pub size: u64,
    pub mtime_unix_ms: Option<u64>,
}

impl FileFingerprint {
    pub fn from_bytes(bytes: &[u8], mtime_unix_ms: Option<u64>) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        let digest = hasher.finalize();
        Self {
            sha256: format!("{:x}", digest),
            size: bytes.len() as u64,
            mtime_unix_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundTripDisclosure {
    pub format: DocumentFormat,
    pub can_ask: bool,
    pub can_create_editable_copy: bool,
    pub recommended_intent: OpenIntent,
    pub warnings: Vec<DisclosureWarning>,
    pub original_untouched: bool,
    pub fingerprint: FileFingerprint,
    pub summary: String,
}

pub fn format_from_filename(filename: &str) -> DocumentFormat {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "docx" | "docm" => DocumentFormat::Docx,
        "xlsx" | "xlsm" => DocumentFormat::Xlsx,
        "pptx" | "pptm" => DocumentFormat::Pptx,
        "csv" => DocumentFormat::Csv,
        "pdf" => DocumentFormat::Pdf,
        _ => DocumentFormat::Unknown,
    }
}

fn push_warning(
    warnings: &mut Vec<DisclosureWarning>,
    kind: DisclosureKind,
    severity: DisclosureSeverity,
    message: impl Into<String>,
    part: Option<String>,
) {
    warnings.push(DisclosureWarning {
        kind,
        severity,
        message: message.into(),
        part,
    });
}

fn inspect_zip_parts(format: DocumentFormat, bytes: &[u8], warnings: &mut Vec<DisclosureWarning>) -> (bool, bool) {
    let cursor = std::io::Cursor::new(bytes);
    let mut archive = match zip::ZipArchive::new(cursor) {
        Ok(a) => a,
        Err(err) => {
            push_warning(
                warnings,
                DisclosureKind::Malformed,
                DisclosureSeverity::Blocking,
                format!("Could not read Office archive: {err}"),
                None,
            );
            return (false, false);
        }
    };

    let mut has_blocking_editable = false;
    for idx in 0..archive.len() {
        let mut entry = match archive.by_index(idx) {
            Ok(e) => e,
            Err(_) => continue,
        };
        let name = match entry.name() {
            Ok(n) => n.to_string(),
            Err(_) => continue,
        };
        let lower = name.to_ascii_lowercase();

        if lower.contains("vbaproject.bin") {
            has_blocking_editable = true;
            push_warning(
                warnings,
                DisclosureKind::Macro,
                DisclosureSeverity::Blocking,
                "Contains VBA macros; they are not preserved or executed in an editable copy.",
                Some(name.clone()),
            );
        } else if lower.contains("embeddings/") {
            has_blocking_editable = true;
            push_warning(
                warnings,
                DisclosureKind::EmbeddedObject,
                DisclosureSeverity::Blocking,
                "Contains embedded OLE objects that cannot round-trip faithfully.",
                Some(name.clone()),
            );
        } else if lower.contains("charts/") || lower.contains("diagrams/") {
            push_warning(
                warnings,
                DisclosureKind::ChartOrDiagram,
                DisclosureSeverity::Warning,
                "Contains charts or diagrams that may simplify when converted.",
                Some(name.clone()),
            );
        } else if lower.contains("external") && lower.ends_with(".rels") {
            push_warning(
                warnings,
                DisclosureKind::ExternalLink,
                DisclosureSeverity::Warning,
                "Contains external links or data connections.",
                Some(name.clone()),
            );
        }

        match format {
            DocumentFormat::Docx => {
                if lower.contains("comments.xml") {
                    push_warning(
                        warnings,
                        DisclosureKind::Comment,
                        DisclosureSeverity::Warning,
                        "Contains review comments that are not kept in editable studio docs.",
                        Some(name.clone()),
                    );
                } else if lower.contains("header") || lower.contains("footer") {
                    push_warning(
                        warnings,
                        DisclosureKind::UnsupportedLayout,
                        DisclosureSeverity::Info,
                        "Headers or footers may be simplified in an editable copy.",
                        Some(name.clone()),
                    );
                } else if lower.ends_with("document.xml") {
                    let mut text = String::new();
                    if entry.read_to_string(&mut text).is_ok() {
                        if text.contains("<w:ins ") || text.contains("<w:del ") {
                            push_warning(
                                warnings,
                                DisclosureKind::TrackedChanges,
                                DisclosureSeverity::Warning,
                                "Contains tracked changes; review before creating an editable copy.",
                                Some(name),
                            );
                        }
                    }
                }
            }
            DocumentFormat::Xlsx => {
                if lower.contains("pivottables/") {
                    push_warning(
                        warnings,
                        DisclosureKind::UnsupportedLayout,
                        DisclosureSeverity::Warning,
                        "Contains pivot tables that cannot round-trip as live pivots.",
                        Some(name),
                    );
                } else if lower.contains("worksheets/sheet") && lower.ends_with(".xml") {
                    let mut text = String::new();
                    if entry.read_to_string(&mut text).is_ok() {
                        if text.contains("<f>") || text.contains("<f ") {
                            push_warning(
                                warnings,
                                DisclosureKind::Formula,
                                DisclosureSeverity::Warning,
                                "Contains formulas; verify calculations after converting to an editable sheet.",
                                Some(name.clone()),
                            );
                        }
                        if text.contains("<conditionalFormatting") {
                            push_warning(
                                warnings,
                                DisclosureKind::UnsupportedLayout,
                                DisclosureSeverity::Info,
                                "Contains conditional formatting that may not carry over verbatim.",
                                Some(name),
                            );
                        }
                    }
                }
            }
            DocumentFormat::Pptx => {
                if lower.contains("media/") {
                    push_warning(
                        warnings,
                        DisclosureKind::AnimationOrMedia,
                        DisclosureSeverity::Warning,
                        "Contains embedded media that may be omitted in an editable deck.",
                        Some(name.clone()),
                    );
                } else if lower.contains("slides/slide") && lower.ends_with(".xml") {
                    let mut text = String::new();
                    if entry.read_to_string(&mut text).is_ok() && text.contains("<p:timing") {
                        push_warning(
                            warnings,
                            DisclosureKind::AnimationOrMedia,
                            DisclosureSeverity::Warning,
                            "Contains slide animations or timing transitions that will not round-trip.",
                            Some(name),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    (true, !has_blocking_editable)
}

pub fn inspect_for_open(bytes: &[u8], filename: &str) -> RoundTripDisclosure {
    inspect_for_open_with_mtime(bytes, filename, None)
}

fn inspect_for_open_with_mtime(
    bytes: &[u8],
    filename: &str,
    mtime_unix_ms: Option<u64>,
) -> RoundTripDisclosure {
    let format = format_from_filename(filename);
    let fingerprint = FileFingerprint::from_bytes(bytes, mtime_unix_ms);
    let mut warnings = Vec::new();
    let mut can_ask = true;
    let mut can_create_editable_copy = true;

    match format {
        DocumentFormat::Docx | DocumentFormat::Xlsx | DocumentFormat::Pptx => {
            let (ok_ask, ok_edit) = inspect_zip_parts(format, bytes, &mut warnings);
            can_ask = ok_ask;
            can_create_editable_copy = ok_edit;
        }
        DocumentFormat::Csv => {
            match std::str::from_utf8(bytes) {
                Ok(text) => {
                    if text.lines().any(|l| {
                        l.split(',').any(|c| {
                            let t = c.trim().trim_start_matches('"');
                            t.starts_with('=')
                        })
                    }) {
                        push_warning(
                            &mut warnings,
                            DisclosureKind::Formula,
                            DisclosureSeverity::Warning,
                            "CSV contains formula-like cells starting with '='; review before opening.",
                            None,
                        );
                    }
                }
                Err(_) => {
                    push_warning(
                        &mut warnings,
                        DisclosureKind::Encoding,
                        DisclosureSeverity::Warning,
                        "CSV is not valid UTF-8; characters may decode lossily.",
                        None,
                    );
                }
            }
        }
        DocumentFormat::Pdf => {
            can_create_editable_copy = false;
            let ascii = String::from_utf8_lossy(bytes);
            if ascii.contains("/Encrypt") {
                can_ask = false;
                push_warning(
                    &mut warnings,
                    DisclosureKind::Encrypted,
                    DisclosureSeverity::Blocking,
                    "PDF is encrypted or password-protected.",
                    None,
                );
            } else {
                push_warning(
                    &mut warnings,
                    DisclosureKind::LossyConversion,
                    DisclosureSeverity::Info,
                    "PDFs use fixed page layout; ask about this file or open in PDF Studio instead of expecting lossless editing.",
                    None,
                );
            }
            if ascii.contains("/AcroForm") {
                push_warning(
                    &mut warnings,
                    DisclosureKind::FormControl,
                    DisclosureSeverity::Warning,
                    "PDF contains interactive form fields that are not preserved in plain text extraction.",
                    None,
                );
            }
        }
        DocumentFormat::Unknown => {
            can_create_editable_copy = false;
            push_warning(
                &mut warnings,
                DisclosureKind::LossyConversion,
                DisclosureSeverity::Warning,
                "Unsupported format for editable conversion; convert to DOCX, XLSX, PPTX, CSV, or PDF.",
                None,
            );
        }
    }

    let has_warning_or_blocking = warnings
        .iter()
        .any(|w| matches!(w.severity, DisclosureSeverity::Warning | DisclosureSeverity::Blocking));

    let recommended_intent = if !can_ask {
        OpenIntent::None
    } else if format == DocumentFormat::Pdf || !can_create_editable_copy || has_warning_or_blocking {
        OpenIntent::AskAboutThis
    } else {
        OpenIntent::CreateEditableCopy
    };

    let summary = match recommended_intent {
        OpenIntent::CreateEditableCopy => "Simple file ready to open as an editable copy. Original stays untouched.".to_string(),
        OpenIntent::AskAboutThis => format!(
            "Found {} notice(s). Recommend asking about this file first; original stays untouched.",
            warnings.len()
        ),
        OpenIntent::None => "File cannot be read in its current state.".to_string(),
    };

    RoundTripDisclosure {
        format,
        can_ask,
        can_create_editable_copy,
        recommended_intent,
        warnings,
        original_untouched: true,
        fingerprint,
        summary,
    }
}

pub fn fingerprint_path(path: &Path) -> Result<FileFingerprint, ExportPolicyError> {
    let meta = fs::metadata(path).map_err(|e| ExportPolicyError::Io(e.to_string()))?;
    if meta.is_dir() {
        return Err(ExportPolicyError::TargetIsDirectory(path.to_path_buf()));
    }
    let bytes = fs::read(path).map_err(|e| ExportPolicyError::Io(e.to_string()))?;
    let mtime_unix_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64);
    Ok(FileFingerprint::from_bytes(&bytes, mtime_unix_ms))
}

pub fn inspect_for_open_path(path: &Path) -> Result<RoundTripDisclosure, ExportPolicyError> {
    let meta = fs::metadata(path).map_err(|e| ExportPolicyError::Io(e.to_string()))?;
    if meta.is_dir() {
        return Err(ExportPolicyError::TargetIsDirectory(path.to_path_buf()));
    }
    let bytes = fs::read(path).map_err(|e| ExportPolicyError::Io(e.to_string()))?;
    let mtime_unix_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64);
    let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    Ok(inspect_for_open_with_mtime(&bytes, filename, mtime_unix_ms))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum SaveMode {
    SaveAs,
    UpdateExisting {
        confirmed: bool,
        expected_fingerprint: Option<String>,
    },
    SaveCopy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportOutcome {
    pub path: PathBuf,
    pub bytes_written: usize,
    pub mode: SaveMode,
    pub warning: Option<String>,
    pub overwritten: bool,
    pub fingerprint: FileFingerprint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportPolicyError {
    MissingDirectory(PathBuf),
    TargetIsDirectory(PathBuf),
    InvalidFilename(String),
    ConfirmationRequired(PathBuf),
    FingerprintRequired(PathBuf),
    OutsideEditDetected {
        path: PathBuf,
        expected: String,
        actual: String,
    },
    Io(String),
}

impl std::fmt::Display for ExportPolicyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingDirectory(p) => write!(f, "Export folder does not exist: {}", p.display()),
            Self::TargetIsDirectory(p) => write!(f, "Export target is a directory: {}", p.display()),
            Self::InvalidFilename(s) => write!(f, "Invalid export filename: {s}"),
            Self::ConfirmationRequired(p) => {
                write!(f, "Confirmation required before overwriting {}", p.display())
            }
            Self::FingerprintRequired(p) => {
                write!(f, "Expected file fingerprint required before overwriting {}", p.display())
            }
            Self::OutsideEditDetected { path, .. } => {
                write!(f, "Outside edit detected on {}; save a copy or reload before overwriting.", path.display())
            }
            Self::Io(msg) => write!(f, "Export failed: {msg}"),
        }
    }
}

impl std::error::Error for ExportPolicyError {}

pub fn sanitize_export_filename(filename: &str) -> Result<String, ExportPolicyError> {
    let base = Path::new(filename)
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.trim())
        .unwrap_or("");
    if base.is_empty() || base == "." || base == ".." {
        return Err(ExportPolicyError::InvalidFilename(filename.to_string()));
    }
    let cleaned: String = base
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            _ => c,
        })
        .collect();
    Ok(cleaned)
}

pub fn resolve_export_target(
    filename: &str,
    remembered_folder: Option<&Path>,
    downloads_folder: Option<&Path>,
) -> Result<PathBuf, ExportPolicyError> {
    let safe_name = sanitize_export_filename(filename)?;
    let dir = match (remembered_folder, downloads_folder) {
        (Some(rem), _) => rem,
        (None, Some(dl)) => dl,
        (None, None) => return Err(ExportPolicyError::MissingDirectory(PathBuf::from("Downloads"))),
    };
    if !dir.exists() || !dir.is_dir() {
        return Err(ExportPolicyError::MissingDirectory(dir.to_path_buf()));
    }
    Ok(dir.join(safe_name))
}

pub fn collision_safe_path(target: &Path) -> PathBuf {
    if !target.exists() {
        return target.to_path_buf();
    }
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let stem = target.file_stem().and_then(|s| s.to_str()).unwrap_or("export");
    let ext = target.extension().and_then(|e| e.to_str());
    for n in 1..10_000 {
        let candidate_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
            _ => format!("{stem} ({n})"),
        };
        let candidate = parent.join(candidate_name);
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem}-{}", Uuid::new_v4()))
}

fn current_mtime_ms(path: &Path) -> Option<u64> {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
}

fn atomic_write_file(target: &Path, bytes: &[u8]) -> Result<(), ExportPolicyError> {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() || !parent.is_dir() {
        return Err(ExportPolicyError::MissingDirectory(parent.to_path_buf()));
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(".kotoba-export-{}-{}.tmp", Uuid::new_v4(), nanos));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.flush()?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(ExportPolicyError::Io(err.to_string()));
    }

    #[cfg(windows)]
    if target.exists() {
        let backup = parent.join(format!(".kotoba-bak-{}.tmp", Uuid::new_v4()));
        if let Err(err) = fs::rename(target, &backup) {
            let _ = fs::remove_file(&tmp);
            return Err(ExportPolicyError::Io(err.to_string()));
        }
        if let Err(err) = fs::rename(&tmp, target) {
            let _ = fs::rename(&backup, target);
            let _ = fs::remove_file(&tmp);
            return Err(ExportPolicyError::Io(err.to_string()));
        }
        let _ = fs::remove_file(&backup);
        return Ok(());
    }

    if let Err(err) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(ExportPolicyError::Io(err.to_string()));
    }
    Ok(())
}

pub fn write_export(
    target: &Path,
    bytes: &[u8],
    mode: SaveMode,
) -> Result<ExportOutcome, ExportPolicyError> {
    if target.is_dir() {
        return Err(ExportPolicyError::TargetIsDirectory(target.to_path_buf()));
    }
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() || !parent.is_dir() {
        return Err(ExportPolicyError::MissingDirectory(parent.to_path_buf()));
    }

    let (final_path, overwritten, warning) = match &mode {
        SaveMode::SaveAs | SaveMode::SaveCopy => {
            if target.exists() {
                let alt = collision_safe_path(target);
                (
                    alt,
                    false,
                    Some("A file already existed at that name; saved a numbered copy.".to_string()),
                )
            } else {
                (target.to_path_buf(), false, None)
            }
        }
        SaveMode::UpdateExisting {
            confirmed,
            expected_fingerprint,
        } => {
            if !target.exists() {
                (target.to_path_buf(), false, None)
            } else {
                if !*confirmed {
                    return Err(ExportPolicyError::ConfirmationRequired(target.to_path_buf()));
                }
                let expected = expected_fingerprint
                    .as_deref()
                    .ok_or_else(|| ExportPolicyError::FingerprintRequired(target.to_path_buf()))?;
                let actual = fingerprint_path(target)?.sha256;
                if actual != expected {
                    return Err(ExportPolicyError::OutsideEditDetected {
                        path: target.to_path_buf(),
                        expected: expected.to_string(),
                        actual,
                    });
                }
                (target.to_path_buf(), true, None)
            }
        }
    };

    atomic_write_file(&final_path, bytes)?;
    let fingerprint = FileFingerprint::from_bytes(bytes, current_mtime_ms(&final_path));
    Ok(ExportOutcome {
        path: final_path,
        bytes_written: bytes.len(),
        mode,
        warning,
        overwritten,
        fingerprint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kotoba-export-policy-{label}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut z = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            for (name, data) in entries {
                z.start_file(*name, opts).unwrap();
                z.write_all(data).unwrap();
            }
            z.finish().unwrap();
        }
        buf
    }

    #[test]
    fn simple_docx_recommends_editable_copy_and_complex_warns() {
        let simple = build_zip(&[("word/document.xml", b"<w:document><w:body/></w:document>")]);
        let d_simple = inspect_for_open(&simple, "notes.docx");
        assert_eq!(d_simple.format, DocumentFormat::Docx);
        assert!(d_simple.can_ask && d_simple.can_create_editable_copy);
        assert_eq!(d_simple.recommended_intent, OpenIntent::CreateEditableCopy);
        assert!(d_simple.original_untouched);

        let complex = build_zip(&[
            ("word/document.xml", b"<w:document><w:ins id='1'/></w:document>"),
            ("word/vbaProject.bin", b"macro"),
            ("word/comments.xml", b"<w:comments/>"),
        ]);
        let d_complex = inspect_for_open(&complex, "contract.docm");
        assert!(d_complex.can_ask);
        assert!(!d_complex.can_create_editable_copy);
        assert_eq!(d_complex.recommended_intent, OpenIntent::AskAboutThis);
        assert!(d_complex.warnings.iter().any(|w| w.kind == DisclosureKind::Macro));
        assert!(d_complex.warnings.iter().any(|w| w.kind == DisclosureKind::TrackedChanges));
    }

    #[test]
    fn xlsx_formula_and_pptx_animation_disclosures() {
        let xlsx = build_zip(&[("xl/worksheets/sheet1.xml", b"<worksheet><c><f>SUM(A1:A2)</f></c></worksheet>")]);
        let d_xlsx = inspect_for_open(&xlsx, "budget.xlsx");
        assert_eq!(d_xlsx.recommended_intent, OpenIntent::AskAboutThis);
        assert!(d_xlsx.warnings.iter().any(|w| w.kind == DisclosureKind::Formula));

        let pptx = build_zip(&[("ppt/slides/slide1.xml", b"<p:sld><p:timing/></p:sld>")]);
        let d_pptx = inspect_for_open(&pptx, "deck.pptx");
        assert_eq!(d_pptx.recommended_intent, OpenIntent::AskAboutThis);
        assert!(d_pptx.warnings.iter().any(|w| w.kind == DisclosureKind::AnimationOrMedia));
    }

    #[test]
    fn pdf_always_recommends_ask_and_encrypted_blocks() {
        let pdf = b"%PDF-1.7\n/Type /Catalog /AcroForm 1 0 R";
        let d = inspect_for_open(pdf, "form.pdf");
        assert!(d.can_ask && !d.can_create_editable_copy);
        assert_eq!(d.recommended_intent, OpenIntent::AskAboutThis);
        assert!(d.warnings.iter().any(|w| w.kind == DisclosureKind::FormControl));

        let enc = b"%PDF-1.7\n/Encrypt 2 0 R";
        let d_enc = inspect_for_open(enc, "secret.pdf");
        assert!(!d_enc.can_ask && !d_enc.can_create_editable_copy);
        assert_eq!(d_enc.recommended_intent, OpenIntent::None);
    }

    #[test]
    fn save_as_and_copy_number_collisions_without_clobbering() {
        let dir = temp_dir("collisions");
        let target = dir.join("report.docx");
        let first = write_export(&target, b"first", SaveMode::SaveAs).unwrap();
        assert_eq!(first.path, target);
        assert!(!first.overwritten);

        let second = write_export(&target, b"second", SaveMode::SaveCopy).unwrap();
        assert_eq!(second.path, dir.join("report (1).docx"));
        assert!(!second.overwritten);
        assert!(second.warning.is_some());
        assert_eq!(fs::read(&target).unwrap(), b"first");
        assert_eq!(fs::read(&second.path).unwrap(), b"second");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_existing_detects_outside_edits_and_requires_confirmation() {
        let dir = temp_dir("overwrite");
        let target = dir.join("draft.txt");
        let initial = write_export(&target, b"v1", SaveMode::SaveAs).unwrap();

        assert_eq!(
            write_export(
                &target,
                b"v2",
                SaveMode::UpdateExisting {
                    confirmed: false,
                    expected_fingerprint: Some(initial.fingerprint.sha256.clone()),
                }
            )
            .unwrap_err(),
            ExportPolicyError::ConfirmationRequired(target.clone())
        );

        assert_eq!(
            write_export(
                &target,
                b"v2",
                SaveMode::UpdateExisting {
                    confirmed: true,
                    expected_fingerprint: None,
                }
            )
            .unwrap_err(),
            ExportPolicyError::FingerprintRequired(target.clone())
        );

        let updated = write_export(
            &target,
            b"v2",
            SaveMode::UpdateExisting {
                confirmed: true,
                expected_fingerprint: Some(initial.fingerprint.sha256.clone()),
            },
        )
        .unwrap();
        assert!(updated.overwritten);
        assert_eq!(fs::read(&target).unwrap(), b"v2");

        // Simulate outside edit
        fs::write(&target, b"external").unwrap();
        let err = write_export(
            &target,
            b"v3",
            SaveMode::UpdateExisting {
                confirmed: true,
                expected_fingerprint: Some(updated.fingerprint.sha256),
            },
        )
        .unwrap_err();
        assert!(matches!(err, ExportPolicyError::OutsideEditDetected { .. }));
        assert_eq!(fs::read(&target).unwrap(), b"external");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_dir_and_large_atomic_round_trip_leave_no_temp_files() {
        let missing = Path::new("C:\\definitely-missing-kotoba-dir-99999\\out.txt");
        assert!(matches!(
            write_export(missing, b"x", SaveMode::SaveAs),
            Err(ExportPolicyError::MissingDirectory(_))
        ));

        let dir = temp_dir("atomic");
        let target = dir.join("big.bin");
        let payload = vec![42u8; 100_003];
        let out = write_export(&target, &payload, SaveMode::SaveAs).unwrap();
        assert_eq!(out.bytes_written, payload.len());
        assert_eq!(fs::read(&target).unwrap(), payload);
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
