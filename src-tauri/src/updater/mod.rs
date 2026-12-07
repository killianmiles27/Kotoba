use serde::{Deserialize, Serialize};
use std::path::Path;

pub const GITHUB_REPO: &str = "killianmiles27/Kotoba";

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_notes: String,
    pub release_url: String,
    pub download_url: Option<String>,
    pub asset_name: Option<String>,
    pub published_at: Option<String>,
}

pub fn parse_semver(v: &str) -> Option<(u64, u64, u64)> {
    let v = v.strip_prefix('v').unwrap_or(v);
    let (version, _) = v.split_once('+').unwrap_or((v, ""));
    if version.contains('-') {
        return None;
    }
    let mut parts = version.split('.');
    let result = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    if parts.next().is_some() {
        return None;
    }
    Some(result)
}

pub fn is_newer_stable(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(current), Some(candidate)) => candidate > current,
        _ => false,
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

fn select_asset<'a>(assets: &'a [Asset], os: &str) -> Option<&'a Asset> {
    let extensions: &[&str] = match os {
        "windows" => &[".exe", ".msi"],
        "macos" => &[".dmg"],
        "linux" => &[".appimage"],
        _ => return None,
    };
    let arch_hints: &[&str] = if os == "macos" {
        match std::env::consts::ARCH {
            "aarch64" => &["aarch64", "arm64"],
            "x86_64" => &["x64", "x86_64", "intel"],
            _ => &[],
        }
    } else {
        &[]
    };
    if !arch_hints.is_empty() {
        if let Some(matched) = extensions.iter().find_map(|ext| {
            assets.iter().find(|a| {
                let lower = a.name.to_ascii_lowercase();
                lower.ends_with(ext) && arch_hints.iter().any(|h| lower.contains(h))
            })
        }) {
            return Some(matched);
        }
    }
    extensions.iter().find_map(|ext| {
        assets
            .iter()
            .find(|a| a.name.to_ascii_lowercase().ends_with(ext))
    })
}

/// Uniform, explicit error for an updater request rejected by the transport
/// egress policy. The message makes it clear that nothing hit the network.
fn update_egress_error(
    stage: &str,
    error: crate::providers::airgap::AirGapError,
) -> String {
    format!(
        "{stage} blocked by air-gap deployment policy: {error}. No network request was sent (fail-closed)."
    )
}

fn valid_download_url(raw: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(raw) else {
        return false;
    };
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(
            url.host_str(),
            Some("github.com" | "objects.githubusercontent.com")
        )
}

pub async fn check_for_update() -> Result<UpdateInfo, String> {
    let repo = std::env::var("KOTOBA_UPDATE_REPO").unwrap_or_else(|_| GITHUB_REPO.to_owned());
    let parts: Vec<_> = repo.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|p| {
            p.is_empty()
                || !p
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        })
    {
        return Err("Invalid update repository".into());
    }
    // Gate the manifest endpoint before the client sends any bytes. In
    // `defense_airgap` this fails with an explicit air-gap error.
    let manifest_url = format!("https://api.github.com/repos/{repo}/releases/latest");
    crate::providers::airgap::check_egress_allowed(&manifest_url)
        .map_err(|error| update_egress_error("Update manifest check", error))?;
    let client = reqwest::Client::builder()
        .user_agent("Kotoba-Updater/1.0")
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let release: Release = client
        .get(manifest_url)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    if release.draft || release.prerelease || parse_semver(&release.tag_name).is_none() {
        return Err("Latest release is not a stable version".into());
    }
    let current_version = env!("CARGO_PKG_VERSION").to_owned();
    let asset = select_asset(&release.assets, std::env::consts::OS);
    Ok(UpdateInfo {
        update_available: is_newer_stable(&current_version, &release.tag_name),
        current_version,
        latest_version: release.tag_name.clone(),
        release_notes: release.body.unwrap_or_default(),
        release_url: release.html_url,
        download_url: asset.map(|a| a.browser_download_url.clone()),
        asset_name: asset.map(|a| a.name.clone()),
        published_at: release.published_at,
    })
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct UpdateProgressEvent {
    pub percent: f64,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub status: String,
}

