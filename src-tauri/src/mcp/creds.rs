//! Short-lived, scoped credential brokering for MCP child processes.
//!
//! MCP servers never inherit ambient API keys or cloud credentials. This
//! module issues opaque, expiring tokens only to servers named in a policy
//! declaration, and builds child environment maps from a scrubbed snapshot
//! plus an explicit, policy-allowlisted set of non-secret variables.

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use rand::distributions::{Alphanumeric, Distribution};
use rand::thread_rng;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use thiserror::Error;

/// Default lifetime of a brokered MCP token.
pub const DEFAULT_TOKEN_TTL_SECONDS: i64 = 60;
/// Hard ceiling: no brokered MCP token may live longer than five minutes.
pub const MAX_TOKEN_TTL_SECONDS: i64 = 300;
/// Environment key used to hand the scoped token to the child.
pub const MCP_TOKEN_ENV: &str = "KOTOBA_MCP_TOKEN";
/// Environment key identifying the server the token was issued for.
pub const MCP_SERVER_ID_ENV: &str = "KOTOBA_MCP_SERVER_ID";

/// Policy declaration for one MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ServerCredentialPolicy {
    pub server_id: String,
    /// Exact scopes a token for this server may carry.
    pub allowed_scopes: Vec<String>,
    /// Non-secret environment keys the server may receive from config.
    pub env_allowlist: Vec<String>,
}

impl ServerCredentialPolicy {
    pub fn new<S, I>(
        server_id: impl Into<String>,
        allowed_scopes: I,
        env_allowlist: I,
    ) -> Self
    where
        S: Into<String>,
        I: IntoIterator<Item = S>,
    {
        Self {
            server_id: server_id.into(),
            allowed_scopes: allowed_scopes.into_iter().map(Into::into).collect(),
            env_allowlist: env_allowlist.into_iter().map(Into::into).collect(),
        }
    }
}

/// Opaque, short-lived credential handed to one MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopedToken {
    pub server_id: String,
    pub token: String,
    /// Sorted, de-duplicated scopes; always a subset of the declaration.
    pub scopes: Vec<String>,
    pub issued_at_utc: String,
    pub expires_at_utc: String,
}

/// Fail-closed credential errors.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CredentialError {
    #[error("MCP server '{0}' is not declared in the credential policy")]
    ServerNotDeclared(String),
    #[error("scope '{scope}' is not declared for MCP server '{server_id}'")]
    ScopeNotDeclared { server_id: String, scope: String },
    #[error("token TTL of {seconds}s is invalid; must be 1..={max_seconds}s")]
    InvalidTtl { seconds: i64, max_seconds: i64 },
    #[error("unknown, expired, or mismatched MCP credential token")]
    InvalidToken,
    #[error("environment variable '{key}' is not allowlisted for MCP server '{server_id}'")]
    EnvNotAllowed { server_id: String, key: String },
}

#[derive(Debug, Clone)]
struct IssuedToken {
    public: ScopedToken,
    expires_at: DateTime<Utc>,
}

/// Issues scoped tokens and produces sanitized child environment maps.
#[derive(Debug, Clone)]
pub struct CredentialBroker {
    policies: HashMap<String, ServerCredentialPolicy>,
    tokens: HashMap<String, IssuedToken>,
    default_ttl_seconds: i64,
    max_ttl_seconds: i64,
}

impl CredentialBroker {
    /// Build a broker from policy declarations, with a 60s default TTL and
    /// a hard 300s ceiling.
    pub fn new<I>(policies: I) -> Self
    where
        I: IntoIterator<Item = ServerCredentialPolicy>,
    {
        Self {
            policies: policies
                .into_iter()
                .map(|policy| (policy.server_id.clone(), policy))
                .collect(),
            tokens: HashMap::new(),
            default_ttl_seconds: DEFAULT_TOKEN_TTL_SECONDS,
            max_ttl_seconds: MAX_TOKEN_TTL_SECONDS,
        }
    }

