//! Sandboxed code execution.
//!
//! Runs short snippets in an isolated working directory with scrubbed
//! environment, a hard timeout, and capped output.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::process::Command;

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

const MAX_OUTPUT_BYTES: usize = 32_768;
const DEFAULT_TIMEOUT_SECS: u64 = 15;
const MIN_TIMEOUT_SECS: u64 = 1;
const MAX_TIMEOUT_SECS: u64 = 60;
const SENSITIVE_PATTERNS: &[&str] = &[
    "KEY", "TOKEN", "SECRET", "PASSWORD", "AUTH", "CREDENTIAL",
];

/// Whether an environment variable name is sensitive (matches `*KEY*`,
/// `*TOKEN*`, `*SECRET*`, `*PASSWORD*`, `*AUTH*`, `*CREDENTIAL*`,
/// case-insensitively).
pub fn is_sensitive_env_var(name: &str) -> bool {
    let upper = name.to_uppercase();
    SENSITIVE_PATTERNS
        .iter()
        .any(|pat| upper.contains(pat))
}

fn apply_scrubbed_env(cmd: &mut Command) {
    for (key, _) in std::env::vars() {
        if is_sensitive_env_var(&key) {
            cmd.env_remove(&key);
        }
    }
}

/// Clamp `secs` into `1..=60`; `0` means the 15s default.
fn clamp_timeout(secs: u64) -> Duration {
    let clamped = if secs == 0 {
        DEFAULT_TIMEOUT_SECS
    } else {
        secs.clamp(MIN_TIMEOUT_SECS, MAX_TIMEOUT_SECS)
    };
    Duration::from_secs(clamped)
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
///   `tokio::time::timeout`; on timeout the child is killed
///   (`kill_on_drop`) and `timed_out` is reported.
/// * Sensitive environment variables (`*KEY*`, `*TOKEN*`, `*SECRET*`,
///   `*PASSWORD*`, `*AUTH*`, `*CREDENTIAL*`) are removed from the child.
/// * `stdout`/`stderr` are each capped at 32,768 bytes.
/// * When `workdir` is `None`, an isolated temp dir is created.
pub async fn execute_code(
    language: CodeLanguage,
    code: &str,
    workdir: Option<&Path>,
    timeout_secs: u64,
) -> Result<ExecutionResult, String> {
    let timeout = clamp_timeout(timeout_secs);

    let workdir_path: PathBuf = match workdir {
        Some(p) if p.is_dir() => p.to_path_buf(),
        Some(p) => {
            return Err(format!(
                "workdir does not exist or is not a directory: {}",
                p.display()
            ))
        }
        None => make_temp_workdir()?,
    };

    let interpreter = match language {
        CodeLanguage::Python => find_python().await.ok_or_else(|| {
            "python interpreter not found (tried python3, python)".to_string()
        })?,
        CodeLanguage::JavaScript => find_node().await.ok_or_else(|| {
            "node interpreter not found".to_string()
        })?,
    };

    let script_path = workdir_path.join(format!("script.{}", language.extension()));
    std::fs::write(&script_path, code)
        .map_err(|e| format!("failed to write script: {e}"))?;

    let mut cmd = Command::new(&interpreter);
    cmd.arg(&script_path);
    cmd.current_dir(&workdir_path);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd.kill_on_drop(true);
    apply_scrubbed_env(&mut cmd);
    // Avoid writing bytecode caches into the sandbox workdir.
    if matches!(language, CodeLanguage::Python) {
        cmd.env("PYTHONDONTWRITEBYTECODE", "1");
    }

    let started = Instant::now();
    let child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn {}: {e}", interpreter))?;

    let timed_out_result = match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Err(_elapsed) => {
            // kill_on_drop terminates the child when the future is dropped.
            Ok(ExecutionResult {
                language: language.as_str().to_string(),
                exit_code: -1,
                stdout: String::new(),
                stderr: format!("timed out after {}s", timeout.as_secs()),
                timed_out: true,
                duration_ms: started.elapsed().as_millis() as u64,
                workdir: workdir_path.to_string_lossy().into_owned(),
            })
        }
        Ok(Err(e)) => Err(format!("failed while waiting for child: {e}")),
        Ok(Ok(output)) => Ok(ExecutionResult {
            language: language.as_str().to_string(),
            exit_code: output.status.code().unwrap_or(-1),
            stdout: cap_output(output.stdout),
            stderr: cap_output(output.stderr),
            timed_out: false,
            duration_ms: started.elapsed().as_millis() as u64,
            workdir: workdir_path.to_string_lossy().into_owned(),
        }),
    }?;

    Ok(timed_out_result)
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
    async fn timeout_is_enforced() {
        let result = execute_code(
            CodeLanguage::Python,
            "import time; time.sleep(5)",
            None,
            1,
        )
        .await
        .expect("timeout run");
        assert!(result.timed_out);
        assert_eq!(result.exit_code, -1);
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
        let result = execute_code(
            CodeLanguage::Python,
            "print('x' * 40000)",
            None,
            10,
        )
        .await
        .expect("cap run");
        assert!(result.stdout.len() <= MAX_OUTPUT_BYTES);
    }
}
