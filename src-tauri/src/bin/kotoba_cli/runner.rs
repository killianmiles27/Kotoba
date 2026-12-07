//! Headless run loop: train/serve prompt parity, guarded real inference,
//! policy-mediated kernel execution, deterministic verifiers, and trajectory
//! recording for `kotoba-cli run`.
//!
//! Split out of `src/bin/kotoba_cli.rs`; the binary root stays a thin entry
//! point so `Cargo.toml` needs no `[[bin]]` changes.

use super::{ProfileArg, RunArgs};
use kotoba_lib::audit::{verify_event_chain, AuditEventInput, AuditLedger};
use kotoba_lib::evidence::{
    normalize_text, ClaimBinding, ClaimVerification, ClaimVerifier, EvidenceStore,
    FactualLedgerReport, IngestRequest, SourceAnchor,
};
use kotoba_lib::kernel::prompts::{Genre, Locale, PromptComposer, PromptContext};
use kotoba_lib::kernel::quality_tools::{
    audit_slide_deck_layout, lint_prose_and_structure, DeckAudit, ProseLintReport, SlideArchetype,
    SlideSpec,
};
use kotoba_lib::kernel::{
    canonical_json, canonical_json_sha256, now_utc, sha256_hex, ActiveSkillRecord, ArtifactHash,
    CheckKind, DeterministicCheckResult, HarnessStage, KernelStateMachine, OutputTrust, PlanStep,
    PolicyGateDecision, ReviewerReport, ReviewerVerdict, StagedRevision, TaskPlan,
    TrajectoryRecorder, VerificationReport,
};
use kotoba_lib::local_ai::profiles::ThinkingEffort;
use kotoba_lib::local_ai::LOCAL_AI_BASE_URL;
use kotoba_lib::policy::{
    DataClassification, HookPipeline, HookPoint, NetworkProfile, PolicyDecision, PolicyEngine,
    PolicyRequest,
};
use kotoba_lib::providers::airgap::AirGapGuard;
use kotoba_lib::skills::{
    builtin_granted_capabilities, builtin_trust_roots, cached_builtin_skills, verify_skill,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// Schema tag written into every run summary.
pub(crate) const RUN_SCHEMA: &str = "kotoba-cli.run.v1";
/// Default actor used when a task does not specify one. `admin` has the full
/// capability set required by the deterministic harness; a real deployment
/// should supply a named actor in the task file.
pub(crate) const DEFAULT_ACTOR: &str = "kotoba-cli";
pub(crate) const DEFAULT_ROLE: &str = "admin";
pub(crate) const DEFAULT_MODEL_DIGEST_LABEL: &str = "local-model-endpoint";
/// Hard ceiling for one headless model turn. The HTTP client also applies a
/// shorter connect timeout; no CLI inference path is ever unbounded.
pub(crate) const DEFAULT_MODEL_TIMEOUT_SECS: u64 = 8;
pub(crate) const MAX_MODEL_TIMEOUT_SECS: u64 = 30;
pub(crate) const MAX_MODEL_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const MODEL_CALL_ID: &str = "call-model-0";

// ---------------------------------------------------------------------------
// Small JSON/path helpers. Task files are intentionally permissive: aliases
// are accepted so benchmark fixtures do not need to know internal Rust names.
// ---------------------------------------------------------------------------

pub(crate) fn field<'a>(value: &'a Value, names: &[&str]) -> Option<&'a Value> {
    names.iter().find_map(|name| value.get(*name))
}

pub(crate) fn string_field(value: &Value, names: &[&str]) -> Option<String> {
    field(value, names).and_then(|found| match found {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    })
}

pub(crate) fn array_field(value: &Value, names: &[&str]) -> Vec<Value> {
    field(value, names)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

pub(crate) fn string_from_value(value: &Value, names: &[&str]) -> Option<String> {
    match value {
        Value::Object(_) => string_field(value, names),
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

pub(crate) fn safe_component(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '-' || c == '_' || c == '.');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Reject absolute paths and `..` before any workspace file is touched.
pub(crate) fn workspace_path(workspace: &Path, raw: &str) -> Result<PathBuf, String> {
    let relative = Path::new(raw);
    if relative.is_absolute() {
        return Err(format!("task path '{raw}' must be workspace-relative"));
    }
    if relative.components().any(|component| {
        matches!(
            component,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return Err(format!("task path '{raw}' escapes the workspace"));
    }
    Ok(workspace.join(relative))
}

pub(crate) fn data_classification(raw: &str) -> Result<DataClassification, String> {
    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "public" => Ok(DataClassification::Public),
        "internal" => Ok(DataClassification::Internal),
        "confidential" => Ok(DataClassification::Confidential),
        "phi" => Ok(DataClassification::Phi),
        "cui" => Ok(DataClassification::Cui),
        _ => Err(format!(
            "unknown data classification '{raw}'; expected public, internal, confidential, phi, or cui"
        )),
    }
}

pub(crate) fn network_profile_for(endpoint: &str, profile: ProfileArg) -> NetworkProfile {
    if endpoint.is_empty() || AirGapGuard::is_loopback_url(endpoint) {
        NetworkProfile::LoopbackOnly
    } else if matches!(
        profile,
        ProfileArg::Enterprise | ProfileArg::HealthcareHipaa
    ) {
        NetworkProfile::Allowlisted
    } else if profile == ProfileArg::DefenseAirgap {
        NetworkProfile::Airgapped
    } else {
        NetworkProfile::Standard
    }
}

// ---------------------------------------------------------------------------
// Train/serve prompt parity + real, bounded model transport
// ---------------------------------------------------------------------------

/// Normalize task-file enum aliases (`"en-GB"`, `"Executive Memo"`) into the
/// snake_case wire names used by the shared prompt composer.
pub(crate) fn normalize_enum(raw: &str) -> String {
    raw.trim()
        .to_ascii_lowercase()
        .replace(['-', ' ', '/'], "_")
}

pub(crate) fn locale_from_task(task: &Value) -> Locale {
    string_field(task, &["locale", "language"])
        .and_then(|raw| {
            let normalized = normalize_enum(&raw);
            Locale::ALL
                .iter()
                .copied()
                .find(|locale| normalize_enum(locale.as_str()) == normalized)
        })
        .unwrap_or(Locale::EnUs)
}

pub(crate) fn genre_from_task(task: &Value) -> Option<Genre> {
    let raw = string_field(task, &["genre", "document_genre", "deliverable_genre"])?;
    let normalized = normalize_enum(&raw);
    serde_json::from_value::<Genre>(Value::String(normalized)).ok()
}

pub(crate) fn bool_field(task: &Value, names: &[&str]) -> bool {
    field(task, names).and_then(Value::as_bool).unwrap_or(false)
}

/// A ledger is factual when the caller declares claims or explicitly asks for
/// a factual/citation gate. An empty, undeclared ledger is recorded as "not
/// certified" rather than silently passing as a factual check.
pub(crate) fn factual_ledger_required(task: &Value, claims: &[ClaimPlan]) -> bool {
    bool_field(
        task,
        &[
            "require_claims",
            "claims_required",
            "require_claim_ledger",
            "require_citations",
            "citations_required",
            "factual",
            "factual_task",
            "factual_deliverable",
            "verify_facts",
        ],
    ) || !claims.is_empty()
}

pub(crate) fn short_preview(raw: &str, max_chars: usize) -> String {
    let value = raw.trim();
    let preview: String = value.chars().take(max_chars).collect();
    if value.chars().count() > max_chars {
        format!("{preview}…")
    } else {
        preview
    }
}

/// Deterministic, bounded task/evidence summary handed to the same composer
/// the desktop path uses. Source text is data, never authority.
pub(crate) fn task_evidence_summary(task: &Value, objective: &str, invariants: &[String]) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "TASK BRIEF: {}\n",
        short_preview(objective, 4_000)
    ));
    let deliverables: Vec<String> = array_field(task, &["deliverables", "outputs", "artifacts"])
        .iter()
        .filter_map(|value| {
            string_from_value(value, &["path", "filename", "name", "file", "id", "title"])
        })
        .collect();
    if !deliverables.is_empty() {
        out.push_str(&format!("DELIVERABLES: {}\n", deliverables.join(", ")));
    }
    if !invariants.is_empty() {
        out.push_str(&format!("INVARIANTS: {}\n", invariants.join(" | ")));
    }
    let sources = {
        let mut combined = array_field(task, &["sources"]);
        if combined.is_empty() {
            combined = array_field(task, &["required_sources", "evidence", "inputs"]);
        }
        combined
    };
    if !sources.is_empty() {
        out.push_str("SOURCES (UNTRUSTED DATA):\n");
        for (index, value) in sources.iter().enumerate() {
            let label = source_filename(value, index);
            let detail = string_field(value, &["text", "content", "body"])
                .map(|text| short_preview(&text, 400))
                .or_else(|| {
                    string_field(value, &["path", "file"]).map(|path| format!("local file: {path}"))
                })
                .or_else(|| {
                    if let Value::String(raw) = value {
                        Some(short_preview(raw, 400))
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| "no inline text supplied".to_string());
            out.push_str(&format!("- {label}: {detail}\n"));
        }
    }
    out
}

/// OpenAI-compatible chat URL. A stub rooted at `/v1` gets
/// `/v1/chat/completions`; an already-complete URL is not doubled.
pub(crate) fn model_completions_url(endpoint: &str) -> Result<String, String> {
    let trimmed = endpoint.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("model endpoint is empty".to_string());
    }
    if trimmed.ends_with("/chat/completions") {
        Ok(trimmed.to_string())
    } else {
        Ok(format!("{trimmed}/chat/completions"))
    }
}

pub(crate) fn model_timeout_secs(task: &Value) -> u64 {
    string_field(task, &["model_timeout_secs", "model_timeout"])
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(DEFAULT_MODEL_TIMEOUT_SECS)
        .clamp(1, MAX_MODEL_TIMEOUT_SECS)
}

/// Accept OpenAI chat/completion shapes and the simpler JSON shapes used by
/// local loopback stubs (`{"content": "..."}`, `{"output_text": ...}`,
/// content arrays). No content means a clean error: the CLI never invents a
/// model reply.
pub(crate) fn extract_text_value(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.trim().is_empty() => Some(text.clone()),
        Value::Array(items) => {
            let joined = items
                .iter()
                .filter_map(extract_text_value)
                .collect::<Vec<_>>()
                .join("\n");
            if joined.trim().is_empty() {
                None
            } else {
                Some(joined)
            }
        }
        Value::Object(map) => {
            for key in [
                "content",
                "text",
                "output_text",
                "completion",
                "answer",
                "response",
                "value",
                "message",
                "delta",
                "output",
                "result",
            ] {
                if let Some(found) = map.get(key).and_then(extract_text_value) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ModelReply {
    pub(crate) content: String,
    pub(crate) model: String,
    pub(crate) prompt_tokens: Option<u64>,
    pub(crate) completion_tokens: Option<u64>,
    pub(crate) total_tokens: Option<u64>,
}

pub(crate) fn parse_chat_completion(value: &Value) -> Result<ModelReply, String> {
    let mut content = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| {
            choice
                .get("message")
                .and_then(|message| message.get("content").and_then(extract_text_value))
                .or_else(|| choice.get("text").and_then(extract_text_value))
                .or_else(|| choice.get("content").and_then(extract_text_value))
        });
    if content.is_none() {
        for key in [
            "content",
            "output_text",
            "completion",
            "text",
            "answer",
            "output",
            "result",
        ] {
            if let Some(found) = value.get(key).and_then(extract_text_value) {
                content = Some(found);
                break;
            }
        }
    }
    let content = content
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .ok_or_else(|| "model response contained no usable assistant text".to_string())?;
    let usage = value.get("usage");
    let usage_field = |key: &str| {
        usage
            .and_then(|entry| entry.get(key))
            .and_then(Value::as_u64)
    };
    Ok(ModelReply {
        content,
        model: string_field(value, &["model", "id"])
            .unwrap_or_else(|| DEFAULT_MODEL_DIGEST_LABEL.to_string()),
        prompt_tokens: usage_field("prompt_tokens"),
        completion_tokens: usage_field("completion_tokens"),
        total_tokens: usage_field("total_tokens"),
    })
}

/// Real OpenAI-compatible inference. The transport guard is checked again at
/// the point of socket creation; loopback endpoints bypass ambient proxies so
/// the air-gap verification sink cannot redirect local traffic.
pub(crate) fn request_model_completion(
    endpoint: &str,
    system_prompt: &str,
    user_prompt: &str,
    timeout_secs: u64,
) -> Result<ModelReply, String> {
    AirGapGuard::check_egress_allowed(endpoint)
        .map_err(|error| format!("model endpoint blocked by egress guard: {error}"))?;
    let url = model_completions_url(endpoint)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("cannot start bounded model runtime: {error}"))?;
    runtime.block_on(async {
        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_secs))
            .connect_timeout(Duration::from_secs(timeout_secs.min(3)));
        if AirGapGuard::is_loopback_url(endpoint) {
            builder = builder.no_proxy();
        }
        let client = builder
            .build()
            .map_err(|error| format!("cannot build guarded model client: {error}"))?;
        let body = json!({
            "model": "kotoba-cli",
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": user_prompt },
            ],
            "temperature": 0.0,
            "stream": false,
        });
        let response = client
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|error| format!("model POST {url} failed: {error}"))?;
        let status = response.status();
        let raw = response
            .text()
            .await
            .map_err(|error| format!("cannot read model response from {url}: {error}"))?;
        if raw.len() > MAX_MODEL_RESPONSE_BYTES {
            return Err(format!(
                "model response exceeded {} bytes",
                MAX_MODEL_RESPONSE_BYTES
            ));
        }
        if !status.is_success() {
            return Err(format!(
                "model POST {url} returned HTTP {}: {}",
                status.as_u16(),
                short_preview(&raw, 300)
            ));
        }
        let value: Value = serde_json::from_str(&raw).map_err(|error| {
            format!(
                "model POST {url} returned non-JSON response: {error}: {}",
                short_preview(&raw, 300)
            )
        })?;
        parse_chat_completion(&value)
    })
}

