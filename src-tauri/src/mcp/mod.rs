//! MCP plugin hub: health probing plus a small JSON-RPC 2.0 stdio client.
//!
//! Two layers live here:
//!
//! * [`probe_mcp_command`] answers "is the configured executable actually
//!   installed?" synchronously and without spawning a process, so the probe
//!   can never hang the UI.
//! * [`list_server_tools`] / [`call_server_tool`] speak JSON-RPC 2.0 over a
//!   spawned server's stdio: spawn, `initialize`, `notifications/initialized`,
//!   then `tools/list` or `tools/call`, reading newline-delimited JSON
//!   responses. Every exchange is time-boxed and the child is killed on the
//!   way out, so a misbehaving server cannot wedge the caller.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::future::Future;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::watch;

// Hardened pinning/credential subsystems. All pre-existing public items in
// this module remain unchanged; these are additive modules and re-exports.
pub mod broker;
pub mod creds;

pub use broker::{
    binary_sha256, canonical_json, tools_list_schema_sha256, tools_schema_sha256,
    DeploymentProfile, DriftKind, McpBroker, McpBrokerError, McpDeploymentProfile, NetworkPolicy,
    PinnedServerRecord,
};
pub use creds::{CredentialBroker, CredentialError, ScopedToken, ServerCredentialPolicy};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpHealth {
    pub available: bool,
    pub message: String,
}

/// One tool advertised by an MCP server through `tools/list`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolSpec {
    pub server_id: String,
    pub server_name: String,
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// Protocol revision announced in `initialize`.
const PROTOCOL_VERSION: &str = "2024-11-05";
const CLIENT_NAME: &str = "kotoba";
/// Whole-exchange deadlines: listing is quick, tool calls may not be.
const LIST_TIMEOUT: Duration = Duration::from_secs(6);
const CALL_TIMEOUT: Duration = Duration::from_secs(15);
/// A single stdin write must never be able to block the caller.
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
/// A single stdout line read must never block the caller either: a silent
/// server would otherwise hang every caller that forgets the outer deadline.
/// Must stay above CALL_TIMEOUT (15s) and broker EXECUTE_TIMEOUT (30s) so
/// legitimate long tool calls are not cut off early.
const READ_TIMEOUT: Duration = Duration::from_secs(35);
/// Upper bound on responses parked for other ids. A misbehaving server can
/// otherwise stream unmatched replies until the caller's deadline.
const MAX_PENDING_MESSAGES: usize = 64;
/// Upper bound on `tools/list` pages followed via `nextCursor`.
const MAX_TOOL_PAGES: usize = 5;

/// Check whether `command` resolves to an executable without executing it.
///
/// `command` may be a bare name (`npx`, `node`, `uvx`, `python`) resolved
/// against `PATH`, a bare name with extension (`npx.cmd`, `python.exe`),
/// or a path containing `/` or `\\` (absolute or relative) checked
/// directly on disk. A command string with arguments (`"npx -y pkg"`)
/// probes only its first token. Never spawns a process; safe to call
/// from a sync IPC handler.
pub fn probe_mcp_command(command: &str) -> McpHealth {
    let raw = command.trim();
    if raw.is_empty() {
        return McpHealth {
            available: false,
            message: "No command configured for this server.".to_string(),
        };
    }
    // Probe only the first token so "npx -y pkg" probes `npx`.
    let binary = raw.split_whitespace().next().unwrap_or(raw).trim();
    if binary.is_empty() {
        return McpHealth {
            available: false,
            message: format!("Could not parse command: '{command}'"),
        };
    }

    // Path-like values are checked directly on disk.
    let is_path_like = binary.contains('/') || binary.contains('\\');
    if is_path_like {
        let path = Path::new(binary);
        if path.is_file() {
            return McpHealth {
                available: true,
                message: format!("Found executable at '{}'.", binary),
            };
        }
        return McpHealth {
            available: false,
            message: format!(
                "Executable not found at '{}'. Check the path or install the MCP server.",
                binary
            ),
        };
    }

    // Bare names: search PATH directly (no process spawn).
    if let Some(found) = find_on_path(binary) {
        return McpHealth {
            available: true,
            message: format!("'{}' found on PATH at '{}'.", binary, found),
        };
    }
    McpHealth {
        available: false,
        message: format!(
            "'{}' not found on PATH. Install it (e.g. Node.js for `npx`) and retry.",
            binary
        ),
    }
}

fn find_on_path(binary: &str) -> Option<String> {
    let path_var = std::env::var_os("PATH")?;
    let candidates = path_candidates(binary);
    for dir in std::env::split_paths(&path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for candidate in &candidates {
            let full = dir.join(candidate);
            if full.is_file() {
                return Some(full.to_string_lossy().to_string());
            }
        }
    }
    None
}

