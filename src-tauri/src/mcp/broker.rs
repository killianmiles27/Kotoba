//! Pinning and rug-pull protection for externally supplied MCP servers.
//!
//! A server is not trusted merely because it can be spawned. Before use, an
//! operator approves a [`PinnedServerRecord`] containing the executable's
//! SHA-256, a canonical SHA-256 over the advertised `tools/list` schemas,
//! the network policy, and the filesystem allowlist. Later launches recompute
//! both digests; any change blocks execution with
//! [`McpBrokerError::RugPullDetected`] until the operator explicitly
//! re-approves a new record. A detected drift remains sticky: restoring the
//! old binary or schema does not silently unblock the server.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Deployment profile used by the MCP pinning checks.
///
/// This mirrors the policy layer's profile vocabulary. It is intentionally
/// local to `mcp/` so the broker remains independently testable and so no
/// policy module implementation detail can weaken the pinning checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentProfile {
    Standard,
    Enterprise,
    HealthcareHipaa,
    DefenseAirgap,
}

/// Explicit alias for callers that need to disambiguate from policy profiles.
pub type McpDeploymentProfile = DeploymentProfile;

impl DeploymentProfile {
    /// `true` only for the hard-zero-egress profile.
    pub const fn is_defense_airgap(self) -> bool {
        matches!(self, Self::DefenseAirgap)
    }
}

impl fmt::Display for DeploymentProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Standard => "standard",
            Self::Enterprise => "enterprise",
            Self::HealthcareHipaa => "healthcare_hipaa",
            Self::DefenseAirgap => "defense_airgap",
        };
        f.write_str(label)
    }
}

/// Network access granted to an MCP server.
///
/// `None` in [`PinnedServerRecord::network_policy`] means `network: none`:
/// the server may only use stdio. `Some` carries an explicit egress
/// allowlist; it is rejected in [`DeploymentProfile::DefenseAirgap`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkPolicy {
    /// Hosts the server is allowed to reach. Empty means no hosts.
    pub allowed_hosts: Vec<String>,
}

impl NetworkPolicy {
    /// Construct an egress policy from host names.
    pub fn hosts<I, S>(hosts: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            allowed_hosts: hosts.into_iter().map(Into::into).collect(),
        }
    }
}

/// Operator-approved pin for one MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedServerRecord {
    pub server_id: String,
    pub binary_path: PathBuf,
    pub binary_sha256: String,
    pub tool_schema_sha256: String,
    /// `None` == `network: none`; `Some` carries an egress allowlist.
    pub network_policy: Option<NetworkPolicy>,
    pub allowed_paths: Vec<PathBuf>,
    pub approved_at_utc: String,
}

impl PinnedServerRecord {
    /// Whether `path` is contained by the approved filesystem allowlist.
    pub fn allows_path(&self, path: &Path) -> bool {
        self.allowed_paths.iter().any(|allowed| path.starts_with(allowed))
    }

    /// Whether this pin grants no network egress at all.
    pub const fn is_offline(&self) -> bool {
        self.network_policy.is_none()
    }
}

/// Which approved fact drifted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriftKind {
    Binary,
    ToolSchema,
}

impl DriftKind {
    /// Stable lowercase label for error messages.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Binary => "binary",
            Self::ToolSchema => "tool_schema",
        }
    }
}

impl fmt::Display for DriftKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Fail-closed errors from [`McpBroker`].
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum McpBrokerError {
    /// The executable or advertised schema changed after approval. Execution
    /// stays blocked until [`McpBroker::reapprove`] records a fresh pin.
    #[error("rug-pull detected for MCP server '{server_id}': {detail}; execution is blocked until re-approval")]
    RugPullDetected { server_id: String, detail: String },
    #[error("MCP server '{server_id}' has no current approval pin")]
    NotApproved { server_id: String },
    #[error("defense_airgap requires network: none, but MCP server '{server_id}' has an egress policy")]
    AirgapNetworkForbidden { server_id: String },
    #[error("invalid approval record for MCP server '{server_id}': {reason}")]
    InvalidRecord { server_id: String, reason: String },
    #[error("tools/list result for MCP server '{server_id}' was malformed: {reason}")]
    InvalidToolsList { server_id: String, reason: String },
    #[error("could not read MCP binary '{}': {error}", path.display())]
    BinaryRead { path: PathBuf, error: String },
}

/// In-memory approval store and launch gate for MCP servers.
#[derive(Debug, Default)]
pub struct McpBroker {
    pinned: BTreeMap<String, PinnedServerRecord>,
    /// Sticky drift blocks. A successful re-approval removes the entry.
    blocked: BTreeMap<String, String>,
}

