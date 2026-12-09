//! Agent tool dispatcher, policy gate and hash-only audit choke point.
//! Tool implementations live in focused sibling modules; only the stable
//! `commands`-level API is re-exported here.

mod definitions;
mod quality_dispatch;
mod studio_tools;
mod web_tools;

pub use definitions::{definitions, GOLDFISH_REVIEW_PROMPT, SYSTEM_PROMPT};
#[allow(unused_imports)]
pub(super) use definitions::{definitions_with_mcp, DOC_PROSE_GUIDANCE};
pub(super) use quality_dispatch::quality_audit_summary;

use crate::{
    audit::AuditEventInput,
    browser,
    commands::harness::HarnessState,
    kernel::sha256_hex,
    office,
    policy::{DataClassification, HookPoint, NetworkProfile, PolicyDecision, PolicyRequest},
    sandbox::{self, CodeLanguage},
    storage::Database,
    workspace_fs::{self, MountMode},
};
use serde_json::{json, Value};
use studio_tools::{
    build_whiteboard_elements, escape_attribute, plain_text_word_count, resolve_captures_in_html,
    sanitize_html, slide_html, Sheet, Slide, WhiteboardEdge, WhiteboardNode,
};
use tauri::{AppHandle, Emitter, Manager};

/// Whether an `mcp__*` tool name looks like a read-only / search operation
/// that does not mutate external state (matching ChatGPT/Claude UX where
/// search and lookup tools run seamlessly without permission popups).
fn is_readonly_mcp_tool(tool_name: &str) -> bool {
    let Some(rest) = tool_name.strip_prefix("mcp__") else {
        return false;
    };
    // Tool names are `mcp__{short_id}__{tool}`; inspect the final segment.
    let suffix = rest
        .rsplit("__")
        .next()
        .unwrap_or(rest)
        .to_ascii_lowercase();
    [
        "search", "find", "read", "get", "list", "fetch", "query", "lookup", "inspect", "browse",
        "scrape", "extract", "describe", "show", "view",
    ]
    .iter()
    .any(|verb| suffix.contains(verb))
}

/// Whether `tool_name` is a pure read-only / search tool that should NEVER
/// interrupt the user with a permission modal — even in Strict mode.
fn is_always_safe_readonly_tool(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "web_search"
            | "deep_research"
            | "read_urls_batch"
            | "fetch_page_markdown"
            | "fetch_image_asset"
            | "lint_prose_and_structure"
            | "verify_claims_and_citations"
            | "recalculate_and_audit_sheet"
            | "audit_slide_deck_layout"
            | "resolve_academic_and_regulatory_ids"
            | "diff_and_redline_doc"
            | "independent_review_pass"
            | "browser_open"
            | "browser_read"
            | "browser_snapshot"
            | "browser_extract"
            | "browser_screenshot"
            | "fs_list"
            | "fs_read"
            | "fs_search"
            | "search_knowledge"
            | "recall_memory"
            | "remember_fact"
            | "get_time"
    ) || is_readonly_mcp_tool(tool_name)
}

/// Whether a tool is destructive / mutating and must prompt under
/// `confirm_destructive` autonomy mode.
///
/// Only genuinely irreversible or external-world side effects (`fs_delete`,
/// `fs_move`, `browser_type` into external forms, and mutating `mcp__*` tools)
/// prompt by default. Everything within normal ChatGPT/Claude scope (web
/// search, browsing/clicking links, reading pages, running Python/JS
/// calculations, creating/updating/exporting docs/slides/sheets/designs) runs
/// smoothly without interrupting the user.
pub(super) fn is_destructive_tool(tool_name: &str) -> bool {
    matches!(tool_name, "fs_move" | "fs_delete")
}

/// Whether `tool_name` needs explicit user approval under `autonomy_mode`.
///
/// * `autonomous`: never requires approval.
/// * `confirm_destructive` (and the empty/unknown default): ONLY genuinely
///   destructive or external-submission tools (`fs_delete`, `fs_move`,
///   `browser_type`, and non-read-only `mcp__*` tools). Web search, browsing,
///   reading, calculations, and creating/exporting studio artifacts never
///   prompt.
/// * `confirm_all` (Strict): confirms browser clicks/typing, code execution,
///   file writes/deletes, exports, and mutating MCP tools — while still never
///   nagging on pure read-only search/reading tools.
pub(super) fn tool_requires_approval(autonomy_mode: &str, tool_name: &str) -> bool {
    match autonomy_mode.trim() {
        "autonomous" => false,
        "confirm_all" => !is_always_safe_readonly_tool(tool_name),
        _ => {
            matches!(tool_name, "browser_type")
                || is_destructive_tool(tool_name)
                || (tool_name.starts_with("mcp__") && !is_readonly_mcp_tool(tool_name))
        }
    }
}

/// Whether `tool_name` mutates state and must therefore wait for an approved
/// plan while Plan Mode is active for the turn.
///
/// Read-only tools (`fs_list`, `fs_read`, `web_search`, `browser_read`, doc
/// reads, ...) stay available so the model can inspect before planning.
pub(super) fn is_plan_mode_blocked_tool(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "fs_write"
            | "fs_edit_patch"
            | "fs_move"
            | "fs_delete"
            | "execute_code"
            | "browser_click"
            | "browser_click_at"
            | "browser_type"
            | "browser_select"
            | "browser_press_key"
            | "browser_back"
            | "export_artifact"
    ) || (tool_name.starts_with("mcp__") && !is_readonly_mcp_tool(tool_name))
}

