//! Deterministic quality tools and the shared audit digest.

use super::{
    first_str, infer_tool_classification, parse_data_classification, parse_field, required_string,
    tool_matter_id, ToolResult,
};
use crate::kernel::quality_tools::{
    audit_slide_deck_layout, lint_prose_and_structure, SlideArchetype, SlideSpec,
};
use crate::kernel::prompts::{compose_independent_reviewer_prompt, infer_genre, Genre};
use crate::{office, policy::DataClassification, storage::Database};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

fn parse_genre_arg(args: &Value, text: &str) -> Genre {
    args.get("genre")
        .and_then(Value::as_str)
        .and_then(|value| serde_json::from_value::<Genre>(json!(value)).ok())
        .unwrap_or_else(|| infer_genre(text, None))
}

/// Resolve tool input to studio artifact JSON without copying raw content
/// into the policy/audit layers. Inline JSON is supported for unit checks.
fn tool_artifact_content(
    db: &Database,
    conversation_id: &str,
    args: &Value,
    expected_kind: &str,
) -> Result<(String, String, String), String> {
    if let Some(artifact_id) = first_str(args, &["artifact_id"]) {
        let artifact = db
            .get_artifact(&artifact_id)
            .map_err(|e| e.to_string())?
            .filter(|artifact| artifact.conversation_id.as_deref() == Some(conversation_id))
            .ok_or_else(|| "Artifact not found in this conversation".to_string())?;
        if expected_kind != "any" && artifact.kind != expected_kind {
            return Err(format!(
                "Artifact '{}' is a {}; expected {}",
                artifact.id, artifact.kind, expected_kind
            ));
        }
        return Ok((artifact.id, artifact.kind, artifact.content_json));
    }
    if let Some(content) = args.get("content_json") {
        let content = match content {
            Value::String(text) => text.clone(),
            value => value.to_string(),
        };
        return Ok((String::new(), expected_kind.to_string(), content));
    }
    if expected_kind == "slides" {
        if let Some(slides) = args.get("slides") {
            return Ok((String::new(), "slides".to_string(), json!({ "slides": slides }).to_string()));
        }
    }
    Err(format!("Supply an artifact_id or {expected_kind} content"))
}

fn slide_specs_from_content(content_json: &str) -> Vec<SlideSpec> {
    let value: Value = serde_json::from_str(content_json).unwrap_or(Value::Null);
    let Some(slides) = value["slides"].as_array() else {
        return Vec::new();
    };
    slides
        .iter()
        .enumerate()
        .filter_map(|(index, slide)| {
            let title = slide["title"].as_str().unwrap_or("").trim();
            if title.is_empty() {
                return None;
            }
            let mut lines = Vec::new();
            if let Some(body) = slide["body"].as_str().or_else(|| slide["text"].as_str()) {
                lines.push(body.trim().to_string());
            }
            if let Some(subtitle) = slide["subtitle"].as_str() {
                if !subtitle.trim().is_empty() {
                    lines.push(subtitle.trim().to_string());
                }
            }
            if let Some(bullets) = slide["bullets"].as_array() {
                lines.extend(
                    bullets
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|bullet| bullet.trim().to_string())
                        .filter(|bullet| !bullet.is_empty()),
                );
            }
            Some(SlideSpec::new(
                title,
                lines.join("\n"),
                SlideArchetype::ALL[index % SlideArchetype::ALL.len()],
            ))
        })
        .collect()
}

/// Deterministic lint/layout digest reused by the quality tool and the
/// fresh-context reviewer pass in `commands/mod.rs`.
pub(crate) fn quality_audit_summary(
    db: &Database,
    conversation_id: &str,
    artifact_id: &str,
) -> String {
    let Ok((_, kind, content_json)) =
        tool_artifact_content(db, conversation_id, &json!({ "artifact_id": artifact_id }), "any")
    else {
        return "deterministic audit unavailable: artifact could not be read".to_string();
    };
    if kind == "slides" {
        let slides = slide_specs_from_content(&content_json);
        let audit = audit_slide_deck_layout(&slides);
        serde_json::to_string(&audit)
            .unwrap_or_else(|_| format!("slides audited: {} slide(s)", audit.slide_count))
    } else {
        let value: Value = serde_json::from_str(&content_json).unwrap_or(Value::Null);
        let html = value["html"].as_str().unwrap_or(&content_json);
        let text = crate::web::extract::strip_tags(html);
        let report = lint_prose_and_structure(&text, infer_genre(&text, None));
        serde_json::to_string(&report)
            .unwrap_or_else(|_| format!("prose lint passed: {}", report.passed))
    }
}

pub(super) fn lint_prose_and_structure_tool(args: &Value) -> Result<ToolResult, String> {
    let text = required_string(args, "text")?;
    let genre = parse_genre_arg(args, text);
    let report = lint_prose_and_structure(text, genre);
    Ok(ToolResult {
        summary: format!(
            "Prose lint {} ({} flags, {} edit targets)",
            if report.passed { "passed" } else { "found defects" },
            report.flags.len(),
            report.edit_targets.len()
        ),
        output: json!({ "ok": true, "genre": genre.as_str(), "report": report }),
    })
}