fn path_candidates(binary: &str) -> Vec<String> {
    let mut out = vec![binary.to_string()];
    #[cfg(windows)]
    {
        let lower = binary.to_lowercase();
        if !lower.ends_with(".exe")
            && !lower.ends_with(".cmd")
            && !lower.ends_with(".bat")
            && !lower.ends_with(".com")
        {
            out.push(format!("{binary}.exe"));
            out.push(format!("{binary}.cmd"));
            out.push(format!("{binary}.bat"));
            out.push(format!("{binary}.com"));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// JSON-RPC 2.0 stdio client
// ---------------------------------------------------------------------------

/// Spawn `command` with `args`, complete the MCP handshake, and return the
/// tools advertised by `tools/list`.
///
/// The exchange (spawn + handshake + listing) is bounded by a 6 second
/// deadline and the child process is killed and reaped before returning,
/// on every path.
///
/// Server identity in the returned specs is derived from the command line:
/// for launchers such as `npx`/`uvx` the package argument names the server,
/// otherwise the executable's file stem is used.
pub async fn list_server_tools(command: &str, args: &[String]) -> Result<Vec<McpToolSpec>, String> {
    list_server_tools_with_env(command, args, &[]).await
}

/// Like [`list_server_tools`], but pass `envs` to the child process.
pub async fn list_server_tools_with_env(
    command: &str,
    args: &[String],
    envs: &[(String, String)],
) -> Result<Vec<McpToolSpec>, String> {
    let (binary, inline_args) = split_command(command)?;
    let (server_id, server_name) = server_identity(&binary, &inline_args, args);

    let mut session = McpSession::spawn(&binary, &inline_args, args, envs)?;
    let outcome = tokio::time::timeout(LIST_TIMEOUT, async {
        session.initialize().await?;
        session.list_tools().await
    })
    .await;
    session.shutdown().await;

    let tools = match outcome {
        Ok(result) => result?,
        Err(_) => {
            return Err(format!(
                "MCP server '{binary}' did not answer tools/list within {}s",
                LIST_TIMEOUT.as_secs()
            ))
        }
    };

    Ok(tools
        .into_iter()
        .filter_map(|tool| {
            let name = tool.get("name").and_then(Value::as_str)?.trim().to_string();
            if name.is_empty() {
                return None;
            }
            Some(McpToolSpec {
                server_id: server_id.clone(),
                server_name: server_name.clone(),
                name,
                description: tool
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                input_schema: tool
                    .get("inputSchema")
                    .cloned()
                    .unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
            })
        })
        .collect())
}

/// Spawn `command` with `args`, complete the MCP handshake, and invoke
/// `tool_name` through `tools/call`, returning the call's `result` payload.
///
/// The exchange is bounded by a 15 second deadline and the child process is
/// killed and reaped before returning, on every path.
pub async fn call_server_tool(
    command: &str,
    args: &[String],
    tool_name: &str,
    arguments: Value,
) -> Result<Value, String> {
    call_server_tool_with_env(command, args, &[], tool_name, arguments).await
}

/// Like [`call_server_tool`], but pass `envs` to the child process.
pub async fn call_server_tool_with_env(
    command: &str,
    args: &[String],
    envs: &[(String, String)],
    tool_name: &str,
    arguments: Value,
) -> Result<Value, String> {
    let tool_name = tool_name.trim().to_string();
    if tool_name.is_empty() {
        return Err("MCP tool name must not be empty".to_string());
    }
    let (binary, inline_args) = split_command(command)?;

    let mut session = McpSession::spawn(&binary, &inline_args, args, envs)?;
    let outcome = tokio::time::timeout(CALL_TIMEOUT, async {
        session.initialize().await?;
        session.call_tool(&tool_name, arguments).await
    })
    .await;
    session.shutdown().await;

    match outcome {
        Ok(result) => result,
        Err(_) => Err(format!(
            "MCP server '{binary}' did not answer tools/call within {}s",
            CALL_TIMEOUT.as_secs()
        )),
    }
}

/// Split a configured command into `(binary, inline args)`.
///
/// A command string may carry its own arguments (`"npx -y pkg"`); only the
/// first token is the executable and the remainder is prepended to the
/// caller-supplied `args`, matching [`probe_mcp_command`]'s first-token rule.
fn split_command(command: &str) -> Result<(String, Vec<String>), String> {
    let mut tokens = command.split_whitespace();
    let binary = tokens.next().unwrap_or_default().trim().to_string();
    if binary.is_empty() {
        return Err("No command configured for this MCP server.".to_string());
    }
    Ok((binary, tokens.map(str::to_string).collect()))
}

/// Parse a stored server's `env_json` into environment pairs for the child.
///
/// Empty/whitespace input and `{}` yield no variables. Invalid JSON and
/// JSON that is not an object are ignored (with a warning) so a malformed
/// stored value can never prevent a server from starting. Inside an
/// object, only string-to-string pairs are kept; non-string values and
/// keys that cannot be environment names (empty, or containing `=` or a
/// NUL) are skipped.
fn parse_env_json(env_json: &str) -> Vec<(String, String)> {
    let trimmed = env_json.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let value: Value = match serde_json::from_str(trimmed) {
        Ok(value) => value,
        Err(err) => {
            tracing::warn!(target: "kotoba::mcp", error = %err, "ignoring invalid MCP server env_json");
            return Vec::new();
        }
    };
    let Some(object) = value.as_object() else {
        tracing::warn!(target: "kotoba::mcp", "ignoring non-object MCP server env_json");
        return Vec::new();
    };
    let mut envs = Vec::new();
    let mut skipped = false;
    for (key, value) in object {
        let Some(value) = value.as_str() else {
            skipped = true;
            continue;
        };
        if key.is_empty() || key.contains('=') || key.contains('\0') || value.contains('\0') {
            skipped = true;
            continue;
        }
        envs.push((key.clone(), value.to_string()));
    }
    if skipped {
        tracing::warn!(target: "kotoba::mcp", "skipping non-string or invalid entries in MCP server env_json");
    }
    envs
}

/// Live JSON-RPC session with one server child process.
struct McpSession {
    child: Child,
    stdin: ChildStdin,
    stdout: Lines<BufReader<ChildStdout>>,
    next_id: u64,
    /// Responses that arrived while waiting for a different id.
    pending: VecDeque<Value>,
}

impl McpSession {
    fn spawn(
        binary: &str,
        inline_args: &[String],
        args: &[String],
        envs: &[(String, String)],
    ) -> Result<Self, String> {
        let mut cmd = Command::new(binary);
        cmd.envs(
            envs.iter()
                .map(|(key, value)| (key.as_str(), value.as_str())),
        )
        .args(inline_args)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
        #[cfg(windows)]
        {
            // Keep console-based stdio servers from flashing a window.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("could not start MCP server '{binary}': {e}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| format!("MCP server '{binary}' exposed no stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("MCP server '{binary}' exposed no stdout"))?;
        Ok(Self {
            child,
            stdin,
            stdout: BufReader::new(stdout).lines(),
            next_id: 1,
            pending: VecDeque::new(),
        })
    }

    /// `initialize` request, then the `notifications/initialized` notification.
    async fn initialize(&mut self) -> Result<(), String> {
        let params = json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": CLIENT_NAME, "version": env!("CARGO_PKG_VERSION") },
        });
        let id = self.request("initialize", params).await?;
        self.wait_for_response(id).await?;
        self.notify("notifications/initialized", json!({})).await
    }

    /// `tools/list`, following `nextCursor` pagination up to [`MAX_TOOL_PAGES`].
    async fn list_tools(&mut self) -> Result<Vec<Value>, String> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_TOOL_PAGES {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let id = self.request("tools/list", params).await?;
            let result = self.wait_for_response(id).await?;
            let page = result
                .get("tools")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    format!(
                        "MCP server returned an unexpected tools/list result: {}",
                        truncate(&result.to_string(), 300)
                    )
                })?;
            tools.extend(page.iter().cloned());
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|c| !c.trim().is_empty())
                .map(str::to_string);
            if cursor.is_none() {
                return Ok(tools);
            }
        }
        Ok(tools)
    }

    async fn call_tool(&mut self, tool_name: &str, arguments: Value) -> Result<Value, String> {
        let id = self
            .request(
                "tools/call",
                json!({ "name": tool_name, "arguments": arguments }),
            )
            .await?;
        self.wait_for_response(id).await
    }

    /// Send a JSON-RPC request and return its id.
    async fn request(&mut self, method: &str, params: Value) -> Result<u64, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await?;
        Ok(id)
    }

    /// Send a JSON-RPC notification (no id, no response expected).
    async fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
            .await
    }

    async fn send(&mut self, message: &Value) -> Result<(), String> {
        let mut line = serde_json::to_string(message)
            .map_err(|e| format!("could not encode JSON-RPC message: {e}"))?;
        line.push('\n');
        let write = async {
            self.stdin
                .write_all(line.as_bytes())
                .await
                .map_err(|e| format!("could not write to MCP server: {e}"))?;
            self.stdin
                .flush()
                .await
                .map_err(|e| format!("could not flush MCP server stdin: {e}"))
        };
        match tokio::time::timeout(WRITE_TIMEOUT, write).await {
            Ok(result) => result,
            Err(_) => Err("MCP server did not accept a JSON-RPC message in time".to_string()),
        }
    }

    /// Read newline-delimited JSON until the response matching `id` arrives.
    ///
    /// Non-JSON lines (banners, logs) are skipped; notifications are ignored;
    /// server-initiated requests are answered (pings) or refused; responses
    /// for other ids are parked in `pending`.
    async fn wait_for_response(&mut self, id: u64) -> Result<Value, String> {
        loop {
            let parked = self
                .pending
                .iter()
                .position(|message| message.get("id").and_then(Value::as_u64) == Some(id));
            if let Some(position) = parked {
                let message = self
                    .pending
                    .remove(position)
                    .expect("index came from position");
                return response_result(message);
            }

            let line = match tokio::time::timeout(READ_TIMEOUT, self.stdout.next_line()).await {
                Ok(Ok(Some(line))) => line,
                Ok(Ok(None)) => return Err("MCP server closed stdout before answering".to_string()),
                Ok(Err(e)) => return Err(format!("could not read from MCP server: {e}")),
                Err(_) => {
                    return Err(format!(
                        "MCP server did not answer within {}s",
                        READ_TIMEOUT.as_secs()
                    ))
                }
            };
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let message: Value = match serde_json::from_str(line) {
                Ok(message) => message,
                Err(_) => {
                    tracing::debug!(target: "kotoba::mcp", line = %truncate(line, 200), "skipping non-JSON line from MCP server");
                    continue;
                }
            };

            let Some(message_id) = message.get("id").and_then(Value::as_u64) else {
                // Notification from the server: nothing to do.
                continue;
            };
            if message.get("method").is_some() {
                self.answer_server_request(message_id, &message).await?;
                continue;
            }
            if message_id == id {
                return response_result(message);
            }
            park_pending(&mut self.pending, message)?;
        }
    }

    async fn answer_server_request(&mut self, id: u64, message: &Value) -> Result<(), String> {
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let reply = if method == "ping" {
            json!({ "jsonrpc": "2.0", "id": id, "result": {} })
        } else {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("unsupported client method: {method}") },
            })
        };
        self.send(&reply).await
    }

    /// Close stdin, then kill and reap the child so nothing outlives the call.
    async fn shutdown(&mut self) {
        let _ = tokio::time::timeout(Duration::from_millis(200), async {
            let _ = self.stdin.shutdown().await;
        })
        .await;
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
    }
}