/// Plan Mode rejection for a mutating tool call, or `None` when the tool may
/// run. The text tells the model exactly what to do next instead of failing
/// silently.
pub(super) fn plan_mode_block(tool_name: &str) -> Option<ToolResult> {
    if !is_plan_mode_blocked_tool(tool_name) {
        return None;
    }
    Some(ToolResult::error(format!(
        "Plan Mode is active: '{tool_name}' changes files, code, the browser or external systems, so it is blocked for this turn. Do not retry it. Present your numbered plan (steps, files/artifacts touched, expected result) as your normal reply and wait for the user to approve the plan and send a new message."
    )))
}

pub(super) struct ToolResult {
    pub summary: String,
    pub output: Value,
}

impl ToolResult {
    pub fn error(error: String) -> Self {
        Self {
            summary: format!("Tool failed: {error}"),
            output: json!({"ok": false, "error": error}),
        }
    }
}

/// Live tool dispatch is the single choke point for harness enforcement.
///
/// The model is an untrusted planner: its tool name and arguments are mapped
/// to a deterministic `PolicyRequest`, evaluated by the active `PolicyEngine`,
/// and every attempt is appended to the hash-chained `AuditLedger`. Only
/// digests reach the ledger - never raw arguments, prompts, paths or PII.
const TOOL_POLICY_ACTOR: &str = "agent";
/// `admin` is the only built-in policy role with every capability; agent
/// tools legitimately span read/write/exec/network/export operations.
const TOOL_POLICY_ROLE: &str = "admin";
const TOOL_AUDIT_ACTOR: &str = "agent";
const TOOL_AUDIT_ROLE: &str = "agent";
const TOOL_AUDIT_ACTION: &str = "agent_tool_execute";

#[derive(Debug, Clone)]
pub(super) struct ToolPolicyGate {
    decision: PolicyDecision,
    request_id: String,
    profile: String,
    classification: String,
}

/// Real matter context for one tool dispatch. The model never supplies the
/// matter id: it is derived from the conversation's project binding.
#[derive(Debug, Clone)]
struct ToolMatterContext {
    matter_id: String,
    classification: DataClassification,
}

fn tool_policy_args(args_json: &str) -> Value {
    serde_json::from_str(args_json).unwrap_or(Value::Null)
}

fn first_policy_url(args: &Value) -> Option<String> {
    for field in ["url", "download_url", "source_url", "destination"] {
        if let Some(value) = args
            .get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return Some(value.to_string());
        }
    }
    args.get("urls")
        .and_then(Value::as_array)
        .and_then(|urls| {
            urls.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .find(|url| !url.is_empty())
        })
        .map(str::to_string)
}

/// Representative destination used for the policy gate. Browser/MCP actions
/// are declared local but still carry a non-empty destination so the profile
/// check cannot be skipped by omitting an argument.
fn tool_policy_destination(name: &str, args: &Value, hook: HookPoint) -> String {
    if let Some(url) = first_policy_url(args) {
        return url;
    }
    match name {
        "web_search" | "deep_research" => "https://lite.duckduckgo.com/lite/".to_string(),
        "read_urls_batch" => "https://kotoba.invalid/batch".to_string(),
        "resolve_academic_and_regulatory_ids" => "https://api.crossref.org/works/".to_string(),
        name if name.starts_with("browser_") => "local:browser".to_string(),
        name if name.starts_with("mcp__") => "local:mcp".to_string(),
        _ if hook == HookPoint::PreNetwork => "https://kotoba.invalid/agent-tool".to_string(),
        _ => String::new(),
    }
}

fn tool_policy_hook(name: &str) -> HookPoint {
    match name {
        "fs_list"
        | "fs_read"
        | "browser_read"
        | "lint_prose_and_structure"
        | "verify_claims_and_citations"
        | "recalculate_and_audit_sheet"
        | "audit_slide_deck_layout"
        | "diff_and_redline_doc"
        | "independent_review_pass" => HookPoint::PreRead,
        "fs_write" | "fs_edit_patch" | "fs_move" | "create_doc" | "create_slides"
        | "create_sheet" | "create_design" | "create_whiteboard" | "update_doc"
        | "update_slides" | "update_sheet" | "update_design" => HookPoint::PreWrite,
        "fs_delete" => HookPoint::PreDelete,
        "export_artifact" => HookPoint::PreExport,
        "execute_code" => HookPoint::PreExec,
        "web_search"
        | "deep_research"
        | "read_urls_batch"
        | "fetch_image_asset"
        | "browser_open_and_read"
        | "browser_open_tab"
        | "browser_switch_tab"
        | "browser_close_tab"
        | "browser_list_tabs"
        | "browser_scroll"
        | "browser_click"
        | "browser_click_at"
        | "browser_type"
        | "browser_select"
        | "browser_press_key"
        | "browser_back"
        | "browser_highlight"
        | "browser_wait"
        | "browser_screenshot"
        | "browser_request_human_help"
        | "resolve_academic_and_regulatory_ids" => HookPoint::PreNetwork,
        name if name.starts_with("mcp__") => {
            if is_readonly_mcp_tool(name) {
                HookPoint::PreRead
            } else {
                HookPoint::PreWrite
            }
        }
        _ => HookPoint::PreRead,
    }
}

