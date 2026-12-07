//! Canonical `trace.jsonl` trajectory recorder for fine-tuning, replay and
//! train/serve parity. Every line is compact key-sorted JSON with a monotonic
//! sequence number. Nothing is sampled or elided: prompts, active skill
//! manifests, native thinking, tool calls/outputs, deterministic verifier
//! results and final artifact hashes are all recorded.

use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::kernel::{
    canonical_json, canonical_json_sha256, is_sha256_hex, now_utc, sha256_hex, ArtifactHash,
    HarnessStage, KernelError, OutputTrust, ReviewerVerdict, UntrustedSubagentOutput,
};

pub const TRACE_FILENAME: &str = "trace.jsonl";
pub const THINKING_OPEN: &str = "<|content_thinking|>";
pub const THINKING_CLOSE: &str = "<|/content_thinking|>";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveSkillRecord {
    pub skill_id: String,
    pub version: String,
    pub sha256_tree: String,
    pub declared_capabilities: Vec<String>,
}

impl ActiveSkillRecord {
    pub fn validate(&self) -> Result<(), KernelError> {
        if self.skill_id.is_empty() || self.version.is_empty() {
            return Err(KernelError::InvalidTrace(
                "skill id and version are required".into(),
            ));
        }
        if !is_sha256_hex(&self.sha256_tree) {
            return Err(KernelError::InvalidSha256(self.sha256_tree.clone()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event_type", rename_all = "snake_case")]
pub enum TraceEventKind {
    SystemPrompt {
        content: String,
        sha256: String,
    },
    SkillManifest {
        skills: Vec<ActiveSkillRecord>,
        manifest_sha256: String,
    },
    Thinking {
        /// Full native trace, including the `<|content_thinking|>` delimiters.
        trace: String,
    },
    ToolCall {
        call_id: String,
        tool_name: String,
        arguments_json: String,
        arguments_sha256: String,
    },
    ToolOutput {
        call_id: String,
        tool_name: String,
        output: String,
        output_sha256: String,
        trust: OutputTrust,
    },
    VerifierResult {
        check_id: String,
        verifier_id: String,
        passed: bool,
        detail: String,
        artifact_sha256: Vec<String>,
    },
    #[serde(rename = "reviewer_verdict")]
    ReviewerVerdictEvent {
        reviewer_id: String,
        verdict: ReviewerVerdict,
        note: String,
    },
    StageTransition {
        from: HarnessStage,
        to: HarnessStage,
        idempotency_key: String,
    },
    Abort {
        reason: String,
    },
    FinalArtifact {
        path: String,
        sha256: String,
        size_bytes: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceEvent {
    pub seq: u64,
    pub timestamp_utc: String,
    pub task_id: String,
    pub kind: TraceEventKind,
}

impl TraceEvent {
    pub fn canonical_line(&self) -> Result<String, KernelError> {
        canonical_json(self)
    }

    pub fn event_type(&self) -> &'static str {
        match &self.kind {
            TraceEventKind::SystemPrompt { .. } => "system_prompt",
            TraceEventKind::SkillManifest { .. } => "skill_manifest",
            TraceEventKind::Thinking { .. } => "thinking",
            TraceEventKind::ToolCall { .. } => "tool_call",
            TraceEventKind::ToolOutput { .. } => "tool_output",
            TraceEventKind::VerifierResult { .. } => "verifier_result",
            TraceEventKind::ReviewerVerdictEvent { .. } => "reviewer_verdict",
            TraceEventKind::StageTransition { .. } => "stage_transition",
            TraceEventKind::Abort { .. } => "abort",
            TraceEventKind::FinalArtifact { .. } => "final_artifact",
        }
    }
}

pub struct TrajectoryRecorder {
    task_id: String,
    trace_path: PathBuf,
    events: Vec<TraceEvent>,
    fixed_timestamp: Option<String>,
}

impl TrajectoryRecorder {
    /// Create (or truncate) a trace file at an explicit path.
    pub fn new(task_id: impl Into<String>, trace_path: impl AsRef<Path>) -> Result<Self, KernelError> {
        let task_id = task_id.into();
        if task_id.is_empty() {
            return Err(KernelError::InvalidTrace("task_id is required".into()));
        }
        let trace_path = trace_path.as_ref().to_path_buf();
        if let Some(parent) = trace_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::File::create(&trace_path)?; // fresh, deterministic trace
        Ok(Self {
            task_id,
            trace_path,
            events: Vec::new(),
            fixed_timestamp: None,
        })
    }

    pub fn for_workspace(task_id: impl Into<String>, workspace: impl AsRef<Path>) -> Result<Self, KernelError> {
        Self::new(task_id, workspace.as_ref().join(TRACE_FILENAME))
    }

    /// Pin all timestamps. Used for reproducible eval/fine-tuning fixtures.
    pub fn with_fixed_timestamp(mut self, timestamp: impl Into<String>) -> Self {
        self.fixed_timestamp = Some(timestamp.into());
        self
    }

    pub fn task_id(&self) -> &str {
        &self.task_id
    }

    pub fn trace_path(&self) -> &Path {
        &self.trace_path
    }

    pub fn events(&self) -> &[TraceEvent] {
        &self.events
    }

    pub fn record_system_prompt(&mut self, content: impl Into<String>) -> Result<(), KernelError> {
        let content = content.into();
        let sha256 = sha256_hex(content.as_bytes());
        self.append(TraceEventKind::SystemPrompt { content, sha256 })
    }

    pub fn record_skill_manifest(
        &mut self,
        skills: Vec<ActiveSkillRecord>,
    ) -> Result<String, KernelError> {
        for skill in &skills {
            skill.validate()?;
        }
        let manifest_sha256 = canonical_json_sha256(&skills)?;
        self.append(TraceEventKind::SkillManifest {
            skills,
            manifest_sha256: manifest_sha256.clone(),
        })?;
        Ok(manifest_sha256)
    }

    pub fn record_thinking(&mut self, content: impl AsRef<str>) -> Result<(), KernelError> {
        let raw = content.as_ref();
        let inner = raw.trim();
        let inner = inner.strip_prefix(THINKING_OPEN).unwrap_or(inner);
        let inner = inner.strip_suffix(THINKING_CLOSE).unwrap_or(inner);
        let trace = format!("{THINKING_OPEN}{inner}{THINKING_CLOSE}");
        self.append(TraceEventKind::Thinking { trace })
    }

    pub fn record_tool_call<T: Serialize>(
        &mut self,
        call_id: impl Into<String>,
        tool_name: impl Into<String>,
        arguments: &T,
    ) -> Result<(), KernelError> {
        let call_id = call_id.into();
        let tool_name = tool_name.into();
        if call_id.is_empty() || tool_name.is_empty() {
            return Err(KernelError::InvalidTrace(
                "tool call id and name are required".into(),
            ));
        }
        let arguments_json = canonical_json(arguments)?;
        let arguments_sha256 = sha256_hex(arguments_json.as_bytes());
        self.append(TraceEventKind::ToolCall {
            call_id,
            tool_name,
            arguments_json,
            arguments_sha256,
        })
    }

    pub fn record_tool_output(
        &mut self,
        call_id: impl Into<String>,
        tool_name: impl Into<String>,
        output: impl Into<String>,
        trust: OutputTrust,
    ) -> Result<(), KernelError> {
        let call_id = call_id.into();
        let tool_name = tool_name.into();
        let output = output.into();
        if call_id.is_empty() || tool_name.is_empty() {
            return Err(KernelError::InvalidTrace(
                "tool output id and name are required".into(),
            ));
        }
        let output_sha256 = sha256_hex(output.as_bytes());
        self.append(TraceEventKind::ToolOutput {
            call_id,
            tool_name,
            output,
            output_sha256,
            trust,
        })
    }

    pub fn record_subagent_output(
        &mut self,
        call_id: impl Into<String>,
        tool_name: impl Into<String>,
        output: &UntrustedSubagentOutput,
    ) -> Result<(), KernelError> {
        output.validate()?;
        let serialized = canonical_json(output)?;
        self.record_tool_output(
            call_id,
            tool_name,
            serialized,
            OutputTrust::UntrustedSubagentOutput,
        )
    }

    pub fn record_verifier_result(
        &mut self,
        check_id: impl Into<String>,
        verifier_id: impl Into<String>,
        passed: bool,
        detail: impl Into<String>,
        artifact_sha256: Vec<String>,
    ) -> Result<(), KernelError> {
        let check_id = check_id.into();
        let verifier_id = verifier_id.into();
        if check_id.is_empty() || verifier_id.is_empty() {
            return Err(KernelError::InvalidTrace(
                "check_id and verifier_id are required".into(),
            ));
        }
        for hash in &artifact_sha256 {
            if !is_sha256_hex(hash) {
                return Err(KernelError::InvalidSha256(hash.clone()));
            }
        }
        self.append(TraceEventKind::VerifierResult {
            check_id,
            verifier_id,
            passed,
            detail: detail.into(),
            artifact_sha256,
        })
    }

    pub fn record_reviewer_verdict(
        &mut self,
        reviewer_id: impl Into<String>,
        verdict: ReviewerVerdict,
        note: impl Into<String>,
    ) -> Result<(), KernelError> {
        self.append(TraceEventKind::ReviewerVerdictEvent {
            reviewer_id: reviewer_id.into(),
            verdict,
            note: note.into(),
        })
    }

    pub fn record_stage_transition(
        &mut self,
        from: HarnessStage,
        to: HarnessStage,
        idempotency_key: impl Into<String>,
    ) -> Result<(), KernelError> {
        self.append(TraceEventKind::StageTransition {
            from,
            to,
            idempotency_key: idempotency_key.into(),
        })
    }

    pub fn record_abort(&mut self, reason: impl Into<String>) -> Result<(), KernelError> {
        self.append(TraceEventKind::Abort {
            reason: reason.into(),
        })
    }

    pub fn record_final_artifact(&mut self, artifact: &ArtifactHash) -> Result<(), KernelError> {
        artifact.validate()?;
        self.append(TraceEventKind::FinalArtifact {
            path: artifact.path.clone(),
            sha256: artifact.sha256.clone(),
            size_bytes: artifact.size_bytes,
        })
    }

    pub fn record_final_artifacts(&mut self, artifacts: &[ArtifactHash]) -> Result<(), KernelError> {
        for artifact in artifacts {
            self.record_final_artifact(artifact)?;
        }
        Ok(())
    }

    pub fn replay(&self) -> Result<TrajectoryReplay, KernelError> {
        replay_trace_file(&self.trace_path)
    }

    fn append(&mut self, kind: TraceEventKind) -> Result<(), KernelError> {
        let event = TraceEvent {
            seq: (self.events.len() as u64) + 1,
            timestamp_utc: self
                .fixed_timestamp
                .clone()
                .unwrap_or_else(now_utc),
            task_id: self.task_id.clone(),
            kind,
        };
        let mut line = event.canonical_line()?;
        line.push('\n');
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.trace_path)?;
        file.write_all(line.as_bytes())?;
        file.flush()?;
        self.events.push(event);
        Ok(())
    }
}

pub fn parse_trace_line(line: &str) -> Result<TraceEvent, KernelError> {
    if line.trim().is_empty() {
        return Err(KernelError::InvalidTrace("blank trace line".into()));
    }
    serde_json::from_str(line).map_err(KernelError::from)
}

pub fn parse_trace_jsonl(contents: &str) -> Result<Vec<TraceEvent>, KernelError> {
    contents
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(parse_trace_line)
        .collect()
}

pub fn replay_trace_file(path: impl AsRef<Path>) -> Result<TrajectoryReplay, KernelError> {
    let contents = std::fs::read_to_string(path.as_ref())?;
    let events = parse_trace_jsonl(&contents)?;
    TrajectoryReplay::new(path.as_ref().to_path_buf(), events)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrajectoryReplay {
    path: PathBuf,
    events: Vec<TraceEvent>,
}

impl TrajectoryReplay {
    pub fn new(path: PathBuf, events: Vec<TraceEvent>) -> Result<Self, KernelError> {
        if events.is_empty() {
            return Err(KernelError::InvalidTrace("trace contains no events".into()));
        }
        Ok(Self { path, events })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn events(&self) -> &[TraceEvent] {
        &self.events
    }

    pub fn task_id(&self) -> &str {
        &self.events[0].task_id
    }

    pub fn system_prompt(&self) -> Option<&str> {
        self.events.iter().find_map(|event| match &event.kind {
            TraceEventKind::SystemPrompt { content, .. } => Some(content.as_str()),
            _ => None,
        })
    }

    pub fn skill_manifest(&self) -> Option<(&Vec<ActiveSkillRecord>, &str)> {
        self.events.iter().find_map(|event| match &event.kind {
            TraceEventKind::SkillManifest {
                skills,
                manifest_sha256,
            } => Some((skills, manifest_sha256.as_str())),
            _ => None,
        })
    }

    pub fn thinking_traces(&self) -> Vec<&str> {
        self.events
            .iter()
            .filter_map(|event| match &event.kind {
                TraceEventKind::Thinking { trace } => Some(trace.as_str()),
                _ => None,
            })
            .collect()
    }

    pub fn tool_calls(&self) -> Vec<&TraceEventKind> {
        self.events
            .iter()
            .filter_map(|event| match &event.kind {
                kind @ TraceEventKind::ToolCall { .. } => Some(kind),
                _ => None,
            })
            .collect()
    }

    pub fn tool_outputs(&self) -> Vec<&TraceEventKind> {
        self.events
            .iter()
            .filter_map(|event| match &event.kind {
                kind @ TraceEventKind::ToolOutput { .. } => Some(kind),
                _ => None,
            })
            .collect()
    }

    pub fn verifier_results(&self) -> Vec<&TraceEventKind> {
        self.events
            .iter()
            .filter_map(|event| match &event.kind {
                kind @ TraceEventKind::VerifierResult { .. } => Some(kind),
                _ => None,
            })
            .collect()
    }

    pub fn final_artifacts(&self) -> Vec<ArtifactHash> {
        self.events
            .iter()
            .filter_map(|event| match &event.kind {
                TraceEventKind::FinalArtifact {
                    path,
                    sha256,
                    size_bytes,
                } => Some(ArtifactHash {
                    path: path.clone(),
                    sha256: sha256.clone(),
                    size_bytes: *size_bytes,
                }),
                _ => None,
            })
            .collect()
    }

    pub fn stage_sequence(&self) -> Vec<(HarnessStage, HarnessStage, String)> {
        self.events
            .iter()
            .filter_map(|event| match &event.kind {
                TraceEventKind::StageTransition {
                    from,
                    to,
                    idempotency_key,
                } => Some((*from, *to, idempotency_key.clone())),
                _ => None,
            })
            .collect()
    }

    /// Structural integrity: seq, task id, canonical JSON, hashes, tool
    /// pairing, and legal stage order.
    pub fn verify_integrity(&self) -> Result<(), KernelError> {
        let task_id = self.task_id();
        for (index, event) in self.events.iter().enumerate() {
            let expected_seq = (index as u64) + 1;
            if event.seq != expected_seq {
                return Err(KernelError::InvalidTrace(format!(
                    "non-monotonic seq at line {}: got {}, expected {}",
                    index + 1,
                    event.seq,
                    expected_seq
                )));
            }
            if event.task_id != task_id || event.timestamp_utc.is_empty() {
                return Err(KernelError::InvalidTrace(format!(
                    "inconsistent task_id or timestamp at line {}",
                    index + 1
                )));
            }
            // Every event must round-trip through the canonical schema.
            let round_trip: TraceEvent = serde_json::from_str(&event.canonical_line()?)?;
            if &round_trip != event {
                return Err(KernelError::InvalidTrace(format!(
                    "non-canonical event at line {}",
                    index + 1
                )));
            }
            match &event.kind {
                TraceEventKind::SystemPrompt { sha256, .. }
                | TraceEventKind::ToolCall {
                    arguments_sha256: sha256,
                    ..
                }
                | TraceEventKind::ToolOutput {
                    output_sha256: sha256,
                    ..
                }
                | TraceEventKind::FinalArtifact { sha256, .. } => {
                    if !is_sha256_hex(sha256) {
                        return Err(KernelError::InvalidSha256(sha256.clone()));
                    }
                }
                TraceEventKind::SkillManifest {
                    skills,
                    manifest_sha256,
                } => {
                    if !is_sha256_hex(manifest_sha256)
                        || canonical_json_sha256(skills)? != *manifest_sha256
                    {
                        return Err(KernelError::Sha256Mismatch {
                            expected: manifest_sha256.clone(),
                            actual: canonical_json_sha256(skills)?,
                        });
                    }
                    for skill in skills {
                        skill.validate()?;
                    }
                }
                TraceEventKind::VerifierResult { artifact_sha256, .. } => {
                    for hash in artifact_sha256 {
                        if !is_sha256_hex(hash) {
                            return Err(KernelError::InvalidSha256(hash.clone()));
                        }
                    }
                }
                TraceEventKind::Thinking { trace } => {
                    if !trace.starts_with(THINKING_OPEN) || !trace.ends_with(THINKING_CLOSE) {
                        return Err(KernelError::InvalidTrace(
                            "thinking trace missing native delimiters".into(),
                        ));
                    }
                }
                TraceEventKind::StageTransition { from, to, .. } => {
                    if !from.can_transition_to(*to) {
                        return Err(KernelError::InvalidTransition {
                            from: *from,
                            to: *to,
                        });
                    }
                }
                _ => {}
            }
        }
        let calls: BTreeSet<String> = self
            .events
            .iter()
            .filter_map(|event| match &event.kind {
                TraceEventKind::ToolCall { call_id, .. } => Some(call_id.clone()),
                _ => None,
            })
            .collect();
        for event in &self.events {
            if let TraceEventKind::ToolOutput { call_id, .. } = &event.kind {
                if !calls.contains(call_id) {
                    return Err(KernelError::InvalidTrace(format!(
                        "tool output '{call_id}' has no matching call"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Spec-level completeness: all six required trajectory categories exist.
    pub fn verify_completeness(&self) -> Result<(), KernelError> {
        if self.system_prompt().is_none() {
            return Err(KernelError::InvalidTrace("system prompt is missing".into()));
        }
        if self.skill_manifest().is_none() {
            return Err(KernelError::InvalidTrace("skill manifest is missing".into()));
        }
        if self.thinking_traces().is_empty() {
            return Err(KernelError::InvalidTrace("thinking trace is missing".into()));
        }
        if self.tool_calls().is_empty() || self.tool_outputs().is_empty() {
            return Err(KernelError::InvalidTrace(
                "tool calls/outputs are missing".into(),
            ));
        }
        if self.verifier_results().is_empty() {
            return Err(KernelError::InvalidTrace("verifier results are missing".into()));
        }
        if self.final_artifacts().is_empty() {
            return Err(KernelError::InvalidTrace("final artifact hashes are missing".into()));
        }
        self.verify_integrity()
    }

    /// Re-hash artifacts on disk to prove the recorded final hashes are real.
    pub fn verify_final_artifact_files(&self) -> Result<(), KernelError> {
        for artifact in self.final_artifacts() {
            let path = Path::new(&artifact.path);
            let actual = ArtifactHash::from_file(path)?;
            if actual.sha256 != artifact.sha256 || actual.size_bytes != artifact.size_bytes {
                return Err(KernelError::Sha256Mismatch {
                    expected: artifact.sha256.clone(),
                    actual: actual.sha256,
                });
            }
        }
        Ok(())
    }

    pub fn all_verifiers_passed(&self) -> bool {
        let results = self.verifier_results();
        !results.is_empty()
            && results.iter().all(|result| match result {
                TraceEventKind::VerifierResult { passed, .. } => *passed,
                _ => false,
            })
    }
}

/// Convenience: SHA-256 of a tool output string, matching the recorded digest.
pub fn tool_output_sha256(output: &str) -> String {
    sha256_hex(output.as_bytes())
}

/// Rebuild a lookup of tool call ids -> canonical argument digests.
pub fn index_tool_calls(replay: &TrajectoryReplay) -> HashMap<String, String> {
    let mut index = HashMap::new();
    for event in replay.events() {
        if let TraceEventKind::ToolCall {
            call_id,
            arguments_sha256,
            ..
        } = &event.kind
        {
            index.insert(call_id.clone(), arguments_sha256.clone());
        }
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::{HarnessStage, ReviewerVerdict};

    fn workspace(label: &str) -> PathBuf {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("kernel-tests")
            .join(label);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn recorder(label: &str) -> TrajectoryRecorder {
        TrajectoryRecorder::for_workspace("task-trace", workspace(label))
            .unwrap()
            .with_fixed_timestamp("2026-01-01T00:00:00Z")
    }

    fn skill() -> ActiveSkillRecord {
        ActiveSkillRecord {
            skill_id: "executive-memo".into(),
            version: "1.0.0".into(),
            sha256_tree: sha256_hex(b"skill tree"),
            declared_capabilities: vec!["office.docx.read".into()],
        }
    }

    fn fill(recorder: &mut TrajectoryRecorder, artifact_hash: &str) {
        recorder
            .record_system_prompt("You are an untrusted planner. Obey policy.")
            .unwrap();
        recorder.record_skill_manifest(vec![skill()]).unwrap();
        recorder.record_thinking("Need to verify the staged brief").unwrap();
        recorder
            .record_tool_call("call-1", "evidence.read", &serde_json::json!({"matter": "m1"}))
            .unwrap();
        recorder
            .record_tool_output(
                "call-1",
                "evidence.read",
                "{\"source\":\"s1\"}",
                OutputTrust::TrustedDeterministicTool,
            )
            .unwrap();
        let subagent = UntrustedSubagentOutput {
            subagent_id: "review-1".into(),
            parent_task_id: "task-trace".into(),
            matter_id: "m1".into(),
            content: "No unsupported claims".into(),
            artifact_sha256: vec![artifact_hash.to_string()],
            trust: OutputTrust::UntrustedSubagentOutput,
            steps_used: 2,
            tokens_used: 40,
            produced_at_utc: "2026-01-01T00:00:00Z".into(),
        };
        recorder
            .record_tool_call("call-2", "subagent.review", &serde_json::json!({"brief": artifact_hash}))
            .unwrap();
        recorder
            .record_subagent_output("call-2", "subagent.review", &subagent)
            .unwrap();
        recorder
            .record_verifier_result(
                "schema",
                "schema-verifier",
                true,
                "schema ok",
                vec![artifact_hash.to_string()],
            )
            .unwrap();
        recorder
            .record_reviewer_verdict(
                "review-1",
                ReviewerVerdict::Pass,
                "facts entail source ledger",
            )
            .unwrap();
        recorder
            .record_stage_transition(HarnessStage::Verify, HarnessStage::ReviewCommit, "key-1")
            .unwrap();
    }

    #[test]
    fn full_trace_is_canonical_replayable_and_contains_all_required_data() {
        let dir = workspace("full-trace");
        let artifact_path = dir.join("brief.md");
        std::fs::write(&artifact_path, b"final brief bytes").unwrap();
        let artifact = ArtifactHash::from_file(&artifact_path).unwrap();
        let mut recorder = recorder("full-trace");
        fill(&mut recorder, &artifact.sha256);
        recorder.record_final_artifact(&artifact).unwrap();

        let replay = recorder.replay().unwrap();
        replay.verify_completeness().unwrap();
        replay.verify_final_artifact_files().unwrap();
        assert!(replay.all_verifiers_passed());
        assert_eq!(replay.stage_sequence().len(), 1);
        assert_eq!(replay.thinking_traces()[0], "<|content_thinking|>Need to verify the staged brief<|/content_thinking|>");
        assert_eq!(replay.system_prompt().unwrap(), "You are an untrusted planner. Obey policy.");
        assert_eq!(replay.skill_manifest().unwrap().0.len(), 1);
        assert_eq!(replay.verifier_results().len(), 1);
        assert_eq!(replay.final_artifacts()[0].sha256, artifact.sha256);
        let calls = index_tool_calls(&replay);
        assert_eq!(calls.len(), 2);
        assert!(calls.contains_key("call-2"));

        let raw = std::fs::read_to_string(recorder.trace_path()).unwrap();
        assert_eq!(raw.lines().count(), recorder.events().len());
        assert!(raw.contains("<|content_thinking|>"));
        assert!(raw.contains("\"UntrustedSubagentOutput\""));
        assert!(raw.contains(&artifact.sha256));
        assert!(raw.contains("\"event_type\":\"verifier_result\""));
        for line in raw.lines() {
            let event: serde_json::Value = serde_json::from_str(line).unwrap();
            assert!(event.get("seq").is_some());
        }
    }

    #[test]
    fn identical_events_produce_byte_identical_traces() {
        let mut first = recorder("determinism-a");
        let mut second = recorder("determinism-b");
        let hash = sha256_hex(b"staged");
        fill(&mut first, &hash);
        fill(&mut second, &hash);
        first.record_final_artifact(&ArtifactHash {
            path: "brief.md".into(),
            sha256: hash.clone(),
            size_bytes: 5,
        }).unwrap();
        second.record_final_artifact(&ArtifactHash {
            path: "brief.md".into(),
            sha256: hash,
            size_bytes: 5,
        }).unwrap();
        let left = std::fs::read(first.trace_path()).unwrap();
        let right = std::fs::read(second.trace_path()).unwrap();
        assert_eq!(left, right);
        assert_eq!(parse_trace_jsonl(&String::from_utf8(left).unwrap()).unwrap(), first.events().to_vec());
    }

    #[test]
    fn thinking_is_framed_once_and_prompt_hash_matches() {
        let mut recorder = recorder("framing");
        let framed = format!("{THINKING_OPEN}inner{THINKING_CLOSE}");
        recorder.record_thinking(&framed).unwrap();
        recorder.record_system_prompt("prompt").unwrap();
        let replay = recorder.replay().unwrap();
        assert_eq!(replay.thinking_traces(), vec![framed.as_str()]);
        assert_eq!(sha256_hex(b"prompt"), sha256_hex(replay.system_prompt().unwrap().as_bytes()));
    }

    #[test]
    fn replay_rejects_malformed_lines_bad_seq_and_unpaired_output() {
        assert!(matches!(parse_trace_line("not json"), Err(KernelError::Json(_))));
        assert!(matches!(parse_trace_line(""), Err(KernelError::InvalidTrace(_))));

        let mut trace_recorder = recorder("bad-seq");
        trace_recorder.record_system_prompt("prompt").unwrap();
        trace_recorder.record_skill_manifest(vec![skill()]).unwrap();
        let mut contents = std::fs::read_to_string(trace_recorder.trace_path()).unwrap();
        let mut lines: Vec<String> = contents.lines().map(str::to_string).collect();
        let mut event: serde_json::Value = serde_json::from_str(&lines[1]).unwrap();
        event["seq"] = serde_json::json!(99);
        lines[1] = event.to_string();
        contents = lines.join("\n");
        contents.push('\n');
        let replay = TrajectoryReplay::new(trace_recorder.trace_path().to_path_buf(), parse_trace_jsonl(&contents).unwrap()).unwrap();
        assert!(matches!(replay.verify_integrity(), Err(KernelError::InvalidTrace(_))));

        let mut unpaired_recorder = recorder("unpaired");
        unpaired_recorder.record_system_prompt("prompt").unwrap();
        unpaired_recorder.record_tool_output("orphan", "tool", "out", OutputTrust::TrustedDeterministicTool).unwrap();
        assert!(matches!(unpaired_recorder.replay().unwrap().verify_integrity(), Err(KernelError::InvalidTrace(_))));
    }

    #[test]
    fn completeness_and_artifact_hash_tampering_are_detected() {
        let dir = workspace("tamper");
        let artifact_path = dir.join("artifact.bin");
        std::fs::write(&artifact_path, b"original").unwrap();
        let artifact = ArtifactHash::from_file(&artifact_path).unwrap();
        let mut recorder = recorder("tamper");
        fill(&mut recorder, &artifact.sha256);
        recorder.record_final_artifact(&artifact).unwrap();

        // Change a recorded hash so it no longer matches the manifest digest.
        let mut events = recorder.replay().unwrap().events().to_vec();
        let last = events.len() - 1;
        if let TraceEventKind::FinalArtifact { sha256, .. } = &mut events[last].kind {
            *sha256 = sha256_hex(b"tampered");
        }
        let replay = TrajectoryReplay::new(recorder.trace_path().to_path_buf(), events).unwrap();
        replay.verify_integrity().unwrap(); // structure still valid
        assert!(matches!(replay.verify_final_artifact_files(), Err(KernelError::Sha256Mismatch { .. })));

        // Omit the system prompt: completeness fails.
        let events: Vec<TraceEvent> = recorder.events()[1..].to_vec();
        let incomplete = TrajectoryReplay::new(recorder.trace_path().to_path_buf(), events).unwrap();
        assert!(matches!(incomplete.verify_completeness(), Err(KernelError::InvalidTrace(_))));
    }

    #[test]
    fn malformed_skill_manifest_and_invalid_hashes_are_rejected() {
        let mut recorder = recorder("bad-manifest");
        let mut bad = skill();
        bad.sha256_tree = "bad".into();
        assert!(recorder.record_skill_manifest(vec![bad]).is_err());
        assert!(recorder
            .record_verifier_result("check", "verifier", true, "ok", vec!["bad".into()])
            .is_err());
        assert!(matches!(
            ArtifactHash {
                path: "x".into(),
                sha256: "short".into(),
                size_bytes: 1
            }
            .validate(),
            Err(KernelError::InvalidSha256(_))
        ));
    }
}