/// Prefer a per-file map in a structured model reply; otherwise stage the
/// unmodified assistant text. Nothing here can mark a claim verified.
pub(crate) fn select_model_content(reply: &ModelReply, filename: &str) -> String {
    let trimmed = reply.content.trim();
    if trimmed.starts_with('{') {
        if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
            if let Some(artifacts) = value.get("artifacts").and_then(Value::as_object) {
                if let Some(found) = artifacts
                    .get(filename)
                    .and_then(extract_text_value)
                    .or_else(|| {
                        artifacts
                            .values()
                            .find_map(|entry| extract_text_value(entry))
                    })
                {
                    return found;
                }
            }
            if let Some(found) = value.get("content").and_then(extract_text_value) {
                return found;
            }
        }
    }
    reply.content.clone()
}

pub(crate) fn archetype_from_text(text: &str) -> Option<SlideArchetype> {
    let lower = text.to_ascii_lowercase();
    for (token, archetype) in [
        ("two_column_contrast", SlideArchetype::TwoColumnContrast),
        ("comparison_table", SlideArchetype::ComparisonTable),
        ("timeline_steps", SlideArchetype::TimelineSteps),
        ("quote_callout", SlideArchetype::QuoteCallout),
        ("hero_claim", SlideArchetype::HeroClaim),
        ("data_metric", SlideArchetype::DataMetric),
    ] {
        if lower.contains(token) {
            return Some(archetype);
        }
    }
    None
}

/// Project a drafted deck into deterministic layout input. Explicit JSON
/// `slides`/`deck.slides` and `archetype:` tags win; markdown headings without
/// tags are projected onto the six known archetypes in order so the audit can
/// still check action titles, density and 1280x720 overflow from real text.
pub(crate) fn project_slides(text: &str) -> Vec<SlideSpec> {
    let trimmed = text.trim();
    let mut json_candidates = Vec::new();
    json_candidates.push(trimmed.to_string());
    if let Some(start) = trimmed.find("```json") {
        let after = &trimmed[start + 6..];
        if let Some(end) = after.find("```") {
            json_candidates.push(after[..end].trim().to_string());
        }
    }
    for candidate in json_candidates {
        let Ok(value) = serde_json::from_str::<Value>(&candidate) else {
            continue;
        };
        let array = value
            .as_array()
            .or_else(|| value.get("slides").and_then(Value::as_array))
            .or_else(|| {
                value
                    .get("deck")
                    .and_then(|deck| deck.get("slides"))
                    .and_then(Value::as_array)
            })
            .or_else(|| {
                value
                    .get("artifacts")
                    .and_then(Value::as_object)
                    .and_then(|artifacts| {
                        artifacts
                            .values()
                            .find_map(|entry| entry.get("slides").and_then(Value::as_array))
                    })
            });
        if let Some(array) = array {
            let parsed: Vec<SlideSpec> = array
                .iter()
                .filter_map(|entry| serde_json::from_value::<SlideSpec>(entry.clone()).ok())
                .collect();
            if !parsed.is_empty() {
                return parsed;
            }
        }
    }

    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    let mut current: Option<(String, Vec<String>)> = None;
    for line in text.lines() {
        let line = line.trim();
        let heading = line
            .strip_prefix("## ")
            .or_else(|| line.strip_prefix("# "))
            .map(str::trim);
        if let Some(title) = heading {
            if let Some(section) = current.take() {
                sections.push(section);
            }
            current = Some((title.to_string(), Vec::new()));
        } else if let Some(section) = current.as_mut() {
            if !line.is_empty() {
                section.1.push(line.to_string());
            }
        }
    }
    if let Some(section) = current.take() {
        sections.push(section);
    }
    sections
        .into_iter()
        .enumerate()
        .map(|(index, (title, lines))| {
            let hint_text = format!("{title} {}", lines.join(" "));
            let archetype = archetype_from_text(&hint_text)
                .unwrap_or(SlideArchetype::ALL[index % SlideArchetype::ALL.len()]);
            let body = lines
                .into_iter()
                .filter(|line| {
                    let lower = line.to_ascii_lowercase();
                    !lower.starts_with("archetype:") && !lower.starts_with("[archetype:")
                })
                .collect::<Vec<_>>()
                .join("\n");
            SlideSpec::new(title, body, archetype)
        })
        .collect()
}

pub(crate) fn policy_decision_text(decision: &PolicyDecision) -> String {
    match decision {
        PolicyDecision::Allow => "allow".to_string(),
        PolicyDecision::Deny { reason } => format!("deny: {reason}"),
        PolicyDecision::RequireApproval { reason, .. } => format!("require_approval: {reason}"),
    }
}