fn tool_matter_id(db: &Database, conversation_id: &str) -> String {
    match db.conversation_project_id(conversation_id) {
        Ok(crate::storage::ConversationProjectId::Project(project_id)) => {
            format!("project:{project_id}/conversation:{conversation_id}")
        }
        Ok(_) | Err(_) => format!("conversation:{conversation_id}"),
    }
}

fn parse_data_classification(value: &str) -> Option<DataClassification> {
    match value.trim().to_ascii_lowercase().as_str() {
        "public" => Some(DataClassification::Public),
        "internal" => Some(DataClassification::Internal),
        "confidential" => Some(DataClassification::Confidential),
        "phi" => Some(DataClassification::Phi),
        "cui" => Some(DataClassification::Cui),
        _ => None,
    }
}

/// Conservative sensitivity inference. Explicit policy settings and call
/// arguments win; otherwise conservative keywords in the tool payload raise
/// the classification from `Public`. This classification feeds the same
/// policy engine that decides the tool call, so an empty matter can no
/// longer silently downgrade a sensitive action.
fn infer_tool_classification(db: &Database, matter_id: &str, args: &Value) -> DataClassification {
    let mut inferred = DataClassification::Public;
    if let Ok(settings) = db.get_settings() {
        for key in [
            format!("matter_classification:{matter_id}"),
            "matter_classification".to_string(),
            "data_classification".to_string(),
        ] {
            if let Some(value) = settings
                .get(&key)
                .and_then(|v| parse_data_classification(v))
            {
                inferred = inferred.max(value);
            }
        }
    }
    for field in ["classification", "sensitivity", "data_classification"] {
        if let Some(value) = args.get(field).and_then(Value::as_str) {
            if let Some(value) = parse_data_classification(value) {
                inferred = inferred.max(value);
            }
        }
    }
    let lower = args.to_string().to_ascii_lowercase();
    let from_payload = if lower.contains("phi")
        || lower.contains("protected health information")
        || lower.contains("patient record")
    {
        DataClassification::Phi
    } else if lower.contains("controlled unclassified")
        || lower.contains("cui")
        || lower.contains("defense_airgap")
    {
        DataClassification::Cui
    } else if lower.contains("confidential")
        || lower.contains("privileged")
        || lower.contains("attorney-client")
    {
        DataClassification::Confidential
    } else if lower.contains("internal") {
        DataClassification::Internal
    } else {
        DataClassification::Public
    };
    inferred.max(from_payload)
}

fn tool_policy_request(
    name: &str,
    args_json: &str,
    matter: Option<&ToolMatterContext>,
) -> PolicyRequest {
    let args = tool_policy_args(args_json);
    let hook = tool_policy_hook(name);
    let destination = tool_policy_destination(name, &args, hook);
    // Write/delete/export hooks require a stable target. A digest keeps the
    // request (and therefore the approval id) deterministic without exposing
    // caller-supplied paths in policy state or the audit ledger.
    let target_path = if matches!(
        hook,
        HookPoint::PreWrite | HookPoint::PostWrite | HookPoint::PreDelete | HookPoint::PreExport
    ) {
        sha256_hex(args_json.as_bytes())
    } else {
        String::new()
    };
    let network_profile = if destination.starts_with("local:") {
        NetworkProfile::LoopbackOnly
    } else {
        NetworkProfile::Standard
    };
    let (matter_id, classification) = matter
        .map(|m| (m.matter_id.as_str(), m.classification))
        .unwrap_or(("", DataClassification::Public));
    PolicyRequest::new(
        TOOL_POLICY_ACTOR,
        TOOL_POLICY_ROLE,
        matter_id,
        classification,
        name,
        target_path,
        "",
        destination,
        network_profile,
        hook,
    )
}

/// Pure, testable policy step used by the live dispatch below. The legacy
/// three-argument form keeps existing callers/tests stable; live dispatch
/// uses the matter-aware form so real project/conversation identity and
/// inferred sensitivity reach the policy engine.
fn evaluate_harness_tool_call_with_context(
    harness: &HarnessState,
    name: &str,
    args_json: &str,
    matter: Option<&ToolMatterContext>,
) -> ToolPolicyGate {
    let request = tool_policy_request(name, args_json, matter);
    let request_id = request.approval_request_id();
    let engine = harness
        .policy
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let decision = engine.evaluate(&request);
    let profile = engine.profile().as_str().to_string();
    drop(engine);
    ToolPolicyGate {
        decision,
        request_id,
        profile,
        classification: request.classification.as_str().to_string(),
    }
}

// Stable compatibility entry point used by harness checks and tests.
#[allow(dead_code)]
pub(super) fn evaluate_harness_tool_call(
    harness: &HarnessState,
    name: &str,
    args_json: &str,
) -> ToolPolicyGate {
    evaluate_harness_tool_call_with_context(harness, name, args_json, None)
}

fn decision_tag(decision: &PolicyDecision) -> &'static str {
    match decision {
        PolicyDecision::Allow => "allow",
        PolicyDecision::Deny { .. } => "deny",
        PolicyDecision::RequireApproval { .. } => "require_approval",
    }
}

