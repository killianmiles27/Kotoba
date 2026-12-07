//! Transport-level egress guard for deployment profiles.
//!
//! Every outbound endpoint must pass [`AirGapGuard::check_egress_allowed`]
//! before a provider, web tool or updater opens a socket. In `defense_airgap`
//! only syntactically local URLs are allowed; no DNS name is resolved, so a
//! hostname that merely resolves to loopback is still treated as egress.
//! Enterprise and healthcare profiles use an explicit domain allowlist.

use std::net::IpAddr;
use std::sync::{Arc, OnceLock, RwLock};

use serde::{Deserialize, Serialize};
use url::Url;

/// Deployment profiles supported by the egress guard.
///
/// Mirrors the wire names used by `policy/` (`standard`, `enterprise`,
/// `healthcare_hipaa`, `defense_airgap`) without importing that module, so
/// storage/provider code stays independently testable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentProfile {
    Standard,
    Enterprise,
    HealthcareHipaa,
    DefenseAirgap,
}

impl DeploymentProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Enterprise => "enterprise",
            Self::HealthcareHipaa => "healthcare_hipaa",
            Self::DefenseAirgap => "defense_airgap",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "standard" => Some(Self::Standard),
            "enterprise" => Some(Self::Enterprise),
            "healthcare_hipaa" | "healthcare-hipaa" => Some(Self::HealthcareHipaa),
            "defense_airgap" | "defense-airgap" | "air_gapped" | "airgap" => {
                Some(Self::DefenseAirgap)
            }
            _ => None,
        }
    }

    /// True when non-loopback egress is forbidden regardless of allowlist.
    pub fn is_airgapped(self) -> bool {
        self == Self::DefenseAirgap
    }

    /// Profile requested by the process environment, if any.
    ///
    /// `KOTOBA_DEPLOYMENT_PROFILE` wins over the legacy truthy air-gap flags
    /// (`KOTOBA_AIRGAP`, `KOTOBA_AIR_GAP`, `KOTOBA_OFFLINE_ONLY`), which force
    /// [`DeploymentProfile::DefenseAirgap`]. Unset/garbage values return
    /// `None` so the caller can fall back to the persisted setting.
    pub fn from_env() -> Option<Self> {
        if let Ok(raw) = std::env::var("KOTOBA_DEPLOYMENT_PROFILE") {
            if let Some(profile) = Self::parse(&raw) {
                return Some(profile);
            }
        }
        const AIRGAP_FLAG_ENV: &[&str] = &["KOTOBA_AIRGAP", "KOTOBA_AIR_GAP", "KOTOBA_OFFLINE_ONLY"];
        let forced = AIRGAP_FLAG_ENV.iter().any(|key| {
            matches!(
                std::env::var(key)
                    .map(|value| value.trim().to_ascii_lowercase())
                    .as_deref(),
                Ok("1" | "true" | "yes" | "on" | "defense_airgap")
            )
        });
        forced.then_some(Self::DefenseAirgap)
    }

    /// Resolve the boot profile: an explicit environment override wins over
    /// the value persisted in SQLite, which wins over [`Self::default`].
    /// This keeps a deployment's air-gap override authoritative even if the
    /// UI (or a restored backup) left a weaker profile in the settings table.
    pub fn resolve_boot_profile(persisted: Option<Self>) -> Self {
        Self::from_env()
            .or(persisted)
            .unwrap_or_default()
    }
}

impl Default for DeploymentProfile {
    fn default() -> Self {
        Self::Standard
    }
}

impl std::fmt::Display for DeploymentProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for DeploymentProfile {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value).ok_or_else(|| format!("unknown deployment profile: {value}"))
    }
}

/// Short alias for callers that think of this as an air-gap profile rather
/// than a full deployment profile.
pub type AirGapProfile = DeploymentProfile;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AirGapError {
    #[error("invalid outbound URL '{0}'")]
    InvalidUrl(String),
    #[error("outbound URL has no host: '{0}'")]
    MissingHost(String),
    #[error("unsupported outbound URL scheme '{0}'; only http and https are allowed")]
    UnsupportedScheme(String),
    #[error("domain '{0}' is not in the {1} egress allowlist")]
    DomainNotAllowed(String, DeploymentProfile),
    #[error("egress blocked by {profile} profile: {reason}")]
    EgressBlocked {
        profile: DeploymentProfile,
        reason: String,
    },
    #[error("failed to build guarded HTTP client: {0}")]
    HttpClient(String),
}