    /// Whether this server was explicitly declared in policy.
    pub fn is_declared(&self, server_id: &str) -> bool {
        self.policies.contains_key(server_id)
    }

    /// Declared scopes for a server, sorted for deterministic display.
    pub fn declared_scopes(&self, server_id: &str) -> Option<Vec<String>> {
        let mut scopes: Vec<String> = self
            .policies
            .get(server_id)?
            .allowed_scopes
            .iter()
            .cloned()
            .collect();
        scopes.sort();
        scopes.dedup();
        Some(scopes)
    }

    /// Issue a token with the broker's short default TTL.
    pub fn issue_default_token(
        &mut self,
        server_id: &str,
        scopes: &[String],
    ) -> Result<ScopedToken, CredentialError> {
        let ttl = self.default_ttl_seconds;
        self.issue_token(server_id, scopes, ttl)
    }

    /// Issue a token with an explicit TTL (capped by `max_ttl_seconds`).
    pub fn issue_token(
        &mut self,
        server_id: &str,
        scopes: &[String],
        ttl_seconds: i64,
    ) -> Result<ScopedToken, CredentialError> {
        self.issue_token_at(server_id, scopes, ttl_seconds, Utc::now())
    }

    /// Deterministic-time variant used for expiry tests and clock injection.
    pub fn issue_token_at(
        &mut self,
        server_id: &str,
        scopes: &[String],
        ttl_seconds: i64,
        now: DateTime<Utc>,
    ) -> Result<ScopedToken, CredentialError> {
        self.prune_expired_at(now);
        let policy = self
            .policies
            .get(server_id)
            .cloned()
            .ok_or_else(|| CredentialError::ServerNotDeclared(server_id.to_string()))?;

        if ttl_seconds <= 0 || ttl_seconds > self.max_ttl_seconds {
            return Err(CredentialError::InvalidTtl {
                seconds: ttl_seconds,
                max_seconds: self.max_ttl_seconds,
            });
        }

        let declared: BTreeSet<String> = policy.allowed_scopes.into_iter().collect();
        let mut requested = BTreeSet::new();
        for scope in scopes {
            if !declared.contains(scope) {
                return Err(CredentialError::ScopeNotDeclared {
                    server_id: server_id.to_string(),
                    scope: scope.clone(),
                });
            }
            requested.insert(scope.clone());
        }

        let expires_at = now + ChronoDuration::seconds(ttl_seconds);
        let public = ScopedToken {
            server_id: server_id.to_string(),
            token: random_token(),
            scopes: requested.into_iter().collect(),
            issued_at_utc: now.to_rfc3339(),
            expires_at_utc: expires_at.to_rfc3339(),
        };
        self.tokens.insert(
            public.token.clone(),
            IssuedToken {
                public: public.clone(),
                expires_at,
            },
        );
        Ok(public)
    }

    /// Validate a token against its server and current time.
    pub fn validate_token(
        &self,
        server_id: &str,
        token: &str,
    ) -> Result<&ScopedToken, CredentialError> {
        self.validate_token_at(server_id, token, Utc::now())
    }