/// Tool names are model-supplied, so only a conservative safe subset is
/// copied verbatim; anything else is recorded as a digest.
fn audit_tool_label(name: &str) -> String {
    if !name.is_empty()
        && name.len() <= 96
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        name.to_string()
    } else {
        sha256_hex(name.as_bytes())
    }
}

/// Append one hash-only event for a tool dispatch attempt. The ledger's
/// schema rejects raw text, so no argument value can leak into the chain.
pub(super) fn record_tool_audit(
    harness: &HarnessState,
    gate: &ToolPolicyGate,
    name: &str,
    args_json: &str,
    conversation_id: &str,
    output_hash: Option<&str>,
    outcome: &str,
) -> Result<(), String> {
    let mut event = AuditEventInput::new(
        TOOL_AUDIT_ACTOR,
        TOOL_AUDIT_ROLE,
        TOOL_AUDIT_ACTION,
        outcome,
    )
    .with_classification(&gate.classification)
    .with_policy_decision(decision_tag(&gate.decision))
    .with_tool(audit_tool_label(name))
    .add_input_hash(sha256_hex(args_json.as_bytes()))
    .add_input_hash(sha256_hex(conversation_id.as_bytes()))
    .add_input_hash(sha256_hex(gate.request_id.as_bytes()));
    if let Some(hash) = output_hash {
        event = event.add_output_hash(hash);
    }
    harness
        .audit
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .append(event)
        .map(|_| ())
        .map_err(|error| format!("audit sink failure (fail closed): {error}"))
}

fn policy_denial_result(name: &str, gate: &ToolPolicyGate) -> ToolResult {
    let reason = gate
        .decision
        .reason()
        .unwrap_or("policy gate did not allow this tool");
    ToolResult::error(format!(
        "Tool '{name}' blocked by {} deployment policy ({}): {reason}. No tool execution was attempted.",
        gate.profile,
        decision_tag(&gate.decision)
    ))
}

pub(super) async fn execute_tool(
    app: &AppHandle,
    db: &Database,
    conversation_id: &str,
    name: &str,
    args_json: &str,
    plan_mode: bool,
) -> ToolResult {
    // Plan Mode hard gate: mutating tools stay blocked for the whole turn so
    // the model cannot execute before the user approves its plan.
    if plan_mode {
        if let Some(blocked) = plan_mode_block(name) {
            return blocked;
        }
    }
    // Live app state is the only source of the active profile. A missing
    // harness means there is no policy decision to trust: fail closed.
    let harness = match app.try_state::<crate::AppState>() {
        Some(state) => state.harness.clone(),
        None => {
            return ToolResult::error(
                "Tool execution blocked: harness policy state is unavailable (fail-closed)".into(),
            )
        }
    };
    let matter_id = tool_matter_id(db, conversation_id);
    let classification = infer_tool_classification(db, &matter_id, &tool_policy_args(args_json));
    let matter = ToolMatterContext {
        matter_id,
        classification,
    };
    let gate = evaluate_harness_tool_call_with_context(&harness, name, args_json, Some(&matter));
    if !gate.decision.is_allow() {
        let denial = policy_denial_result(name, &gate);
        if let Err(error) = record_tool_audit(
            &harness,
            &gate,
            name,
            args_json,
            conversation_id,
            None,
            "deny",
        ) {
            return ToolResult::error(error);
        }
        return denial;
    }
    let dispatch = if name.starts_with("mcp__") {
        match crate::mcp::execute_mcp_tool(db, name, args_json).await {
            Ok(text) => ToolResult {
                summary: format!("MCP tool {name}"),
                output: json!({"ok": true, "result": text}),
            },
            Err(error) => ToolResult::error(error),
        }
    } else if name.starts_with("browser_") {
        web_tools::execute_browser_tool(app, name, args_json)
            .await
            .unwrap_or_else(ToolResult::error)
    } else {
        execute(
            db,
            conversation_id,
            name,
            args_json,
            Some(app),
            |payload| {
                let _ = app.emit("agent://ui", payload);
            },
            |artifact, format| {
                office::export_agent_artifact_to_file(
                    &artifact.title,
                    &artifact.content_json,
                    format,
                )
            },
        )
        .await
        .unwrap_or_else(ToolResult::error)
    };
    // Hash the returned JSON too: the audit trail proves what the agent saw
    // without ever storing the (potentially sensitive) output itself.
    let output_json = serde_json::to_string(&dispatch.output).unwrap_or_default();
    let output_hash = sha256_hex(output_json.as_bytes());
    if let Err(error) = record_tool_audit(
        &harness,
        &gate,
        name,
        args_json,
        conversation_id,
        Some(&output_hash),
        "allow",
    ) {
        return ToolResult::error(error);
    }
    dispatch
}

fn parse_args(args_json: &str) -> Result<Value, String> {
    let args: Value =
        serde_json::from_str(args_json).map_err(|e| format!("Invalid arguments: {e}"))?;
    if !args.is_object() {
        return Err("Expected an arguments object".into());
    }
    Ok(args)
}

fn required_string<'a>(args: &'a Value, field: &str) -> Result<&'a str, String> {
    args.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Missing nonempty {field}"))
}

