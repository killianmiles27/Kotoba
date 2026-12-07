//! Sandboxed code execution.
//!
//! Runs short snippets in an isolated working directory with scrubbed
//! environment, OS-enforced limits, a hard timeout, and capped output.
//!
//! The public `execute_code` signature is intentionally unchanged; it now
//! delegates to the same OS isolation layer used by `run_isolated_command`.

use std::collections::BTreeMap;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::process::Command;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
use windows as platform;

#[cfg(windows)]
type OsSandbox = windows::WindowsSandbox;
#[cfg(unix)]
type OsSandbox = unix::UnixSandbox;

/// Language of a code snippet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodeLanguage {
    Python,
    JavaScript,
}

impl CodeLanguage {
    /// Parse a language string; unknown input is an error.
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "python" | "python3" | "py" => Ok(CodeLanguage::Python),
            "javascript" | "js" | "node" | "node.js" => Ok(CodeLanguage::JavaScript),
            _ => Err(format!(
                "unsupported language: {s} (expected python or javascript)"
            )),
        }
    }

    /// Canonical lowercase name.
    pub fn as_str(&self) -> &'static str {
        match self {
            CodeLanguage::Python => "python",
            CodeLanguage::JavaScript => "javascript",
        }
    }

    fn extension(&self) -> &'static str {
        match self {
            CodeLanguage::Python => "py",
            CodeLanguage::JavaScript => "js",
        }
    }
}

/// Result of a sandboxed execution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionResult {
    pub language: String,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub duration_ms: u64,
    pub workdir: String,
}

/// Declarative limits applied by the platform sandbox layer.
///
/// A zero value for `max_memory_bytes` or `max_cpu_ms` means "no explicit
/// cap"; `timeout_ms == 0` selects the 15 second default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "snake_case")]
pub struct SandboxPolicy {
    pub max_memory_bytes: u64,
    pub max_cpu_ms: u64,
    pub timeout_ms: u64,
    pub allow_network: bool,
    pub writable_dirs: Vec<PathBuf>,
    pub read_only_dirs: Vec<PathBuf>,
    pub env_allowlist: Vec<String>,
}

impl Default for SandboxPolicy {
    fn default() -> Self {
        Self {
            max_memory_bytes: 512 * 1024 * 1024,
            max_cpu_ms: 0,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            allow_network: true,
            writable_dirs: Vec::new(),
            read_only_dirs: Vec::new(),
            env_allowlist: Vec::new(),
        }
    }
}

impl SandboxPolicy {
    /// Build a policy from the legacy `execute_code` seconds argument.
    pub fn from_timeout_secs(seconds: u64) -> Self {
        let mut policy = Self::default();
        policy.timeout_ms = seconds.saturating_mul(1_000);
        policy
    }

    /// Fail-closed policy variant for air-gapped / defense profiles.
    pub fn airgapped() -> Self {
        Self {
            allow_network: false,
            ..Self::default()
        }
    }
}

/// Result returned by [`run_isolated_command`].
#[derive(Debug)]
pub struct IsolatedCommandResult {
    /// `Some` when the child exited; `None` when it was killed on timeout.
    pub output: Option<std::process::Output>,
    pub timed_out: bool,
    pub duration_ms: u64,
    pub message: Option<String>,
}

/// RAII workspace that overwrites every file with zeros before removal.
#[derive(Debug)]
pub struct IsolatedWorkspaceTemp {
    path: PathBuf,
}

impl IsolatedWorkspaceTemp {
    /// Create a fresh private workspace.
    pub fn new() -> Result<Self, String> {
        let path = make_temp_workdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700));
        }
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Overwrite all contained files with zeros without removing the tree.
    ///
    /// `Drop` calls this before deleting the directory.
    pub fn wipe_files(&self) -> Result<(), String> {
        zero_tree_files(&self.path)
    }
}

