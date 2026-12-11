use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

pub const GITHUB_REPO: &str = "killianmiles27/Kotoba";

/// Hard ceiling for a downloaded update asset (512 MiB). Real installers are
/// one to two orders of magnitude smaller, so anything past this is either a
/// mis-served response or a compromised/oversized release asset filling the
/// temp disk. Enforced against the advertised `Content-Length` *and* against
/// the running byte total, since the header can lie or be absent.
pub const MAX_UPDATE_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;

/// Bytes per MiB, so ceiling checks and their error strings agree on one
/// human-readable unit.
const MIB: u64 = 1024 * 1024;

/// Hard ceiling for a signed-asset manifest (`.sig.json`). Real manifests
/// are a few hundred bytes; anything larger is not a manifest we produced.
pub const MAX_UPDATE_MANIFEST_BYTES: u64 = 64 * 1024;

/// Schema identifier every signed update manifest must carry. Bump only
/// together with the signer (`scripts/sign-update-assets.mjs`) and the
/// canonical message below.
pub const UPDATE_MANIFEST_SCHEMA: &str = "kotoba-update/1";
pub const UPDATE_MANIFEST_ALGORITHM: &str = "ed25519";

/// Compile-time Ed25519 public key (raw 32-byte hex) trusted to sign update
/// manifests. Supplied to release builds as the GitHub *variable*
/// `KOTOBA_UPDATE_PUBLIC_KEY_HEX`; absent/empty in ordinary dev builds via
/// `option_env!`, in which case automatic installation fails closed and
/// updates fall back to the manual releases page.
fn bundled_update_public_key_hex() -> &'static str {
    option_env!("KOTOBA_UPDATE_PUBLIC_KEY_HEX").unwrap_or("")
}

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
    /// True only when the selected asset carries a manifest whose
    /// Ed25519 signature verifies under the bundled public key for the
    /// exact (version, asset, sha256) triple. `download_url` is present
    /// only then; unsigned/unverifiable updates keep it `None` so the UI
    /// offers the manual releases page instead of an automatic install.
    #[serde(default)]
    pub update_verified: bool,
    /// Lowercase hex SHA-256 of the selected asset, taken from the
    /// verified signed manifest. `None` unless `update_verified`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_sha256: Option<String>,
    /// Outcome of the last unattended install, reported once on the first
    /// successful update check after the installer ran. `None` when there is
    /// nothing to report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_install: Option<InstallResult>,
}

/// How an unattended installer finished. `Succeeded` is the only outcome that
/// relaunches the app; every other outcome leaves the app closed so the old
/// binary is never presented as an updated build.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstallOutcome {
    Succeeded,
    RebootRequired,
    Cancelled,
    Failed,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum InstallerKind {
    Msi,
    Nsis,
}

impl InstallerKind {
    fn as_str(self) -> &'static str {
        match self {
            InstallerKind::Msi => "msi",
            InstallerKind::Nsis => "nsis",
        }
    }
}

/// Persistent record of the last unattended install attempt. The installer
/// wrapper writes it after the app process exits, so the next launch can
/// report what happened instead of pretending the update worked.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct InstallResult {
    pub outcome: InstallOutcome,
    pub installer: InstallerKind,
    pub asset_name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub message: String,
    pub finished_at: String,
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

#[derive(Deserialize, Clone)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// Sidecar manifest (<asset name>.sig.json) produced by
/// `scripts/sign-update-assets.mjs` at release-publish time. The signature
/// covers the canonical message built from version/asset_name/sha256.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct SignedAssetManifest {
    pub schema: String,
    pub algorithm: String,
    pub version: String,
    pub asset_name: String,
    pub sha256: String,
    pub signature: String,
}

/// Exact bytes the publisher signs. Changing this string invalidates every
/// previously signed manifest (fail closed); the signer in Node builds the
/// identical string. Ends with a trailing newline.
pub fn canonical_signed_message(version: &str, asset_name: &str, sha256_hex: &str) -> String {
    format!("KotobaUpdate/v1\n{version}\n{asset_name}\n{sha256_hex}\n")
}

/// Tag -> signed version (`v1.2.3` -> `1.2.3`). Rejects prerelease/build
/// suffixes the signer would never emit.
pub fn normalize_release_version(tag: &str) -> Option<String> {
    let stripped = tag.strip_prefix('v').unwrap_or(tag);
    if stripped.contains('+') || parse_semver(stripped).is_none() {
        return None;
    }
    Some(stripped.to_owned())
}

/// Parse a raw 32-byte public key from hex. Fails closed (None) on empty,
/// malformed, wrong-length, or all-zero input — an all-zero placeholder
/// provisioned by mistake must never become a trust anchor.
fn update_public_key_bytes_from_hex(raw: &str) -> Option<[u8; 32]> {
    let trimmed = raw.trim();
    if trimmed.len() != 64 {
        return None;
    }
    let decoded = hex::decode(trimmed).ok()?;
    let bytes: [u8; 32] = decoded.try_into().ok()?;
    if bytes.iter().all(|b| *b == 0) {
        return None;
    }
    Some(bytes)
}

/// The bundled publisher key, if this build was provisioned with a valid one.
fn bundled_update_public_key() -> Option<VerifyingKey> {
    let bytes = update_public_key_bytes_from_hex(bundled_update_public_key_hex())?;
    VerifyingKey::from_bytes(&bytes).ok()
}

/// SHA-256 fields must be exactly 64 lowercase hex chars (the signer's
/// output). Uppercase or short digests are rejected before verification.
fn parse_lower_sha256_hex(raw: &str) -> Option<[u8; 32]> {
    if raw.len() != 64 || raw != raw.to_ascii_lowercase() {
        return None;
    }
    let decoded = hex::decode(raw).ok()?;
    decoded.try_into().ok()
}

fn parse_signature_hex(raw: &str) -> Option<Signature> {
    if raw.len() != 128 || raw != raw.to_ascii_lowercase() {
        return None;
    }
    let decoded = hex::decode(raw).ok()?;
    let bytes: [u8; 64] = decoded.try_into().ok()?;
    Some(Signature::from_bytes(&bytes))
}

/// Verify only the cryptographic signature over a manifest's own fields.
fn verify_manifest_signature(
    manifest: &SignedAssetManifest,
    public_key: &VerifyingKey,
) -> Result<(), String> {
    let signature = parse_signature_hex(&manifest.signature)
        .ok_or_else(|| "signed update manifest has a malformed signature".to_string())?;
    let message = canonical_signed_message(&manifest.version, &manifest.asset_name, &manifest.sha256);
    public_key
        .verify_strict(message.as_bytes(), &signature)
        .map_err(|_| "signed update manifest signature verification failed".to_string())
}