    /// Deterministic-time variant of [`Self::validate_token`].
    pub fn validate_token_at<'a>(
        &'a self,
        server_id: &str,
        token: &str,
        now: DateTime<Utc>,
    ) -> Result<&'a ScopedToken, CredentialError> {
        let issued = self.tokens.get(token).ok_or(CredentialError::InvalidToken)?;
        if issued.public.server_id != server_id || now >= issued.expires_at {
            return Err(CredentialError::InvalidToken);
        }
        Ok(&issued.public)
    }

    /// Revoke a token immediately.
    pub fn revoke(&mut self, token: &str) {
        self.tokens.remove(token);
    }

    /// Drop already-expired tokens.
    pub fn prune_expired(&mut self) {
        self.prune_expired_at(Utc::now());
    }

    fn prune_expired_at(&mut self, now: DateTime<Utc>) {
        self.tokens.retain(|_, issued| issued.expires_at > now);
    }

    /// Remove every ambient key that can carry a secret. Matching is
    /// case-insensitive and covers `*_KEY*`, `*_TOKEN*`, `*_SECRET*`,
    /// `AWS_*`, `OPENAI_*`, and `ANTHROPIC_*`.
    pub fn is_sensitive_env_key(key: &str) -> bool {
        let upper = key.to_ascii_uppercase();
        upper.contains("KEY")
            || upper.contains("TOKEN")
            || upper.contains("SECRET")
            || upper.starts_with("AWS_")
            || upper.starts_with("OPENAI_")
            || upper.starts_with("ANTHROPIC_")
    }

    /// Scrub an arbitrary ambient environment snapshot.
    pub fn sanitize_env<I, K, V>(env: I) -> BTreeMap<String, String>
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        env.into_iter()
            .map(|(key, value)| (key.into(), value.into()))
            .filter(|(key, _)| !Self::is_sensitive_env_key(key))
            .collect()
    }

    /// Build the environment for an MCP child.
    ///
    /// Ambient values are scrubbed first. Then only non-secret keys from
    /// `declared_env` that appear in the server's policy allowlist are
    /// added. Finally the scoped token is injected after scrubbing, so the
    /// intentional `KOTOBA_MCP_TOKEN` survives while every ambient secret is
    /// gone.
    pub fn build_child_env<I, K, V>(
        &self,
        server_id: &str,
        ambient: I,
        declared_env: &[(String, String)],
        token: &ScopedToken,
    ) -> Result<BTreeMap<String, String>, CredentialError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        if !self.is_declared(server_id) {
            return Err(CredentialError::ServerNotDeclared(server_id.to_string()));
        }
        let issued = self.validate_token(server_id, &token.token)?;
        if issued != token {
            return Err(CredentialError::InvalidToken);
        }
        let policy = self
            .policies
            .get(server_id)
            .expect("declared server has a policy");

        let mut env = Self::sanitize_env(ambient);
        for (key, value) in declared_env {
            if Self::is_sensitive_env_key(key) {
                continue;
            }
            if !policy
                .env_allowlist
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(key))
            {
                return Err(CredentialError::EnvNotAllowed {
                    server_id: server_id.to_string(),
                    key: key.clone(),
                });
            }
            env.insert(key.clone(), value.clone());
        }

        env.insert(MCP_TOKEN_ENV.to_string(), token.token.clone());
        env.insert(MCP_SERVER_ID_ENV.to_string(), server_id.to_string());
        Ok(env)
    }
}

