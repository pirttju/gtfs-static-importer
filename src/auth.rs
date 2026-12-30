use anyhow::{anyhow, bail, Context, Result};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

/// JSONB schema stored in `meta.feeds.auth_headers`.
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

    /// Resolves a feed's `auth_headers` config into a `reqwest::header::HeaderMap`.
    /// Secret headers are marked sensitive so they are redacted in HTTP/debug logs.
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

        // Strictly reject path traversal (e.g. "../etc/passwd" or "/etc/shadow")
        let mut comps = Path::new(name).components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(_)), None) => {}
            _ => bail!("invalid secret filename '{name}': must be a plain filename without path separators"),
        }

        let full_path = dir.join(name);
        let content = tokio::fs::read_to_string(&full_path)
            .await
            .with_context(|| format!("reading secret file '{}'", full_path.display()))?;

        // Secret managers commonly append a trailing newline; strip it so HeaderValue accepts it.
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
        std::env::set_var("GTFS_SECRET_TEST_FEED_KEY", "super-secret-123\n");
        let resolver = SecretResolver {
            env_prefix: "GTFS_SECRET_".into(),
            secrets_dir: None,
        };
        let mut cfg = HeaderAuthConfig::new();
        cfg.insert(
            "Authorization".into(),
            HeaderSource::Env {
                name: "TEST_FEED_KEY".into(),
                prefix: Some("Bearer ".into()),
            },
        );

        let headers = resolver.resolve_headers(&cfg).await.unwrap();
        let val = headers.get("authorization").unwrap();
        assert!(val.is_sensitive());
        assert_eq!(val.to_str().unwrap(), "Bearer super-secret-123");
    }
}