/// Verify a manifest binds the backend-selected asset: schema/algorithm,
/// exact expected version and asset name, well-formed lowercase digest,
/// and a valid Ed25519 signature from the bundled publisher key.
fn verify_signed_asset_manifest(
    manifest: &SignedAssetManifest,
    expected_version: &str,
    expected_asset_name: &str,
    public_key: &VerifyingKey,
) -> Result<(), String> {
    if manifest.schema != UPDATE_MANIFEST_SCHEMA {
        return Err("signed update manifest has an unsupported schema".into());
    }
    if manifest.algorithm != UPDATE_MANIFEST_ALGORITHM {
        return Err("signed update manifest has an unsupported algorithm".into());
    }
    if manifest.version != expected_version {
        return Err("signed update manifest version does not match the selected release".into());
    }
    if manifest.asset_name != expected_asset_name {
        return Err("signed update manifest asset does not match the selected asset".into());
    }
    if parse_lower_sha256_hex(&manifest.sha256).is_none() {
        return Err("signed update manifest has a malformed sha256 digest".into());
    }
    if normalize_release_version(&manifest.version).is_none() {
        return Err("signed update manifest has a malformed version".into());
    }
    verify_manifest_signature(manifest, public_key)
}

/// Sidecar name for a selected asset (`<asset>.sig.json`), matched exactly
/// against the release's own asset list — never constructed into a URL.
fn manifest_asset_name(asset_name: &str) -> String {
    format!("{asset_name}.sig.json")
}

/// Plain installer filename gate for a backend-selected asset. Defense in
/// depth: the name came from the release feed, but it must still never be
/// able to steer a path or shell syntax.
fn validate_installer_asset_name(asset_name: &str) -> Result<(), String> {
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
    Ok(())
}

/// True when the running Windows executable lives inside a per-machine
/// Program Files directory (MSI install), rather than per-user AppData (NSIS).
fn is_per_machine_windows_path(exe_path: &Path) -> bool {
    let normalized = exe_path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    let mut roots: Vec<String> = Vec::new();
    for var in ["PROGRAMFILES", "PROGRAMFILES(X86)"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim().replace('/', "\\").to_ascii_lowercase();
            if !trimmed.is_empty() {
                roots.push(trimmed.trim_end_matches('\\').to_string());
            }
        }
    }
    for fallback in ["c:\\program files", "c:\\program files (x86)"] {
        if !roots.iter().any(|r| r == fallback) {
            roots.push(fallback.to_string());
        }
    }
    roots
        .iter()
        .any(|root| normalized == *root || normalized.starts_with(&format!("{root}\\")))
}

/// Windows Installer service exit codes that matter for unattended updates.
pub const MSI_EXIT_SUCCESS: i32 = 0;
pub const MSI_EXIT_SUCCESS_REBOOT_REQUIRED: i32 = 3010;
pub const MSI_EXIT_REBOOT_INITIATED: i32 = 1641;
pub const MSI_EXIT_USER_CANCELLED: i32 = 1602;
/// `ERROR_CANCELLED` surfaced when the user declines the elevation prompt.
pub const MSI_EXIT_ELEVATION_CANCELLED: i32 = 1223;

/// Map a Windows installer exit status to a user-facing outcome. MSI has
/// well-known success/reboot/cancel codes; NSIS only defines 0 as success, so
/// any NSIS code other than 0 (and the reboot codes Windows may pass through)
/// is a hard failure rather than a false success.
#[allow(dead_code)]
fn classify_windows_installer_exit(kind: InstallerKind, exit_code: i32) -> InstallOutcome {
    match exit_code {
        MSI_EXIT_SUCCESS => InstallOutcome::Succeeded,
        MSI_EXIT_SUCCESS_REBOOT_REQUIRED | MSI_EXIT_REBOOT_INITIATED => {
            InstallOutcome::RebootRequired
        }
        MSI_EXIT_USER_CANCELLED | MSI_EXIT_ELEVATION_CANCELLED if kind == InstallerKind::Msi => {
            InstallOutcome::Cancelled
        }
        _ => InstallOutcome::Failed,
    }
}

/// Only a clean installer exit may relaunch Kotoba. A reboot-pending install
/// must not relaunch (Windows still has files to replace), and failures must
/// stay closed so the unchanged binary is not mistaken for the new version.
#[allow(dead_code)]
fn should_relaunch_after_install(outcome: InstallOutcome) -> bool {
    outcome == InstallOutcome::Succeeded
}

/// Stable location shared with the detached installer wrapper. It lives in the
/// per-user Local AppData folder (not the OS temp folder) so the report still
/// exists after the reboot that a 3010/1641 install may require.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn install_result_path() -> std::path::PathBuf {
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let trimmed = local_app_data.trim();
        if !trimmed.is_empty() {
            return std::path::PathBuf::from(trimmed)
                .join("Kotoba")
                .join("updates")
                .join("install-result.json");
        }
    }
    std::env::temp_dir()
        .join("kotoba-updates")
        .join("install-result.json")
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn parse_install_result(raw: &str) -> Option<InstallResult> {
    serde_json::from_str(raw.trim_start_matches('\u{feff}').trim()).ok()
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn read_install_result_from(path: &Path) -> Option<InstallResult> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| parse_install_result(&raw))
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn take_install_result_from(path: &Path) -> Option<InstallResult> {
    let raw = std::fs::read_to_string(path).ok()?;
    let _ = std::fs::remove_file(path);
    parse_install_result(&raw)
}

/// Read (without consuming) the persisted outcome of the last install.
pub fn read_last_install_result() -> Option<InstallResult> {
    read_install_result_from(&install_result_path())
}

/// Consume the persisted outcome so it is reported exactly once.
pub fn take_last_install_result() -> Option<InstallResult> {
    take_install_result_from(&install_result_path())
}

fn current_install_prefers_msi() -> bool {
    if cfg!(target_os = "windows") {
        std::env::current_exe()
            .map(|p| is_per_machine_windows_path(&p))
            .unwrap_or(false)
    } else {
        false
    }
}

fn select_asset_for_install<'a>(
    assets: &'a [Asset],
    os: &str,
    prefer_msi: bool,
) -> Option<&'a Asset> {
    let extensions: &[&str] = match os {
        "windows" if prefer_msi => &[".msi", ".exe"],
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

fn select_asset<'a>(assets: &'a [Asset], os: &str) -> Option<&'a Asset> {
    select_asset_for_install(assets, os, false)
}

/// Uniform, explicit error for an updater request rejected by the transport
/// egress policy. The message makes it clear that nothing hit the network.
fn update_egress_error(stage: &str, error: crate::providers::airgap::AirGapError) -> String {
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

/// HTTP client for release-asset downloads (installer and manifest
/// sidecar). Redirects are followed only to allow-listed HTTPS GitHub
/// asset hosts and only where air-gap policy permits the target.
fn build_update_download_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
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
        .map_err(|e| e.to_string())
}