impl Drop for IsolatedWorkspaceTemp {
    fn drop(&mut self) {
        // Best effort: zero first, then remove even if a file was locked.
        let _ = self.wipe_files();
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

const MAX_OUTPUT_BYTES: usize = 32_768;
const DEFAULT_TIMEOUT_SECS: u64 = 15;
const DEFAULT_TIMEOUT_MS: u64 = DEFAULT_TIMEOUT_SECS * 1_000;
const MIN_TIMEOUT_MS: u64 = 1;
const MAX_TIMEOUT_MS: u64 = 60_000;
pub const LOOPBACK_PROXY: &str = "http://127.0.0.1:1";
const SENSITIVE_PATTERNS: &[&str] = &["KEY", "TOKEN", "SECRET", "PASSWORD", "AUTH", "CREDENTIAL"];
const ESSENTIAL_ENV_NAMES: &[&str] = &[
    "PATH",
    "SystemRoot",
    "COMSPEC",
    "PATHEXT",
    "HOME",
    "USERPROFILE",
    "TEMP",
    "TMP",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "APPDATA",
    "LOCALAPPDATA",
    "OS",
];
const PROXY_ENV_NAMES: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "FTP_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "ftp_proxy",
    "NO_PROXY",
    "no_proxy",
];

/// Whether an environment variable name is sensitive (matches `*KEY*`,
/// `*TOKEN*`, `*SECRET*`, `*PASSWORD*`, `*AUTH*`, `*CREDENTIAL*`,
/// case-insensitively).
pub fn is_sensitive_env_var(name: &str) -> bool {
    let upper = name.to_uppercase();
    SENSITIVE_PATTERNS.iter().any(|pat| upper.contains(pat))
}

fn env_name_eq(left: &str, right: &str) -> bool {
    if cfg!(windows) {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

/// Clamp a millisecond timeout into `1..=60_000`; `0` means the 15s default.
pub fn clamp_timeout_ms(timeout_ms: u64) -> u64 {
    if timeout_ms == 0 {
        DEFAULT_TIMEOUT_MS
    } else {
        timeout_ms.clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS)
    }
}

/// Produce the environment handed to a sandboxed child.
///
/// Ambient secrets are always removed. When `env_allowlist` is non-empty,
/// only allowlisted names plus a minimal interpreter bootstrap set survive.
/// The platform layer then applies its network-deny policy.
pub fn sanitize_environment<I>(entries: I, policy: &SandboxPolicy) -> BTreeMap<String, String>
where
    I: IntoIterator<Item = (String, String)>,
{
    let entries: Vec<(String, String)> = entries.into_iter().collect();
    let mut out = BTreeMap::new();

    for (name, value) in &entries {
        if is_sensitive_env_var(name) {
            continue;
        }
        if !policy.allow_network && PROXY_ENV_NAMES.iter().any(|proxy| env_name_eq(proxy, name)) {
            continue;
        }
        if !policy.env_allowlist.is_empty() {
            let allowlisted = policy
                .env_allowlist
                .iter()
                .any(|allowed| env_name_eq(allowed, name));
            let essential = ESSENTIAL_ENV_NAMES
                .iter()
                .any(|essential| env_name_eq(essential, name));
            if !allowlisted && !essential {
                continue;
            }
        }
        out.insert(name.clone(), value.clone());
    }

    platform::enforce_network_policy(&mut out, policy);
    out
}

/// Replace a command's environment with the sanitized policy environment.
///
/// `extra_env` carries explicit assignments made by the caller; they are
/// still subject to the same secret and network filtering.
pub(crate) fn apply_sandbox_environment<I>(
    command: &mut Command,
    policy: &SandboxPolicy,
    extra_env: I,
) where
    I: IntoIterator<Item = (String, String)>,
{
    let mut entries: BTreeMap<String, String> = std::env::vars().collect();
    for (key, value) in extra_env {
        entries.insert(key, value);
    }

    let sanitized = sanitize_environment(entries, policy);
    command.env_clear();
    for (key, value) in sanitized {
        command.env(key, value);
    }
}

fn cap_output(bytes: Vec<u8>) -> String {
    if bytes.len() <= MAX_OUTPUT_BYTES {
        return String::from_utf8_lossy(&bytes).into_owned();
    }
    let marker = "\n... [output truncated]";
    let keep = MAX_OUTPUT_BYTES.saturating_sub(marker.len());
    let mut buf = bytes[..keep].to_vec();
    buf.extend_from_slice(marker.as_bytes());
    let mut s = String::from_utf8_lossy(&buf).into_owned();
    if s.len() > MAX_OUTPUT_BYTES {
        s.truncate(MAX_OUTPUT_BYTES);
    }
    while !s.is_char_boundary(s.len()) {
        s.pop();
    }
    s
}

fn make_temp_workdir() -> Result<PathBuf, String> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "kotoba-sandbox-{}-{}-{}",
        std::process::id(),
        nanos,
        n
    ));
    std::fs::create_dir_all(&dir).map_err(|e| format!("failed to create sandbox dir: {e}"))?;
    Ok(dir)
}