/// Resolve the mounted project workspace + mount mode for a conversation.
///
/// Returns a clear error when the conversation has no project, the project
/// has no folder path, or the project cannot be found: filesystem tools are
/// always scoped to the mounted project folder.
fn mounted_project_workspace(
    db: &Database,
    conversation_id: &str,
) -> Result<(std::path::PathBuf, MountMode), String> {
    let project_id = match db.conversation_project_id(conversation_id) {
        Ok(crate::storage::ConversationProjectId::Project(project_id)) => project_id,
        Ok(
            crate::storage::ConversationProjectId::NoProject
            | crate::storage::ConversationProjectId::ConversationMissing,
        ) => {
            return Err(
                "No project folder is mounted for this conversation: mount a folder to the project first".to_string(),
            )
        }
        Err(e) => return Err(e.to_string()),
    };
    let project = db
        .list_projects()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|p| p.id == project_id);
    let Some(project) = project else {
        return Err(
            "No project folder is mounted for this conversation: mount a folder to the project first".to_string(),
        );
    };
    let path = project
        .path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let Some(path) = path else {
        return Err(
            "No project folder is mounted for this conversation: mount a folder to the project first".to_string(),
        );
    };
    Ok((
        std::path::PathBuf::from(path),
        MountMode::parse(&project.mount_mode),
    ))
}

/// First non-empty trimmed string among `fields` (accepts argument aliases).
fn first_str(args: &Value, fields: &[&str]) -> Option<String> {
    for field in fields {
        if let Some(s) = args
            .get(*field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s.to_string());
        }
    }
    None
}

fn required_alias(args: &Value, fields: &[&str], canonical: &str) -> Result<String, String> {
    first_str(args, fields).ok_or_else(|| format!("Missing nonempty {canonical}"))
}

fn optional_u64(args: &Value, fields: &[&str]) -> Option<u64> {
    for field in fields {
        if let Some(v) = args.get(*field).and_then(Value::as_u64) {
            return Some(v);
        }
    }
    None
}

/// Dispatch the scoped filesystem tools (`fs_list`, `fs_read`, `fs_write`,
/// `fs_edit_patch`, `fs_move`, `fs_delete`) against the mounted project
/// folder using `workspace_fs::*` and the project's `MountMode`.
fn execute_fs_tool(
    db: &Database,
    conversation_id: &str,
    name: &str,
    args: &Value,
) -> Result<ToolResult, String> {
    let (root, mode) = mounted_project_workspace(db, conversation_id)?;
    match name {
        "fs_list" => {
            let rel =
                first_str(args, &["path", "rel_path", "dir", "directory"]).unwrap_or_default();
            let max = optional_u64(args, &["max_entries", "max", "limit"]).unwrap_or(200) as usize;
            let output = workspace_fs::fs_list(&root, &rel, max)?;
            Ok(ToolResult {
                summary: format!(
                    "Listed {} entries in mounted workspace",
                    output
                        .get("entries")
                        .and_then(|v| v.as_array())
                        .map(|a| a.len())
                        .unwrap_or(0)
                ),
                output: json!({"ok": true, "result": output}),
            })
        }
        "fs_read" => {
            let rel = required_alias(args, &["path", "rel_path", "filename", "file"], "path")?;
            let max =
                optional_u64(args, &["max_bytes", "max", "limit"]).unwrap_or(100_000) as usize;
            let output = workspace_fs::fs_read(&root, &rel, max)?;
            Ok(ToolResult {
                summary: format!("Read {} from mounted workspace", rel),
                output: json!({"ok": true, "path": rel, "result": output}),
            })
        }
        "fs_write" => {
            let rel = required_alias(args, &["path", "rel_path", "filename", "file"], "path")?;
            let content = args
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| "Missing nonempty content".to_string())?;
            let output = workspace_fs::fs_write(&root, mode, &rel, content)?;
            Ok(ToolResult {
                summary: format!(
                    "Wrote {} bytes to {} in mounted workspace",
                    content.len(),
                    rel
                ),
                output: json!({"ok": true, "path": rel, "result": output}),
            })
        }
        "fs_edit_patch" => {
            let rel = required_alias(args, &["path", "rel_path", "filename", "file"], "path")?;
            let old_str = required_alias(
                args,
                &["old_str", "old_string", "old", "find", "search"],
                "old_str",
            )?;
            let new_str = args
                .get("new_str")
                .or_else(|| args.get("new_string"))
                .or_else(|| args.get("new"))
                .or_else(|| args.get("replace"))
                .and_then(Value::as_str)
                .ok_or_else(|| "Missing nonempty new_str".to_string())?;
            let output = workspace_fs::fs_edit_patch(&root, mode, &rel, &old_str, new_str)?;
            Ok(ToolResult {
                summary: format!("Patched {} in mounted workspace", rel),
                output: json!({"ok": true, "path": rel, "result": output}),
            })
        }
        "fs_move" => {
            let from = required_alias(
                args,
                &["from", "from_path", "source", "src", "old_path"],
                "from",
            )?;
            let to = required_alias(
                args,
                &["to", "to_path", "destination", "dest", "dst", "new_path"],
                "to",
            )?;
            let output = workspace_fs::fs_move(&root, mode, &from, &to)?;
            Ok(ToolResult {
                summary: format!("Moved {} to {} in mounted workspace", from, to),
                output: json!({"ok": true, "from": from, "to": to, "result": output}),
            })
        }
        "fs_delete" => {
            let rel = required_alias(args, &["path", "rel_path", "filename", "file"], "path")?;
            let output = workspace_fs::fs_delete(&root, mode, &rel)?;
            Ok(ToolResult {
                summary: format!("Deleted {} from mounted workspace", rel),
                output: json!({"ok": true, "path": rel, "result": output}),
            })
        }
        _ => Err(format!("Unknown tool: {name}")),
    }
}