/// Park a response that arrived for a different id, refusing to grow the queue
/// without bound. A misbehaving server that floods unmatched responses gets a
/// protocol error instead of unbounded memory growth.
fn park_pending(pending: &mut VecDeque<Value>, message: Value) -> Result<(), String> {
    if pending.len() >= MAX_PENDING_MESSAGES {
        return Err(format!(
            "MCP server sent more than {MAX_PENDING_MESSAGES} responses for unknown request ids"
        ));
    }
    pending.push_back(message);
    Ok(())
}

/// Unwrap a JSON-RPC response, mapping an `error` object to a message.
fn response_result(response: Value) -> Result<Value, String> {
    if let Some(error) = response.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        return Err(match error.get("code").and_then(Value::as_i64) {
            Some(code) => format!("MCP error {code}: {message}"),
            None => format!("MCP error: {message}"),
        });
    }
    response.get("result").cloned().ok_or_else(|| {
        format!(
            "MCP response carried neither result nor error: {}",
            truncate(&response.to_string(), 300)
        )
    })
}

/// Derive `(server_id, server_name)` from the command line.
fn server_identity(binary: &str, inline_args: &[String], args: &[String]) -> (String, String) {
    let stem = Path::new(binary)
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .filter(|stem| !stem.trim().is_empty())
        .unwrap_or_else(|| "mcp".to_string());

    let is_launcher = matches!(
        stem.to_ascii_lowercase().as_str(),
        "npx" | "pnpx" | "bunx" | "uvx" | "uv" | "npm" | "bun" | "deno"
    );
    let name = if is_launcher {
        inline_args
            .iter()
            .chain(args.iter())
            .rev()
            .find(|arg| !arg.trim_start().starts_with('-'))
            .cloned()
            .unwrap_or_else(|| stem.clone())
    } else {
        stem.clone()
    };

    (slugify(&format!("{stem}-{name}")), name)
}

fn slugify(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut pending_dash = false;
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.push(ch.to_ascii_lowercase());
        } else {
            pending_dash = true;
        }
    }
    if out.is_empty() {
        "mcp-server".to_string()
    } else {
        out
    }
}

// ---------------------------------------------------------------------------
// Tool discovery / execution over stored (enabled) MCP servers
// ---------------------------------------------------------------------------

/// Per-server deadline for `tools/list` during discovery. Kept below
/// [`LIST_TIMEOUT`] so one slow server cannot stall the agent loop.
const DISCOVER_TIMEOUT: Duration = Duration::from_secs(4);
/// Outer deadline for a single `tools/call` via [`execute_mcp_tool`].
const EXECUTE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long [`discover_enabled_mcp_tools`] results are cached in memory.
const DISCOVER_CACHE_TTL: Duration = Duration::from_secs(60);
/// Namespace prefix for every discovered MCP tool: `mcp__{server_tool_prefix}__{tool}`.
pub const MCP_TOOL_PREFIX: &str = "mcp__";

type ToolDefinitions = Vec<crate::providers::ToolDefinition>;

/// Outcome of one discovery refresh. The variants preserve the failure
/// classes of the pre-single-flight code: a loaded server list is
/// publishable even when individual servers failed, while a failed
/// server list must never be cached.
#[derive(Clone)]
enum DiscoveryOutcome {
    /// The enabled-server list loaded; `tools` may be partial or empty
    /// because individual servers failed to spawn / timed out.
    Cached(ToolDefinitions),
    /// The enabled-server list itself could not be loaded. Callers in
    /// this flight receive the (empty) tools, but nothing is cached,
    /// so the next call retries discovery.
    Uncached(ToolDefinitions),
}