fn random_token() -> String {
    let mut rng = thread_rng();
    let suffix: String = std::iter::repeat_with(|| Alphanumeric.sample(&mut rng))
        .take(32)
        .map(char::from)
        .collect();
    format!("kotoba-mcp-{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> ServerCredentialPolicy {
        ServerCredentialPolicy {
            server_id: "filesystem".to_string(),
            allowed_scopes: vec!["files.read".to_string(), "files.write".to_string()],
            env_allowlist: vec!["API_BASE_URL".to_string(), "LOCALE".to_string()],
        }
    }

    fn broker() -> CredentialBroker {
        CredentialBroker::new([
            policy(),
            ServerCredentialPolicy {
                server_id: "browser".to_string(),
                allowed_scopes: vec!["browser.navigate".to_string()],
                env_allowlist: vec![],
            },
        ])
    }

    #[test]
    fn ambient_secret_patterns_are_stripped() {
        let ambient = vec![
            ("PATH", "/usr/bin"),
            ("HOME", "/home/kotoba"),
            ("API_KEY", "ambient-api-key"),
            ("GITHUB_TOKEN", "ambient-github-token"),
            ("DATABASE_SECRET", "ambient-database-secret"),
            ("AWS_ACCESS_KEY_ID", "ambient-aws-key"),
            ("AWS_REGION", "us-east-1"),
            ("OPENAI_API_KEY", "ambient-openai-key"),
            ("ANTHROPIC_API_KEY", "ambient-anthropic-key"),
            ("MONKEY", "contains-key-substring"),
            ("lowercase_token", "ambient-lowercase-token"),
            ("client_secret_value", "ambient-client-secret"),
        ];
        let scrubbed = CredentialBroker::sanitize_env(ambient);

        assert_eq!(scrubbed.get("PATH").map(String::as_str), Some("/usr/bin"));
        assert_eq!(scrubbed.get("HOME").map(String::as_str), Some("/home/kotoba"));
        for key in [
            "API_KEY",
            "GITHUB_TOKEN",
            "DATABASE_SECRET",
            "AWS_ACCESS_KEY_ID",
            "AWS_REGION",
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "MONKEY",
            "lowercase_token",
            "client_secret_value",
        ] {
            assert!(!scrubbed.contains_key(key), "ambient secret key leaked: {key}");
        }
        assert!(!scrubbed
            .values()
            .any(|value| value.contains("ambient-") || value.contains("contains-key")));
        assert_eq!(scrubbed.len(), 2);
    }

    #[test]
    fn tokens_are_issued_only_for_declared_servers_and_scopes() {
        let mut broker = broker();
        assert!(broker.is_declared("filesystem"));
        assert!(!broker.is_declared("undeclared-server"));

        let error = broker
            .issue_token("undeclared-server", &["files.read".to_string()], 30)
            .expect_err("undeclared server must fail closed");
        assert_eq!(
            error,
            CredentialError::ServerNotDeclared("undeclared-server".to_string())
        );

        let error = broker
            .issue_token("filesystem", &["network.egress".to_string()], 30)
            .expect_err("undeclared scope must fail closed");
        assert_eq!(
            error,
            CredentialError::ScopeNotDeclared {
                server_id: "filesystem".to_string(),
                scope: "network.egress".to_string(),
            }
        );

        let scopes = vec!["files.write".to_string(), "files.read".to_string()];
        let token = broker
            .issue_token("filesystem", &scopes, 45)
            .expect("declared token");
        assert_eq!(token.server_id, "filesystem");
        assert!(token.token.starts_with("kotoba-mcp-"));
        assert_eq!(token.scopes, vec!["files.read".to_string(), "files.write".to_string()]);

        let issued = token
            .issued_at_utc
            .parse::<DateTime<Utc>>()
            .expect("issued timestamp");
        let expires = token
            .expires_at_utc
            .parse::<DateTime<Utc>>()
            .expect("expiry timestamp");
        assert_eq!((expires - issued).num_seconds(), 45);

        let validated = broker
            .validate_token("filesystem", &token.token)
            .expect("live token validates");
        assert_eq!(validated, &token);
    }

    #[test]
    fn tokens_expire_and_ttl_is_capped() {
        let now = Utc::now();
        let mut broker = broker();
        let scopes = vec!["files.read".to_string()];

        assert_eq!(
            broker.issue_token_at("filesystem", &scopes, 0, now),
            Err(CredentialError::InvalidTtl {
                seconds: 0,
                max_seconds: MAX_TOKEN_TTL_SECONDS
            })
        );
        assert_eq!(
            broker.issue_token_at("filesystem", &scopes, -1, now),
            Err(CredentialError::InvalidTtl {
                seconds: -1,
                max_seconds: MAX_TOKEN_TTL_SECONDS
            })
        );
        assert_eq!(
            broker.issue_token_at("filesystem", &scopes, MAX_TOKEN_TTL_SECONDS + 1, now),
            Err(CredentialError::InvalidTtl {
                seconds: MAX_TOKEN_TTL_SECONDS + 1,
                max_seconds: MAX_TOKEN_TTL_SECONDS
            })
        );

        let token = broker
            .issue_token_at("filesystem", &scopes, 30, now)
            .expect("30s token");
        assert!(broker
            .validate_token_at("filesystem", &token.token, now + ChronoDuration::seconds(29))
            .is_ok());
        assert_eq!(
            broker
                .validate_token_at("filesystem", &token.token, now + ChronoDuration::seconds(30))
                .expect_err("expired token"),
            CredentialError::InvalidToken
        );
        broker.prune_expired_at(now + ChronoDuration::seconds(31));
        assert_eq!(
            broker.validate_token_at(
                "filesystem",
                &token.token,
                now + ChronoDuration::seconds(31)
            ),
            Err(CredentialError::InvalidToken)
        );
    }

    #[test]
    fn child_env_has_zero_ambient_secrets_and_only_scoped_token() {
        let mut broker = broker();
        let scopes = vec!["files.read".to_string()];
        let token = broker
            .issue_default_token("filesystem", &scopes)
            .expect("issue token");

        let ambient = vec![
            ("PATH", "/usr/bin"),
            ("HOME", "/home/kotoba"),
            ("API_KEY", "ambient-secret-api-key"),
            ("OPENAI_API_KEY", "ambient-secret-openai"),
            ("AWS_SECRET_ACCESS_KEY", "ambient-secret-aws"),
            ("ANTHROPIC_TOKEN", "ambient-secret-anthropic"),
            ("DB_PASSWORD_SECRET", "ambient-secret-db"),
        ];
        let declared = vec![
            ("API_BASE_URL".to_string(), "https://local.test".to_string()),
            ("STOLEN_KEY".to_string(), "must-not-appear".to_string()),
        ];

        let env = broker
            .build_child_env("filesystem", ambient, &declared, &token)
            .expect("sanitized child env");

        assert_eq!(env.get("PATH").map(String::as_str), Some("/usr/bin"));
        assert_eq!(env.get("HOME").map(String::as_str), Some("/home/kotoba"));
        assert_eq!(
            env.get("API_BASE_URL").map(String::as_str),
            Some("https://local.test")
        );
        assert_eq!(env.get(MCP_TOKEN_ENV), Some(&token.token));
        assert_eq!(
            env.get(MCP_SERVER_ID_ENV).map(String::as_str),
            Some("filesystem")
        );

        for key in [
            "API_KEY",
            "OPENAI_API_KEY",
            "AWS_SECRET_ACCESS_KEY",
            "ANTHROPIC_TOKEN",
            "DB_PASSWORD_SECRET",
            "STOLEN_KEY",
        ] {
            assert!(!env.contains_key(key), "secret env key leaked: {key}");
        }
        assert!(!env.values().any(|value| value.contains("ambient-secret")));
        assert!(!env.values().any(|value| value.contains("must-not-appear")));
        assert!(!env.contains_key("AWS_SECRET_ACCESS_KEY"));
    }

    #[test]
    fn child_env_rejects_unallowlisted_values_and_cross_server_tokens() {
        let mut broker = broker();
        let scopes = vec!["files.read".to_string()];
        let token = broker
            .issue_default_token("filesystem", &scopes)
            .expect("issue token");

        let error = broker
            .build_child_env(
                "filesystem",
                Vec::<(String, String)>::new(),
                &[("UNLISTED".to_string(), "x".to_string())],
                &token,
            )
            .expect_err("unallowlisted env must fail closed");
        assert_eq!(
            error,
            CredentialError::EnvNotAllowed {
                server_id: "filesystem".to_string(),
                key: "UNLISTED".to_string(),
            }
        );

        let error = broker
            .build_child_env(
                "browser",
                Vec::<(String, String)>::new(),
                &[],
                &token,
            )
            .expect_err("token must be bound to one server");
        assert_eq!(error, CredentialError::InvalidToken);
    }

    #[test]
    fn issued_tokens_are_unique_and_revocable() {
        let mut broker = broker();
        let scopes = vec!["files.read".to_string()];
        let first = broker
            .issue_default_token("filesystem", &scopes)
            .expect("first token");
        let second = broker
            .issue_default_token("filesystem", &scopes)
            .expect("second token");
        assert_ne!(first.token, second.token);

        broker.revoke(&first.token);
        assert_eq!(
            broker.validate_token("filesystem", &first.token),
            Err(CredentialError::InvalidToken)
        );
        assert!(broker.validate_token("filesystem", &second.token).is_ok());
    }
}
