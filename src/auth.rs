use anyhow::{anyhow, bail, Context, Result};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

/// Maps HTTP header names -> secret reference definitions.
pub type HeaderAuthConfig = HashMap<String, HeaderSource>;

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HeaderSource {
    /// Reads from environment variable `<ENV_PREFIX><name>` (default prefix: `GTFS_SECRET_`).
    Env {
        name: String,
        #[serde(default)]
        prefix: Option<String>,
    },
    /// Reads from `<SECRETS_DIR>/<name>` (for Docker/K8s/systemd secret files).
    File {
        name: String,
        #[serde(default)]
        prefix: Option<String>,
    },
    /// Non-secret static header (e.g., `Accept-Language`). Do NOT put tokens here.
    Plain {
        value: String,
    },
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedEndpoint {
    Static,
    TripUpdates,
    VehiclePositions,
    Alerts,
}

/// Scoped auth header configuration stored in `meta.feeds.auth_headers`.
///
/// Fallback precedence:
/// - `Static`:           `static` -> `default`
/// - `TripUpdates`:      `trip_updates` -> `realtime` -> `default`
/// - `VehiclePositions`: `vehicle_positions` -> `realtime` -> `default`
/// - `Alerts`:           `alerts` -> `realtime` -> `default`
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeedAuthConfig {
    /// Fallback headers for any endpoint without a more specific section.
    #[serde(default)]
    pub default: HeaderAuthConfig,
    /// Headers specifically for `static_url`.
    #[serde(rename = "static", default)]
    pub static_feed: Option<HeaderAuthConfig>,
    /// Shared headers for all GTFS-RT URLs unless overridden per-feed below.
    #[serde(default)]
    pub realtime: Option<HeaderAuthConfig>,
    /// Headers specifically for `trip_updates_url`.
    #[serde(default)]
    pub trip_updates: Option<HeaderAuthConfig>,
    /// Headers specifically for `vehicle_pos_url`.
    #[serde(default)]
    pub vehicle_positions: Option<HeaderAuthConfig>,
    /// Headers specifically for `alerts_url`.
    #[serde(default)]
    pub alerts: Option<HeaderAuthConfig>,
}

impl FeedAuthConfig {
    /// Returns the `HeaderAuthConfig` applicable to a specific feed URL.
    pub fn for_endpoint(&self, endpoint: FeedEndpoint) -> &HeaderAuthConfig {
        match endpoint {
            FeedEndpoint::Static => self.static_feed.as_ref().unwrap_or(&self.default),
            FeedEndpoint::TripUpdates => self
                .trip_updates
                .as_ref()
                .or(self.realtime.as_ref())
                .unwrap_or(&self.default),
            FeedEndpoint::VehiclePositions => self
                .vehicle_positions
                .as_ref()
                .or(self.realtime.as_ref())
                .unwrap_or(&self.default),
            FeedEndpoint::Alerts => self
                .alerts
                .as_ref()
                .or(self.realtime.as_ref())
                .unwrap_or(&self.default),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SecretResolver {
    env_prefix: String,
    secrets_dir: Option<PathBuf>,
}

impl SecretResolver {
    /// Builds a resolver from process environment:
    /// - `SECRETS_ENV_PREFIX` (optional, default: `GTFS_SECRET_`)
    /// - `SECRETS_DIR` (optional, e.g. `/run/secrets`; required if any feed uses `type: "file"`)
    pub fn from_env() -> Self {
        let env_prefix = std::env::var("SECRETS_ENV_PREFIX")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "GTFS_SECRET_".to_string());

        let secrets_dir = std::env::var("SECRETS_DIR")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);

        Self {
            env_prefix,
            secrets_dir,
        }
    }

    /// Convenience helper to resolve headers directly from a `FeedAuthConfig` for a given endpoint.
    #[allow(dead_code)]
    pub async fn resolve_for_endpoint(
        &self,
        cfg: &FeedAuthConfig,
        endpoint: FeedEndpoint,
    ) -> Result<HeaderMap> {
        self.resolve_headers(cfg.for_endpoint(endpoint)).await
    }

    /// Resolves a `HeaderAuthConfig` into a `reqwest::header::HeaderMap`.
    /// Secret headers (`env` and `file`) are marked sensitive so they are redacted in HTTP/debug logs.
    pub async fn resolve_headers(&self, cfg: &HeaderAuthConfig) -> Result<HeaderMap> {
        let mut headers = HeaderMap::with_capacity(cfg.len());

        for (raw_name, source) in cfg {
            let header_name = HeaderName::from_bytes(raw_name.as_bytes())
                .with_context(|| format!("invalid HTTP header name '{raw_name}'"))?;

            let (raw_value, is_sensitive) = match source {
                HeaderSource::Env { name, prefix } => {
                    let secret = self.read_env_secret(name)?;
                    (apply_prefix(prefix.as_deref(), &secret), true)
                }
                HeaderSource::File { name, prefix } => {
                    let secret = self.read_file_secret(name).await?;
                    (apply_prefix(prefix.as_deref(), &secret), true)
                }
                HeaderSource::Plain { value } => (value.clone(), false),
            };

            // Intentionally avoid logging `raw_value` on error so secrets cannot leak to logs.
            let mut header_val = HeaderValue::from_str(&raw_value).map_err(|_| {
                anyhow!("resolved value for header '{raw_name}' contains invalid HTTP header bytes")
            })?;

            if is_sensitive {
                header_val.set_sensitive(true);
            }

            headers.insert(header_name, header_val);
        }

        Ok(headers)
    }

    fn read_env_secret(&self, name: &str) -> Result<String> {
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        {
            bail!("invalid env secret name '{name}': must match [A-Z0-9_]+");
        }

        let full_key = format!("{}{}", self.env_prefix, name);
        let val = std::env::var(&full_key)
            .map_err(|_| anyhow!("missing required secret environment variable '{full_key}'"))?;

        let trimmed = val.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            bail!("secret environment variable '{full_key}' is empty");
        }
        Ok(trimmed.to_string())
    }

    async fn read_file_secret(&self, name: &str) -> Result<String> {
        let dir = self.secrets_dir.as_ref().ok_or_else(|| {
            anyhow!("feed requires file secret '{name}', but SECRETS_DIR is not configured")
        })?;

        // Strictly reject path traversal (e.g., "../etc/passwd" or "/etc/shadow")
        let mut comps = Path::new(name).components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(_)), None) => {}
            _ => bail!(
                "invalid secret filename '{name}': must be a plain filename without path separators"
            ),
        }

        let full_path = dir.join(name);
        let content = tokio::fs::read_to_string(&full_path)
            .await
            .with_context(|| format!("reading secret file '{}'", full_path.display()))?;

        // Strip trailing newline commonly appended by Docker/K8s/systemd secret files.
        let trimmed = content.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            bail!("secret file '{}' is empty", full_path.display());
        }
        Ok(trimmed.to_string())
    }
}