fn zero_tree_files(root: &Path) -> Result<(), String> {
    for entry in
        std::fs::read_dir(root).map_err(|e| format!("failed to read {}: {e}", root.display()))?
    {
        let entry = entry.map_err(|e| format!("failed to read sandbox entry: {e}"))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|e| format!("failed to stat {}: {e}", path.display()))?;
        if file_type.is_dir() {
            zero_tree_files(&path)?;
            continue;
        }
        if !file_type.is_file() {
            continue; // symlinks: never follow or wipe the target
        }

        let mut permissions = std::fs::metadata(&path)
            .map_err(|e| format!("failed to stat {}: {e}", path.display()))?
            .permissions();
        permissions.set_readonly(false);
        let _ = std::fs::set_permissions(&path, permissions);

        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .map_err(|e| format!("failed to open {} for wiping: {e}", path.display()))?;
        let length = file
            .metadata()
            .map_err(|e| format!("failed to stat {}: {e}", path.display()))?
            .len();
        file.seek(SeekFrom::Start(0))
            .map_err(|e| format!("failed to seek {}: {e}", path.display()))?;
        let zeros = [0_u8; 4_096];
        let mut remaining = length;
        while remaining > 0 {
            let chunk = remaining.min(zeros.len() as u64) as usize;
            file.write_all(&zeros[..chunk])
                .map_err(|e| format!("failed to wipe {}: {e}", path.display()))?;
            remaining -= chunk as u64;
        }
        let _ = file.flush();
        let _ = file.sync_all();
    }
    Ok(())
}

/// Resolve `candidate` and fail if canonicalization escapes `root`.
///
/// Symlinks and `..` components are resolved through the filesystem, so an
/// existing symlink pointing outside `root` is rejected as well.
pub(crate) fn canonicalize_path_within(root: &Path, candidate: &Path) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(root)
        .map_err(|e| format!("invalid sandbox root {}: {e}", root.display()))?;

    let absolute = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        root.join(candidate)
    };

    let mut probe = absolute.as_path();
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let resolved = loop {
        match std::fs::canonicalize(probe) {
            Ok(base) => {
                let mut path = base;
                for part in suffix.iter().rev() {
                    path.push(part);
                }
                break path;
            }
            Err(_) => {
                let name = probe
                    .file_name()
                    .ok_or_else(|| format!("invalid sandbox path: {}", candidate.display()))?;
                suffix.push(name.to_os_string());
                let parent = probe
                    .parent()
                    .ok_or_else(|| format!("invalid sandbox path: {}", candidate.display()))?;
                if parent == probe {
                    return Err(format!("path escapes sandbox: {}", candidate.display()));
                }
                probe = parent;
            }
        }
    };

    if resolved.starts_with(&root) {
        Ok(resolved)
    } else {
        Err(format!(
            "path escapes sandbox: {} resolves to {}",
            candidate.display(),
            resolved.display()
        ))
    }
}

/// Validate declared policy directories against a sandbox root.
pub fn validate_policy_paths(root: &Path, policy: &SandboxPolicy) -> Result<(), String> {
    for dir in policy
        .writable_dirs
        .iter()
        .chain(policy.read_only_dirs.iter())
    {
        canonicalize_path_within(root, dir)?;
    }
    Ok(())
}