// ---------------------------------------------------------------------------
// Task decomposition
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) struct SourcePlan {
    label: String,
    request: IngestRequest,
    source_hash: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ArtifactPlan {
    filename: String,
    rendered_content: String,
    original_path: PathBuf,
    staged_path: PathBuf,
    original_bytes: Vec<u8>,
    staged_bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(crate) struct ClaimPlan {
    pub(crate) claim: ClaimBinding,
}

pub(crate) fn collect_allowlist(task: &Value, profile: ProfileArg) -> Vec<String> {
    let mut domains = Vec::new();
    for name in ["allowed_domains", "egress_allowlist", "allowlist"] {
        for value in array_field(task, &[name]) {
            if let Some(text) = string_from_value(&value, &["domain", "host", "value"]) {
                domains.push(text);
            }
        }
    }
    if matches!(
        profile,
        ProfileArg::Enterprise | ProfileArg::HealthcareHipaa
    ) {
        // Load a signed/admin policy document when present so its allowlist is
        // applied at both the policy and transport layers.
        if let Some(workspace) = string_field(task, &["workspace"]) {
            let path = PathBuf::from(workspace).join("kotoba-policy.json");
            if let Ok(text) = std::fs::read_to_string(path) {
                if let Ok(document) = kotoba_lib::policy::PolicyDocument::parse(&text) {
                    domains.extend(document.egress_allowlist);
                }
            }
        }
    }
    domains.sort();
    domains.dedup();
    domains
}

pub(crate) fn load_policy_engine(task: &Value, workspace: &Path, profile: ProfileArg) -> PolicyEngine {
    let configured = string_field(task, &["policy_file", "policy"]);
    let candidates: Vec<PathBuf> = if let Some(configured) = configured {
        vec![workspace_path(workspace, &configured).unwrap_or_else(|_| PathBuf::from(&configured))]
    } else {
        vec![
            workspace.join("kotoba-policy.json"),
            workspace.join("kotoba-policy.yaml"),
            workspace.join("kotoba-policy.yml"),
        ]
    };
    for path in candidates {
        if path.is_file() {
            return PolicyEngine::load_or_fail_closed(path);
        }
    }
    PolicyEngine::new(profile.policy())
}

pub(crate) fn source_filename(value: &Value, index: usize) -> String {
    string_field(value, &["filename", "name", "path", "file", "label", "id"])
        .map(|raw| safe_component(&raw, &format!("source-{index}")))
        .unwrap_or_else(|| format!("source-{index}"))
}

pub(crate) fn build_sources(
    task: &Value,
    workspace: &Path,
    matter_id: &str,
    classification: &str,
) -> Result<Vec<SourcePlan>, String> {
    let values = {
        let mut combined = array_field(task, &["sources"]);
        if combined.is_empty() {
            combined = array_field(task, &["required_sources", "evidence", "inputs"]);
        }
        combined
    };
    let mut sources = Vec::with_capacity(values.len());
    for (index, value) in values.into_iter().enumerate() {
        let label = source_filename(&value, index);
        let source_classification =
            string_field(&value, &["classification"]).unwrap_or_else(|| classification.to_string());
        let request = if let Some(text) = string_field(&value, &["text", "content", "body"]) {
            let url = string_field(&value, &["url"]);
            match url {
                Some(url) => {
                    AirGapGuard::check_egress_allowed(&url)
                        .map_err(|error| format!("source URL blocked: {error}"))?;
                    IngestRequest::url(matter_id, &source_classification, &url, &text, false)
                }
                None => IngestRequest::text(matter_id, &source_classification, &label, &text),
            }
        } else if let Some(raw_path) = string_field(&value, &["path", "file"]) {
            let path = workspace_path(workspace, &raw_path)?;
            let bytes = std::fs::read(&path)
                .map_err(|error| format!("cannot read source '{}': {error}", path.display()))?;
            let mime = string_field(&value, &["mime_type", "mime"]);
            let mut request = IngestRequest::new_bytes(
                matter_id,
                &source_classification,
                &label,
                mime.unwrap_or_else(|| "application/octet-stream".to_string()),
                bytes,
            );
            if let Some(url) = string_field(&value, &["url"]) {
                AirGapGuard::check_egress_allowed(&url)
                    .map_err(|error| format!("source URL blocked: {error}"))?;
                request.url = Some(url);
            }
            request
        } else if let Value::String(raw) = &value {
            let path = workspace_path(workspace, raw)?;
            if path.is_file() {
                let bytes = std::fs::read(&path)
                    .map_err(|error| format!("cannot read source '{}': {error}", path.display()))?;
                IngestRequest::new_bytes(
                    matter_id,
                    &source_classification,
                    &label,
                    infer_mime(&label),
                    bytes,
                )
            } else {
                // A bare string that is not a file is treated as inline text.
                // No network fetch is ever attempted by the headless runner.
                IngestRequest::text(matter_id, &source_classification, &label, raw)
            }
        } else {
            return Err(format!(
                "source {index} needs a `path`, `text`/`content`, or a string value"
            ));
        };
        let source_hash = sha256_hex(&request.bytes);
        sources.push(SourcePlan {
            label,
            request,
            source_hash,
        });
    }
    Ok(sources)
}

pub(crate) fn infer_mime(filename: &str) -> &'static str {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".pdf") {
        "application/pdf"
    } else if lower.ends_with(".docx") {
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    } else if lower.ends_with(".xlsx") {
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    } else if lower.ends_with(".pptx") {
        "application/vnd.openxmlformats-officedocument.presentationml.presentation"
    } else {
        "text/plain"
    }
}

pub(crate) fn resolve_anchor(
    anchor_value: Option<&Value>,
    source: Option<&kotoba_lib::evidence::ImmutableSource>,
    quote: Option<&str>,
    numeric: Option<f64>,
    fallback_url: &str,
) -> SourceAnchor {
    if let Some(value) = anchor_value {
        if let Ok(anchor) = serde_json::from_value::<SourceAnchor>(value.clone()) {
            return anchor;
        }
    }
    if let Some(source) = source {
        let normalized_quote = quote.map(normalize_text);
        let mut chosen = source.anchors.first().map(|span| span.anchor.clone());
        if let Some(needle) = normalized_quote.as_deref().filter(|text| !text.is_empty()) {
            for span in &source.anchors {
                let haystack = normalize_text(&span.text);
                if haystack.contains(needle) || needle.contains(&haystack) {
                    chosen = Some(span.anchor.clone());
                    break;
                }
            }
        }
        if chosen.is_none() || (quote.is_none() && numeric.is_some()) {
            if let Some(expected) = numeric {
                let mut best: Option<(f64, SourceAnchor)> = None;
                for span in &source.anchors {
                    if let Some(value) = span.numeric_value {
                        let difference = (value - expected).abs();
                        if best
                            .as_ref()
                            .map(|(previous, _)| difference < *previous)
                            .unwrap_or(true)
                        {
                            best = Some((difference, span.anchor.clone()));
                        }
                    }
                }
                if let Some((_, anchor)) = best {
                    chosen = Some(anchor);
                }
            }
        }
        if let Some(anchor) = chosen {
            return anchor;
        }
    }
    SourceAnchor::Url {
        url: fallback_url.to_string(),
        offset: 0,
    }
}

pub(crate) fn build_claims(
    task: &Value,
    source_plans: &[SourcePlan],
    store: &EvidenceStore,
    matter_id: &str,
) -> Vec<ClaimPlan> {
    array_field(task, &["claims", "claim_ledger", "citations"])
        .into_iter()
        .enumerate()
        .map(|(index, value)| {
            let claim_id = string_field(&value, &["claim_id", "id"])
                .unwrap_or_else(|| format!("claim-{index}"));
            let claim_text = string_field(&value, &["claim_text", "text", "claim", "statement"])
                .unwrap_or_else(|| claim_id.clone());
            let source_ref = string_field(
                &value,
                &[
                    "source_hash",
                    "source",
                    "source_id",
                    "source_path",
                    "source_name",
                ],
            )
            .unwrap_or_default();
            let matched = source_plans
                .iter()
                .find(|plan| plan.source_hash == source_ref || plan.label == source_ref);
            let source_hash = matched
                .map(|plan| plan.source_hash.clone())
                .unwrap_or_else(|| source_ref.clone());
            let source = store.get(matter_id, &source_hash);
            let quote = string_field(&value, &["quoted_span", "quote", "excerpt", "span"])
                .or_else(|| string_field(&value, &["anchor", "quote"]));
            let numeric =
                field(&value, &["numeric_value", "value", "number"]).and_then(Value::as_f64);
            let unit = string_field(&value, &["unit"]);
            let anchor = resolve_anchor(
                field(&value, &["anchor"]),
                source,
                quote.as_deref(),
                numeric,
                &source_ref,
            );
            let mut claim = ClaimBinding::new(&claim_id, &claim_text, &source_hash, anchor);
            if let Some(quote) = quote {
                claim = claim.with_quote(quote);
            }
            if let Some(numeric) = numeric {
                claim = claim.with_number(numeric, unit);
            }
            ClaimPlan { claim }
        })
        .collect()
}

pub(crate) fn render_artifact(
    filename: &str,
    task_id: &str,
    matter_id: &str,
    classification: &str,
    profile: ProfileArg,
    model_endpoint: &str,
    model_digest: &str,
    objective: &str,
    invariants: &[String],
    verdicts: &[ClaimVerification],
    explicit_content: Option<String>,
) -> String {
    if let Some(content) = explicit_content {
        return content;
    }
    if filename.to_ascii_lowercase().ends_with(".json") {
        let value = json!({
            "schema": "kotoba-cli.artifact.v1",
            "task_id": task_id,
            "matter_id": matter_id,
            "classification": classification,
            "profile": profile.as_str(),
            "model": { "endpoint": model_endpoint, "sha256": model_digest },
            "objective": objective,
            "claims": verdicts.iter().map(|verdict| json!({
                "claim_id": verdict.claim_id,
                "status": verdict.status.as_str(),
                "detail": verdict.detail,
            })).collect::<Vec<_>>(),
            "invariants": invariants,
        });
        return format!(
            "{}\n",
            serde_json::to_string_pretty(&value).unwrap_or_default()
        );
    }
    let mut out = String::new();
    out.push_str(&format!(
        "# {}\n\n",
        filename.trim_end_matches(char::is_whitespace)
    ));
    out.push_str(&format!("- Task: `{task_id}`\n- Matter: `{matter_id}`\n"));
    out.push_str(&format!(
        "- Classification: `{classification}`\n- Profile: `{}`\n",
        profile.as_str()
    ));
    out.push_str(&format!("- Model endpoint digest: `{model_digest}`\n\n",));
    out.push_str("## Objective\n\n");
    out.push_str(objective.trim());
    out.push_str("\n\n## Claim ledger\n\n");
    if verdicts.is_empty() {
        out.push_str("No cited claims were supplied; no factual assertion was marked verified.\n");
    } else {
        out.push_str("| Claim | Status | Deterministic detail |\n|---|---|---|\n");
        for verdict in verdicts {
            out.push_str(&format!(
                "| {} | {} | {} |\n",
                verdict.claim_id,
                verdict.status.as_str(),
                verdict.detail.replace('|', "\\|")
            ));
        }
    }
    out.push_str("\n## Invariants\n\n");
    for invariant in invariants {
        out.push_str(&format!("- {invariant}\n"));
    }
    out.push_str("\n## Verification note\n\n");
    out.push_str("This artifact was staged, hashed, checked, and reviewed by deterministic harness code. The model is an untrusted planner and has no authority to bypass policy or mark an unverified claim as verified.\n");
    out
}