fn apply_prefix(prefix: Option<&str>, secret: &str) -> String {
    match prefix {
        Some(p) => format!("{p}{secret}"),
        None => secret.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rejects_path_traversal_in_file_secret() {
        let resolver = SecretResolver {
            env_prefix: "GTFS_SECRET_".into(),
            secrets_dir: Some(PathBuf::from("/run/secrets")),
        };
        let mut cfg = HeaderAuthConfig::new();
        cfg.insert(
            "x-api-key".into(),
            HeaderSource::File {
                name: "../etc/passwd".into(),
                prefix: None,
            },
        );
        assert!(resolver.resolve_headers(&cfg).await.is_err());
    }

    #[tokio::test]
    async fn resolves_env_secret_and_marks_sensitive() {
        std::env::set_var("GTFS_SECRET_AUTH_UNIT_TEST_KEY", "super-secret-123\n");
        let resolver = SecretResolver {
            env_prefix: "GTFS_SECRET_".into(),
            secrets_dir: None,
        };
        let mut cfg = HeaderAuthConfig::new();
        cfg.insert(
            "Authorization".into(),
            HeaderSource::Env {
                name: "AUTH_UNIT_TEST_KEY".into(),
                prefix: Some("Bearer ".into()),
            },
        );

        let headers = resolver.resolve_headers(&cfg).await.unwrap();
        let val = headers.get("authorization").unwrap();
        assert!(val.is_sensitive());
        assert_eq!(val.to_str().unwrap(), "Bearer super-secret-123");
    }

    #[test]
    fn endpoint_precedence_and_override() {
        let cfg: FeedAuthConfig = serde_json::from_str(
            r#"{
                "realtime": { "x-api-key": { "type": "env", "name": "RT_KEY" } },
                "alerts": {}
            }"#,
        )
        .unwrap();

        assert!(cfg.for_endpoint(FeedEndpoint::Static).is_empty());
        assert!(cfg.for_endpoint(FeedEndpoint::TripUpdates).contains_key("x-api-key"));
        assert!(cfg.for_endpoint(FeedEndpoint::VehiclePositions).contains_key("x-api-key"));
        assert!(cfg.for_endpoint(FeedEndpoint::Alerts).is_empty());
    }

    #[test]
    fn rejects_unknown_endpoint_key_typos() {
        let res: std::result::Result<FeedAuthConfig, _> = serde_json::from_str(
            r#"{
                "trip_update": { "x-api-key": { "type": "env", "name": "RT_KEY" } }
            }"#,
        );
        assert!(res.is_err());
    }
}