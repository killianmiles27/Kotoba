//! Store successful loopback measurements for a specific Local AI runtime and GPU.

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const RECIPE: &str = "qwen4-polystrata-v2";
const MIN_CONTEXT: i64 = 16_384;
const MAX_CONTEXT: i64 = 262_144;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Measurement {
    pub gpu_key: String,
    pub max_ctx: i64,
    pub mtp: bool,
    pub tokens_per_second: f64,
    pub first_token_ms: f64,
    pub verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recommendation {
    pub max_ctx: i64,
    pub mtp: bool,
    pub source: String,
}

impl Measurement {
    fn usable(&self) -> bool {
        self.verified
            && (MIN_CONTEXT..=MAX_CONTEXT).contains(&self.max_ctx)
            && self.tokens_per_second.is_finite()
            && self.tokens_per_second > 0.0
            && self.first_token_ms.is_finite()
            && self.first_token_ms >= 0.0
    }

    fn answer_time_ms(&self) -> f64 {
        self.first_token_ms + 255_000.0 / self.tokens_per_second
    }
}

fn cache_dir(root: &Path, gpu_key: &str) -> PathBuf {
    let address = Sha256::digest(format!("{RECIPE}:{gpu_key}"));
    root.join("tuning").join(hex::encode(address))
}

fn result_path(dir: &Path, max_ctx: i64, mtp: bool) -> PathBuf {
    dir.join(format!(
        "{max_ctx}-{}.json",
        if mtp { "mtp" } else { "plain" }
    ))
}

fn read_result(path: &Path, gpu_key: &str) -> Option<Measurement> {
    let raw = fs::read(path).ok()?;
    let measured: Measurement = serde_json::from_slice(&raw).ok()?;
    (measured.gpu_key == gpu_key && measured.usable()).then_some(measured)
}

pub fn has_measurement(root: &Path, gpu_key: &str, max_ctx: i64, mtp: bool) -> bool {
    read_result(
        &result_path(&cache_dir(root, gpu_key), max_ctx, mtp),
        gpu_key,
    )
    .is_some()
}

pub fn record(root: &Path, measurement: &Measurement) -> Result<(), String> {
    if !measurement.usable() {
        return Ok(());
    }
    let dir = cache_dir(root, &measurement.gpu_key);
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let destination = result_path(&dir, measurement.max_ctx, measurement.mtp);
    let temporary = dir.join(format!("{}.tmp", uuid::Uuid::new_v4()));
    let content = serde_json::to_vec(measurement).map_err(|error| error.to_string())?;
    let result = fs::write(&temporary, content).and_then(|()| fs::rename(&temporary, &destination));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(|error| error.to_string())
}

pub fn recommend(root: &Path, gpu_key: &str, conservative: Recommendation) -> Recommendation {
    let dir = cache_dir(root, gpu_key);
    let Some(baseline) = read_result(
        &result_path(&dir, conservative.max_ctx, conservative.mtp),
        gpu_key,
    ) else {
        return conservative;
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return conservative;
    };
    let Some(winner) = entries
        .filter_map(Result::ok)
        .filter_map(|entry| read_result(&entry.path(), gpu_key))
        .filter(|option| option.max_ctx >= conservative.max_ctx)
        .filter(|option| option.first_token_ms <= baseline.first_token_ms * 1.10 + 50.0)
        .filter(|option| option.answer_time_ms() <= baseline.answer_time_ms() * 0.92)
        .min_by(|left, right| left.answer_time_ms().total_cmp(&right.answer_time_ms()))
    else {
        return conservative;
    };
    Recommendation {
        max_ctx: winner.max_ctx,
        mtp: winner.mtp,
        source: "measured on this graphics card".into(),
    }
}

/// Time an ordinary completion and a retrieval prompt through the real loopback server.
pub async fn measure_profile(
    port: u16,
    api_key: &str,
    model: &str,
    gpu_key: &str,
    max_ctx: i64,
    mtp: bool,
) -> Result<Measurement, String> {
    let client = super::local_ai_client(Duration::from_secs(30))?;
    let url = format!("http://127.0.0.1:{port}/v1/chat/completions");
    let prompt = "Start with KOTOBA. Then describe a bicycle repair in about 120 words.";
    let (answer, tokens, short_ttft, elapsed) =
        probe(&client, &url, api_key, model, prompt, 256).await?;
    let long_prompt = format!(
        "The stored passcode is JUNIPER-92.\n{}\nReturn only the stored passcode.",
        "The lookout recorded still air and a quiet sky at the observatory.\n".repeat(400)
    );
    let (retrieval, _, long_ttft, _) =
        probe(&client, &url, api_key, model, &long_prompt, 32).await?;
    let decode_time = (elapsed - short_ttft).max(0.001);
    Ok(Measurement {
        gpu_key: gpu_key.to_string(),
        max_ctx,
        mtp,
        tokens_per_second: f64::from(tokens.saturating_sub(1)) / decode_time,
        first_token_ms: (short_ttft * 0.75 + long_ttft * 0.25) * 1000.0,
        verified: tokens >= 20 && answer.contains("KOTOBA") && retrieval.contains("JUNIPER-92"),
    })
}

async fn probe(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
    model: &str,
    prompt: &str,
    max_tokens: u32,
) -> Result<(String, u32, f64, f64), String> {
    let body = serde_json::json!({
        "model": model,
        "messages": [{"role": "user", "content": prompt}],
        "reasoning_effort": "off",
        "max_tokens": max_tokens,
        "seed": 321,
        "stream": true,
        "stream_options": {"include_usage": true},
    });
    let started = Instant::now();
    let request = client.post(url).json(&body);
    let request = if api_key.is_empty() {
        request
    } else {
        request.bearer_auth(api_key)
    };
    let response = request
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| error.to_string())?;
    let mut stream = response.bytes_stream();
    let mut pending = Vec::new();
    let mut answer = String::new();
    let mut tokens = 0;
    let mut first = None;
    while let Some(chunk) = stream.next().await {
        pending.extend_from_slice(&chunk.map_err(|error| error.to_string())?);
        while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            let Ok(line) = std::str::from_utf8(&line) else {
                continue;
            };
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            if data.trim() == "[DONE]" {
                let first =
                    first.ok_or_else(|| "Local AI calibration produced no text".to_string())?;
                return Ok((answer, tokens, first, started.elapsed().as_secs_f64()));
            }
            let Ok(event) = serde_json::from_str::<serde_json::Value>(data.trim()) else {
                continue;
            };
            if let Some(content) = event
                .pointer("/choices/0/delta/content")
                .and_then(|value| value.as_str())
                .filter(|text| !text.is_empty())
            {
                first.get_or_insert_with(|| started.elapsed().as_secs_f64());
                answer.push_str(content);
            }
            if let Some(count) = event
                .pointer("/usage/completion_tokens")
                .and_then(|value| value.as_u64())
            {
                tokens = u32::try_from(count).unwrap_or_default();
            }
        }
    }
    Err("Local AI calibration ended before completing".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tuning_keeps_context_and_requires_a_relevant_verified_speedup() {
        let root = std::env::temp_dir().join(format!("kotoba-tuning-{}", uuid::Uuid::new_v4()));
        let key = "test-gpu:driver-123:cuda13:polystrata-0.2.20-poly.12:gsq-rco-iq3xxs-mtp";
        let baseline = Recommendation {
            max_ctx: 32_768,
            mtp: false,
            source: "preset".into(),
        };
        let mut sample = Measurement {
            gpu_key: key.into(),
            max_ctx: baseline.max_ctx,
            mtp: false,
            tokens_per_second: 40.0,
            first_token_ms: 200.0,
            verified: true,
        };
        record(&root, &sample).unwrap();
        sample.mtp = true;
        sample.tokens_per_second = 60.0;
        sample.verified = false;
        record(&root, &sample).unwrap();
        assert_eq!(recommend(&root, key, baseline.clone()), baseline);
        sample.verified = true;
        sample.max_ctx = 16_384;
        record(&root, &sample).unwrap();
        assert_eq!(recommend(&root, key, baseline.clone()), baseline);
        sample.max_ctx = baseline.max_ctx;
        sample.first_token_ms = 900.0;
        record(&root, &sample).unwrap();
        assert_eq!(recommend(&root, key, baseline.clone()), baseline);
        sample.first_token_ms = 220.0;
        record(&root, &sample).unwrap();
        assert!(has_measurement(&root, key, sample.max_ctx, sample.mtp));
        assert!(recommend(&root, key, baseline.clone()).mtp);
        assert_eq!(
            recommend(&root, "another-driver", baseline.clone()),
            baseline
        );
        fs::remove_dir_all(root).unwrap();
    }
}