/// Platform-specific path-escape validation.
#[cfg(unix)]
pub use unix::validate_path_within;
/// Platform-specific path-escape validation.
#[cfg(windows)]
pub use windows::validate_path_within;

/// Spawn and supervise a command under the OS sandbox layer.
pub async fn run_isolated_command(
    command: &mut Command,
    policy: &SandboxPolicy,
) -> Result<IsolatedCommandResult, String> {
    run_isolated_command_with_env(command, policy, std::iter::empty::<(String, String)>()).await
}

/// Like [`run_isolated_command`], with explicit environment assignments.
pub async fn run_isolated_command_with_env<I>(
    command: &mut Command,
    policy: &SandboxPolicy,
    extra_env: I,
) -> Result<IsolatedCommandResult, String>
where
    I: IntoIterator<Item = (String, String)>,
{
    apply_sandbox_environment(command, policy, extra_env);
    let sandbox: OsSandbox = platform::prepare_command(command, policy)?;
    command.kill_on_drop(true);

    let child = command
        .spawn()
        .map_err(|e| format!("failed to spawn sandboxed command: {e}"))?;
    let mut sandbox = platform::attach_child(&child, sandbox, policy)?;

    let timeout_ms = clamp_timeout_ms(policy.timeout_ms);
    let started = Instant::now();
    let timed =
        tokio::time::timeout(Duration::from_millis(timeout_ms), child.wait_with_output()).await;

    match timed {
        Ok(Ok(output)) => {
            platform::complete(&mut sandbox);
            Ok(IsolatedCommandResult {
                output: Some(output),
                timed_out: false,
                duration_ms: started.elapsed().as_millis() as u64,
                message: None,
            })
        }
        Ok(Err(e)) => {
            platform::terminate(&sandbox);
            Err(format!("failed while waiting for sandboxed command: {e}"))
        }
        Err(_) => {
            platform::terminate(&sandbox);
            Ok(IsolatedCommandResult {
                output: None,
                timed_out: true,
                duration_ms: started.elapsed().as_millis() as u64,
                message: Some(format!("timed out after {timeout_ms}ms")),
            })
        }
    }
}

async fn probe_interpreter(candidate: &str) -> bool {
    let mut cmd = Command::new(candidate);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd.kill_on_drop(true);
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => return false,
    };
    match tokio::time::timeout(Duration::from_secs(5), child.wait_with_output()).await {
        Ok(Ok(output)) => output.status.success(),
        _ => false,
    }
}

async fn find_python() -> Option<String> {
    for cand in ["python3", "python"] {
        if probe_interpreter(cand).await {
            return Some(cand.to_string());
        }
    }
    None
}

async fn find_node() -> Option<String> {
    if probe_interpreter("node").await {
        Some("node".to_string())
    } else {
        None
    }
}

/// Execute `code` in a sandboxed working directory.
///
/// * Timeouts are clamped to `1..=60`s (`0` means 15s) via
///   `tokio::time::timeout`; on timeout the child and its process tree are
///   killed by the OS sandbox guard and `timed_out` is reported.
/// * Sensitive environment variables (`*KEY*`, `*TOKEN*`, `*SECRET*`,
///   `*PASSWORD*`, `*AUTH*`, `*CREDENTIAL*`) are removed from the child.
/// * `stdout`/`stderr` are each capped at 32,768 bytes.
/// * When `workdir` is `None`, an RAII temp dir is created and securely
///   wiped when this function returns.
pub async fn execute_code(
    language: CodeLanguage,
    code: &str,
    workdir: Option<&Path>,
    timeout_secs: u64,
) -> Result<ExecutionResult, String> {
    let policy = SandboxPolicy::from_timeout_secs(timeout_secs);
    execute_code_with_policy(language, code, workdir, &policy).await
}