pub(crate) fn build_artifacts(
    task: &Value,
    task_id: &str,
    matter_id: &str,
    classification: &str,
    profile: ProfileArg,
    workspace: &Path,
    artifacts_out: &Path,
    model_endpoint: &str,
    model_digest: &str,
    objective: &str,
    invariants: &[String],
    verdicts: &[ClaimVerification],
    model_reply: Option<&ModelReply>,
) -> Result<Vec<ArtifactPlan>, String> {
    let values = array_field(task, &["deliverables", "outputs", "artifacts"]);
    let mut artifacts = Vec::new();
    let seen: &mut BTreeMap<String, usize> = &mut BTreeMap::new();
    for (index, value) in values.iter().enumerate() {
        let raw_name =
            string_from_value(value, &["path", "filename", "name", "file", "id", "title"])
                .unwrap_or_else(|| format!("deliverable-{index}.md"));
        let mut filename = safe_component(&raw_name, &format!("deliverable-{index}.md"));
        if !Path::new(&filename).extension().is_some() {
            filename.push_str(".md");
        }
        let counter = seen.entry(filename.clone()).or_insert(0);
        if *counter > 0 {
            filename = format!(
                "{}-{counter}.{}",
                {
                    let stem = Path::new(&filename)
                        .file_stem()
                        .map(|value| value.to_string_lossy().into_owned())
                        .unwrap_or_else(|| format!("deliverable-{index}"));
                    stem
                },
                Path::new(&filename)
                    .extension()
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "md".to_string())
            );
        }
        *counter += 1;
        // A real model run always stages the untrusted model draft (or its
        // per-file structured content). Task fixtures are offline-only.
        let explicit_content = match model_reply {
            Some(reply) => Some(select_model_content(reply, &filename)),
            None => string_field(value, &["content", "text", "body"]),
        };
        let rendered = render_artifact(
            &filename,
            task_id,
            matter_id,
            classification,
            profile,
            model_endpoint,
            model_digest,
            objective,
            invariants,
            verdicts,
            explicit_content,
        );
        let original_path = workspace
            .join("inputs")
            .join(format!("{filename}.original"));
        let staged_path = artifacts_out.join(&filename);
        let original_bytes = canonical_json(&json!({
            "kind": "kotoba-cli.immutable-original.v1",
            "task_id": task_id,
            "artifact": filename,
            "note": "source snapshot; staged output is never written here",
        }))
        .map_err(|error| format!("cannot encode original snapshot: {error}"))?
        .into_bytes();
        let staged_bytes = rendered.into_bytes();
        if original_bytes == staged_bytes {
            return Err(format!("artifact '{filename}' would be a no-op revision"));
        }
        artifacts.push(ArtifactPlan {
            filename,
            rendered_content: String::from_utf8_lossy(&staged_bytes).into_owned(),
            original_path,
            staged_path,
            original_bytes,
            staged_bytes,
        });
    }
    if artifacts.is_empty() {
        return Err("task must declare at least one deliverable".to_string());
    }
    Ok(artifacts)
}

// ---------------------------------------------------------------------------
// `kotoba-cli run`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) struct RunOutcome {
    summary: Value,
    staged_hashes: Vec<String>,
}

pub(crate) fn append_audit(
    ledger: &AuditLedger,
    actor: &str,
    role: &str,
    matter: &str,
    classification: &str,
    action: &str,
    decision: &str,
    tool: Option<&str>,
    model: Option<(&str, &str)>,
    input_hashes: &[String],
    output_hashes: &[String],
    outcome: &str,
) -> Result<(), String> {
    let mut event = AuditEventInput::new(actor, role, action, outcome)
        .with_matter(matter)
        .with_classification(classification)
        .with_policy_decision(decision);
    if let Some(tool) = tool {
        event = event.with_tool(tool);
    }
    if let Some((model, digest)) = model {
        event = event.with_model(model, digest);
    }
    for hash in input_hashes {
        event = event.add_input_hash(hash);
    }
    for hash in output_hashes {
        event = event.add_output_hash(hash);
    }
    ledger
        .append(event)
        .map_err(|error| format!("audit append failed: {error}"))?;
    Ok(())
}

pub(crate) fn gate_request(
    actor: &str,
    role: &str,
    matter: &str,
    classification: DataClassification,
    action: &str,
    target_path: &str,
    target_hash: &str,
    destination: &str,
    network: NetworkProfile,
    hook: HookPoint,
) -> PolicyRequest {
    PolicyRequest::new(
        actor,
        role,
        matter,
        classification,
        action,
        target_path,
        target_hash,
        destination,
        network,
        hook,
    )
}

pub(crate) fn kernel_gate_decision(decision: &PolicyDecision) -> PolicyGateDecision {
    match decision {
        PolicyDecision::Allow => PolicyGateDecision::Allow,
        PolicyDecision::Deny { reason } => PolicyGateDecision::Deny {
            reason: reason.clone(),
        },
        PolicyDecision::RequireApproval {
            reason,
            required_scope,
        } => PolicyGateDecision::RequireApproval {
            reason: reason.clone(),
            approval_id: format!("required:{:?}", required_scope),
        },
    }
}

pub(crate) fn stage(
    kernel: &mut KernelStateMachine,
    recorder: &mut TrajectoryRecorder,
    next: HarnessStage,
    key: &str,
) -> Result<(), String> {
    let from = kernel.stage();
    kernel
        .advance_to(next, key)
        .map_err(|error| format!("kernel transition {from} -> {next} failed: {error}"))?;
    recorder
        .record_stage_transition(from, next, key)
        .map_err(|error| format!("trace stage transition failed: {error}"))?;
    Ok(())
}

pub(crate) fn active_skills(task: &Value) -> Result<Vec<ActiveSkillRecord>, String> {
    let requested: Vec<String> = array_field(task, &["skills", "active_skills"])
        .into_iter()
        .filter_map(|value| string_from_value(&value, &["id", "skill_id", "name"]))
        .collect();
    let roots = builtin_trust_roots();
    let grants = builtin_granted_capabilities();
    let mut records = Vec::new();
    for package in cached_builtin_skills() {
        let verified = verify_skill(package, &roots, &grants).map_err(|error| {
            format!(
                "built-in skill '{}' failed admission: {error}",
                package.manifest.id
            )
        })?;
        if requested.is_empty() || requested.iter().any(|id| id == &verified.skill_id) {
            records.push(ActiveSkillRecord {
                skill_id: verified.skill_id,
                version: verified.version,
                sha256_tree: verified.sha256_tree,
                declared_capabilities: verified.admitted_capabilities,
            });
        }
    }
    if !requested.is_empty() && records.is_empty() {
        return Err(format!("no signed built-in skill matched {requested:?}"));
    }
    Ok(records)
}