/// One in-flight shared refresh. Waiters hold clones of `result`'s
/// receiver, so dropping/cancelling one waiter never cancels the
/// refresh for the others, and the receiver retains the sent value
/// even if a waiter starts waiting after the refresh finished.
struct DiscoveryFlight {
    id: u64,
    generation: u64,
    started_at: Instant,
    result: watch::Receiver<Option<DiscoveryOutcome>>,
}

#[derive(Default)]
struct DiscoveryState {
    /// `(published_at, tools)`; fresh while `published_at` is within
    /// [`DISCOVER_CACHE_TTL`]. Tools are kept sorted by name, as before.
    cache: Option<(Instant, ToolDefinitions)>,
    /// Bumped by [`invalidate_mcp_tool_cache`] on every config mutation.
    generation: u64,
    next_flight_id: u64,
    flight: Option<DiscoveryFlight>,
}

fn discovery_state() -> Arc<Mutex<DiscoveryState>> {
    static STATE: OnceLock<Arc<Mutex<DiscoveryState>>> = OnceLock::new();
    STATE
        .get_or_init(|| Arc::new(Mutex::new(DiscoveryState::default())))
        .clone()
}

/// Lock the discovery state without ever panicking on a poisoned mutex.
/// The previous code silently skipped caching when the lock was
/// poisoned; recovering the inner state keeps single-flight usable
/// instead of turning poison into empty tool results. Callers must
/// never hold this guard across an `.await`.
fn lock_discovery_state(
    state: &Mutex<DiscoveryState>,
) -> std::sync::MutexGuard<'_, DiscoveryState> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn fresh_cached_tools(state: &DiscoveryState) -> Option<ToolDefinitions> {
    state
        .cache
        .as_ref()
        .filter(|(cached_at, _)| cached_at.elapsed() < DISCOVER_CACHE_TTL)
        .map(|(_, tools)| tools.clone())
}

/// Drop the in-memory discovery cache (e.g. after enabling/disabling a
/// server or editing its command/args, so the next agent turn re-discovers).
///
/// Any in-flight refresh is detached, not cancelled: its waiters keep
/// their receiver clones and re-check state when it finishes, and the
/// refresh itself sees the bumped generation / missing flight and does
/// not publish its (now possibly stale) result. Callers arriving after
/// this point start or join a fresh flight for the new configuration.
pub fn invalidate_mcp_tool_cache() {
    invalidate_discovery_state(&discovery_state());
}

fn invalidate_discovery_state(state: &Mutex<DiscoveryState>) {
    let mut state = lock_discovery_state(state);
    state.cache = None;
    state.generation = state.generation.wrapping_add(1);
    state.flight = None;
}

/// Publish a finished flight's outcome, but only if it is still the
/// current flight for its generation. Results from flights detached by
/// [`invalidate_mcp_tool_cache`] or by flight expiration are dropped
/// here instead of overwriting newer cache/flight state.
fn finish_discovery_flight(
    state: &Mutex<DiscoveryState>,
    flight_id: u64,
    generation: u64,
    outcome: &DiscoveryOutcome,
) {
    let mut state = lock_discovery_state(state);
    let is_current = state.flight.as_ref().map_or(false, |flight| {
        flight.id == flight_id && flight.generation == generation
    });
    if !is_current {
        return;
    }
    if let DiscoveryOutcome::Cached(tools) = outcome {
        state.cache = Some((Instant::now(), tools.clone()));
    }
    state.flight = None;
}