#[derive(Debug, Clone)]
struct AirGapState {
    profile: DeploymentProfile,
    /// Insertion-ordered so `allowlist()` reports configured rules in the
    /// order supplied by policy; duplicates are still collapsed.
    allowlist: Vec<String>,
}

impl Default for AirGapState {
    fn default() -> Self {
        Self {
            profile: DeploymentProfile::Standard,
            allowlist: Vec::new(),
        }
    }
}

fn global_state() -> &'static Arc<RwLock<AirGapState>> {
    static STATE: OnceLock<Arc<RwLock<AirGapState>>> = OnceLock::new();
    STATE.get_or_init(|| Arc::new(RwLock::new(AirGapState::default())))
}

/// Callback invoked after every profile change (outside the guard lock).
type ProfileObserver = Arc<dyn Fn(DeploymentProfile) + Send + Sync>;

fn profile_observer_slot() -> &'static RwLock<Option<ProfileObserver>> {
    static OBSERVER: OnceLock<RwLock<Option<ProfileObserver>>> = OnceLock::new();
    OBSERVER.get_or_init(|| RwLock::new(None))
}

/// Run the registered observer, if any. Always called with the egress lock
/// released: the observer is expected to touch storage (SQLite), and taking a
/// database lock while holding the egress write lock is a lock-order hazard.
fn notify_profile_observer(profile: DeploymentProfile) {
    let observer = profile_observer_slot()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if let Some(observer) = observer {
        observer(profile);
    }
}