impl McpBroker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Return the current approval record, if one exists.
    pub fn pinned_record(&self, server_id: &str) -> Option<&PinnedServerRecord> {
        self.pinned.get(server_id)
    }

    /// Whether a previously detected drift is still blocking this server.
    pub fn is_blocked(&self, server_id: &str) -> bool {
        self.blocked.contains_key(server_id)
    }

    /// Reason this server is blocked, if it is blocked.
    pub fn block_reason(&self, server_id: &str) -> Option<&str> {
        self.blocked.get(server_id).map(String::as_str)
    }

    /// Approve a fully formed record and clear any previous drift block.
    pub fn approve(&mut self, record: PinnedServerRecord) -> Result<(), McpBrokerError> {
        let server_id = record.server_id.clone();
        if server_id.trim().is_empty() {
            return Err(McpBrokerError::InvalidRecord {
                server_id,
                reason: "server_id must not be empty".to_string(),
            });
        }
        let mut record = record;
        record.binary_sha256 = normalize_digest(&record.binary_sha256, "binary_sha256", &server_id)?;
        record.tool_schema_sha256 =
            normalize_digest(&record.tool_schema_sha256, "tool_schema_sha256", &server_id)?;
        self.pinned.insert(server_id.clone(), record);
        self.blocked.remove(&server_id);
        Ok(())
    }

    /// Explicit re-approval after a rug pull. This is the only way to clear a
    /// sticky drift block.
    pub fn reapprove(&mut self, record: PinnedServerRecord) -> Result<(), McpBrokerError> {
        self.approve(record)
    }

    /// Forget a server entirely, including any drift block.
    pub fn remove(&mut self, server_id: &str) {
        self.pinned.remove(server_id);
        self.blocked.remove(server_id);
    }

    /// Compute and approve a pin from a `tools/list` JSON-RPC result.
    pub fn approve_tools_list(
        &mut self,
        server_id: impl Into<String>,
        binary_path: impl AsRef<Path>,
        tools_list: &Value,
        network_policy: Option<NetworkPolicy>,
        allowed_paths: Vec<PathBuf>,
        approved_at_utc: impl Into<String>,
    ) -> Result<PinnedServerRecord, McpBrokerError> {
        let server_id = server_id.into();
        let binary_path = binary_path.as_ref().to_path_buf();
        let binary_sha256 = binary_sha256(&binary_path)?;
        let tool_schema_sha256 = tools_list_schema_sha256(tools_list)
            .map_err(|reason| McpBrokerError::InvalidToolsList {
                server_id: server_id.clone(),
                reason: reason.to_string(),
            })?;
        let record = PinnedServerRecord {
            server_id,
            binary_path,
            binary_sha256,
            tool_schema_sha256,
            network_policy,
            allowed_paths,
            approved_at_utc: approved_at_utc.into(),
        };
        self.approve(record.clone())?;
        Ok(record)
    }

    /// Compute and approve a pin from an already-extracted tools array.
    pub fn approve_tools(
        &mut self,
        server_id: impl Into<String>,
        binary_path: impl AsRef<Path>,
        tools: &[Value],
        network_policy: Option<NetworkPolicy>,
        allowed_paths: Vec<PathBuf>,
        approved_at_utc: impl Into<String>,
    ) -> Result<PinnedServerRecord, McpBrokerError> {
        let tools_list = Value::Array(tools.to_vec());
        self.approve_tools_list(
            server_id,
            binary_path,
            &tools_list,
            network_policy,
            allowed_paths,
            approved_at_utc,
        )
    }

    /// Verify an observed `tools/list` result against the pin, applying the
    /// deployment profile's network lock, and record any drift as sticky.
    pub fn authorize(
        &mut self,
        server_id: &str,
        tools_list: &Value,
        profile: DeploymentProfile,
    ) -> Result<(), McpBrokerError> {
        let record = self
            .pinned
            .get(server_id)
            .cloned()
            .ok_or_else(|| McpBrokerError::NotApproved {
                server_id: server_id.to_string(),
            })?;

        if let Some(detail) = self.blocked.get(server_id) {
            return Err(McpBrokerError::RugPullDetected {
                server_id: server_id.to_string(),
                detail: detail.clone(),
            });
        }

        // Hard zero-egress: no network policy is permissible here. Offline
        // pins remain valid in looser profiles.
        if profile.is_defense_airgap() && record.network_policy.is_some() {
            return Err(McpBrokerError::AirgapNetworkForbidden {
                server_id: server_id.to_string(),
            });
        }

        let observed_binary = binary_sha256(&record.binary_path)?;
        if !digest_matches(&record.binary_sha256, &observed_binary) {
            let detail = format!(
                "{} digest changed (approved {}, observed {})",
                DriftKind::Binary,
                record.binary_sha256,
                observed_binary
            );
            self.block(server_id, &detail);
            return Err(McpBrokerError::RugPullDetected {
                server_id: server_id.to_string(),
                detail,
            });
        }

        let observed_schema = tools_list_schema_sha256(tools_list).map_err(|reason| {
            McpBrokerError::InvalidToolsList {
                server_id: server_id.to_string(),
                reason: reason.to_string(),
            }
        })?;
        if !digest_matches(&record.tool_schema_sha256, &observed_schema) {
            let detail = format!(
                "{} digest changed (approved {}, observed {})",
                DriftKind::ToolSchema,
                record.tool_schema_sha256,
                observed_schema
            );
            self.block(server_id, &detail);
            return Err(McpBrokerError::RugPullDetected {
                server_id: server_id.to_string(),
                detail,
            });
        }

        Ok(())
    }

    /// Verify an already-extracted tools array.
    pub fn authorize_tools(
        &mut self,
        server_id: &str,
        tools: &[Value],
        profile: DeploymentProfile,
    ) -> Result<(), McpBrokerError> {
        self.authorize(server_id, &Value::Array(tools.to_vec()), profile)
    }

    fn block(&mut self, server_id: &str, detail: &str) {
        self.blocked.insert(server_id.to_string(), detail.to_string());
    }
}