/// Keep only characters accepted by the OpenAI / Anthropic / Mistral
/// tool-name regexes (`^[a-zA-Z0-9_-]+$`); map everything else to `_`.
fn sanitize_tool_name_part(value: &str) -> String {
    let sanitized: String = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = sanitized.trim_matches('_');
    if trimmed.is_empty() {
        "tool".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Deterministic, collision-resistant namespace segment for a stored
/// server: the sanitized server id (the "slug", up to 20 chars) followed
/// by the first 8 hex chars of the SHA-256 digest of the full id, e.g.
/// `550e8400-e29b-41d4-a-a3a9e1ed`.
///
/// The old scheme truncated the sanitized id to its first 8 chars, so
/// two UUIDs sharing an 8-char prefix (or any ids sharing a prefix)
/// produced the same tool namespace and shadowed each other. The digest
/// is computed over the *full* id, so ids that agree on their first 20
/// slug chars still get different prefixes. This is the single source of
/// truth for both tool listing ([`namespaced_tool_name`]) and tool-call
/// routing ([`execute_mcp_tool`]), which must always agree.
fn server_tool_prefix(server_id: &str) -> String {
    let sanitized = sanitize_tool_name_part(server_id);
    let truncated: String = sanitized.chars().take(20).collect();
    let slug = truncated.trim_end_matches(|c| c == '-' || c == '_');
    let slug = if slug.is_empty() { "server" } else { slug };
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(server_id.as_bytes());
    let hex: String = digest
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{slug}-{hex}")
}

fn namespaced_tool_name(server_id: &str, tool_name: &str) -> String {
    format!(
        "{MCP_TOOL_PREFIX}{}__{}",
        server_tool_prefix(server_id),
        sanitize_tool_name_part(tool_name)
    )
}

fn enabled_servers(
    db: &crate::storage::Database,
) -> Result<Vec<crate::storage::McpServer>, String> {
    db.list_mcp_servers()
        .map(|servers| servers.into_iter().filter(|s| s.enabled).collect())
        .map_err(|e| e.to_string())
}

fn server_args(server: &crate::storage::McpServer) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(&server.args_json).unwrap_or_default()
}

/// Upper bound a caller waits for one shared refresh. A refresh is
/// already bounded by the per-server [`DISCOVER_TIMEOUT`] (plus the
/// inner [`LIST_TIMEOUT`]), so this only guards against a pathological
/// flight that never finishes; an expired flight is detached and the
/// waiter returns empty (uncached) instead of hanging the agent turn.
const DISCOVERY_FLIGHT_TIMEOUT: Duration = Duration::from_secs(15);

/// Run `refresh` at most once per cache window, sharing its outcome
/// with every concurrent caller (single-flight).
///
/// * The state lock is held only for brief, synchronous check /
///   create / publish steps, never across an `.await`.
/// * The refresh runs in a detached task, so cancelling one waiter
///   does not cancel the refresh for the others.
/// * After joining the flight, the cache is checked again before
///   returning: a publishable outcome is returned from the fresh
///   cache, an uncached (server-list failure) outcome is returned
///   as-is, and a publishable outcome missing from the cache means
///   the generation changed mid-flight, so the caller loops and
///   joins/starts a flight for the current configuration instead of
///   receiving or publishing stale tools.
async fn discover_with_single_flight<F, Fut>(
    state: Arc<Mutex<DiscoveryState>>,
    refresh: F,
) -> ToolDefinitions
where
    F: Fn() -> Fut,
    Fut: Future<Output = DiscoveryOutcome> + Send + 'static,
{
    loop {
        let mut spawn: Option<(u64, u64, watch::Sender<Option<DiscoveryOutcome>>, Fut)> = None;
        let (flight_id, started_at, mut result) = {
            let mut state = lock_discovery_state(&state);
            if let Some(tools) = fresh_cached_tools(&state) {
                return tools;
            }
            // Expire a flight that has outlived its bound: detach it
            // (its detached task will fail the publish check in
            // `finish_discovery_flight`) and fall through to start a
            // fresh flight below.
            if state.flight.as_ref().map_or(false, |flight| {
                flight.started_at.elapsed() >= DISCOVERY_FLIGHT_TIMEOUT
            }) {
                state.flight = None;
            }
            if let Some(flight) = &state.flight {
                (flight.id, flight.started_at, flight.result.clone())
            } else {
                state.next_flight_id = state.next_flight_id.wrapping_add(1);
                let flight_id = state.next_flight_id;
                let generation = state.generation;
                let started_at = Instant::now();
                let (tx, rx) = watch::channel(None);
                state.flight = Some(DiscoveryFlight {
                    id: flight_id,
                    generation,
                    started_at,
                    result: rx.clone(),
                });
                spawn = Some((flight_id, generation, tx, refresh()));
                (flight_id, started_at, rx)
            }
        };
        // Lock released before spawning/awaiting. The detached task
        // publishes (generation-checked) before notifying waiters, so
        // a woken waiter can re-check the cache and see the result.
        if let Some((spawn_id, generation, tx, fut)) = spawn {
            let state_for_task = Arc::clone(&state);
            tokio::spawn(async move {
                let outcome = fut.await;
                finish_discovery_flight(&state_for_task, spawn_id, generation, &outcome);
                let _ = tx.send(Some(outcome));
            });
        }

        let remaining = started_at
            .checked_add(DISCOVERY_FLIGHT_TIMEOUT)
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_default();
        // Clone the outcome out of the `watch::Ref` immediately so the
        // borrow of `result` (and the watch's read lock) ends here.
        let waited = tokio::time::timeout(remaining, result.wait_for(|value| value.is_some()))
            .await
            .map(|recv| recv.map(|value| (*value).clone()));
        match waited {
            Err(_elapsed) => {
                // Flight expired without finishing: detach it so the
                // next caller starts fresh, and return empty without
                // caching (same failure class as a failed refresh).
                let mut state = lock_discovery_state(&state);
                if state
                    .flight
                    .as_ref()
                    .map_or(false, |flight| flight.id == flight_id)
                {
                    state.flight = None;
                }
                return Vec::new();
            }
            Ok(Err(_recv)) => {
                // The detached task ended without sending (e.g. it
                // panicked): clear the dead flight so the next caller
                // retries, and return empty without caching.
                let mut state = lock_discovery_state(&state);
                if state
                    .flight
                    .as_ref()
                    .map_or(false, |flight| flight.id == flight_id)
                {
                    state.flight = None;
                }
                return Vec::new();
            }
            Ok(Ok(value)) => {
                let outcome = match value {
                    Some(outcome) => outcome,
                    None => continue,
                };
                // Check again after joining the flight.
                {
                    let state = lock_discovery_state(&state);
                    if let Some(tools) = fresh_cached_tools(&state) {
                        return tools;
                    }
                }
                match outcome {
                    DiscoveryOutcome::Uncached(tools) => return tools,
                    DiscoveryOutcome::Cached(_) => {
                        // A publishable outcome that is not in the
                        // cache was not published (generation changed
                        // or the flight expired mid-refresh): do not
                        // return or publish it as current. Loop to
                        // re-check the cache and join/start a flight
                        // for the current generation.
                        continue;
                    }
                }
            }
        }
    }
}

/// The actual refresh behind the single flight: list every enabled
/// server's tools concurrently, skipping individual failures.
async fn refresh_enabled_mcp_tools(db: &crate::storage::Database) -> DiscoveryOutcome {
    let servers = match enabled_servers(db) {
        Ok(servers) => servers,
        Err(err) => {
            tracing::warn!(target: "kotoba::mcp", error = %err, "could not list MCP servers for tool discovery");
            return DiscoveryOutcome::Uncached(Vec::new());
        }
    };

    let per_server = servers.iter().map(|server| async move {
        let args = server_args(server);
        let envs = parse_env_json(&server.env_json);
        let listed = tokio::time::timeout(
            DISCOVER_TIMEOUT,
            list_server_tools_with_env(&server.command, &args, &envs),
        )
        .await;
        let specs = match listed {
            Ok(Ok(specs)) => specs,
            Ok(Err(err)) => {
                tracing::warn!(target: "kotoba::mcp", server = %server.name, error = %err, "skipping MCP server during tool discovery");
                return Vec::new();
            }
            Err(_) => {
                tracing::warn!(target: "kotoba::mcp", server = %server.name, "skipping MCP server: tools/list timed out");
                return Vec::new();
            }
        };
        specs
            .into_iter()
            .map(|spec| crate::providers::ToolDefinition {
                name: namespaced_tool_name(&server.id, &spec.name),
                description: format!("[MCP: {}] {}", server.name, spec.description),
                parameters: if spec.input_schema.is_object() {
                    spec.input_schema
                } else {
                    json!({ "type": "object", "properties": {} })
                },
            })
            .collect::<Vec<_>>()
    });
    let mut tools: Vec<crate::providers::ToolDefinition> =
        futures_util::future::join_all(per_server)
            .await
            .into_iter()
            .flatten()
            .collect();
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    DiscoveryOutcome::Cached(tools)
}

/// List tools from every enabled MCP server stored in `db` as
/// [`crate::providers::ToolDefinition`]s ready for an agent turn.
///
/// Each server is queried concurrently with a 4s timeout; servers that
/// fail to spawn, time out, or return no tools are skipped gracefully.
/// Results are cached in memory for 60s (see [`invalidate_mcp_tool_cache`]),
/// and concurrent callers share a single refresh (single-flight) instead
/// of each spawning every server again.
pub async fn discover_enabled_mcp_tools(
    db: &crate::storage::Database,
) -> Vec<crate::providers::ToolDefinition> {
    let db = db.clone();
    discover_with_single_flight(discovery_state(), move || {
        let db = db.clone();
        async move { refresh_enabled_mcp_tools(&db).await }
    })
    .await
}

/// Render a `tools/call` result payload as clean text: the concatenated
/// `text` content items when present, otherwise compact JSON.
fn mcp_result_to_text(result: &Value) -> String {
    if let Some(text) = result.as_str() {
        return text.to_string();
    }
    if let Some(content) = result.get("content").and_then(Value::as_array) {
        let texts: Vec<&str> = content
            .iter()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect();
        if !texts.is_empty() {
            return texts.join("\n");
        }
    }
    result.to_string()
}

/// Execute one namespaced MCP tool
/// (`mcp__{server_tool_prefix}__{tool_name}`) against the matching enabled
/// server stored in `db`, with a 30s timeout.
///
/// Returns the tool result as clean text (or compact JSON when the server
/// returned structured data). Tool-level errors (`isError: true`) and
/// transport failures are returned as `Err`.
pub async fn execute_mcp_tool(
    db: &crate::storage::Database,
    namespaced_name: &str,
    args_json: &str,
) -> Result<String, String> {
    let Some(rest) = namespaced_name.strip_prefix(MCP_TOOL_PREFIX) else {
        return Err(format!("not an MCP tool name: {namespaced_name}"));
    };
    let _ = rest;
    let servers = enabled_servers(db)?;
    // Match by the same reconstructed namespace prefix that tool listing
    // uses ([`server_tool_prefix`], longest first) so tool names
    // containing `__` resolve as unambiguously as possible. Listing and
    // routing share this single helper, so a listed name always routes
    // back to the server that advertised it.
    let mut candidates: Vec<(usize, &crate::storage::McpServer, String)> = servers
        .iter()
        .filter_map(|server| {
            let prefix = format!("{}__", server_tool_prefix(&server.id));
            namespaced_name
                .strip_prefix(MCP_TOOL_PREFIX)
                .and_then(|r| r.strip_prefix(&prefix))
                .filter(|tool| !tool.trim().is_empty())
                .map(|tool| (prefix.len(), server, tool.to_string()))
        })
        .collect();
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    let Some((_, server, tool_name)) = candidates.into_iter().next() else {
        return Err(format!(
            "MCP tool '{namespaced_name}' not found on any enabled MCP server"
        ));
    };

    let trimmed = args_json.trim();
    let arguments: Value = if trimmed.is_empty() {
        json!({})
    } else {
        serde_json::from_str(trimmed).map_err(|e| format!("invalid MCP tool arguments: {e}"))?
    };
    let args = server_args(server);
    let envs = parse_env_json(&server.env_json);
    let result = tokio::time::timeout(
        EXECUTE_TIMEOUT,
        call_server_tool_with_env(&server.command, &args, &envs, &tool_name, arguments),
    )
    .await
    .map_err(|_| {
        format!(
            "MCP tool '{namespaced_name}' timed out after {}s",
            EXECUTE_TIMEOUT.as_secs()
        )
    })??;
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        return Err(mcp_result_to_text(&result));
    }
    Ok(mcp_result_to_text(&result))
}