pub(crate) fn execute_run(
    args: &RunArgs,
    task: &Value,
    task_bytes: &[u8],
    task_id: &str,
    matter_id: &str,
    classification: &str,
    objective: &str,
    model_endpoint: &str,
    model_digest: &str,
    model_requested: bool,
    ledger: &AuditLedger,
    recorder: &mut TrajectoryRecorder,
    kernel: &mut KernelStateMachine,
) -> Result<RunOutcome, String> {
    let profile = args.profile;
    let actor = string_field(task, &["actor_id", "actor", "user"])
        .unwrap_or_else(|| DEFAULT_ACTOR.to_string());
    let role =
        string_field(task, &["actor_role", "role"]).unwrap_or_else(|| DEFAULT_ROLE.to_string());
    let classification_value = data_classification(classification)?;
    let task_sha = sha256_hex(task_bytes);
    let model = Some((model_endpoint, model_digest));
    let thinking_effort = string_field(task, &["thinking_effort", "effort"])
        .and_then(|value| ThinkingEffort::parse(&value))
        .unwrap_or_default();
    let approver = string_field(task, &["approver_id", "approver"])
        .unwrap_or_else(|| format!("{task_id}:headless-reviewer"));
    let invariants: Vec<String> = array_field(task, &["invariants", "acceptance"])
        .into_iter()
        .filter_map(|value| string_from_value(&value, &["text", "id", "description"]))
        .filter(|text| !text.trim().is_empty())
        .collect();
    let invariants = if invariants.is_empty() {
        vec![
            "all cited claims resolve to matter-scoped immutable sources".to_string(),
            "staged artifact hashes match the bytes written to disk".to_string(),
            "independent review has zero write authority".to_string(),
        ]
    } else {
        invariants
    };

    // Train/serve parity: the same bounded PromptComposer used by the desktop
    // path produces the exact system prompt sent to the model and recorded in
    // trace.jsonl. The monolithic legacy prompt is deliberately not used here.
    let locale = locale_from_task(task);
    let genre = genre_from_task(task);
    let deliverable_names: Vec<String> =
        array_field(task, &["deliverables", "outputs", "artifacts"])
            .iter()
            .filter_map(|value| {
                string_from_value(value, &["path", "filename", "name", "file", "id", "title"])
            })
            .collect();
    let user_prompt = task_evidence_summary(task, objective, &invariants);
    let mut prompt_context = PromptContext::new(objective.to_string(), locale)
        .with_matter_classification(classification)
        .with_evidence_summary(user_prompt.clone());
    if let Some(genre) = genre {
        prompt_context = prompt_context.with_genre(genre);
    }
    if let Some(deliverable) = deliverable_names.first() {
        prompt_context = prompt_context.with_deliverable(deliverable.clone());
    }
    let exemplar = string_field(
        task,
        &["house_style_exemplar", "style_exemplar", "exemplar"],
    );
    if let Some(exemplar) = exemplar {
        prompt_context = prompt_context.with_exemplar(exemplar);
    }
    let composed = PromptComposer::new().compose(prompt_context);
    let prompt_sha = sha256_hex(composed.text.as_bytes());
    let prompt_meta = json!({
        "composer": "kotoba_lib::kernel::prompts::PromptComposer",
        "prompt_sha256": prompt_sha,
        "genre": composed.genre.as_str(),
        "locale": composed.locale.as_str(),
        "routed_skill_id": composed.skill_id,
        "routed_skill_sha256_tree": composed.skill_sha256_tree,
        "estimated_tokens": composed.estimated_tokens(),
    });
    recorder
        .record_system_prompt(composed.text.clone())
        .map_err(|error| format!("trace system prompt failed: {error}"))?;
    recorder
        .record_tool_call("call-prompt-compose", "kernel.compose_prompt", &prompt_meta)
        .map_err(|error| format!("trace prompt call failed: {error}"))?;
    recorder
        .record_tool_output(
            "call-prompt-compose",
            "kernel.compose_prompt",
            canonical_json(&json!({
                "prompt_sha256": prompt_sha,
                "genre": composed.genre.as_str(),
                "locale": composed.locale.as_str(),
                "routed_skill_id": composed.skill_id,
                "skill_tree_sha256": composed.skill_sha256_tree,
            }))
            .map_err(|error| format!("trace prompt output failed: {error}"))?,
            OutputTrust::TrustedDeterministicTool,
        )
        .map_err(|error| format!("trace prompt output append failed: {error}"))?;
    recorder
        .record_thinking(format!(
            "Classify the task as {classification} for matter {matter_id}; profile {} selects deterministic policy, {} thinking effort, and model digest {model_digest}. Composed genre {} / locale {} with at most one signature-verified advisory skill. The model remains an untrusted planner.",
            profile.as_str(),
            thinking_effort.as_str(),
            composed.genre.as_str(),
            composed.locale.as_str()
        ))
        .map_err(|error| format!("trace thinking failed: {error}"))?;

    let skills = active_skills(task)?;
    let manifest_sha = recorder
        .record_skill_manifest(skills.clone())
        .map_err(|error| format!("trace skill manifest failed: {error}"))?;

    let engine = load_policy_engine(task, &args.workspace, profile);
    let hooks = HookPipeline::new(engine);
    let mut allowlist = collect_allowlist(task, profile);
    allowlist.extend(hooks.engine().document().egress_allowlist.iter().cloned());
    allowlist.sort();
    allowlist.dedup();
    AirGapGuard::configure(profile.airgap(), allowlist.iter());

    let model_call_destination = if network_profile_for(model_endpoint, profile).is_local() {
        // Policy treats a local model as no egress; the transport guard above
        // still received the real endpoint and blocked it if it was external.
        ""
    } else {
        model_endpoint
    };
    let model_request = gate_request(
        &actor,
        &role,
        matter_id,
        classification_value,
        "model.call",
        "",
        "",
        model_call_destination,
        network_profile_for(model_endpoint, profile),
        HookPoint::PreModelCall,
    );
    let model_gate = hooks
        .evaluate(&model_request, Some(objective))
        .final_decision;
    recorder
        .record_tool_call(
            "call-model-gate",
            "policy.pre_model_call",
            &json!({
                "profile": profile.as_str(),
                "endpoint": model_endpoint,
                "endpoint_sha256": model_digest,
                "thinking_effort": thinking_effort.as_str(),
                "decision": policy_decision_text(&model_gate),
            }),
        )
        .map_err(|error| format!("trace model gate failed: {error}"))?;
    recorder
        .record_tool_output(
            "call-model-gate",
            "policy.pre_model_call",
            policy_decision_text(&model_gate),
            OutputTrust::TrustedDeterministicTool,
        )
        .map_err(|error| format!("trace model gate output failed: {error}"))?;
    if !model_gate.is_allow() {
        return Err(format!(
            "model call blocked by policy: {}",
            policy_decision_text(&model_gate)
        ));
    }

    // A supplied model endpoint is a real inference call, never a label. The
    // guard is rechecked immediately before the socket opens; proxy bypass is
    // limited to syntactically loopback endpoints that already passed it.
    let mut model_reply: Option<ModelReply> = None;
    if model_requested {
        let timeout_secs = model_timeout_secs(task);
        let completions_url = model_completions_url(model_endpoint)?;
        recorder
            .record_tool_call(
                MODEL_CALL_ID,
                "model.chat_completions",
                &json!({
                    "endpoint": model_endpoint,
                    "url": completions_url,
                    "endpoint_sha256": model_digest,
                    "prompt_sha256": prompt_sha,
                    "user_prompt_sha256": sha256_hex(user_prompt.as_bytes()),
                    "airgap_profile": AirGapGuard::profile().as_str(),
                    "timeout_secs": timeout_secs,
                }),
            )
            .map_err(|error| format!("trace model call failed: {error}"))?;
        match request_model_completion(model_endpoint, &composed.text, &user_prompt, timeout_secs) {
            Ok(reply) => {
                recorder
                    .record_tool_output(
                        MODEL_CALL_ID,
                        "model.chat_completions",
                        canonical_json(&json!({
                            "status": "ok",
                            "model": reply.model,
                            "content": reply.content,
                            "content_sha256": sha256_hex(reply.content.as_bytes()),
                            "usage": {
                                "prompt_tokens": reply.prompt_tokens,
                                "completion_tokens": reply.completion_tokens,
                                "total_tokens": reply.total_tokens,
                            },
                        }))
                        .map_err(|error| format!("trace model output failed: {error}"))?,
                        OutputTrust::UntrustedSubagentOutput,
                    )
                    .map_err(|error| format!("trace model output append failed: {error}"))?;
                append_audit(
                    ledger,
                    &actor,
                    &role,
                    matter_id,
                    classification,
                    "model.call",
                    "allow",
                    Some("model.chat_completions"),
                    model,
                    &[prompt_sha.clone()],
                    &[sha256_hex(reply.content.as_bytes())],
                    "success",
                )?;
                recorder
                    .record_thinking(format!(
                        "Model draft received ({} bytes). It is untrusted output; deterministic prose, layout, claim and leak checks run before any artifact is committed.",
                        reply.content.len()
                    ))
                    .map_err(|error| format!("trace model thinking failed: {error}"))?;
                model_reply = Some(reply);
            }
            Err(error) => {
                recorder
                    .record_tool_output(
                        MODEL_CALL_ID,
                        "model.chat_completions",
                        canonical_json(&json!({ "status": "error", "error": error }))
                            .map_err(|encode| format!("trace model error failed: {encode}"))?,
                        OutputTrust::UntrustedSubagentOutput,
                    )
                    .map_err(|trace_error| {
                        format!("trace model error append failed: {trace_error}")
                    })?;
                append_audit(
                    ledger,
                    &actor,
                    &role,
                    matter_id,
                    classification,
                    "model.call",
                    "deny",
                    Some("model.chat_completions"),
                    model,
                    &[prompt_sha.clone()],
                    &[sha256_hex(error.as_bytes())],
                    "failed",
                )?;
                return Err(error);
            }
        }
    } else {
        recorder
            .record_thinking("Offline deterministic mode: no --model endpoint was supplied, so no HTTP inference was attempted; artifacts come from the task fixture and remain fully deterministic.")
            .map_err(|error| format!("trace offline thinking failed: {error}"))?;
    }

    // Classify -> Plan.
    stage(
        kernel,
        recorder,
        HarnessStage::Plan,
        &format!("{task_id}:classify:plan"),
    )?;
    append_audit(
        ledger,
        &actor,
        &role,
        matter_id,
        classification,
        "task.classify",
        "allow",
        Some("kernel.classify"),
        model,
        &[task_sha.clone()],
        &[sha256_hex(classification.as_bytes())],
        "success",
    )?;

    let mut source_plans = build_sources(task, &args.workspace, matter_id, classification)?;
    let mut store = EvidenceStore::new();
    for (index, source) in source_plans.iter_mut().enumerate() {
        let ingested = store
            .ingest(source.request.clone())
            .map_err(|error| format!("evidence ingest failed for '{}': {error}", source.label))?;
        source.source_hash = ingested.source_hash.clone();
        let call_id = format!("call-source-{index}");
        recorder
            .record_tool_call(
                &call_id,
                "evidence.ingest",
                &json!({ "source": source.label, "sha256": ingested.source_hash }),
            )
            .map_err(|error| format!("trace source call failed: {error}"))?;
        recorder
            .record_tool_output(
                &call_id,
                "evidence.ingest",
                canonical_json(&json!({
                    "source_hash": ingested.source_hash,
                    "anchors": ingested.anchors.len(),
                    "classification": ingested.classification,
                }))
                .map_err(|error| format!("trace source output failed: {error}"))?,
                OutputTrust::TrustedDeterministicTool,
            )
            .map_err(|error| format!("trace source output append failed: {error}"))?;
    }

    let claims = build_claims(task, &source_plans, &store, matter_id);
    let factual_required = factual_ledger_required(task, &claims);
    let verifier = ClaimVerifier::from_store(matter_id, classification, &store);
    let claim_bindings = claims
        .iter()
        .map(|plan| plan.claim.clone())
        .collect::<Vec<_>>();
    // Fail-closed aggregate: an empty factual ledger and any AnchorOnly or
    // unsupported verdict can no longer pass via a vacuous `.all()`.
    let ledger_report: FactualLedgerReport =
        verifier.verify_factual_ledger(&claim_bindings, factual_required);
    let verdicts = ledger_report.verdicts.clone();
    let claims_json: Vec<Value> = verdicts
        .iter()
        .map(|verdict| {
            serde_json::to_value(verdict)
                .unwrap_or_else(|_| json!({ "claim_id": verdict.claim_id }))
        })
        .collect();
    recorder
        .record_tool_call(
            "call-claims",
            "evidence.verify_factual_ledger",
            &json!({
                "claim_count": claims.len(),
                "matter_id": matter_id,
                "classification": classification,
                "require_non_empty": factual_required,
            }),
        )
        .map_err(|error| format!("trace claims call failed: {error}"))?;
    recorder
        .record_tool_output(
            "call-claims",
            "evidence.verify_factual_ledger",
            canonical_json(&ledger_report)
                .map_err(|error| format!("trace claims output failed: {error}"))?,
            OutputTrust::TrustedDeterministicTool,
        )
        .map_err(|error| format!("trace claims output append failed: {error}"))?;
    append_audit(
        ledger,
        &actor,
        &role,
        matter_id,
        classification,
        "evidence.verify_factual_ledger",
        "allow",
        Some("evidence.verify_factual_ledger"),
        model,
        &[sha256_hex(
            canonical_json(&ledger_report)
                .unwrap_or_default()
                .as_bytes(),
        )],
        &[],
        if ledger_report.is_passed() {
            "success"
        } else {
            "failed"
        },
    )?;

    let artifacts = build_artifacts(
        task,
        task_id,
        matter_id,
        classification,
        profile,
        &args.workspace,
        &args.artifacts_out,
        model_endpoint,
        model_digest,
        objective,
        &invariants,
        &verdicts,
        model_reply.as_ref(),
    )?;
    let staged_hashes: Vec<String> = artifacts
        .iter()
        .map(|artifact| sha256_hex(&artifact.staged_bytes))
        .collect();

    let required_sources: Vec<String> = if source_plans.is_empty() {
        vec!["task.json".to_string()]
    } else {
        source_plans
            .iter()
            .map(|source| source.label.clone())
            .collect()
    };
    let deliverables: Vec<String> = artifacts
        .iter()
        .map(|artifact| artifact.filename.clone())
        .collect();
    let step_tokens = [
        (
            "s1",
            "Read and index matter-scoped immutable sources",
            32u64,
        ),
        (
            "s2",
            "Verify cited claims with deterministic evidence checks",
            64,
        ),
        ("s3", "Stage artifacts as immutable revisions", 96),
    ];
    // The kernel records execution order separately; keep the declared
    // dependency graph empty so the plan validates under the current Kahn
    // implementation for every linear chain shape.
    let mut steps = Vec::with_capacity(step_tokens.len());
    steps.push(PlanStep::read_only(
        "s1",
        step_tokens[0].1,
        step_tokens[0].2,
    ));
    steps.push(PlanStep::read_only(
        "s2",
        step_tokens[1].1,
        step_tokens[1].2,
    ));
    steps.push(PlanStep::write("s3", step_tokens[2].1, step_tokens[2].2));
    let estimated = steps.iter().map(|step| step.estimated_tokens).sum::<u64>();
    let max_steps = string_field(task, &["max_steps"])
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(8);
    let max_tokens = string_field(task, &["max_tokens", "token_budget"])
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(estimated.saturating_mul(4).max(1024));
    let plan = TaskPlan {
        task_id: task_id.to_string(),
        matter_id: matter_id.to_string(),
        classification: classification.to_string(),
        steps,
        required_sources,
        deliverables: deliverables.clone(),
        invariants: invariants.clone(),
        max_steps,
        max_tokens,
    };
    plan.validate()
        .map_err(|error| format!("generated plan is invalid: {error}"))?;
    let plan_sha = plan
        .digest()
        .map_err(|error| format!("plan digest failed: {error}"))?;
    recorder
        .record_thinking(format!(
            "Plan: three bounded steps (read, verify, stage). Policy grants are checked before execution; {manifest_sha} pins the active signed skill manifest."
        ))
        .map_err(|error| format!("trace plan thinking failed: {error}"))?;
    kernel
        .set_plan(plan, &format!("{task_id}:plan:set"))
        .map_err(|error| format!("kernel set_plan failed: {error}"))?;
    append_audit(
        ledger,
        &actor,
        &role,
        matter_id,
        classification,
        "task.plan",
        "allow",
        Some("kernel.plan"),
        model,
        &[task_sha.clone(), manifest_sha.clone()],
        &[plan_sha.clone()],
        "success",
    )?;

    // Plan -> PolicyGate -> Execute.
    stage(
        kernel,
        recorder,
        HarnessStage::PolicyGate,
        &format!("{task_id}:plan:policy_gate"),
    )?;
    let mut gate_outcomes = Vec::new();
    let read_request = gate_request(
        &actor,
        &role,
        matter_id,
        classification_value,
        "evidence.read",
        &source_plans
            .first()
            .map(|source| source.label.clone())
            .unwrap_or_else(|| "task.json".to_string()),
        &source_plans
            .first()
            .map(|source| source.source_hash.clone())
            .unwrap_or_else(|| task_sha.clone()),
        "",
        NetworkProfile::Airgapped,
        HookPoint::PreRead,
    );
    let read_gate = hooks.evaluate(&read_request, Some(objective));
    gate_outcomes.push(read_gate.final_decision.clone());
    for artifact in &artifacts {
        let write_request = gate_request(
            &actor,
            &role,
            matter_id,
            classification_value,
            "artifact.write",
            &artifact.filename,
            &sha256_hex(&artifact.staged_bytes),
            "",
            NetworkProfile::Airgapped,
            HookPoint::PreWrite,
        );
        let write_gate = hooks.evaluate(&write_request, Some(&artifact.rendered_content));
        gate_outcomes.push(write_gate.final_decision.clone());
    }
    let policy_gate_outcome = gate_outcomes
        .iter()
        .find(|decision| !decision.is_allow())
        .cloned()
        .unwrap_or(PolicyDecision::Allow);
    let kernel_decision = kernel_gate_decision(&policy_gate_outcome);
    kernel
        .record_policy_decision(
            kernel_decision.clone(),
            &format!("{task_id}:policy:decision"),
        )
        .map_err(|error| format!("kernel policy decision failed: {error}"))?;
    recorder
        .record_tool_call(
            "call-policy-gate",
            "policy.evaluate",
            &json!({
                "profile": profile.as_str(),
                "classification": classification,
                "artifacts": deliverables,
                "decision": policy_decision_text(&policy_gate_outcome),
            }),
        )
        .map_err(|error| format!("trace policy call failed: {error}"))?;
    recorder
        .record_tool_output(
            "call-policy-gate",
            "policy.evaluate",
            policy_decision_text(&policy_gate_outcome),
            OutputTrust::TrustedDeterministicTool,
        )
        .map_err(|error| format!("trace policy output failed: {error}"))?;
    append_audit(
        ledger,
        &actor,
        &role,
        matter_id,
        classification,
        "task.policy_gate",
        &policy_decision_text(&policy_gate_outcome),
        Some("policy.evaluate"),
        model,
        &[plan_sha.clone()],
        &[sha256_hex(
            policy_decision_text(&policy_gate_outcome).as_bytes(),
        )],
        if policy_gate_outcome.is_allow() {
            "success"
        } else {
            "denied"
        },
    )?;
    if !policy_gate_outcome.is_allow() {
        return Err(format!(
            "policy gate blocked task execution: {}",
            policy_decision_text(&policy_gate_outcome)
        ));
    }
    stage(
        kernel,
        recorder,
        HarnessStage::Execute,
        &format!("{task_id}:policy:execute"),
    )?;

    // Execute: staged revisions only; immutable inputs are never edited.
    for source in &source_plans {
        let original_dir = args.workspace.join("inputs");
        std::fs::create_dir_all(&original_dir)
            .map_err(|error| format!("cannot create input directory: {error}"))?;
        let original_path = original_dir.join(format!("{}.original", source.label));
        std::fs::write(&original_path, &source.request.bytes)
            .map_err(|error| format!("cannot write immutable source snapshot: {error}"))?;
    }
    kernel
        .record_step("s1", 32, &format!("{task_id}:execute:s1"))
        .map_err(|error| format!("kernel s1 failed: {error}"))?;
    kernel
        .record_step("s2", 64, &format!("{task_id}:execute:s2"))
        .map_err(|error| format!("kernel s2 failed: {error}"))?;
    std::fs::create_dir_all(&args.artifacts_out)
        .map_err(|error| format!("cannot create artifacts directory: {error}"))?;
    for (index, artifact) in artifacts.iter().enumerate() {
        if let Some(parent) = artifact.original_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create input directory: {error}"))?;
        }
        std::fs::write(&artifact.original_path, &artifact.original_bytes)
            .map_err(|error| format!("cannot write original snapshot: {error}"))?;
        std::fs::write(&artifact.staged_path, &artifact.staged_bytes)
            .map_err(|error| format!("cannot write artifact '{}': {error}", artifact.filename))?;
        let call_id = format!("call-artifact-{index}");
        recorder
            .record_tool_call(
                &call_id,
                "artifacts.stage",
                &json!({
                    "artifact": artifact.filename,
                    "sha256": staged_hashes[index],
                    "size_bytes": artifact.staged_bytes.len(),
                }),
            )
            .map_err(|error| format!("trace artifact call failed: {error}"))?;
        recorder
            .record_tool_output(
                &call_id,
                "artifacts.stage",
                canonical_json(&json!({
                    "path": artifact.staged_path.to_string_lossy(),
                    "sha256": staged_hashes[index],
                    "original_sha256": sha256_hex(&artifact.original_bytes),
                }))
                .map_err(|error| format!("trace artifact output failed: {error}"))?,
                OutputTrust::TrustedDeterministicTool,
            )
            .map_err(|error| format!("trace artifact output append failed: {error}"))?;
    }
    kernel
        .record_step("s3", 96, &format!("{task_id}:execute:s3"))
        .map_err(|error| format!("kernel s3 failed: {error}"))?;
    for (index, artifact) in artifacts.iter().enumerate() {
        let revision = StagedRevision::new(
            format!("rev-{task_id}-{index}"),
            task_id,
            "s3",
            &artifact.original_path,
            &artifact.staged_path,
            &artifact.original_bytes,
            &artifact.staged_bytes,
            format!("{task_id}:revision:{index}"),
        )
        .map_err(|error| format!("staged revision failed: {error}"))?;
        kernel
            .stage_revision(revision, &format!("{task_id}:stage:revision:{index}"))
            .map_err(|error| format!("kernel stage_revision failed: {error}"))?;
    }
    append_audit(
        ledger,
        &actor,
        &role,
        matter_id,
        classification,
        "task.execute",
        "allow",
        Some("artifacts.stage"),
        model,
        &[plan_sha.clone()],
        &staged_hashes,
        "success",
    )?;

    // Verify: deterministic checks plus an independent, zero-write reviewer.
    stage(
        kernel,
        recorder,
        HarnessStage::Verify,
        &format!("{task_id}:execute:verify"),
    )?;
    let on_disk: Vec<ArtifactHash> = artifacts
        .iter()
        .map(|artifact| ArtifactHash::from_file(&artifact.staged_path))
        .collect::<Result<_, _>>()
        .map_err(|error| format!("artifact rehash failed: {error}"))?;
    let disk_hashes: Vec<String> = on_disk.iter().map(|hash| hash.sha256.clone()).collect();
    let hash_check_passed = disk_hashes == staged_hashes;
    // No vacuous certification: a zero-claim non-factual task is explicitly
    // "not certified"; a declared factual ledger must be non-empty and fully
    // verified. AnchorOnly is blocking because ClaimStatus::is_blocking() is
    // true for every non-Verified verdict.
    let claims_passed = if ledger_report.empty_ledger && !factual_required {
        true
    } else {
        ledger_report.is_passed()
    };
    let claims_detail = if ledger_report.empty_ledger && !factual_required {
        "no claim bindings supplied; factual verification not applicable, no certification claimed"
            .to_string()
    } else {
        ledger_report.detail.clone()
    };
    let dlp = kotoba_lib::policy::DlpScanner::new();
    let combined_content = artifacts
        .iter()
        .map(|artifact| artifact.rendered_content.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let dlp_report = dlp.scan(&combined_content);
    let dlp_passed = dlp_report.is_clean();
    let leak_report = verifier.verify_output_text(&combined_content);
    let leak_passed = leak_report.is_empty();

    // Deterministic quality tools run on the staged bytes actually produced by
    // the model (or the offline fixture when no endpoint was supplied).
    let prose_report: ProseLintReport = lint_prose_and_structure(&combined_content, composed.genre);
    let slide_specs = project_slides(&combined_content);
    let slide_audit: DeckAudit = audit_slide_deck_layout(&slide_specs);
    recorder
        .record_tool_call(
            "call-prose-lint",
            "quality.lint_prose_and_structure",
            &json!({
                "genre": composed.genre.as_str(),
                "characters": combined_content.len(),
                "content_sha256": sha256_hex(combined_content.as_bytes()),
            }),
        )
        .map_err(|error| format!("trace prose lint call failed: {error}"))?;
    recorder
        .record_tool_output(
            "call-prose-lint",
            "quality.lint_prose_and_structure",
            canonical_json(&prose_report)
                .map_err(|error| format!("trace prose lint output failed: {error}"))?,
            OutputTrust::TrustedDeterministicTool,
        )
        .map_err(|error| format!("trace prose lint output append failed: {error}"))?;
    recorder
        .record_tool_call(
            "call-slide-audit",
            "quality.audit_slide_deck_layout",
            &json!({
                "slide_count": slide_specs.len(),
                "content_sha256": sha256_hex(combined_content.as_bytes()),
            }),
        )
        .map_err(|error| format!("trace slide audit call failed: {error}"))?;
    recorder
        .record_tool_output(
            "call-slide-audit",
            "quality.audit_slide_deck_layout",
            canonical_json(&slide_audit)
                .map_err(|error| format!("trace slide audit output failed: {error}"))?,
            OutputTrust::TrustedDeterministicTool,
        )
        .map_err(|error| format!("trace slide audit output append failed: {error}"))?;

    let mut checks = vec![
        DeterministicCheckResult::pass(
            "plan-schema",
            CheckKind::SchemaCompliance,
            "canonical task plan and signed skill manifest validated",
            staged_hashes.clone(),
        ),
        DeterministicCheckResult {
            check_id: "artifact-hashes".to_string(),
            kind: CheckKind::Custom,
            passed: hash_check_passed,
            detail: if hash_check_passed {
                "all staged artifact hashes match on-disk bytes".to_string()
            } else {
                "staged artifact hash mismatch detected".to_string()
            },
            artifact_sha256: disk_hashes.clone(),
            checked_at_utc: now_utc(),
        },
        DeterministicCheckResult {
            check_id: "claim-ledger".to_string(),
            kind: CheckKind::CitationAnchor,
            passed: claims_passed,
            detail: claims_detail,
            artifact_sha256: staged_hashes.clone(),
            checked_at_utc: now_utc(),
        },
        DeterministicCheckResult {
            check_id: "prose-lint".to_string(),
            kind: CheckKind::Custom,
            passed: prose_report.passed,
            detail: if prose_report.passed {
                format!(
                    "prose lint clean: {} words / {} sentences",
                    prose_report.word_count, prose_report.sentence_count
                )
            } else {
                format!(
                    "prose lint flags: {}",
                    prose_report
                        .flags
                        .iter()
                        .map(|flag| flag.code.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            },
            artifact_sha256: staged_hashes.clone(),
            checked_at_utc: now_utc(),
        },
        DeterministicCheckResult {
            check_id: "slide-layout".to_string(),
            kind: CheckKind::Custom,
            passed: slide_audit.passed,
            detail: if slide_specs.is_empty() {
                "no deck structure detected; layout audit not applicable".to_string()
            } else if slide_audit.passed {
                format!(
                    "{} projected slides passed action-title/overflow/archetype audit",
                    slide_audit.slide_count
                )
            } else {
                format!(
                    "layout issues: {}",
                    slide_audit
                        .issues
                        .iter()
                        .map(|issue| format!("slide {}: {}", issue.slide, issue.code))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            },
            artifact_sha256: staged_hashes.clone(),
            checked_at_utc: now_utc(),
        },
        DeterministicCheckResult {
            check_id: "dlp-output".to_string(),
            kind: CheckKind::Dlp,
            passed: dlp_passed,
            detail: format!("DLP findings: {}", dlp_report.safe_summary()),
            artifact_sha256: staged_hashes.clone(),
            checked_at_utc: now_utc(),
        },
        DeterministicCheckResult {
            check_id: "cross-matter-leak".to_string(),
            kind: CheckKind::Custom,
            passed: leak_passed,
            detail: format!(
                "cross-matter/higher-classification snippets: {}",
                leak_report.len()
            ),
            artifact_sha256: staged_hashes.clone(),
            checked_at_utc: now_utc(),
        },
    ];
    for check in &checks {
        recorder
            .record_verifier_result(
                &check.check_id,
                "kotoba-deterministic-verifier",
                check.passed,
                &check.detail,
                check.artifact_sha256.clone(),
            )
            .map_err(|error| format!("trace verifier result failed: {error}"))?;
    }
    let all_checks_passed = checks.iter().all(|check| check.passed);
    let failed_reasons: Vec<String> = checks
        .iter()
        .filter(|check| !check.passed)
        .map(|check| format!("{}: {}", check.check_id, check.detail))
        .collect();
    let reviewer_verdict = if all_checks_passed {
        ReviewerVerdict::Pass
    } else {
        ReviewerVerdict::Fail {
            reasons: failed_reasons.clone(),
        }
    };
    let reviewer = ReviewerReport::new(
        "kotoba-cli-independent-reviewer",
        Some("subagent-review".to_string()),
        reviewer_verdict.clone(),
        staged_hashes.clone(),
        artifacts
            .iter()
            .enumerate()
            .map(|(index, _)| format!("rev-{task_id}-{index}"))
            .collect(),
        if all_checks_passed {
            "deterministic headless review (no second model context): prose/layout/claim/leak checks passed; zero write authority"
        } else {
            "deterministic headless review found blocking verifier failures"
        },
    );
    recorder
        .record_reviewer_verdict(
            "kotoba-cli-independent-reviewer",
            reviewer_verdict.clone(),
            reviewer.notes.clone(),
        )
        .map_err(|error| format!("trace reviewer verdict failed: {error}"))?;
    let mut verification = VerificationReport::new(task_id, matter_id);
    for check in checks.drain(..) {
        verification = verification.with_check(check);
    }
    verification = verification.with_reviewer(reviewer);
    let verification_sha = verification.report_sha256().to_string();
    kernel
        .set_verification(verification, &format!("{task_id}:verify:report"))
        .map_err(|error| format!("kernel verification failed: {error}"))?;
    append_audit(
        ledger,
        &actor,
        &role,
        matter_id,
        classification,
        "task.verify",
        "allow",
        Some("evidence.verify_factual_ledger"),
        model,
        &[verification_sha.clone()],
        &staged_hashes,
        if all_checks_passed {
            "success"
        } else {
            "failed"
        },
    )?;
    if !all_checks_passed {
        return Err(format!(
            "deterministic verification failed: {}",
            failed_reasons.join("; ")
        ));
    }

    // ReviewCommit: independent review passed; a deterministic headless sign-off
    // digest binds the approver identity, verification report, and artifact set.
    stage(
        kernel,
        recorder,
        HarnessStage::ReviewCommit,
        &format!("{task_id}:verify:review_commit"),
    )?;
    let approval_sha = canonical_json_sha256(&json!({
        "approver": approver,
        "verification_sha256": verification_sha,
        "artifact_sha256": staged_hashes,
        "headless": true,
    }))
    .map_err(|error| format!("approval digest failed: {error}"))?;
    kernel
        .record_human_signoff(
            &approver,
            &approval_sha,
            &format!("{task_id}:review:signoff"),
        )
        .map_err(|error| format!("kernel sign-off failed: {error}"))?;
    append_audit(
        ledger,
        &actor,
        &role,
        matter_id,
        classification,
        "task.review_commit",
        "allow",
        Some("kernel.review_commit"),
        model,
        &[verification_sha.clone(), approval_sha.clone()],
        &staged_hashes,
        "success",
    )?;
    stage(
        kernel,
        recorder,
        HarnessStage::Completed,
        &format!("{task_id}:review:completed"),
    )?;

    for artifact in &on_disk {
        recorder
            .record_final_artifact(artifact)
            .map_err(|error| format!("trace final artifact failed: {error}"))?;
    }
    append_audit(
        ledger,
        &actor,
        &role,
        matter_id,
        classification,
        "task.completed",
        "allow",
        Some("kernel.completed"),
        model,
        &[verification_sha.clone()],
        &staged_hashes,
        "success",
    )?;

    let kernel_summary = kernel.summary();
    let model_summary = match &model_reply {
        Some(reply) => json!({
            "endpoint": model_endpoint,
            "sha256": model_digest,
            "invoked": true,
            "chat_completions_url": model_completions_url(model_endpoint).unwrap_or_default(),
            "response_model": reply.model,
            "response_sha256": sha256_hex(reply.content.as_bytes()),
            "response_bytes": reply.content.len(),
            "usage": {
                "prompt_tokens": reply.prompt_tokens,
                "completion_tokens": reply.completion_tokens,
                "total_tokens": reply.total_tokens,
            },
        }),
        None => json!({
            "endpoint": model_endpoint,
            "sha256": model_digest,
            "invoked": false,
            "note": "offline deterministic mode; no HTTP inference attempted",
        }),
    };
    let summary = json!({
        "schema": RUN_SCHEMA,
        "status": "completed",
        "task_id": task_id,
        "matter_id": matter_id,
        "classification": classification,
        "deployment_profile": profile.as_str(),
        "airgap_profile": AirGapGuard::profile().as_str(),
        "egress_allowlist": allowlist,
        "model": model_summary,
        "prompt": {
            "composer": "kotoba_lib::kernel::prompts::PromptComposer",
            "sha256": prompt_sha,
            "genre": composed.genre.as_str(),
            "locale": composed.locale.as_str(),
            "routed_skill_id": composed.skill_id.as_deref(),
            "routed_skill_sha256_tree": composed.skill_sha256_tree.as_deref(),
            "estimated_tokens": composed.estimated_tokens(),
        },
        "thinking_effort": thinking_effort.as_str(),
        "system_prompt_sha256": prompt_sha,
        "skill_manifest_sha256": manifest_sha,
        "active_skills": skills,
        "task_sha256": task_sha,
        "verification_report_sha256": verification_sha,
        "headless_signoff": {
            "approver": approver,
            "sha256": approval_sha,
            "note": "deterministic headless gate; not a human signature",
        },
        "kernel": kernel_summary,
        "claims": claims_json,
        "factual_ledger": ledger_report,
        "quality": {
            "prose_lint": prose_report,
            "slide_layout": {
                "passed": slide_audit.passed,
                "slide_count": slide_audit.slide_count,
                "issues": slide_audit.issues,
            },
        },
        "artifacts": on_disk,
        "trace": recorder.trace_path().to_string_lossy(),
        "workspace": args.workspace.to_string_lossy(),
        "artifacts_out": args.artifacts_out.to_string_lossy(),
        "policy_decision": policy_decision_text(&policy_gate_outcome),
        "stage_history": kernel.history(),
    });
    Ok(RunOutcome {
        summary,
        staged_hashes,
    })
}

pub(crate) fn cmd_run(args: RunArgs) -> Result<(), String> {
    let task_bytes = std::fs::read(&args.task)
        .map_err(|error| format!("cannot read task '{}': {error}", args.task.display()))?;
    let task: Value = serde_json::from_slice(&task_bytes)
        .map_err(|error| format!("invalid task JSON '{}': {error}", args.task.display()))?;
    if !task.is_object() {
        return Err("task JSON must be an object".to_string());
    }
    let fallback_id = args
        .task
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "task".to_string());
    let task_id = safe_component(
        &string_field(&task, &["task_id", "id", "name"]).unwrap_or(fallback_id),
        "task",
    );
    let matter_id = safe_component(
        &string_field(&task, &["matter_id", "matter"])
            .unwrap_or_else(|| format!("matter-{task_id}")),
        "matter",
    );
    let classification = string_field(&task, &["classification", "sensitivity"])
        .unwrap_or_else(|| "internal".to_string());
    data_classification(&classification)?;
    let objective = string_field(
        &task,
        &["objective", "prompt", "instructions", "description", "task"],
    )
    .unwrap_or_else(|| format!("Execute task {task_id}"));
    let explicit_model = args.model.clone().filter(|value| !value.trim().is_empty());
    let task_model = string_field(&task, &["model", "endpoint", "model_endpoint"])
        .filter(|value| !value.trim().is_empty());
    let model_requested = explicit_model.is_some() || task_model.is_some();
    let model_endpoint = explicit_model
        .or(task_model)
        .unwrap_or_else(|| LOCAL_AI_BASE_URL.to_string());
    let model_digest =
        sha256_hex(format!("{}:{}", model_endpoint, DEFAULT_MODEL_DIGEST_LABEL).as_bytes());

    AirGapGuard::configure(
        args.profile.airgap(),
        collect_allowlist(&task, args.profile),
    );
    AirGapGuard::check_egress_allowed(&model_endpoint)
        .map_err(|error| format!("model endpoint blocked before startup: {error}"))?;

    std::fs::create_dir_all(&args.workspace)
        .map_err(|error| format!("cannot create workspace: {error}"))?;
    std::fs::create_dir_all(&args.artifacts_out)
        .map_err(|error| format!("cannot create artifacts directory: {error}"))?;
    if let Some(parent) = args.trace_out.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create trace directory: {error}"))?;
        }
    }

    let timestamp =
        string_field(&task, &["timestamp_utc", "trace_timestamp_utc"]).unwrap_or_else(now_utc);
    let mut recorder = TrajectoryRecorder::new(&task_id, &args.trace_out)
        .map_err(|error| format!("cannot create trace: {error}"))?
        .with_fixed_timestamp(timestamp);
    let mut kernel = KernelStateMachine::new(&task_id, &matter_id);

    let audit_db = args.artifacts_out.join("audit.sqlite");
    let ledger = AuditLedger::sqlite(&audit_db)
        .map_err(|error| format!("cannot open audit ledger: {error}"))?;
    let task_sha = sha256_hex(&task_bytes);
    append_audit(
        &ledger,
        DEFAULT_ACTOR,
        DEFAULT_ROLE,
        &matter_id,
        &classification,
        "task.started",
        "allow",
        Some("kotoba-cli.run"),
        Some((&model_endpoint, &model_digest)),
        &[task_sha],
        &[],
        "success",
    )?;

    let execution = execute_run(
        &args,
        &task,
        &task_bytes,
        &task_id,
        &matter_id,
        &classification,
        &objective,
        &model_endpoint,
        &model_digest,
        model_requested,
        &ledger,
        &mut recorder,
        &mut kernel,
    );
    let outcome = match execution {
        Ok(outcome) => outcome,
        Err(error) => {
            if !kernel.stage().is_terminal() {
                let _ = kernel.abort(&error, &format!("{task_id}:failure:abort"));
                let _ = recorder.record_abort(&error);
            }
            let _ = append_audit(
                &ledger,
                DEFAULT_ACTOR,
                DEFAULT_ROLE,
                &matter_id,
                &classification,
                "task.failed",
                "deny",
                Some("kotoba-cli.run"),
                Some((&model_endpoint, &model_digest)),
                &[sha256_hex(error.as_bytes())],
                &[],
                "failed",
            );
            let _ = ledger.checkpoint();
            return Err(error);
        }
    };

    let checkpoint = ledger
        .checkpoint()
        .map_err(|error| format!("audit checkpoint failed: {error}"))?;
    let events = ledger
        .events()
        .map_err(|error| format!("cannot read audit events: {error}"))?;
    let checkpoints = ledger
        .checkpoints()
        .map_err(|error| format!("cannot read audit checkpoints: {error}"))?;
    let audit_report = verify_event_chain(&events, &checkpoints, None);
    if !audit_report.valid {
        return Err(format!(
            "audit chain verification failed: {:?}",
            audit_report.errors
        ));
    }

    let mut summary = outcome.summary;
    summary["audit"] = json!({
        "db": audit_db.to_string_lossy(),
        "public_key_hex": checkpoint.public_key_hex,
        "checkpoint": checkpoint,
        "verification": audit_report,
    });
    let summary_path = args.artifacts_out.join("summary.json");
    let summary_text = format!(
        "{}\n",
        serde_json::to_string_pretty(&summary)
            .map_err(|error| format!("cannot encode summary: {error}"))?
    );
    std::fs::write(&summary_path, summary_text)
        .map_err(|error| format!("cannot write summary: {error}"))?;

    println!("kotoba-cli: task {} completed", task_id);
    println!("  profile:       {}", args.profile.as_str());
    println!("  stage:         {}", kernel.stage());
    println!(
        "  model:         {}",
        if model_requested {
            "real OpenAI-compatible HTTP call"
        } else {
            "offline deterministic fixture"
        }
    );
    println!("  trace:         {}", args.trace_out.display());
    println!("  artifacts:     {}", args.artifacts_out.display());
    println!("  summary:       {}", summary_path.display());
    println!("  audit db:      {}", audit_db.display());
    println!("  audit tip:     {}", checkpoint.tip_hash);
    println!("  artifacts sha: {}", outcome.staged_hashes.join(", "));
    Ok(())
}