fn normalize_digest(raw: &str, field: &str, server_id: &str) -> Result<String, McpBrokerError> {
    let trimmed = raw.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(McpBrokerError::InvalidRecord {
            server_id: server_id.to_string(),
            reason: format!("{field} must be 64 hex characters"),
        });
    }
    Ok(trimmed.to_ascii_lowercase())
}

fn digest_matches(approved: &str, observed: &str) -> bool {
    approved.eq_ignore_ascii_case(observed)
}

/// SHA-256 of a binary file, streamed so large executables do not load into
/// memory.
pub fn binary_sha256(path: &Path) -> Result<String, McpBrokerError> {
    let mut file = File::open(path).map_err(|error| McpBrokerError::BinaryRead {
        path: path.to_path_buf(),
        error: error.to_string(),
    })?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| McpBrokerError::BinaryRead {
                path: path.to_path_buf(),
                error: error.to_string(),
            })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Deterministic JSON representation: object keys are sorted recursively,
/// array order is preserved, and strings/numbers use serde_json's stable
/// encoding.
pub fn canonical_json(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => serde_json::to_string(value).expect("string serialization cannot fail"),
        Value::Array(values) => {
            let parts: Vec<String> = values.iter().map(canonical_json).collect();
            format!("[{}]", parts.join(","))
        }
        Value::Object(object) => {
            let mut entries: Vec<(&String, &Value)> = object.iter().collect();
            entries.sort_by(|(left, _), (right, _)| left.cmp(right));
            let parts: Vec<String> = entries
                .into_iter()
                .map(|(key, value)| {
                    let escaped =
                        serde_json::to_string(key).expect("string serialization cannot fail");
                    format!("{escaped}:{}", canonical_json(value))
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
    }
}

/// Lowercase hex SHA-256 of the canonical JSON for a tools array.
pub fn tools_schema_sha256(tools: &[Value]) -> String {
    let digest = Sha256::digest(canonical_json(&Value::Array(tools.to_vec())).as_bytes());
    hex::encode(digest)
}

/// Lowercase hex SHA-256 of a JSON-RPC `tools/list` result (or a bare array).
pub fn tools_list_schema_sha256(tools_list: &Value) -> Result<String, String> {
    let tools = if let Some(tools) = tools_list.as_array() {
        tools
    } else if let Some(tools) = tools_list.get("tools").and_then(Value::as_array) {
        tools
    } else {
        return Err("expected a tools array or an object with a tools array".to_string());
    };
    Ok(tools_schema_sha256(tools))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static FIXTURE_SEQ: AtomicU64 = AtomicU64::new(0);

    struct BinaryFixture {
        path: PathBuf,
    }

    impl BinaryFixture {
        fn new(contents: &[u8]) -> Self {
            let unique = FIXTURE_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "kotoba-mcp-broker-{}-{unique}.bin",
                std::process::id()
            ));
            fs::write(&path, contents).expect("write fixture binary");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }

        fn rewrite(&self, contents: &[u8]) {
            fs::write(&self.path, contents).expect("rewrite fixture binary");
        }
    }

    impl Drop for BinaryFixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }

    fn tools_v1() -> Value {
        json!({
            "tools": [{
                "name": "read_file",
                "description": "Read one approved file",
                "inputSchema": {
                    "type": "object",
                    "properties": { "path": { "type": "string" } }
                }
            }]
        })
    }

    fn signed_schema(tools: &Value) -> String {
        tools_list_schema_sha256(tools).expect("valid tools/list")
    }

    #[test]
    fn binary_digest_is_sha256_of_file_bytes() {
        let fixture = BinaryFixture::new(b"pinned-binary-v1");
        let digest = binary_sha256(fixture.path()).expect("hash binary");
        // Independently known SHA-256 of the exact bytes above.
        assert_eq!(
            digest,
            "b3d666aa96c84c45062cafd8bd3ff446588045ae48fe251390943c73d36e1ef7"
        );
        assert_eq!(digest.len(), 64);
        assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    #[test]
    fn canonical_json_sorts_object_keys_and_preserves_array_order() {
        assert_eq!(canonical_json(&json!({"b": 1, "a": 2})), r#"{"a":2,"b":1}"#);
        assert_eq!(
            canonical_json(&json!({"z": {"y": 1, "x": [3, 2]}})),
            r#"{"z":{"x":[3,2],"y":1}}"#
        );
        assert_ne!(canonical_json(&json!([1, 2])), canonical_json(&json!([2, 1])));
    }

    #[test]
    fn canonical_schema_digest_ignores_object_key_order() {
        let left = json!({"tools": [{"name": "x", "inputSchema": {"required": ["a"], "type": "object", "properties": {"a": {"type": "string"}}}}]});
        let right = json!({"tools": [{"inputSchema": {"properties": {"a": {"type": "string"}}, "type": "object", "required": ["a"]}, "name": "x"}]});
        assert_eq!(signed_schema(&left), signed_schema(&right));
    }

    #[test]
    fn schema_rug_pull_blocks_execution_until_explicit_reapproval() {
        let fixture = BinaryFixture::new(b"schema-test-binary");
        let approved = tools_v1();
        let mut broker = McpBroker::new();
        let record = broker
            .approve_tools_list(
                "filesystem",
                fixture.path(),
                &approved,
                None,
                vec![fixture.path().parent().expect("temp parent").to_path_buf()],
                "2026-01-01T00:00:00Z",
            )
            .expect("approve pin");

        broker
            .authorize("filesystem", &approved, DeploymentProfile::Standard)
            .expect("approved launch");

        // The server silently broadens `path` from string to any value.
        let mut rug_pull = approved.clone();
        rug_pull["tools"][0]["inputSchema"]["properties"]["path"]["type"] = json!("object");
        let error = broker
            .authorize("filesystem", &rug_pull, DeploymentProfile::Standard)
            .expect_err("schema drift must block");
        match error {
            McpBrokerError::RugPullDetected { server_id, detail } => {
                assert_eq!(server_id, "filesystem");
                assert!(detail.contains("tool_schema"), "unexpected detail: {detail}");
                assert!(detail.contains(record.tool_schema_sha256.as_str()));
            }
            other => panic!("expected RugPullDetected, got {other:?}"),
        }
        assert!(broker.is_blocked("filesystem"));

        // Restoring the original advertised schema must not silently clear
        // the block: only an explicit re-approval may do that.
        let restored = broker
            .authorize("filesystem", &approved, DeploymentProfile::Standard)
            .expect_err("sticky block must remain");
        assert!(matches!(restored, McpBrokerError::RugPullDetected { .. }));

        let mut reapproved = record;
        reapproved.tool_schema_sha256 = signed_schema(&rug_pull);
        broker.reapprove(reapproved).expect("reapprove changed schema");
        assert!(!broker.is_blocked("filesystem"));
        broker
            .authorize("filesystem", &rug_pull, DeploymentProfile::Standard)
            .expect("reapproved server can launch");
    }

    #[test]
    fn binary_digest_mismatch_blocks_execution_until_reapproval() {
        let fixture = BinaryFixture::new(b"original-binary-bytes");
        let tools = tools_v1();
        let mut broker = McpBroker::new();
        let record = broker
            .approve_tools_list(
                "renderer",
                fixture.path(),
                &tools,
                None,
                vec![],
                "2026-01-01T00:00:00Z",
            )
            .expect("approve pin");
        broker
            .authorize("renderer", &tools, DeploymentProfile::Enterprise)
            .expect("approved launch");

        fixture.rewrite(b"attacker-controlled-binary");
        let error = broker
            .authorize("renderer", &tools, DeploymentProfile::Enterprise)
            .expect_err("binary drift must block");
        match error {
            McpBrokerError::RugPullDetected { server_id, detail } => {
                assert_eq!(server_id, "renderer");
                assert!(detail.contains("binary"), "unexpected detail: {detail}");
                assert!(detail.contains(record.binary_sha256.as_str()));
            }
            other => panic!("expected RugPullDetected, got {other:?}"),
        }
        assert!(broker.is_blocked("renderer"));
        assert!(broker.block_reason("renderer").is_some());

        // Put the original bytes back; the drift block is still sticky.
        fixture.rewrite(b"original-binary-bytes");
        let restored = broker
            .authorize("renderer", &tools, DeploymentProfile::Enterprise)
            .expect_err("sticky block must remain");
        assert!(matches!(restored, McpBrokerError::RugPullDetected { .. }));

        // Re-approval of the restored binary is the only unblock path.
        broker.reapprove(record).expect("reapprove");
        assert!(!broker.is_blocked("renderer"));
        broker
            .authorize("renderer", &tools, DeploymentProfile::Enterprise)
            .expect("launch after reapproval");
    }

    #[test]
    fn defense_airgap_forbids_any_network_policy() {
        let fixture = BinaryFixture::new(b"airgap-binary");
        let tools = tools_v1();
        let mut broker = McpBroker::new();
        let mut record = broker
            .approve_tools_list(
                "netserver",
                fixture.path(),
                &tools,
                Some(NetworkPolicy::hosts(["api.example.test"])),
                vec![],
                "2026-01-01T00:00:00Z",
            )
            .expect("approve network-enabled pin");

        let error = broker
            .authorize("netserver", &tools, DeploymentProfile::DefenseAirgap)
            .expect_err("airgap must reject egress policy");
        assert!(matches!(
            error,
            McpBrokerError::AirgapNetworkForbidden { ref server_id } if server_id == "netserver"
        ));
        // A non-air-gap deployment may still use the same explicit policy.
        broker
            .authorize("netserver", &tools, DeploymentProfile::Standard)
            .expect("standard allows declared egress");

        // network: none is the only policy accepted in DefenseAirgap.
        record.network_policy = None;
        broker.reapprove(record).expect("reapprove offline pin");
        broker
            .authorize("netserver", &tools, DeploymentProfile::DefenseAirgap)
            .expect("offline pin launches in airgap");
    }

    #[test]
    fn unapproved_or_missing_server_is_rejected() {
        let fixture = BinaryFixture::new(b"unapproved");
        let mut broker = McpBroker::new();
        let tools = tools_v1();
        let error = broker
            .authorize("ghost", &tools, DeploymentProfile::Standard)
            .expect_err("unapproved server");
        assert!(matches!(error, McpBrokerError::NotApproved { .. }));

        let error = broker.approve_tools_list(
            "ghost",
            fixture.path().join("missing.exe"),
            &tools,
            None,
            vec![],
            "2026-01-01T00:00:00Z",
        );
        assert!(matches!(error, Err(McpBrokerError::BinaryRead { .. })));
    }

    #[test]
    fn invalid_digest_cannot_be_approved() {
        let mut broker = McpBroker::new();
        let fixture = BinaryFixture::new(b"digest-validation");
        let error = broker
            .approve(PinnedServerRecord {
                server_id: "bad".to_string(),
                binary_path: fixture.path().to_path_buf(),
                binary_sha256: "not-a-digest".to_string(),
                tool_schema_sha256: signed_schema(&tools_v1()),
                network_policy: None,
                allowed_paths: vec![],
                approved_at_utc: "2026-01-01T00:00:00Z".to_string(),
            })
            .expect_err("invalid digest");
        assert!(matches!(error, McpBrokerError::InvalidRecord { .. }));
    }

    #[test]
    fn allowed_paths_are_recorded_and_queryable() {
        let fixture = BinaryFixture::new(b"path-test");
        let approved = PathBuf::from("C:/allowed/mcp");
        let record = PinnedServerRecord {
            server_id: "paths".to_string(),
            binary_path: fixture.path().to_path_buf(),
            binary_sha256: binary_sha256(fixture.path()).expect("digest"),
            tool_schema_sha256: signed_schema(&tools_v1()),
            network_policy: None,
            allowed_paths: vec![approved.clone()],
            approved_at_utc: "2026-01-01T00:00:00Z".to_string(),
        };
        assert!(record.allows_path(&approved.join("notes.txt")));
        assert!(!record.allows_path(Path::new("C:/elsewhere/notes.txt")));
        assert!(record.is_offline());
    }
}