fn read_state() -> AirGapState {
    global_state()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Process-wide egress policy. All methods are static because the guard must
/// be reachable from provider factories, web tools and updater code without
/// threading configuration through every call site.
#[derive(Debug, Clone, Copy, Default)]
pub struct AirGapGuard;

impl AirGapGuard {
    pub fn profile() -> DeploymentProfile {
        read_state().profile
    }

    pub fn set_profile(profile: DeploymentProfile) {
        {
            let mut state = global_state()
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.profile == profile {
                return;
            }
            state.profile = profile;
        }
        notify_profile_observer(profile);
    }

    /// Register (or replace) the process-wide profile-change observer.
    ///
    /// Kotoba installs one on boot that persists the deployment profile in the
    /// `settings` table, so `settings.deployment_profile` is the single source
    /// of truth and `set_deployment_profile` cannot drift from the transport
    /// guard. Without an observer the guard is purely in-memory (tests).
    pub fn set_profile_observer(observer: ProfileObserver) {
        let mut slot = profile_observer_slot()
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = Some(observer);
    }

    /// Drop the observer (tests / shutdown).
    pub fn clear_profile_observer() {
        let mut slot = profile_observer_slot()
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = None;
    }

    /// Replace the domain allowlist. Entries may be bare hosts (`api.acme.com`),
    /// leading-dot subdomain rules (`.acme.com`) or full URLs.
    pub fn set_allowlist<I, S>(domains: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let allowlist = domains
            .into_iter()
            .filter_map(|domain| normalize_allowlist_entry(domain.as_ref()))
            .fold(Vec::new(), |mut rules, rule| {
                insert_allowlist_rule(&mut rules, rule);
                rules
            });
        let mut state = global_state()
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.allowlist = allowlist;
    }

    pub fn add_allowed_domain(domain: impl AsRef<str>) {
        if let Some(normalized) = normalize_allowlist_entry(domain.as_ref()) {
            let mut state = global_state()
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            insert_allowlist_rule(&mut state.allowlist, normalized);
        }
    }

    pub fn clear_allowlist() {
        let mut state = global_state()
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.allowlist.clear();
    }

    /// Atomically set both profile and allowlist (one lock acquisition).
    pub fn configure<I, S>(profile: DeploymentProfile, domains: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let allowlist = domains
            .into_iter()
            .filter_map(|domain| normalize_allowlist_entry(domain.as_ref()))
            .fold(Vec::new(), |mut rules, rule| {
                insert_allowlist_rule(&mut rules, rule);
                rules
            });
        {
            let mut state = global_state()
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.profile = profile;
            state.allowlist = allowlist;
        }
        notify_profile_observer(profile);
    }

    /// Restore the process default (`standard`, empty allowlist). Primarily
    /// used by tests and by profile changes from an admin policy file.
    pub fn reset() {
        let mut state = global_state()
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *state = AirGapState::default();
    }

    pub fn allowlist() -> Vec<String> {
        read_state().allowlist
    }

    /// True only for syntactic loopback hosts: `localhost`, `*.localhost`,
    /// `127.0.0.0/8`, `::1` and IPv4-mapped loopback addresses. No DNS lookup
    /// is performed, so a hostile DNS record cannot defeat this check.
    pub fn is_loopback_url(url: impl AsRef<str>) -> bool {
        let Ok(parsed) = Url::parse(url.as_ref()) else {
            return false;
        };
        parsed
            .host_str()
            .map(is_loopback_host)
            .unwrap_or(false)
    }

    /// Check one outbound HTTP(S) URL against the active profile.
    pub fn check_egress_allowed(url: impl AsRef<str>) -> Result<(), AirGapError> {
        let raw = url.as_ref();
        let parsed = Url::parse(raw).map_err(|_| AirGapError::InvalidUrl(raw.to_string()))?;
        match parsed.scheme() {
            "http" | "https" => {}
            other => return Err(AirGapError::UnsupportedScheme(other.to_string())),
        }
        let host = parsed
            .host_str()
            .ok_or_else(|| AirGapError::MissingHost(raw.to_string()))?;
        let host = normalize_host(host);
        let state = read_state();

        match state.profile {
            DeploymentProfile::Standard => Ok(()),
            DeploymentProfile::DefenseAirgap => {
                if is_loopback_host(&host) {
                    Ok(())
                } else {
                    Err(AirGapError::EgressBlocked {
                        profile: state.profile,
                        reason: format!(
                            "defense_airgap permits loopback only; blocking host '{host}'"
                        ),
                    })
                }
            }
            DeploymentProfile::Enterprise | DeploymentProfile::HealthcareHipaa => {
                if host_allowed(&host, &state.allowlist) {
                    Ok(())
                } else {
                    Err(AirGapError::DomainNotAllowed(host, state.profile))
                }
            }
        }
    }

    /// Gate a raw DNS hostname before any resolver call is made.
    pub fn check_dns_allowed(host: impl AsRef<str>) -> Result<(), AirGapError> {
        let host = normalize_host(host.as_ref());
        let state = read_state();
        match state.profile {
            DeploymentProfile::Standard => Ok(()),
            DeploymentProfile::DefenseAirgap => {
                if is_loopback_host(&host) {
                    Ok(())
                } else {
                    Err(AirGapError::EgressBlocked {
                        profile: state.profile,
                        reason: format!("defense_airgap blocks DNS lookup for '{host}'"),
                    })
                }
            }
            DeploymentProfile::Enterprise | DeploymentProfile::HealthcareHipaa => {
                if host_allowed(&host, &state.allowlist) {
                    Ok(())
                } else {
                    Err(AirGapError::DomainNotAllowed(host, state.profile))
                }
            }
        }
    }
}

/// Free-form alias matching the `is_loopback_only` name used in the spec.
pub fn is_loopback_only(url: impl AsRef<str>) -> bool {
    AirGapGuard::is_loopback_url(url)
}

pub fn is_loopback_url(url: impl AsRef<str>) -> bool {
    AirGapGuard::is_loopback_url(url)
}

pub fn check_egress_allowed(url: impl AsRef<str>) -> Result<(), AirGapError> {
    AirGapGuard::check_egress_allowed(url)
}

/// Build an HTTP client only after the endpoint passes the guard.
///
/// Note: the returned `reqwest::Client` is a plain client; use
/// [`GuardedHttpClient`] when the same client will be reused for multiple
/// endpoints so every request is validated, not just construction.
pub fn guarded_http_client(url: impl AsRef<str>) -> Result<reqwest::Client, AirGapError> {
    AirGapGuard::check_egress_allowed(url)?;
    build_client()
}

fn build_client() -> Result<reqwest::Client, AirGapError> {
    reqwest::Client::builder()
        .build()
        .map_err(|e| AirGapError::HttpClient(e.to_string()))
}

/// A `reqwest::Client` wrapper that re-checks the active profile for every
/// URL, so an allowlist change cannot be bypassed by reusing a client.
#[derive(Debug, Clone)]
pub struct GuardedHttpClient {
    client: reqwest::Client,
}

impl GuardedHttpClient {
    pub fn new() -> Result<Self, AirGapError> {
        Ok(Self {
            client: build_client()?,
        })
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    pub fn into_inner(self) -> reqwest::Client {
        self.client
    }

    pub fn check(&self, url: impl AsRef<str>) -> Result<(), AirGapError> {
        AirGapGuard::check_egress_allowed(url)
    }

    pub fn request(
        &self,
        method: reqwest::Method,
        url: impl AsRef<str>,
    ) -> Result<reqwest::RequestBuilder, AirGapError> {
        self.check(url.as_ref())?;
        Ok(self.client.request(method, url.as_ref()))
    }

    pub fn get(&self, url: impl AsRef<str>) -> Result<reqwest::RequestBuilder, AirGapError> {
        self.request(reqwest::Method::GET, url)
    }

    pub fn post(&self, url: impl AsRef<str>) -> Result<reqwest::RequestBuilder, AirGapError> {
        self.request(reqwest::Method::POST, url)
    }
}

fn normalize_host(raw: &str) -> String {
    let mut host = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.starts_with('[') && host.ends_with(']') && host.len() > 2 {
        host = host[1..host.len() - 1].to_string();
    }
    host
}

fn normalize_allowlist_entry(raw: &str) -> Option<String> {
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    let host = if value.contains("://") {
        Url::parse(value).ok()?.host_str()?.to_string()
    } else {
        value.split('/').next().unwrap_or(value).to_string()
    };
    let host = host.rsplit('@').next().unwrap_or(&host);
    let normalized = normalize_host(host);
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

fn is_loopback_host(host: &str) -> bool {
    let host = normalize_host(host);
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(addr)) => addr.octets()[0] == 127,
        Ok(IpAddr::V6(addr)) => {
            addr.is_loopback()
                || addr
                    .to_ipv4()
                    .map(|v4| v4.octets()[0] == 127)
                    .unwrap_or(false)
        }
        Err(_) => false,
    }
}

fn insert_allowlist_rule(allowlist: &mut Vec<String>, rule: String) {
    if !allowlist.contains(&rule) {
        allowlist.push(rule);
    }
}

fn host_allowed(host: &str, allowlist: &[String]) -> bool {
    allowlist.iter().any(|allowed| {
        if allowed == host {
            return true;
        }
        if allowed.parse::<IpAddr>().is_ok() {
            return false;
        }
        if let Some(suffix) = allowed.strip_prefix('.') {
            host.ends_with(suffix) && host.len() > suffix.len()
        } else {
            host.ends_with(&format!(".{allowed}"))
        }
    })
}

#[cfg(test)]
static TEST_STATE_LOCK: RwLock<()> = RwLock::new(());

/// Serialises tests that mutate the process-wide profile. Provider tests that
/// call the guard use the same lock so a parallel test can never observe a
/// temporarily air-gapped profile.
#[cfg(test)]
pub(crate) fn test_state_guard() -> std::sync::RwLockWriteGuard<'static, ()> {
    TEST_STATE_LOCK
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn restore() {
        AirGapGuard::reset();
    }

    #[test]
    fn loopback_detection_is_syntactic_and_does_not_resolve_dns() {
        let _guard = test_state_guard();
        restore();
        for url in [
            "http://127.0.0.1:11434/v1",
            "http://127.255.255.255",
            "http://localhost:8000/v1",
            "http://service.localhost",
            "http://[::1]:8080",
            "http://[::ffff:127.0.0.1]:8080",
        ] {
            assert!(AirGapGuard::is_loopback_url(url), "expected loopback: {url}");
            assert!(is_loopback_only(url));
        }
        for url in [
            "https://api.openai.com/v1",
            "http://0.0.0.0:8000",
            "http://192.168.1.10",
            "not a url",
        ] {
            assert!(!AirGapGuard::is_loopback_url(url), "expected non-loopback: {url}");
        }
        restore();
    }

    #[test]
    fn defense_airgap_blocks_all_non_loopback_egress() {
        let _guard = test_state_guard();
        restore();
        AirGapGuard::set_profile(DeploymentProfile::DefenseAirgap);
        assert_eq!(AirGapGuard::profile(), DeploymentProfile::DefenseAirgap);

        assert!(AirGapGuard::check_egress_allowed("http://127.0.0.1:11434/v1").is_ok());
        assert!(AirGapGuard::check_egress_allowed("http://localhost:8000/v1").is_ok());
        for url in [
            "https://api.openai.com/v1",
            "http://192.168.1.10:8000",
            "https://localhost.evil.example.com",
            "dns://api.openai.com",
        ] {
            let error = AirGapGuard::check_egress_allowed(url).unwrap_err();
            assert!(
                matches!(error, AirGapError::EgressBlocked { .. } | AirGapError::UnsupportedScheme(_)),
                "unexpected error for {url}: {error}"
            );
        }
        assert!(AirGapGuard::check_dns_allowed("api.openai.com").is_err());
        assert!(AirGapGuard::check_dns_allowed("127.0.0.1").is_ok());
        assert!(guarded_http_client("https://api.anthropic.com").is_err());
        assert!(guarded_http_client("http://127.0.0.1:11434").is_ok());
        restore();
    }

    #[test]
    fn enterprise_and_healthcare_enforce_domain_allowlist() {
        let _guard = test_state_guard();
        for profile in [DeploymentProfile::Enterprise, DeploymentProfile::HealthcareHipaa] {
            AirGapGuard::configure(
                profile,
                ["https://gateway.example.com/v1", ".internal.example.com"],
            );
            assert_eq!(AirGapGuard::profile(), profile);
            assert_eq!(
                AirGapGuard::allowlist(),
                vec!["gateway.example.com".to_string(), ".internal.example.com".to_string()]
            );
            assert!(AirGapGuard::check_egress_allowed("https://gateway.example.com/v1").is_ok());
            assert!(AirGapGuard::check_egress_allowed("https://API.gateway.example.com/x").is_ok());
            assert!(AirGapGuard::check_egress_allowed("https://model.internal.example.com").is_ok());
            // Neither loopback nor a look-alike host bypasses the allowlist.
            assert!(AirGapGuard::check_egress_allowed("http://127.0.0.1:11434").is_err());
            assert!(AirGapGuard::check_egress_allowed("https://evil-gateway.example.com").is_err());
            assert!(AirGapGuard::check_egress_allowed("https://openai.com").is_err());
        }
        AirGapGuard::clear_allowlist();
        AirGapGuard::set_profile(DeploymentProfile::Enterprise);
        assert!(AirGapGuard::check_egress_allowed("https://gateway.example.com").is_err());
        restore();
    }

    #[test]
    fn guarded_http_client_rechecks_each_url() {
        let _guard = test_state_guard();
        restore();
        AirGapGuard::configure(DeploymentProfile::Enterprise, ["api.example.com"]);
        let client = GuardedHttpClient::new().unwrap();
        assert!(client.get("https://api.example.com/v1").is_ok());
        assert!(client.post("https://evil.example.org").is_err());
        assert!(client.request(reqwest::Method::GET, "ftp://api.example.com").is_err());

        AirGapGuard::set_profile(DeploymentProfile::DefenseAirgap);
        assert!(client.get("https://api.example.com/v1").is_err());
        assert!(client.get("http://localhost:18084/v1").is_ok());
        restore();
    }

    #[test]
    fn profile_wire_names_and_invalid_urls() {
        let _guard = test_state_guard();
        restore();
        assert_eq!(DeploymentProfile::HealthcareHipaa.as_str(), "healthcare_hipaa");
        assert_eq!(DeploymentProfile::from_str("defense_airgap").unwrap(), DeploymentProfile::DefenseAirgap);
        assert!(DeploymentProfile::parse("bogus").is_none());
        assert!(matches!(
            AirGapGuard::check_egress_allowed("not-a-url"),
            Err(AirGapError::InvalidUrl(_))
        ));
        assert!(matches!(
            AirGapGuard::check_egress_allowed("https://no-host.example"),
            Ok(())
        ));
        restore();
    }

    #[test]
    fn profile_observer_sees_changes_outside_the_guard_lock() {
        let _guard = test_state_guard();
        restore();
        let seen: Arc<std::sync::Mutex<Vec<DeploymentProfile>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        AirGapGuard::set_profile_observer(Arc::new(move |profile| {
            // Reading the guard from inside the observer must not deadlock:
            // the notification happens with the write lock released.
            assert_eq!(AirGapGuard::profile(), profile);
            sink.lock().unwrap().push(profile);
        }));

        AirGapGuard::set_profile(DeploymentProfile::Enterprise);
        // Re-setting the same profile is a no-op (no redundant SQLite write).
        AirGapGuard::set_profile(DeploymentProfile::Enterprise);
        AirGapGuard::configure(DeploymentProfile::DefenseAirgap, ["auth.example.com"]);

        assert_eq!(
            *seen.lock().unwrap(),
            vec![DeploymentProfile::Enterprise, DeploymentProfile::DefenseAirgap]
        );
        AirGapGuard::clear_profile_observer();
        restore();
    }

    #[test]
    fn boot_profile_falls_back_from_persisted_to_standard() {
        // No environment override is set in the unit-test process, so the
        // persisted value (or the standard default) wins.
        if DeploymentProfile::from_env().is_none() {
            assert_eq!(
                DeploymentProfile::resolve_boot_profile(Some(DeploymentProfile::HealthcareHipaa)),
                DeploymentProfile::HealthcareHipaa
            );
            assert_eq!(
                DeploymentProfile::resolve_boot_profile(None),
                DeploymentProfile::Standard
            );
        }
        assert!(DeploymentProfile::parse("air_gapped").is_some_and(|p| p.is_airgapped()));
    }
}