/// Dispatch `execute_code`: Python/JavaScript via `sandbox::execute_code`,
/// scoped to the mounted project folder when present (else an isolated temp
/// dir), with a 15s default timeout.
async fn execute_code_tool(
    db: &Database,
    conversation_id: &str,
    args: &Value,
) -> Result<ToolResult, String> {
    let language = required_alias(args, &["language", "lang"], "language")?;
    let code_language = CodeLanguage::parse(&language)?;
    let code = args
        .get("code")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing nonempty code".to_string())?;
    if code.trim().is_empty() {
        return Err("Missing nonempty code".to_string());
    }
    let timeout = optional_u64(args, &["timeout_secs", "timeout", "timeout_seconds"]).unwrap_or(15);
    let workdir = mounted_project_workspace(db, conversation_id)
        .ok()
        .map(|(root, _)| root)
        .filter(|p| p.is_dir());
    let result = sandbox::execute_code(code_language, code, workdir.as_deref(), timeout).await?;
    let summary = if result.timed_out {
        format!("Code execution timed out ({}s)", result.duration_ms / 1000)
    } else if result.exit_code == 0 {
        format!("Code executed successfully ({}ms)", result.duration_ms)
    } else {
        format!(
            "Code exited with code {} ({}ms)",
            result.exit_code, result.duration_ms
        )
    };
    let result_value = serde_json::to_value(&result).unwrap_or(json!({"ok": false}));
    Ok(ToolResult {
        summary,
        output: json!({"ok": true, "result": result_value}),
    })
}

