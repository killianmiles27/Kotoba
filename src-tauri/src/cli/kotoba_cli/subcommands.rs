//! Non-run CLI subcommands: trajectory replay, audit verification, signed
//! skill inspection, and quarantined Office archive inspection.

use super::{AuditAction, AuditArgs, OfficeArgs, ReplayArgs, SkillsAction, SkillsArgs};
use kotoba_lib::audit::{
    verify_event_chain, verify_jsonl_bundle, AuditLedger, AuditVerificationReport,
};
use kotoba_lib::kernel::sha256_hex;
use kotoba_lib::office::safety::inspect_office_archive;
use kotoba_lib::skills::{
    builtin_granted_capabilities, builtin_trust_roots, cached_builtin_skills, verify_skill,
};
use serde_json::json;

// ---------------------------------------------------------------------------
// `kotoba-cli replay --verify-only`
// ---------------------------------------------------------------------------

pub(crate) fn cmd_replay(args: ReplayArgs) -> Result<(), String> {
    let replay = kotoba_lib::kernel::replay_trace_file(&args.trace)
        .map_err(|error| format!("cannot parse trace '{}': {error}", args.trace.display()))?;
    replay
        .verify_completeness()
        .map_err(|error| format!("trajectory completeness failed: {error}"))?;
    replay
        .verify_final_artifact_files()
        .map_err(|error| format!("artifact hash verification failed: {error}"))?;
    let all_verifiers_passed = replay.all_verifiers_passed();
    let result = json!({
        "trace": args.trace.to_string_lossy(),
        "task_id": replay.task_id(),
        "events": replay.events().len(),
        "verify_only": args.verify_only,
        "structure": "pass",
        "completeness": "pass",
        "artifact_hashes": "pass",
        "all_verifiers_passed": all_verifiers_passed,
        "system_prompt_sha256": replay.system_prompt()
            .map(|prompt| sha256_hex(prompt.as_bytes())),
        "skill_count": replay.skill_manifest().map(|(skills, _)| skills.len()).unwrap_or(0),
        "thinking_traces": replay.thinking_traces().len(),
        "tool_calls": replay.tool_calls().len(),
        "tool_outputs": replay.tool_outputs().len(),
        "verifier_results": replay.verifier_results().len(),
        "final_artifacts": replay.final_artifacts(),
        "stage_transitions": replay.stage_sequence().len(),
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&result).unwrap_or_default()
    );
    if !all_verifiers_passed {
        return Err("one or more verifier results in the trace failed".to_string());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// `kotoba-cli audit verify`
// ---------------------------------------------------------------------------

pub(crate) fn print_audit_report(source: &str, report: &AuditVerificationReport) -> Result<(), String> {
    let result = json!({
        "source": source,
        "valid": report.valid,
        "events_verified": report.events_verified,
        "checkpoints_verified": report.checkpoints_verified,
        "first_invalid_seq": report.first_invalid_seq,
        "errors": report.errors,
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&result).unwrap_or_default()
    );
    if !report.valid {
        return Err("audit verification failed".to_string());
    }
    Ok(())
}

pub(crate) fn cmd_audit(args: AuditArgs) -> Result<(), String> {
    match args.action {
        AuditAction::Verify { db, jsonl, pubkey } => match (db, jsonl) {
            (Some(db), None) => {
                if !db.is_file() {
                    return Err(format!("audit database '{}' does not exist", db.display()));
                }
                let ledger = AuditLedger::sqlite(&db)
                    .map_err(|error| format!("cannot open audit database: {error}"))?;
                let events = ledger
                    .events()
                    .map_err(|error| format!("cannot read audit events: {error}"))?;
                let checkpoints = ledger
                    .checkpoints()
                    .map_err(|error| format!("cannot read audit checkpoints: {error}"))?;
                // With no supplied key, each checkpoint is checked against its
                // embedded key; supply `--pubkey` for external trust pinning.
                let report = verify_event_chain(&events, &checkpoints, pubkey.as_deref());
                print_audit_report(&db.to_string_lossy(), &report)
            }
            (None, Some(jsonl)) => {
                let pubkey = pubkey.ok_or_else(|| {
                    "--pubkey is required for standalone JSONL audit verification".to_string()
                })?;
                let report = verify_jsonl_bundle(&jsonl, &pubkey)
                    .map_err(|error| format!("JSONL bundle verification error: {error}"))?;
                print_audit_report(&jsonl.to_string_lossy(), &report)
            }
            (Some(_), Some(_)) => Err("choose either --db or --jsonl, not both".to_string()),
            (None, None) => Err("audit verify requires --db <path> or --jsonl <path>".to_string()),
        },
    }
}

// ---------------------------------------------------------------------------
// `kotoba-cli skills`
// ---------------------------------------------------------------------------

pub(crate) fn cmd_skills(args: SkillsArgs) -> Result<(), String> {
    match args.action {
        SkillsAction::List => {
            let roots = builtin_trust_roots();
            let grants = builtin_granted_capabilities();
            let mut rows = Vec::new();
            for package in cached_builtin_skills() {
                let verified = verify_skill(package, &roots, &grants)
                    .map_err(|error| format!("skill '{}' failed: {error}", package.manifest.id))?;
                rows.push(json!({
                    "id": verified.skill_id,
                    "version": verified.version,
                    "risk_tier": verified.risk_tier.as_str(),
                    "sha256_tree": verified.sha256_tree,
                    "signer_key_hex": verified.signer_key_hex,
                    "root_id": verified.root_id,
                    "declared_capabilities": package.manifest.declared_capabilities,
                }));
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "count": rows.len(),
                    "skills": rows,
                }))
                .unwrap_or_default()
            );
            Ok(())
        }
        SkillsAction::Verify => {
            let roots = builtin_trust_roots();
            let grants = builtin_granted_capabilities();
            let mut failures = Vec::new();
            for package in cached_builtin_skills() {
                match verify_skill(package, &roots, &grants) {
                    Ok(verified) => println!(
                        "PASS {} {} {} caps={}",
                        verified.skill_id,
                        verified.version,
                        &verified.sha256_tree[..16],
                        verified.admitted_capabilities.len()
                    ),
                    Err(error) => {
                        failures.push(format!("{}: {}", package.manifest.id, error));
                        println!("FAIL {} {}", package.manifest.id, error);
                    }
                }
            }
            println!(
                "SUMMARY total={} passed={} failed={}",
                cached_builtin_skills().len(),
                cached_builtin_skills().len() - failures.len(),
                failures.len()
            );
            if failures.is_empty() {
                Ok(())
            } else {
                Err(format!(
                    "skill verification failures: {}",
                    failures.join("; ")
                ))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// `kotoba-cli office inspect`
// ---------------------------------------------------------------------------

pub(crate) fn cmd_office(args: OfficeArgs) -> Result<(), String> {
    let bytes = std::fs::read(&args.file)
        .map_err(|error| format!("cannot read '{}': {error}", args.file.display()))?;
    let inspection = inspect_office_archive(&bytes);
    let result = json!({
        "file": args.file.to_string_lossy(),
        "inspection": inspection,
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&result).unwrap_or_default()
    );
    Ok(())
}