/// Backend-selected view of the latest stable release: the platform
/// installer asset chosen here (and only here) plus its sidecar entry in
/// the same release's asset list. The renderer never supplies either.
struct LatestReleaseSelection {
    tag_name: String,
    version: String,
    body: Option<String>,
    html_url: String,
    published_at: Option<String>,
    asset: Option<Asset>,
    manifest_asset: Option<Asset>,
}

async fn fetch_latest_release_selection() -> Result<LatestReleaseSelection, String> {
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
    let version = normalize_release_version(&release.tag_name)
        .ok_or_else(|| "Latest release is not a stable version".to_string())?;
    let asset = select_asset_for_install(
        &release.assets,
        std::env::consts::OS,
        current_install_prefers_msi(),
    )
    .cloned();
    let manifest_asset = asset.as_ref().and_then(|selected| {
        let sidecar = manifest_asset_name(&selected.name);
        release
            .assets
            .iter()
            .find(|candidate| candidate.name == sidecar)
            .cloned()
    });
    Ok(LatestReleaseSelection {
        tag_name: release.tag_name,
        version,
        body: release.body,
        html_url: release.html_url,
        published_at: release.published_at,
        asset,
        manifest_asset,
    })
}

/// Download a small manifest sidecar with a hard size ceiling. The URL is
/// the sidecar asset's own `browser_download_url` from the release feed.
async fn download_manifest_text(url: &str) -> Result<String, String> {
    if !valid_download_url(url) {
        return Err("Invalid update manifest URL".into());
    }
    crate::providers::airgap::check_egress_allowed(url)
        .map_err(|error| update_egress_error("Update manifest download", error))?;
    let client = build_update_download_client()?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    if let Some(total) = response.content_length() {
        if total > MAX_UPDATE_MANIFEST_BYTES {
            return Err("Update manifest exceeds the size ceiling; automatic install refused".into());
        }
    }
    use futures_util::StreamExt;
    let mut stream = response.bytes_stream();
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("update manifest download failed: {e}"))?;
        if bytes.len() as u64 + chunk.len() as u64 > MAX_UPDATE_MANIFEST_BYTES {
            return Err("Update manifest exceeds the size ceiling; automatic install refused".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| "Update manifest is not valid UTF-8".to_string())
}

/// Fetch and verify the signed manifest for a backend-selected asset.
/// Every failure is an error: callers either get a verified manifest or
/// no automatic install at all (fail closed).
async fn fetch_and_verify_signed_manifest(
    selection: &LatestReleaseSelection,
    asset: &Asset,
    public_key: &VerifyingKey,
) -> Result<SignedAssetManifest, String> {
    let sidecar = selection.manifest_asset.as_ref().ok_or_else(|| {
        "no signed manifest for this update; automatic install refused".to_string()
    })?;
    if sidecar.name != manifest_asset_name(&asset.name) {
        return Err("signed update manifest does not match the selected asset".into());
    }
    let text = download_manifest_text(&sidecar.browser_download_url).await?;
    let manifest: SignedAssetManifest = serde_json::from_str(text.trim())
        .map_err(|_| "signed update manifest is not valid JSON".to_string())?;
    verify_signed_asset_manifest(&manifest, &selection.version, &asset.name, public_key)?;
    Ok(manifest)
}

/// Verified manifest for the selected asset, resolving the bundled
/// publisher key first. `None` (with a warning log) when this build has
/// no valid key or verification fails — callers then fall back to the
/// manual releases page rather than offering an automatic install.
async fn verified_manifest_for(
    selection: &LatestReleaseSelection,
) -> Option<SignedAssetManifest> {
    let asset = selection.asset.as_ref()?;
    let public_key = match bundled_update_public_key() {
        Some(key) => key,
        None => {
            tracing::warn!(
                asset = %asset.name,
                "update signing key is not provisioned in this build; automatic update unavailable"
            );
            return None;
        }
    };
    match fetch_and_verify_signed_manifest(selection, asset, &public_key).await {
        Ok(manifest) => Some(manifest),
        Err(error) => {
            tracing::warn!(asset = %asset.name, error = %error, "signed update manifest verification failed");
            None
        }
    }
}