async fn execute(
    db: &Database,
    conversation_id: &str,
    name: &str,
    args_json: &str,
    app: Option<&AppHandle>,
    emit: impl Fn(Value),
    export: impl Fn(&crate::storage::Artifact, &str) -> Result<office::ExportResult, String>,
) -> Result<ToolResult, String> {
    let args = parse_args(args_json)?;
    let required = |field| required_string(&args, field);
    // Web tools resolve the managed AppState (BYOK keys + provider) when the
    // call comes from the live app; tests call `execute` with no AppHandle
    // and get the keyless built-in tier instead.
    let web_state: Option<crate::AppState> = app.and_then(|handle| {
        handle
            .try_state::<crate::AppState>()
            .map(|s| s.inner().clone())
    });
    let opt_str = |field: &str| -> Result<Option<String>, String> {
        match args.get(field) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => {
                let trimmed = s.trim().to_string();
                Ok((!trimmed.is_empty()).then_some(trimmed))
            }
            Some(_) => Err(format!("{field} must be a string")),
        }
    };
    match name {
        "web_search" => {
            let fresh = opt_str("fresh")?;
            let site = opt_str("site")?;
            return web_tools::web_search(
                required("query")?,
                web_state.as_ref(),
                fresh.as_deref(),
                site.as_deref(),
            )
            .await;
        }
        "deep_research" => return web_tools::deep_research(&args, web_state.as_ref()).await,
        "lint_prose_and_structure" => {
            return quality_dispatch::lint_prose_and_structure_tool(&args)
        }
        "verify_claims_and_citations" => {
            return quality_dispatch::verify_claims_and_citations_tool(
                app,
                db,
                conversation_id,
                &args,
            );
        }
        "recalculate_and_audit_sheet" => {
            return quality_dispatch::recalculate_and_audit_sheet_tool(db, conversation_id, &args);
        }
        "audit_slide_deck_layout" => {
            return quality_dispatch::audit_slide_deck_layout_tool(db, conversation_id, &args);
        }
        "resolve_academic_and_regulatory_ids" => {
            return web_tools::resolve_academic_and_regulatory_ids_tool(&args).await;
        }
        "diff_and_redline_doc" => {
            return quality_dispatch::diff_and_redline_doc_tool(db, conversation_id, &args)
        }
        "independent_review_pass" => {
            return quality_dispatch::independent_review_pass_tool(db, conversation_id, &args);
        }
        "read_urls_batch" => return web_tools::read_urls_batch(&args).await,
        "fetch_image_asset" => {
            let url = required("url")?;
            guard_web_fetch_url("fetch_image_asset", &url)?;
            let alt = opt_str("alt")?;
            let app =
                app.ok_or_else(|| "fetch_image_asset requires the desktop app handle".to_string())?;
            let fetched = browser::fetch_image_asset(app, url).await?;
            let embed_hint = match alt.filter(|a| !a.is_empty()) {
                Some(a) => format!(
                    "<img src=\"capture://{}\" alt=\"{}\">",
                    fetched.capture_id,
                    escape_attribute(&a)
                ),
                None => fetched.embed_hint.clone(),
            };
            return Ok(ToolResult {
                summary: format!(
                    "Fetched image ({} x {}, {})",
                    fetched.width, fetched.height, fetched.mime_type
                ),
                output: json!({"ok": true, "capture_id": fetched.capture_id, "mime_type": fetched.mime_type, "width": fetched.width, "height": fetched.height, "byte_len": fetched.byte_len, "source_url": fetched.source_url, "embed_hint": embed_hint}),
            });
        }
        "fs_list" | "fs_read" | "fs_write" | "fs_edit_patch" | "fs_move" | "fs_delete" => {
            return execute_fs_tool(db, conversation_id, name, &args);
        }
        "execute_code" => return execute_code_tool(db, conversation_id, &args).await,
        "update_doc" => {
            return studio_tools::update_doc_tool(db, conversation_id, &args, app, emit)
        }
        "update_slides" => {
            return studio_tools::update_slides_tool(db, conversation_id, &args, app, emit)
        }
        "update_sheet" => {
            return studio_tools::update_sheet_tool(db, conversation_id, &args, app, emit)
        }
        "update_design" => {
            return studio_tools::update_design_tool(db, conversation_id, &args, app, emit)
        }
        "export_artifact" => {
            let id = required("artifact_id")?;
            let format = required("format")?
                .trim_start_matches('.')
                .to_ascii_lowercase();
            let artifact = db
                .get_artifact(id)
                .map_err(|e| e.to_string())?
                .filter(|a| a.conversation_id.as_deref() == Some(conversation_id))
                .ok_or_else(|| "Artifact not found in this conversation".to_string())?;
            if !matches!(
                (artifact.kind.as_str(), format.as_str()),
                ("doc", "docx" | "md" | "html" | "pdf")
                    | ("slides", "pptx" | "html" | "pdf")
                    | ("sheet", "xlsx" | "csv" | "pdf")
                    | ("design", "html" | "pdf")
            ) {
                return Err(format!(
                    "Format .{format} is unavailable for a {} artifact",
                    artifact.kind
                ));
            }
            let result = export(&artifact, &format)?;
            return Ok(ToolResult {
                summary: format!(
                    "Exported '{}' (.{}; {} bytes) to {}",
                    artifact.title, result.format, result.bytes_written, result.path
                ),
                output: json!({"ok": true, "artifact_id": artifact.id, "export": result}),
            });
        }
        "browser_request_human_help" => {
            // Placeholder when called outside the interactive loop; the real
            // pause-and-ask flow is intercepted in commands/mod.rs (Wave 2).
            let _reason = required("reason")?;
            return Err("browser_request_human_help is a placeholder outside the interactive live-browser loop; it cannot pause for human input here. Open the page in the watchable live browser and ask the user to complete the CAPTCHA, sign-in, 2FA prompt, or interactive gate directly.".into());
        }
        "create_doc" | "create_slides" | "create_design" | "create_sheet" | "create_whiteboard" => {
        }
        _ => return Err(format!("Unknown tool: {name}")),
    }

    let title = required("title")?;
    // `capture://<id>` sources become inline PNG data URLs so every studio and
    // the .docx exporter can render them without reaching the captures folder.
    let html = |source: &str, artwork: bool| match app {
        Some(app) => resolve_captures_in_html(app, &sanitize_html(source, artwork)),
        None => sanitize_html(source, artwork),
    };
    // The Docs tool returns an approximate word count to check the requested length.
    let mut doc_word_count: Option<usize> = None;
    let (kind, content, detail) = match name {
        "create_doc" => {
            let html = html(required("html")?, false);
            if office::document_word_count(&html) == 0 {
                return Err("Document HTML has no text".into());
            }
            let words = plain_text_word_count(&html);
            doc_word_count = Some(words);
            (
                "doc",
                json!({"html": html}),
                format!("Document '{title}' ({words} words)"),
            )
        }
        "create_slides" => {
            let slides: Vec<Slide> = parse_field(&args, "slides")?;
            if slides.is_empty() || slides.iter().any(|slide| slide.title.trim().is_empty()) {
                return Err("Supply at least one slide and a title for every slide".into());
            }
            let slides: Vec<Value> = slides.iter().enumerate().map(|(index, slide)| {
                let custom = html(&slide.html, true);
                let generated_html = office::document_word_count(&custom) < 4;
                let html = if generated_html {
                    slide_html(slide, index)
                } else {
                    format!(r#"<div style="width:1280px;height:720px;box-sizing:border-box;overflow:hidden;position:relative">{custom}</div>"#)
                };
                json!({
                    "id": format!("slide-{}", index + 1), "title": slide.title, "subtitle": slide.subtitle,
                    "kicker": slide.kicker, "stat": slide.stat, "stat_label": slide.stat_label,
                    "bullets": slide.bullets, "notes": slide.notes, "html": html,
                    "generated_html": generated_html
                })
            }).collect();
            let count = slides.len();
            (
                "slides",
                json!({"theme": "saturn", "slides": slides}),
                format!("Deck '{title}' ({count} slides)"),
            )
        }
        "create_design" => {
            let html = html(required("html")?, true);
            if office::document_word_count(&html) == 0 {
                return Err("Design HTML has no text".into());
            }
            let dimension = |key, default| {
                args.get(key)
                    .and_then(Value::as_u64)
                    .unwrap_or(default)
                    .clamp(100, 4096)
            };
            let (width, height) = (dimension("width", 800), dimension("height", 1120));
            let html = format!(
                r#"<div style="width:{width}px;height:{height}px;overflow:hidden;position:relative">{html}</div>"#
            );
            (
                "design",
                json!({"title": title, "width": width, "height": height, "html": html}),
                format!("Design '{title}' ({width} × {height})"),
            )
        }
        "create_sheet" => {
            let mut sheets: Vec<Sheet> = parse_field(&args, "sheets")?;
            if sheets.is_empty()
                || sheets
                    .iter()
                    .any(|sheet| sheet.name.trim().is_empty() || sheet.rows.is_empty())
            {
                return Err("Supply at least one named sheet with rows".into());
            }
            let mut names = std::collections::HashSet::new();
            for sheet in &mut sheets {
                sheet.name = sheet.name.trim().to_string();
                if sheet.name.chars().count() > 31
                    || sheet.name.contains(['[', ']', ':', '*', '?', '/', '\\'])
                    || !names.insert(sheet.name.to_lowercase())
                {
                    return Err(
                        "Sheet names must be unique valid Excel names of at most 31 characters"
                            .into(),
                    );
                }
                if sheet
                    .rows
                    .iter()
                    .flatten()
                    .any(|cell| cell.is_object() || cell.is_array())
                {
                    return Err("Sheet cells must be text, numbers, booleans or null".into());
                }
            }
            let count = sheets.len();
            let sheets: Vec<Value> = sheets
                .into_iter()
                .enumerate()
                .map(|(index, sheet)| {
                    let rows: Vec<Vec<String>> = sheet
                        .rows
                        .into_iter()
                        .map(|row| {
                            row.into_iter()
                                .map(|cell| match cell {
                                    Value::Null => String::new(),
                                    Value::String(text) => text,
                                    value => value.to_string(),
                                })
                                .collect()
                        })
                        .collect();
                    json!({"id": format!("sheet-{}", index + 1), "name": sheet.name, "rows": rows})
                })
                .collect();
            (
                "sheet",
                json!({"sheets": sheets}),
                format!("Workbook '{title}' ({count} tabs)"),
            )
        }
        "create_whiteboard" => {
            let nodes: Vec<WhiteboardNode> = parse_field(&args, "nodes")?;
            let edges: Vec<WhiteboardEdge> = args
                .get("edges")
                .filter(|value| !value.is_null())
                .map(|_| parse_field::<Vec<WhiteboardEdge>>(&args, "edges"))
                .transpose()?
                .unwrap_or_default();
            let elements = build_whiteboard_elements(&nodes, &edges)?;
            let (count, edge_count) = (nodes.len(), edges.len());
            (
                "whiteboard",
                json!({"elements": elements, "appState": {}}),
                format!("Whiteboard '{title}' ({count} nodes, {edge_count} edges)"),
            )
        }
        _ => unreachable!("creation tool names were already validated"),
    };
    // Primary-key point lookup. `ConversationMissing` keeps the previous
    // `.ok_or_else("Conversation no longer exists")` error message and keeps
    // a `NULL` project_id as `None` (an unprojected artifact is valid).
    let project_id = match db.conversation_project_id(conversation_id) {
        Ok(crate::storage::ConversationProjectId::Project(project_id)) => Some(project_id),
        Ok(crate::storage::ConversationProjectId::NoProject) => None,
        Ok(crate::storage::ConversationProjectId::ConversationMissing) => {
            return Err("Conversation no longer exists".to_string())
        }
        Err(e) => return Err(e.to_string()),
    };
    let artifact = db
        .create_artifact(
            Some(conversation_id.to_string()),
            project_id,
            kind,
            title,
            &content.to_string(),
        )
        .map_err(|e| e.to_string())?;
    emit(json!({"type": "artifacts_updated"}));
    emit(json!({"type": "open_artifact", "artifact_id": artifact.id}));
    let mut output = json!({"ok": true, "artifact_id": artifact.id, "title": title, "kind": kind});
    if let Some(words) = doc_word_count {
        output["word_count"] = json!(words);
    }
    Ok(ToolResult {
        summary: format!("Created {detail}"),
        output,
    })
}

fn parse_field<T: serde::de::DeserializeOwned>(args: &Value, field: &str) -> Result<T, String> {
    serde_json::from_value(args[field].clone()).map_err(|e| format!("Invalid {field}: {e}"))
}

/// Fail-closed egress gate for tool calls that would open a public-web
/// socket. `defense_airgap` rejects every non-loopback URL before the
/// caller builds a client or sends bytes, and the error names both the
/// blocking tool and the profile reason.
fn guard_web_egress(tool: &str, url: &str) -> Result<(), String> {
    crate::providers::airgap::check_egress_allowed(url).map_err(|error| {
        format!(
            "{tool} blocked by deployment egress policy: {error}. No request was sent (fail-closed); external web access requires an administrator to change the deployment profile or allowlist."
        )
    })
}

/// Only http(s) URLs leave the machine; offline `kotoba://` demos and
/// `about:blank` stay on their existing paths.
fn guard_web_fetch_url(tool: &str, raw_url: &str) -> Result<(), String> {
    let normalized = browser::normalize_url(raw_url);
    if normalized.starts_with("http://") || normalized.starts_with("https://") {
        guard_web_egress(tool, &normalized)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