pub(super) fn verify_claims_and_citations_tool(
    app: Option<&AppHandle>,
    db: &Database,
    conversation_id: &str,
    args: &Value,
) -> Result<ToolResult, String> {
    type Binding = crate::evidence::ClaimBinding;
    let claims: Vec<Binding> = parse_field(args, "claims")?;
    if claims.is_empty() {
        return Err("verify_claims_and_citations requires at least one claim".into());
    }
    let matter_id = first_str(args, &["matter_id"])
        .unwrap_or_else(|| tool_matter_id(db, conversation_id));
    let classification = args
        .get("classification")
        .and_then(Value::as_str)
        .and_then(parse_data_classification)
        .unwrap_or_else(|| {
            infer_tool_classification(db, &matter_id, args).max(DataClassification::Internal)
        });
    let mut store = app
        .and_then(|handle| handle.try_state::<crate::AppState>())
        .map(|state| {
            state
                .harness
                .evidence
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        })
        .unwrap_or_default();
    if let Some(sources) = args.get("sources").and_then(Value::as_array) {
        for source in sources {
            let text = source["text"].as_str().unwrap_or("").trim();
            if text.is_empty() {
                continue;
            }
            let url = source["url"].as_str().unwrap_or("kotoba.invalid/local-source");
            let source_classification = source["classification"]
                .as_str()
                .and_then(parse_data_classification)
                .unwrap_or(DataClassification::Internal);
            store.ingest_url_text(&matter_id, source_classification.as_str(), url, text, false)
                .map_err(|e| format!("could not ingest verification source: {e}"))?;
        }
    }
    let require_non_empty = args
        .get("require_non_empty")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let verifier = crate::evidence::ClaimVerifier::new(
        &matter_id,
        classification.as_str(),
        store,
    );
    let report = verifier.verify_factual_ledger(&claims, require_non_empty);
    Ok(ToolResult {
        summary: format!(
            "Claim verification {}: {}/{} verified, {} blocking",
            if report.is_passed() { "passed" } else { "failed closed" },
            report.verified,
            report.claim_count,
            report.blocking
        ),
        output: json!({ "ok": report.is_passed(), "report": report }),
    })
}

pub(super) fn recalculate_and_audit_sheet_tool(
    db: &Database,
    conversation_id: &str,
    args: &Value,
) -> Result<ToolResult, String> {
    let (artifact_id, _, content_json) =
        tool_artifact_content(db, conversation_id, args, "sheet")?;
    let title = first_str(args, &["title"]).unwrap_or_else(|| "Workbook".to_string());
    let bytes = office::export_sheet_to_xlsx_bytes(&title, &content_json)?;
    let book = crate::office::xlsx_engine::parse_workbook(&bytes)
        .map_err(|e| format!("could not inspect workbook: {e}"))?;
    let report = crate::office::xlsx_engine::recalculate_workbook(
        &bytes,
        &crate::office::xlsx_engine::RecalcOptions::default(),
    );
    let totals = crate::office::xlsx_engine::reconcile_totals(&book);
    let failed_totals = totals.iter().filter(|total| !total.ok).count();
    let passed = report.errors.is_empty() && failed_totals == 0;
    Ok(ToolResult {
        summary: format!(
            "Sheet recalculation {}: {} formula values, {} error(s), {}/{} totals reconciled",
            if passed { "passed" } else { "found defects" },
            report.values.len(),
            report.errors.len(),
            totals.len().saturating_sub(failed_totals),
            totals.len()
        ),
        output: json!({
            "ok": passed,
            "artifact_id": artifact_id,
            "report": report,
            "reconciliations": totals
        }),
    })
}

pub(super) fn audit_slide_deck_layout_tool(
    db: &Database,
    conversation_id: &str,
    args: &Value,
) -> Result<ToolResult, String> {
    let (artifact_id, _, content_json) =
        tool_artifact_content(db, conversation_id, args, "slides")?;
    let value: Value = serde_json::from_str(&content_json).unwrap_or(Value::Null);
    let raw_slides = value["slides"]
        .as_array()
        .ok_or_else(|| "Slide deck content has no slides array".to_string())?;
    let slides: Vec<SlideSpec> = raw_slides
        .iter()
        .enumerate()
        .filter_map(|(index, slide)| {
            let title = slide["title"].as_str().unwrap_or("").trim();
            if title.is_empty() {
                return None;
            }
            let body = slide["body"]
                .as_str()
                .or_else(|| slide["text"].as_str())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    let mut lines = Vec::new();
                    if let Some(subtitle) = slide["subtitle"].as_str() {
                        if !subtitle.trim().is_empty() {
                            lines.push(subtitle.trim().to_string());
                        }
                    }
                    if let Some(bullets) = slide["bullets"].as_array() {
                        lines.extend(
                            bullets
                                .iter()
                                .filter_map(Value::as_str)
                                .map(|bullet| bullet.trim().to_string())
                                .filter(|bullet| !bullet.is_empty()),
                        );
                    }
                    lines.join("\n")
                });
            let archetype = slide["archetype"]
                .as_str()
                .and_then(|value| serde_json::from_value::<SlideArchetype>(json!(value)).ok())
                .unwrap_or(SlideArchetype::ALL[index % SlideArchetype::ALL.len()]);
            Some(SlideSpec::new(title, body, archetype))
        })
        .collect();
    if slides.is_empty() {
        return Err("No titled slides were supplied for the layout audit".into());
    }
    let audit = audit_slide_deck_layout(&slides);
    Ok(ToolResult {
        summary: format!(
            "Slide audit {}: {} slide(s), {} layout issue(s)",
            if audit.passed { "passed" } else { "found defects" },
            audit.slide_count,
            audit.issues.len()
        ),
        output: json!({ "ok": audit.passed, "artifact_id": artifact_id, "audit": audit }),
    })
}