fn truncate(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_string();
    }
    let head: String = value.chars().take(max).collect();
    format!("{head}...")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn empty_command_is_unavailable() {
        let h = probe_mcp_command("");
        assert!(!h.available);
        let h = probe_mcp_command("   ");
        assert!(!h.available);
    }

    #[test]
    fn missing_path_is_unavailable() {
        let h = probe_mcp_command(r"Z:\kotoba\does-not-exist\mcp.exe");
        assert!(!h.available);
        assert!(h.message.contains("not found"));
    }

    #[test]
    fn unknown_bare_command_is_unavailable() {
        let h = probe_mcp_command("kotoba-definitely-not-a-real-command-xyz");
        assert!(!h.available);
        assert!(h.message.contains("not found on PATH"));
    }

    #[test]
    fn first_token_of_command_with_args_is_probed() {
        // `npx -y pkg` must probe `npx`, not the whole string. Whether
        // `npx` is installed is environment-dependent, but the message
        // must name `npx` (or at least not contain the args string).
        let h = probe_mcp_command("kotoba-definitely-not-a-real-command-xyz -y pkg");
        assert!(!h.available);
        assert!(h
            .message
            .contains("kotoba-definitely-not-a-real-command-xyz"));
        assert!(!h.message.contains("-y pkg"));
    }

    #[test]
    fn command_splits_into_binary_and_inline_args() {
        let (binary, inline) = split_command("npx -y @scope/server").expect("parses");
        assert_eq!(binary, "npx");
        assert_eq!(inline, vec!["-y".to_string(), "@scope/server".to_string()]);
        assert!(split_command("   ").is_err());
    }

    #[test]
    fn server_identity_uses_package_for_launchers() {
        let args = vec![
            "-y".to_string(),
            "@modelcontextprotocol/server-filesystem".to_string(),
        ];
        let (id, name) = server_identity("npx", &[], &args);
        assert_eq!(name, "@modelcontextprotocol/server-filesystem");
        assert!(id.starts_with("npx-"));
        assert!(!id.contains('@'));

        let (_, name) = server_identity("C:/tools/my-server.exe", &[], &[]);
        assert_eq!(name, "my-server");
    }

    #[test]
    fn tool_names_are_sanitized_and_namespaced() {
        assert_eq!(sanitize_tool_name_part("read file.txt"), "read_file_txt");
        assert_eq!(sanitize_tool_name_part("a/b\\c:d"), "a_b_c_d");
        // Slug is the sanitized id truncated to 20 chars
        // (`550e8400-e29b-41d4-a`) plus the first 8 hex chars of the
        // SHA-256 of the full id (`a3a9e1ed`).
        let name = namespaced_tool_name("550e8400-e29b-41d4-a716-446655440000", "sum.values");
        assert_eq!(name, "mcp__550e8400-e29b-41d4-a-a3a9e1ed__sum_values");
        assert!(name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }

    #[test]
    fn parse_env_json_valid_object() {
        let mut envs = parse_env_json(r#"{"API_KEY":"secret","GREETING":"hi there"}"#);
        envs.sort();
        assert_eq!(
            envs,
            vec![
                ("API_KEY".to_string(), "secret".to_string()),
                ("GREETING".to_string(), "hi there".to_string()),
            ]
        );
    }

    #[test]
    fn parse_env_json_empty() {
        assert!(parse_env_json("").is_empty());
        assert!(parse_env_json("   \n  ").is_empty());
        assert!(parse_env_json("{}").is_empty());
    }

    #[test]
    fn parse_env_json_invalid_json() {
        assert!(parse_env_json("{not json").is_empty());
        assert!(parse_env_json("not json at all").is_empty());
        assert!(parse_env_json(r#"{"A":"1""#).is_empty());
    }

    #[test]
    fn parse_env_json_non_object() {
        assert!(parse_env_json("[]").is_empty());
        assert!(parse_env_json(r#"["A=1"]"#).is_empty());
        assert!(parse_env_json(r#""just a string""#).is_empty());
        assert!(parse_env_json("42").is_empty());
        assert!(parse_env_json("null").is_empty());
        assert!(parse_env_json("true").is_empty());
    }

    #[test]
    fn parse_env_json_ignores_non_string_values() {
        let mut envs = parse_env_json(
            r#"{"KEEP":"yes","NUM":42,"BOOL":true,"NIL":null,"LIST":[1],"OBJ":{"a":1}}"#,
        );
        envs.sort();
        assert_eq!(envs, vec![("KEEP".to_string(), "yes".to_string())]);
    }

    #[test]
    fn server_tool_prefix_is_deterministic_and_collision_resistant() {
        let id_a = "550e8400-e29b-41d4-a716-446655440000";
        let id_b = "550e8400-1111-1111-1111-111111111111"; // shares first 8 chars with id_a
        let id_c = "550e8400-e29b-41d4-a716-446655440001"; // shares first 20 slug chars with id_a
        let prefix_a = server_tool_prefix(id_a);
        // Deterministic: same input, same prefix.
        assert_eq!(prefix_a, server_tool_prefix(id_a));
        // Collision-resistant: ids the old 8-char truncation conflated
        // now get different prefixes.
        assert_ne!(prefix_a, server_tool_prefix(id_b));
        assert_ne!(prefix_a, server_tool_prefix(id_c));
        assert_ne!(
            namespaced_tool_name(id_a, "echo"),
            namespaced_tool_name(id_b, "echo")
        );
        // Format: slug (<=20 chars) + '-' + 8 hex digest chars, all
        // tool-name-safe.
        let (slug, digest) = prefix_a.rsplit_once('-').expect("slug-digest separator");
        assert_eq!(slug, "550e8400-e29b-41d4-a");
        assert!(slug.chars().count() <= 20);
        assert_eq!(digest, "a3a9e1ed");
        assert_eq!(digest.len(), 8);
        assert!(digest.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(prefix_a
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }

    #[test]
    fn server_tool_prefix_digest_is_sha256_of_full_id() {
        use sha2::{Digest, Sha256};
        for id in ["my server!", "a", "550e8400-e29b-41d4-a716-446655440000"] {
            let prefix = server_tool_prefix(id);
            let expected: String = Sha256::digest(id.as_bytes())
                .iter()
                .take(4)
                .map(|byte| format!("{byte:02x}"))
                .collect();
            assert!(
                prefix.ends_with(&expected),
                "prefix {prefix} must end with sha256 digest {expected}"
            );
            assert!(prefix
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        }
    }

    #[test]
    fn namespaced_tool_name_round_trips_through_prefix_routing() {
        // Listing and dispatch share `server_tool_prefix`: a listed name
        // must start with the prefix dispatch reconstructs for that id.
        let id = "550e8400-e29b-41d4-a716-446655440000";
        let listed = namespaced_tool_name(id, "tool.with.dots");
        let rest = listed.strip_prefix(MCP_TOOL_PREFIX).expect("mcp prefix");
        let tool = rest
            .strip_prefix(&format!("{}__", server_tool_prefix(id)))
            .expect("dispatch prefix must match listing prefix");
        assert_eq!(tool, "tool_with_dots");
    }

    #[test]
    fn result_text_extracts_text_content() {
        assert_eq!(mcp_result_to_text(&json!("hello")), "hello");
        assert_eq!(
            mcp_result_to_text(
                &json!({ "content": [{ "type": "text", "text": "hi" }, { "type": "text", "text": "there" }] })
            ),
            "hi\nthere"
        );
        assert_eq!(mcp_result_to_text(&json!({ "a": 1 })), "{\"a\":1}");
    }

    #[tokio::test]
    async fn discover_skips_disabled_and_missing_servers() {
        invalidate_mcp_tool_cache();
        let db = crate::storage::Database::open_in_memory().expect("in-memory db");
        assert!(discover_enabled_mcp_tools(&db).await.is_empty());
        db.upsert_mcp_server(crate::storage::UpsertMcpServerInput {
            id: None,
            name: "Missing".to_string(),
            description: None,
            command: "kotoba-definitely-not-a-real-command-xyz".to_string(),
            args_json: None,
            env_json: None,
            enabled: Some(true),
        })
        .unwrap();
        crate::mcp::invalidate_mcp_tool_cache();
        assert!(discover_enabled_mcp_tools(&db).await.is_empty());
        assert!(execute_mcp_tool(&db, "mcp__nope__tool", "{}")
            .await
            .is_err());
        assert!(execute_mcp_tool(&db, "not-mcp", "{}").await.is_err());
    }

    // --- Synthetic single-flight regression tests --------------------------
    // These use isolated discovery state plus in-memory synthetic
    // refresh futures (no processes, network, or MCP packages) to
    // prove concurrent callers share one refresh, a cancelled waiter
    // does not cancel the shared refresh, and a flight detached by
    // invalidation does not publish or return stale tools.

    fn synthetic_state() -> Arc<Mutex<DiscoveryState>> {
        Arc::new(Mutex::new(DiscoveryState::default()))
    }

    fn synthetic_tool(name: &str) -> crate::providers::ToolDefinition {
        crate::providers::ToolDefinition {
            name: name.to_string(),
            description: "synthetic".to_string(),
            parameters: json!({ "type": "object", "properties": {} }),
        }
    }

    async fn wait_for_refresh_calls(calls: &std::sync::atomic::AtomicUsize, expected: usize) {
        use std::sync::atomic::Ordering;
        for _ in 0..200 {
            if calls.load(Ordering::SeqCst) >= expected {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        panic!("synthetic refresh did not start in time");
    }

    #[tokio::test]
    async fn concurrent_discovery_shares_single_refresh() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let state = synthetic_state();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..8 {
            let state = Arc::clone(&state);
            let calls = Arc::clone(&calls);
            handles.push(tokio::spawn(async move {
                discover_with_single_flight(state, move || {
                    let calls = Arc::clone(&calls);
                    async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        DiscoveryOutcome::Cached(vec![synthetic_tool("mcp__synthetic__echo")])
                    }
                })
                .await
            }));
        }
        for handle in handles {
            let tools = handle.await.expect("discovery caller");
            assert_eq!(tools.len(), 1);
            assert_eq!(tools[0].name, "mcp__synthetic__echo");
        }
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "concurrent callers must share one refresh"
        );

        // A later call within the TTL is served from the cache and
        // must not invoke the refresh factory at all.
        let cache_miss_calls = Arc::clone(&calls);
        let tools = discover_with_single_flight(Arc::clone(&state), move || {
            let calls = Arc::clone(&cache_miss_calls);
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                DiscoveryOutcome::Cached(vec![synthetic_tool("mcp__synthetic__other")])
            }
        })
        .await;
        assert_eq!(tools[0].name, "mcp__synthetic__echo");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn cancelling_one_waiter_does_not_cancel_shared_refresh() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let state = synthetic_state();
        let calls = Arc::new(AtomicUsize::new(0));
        let make_caller = |state: Arc<Mutex<DiscoveryState>>, calls: Arc<AtomicUsize>| {
            tokio::spawn(async move {
                discover_with_single_flight(state, move || {
                    let calls = Arc::clone(&calls);
                    async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        DiscoveryOutcome::Cached(vec![synthetic_tool("mcp__synthetic__echo")])
                    }
                })
                .await
            })
        };
        let cancelled = make_caller(Arc::clone(&state), Arc::clone(&calls));
        wait_for_refresh_calls(&calls, 1).await;
        let survivor = make_caller(Arc::clone(&state), Arc::clone(&calls));
        cancelled.abort();
        let tools = survivor.await.expect("surviving discovery caller");
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "mcp__synthetic__echo");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "aborting one waiter must not re-run the refresh"
        );
    }

    #[tokio::test]
    async fn invalidated_flight_does_not_publish_or_return_stale_tools() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let state = synthetic_state();
        let calls = Arc::new(AtomicUsize::new(0));
        // Slow flight for the pre-mutation configuration.
        let slow_calls = Arc::clone(&calls);
        let slow_state = Arc::clone(&state);
        let slow = tokio::spawn(async move {
            discover_with_single_flight(slow_state, move || {
                let calls = Arc::clone(&slow_calls);
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    DiscoveryOutcome::Cached(vec![synthetic_tool("mcp__synthetic__old")])
                }
            })
            .await
        });
        // Deterministic ordering: only invalidate once the slow
        // flight has actually started.
        wait_for_refresh_calls(&calls, 1).await;
        invalidate_discovery_state(&state);
        // A caller arriving after invalidation must start a fresh
        // flight for the new configuration, not join the stale one.
        let fresh_calls = Arc::clone(&calls);
        let fresh = discover_with_single_flight(Arc::clone(&state), move || {
            let calls = Arc::clone(&fresh_calls);
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                DiscoveryOutcome::Cached(vec![synthetic_tool("mcp__synthetic__new")])
            }
        })
        .await;
        assert_eq!(fresh[0].name, "mcp__synthetic__new");
        // The pre-mutation waiter re-checks after its stale flight
        // finishes and receives the new tools instead of the stale
        // ones; the stale flight must not publish over the new cache.
        let slow_tools = slow.await.expect("pre-mutation discovery caller");
        assert_eq!(slow_tools[0].name, "mcp__synthetic__new");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        // The cache still holds the new tools (no stale overwrite).
        let cached_calls = Arc::clone(&calls);
        let cached = discover_with_single_flight(Arc::clone(&state), move || {
            let calls = Arc::clone(&cached_calls);
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                DiscoveryOutcome::Cached(vec![synthetic_tool("mcp__synthetic__old")])
            }
        })
        .await;
        assert_eq!(cached[0].name, "mcp__synthetic__new");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn response_result_maps_result_and_error() {
        let ok = response_result(json!({ "jsonrpc": "2.0", "id": 1, "result": { "ok": true } }));
        assert_eq!(ok.expect("result")["ok"], true);

        let err = response_result(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": { "code": -32601, "message": "nope" }
        }))
        .expect_err("error response");
        assert!(err.contains("-32601"));
        assert!(err.contains("nope"));
    }

    #[test]
    fn park_pending_caps_unmatched_responses() {
        let mut pending: VecDeque<Value> = VecDeque::new();
        for id in 1..=MAX_PENDING_MESSAGES as u64 {
            park_pending(
                &mut pending,
                json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            )
            .expect("parked responses below the cap must be accepted");
        }
        assert_eq!(pending.len(), MAX_PENDING_MESSAGES);
        let error = park_pending(
            &mut pending,
            json!({ "jsonrpc": "2.0", "id": 999, "result": {} }),
        )
        .expect_err("a full pending queue must be a protocol error");
        assert!(error.contains("more than"), "{error}");
        assert_eq!(pending.len(), MAX_PENDING_MESSAGES);
        // Order is preserved so the id lookup in `wait_for_response` stays FIFO.
        assert_eq!(pending.front().and_then(|m| m["id"].as_u64()), Some(1));
        assert_eq!(
            pending.back().and_then(|m| m["id"].as_u64()),
            Some(MAX_PENDING_MESSAGES as u64)
        );
    }

    #[tokio::test]
    async fn list_server_tools_reports_a_missing_executable() {
        let err = list_server_tools("kotoba-definitely-not-a-real-command-xyz", &[])
            .await
            .expect_err("spawn must fail");
        assert!(
            err.contains("could not start MCP server"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn call_server_tool_rejects_an_empty_tool_name() {
        let err = call_server_tool(
            "kotoba-definitely-not-a-real-command-xyz",
            &[],
            "  ",
            json!({}),
        )
        .await
        .expect_err("empty tool name must be rejected");
        assert!(err.contains("tool name must not be empty"));
    }

    /// End-to-end over real stdio: a throwaway Node script answers the
    /// handshake and one tool call. Skipped when `node` is unavailable.
    #[tokio::test]
    async fn stdio_client_lists_and_calls_tools() {
        if !probe_mcp_command("node").available {
            eprintln!("skipping stdio client test: node not found on PATH");
            return;
        }
        let script = r#"
const readline = require('readline');
const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  let msg;
  try { msg = JSON.parse(line); } catch { return; }
  if (msg.method === 'initialize') {
    console.log(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: {
      protocolVersion: '2024-11-05',
      capabilities: { tools: {} },
      serverInfo: { name: 'fake', version: '0.0.0' }
    }}));
  } else if (msg.method === 'tools/list') {
    console.log(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { tools: [{
      name: 'echo',
      description: 'Echo the message back',
      inputSchema: { type: 'object', properties: { message: { type: 'string' } }, required: ['message'] }
    }]} }));
  } else if (msg.method === 'tools/call') {
    console.log(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: {
      content: [{ type: 'text', text: msg.params.arguments.message }]
    }}));
  }
});
"#;
        let dir = std::env::temp_dir().join(format!("kotoba-mcp-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let script_path = dir.join("fake-mcp-server.js");
        std::fs::write(&script_path, script).expect("write fake server");

        let args = vec![script_path.to_string_lossy().to_string()];
        let tools = list_server_tools("node", &args)
            .await
            .expect("tools/list over stdio");
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "echo");
        assert_eq!(tools[0].description, "Echo the message back");
        assert_eq!(tools[0].input_schema["type"], "object");

        let result = call_server_tool("node", &args, "echo", json!({ "message": "hi" }))
            .await
            .expect("tools/call over stdio");
        assert_eq!(result["content"][0]["text"], "hi");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