/// Policy-aware variant of [`execute_code`].
pub async fn execute_code_with_policy(
    language: CodeLanguage,
    code: &str,
    workdir: Option<&Path>,
    policy: &SandboxPolicy,
) -> Result<ExecutionResult, String> {
    let mut owned_workspace: Option<IsolatedWorkspaceTemp> = None;
    let raw_workdir = match workdir {
        Some(p) if p.is_dir() => p.to_path_buf(),
        Some(p) => {
            return Err(format!(
                "workdir does not exist or is not a directory: {}",
                p.display()
            ))
        }
        None => {
            let workspace = IsolatedWorkspaceTemp::new()?;
            let path = workspace.path().to_path_buf();
            owned_workspace = Some(workspace);
            path
        }
    };
    let workdir_path = std::fs::canonicalize(&raw_workdir)
        .map_err(|e| format!("failed to resolve workdir {}: {e}", raw_workdir.display()))?;
    validate_policy_paths(&workdir_path, policy)?;

    let interpreter = match language {
        CodeLanguage::Python => find_python()
            .await
            .ok_or_else(|| "python interpreter not found (tried python3, python)".to_string())?,
        CodeLanguage::JavaScript => find_node()
            .await
            .ok_or_else(|| "node interpreter not found".to_string())?,
    };

    let script_name = format!("script.{}", language.extension());
    let script_path = canonicalize_path_within(&workdir_path, &workdir_path.join(&script_name))?;
    std::fs::write(&script_path, code).map_err(|e| format!("failed to write script: {e}"))?;

    let mut cmd = Command::new(&interpreter);
    cmd.arg(&script_path);
    cmd.current_dir(&workdir_path);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd.kill_on_drop(true);
    // Avoid writing bytecode caches into the sandbox workdir.
    let mut extra_env = Vec::new();
    if matches!(language, CodeLanguage::Python) {
        extra_env.push(("PYTHONDONTWRITEBYTECODE".to_string(), "1".to_string()));
    }

    let started = Instant::now();
    let result = run_isolated_command_with_env(&mut cmd, policy, extra_env).await?;

    let execution = if result.timed_out {
        ExecutionResult {
            language: language.as_str().to_string(),
            exit_code: -1,
            stdout: String::new(),
            stderr: result.message.unwrap_or_else(|| "timed out".to_string()),
            timed_out: true,
            duration_ms: result.duration_ms,
            workdir: workdir_path.to_string_lossy().into_owned(),
        }
    } else {
        let output = result
            .output
            .ok_or_else(|| "sandboxed command produced no output".to_string())?;
        ExecutionResult {
            language: language.as_str().to_string(),
            exit_code: output.status.code().unwrap_or(-1),
            stdout: cap_output(output.stdout),
            stderr: cap_output(output.stderr),
            timed_out: false,
            duration_ms: result.duration_ms,
            workdir: workdir_path.to_string_lossy().into_owned(),
        }
    };

    drop(owned_workspace);
    // `started` remains for future duration accounting / tracing.
    let _ = started;
    Ok(execution)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_parsing() {
        assert_eq!(CodeLanguage::parse("python"), Ok(CodeLanguage::Python));
        assert_eq!(CodeLanguage::parse("PYTHON"), Ok(CodeLanguage::Python));
        assert_eq!(CodeLanguage::parse("python3"), Ok(CodeLanguage::Python));
        assert_eq!(CodeLanguage::parse("py"), Ok(CodeLanguage::Python));
        assert_eq!(
            CodeLanguage::parse("javascript"),
            Ok(CodeLanguage::JavaScript)
        );
        assert_eq!(CodeLanguage::parse("JS"), Ok(CodeLanguage::JavaScript));
        assert_eq!(CodeLanguage::parse("node"), Ok(CodeLanguage::JavaScript));
        assert!(CodeLanguage::parse("ruby").is_err());
        assert!(CodeLanguage::parse("").is_err());
        assert!(CodeLanguage::parse("rust").is_err());
    }

    #[test]
    fn sensitive_env_var_detection() {
        assert!(is_sensitive_env_var("OPENAI_API_KEY"));
        assert!(is_sensitive_env_var("MY_TOKEN"));
        assert!(is_sensitive_env_var("APP_SECRET"));
        assert!(is_sensitive_env_var("USER_PASSWORD"));
        assert!(is_sensitive_env_var("AUTHORIZATION"));
        assert!(is_sensitive_env_var("AWS_CREDENTIALS"));
        assert!(is_sensitive_env_var("api_key"));
        assert!(!is_sensitive_env_var("PATH"));
        assert!(!is_sensitive_env_var("HOME"));
        assert!(!is_sensitive_env_var("LANG"));
    }

    #[test]
    fn sandbox_policy_defaults_and_timeout_clamping() {
        let policy = SandboxPolicy::default();
        assert_eq!(policy.timeout_ms, 15_000);
        assert_eq!(policy.max_memory_bytes, 512 * 1024 * 1024);
        assert!(policy.allow_network);
        assert_eq!(clamp_timeout_ms(0), 15_000);
        assert_eq!(clamp_timeout_ms(1), 1);
        assert_eq!(clamp_timeout_ms(120_000), 60_000);
    }

    #[test]
    fn secret_environment_variables_are_stripped() {
        let policy = SandboxPolicy::default();
        let entries = vec![
            ("PATH".to_string(), "C:\\bin".to_string()),
            ("OPENAI_API_KEY".to_string(), "sk-leak".to_string()),
            (
                "KOTOBA_TEST_SECRET_TOKEN".to_string(),
                "token-leak".to_string(),
            ),
            ("DB_PASSWORD".to_string(), "pw-leak".to_string()),
            ("AWS_CREDENTIALS".to_string(), "aws-leak".to_string()),
            ("LANG".to_string(), "en_US.UTF-8".to_string()),
        ];
        let sanitized = sanitize_environment(entries, &policy);
        assert_eq!(sanitized.get("PATH").map(String::as_str), Some("C:\\bin"));
        assert_eq!(
            sanitized.get("LANG").map(String::as_str),
            Some("en_US.UTF-8")
        );
        assert!(!sanitized.contains_key("OPENAI_API_KEY"));
        assert!(!sanitized.contains_key("KOTOBA_TEST_SECRET_TOKEN"));
        assert!(!sanitized.contains_key("DB_PASSWORD"));
        assert!(!sanitized.contains_key("AWS_CREDENTIALS"));
        assert!(!sanitized.values().any(|v| v.contains("leak")));
    }

    #[test]
    fn network_deny_env_policy_blackholes_proxies() {
        let entries = vec![
            (
                "HTTP_PROXY".to_string(),
                "http://corp-proxy:8080".to_string(),
            ),
            (
                "HTTPS_PROXY".to_string(),
                "http://corp-proxy:8080".to_string(),
            ),
            (
                "ALL_PROXY".to_string(),
                "socks5://corp-proxy:1080".to_string(),
            ),
            ("PATH".to_string(), "/usr/bin".to_string()),
        ];

        let denied = sanitize_environment(entries.clone(), &SandboxPolicy::airgapped());
        assert_eq!(
            denied.get("HTTP_PROXY").map(String::as_str),
            Some(LOOPBACK_PROXY)
        );
        assert_eq!(
            denied.get("HTTPS_PROXY").map(String::as_str),
            Some(LOOPBACK_PROXY)
        );
        assert_eq!(
            denied.get("ALL_PROXY").map(String::as_str),
            Some(LOOPBACK_PROXY)
        );
        assert_eq!(denied.get("NO_PROXY").map(String::as_str), Some("*"));
        assert!(!denied.values().any(|v| v.contains("corp-proxy")));

        let allowed = sanitize_environment(entries, &SandboxPolicy::default());
        assert_eq!(
            allowed.get("HTTP_PROXY").map(String::as_str),
            Some("http://corp-proxy:8080")
        );
    }

    #[test]
    fn env_allowlist_limits_ambient_variables() {
        let policy = SandboxPolicy {
            env_allowlist: vec!["LANG".to_string()],
            ..SandboxPolicy::default()
        };
        let entries = vec![
            ("PATH".to_string(), "/usr/bin".to_string()),
            ("LANG".to_string(), "en_US.UTF-8".to_string()),
            ("RANDom_VAR".to_string(), "visible".to_string()),
        ];
        let sanitized = sanitize_environment(entries, &policy);
        assert!(sanitized.contains_key("LANG"));
        assert!(sanitized.contains_key("PATH")); // bootstrap essential
        assert!(!sanitized.contains_key("RANDom_VAR"));
    }

    #[test]
    fn path_traversal_is_rejected() {
        let workspace = IsolatedWorkspaceTemp::new().expect("workspace");
        let inside = workspace.path().join("nested").join("data.txt");
        std::fs::create_dir_all(inside.parent().unwrap()).expect("nested dir");
        std::fs::write(&inside, b"ok").expect("inside file");

        assert!(validate_path_within(workspace.path(), &inside).is_ok());
        let traversal = workspace.path().join("../escaped.txt");
        assert!(validate_path_within(workspace.path(), &traversal).is_err());
        let deep_traversal = workspace.path().join("nested/../../escaped.txt");
        assert!(validate_path_within(workspace.path(), &deep_traversal).is_err());
    }

    #[test]
    fn secure_temp_wipe_on_drop() {
        let path;
        {
            let workspace = IsolatedWorkspaceTemp::new().expect("workspace");
            path = workspace.path().to_path_buf();
            let secret = workspace.path().join("secret.txt");
            std::fs::write(&secret, b"TOP-SECRET-DATA").expect("write secret");

            workspace.wipe_files().expect("wipe files");
            let wiped = std::fs::read(&secret).expect("read wiped file");
            assert_eq!(wiped, vec![0_u8; "TOP-SECRET-DATA".len()]);
        }
        assert!(!path.exists(), "RAII temp dir must be removed on Drop");
    }

    #[tokio::test]
    async fn timeout_is_enforced() {
        let result = execute_code(CodeLanguage::Python, "import time; time.sleep(5)", None, 1)
            .await
            .expect("timeout run");
        assert!(result.timed_out);
        assert_eq!(result.exit_code, -1);
    }

    #[tokio::test]
    async fn timeout_kills_isolated_command() {
        let python = find_python().await.expect("python for timeout test");
        let mut command = Command::new(python);
        command
            .arg("-c")
            .arg("import time; time.sleep(10)")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let policy = SandboxPolicy {
            timeout_ms: 200,
            ..SandboxPolicy::airgapped()
        };
        let started = Instant::now();
        let result = run_isolated_command(&mut command, &policy)
            .await
            .expect("isolated timeout run");
        assert!(result.timed_out);
        assert!(result.output.is_none());
        assert!(result.duration_ms < 5_000);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn python_execution_reports_stdout() {
        let result = execute_code(CodeLanguage::Python, "print('hello')", None, 10)
            .await
            .expect("python hello");
        assert!(!result.timed_out);
        assert_eq!(result.exit_code, 0);
        assert!(result.stdout.contains("hello"));
        assert_eq!(result.language, "python");
    }

    #[tokio::test]
    async fn sensitive_env_vars_are_scrubbed() {
        let secret_value = "kotoba-test-secret-4f2a91c7";
        std::env::set_var("KOTOBA_TEST_SECRET_TOKEN", secret_value);
        let result = execute_code(
            CodeLanguage::Python,
            "import os, sys; sys.stdout.write('LEAKED=' + os.environ.get('KOTOBA_TEST_SECRET_TOKEN', 'ABSENT'))",
            None,
            10,
        )
        .await
        .expect("env scrub run");
        std::env::remove_var("KOTOBA_TEST_SECRET_TOKEN");
        assert!(result.stdout.contains("ABSENT"));
        assert!(!result.stdout.contains(secret_value));
        assert!(!result.stderr.contains(secret_value));
    }

    #[tokio::test]
    async fn output_is_capped() {
        let result = execute_code(CodeLanguage::Python, "print('x' * 40000)", None, 10)
            .await
            .expect("cap run");
        assert!(result.stdout.len() <= MAX_OUTPUT_BYTES);
    }
}