pub async fn check_for_update() -> Result<UpdateInfo, String> {
    let selection = fetch_latest_release_selection().await?;
    let current_version = env!("CARGO_PKG_VERSION").to_owned();
    let update_available = is_newer_stable(&current_version, &selection.tag_name);
    let asset = selection.asset.clone();
    // Only a verified manifest earns a download URL. Unsigned or
    // unverifiable releases (including builds from before signing was
    // provisioned) report `update_available` with no URL, so the UI
    // offers the manual releases page — never an automatic install.
    let verified_manifest = if update_available && asset.is_some() {
        verified_manifest_for(&selection).await
    } else {
        None
    };
    let update_verified = verified_manifest.is_some();
    // Report the previous unattended install exactly once. This runs only
    // after the release feed was read successfully, so a transient network
    // failure never swallows the persisted result.
    let last_install = take_last_install_result();
    if let Some(result) = last_install.as_ref() {
        match result.outcome {
            InstallOutcome::Failed => tracing::warn!(
                asset = %result.asset_name,
                exit_code = ?result.exit_code,
                "previous update installer failed"
            ),
            InstallOutcome::Cancelled => tracing::info!(
                asset = %result.asset_name,
                "previous update installer was cancelled"
            ),
            InstallOutcome::RebootRequired => tracing::info!(
                asset = %result.asset_name,
                "previous update installed and requires a restart"
            ),
            InstallOutcome::Succeeded => tracing::info!(
                asset = %result.asset_name,
                "previous update installed successfully"
            ),
        }
    }
    Ok(UpdateInfo {
        update_available,
        current_version,
        latest_version: selection.tag_name.clone(),
        release_notes: selection.body.clone().unwrap_or_default(),
        release_url: selection.html_url.clone(),
        download_url: if update_verified {
            asset.as_ref().map(|a| a.browser_download_url.clone())
        } else {
            None
        },
        asset_name: asset.map(|a| a.name.clone()),
        published_at: selection.published_at.clone(),
        update_verified,
        asset_sha256: verified_manifest.map(|m| m.sha256),
        last_install,
    })
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct UpdateProgressEvent {
    pub percent: f64,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub status: String,
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn ps_single_quote(value: &str) -> String {
    value.replace('\'', "''")
}

/// Build the detached PowerShell wrapper that waits for this process to exit,
/// runs the silent installer, persists the real installer exit status, shows a
/// native notice when the app must not be relaunched, and relaunches Kotoba
/// only after a clean install. A reboot-pending install deliberately does not
/// relaunch because Windows still has files to replace.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn build_windows_installer_script(
    installer_path: &Path,
    asset_name: &str,
    kind: InstallerKind,
    relaunch_path: Option<&Path>,
    current_pid: u32,
    result_path: &Path,
    version: Option<&str>,
) -> String {
    let installer = ps_single_quote(&installer_path.to_string_lossy());
    let result_path = ps_single_quote(&result_path.to_string_lossy());
    let asset_name = ps_single_quote(asset_name);
    let version_label = version
        .map(|v| format!("Kotoba {}", ps_single_quote(v)))
        .unwrap_or_else(|| "Kotoba".to_string());
    let version_json = version
        .map(|v| format!("'{}'", ps_single_quote(v)))
        .unwrap_or_else(|| "$null".to_string());
    let installer_line = match kind {
        InstallerKind::Msi => format!(
            "$installer = '{installer}'\n  $installerArgs = '/i \"' + $installer + '\" /passive /norestart'\n  $proc = Start-Process -FilePath 'msiexec.exe' -ArgumentList $installerArgs -Wait -PassThru"
        ),
        InstallerKind::Nsis => format!(
            "$proc = Start-Process -FilePath '{installer}' -ArgumentList '/S' -Wait -PassThru"
        ),
    };
    let cancel_condition = match kind {
        InstallerKind::Msi => "$code -eq 1602 -or $code -eq 1223",
        InstallerKind::Nsis => "$false",
    };
    let relaunch = relaunch_path
        .map(|p| {
            let s = ps_single_quote(&p.to_string_lossy());
            format!(
                "if ($outcome -eq 'succeeded' -and (Test-Path -LiteralPath '{s}')) {{\n  Start-Process -FilePath '{s}'\n}}\n"
            )
        })
        .unwrap_or_default();
    format!(
        r#"$ErrorActionPreference = 'Continue'
Wait-Process -Id {current_pid} -Timeout 15 -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300
$code = -1
try {{
  {installer_line}
  $code = [int]$proc.ExitCode
}} catch {{
  $code = -1
}}
$outcome = if ($code -eq 0) {{ 'succeeded' }} elseif ($code -eq 3010 -or $code -eq 1641) {{ 'reboot_required' }} elseif ({cancel_condition}) {{ 'cancelled' }} else {{ 'failed' }}
$message = if ($outcome -eq 'succeeded') {{
  '{version_label} installed successfully.'
}} elseif ($outcome -eq 'reboot_required') {{
  '{version_label} was installed, but Windows must restart to finish the update. Kotoba was not relaunched; open it again after the restart.'
}} elseif ($outcome -eq 'cancelled') {{
  'Kotoba update was cancelled. Your installed version is unchanged. Open Kotoba again or retry the update.'
}} else {{
  "Kotoba update failed (installer exit code $code). Your installed version is unchanged. Open Kotoba again or retry the update."
}}
$result = [pscustomobject]@{{
  outcome = $outcome
  installer = '{kind}'
  asset_name = '{asset_name}'
  version = {version_json}
  exit_code = $code
  message = $message
  finished_at = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
}}
try {{
  $resultDir = Split-Path -Parent '{result_path}'
  if ($resultDir -and -not (Test-Path -LiteralPath $resultDir)) {{ New-Item -ItemType Directory -Force -Path $resultDir | Out-Null }}
  $json = $result | ConvertTo-Json -Compress
  [System.IO.File]::WriteAllText('{result_path}', $json, (New-Object System.Text.UTF8Encoding($false)))
}} catch {{}}
if ($outcome -ne 'succeeded') {{
  try {{
    Add-Type -AssemblyName System.Windows.Forms
    $icon = if ($outcome -eq 'reboot_required') {{ 'Information' }} else {{ 'Warning' }}
    [System.Windows.Forms.MessageBox]::Show($message, 'Kotoba update', 'OK', $icon) | Out-Null
  }} catch {{}}
}}
{relaunch}"#,
        kind = kind.as_str(),
    )
}

/// Download and launch the latest update, bound end-to-end by the
/// signed manifest. The renderer supplies nothing: the asset is
/// re-selected here from the latest stable release, its publisher
/// signature is verified, the downloaded bytes are hashed while
/// streaming, and the digest must match the signed manifest before
/// any installer is launched. Every failure path deletes the partial
/// download and launches nothing (fail closed).
pub async fn download_and_launch_verified_update(app: &tauri::AppHandle) -> Result<String, String> {
    use tauri::Emitter;
    static INSTALL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _install_guard = INSTALL_LOCK
        .try_lock()
        .map_err(|_| "An update installation is already in progress".to_string())?;
    let _ = app.emit(
        "update://progress",
        UpdateProgressEvent {
            percent: 0.0,
            downloaded_bytes: 0,
            total_bytes: 0,
            status: "Verifying signed update…".to_string(),
        },
    );
    let selection = fetch_latest_release_selection().await?;
    let current_version = env!("CARGO_PKG_VERSION").to_owned();
    if !is_newer_stable(&current_version, &selection.tag_name) {
        return Err("No newer stable update is available".into());
    }
    let asset = selection
        .asset
        .clone()
        .ok_or_else(|| "No installer asset for this platform in the latest release".to_string())?;
    validate_installer_asset_name(&asset.name)?;
    let asset_name = asset.name.clone();
    let download_url = asset.browser_download_url.clone();
    let public_key = bundled_update_public_key().ok_or_else(|| {
        "This Kotoba build was not provisioned with the update signing key; automatic updates are disabled. Download the update manually from the release page.".to_string()
    })?;
    let manifest =
        fetch_and_verify_signed_manifest(&selection, &asset, &public_key)
            .await
            .map_err(|error| {
                format!("{error}; automatic install refused — download the update manually from the release page")
            })?;
    // The release asset is remote egress too: check it before opening a
    // client, emitting progress or writing a file.
    crate::providers::airgap::check_egress_allowed(&download_url)
        .map_err(|error| update_egress_error("Update release download", error))?;
    if !valid_download_url(&download_url) {
        return Err("Invalid update download URL".into());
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
    let client = build_update_download_client()?;
    let response = client
        .get(&download_url)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    let total_bytes = check_declared_download_size(response.content_length())?;
    // One fresh directory per run: a predictable `%TEMP%\kotoba-updates\<asset>`
    // path lets another local process pre-plant a symlink and have the
    // installer downloaded (and then executed) through it.
    let dir = std::env::temp_dir()
        .join("kotoba-updates")
        .join(uuid::Uuid::new_v4().to_string());
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("could not create the update download directory: {e}"))?;
    let path = dir.join(Path::new(&asset_name));
    let mut file = tokio::fs::File::create(&path)
        .await
        .map_err(|e| format!("could not create the update download file: {e}"))?;
    let mut stream = response.bytes_stream();
    use futures_util::StreamExt;
    use tokio::io::AsyncWriteExt;
    let mut downloaded_bytes: u64 = 0;
    let mut hasher = Sha256::new();
    let mut last_emit = std::time::Instant::now();
    let download: Result<(), String> = async {
        while let Some(chunk) = stream.next().await {
            let bytes = chunk.map_err(|e| format!("update download failed: {e}"))?;
            downloaded_bytes = downloaded_bytes.saturating_add(bytes.len() as u64);
            if downloaded_bytes > MAX_UPDATE_DOWNLOAD_BYTES {
                return Err(oversized_download_error(downloaded_bytes));
            }
            hasher.update(&bytes);
            file.write_all(&bytes)
                .await
                .map_err(|e| format!("could not write the update file: {e}"))?;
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
        file.flush()
            .await
            .map_err(|e| format!("could not flush the update file: {e}"))?;
        if total_bytes > 0 && downloaded_bytes < total_bytes {
            return Err(format!(
                "update download was truncated: received {downloaded_bytes} of {total_bytes} bytes"
            ));
        }
        Ok(())
    }
    .await;
    drop(file);
    if let Err(error) = download {
        // Never leave a partial installer behind: it wastes temp space and a
        // later run must not be able to mistake it for a fresh download.
        remove_partial_download(&dir).await;
        return Err(error);
    }
    // Bind the bytes on disk to the signed manifest before launch: the
    // streaming digest must equal the signed digest, and the publisher
    // signature must verify over that computed digest.
    let computed_sha256 = hex::encode(hasher.finalize());
    if computed_sha256 != manifest.sha256 {
        remove_partial_download(&dir).await;
        return Err(
            "Update verification failed: downloaded file does not match the signed manifest; installer was not launched. Download the update manually from the release page."
                .into(),
        );
    }
    let recomputed = SignedAssetManifest {
        sha256: computed_sha256,
        ..manifest.clone()
    };
    if let Err(error) = verify_manifest_signature(&recomputed, &public_key) {
        remove_partial_download(&dir).await;
        return Err(format!(
            "Update verification failed: {error}; installer was not launched. Download the update manually from the release page."
        ));
    }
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
        let current_pid = std::process::id();
        let kind = if asset_name.to_ascii_lowercase().ends_with(".msi") {
            InstallerKind::Msi
        } else {
            InstallerKind::Nsis
        };
        // Match the relaunch target to where the chosen installer actually writes:
        // MSI updates Program Files; NSIS (.exe) installs per-user under %LOCALAPPDATA%\Kotoba.
        let relaunch_path =
            resolve_windows_relaunch_path(current_exe.as_deref(), kind == InstallerKind::Msi);
        let result_path = install_result_path();
        // A result from an older attempt must never be reported for this run.
        let _ = std::fs::remove_file(&result_path);
        let version = Some(selection.version.clone());
        // Wait for the running Kotoba process to exit cleanly so the binary isn't locked,
        // run the matching installer silently in-place, persist the real exit status,
        // and relaunch only when the installer actually replaced this build.
        let ps_cmd = build_windows_installer_script(
            &path,
            &asset_name,
            kind,
            relaunch_path.as_deref(),
            current_pid,
            &result_path,
            version.as_deref(),
        );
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

/// Resolve the executable path to relaunch after a Windows installer finishes.
/// If a per-machine install falls back to the per-user NSIS `.exe` installer
/// (e.g. a release with no `.msi`), relaunch `%LOCALAPPDATA%\Kotoba\kotoba.exe`
/// instead of the untouched Program Files binary to prevent an infinite update loop.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn resolve_windows_relaunch_path(
    current_exe: Option<&Path>,
    is_msi: bool,
) -> Option<std::path::PathBuf> {
    if !is_msi {
        if let Some(exe) = current_exe {
            if is_per_machine_windows_path(exe) {
                if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
                    let trimmed = local_app_data.trim();
                    if !trimmed.is_empty() {
                        return Some(
                            std::path::PathBuf::from(trimmed)
                                .join("Kotoba")
                                .join("kotoba.exe"),
                        );
                    }
                }
            }
        }
    }
    current_exe.map(Path::to_path_buf)
}

/// Reject a download whose advertised size is already past the ceiling and
/// return the expected length (`0` when the server did not advertise one).
fn check_declared_download_size(content_length: Option<u64>) -> Result<u64, String> {
    match content_length {
        Some(total) if total > MAX_UPDATE_DOWNLOAD_BYTES => Err(oversized_download_error(total)),
        Some(total) => Ok(total),
        None => Ok(0),
    }
}

fn oversized_download_error(bytes: u64) -> String {
    format!(
        "Update download refused: {} MiB exceeds the {} MiB ceiling",
        bytes / MIB,
        MAX_UPDATE_DOWNLOAD_BYTES / MIB
    )
}

/// Best-effort removal of a failed run's download directory. The whole
/// per-run directory is removed so no stale installer can survive a failure.
async fn remove_partial_download(dir: &Path) {
    if let Err(error) = tokio::fs::remove_dir_all(dir).await {
        tracing::warn!(
            dir = %dir.display(),
            error = %error,
            "could not remove the partial update download"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_download_size_ceiling_is_enforced() {
        assert_eq!(check_declared_download_size(None).unwrap(), 0);
        assert_eq!(check_declared_download_size(Some(0)).unwrap(), 0);
        assert_eq!(
            check_declared_download_size(Some(120 * MIB)).unwrap(),
            120 * MIB
        );
        assert!(check_declared_download_size(Some(MAX_UPDATE_DOWNLOAD_BYTES)).is_ok());
        let refused = check_declared_download_size(Some(MAX_UPDATE_DOWNLOAD_BYTES + 1))
            .expect_err("an over-ceiling Content-Length must be refused");
        assert!(refused.contains("512 MiB"), "{refused}");
        assert!(refused.contains("refused"), "{refused}");
        assert!(oversized_download_error(MAX_UPDATE_DOWNLOAD_BYTES + MIB).contains("513 MiB"));
    }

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
        assert_eq!(
            select_asset_for_install(&assets, "windows", true)
                .unwrap()
                .name,
            "a.msi"
        );
        assert_eq!(
            select_asset_for_install(&assets, "windows", false)
                .unwrap()
                .name,
            "a.exe"
        );
        assert_eq!(select_asset(&assets, "macos").unwrap().name, "a.dmg");
        assert_eq!(select_asset(&assets, "linux").unwrap().name, "a.AppImage");
        assert!(select_asset(&assets, "other").is_none());
    }
    #[test]
    fn per_machine_windows_detection_and_relaunch() {
        let msi_exe = Path::new(r"C:\Program Files\Kotoba\kotoba.exe");
        let nsis_exe = Path::new(r"C:\Users\alice\AppData\Local\Kotoba\kotoba.exe");
        assert!(is_per_machine_windows_path(msi_exe));
        assert!(is_per_machine_windows_path(Path::new(
            r"C:\Program Files (x86)\Kotoba\kotoba.exe"
        )));
        assert!(!is_per_machine_windows_path(nsis_exe));

        assert_eq!(
            resolve_windows_relaunch_path(Some(msi_exe), true).as_deref(),
            Some(msi_exe)
        );
        assert_eq!(
            resolve_windows_relaunch_path(Some(nsis_exe), false).as_deref(),
            Some(nsis_exe)
        );
        if std::env::var("LOCALAPPDATA").is_ok() {
            let fallback = resolve_windows_relaunch_path(Some(msi_exe), false).unwrap();
            assert!(
                !is_per_machine_windows_path(&fallback),
                "NSIS fallback must not relaunch untouched Program Files binary: {fallback:?}"
            );
            assert!(fallback.ends_with(Path::new("Kotoba").join("kotoba.exe")));
        }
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

    #[test]
    fn installer_exit_status_classification() {
        assert_eq!(
            classify_windows_installer_exit(InstallerKind::Msi, 0),
            InstallOutcome::Succeeded
        );
        assert_eq!(
            classify_windows_installer_exit(InstallerKind::Nsis, 0),
            InstallOutcome::Succeeded
        );
        // 3010/1641 are successful installs that still need a restart.
        for code in [3010, 1641] {
            assert_eq!(
                classify_windows_installer_exit(InstallerKind::Msi, code),
                InstallOutcome::RebootRequired
            );
            assert_eq!(
                classify_windows_installer_exit(InstallerKind::Nsis, code),
                InstallOutcome::RebootRequired
            );
        }
        assert_eq!(
            classify_windows_installer_exit(InstallerKind::Msi, 1602),
            InstallOutcome::Cancelled
        );
        // Declining the UAC prompt is a cancel, not a crash.
        assert_eq!(
            classify_windows_installer_exit(InstallerKind::Msi, 1223),
            InstallOutcome::Cancelled
        );
        // NSIS has no MSI cancel code: 1602 must not be treated as a clean exit.
        assert_eq!(
            classify_windows_installer_exit(InstallerKind::Nsis, 1602),
            InstallOutcome::Failed
        );
        assert_eq!(
            classify_windows_installer_exit(InstallerKind::Nsis, 1223),
            InstallOutcome::Failed
        );
        for code in [1603, 1618, 1, 2, -1, 3009] {
            assert_eq!(
                classify_windows_installer_exit(InstallerKind::Msi, code),
                InstallOutcome::Failed,
                "MSI {code} must be a failure"
            );
            assert_eq!(
                classify_windows_installer_exit(InstallerKind::Nsis, code),
                InstallOutcome::Failed,
                "NSIS {code} must be a failure"
            );
        }
    }

    #[test]
    fn only_clean_installs_relaunch_kotoba() {
        assert!(should_relaunch_after_install(InstallOutcome::Succeeded));
        for outcome in [
            InstallOutcome::RebootRequired,
            InstallOutcome::Cancelled,
            InstallOutcome::Failed,
        ] {
            assert!(
                !should_relaunch_after_install(outcome),
                "{outcome:?} must not relaunch the old app"
            );
        }
        assert!(!should_relaunch_after_install(
            classify_windows_installer_exit(InstallerKind::Msi, 1603)
        ));
        assert!(!should_relaunch_after_install(
            classify_windows_installer_exit(InstallerKind::Msi, 3010)
        ));
        assert!(!should_relaunch_after_install(
            classify_windows_installer_exit(InstallerKind::Msi, 1641)
        ));
        assert!(should_relaunch_after_install(
            classify_windows_installer_exit(InstallerKind::Msi, 0)
        ));
        assert!(should_relaunch_after_install(
            classify_windows_installer_exit(InstallerKind::Nsis, 0)
        ));
    }

    fn sample_installer_script(kind: InstallerKind, with_relaunch: bool) -> String {
        let asset_name = match kind {
            InstallerKind::Msi => "Kotoba_0.1.7_x64_en-US.msi",
            InstallerKind::Nsis => "Kotoba_0.1.7_x64-setup.exe",
        };
        let installer =
            std::path::PathBuf::from(r"C:\Users\Thepr\AppData\Local\Temp\kotoba-updates")
                .join(asset_name);
        let relaunch = Path::new(r"C:\Program Files\Kotoba\kotoba.exe");
        build_windows_installer_script(
            installer.as_path(),
            asset_name,
            kind,
            if with_relaunch { Some(relaunch) } else { None },
            4242,
            Path::new(r"C:\Users\Thepr\AppData\Local\Temp\kotoba-updates\install-result.json"),
            Some("0.1.7"),
        )
    }

    #[test]
    fn installer_script_captures_exit_status_and_persists_result() {
        for kind in [InstallerKind::Msi, InstallerKind::Nsis] {
            let script = sample_installer_script(kind, true);
            assert!(script.contains("Wait-Process -Id 4242 -Timeout 15"));
            assert!(
                script.contains("$code = [int]$proc.ExitCode"),
                "{kind:?} script must capture the real installer exit code"
            );
            assert!(script.contains("'succeeded'"));
            assert!(script.contains("'reboot_required'"));
            assert!(script.contains("'cancelled'"));
            assert!(script.contains("else { 'failed' }"));
            assert!(script.contains("ConvertTo-Json -Compress"));
            assert!(script.contains("install-result.json"));
            assert!(script.contains("'yyyy-MM-ddTHH:mm:ssZ'") || script.contains("yyyy-MM-dd"));
        }
        let msi = sample_installer_script(InstallerKind::Msi, true);
        assert!(msi.contains("msiexec.exe"));
        assert!(msi.contains("/passive"));
        assert!(msi.contains("/norestart"));
        assert!(msi.contains("$code -eq 1602 -or $code -eq 1223"));
        let nsis = sample_installer_script(InstallerKind::Nsis, true);
        assert!(nsis.contains("-ArgumentList '/S' -Wait -PassThru"));
        assert!(nsis.contains("elseif ($false)"));
    }

    #[test]
    fn installer_script_relaunches_only_on_success() {
        let script = sample_installer_script(InstallerKind::Nsis, true);
        let guard = "if ($outcome -eq 'succeeded' -and (Test-Path -LiteralPath 'C:\\Program Files\\Kotoba\\kotoba.exe'))";
        assert!(
            script.contains(guard),
            "relaunch must be guarded by a clean exit"
        );
        assert!(!script.contains("; if (Test-Path"));
        let guard_pos = script.find(guard).unwrap();
        let relaunch_pos = script
            .find("Start-Process -FilePath 'C:\\Program Files\\Kotoba\\kotoba.exe'")
            .unwrap();
        assert!(relaunch_pos > guard_pos);
        // Reboot-required and failed outcomes show a native notice instead of
        // silently relaunching the old binary.
        assert!(script.contains("if ($outcome -ne 'succeeded')"));
        assert!(script.contains("System.Windows.Forms.MessageBox"));
        // No relaunch path means no Start-Process of the app at all.
        let no_relaunch = sample_installer_script(InstallerKind::Nsis, false);
        assert!(!no_relaunch
            .contains("Start-Process -FilePath 'C:\\Program Files\\Kotoba\\kotoba.exe'"));
    }

    #[test]
    fn installer_script_escapes_single_quotes_and_spaces() {
        let script = build_windows_installer_script(
            Path::new(r"C:\Temp\Bob's files\Kotoba_0.1.7_x64-setup.exe"),
            "Kotoba_0.1.7_x64-setup.exe",
            InstallerKind::Nsis,
            Some(Path::new(r"C:\Temp\Bob's files\kotoba.exe")),
            7,
            Path::new(r"C:\Temp\Bob's files\install-result.json"),
            None,
        );
        assert!(script.contains(r"C:\Temp\Bob''s files\Kotoba_0.1.7_x64-setup.exe"));
        assert!(script.contains(r"C:\Temp\Bob''s files\install-result.json"));
        assert!(script.contains(r"C:\Temp\Bob''s files\kotoba.exe"));
        assert!(!script.contains(r"Bob's files"));
    }

    fn unique_temp_result_path(tag: &str) -> std::path::PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        std::env::temp_dir().join(format!(
            "kotoba-updater-test-{}-{tag}-{nonce}.json",
            std::process::id()
        ))
    }

    #[test]
    fn persisted_install_result_roundtrips_and_is_consumed_once() {
        let path = unique_temp_result_path("roundtrip");
        let result = InstallResult {
            outcome: InstallOutcome::Failed,
            installer: InstallerKind::Msi,
            asset_name: "Kotoba_0.1.7_x64_en-US.msi".to_string(),
            version: Some("0.1.7".to_string()),
            exit_code: Some(1603),
            message: "Kotoba update failed (installer exit code 1603).".to_string(),
            finished_at: "2026-12-08T12:00:00Z".to_string(),
        };
        std::fs::write(&path, serde_json::to_vec(&result).unwrap()).unwrap();
        assert_eq!(read_install_result_from(&path), Some(result.clone()));
        assert_eq!(take_install_result_from(&path), Some(result));
        assert!(!path.exists(), "consumed result must be removed");
        assert_eq!(read_install_result_from(&path), None);
    }

    #[test]
    fn persisted_install_result_tolerates_bom_and_ignores_corruption() {
        let path = unique_temp_result_path("bom");
        std::fs::write(&path, b"{not json").unwrap();
        assert_eq!(read_install_result_from(&path), None);
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(
            br#"{"outcome":"succeeded","installer":"nsis","asset_name":"Kotoba_0.1.7_x64-setup.exe","version":"0.1.7","exit_code":0,"message":"ok","finished_at":"2026-12-08T12:00:00Z"}"#,
        );
        std::fs::write(&path, bytes).unwrap();
        let parsed = read_install_result_from(&path).expect("BOM-prefixed result must parse");
        assert_eq!(parsed.outcome, InstallOutcome::Succeeded);
        assert_eq!(parsed.installer, InstallerKind::Nsis);
        assert_eq!(parsed.exit_code, Some(0));
        assert_eq!(parsed.version.as_deref(), Some("0.1.7"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn install_result_json_contract_matches_frontend_dto() {
        let result = InstallResult {
            outcome: InstallOutcome::RebootRequired,
            installer: InstallerKind::Msi,
            asset_name: "Kotoba_0.1.7_x64_en-US.msi".to_string(),
            version: Some("0.1.7".to_string()),
            exit_code: Some(3010),
            message: "restart needed".to_string(),
            finished_at: "2026-12-08T12:00:00Z".to_string(),
        };
        let value = serde_json::to_value(&result).unwrap();
        assert_eq!(value["outcome"], "reboot_required");
        assert_eq!(value["installer"], "msi");
        assert_eq!(value["exit_code"], 3010);
        assert_eq!(value["asset_name"], "Kotoba_0.1.7_x64_en-US.msi");
        let none = UpdateInfo {
            current_version: "0.1.7".into(),
            latest_version: "0.1.7".into(),
            update_available: false,
            release_notes: String::new(),
            release_url: String::new(),
            download_url: None,
            asset_name: None,
            published_at: None,
            update_verified: false,
            asset_sha256: None,
            last_install: None,
        };
        let serialized = serde_json::to_value(&none).unwrap();
        assert!(
            serialized.get("last_install").is_none(),
            "absent results must not serialize a null field"
        );
        let reported = UpdateInfo {
            current_version: "0.1.7".into(),
            latest_version: "0.1.7".into(),
            update_available: false,
            release_notes: String::new(),
            release_url: String::new(),
            download_url: None,
            asset_name: None,
            published_at: None,
            update_verified: false,
            asset_sha256: None,
            last_install: Some(result),
        };
        let serialized = serde_json::to_value(&reported).unwrap();
        assert_eq!(serialized["last_install"]["outcome"], "reboot_required");
        assert_eq!(serialized["last_install"]["installer"], "msi");
        // Older payloads (and the browser-preview fallback) omit the field.
        let legacy = serde_json::json!({
            "current_version": "0.1.7",
            "latest_version": "0.1.7",
            "update_available": false,
            "release_notes": "",
            "release_url": "",
            "download_url": null,
            "asset_name": null,
            "published_at": null
        });
        let parsed: UpdateInfo = serde_json::from_value(legacy).unwrap();
        assert!(parsed.last_install.is_none());
        assert!(!parsed.update_verified);
        assert!(parsed.asset_sha256.is_none());
    }

    // --- Signed-manifest verification (benign bytes only) ---
    // Fixed test-only vector generated by the Node signer
    // (`scripts/sign-update-assets.mjs`) from the seed [7u8; 32] over the
    // benign bytes "Kotoba benign test installer bytes\n". It pins the
    // Node <-> Rust Ed25519/canonical-message contract.
    const TEST_PUBLIC_KEY_HEX: &str =
        "ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c";
    const TEST_BENIGN_SHA256: &str =
        "77e1db7fc4ca76fc47b3e14db78fdde3b10408c91031b4eafe6d58bdc7162ea2";
    const TEST_SIGNATURE_HEX: &str = "6f63251224311f44b1bb52eece608830520344ac7929f867c7536a1319a99801a4736b7f399725437af088a67dae29746838c7dff05eec6cad58548fa3ff8100";
    const TEST_ASSET: &str = "Kotoba_1.2.3_x64-setup.exe";

    fn test_manifest() -> SignedAssetManifest {
        SignedAssetManifest {
            schema: UPDATE_MANIFEST_SCHEMA.into(),
            algorithm: UPDATE_MANIFEST_ALGORITHM.into(),
            version: "1.2.3".into(),
            asset_name: TEST_ASSET.into(),
            sha256: TEST_BENIGN_SHA256.into(),
            signature: TEST_SIGNATURE_HEX.into(),
        }
    }

    fn test_public_key() -> VerifyingKey {
        let bytes = update_public_key_bytes_from_hex(TEST_PUBLIC_KEY_HEX).unwrap();
        VerifyingKey::from_bytes(&bytes).unwrap()
    }

    #[test]
    fn canonical_signed_message_is_exact() {
        assert_eq!(
            canonical_signed_message("1.2.3", TEST_ASSET, TEST_BENIGN_SHA256),
            "KotobaUpdate/v1\n1.2.3\nKotoba_1.2.3_x64-setup.exe\n77e1db7fc4ca76fc47b3e14db78fdde3b10408c91031b4eafe6d58bdc7162ea2\n"
        );
        assert_eq!(manifest_asset_name(TEST_ASSET), "Kotoba_1.2.3_x64-setup.exe.sig.json");
        assert_eq!(normalize_release_version("v1.2.3").as_deref(), Some("1.2.3"));
        assert_eq!(normalize_release_version("1.2.3").as_deref(), Some("1.2.3"));
        assert_eq!(normalize_release_version("v1.2.3-beta.1"), None);
        assert_eq!(normalize_release_version("v1.2.3+build"), None);
    }

    #[test]
    fn sha256_of_benign_bytes_matches_signer_vector() {
        let mut hasher = Sha256::new();
        hasher.update(b"Kotoba benign test installer bytes\n");
        assert_eq!(hex::encode(hasher.finalize()), TEST_BENIGN_SHA256);
    }

    #[test]
    fn node_generated_signed_manifest_vector_verifies() {
        let manifest = test_manifest();
        verify_signed_asset_manifest(&manifest, "1.2.3", TEST_ASSET, &test_public_key())
            .expect("Node-signed benign manifest must verify in Rust");
        // The Rust signer half (test seed only) reproduces the identical
        // public key and signature, pinning cross-implementation agreement.
        use ed25519_dalek::{Signer, SigningKey};
        let signing = SigningKey::from_bytes(&[7u8; 32]);
        assert_eq!(
            hex::encode(signing.verifying_key().to_bytes()),
            TEST_PUBLIC_KEY_HEX
        );
        let message = canonical_signed_message("1.2.3", TEST_ASSET, TEST_BENIGN_SHA256);
        assert_eq!(hex::encode(signing.sign(message.as_bytes()).to_bytes()), TEST_SIGNATURE_HEX);
    }

    #[test]
    fn signed_manifest_rejects_tampering_and_malformed_fields() {
        let key = test_public_key();
        let base = test_manifest();
        let rejected = |mutate: &dyn Fn(&mut SignedAssetManifest), expected_version: &str, expected_asset: &str, key: &VerifyingKey| {
            let mut manifest = base.clone();
            mutate(&mut manifest);
            verify_signed_asset_manifest(&manifest, expected_version, expected_asset, key).is_err()
        };
        // Tampered digest (still well-formed lowercase hex).
        assert!(rejected(&|m| m.sha256 = "0".repeat(64), "1.2.3", TEST_ASSET, &key));
        // Asset / version substitution, and expected-value mismatch.
        assert!(rejected(&|m| m.asset_name = "Kotoba_1.2.3_x64_en-US.msi".into(), "1.2.3", TEST_ASSET, &key));
        assert!(rejected(&|m| m.version = "1.2.4".into(), "1.2.3", TEST_ASSET, &key));
        assert!(rejected(&|_| {}, "9.9.9", TEST_ASSET, &key));
        assert!(rejected(&|_| {}, "1.2.3", "other-setup.exe", &key));
        // Schema / algorithm confusion.
        assert!(rejected(&|m| m.schema = "kotoba-update/0".into(), "1.2.3", TEST_ASSET, &key));
        assert!(rejected(&|m| m.algorithm = "none".into(), "1.2.3", TEST_ASSET, &key));
        // Malformed encodings: uppercase, short, and all-zero signature.
        assert!(rejected(&|m| m.sha256 = m.sha256.to_uppercase(), "1.2.3", TEST_ASSET, &key));
        assert!(rejected(&|m| m.signature = m.signature.to_uppercase(), "1.2.3", TEST_ASSET, &key));
        assert!(rejected(&|m| m.signature = "00".repeat(64), "1.2.3", TEST_ASSET, &key));
        assert!(rejected(&|m| m.signature.truncate(64), "1.2.3", TEST_ASSET, &key));
        assert!(rejected(&|m| m.sha256 = "zz".repeat(32), "1.2.3", TEST_ASSET, &key));
        // Wrong publisher key.
        let wrong = VerifyingKey::from_bytes(&[9u8; 32]).unwrap();
        assert!(rejected(&|_| {}, "1.2.3", TEST_ASSET, &wrong));
    }

    #[test]
    fn update_public_key_hex_parsing_fails_closed() {
        assert!(update_public_key_bytes_from_hex(TEST_PUBLIC_KEY_HEX).is_some());
        assert!(update_public_key_bytes_from_hex(&TEST_PUBLIC_KEY_HEX.to_uppercase()).is_some());
        assert_eq!(update_public_key_bytes_from_hex(""), None);
        assert_eq!(update_public_key_bytes_from_hex(&"0".repeat(64)), None);
        assert_eq!(update_public_key_bytes_from_hex(&TEST_PUBLIC_KEY_HEX[..63]), None);
        assert_eq!(update_public_key_bytes_from_hex(&format!("{TEST_PUBLIC_KEY_HEX}0")), None);
        assert_eq!(update_public_key_bytes_from_hex(&"zz".repeat(32)), None);
        assert!(parse_lower_sha256_hex(&TEST_BENIGN_SHA256.to_uppercase()).is_none());
        assert!(parse_lower_sha256_hex(TEST_BENIGN_SHA256).is_some());
    }
}