fn text_redline(before: &str, after: &str) -> Value {
    let before_words: Vec<&str> = before.split_whitespace().collect();
    let after_words: Vec<&str> = after.split_whitespace().collect();
    let mut prefix = 0usize;
    while prefix < before_words.len()
        && prefix < after_words.len()
        && before_words[prefix] == after_words[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < before_words.len() - prefix
        && suffix < after_words.len() - prefix
        && before_words[before_words.len() - 1 - suffix] == after_words[after_words.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let deleted: Vec<&str> = before_words[prefix..before_words.len() - suffix].to_vec();
    let inserted: Vec<&str> = after_words[prefix..after_words.len() - suffix].to_vec();
    json!({
        "insertions": inserted.len(),
        "deletions": deleted.len(),
        "inserted_words": inserted,
        "deleted_words": deleted,
        "prefix_words": prefix,
        "suffix_words": suffix
    })
}

pub(super) fn diff_and_redline_doc_tool(
    db: &Database,
    conversation_id: &str,
    args: &Value,
) -> Result<ToolResult, String> {
    use base64::Engine as _;
    let before_b64 = first_str(args, &["before_b64", "before_base64"]);
    let after_b64 = first_str(args, &["after_b64", "after_base64"]);
    if let (Some(before), Some(after)) = (before_b64, after_b64) {
        let before = base64::engine::general_purpose::STANDARD
            .decode(before)
            .map_err(|e| format!("invalid before_b64 DOCX: {e}"))?;
        let after = base64::engine::general_purpose::STANDARD
            .decode(after)
            .map_err(|e| format!("invalid after_b64 DOCX: {e}"))?;
        let diff = crate::office::docx_redline::semantic_redline_diff(&before, &after)?;
        return Ok(ToolResult {
            summary: format!(
                "DOCX redline: {} insertions, {} deletions, {} moves",
                diff.insertions, diff.deletions, diff.moves
            ),
            output: json!({ "ok": true, "kind": "docx", "diff": diff }),
        });
    }
    let before_text = if let Some(text) = first_str(args, &["before_text", "text"]) {
        text.to_string()
    } else if let Some(artifact_id) = first_str(args, &["artifact_id"]) {
        let (_, kind, content_json) =
            tool_artifact_content(db, conversation_id, &json!({ "artifact_id": artifact_id }), "any")?;
        let value: Value = serde_json::from_str(&content_json).unwrap_or(Value::Null);
        let html = value["html"].as_str().unwrap_or(&content_json);
        let text = crate::web::extract::strip_tags(html);
        if kind != "doc" {
            return Err("Text redline requires a doc artifact or before_text".into());
        }
        text
    } else {
        return Err("Supply before_b64 + after_b64, or before_text + after_text".into());
    };
    let after_text = required_string(args, "after_text")?;
    let diff = text_redline(&before_text, after_text);
    Ok(ToolResult {
        summary: format!(
            "Text redline: {} insertions, {} deletions",
            diff["insertions"], diff["deletions"]
        ),
        output: json!({ "ok": true, "kind": "text", "diff": diff }),
    })
}

pub(super) fn independent_review_pass_tool(
    db: &Database,
    conversation_id: &str,
    args: &Value,
) -> Result<ToolResult, String> {
    let brief = required_string(args, "brief")?;
    let genre = parse_genre_arg(args, brief);
    let audit_summary = if let Some(summary) = args["audit_summary"].as_str() {
        summary.trim().to_string()
    } else if let Some(artifact_id) = args["artifact_id"].as_str() {
        quality_audit_summary(db, conversation_id, artifact_id)
    } else {
        "no deterministic audit summary supplied".to_string()
    };
    let prompt = compose_independent_reviewer_prompt(brief, genre, &audit_summary);
    Ok(ToolResult {
        summary: format!("Independent reviewer prompt composed for {genre} ({prompt} chars)"),
        output: json!({
            "ok": true,
            "genre": genre.as_str(),
            "audit_summary": audit_summary,
            "system_prompt": prompt
        }),
    })
}
