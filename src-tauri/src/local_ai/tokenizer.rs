use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

const SERVE_FILES: [&str; 5] = [
    "vocab.json",
    "merges.txt",
    "token_type.json",
    "tokenizer.json",
    "chat_template.jinja",
];
const CONVERTER: &str = r#"
import sys
sys.path.insert(0, sys.argv[1])
from strata_tokenizer import extract_hf
extract_hf(sys.argv[2], sys.argv[3], pre="qwen35")
"#;

fn is_serving_tokenizer(path: &Path) -> bool {
    SERVE_FILES.iter().all(|name| {
        fs::metadata(path.join(name)).is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
    })
}

/// Strata Serve reads its converted vocabulary and merges, not the four raw
/// Hugging Face files. Use the converter shipped with the pinned Control.
pub async fn prepare_qwen_tokenizer(
    python_exe: &Path,
    control: &Path,
    raw: &Path,
    root: &Path,
) -> Result<PathBuf, String> {
    if is_serving_tokenizer(raw) {
        return Ok(raw.to_owned());
    }
    let derived = root.join("qwen4-serving-tokenizer-v1");
    if is_serving_tokenizer(&derived) {
        return Ok(derived);
    }
    let scratch = root.join(format!("qwen4-tokenizer-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&scratch)
        .map_err(|error| format!("Could not prepare the Qwen tokenizer folder: {error}"))?;
    let result = convert_tokenizer(python_exe, control, raw, &scratch, &derived).await;
    let _ = fs::remove_dir_all(&scratch);
    result.map(|()| derived)
}

async fn convert_tokenizer(
    python_exe: &Path,
    control: &Path,
    raw: &Path,
    scratch: &Path,
    derived: &Path,
) -> Result<(), String> {
    let mut command = tokio::process::Command::new(python_exe);
    command
        .args(["-E", "-s", "-X", "utf8", "-c", CONVERTER])
        .arg(control.join("tools"))
        .arg(raw)
        .arg(scratch)
        .current_dir(control)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let output = tokio::time::timeout(Duration::from_secs(60), command.output())
        .await
        .map_err(|_| "Preparing the Qwen tokenizer timed out.".to_string())?
        .map_err(|error| format!("Could not start Strata's tokenizer converter: {error}"))?;
    let prepared = scratch.join("tokenizer");
    if !output.status.success() || !is_serving_tokenizer(&prepared) {
        let detail = String::from_utf8_lossy(&output.stderr);
        tracing::warn!(%detail, "Strata tokenizer conversion failed");
        return Err("Strata could not prepare the Qwen tokenizer. Retry Local AI setup.".into());
    }
    if is_serving_tokenizer(derived) {
        return Ok(());
    }
    if derived.exists() {
        fs::rename(derived, scratch.join("incomplete"))
            .map_err(|error| format!("Could not replace the incomplete Qwen tokenizer: {error}"))?;
    }
    fs::rename(prepared, derived)
        .map_err(|error| format!("Could not finish preparing the Qwen tokenizer: {error}"))
}