pub async fn download_and_launch_update(
    app: &tauri::AppHandle,
    download_url: &str,
    asset_name: &str,
) -> Result<String, String> {
    use tauri::Emitter;
    // The release asset is remote egress too: check it before opening a
    // client, emitting progress or writing a file.
    crate::providers::airgap::check_egress_allowed(download_url)
        .map_err(|error| update_egress_error("Update release download", error))?;
    if !valid_download_url(download_url) {
        return Err("Invalid update download URL".into());
    }
    // Only permit a plain installer filename; never let a release control a path or shell syntax.
    if asset_name.is_empty()
        || asset_name == "."
        || asset_name == ".."
        || !asset_name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_' | b' '))
    {
        return Err("Invalid installer filename".into());
    }
    let dummy = [Asset {
        name: asset_name.to_owned(),
        browser_download_url: String::new(),
    }];
    if select_asset(&dummy, std::env::consts::OS).is_none() {
        return Err("Invalid installer type".into());
    }
    let _ = app.emit(
        "update://progress",
        UpdateProgressEvent {
            percent: 0.0,
            downloaded_bytes: 0,
            total_bytes: 0,
            status: "Downloading update…".to_string(),
        },
    );
    let client = reqwest::Client::builder()
        .user_agent("Kotoba-Updater/1.0")
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 10
                || !(valid_download_url(attempt.url().as_str())
                    || (attempt.url().scheme() == "https"
                        && attempt.url().host_str()
                            == Some("release-assets.githubusercontent.com")
                        && attempt.url().port().is_none()
                        && attempt.url().username().is_empty()
                        && attempt.url().password().is_none()))
            {
                return attempt.error("Unsafe update redirect");
            }
            match crate::providers::airgap::check_egress_allowed(attempt.url().as_str()) {
                Ok(()) => attempt.follow(),
                Err(error) => attempt.error(format!(
                    "Update release download blocked by air-gap deployment policy: {error}"
                )),
            }
        }))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get(download_url)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    let total_bytes = response.content_length().unwrap_or(0);
    let dir = std::env::temp_dir().join("kotoba-updates");
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| e.to_string())?;
    let path = dir.join(Path::new(asset_name));
    let mut file = tokio::fs::File::create(&path)
        .await
        .map_err(|e| e.to_string())?;
    let mut stream = response.bytes_stream();
    use futures_util::StreamExt;
    use tokio::io::AsyncWriteExt;
    let mut downloaded_bytes: u64 = 0;
    let mut last_emit = std::time::Instant::now();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| e.to_string())?;
        file.write_all(&bytes)
            .await
            .map_err(|e| e.to_string())?;
        downloaded_bytes += bytes.len() as u64;
        if last_emit.elapsed() >= std::time::Duration::from_millis(150) {
            last_emit = std::time::Instant::now();
            let percent = if total_bytes > 0 {
                ((downloaded_bytes as f64 / total_bytes as f64) * 100.0).clamp(0.0, 99.0)
            } else {
                50.0
            };
            let _ = app.emit(
                "update://progress",
                UpdateProgressEvent {
                    percent,
                    downloaded_bytes,
                    total_bytes,
                    status: format!("Downloading update… {}%", percent.round() as u32),
                },
            );
        }
    }
    file.flush().await.map_err(|e| e.to_string())?;
    drop(file);
    let _ = app.emit(
        "update://progress",
        UpdateProgressEvent {
            percent: 100.0,
            downloaded_bytes,
            total_bytes,
            status: "Installing update & restarting…".to_string(),
        },
    );
    #[cfg(target_os = "windows")]
    let result = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let current_exe = std::env::current_exe().ok();
        let installer_str = path.to_string_lossy().replace('\'', "''");
        let is_msi = asset_name.to_ascii_lowercase().ends_with(".msi");
        let relaunch = current_exe
            .as_ref()
            .map(|p| {
                let s = p.to_string_lossy().replace('\'', "''");
                format!("; if (Test-Path '{s}') {{ Start-Process -FilePath '{s}' }}")
            })
            .unwrap_or_default();
        // Wait briefly for Kotoba to exit cleanly so the binary isn't locked,
        // run the NSIS (.exe /S) or MSI (/passive) installer silently in-place,
        // then relaunch Kotoba automatically.
        let ps_cmd = if is_msi {
            format!(
                "Start-Sleep -Milliseconds 900; Start-Process -FilePath 'msiexec.exe' -ArgumentList '/i','{installer_str}','/passive','/norestart' -Wait{relaunch}"
            )
        } else {
            format!(
                "Start-Sleep -Milliseconds 900; Start-Process -FilePath '{installer_str}' -ArgumentList '/S' -Wait{relaunch}"
            )
        };
        std::process::Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps_cmd])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
    };
    #[cfg(target_os = "macos")]
    let result = std::process::Command::new("open").arg(&path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let result = std::process::Command::new("xdg-open").arg(&path).spawn();
    #[cfg(not(any(windows, unix)))]
    return Err("Unsupported operating system".into());
    #[cfg(any(windows, unix))]
    {
        result.map_err(|e| e.to_string())?;
        Ok(path.to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions() {
        assert_eq!(parse_semver("v1.2.0"), Some((1, 2, 0)));
        assert_eq!(parse_semver("v1.2.0-beta.1"), None);
        assert_eq!(parse_semver("1.2.0-rc.1"), None);
        assert_eq!(parse_semver("1.2.0-alpha"), None);
        assert_eq!(parse_semver("1.2"), None);
        assert!(is_newer_stable("1.2.0", "v1.3.0"));
        assert!(!is_newer_stable("1.2.0", "v2.0.0-beta.1"));
        assert!(!is_newer_stable("1.2.0", "1.2.0"));
    }
    #[test]
    fn assets_by_platform() {
        let assets: Vec<_> = ["a.msi", "a.exe", "a.dmg", "a.AppImage"]
            .iter()
            .map(|n| Asset {
                name: n.to_string(),
                browser_download_url: String::new(),
            })
            .collect();
        assert_eq!(select_asset(&assets, "windows").unwrap().name, "a.exe");
        assert_eq!(select_asset(&assets, "macos").unwrap().name, "a.dmg");
        assert_eq!(select_asset(&assets, "linux").unwrap().name, "a.AppImage");
        assert!(select_asset(&assets, "other").is_none());
    }
    #[test]
    fn origins() {
        assert!(valid_download_url("https://github.com/a/b"));
        assert!(valid_download_url(
            "https://objects.githubusercontent.com/a"
        ));
        assert!(!valid_download_url("https://github.com.evil.test/a"));
        assert!(!valid_download_url("https://github.com@evil.test/a"));
        assert!(!valid_download_url("http://github.com/a"));
    }
}
