//! GitHub App JWTs, minted installation tokens and refreshed OAuth tokens (`Auth\GithubAppJwt`,
//! `Auth\TokenManager`). Tokens are cached as the PHP twin caches them: a JSON entry
//! `{token, expires_at[, refresh_token]}` under a digest key, until 60 seconds before expiry.

use std::sync::Arc;
use std::time::Duration;

use crypto_for_rust_laravel::jose::Jws;
use crypto_for_rust_laravel::signature::Rs;
use crypto_for_rust_laravel::signature::keys::RsaKey;
use laravel::context::Context;
use laravel::http::client;
use package_toolkit_for_rust_laravel::config::Secret;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::GitConfig;
use crate::data::{GithubAppToken, OauthToken};
use crate::enums::ProviderName;
use crate::error::{CredentialsError, GitError};
use crate::events::OauthTokenRefreshed;
use crate::http::{Answer, cache_store, read};
use crate::support::{from_unix, parse_time, sha256, unix_now};

const SAFETY_MARGIN: i64 = 60;
const LOCK_TTL: Duration = Duration::from_secs(60);
const LOCK_WAIT: Duration = Duration::from_secs(15);
const TOKEN_TIMEOUT: Duration = Duration::from_secs(30);
/// The longest `expires_in` taken from an OAuth answer: ten years.
const MAX_EXPIRES_IN: i64 = 10 * 365 * 24 * 3600;

/// The short-lived JWT a GitHub App signs to authenticate as itself.
pub struct GithubAppJwt<'a> {
    app_id: &'a str,
    private_key: &'a str,
}

impl<'a> GithubAppJwt<'a> {
    /// The JWT of app `app_id`, signed with `private_key` (PEM, or a path to a PEM file).
    pub fn new(app_id: &'a str, private_key: &'a str) -> Self {
        Self { app_id, private_key }
    }

    /// A token valid for 540 seconds, backdated 60 seconds for clock drift.
    pub async fn issue(&self) -> Result<String, GitError> {
        self.issue_for(540).await
    }

    /// A token valid for `ttl_seconds`.
    pub async fn issue_for(&self, ttl_seconds: i64) -> Result<String, GitError> {
        let now = unix_now();
        let key = self.key().await?;
        let payload = json!({
            "iat": now - 60,
            "exp": now + ttl_seconds,
            "iss": self.app_id,
        });
        Jws.sign(&json!({}), &payload, &Rs::with_key(key)).map_err(|_| {
            CredentialsError::InvalidKey {
                reason: "signing failed.".to_owned(),
            }
            .into()
        })
    }

    async fn key(&self) -> Result<RsaKey, GitError> {
        let unreadable = || -> GitError {
            CredentialsError::InvalidKey {
                reason: "The supplied private key could not be read.".to_owned(),
            }
            .into()
        };
        let pem = if self.private_key.contains("-----BEGIN") {
            self.private_key.to_owned()
        } else {
            match tokio::fs::metadata(self.private_key).await {
                Ok(metadata) if metadata.is_file() => tokio::fs::read_to_string(self.private_key)
                    .await
                    .map_err(|_| unreadable())?,
                _ => self.private_key.to_owned(),
            }
        };
        RsaKey::private(pem).map_err(|_| unreadable())
    }
}

#[derive(Serialize, Deserialize)]
struct CachedToken {
    token: String,
    expires_at: i64,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    refresh_token: Option<String>,
}

/// Mints, refreshes and caches tokens.
pub(crate) struct TokenManager {
    config: Arc<GitConfig>,
}

impl TokenManager {
    pub fn new(config: Arc<GitConfig>) -> Self {
        Self { config }
    }

    /// The installation token of `credentials`, from the cache or minted.
    pub async fn installation_token(&self, credentials: &GithubAppToken) -> Result<String, GitError> {
        if credentials
            .scope
            .as_ref()
            .is_some_and(crate::data::InstallationTokenScope::is_empty)
        {
            return Err(CredentialsError::UnscopedInstallationToken.into());
        }
        if let Some(scope) = &credentials.scope {
            scope.validate()?;
        }
        let base_url = self.base_url(credentials);
        let key = installation_cache_key(&base_url, credentials);
        if let Some(cached) = self.cached(&key).await?
            && cached.expires_at > unix_now()
        {
            return Ok(cached.token);
        }
        let jwt = GithubAppJwt::new(&credentials.app_id, credentials.private_key.expose())
            .issue()
            .await?;
        let payload = credentials
            .scope
            .as_ref()
            .map_or_else(|| json!([]), crate::data::InstallationTokenScope::to_payload);
        let url = format!(
            "{}/app/installations/{}/access_tokens",
            base_url.trim_end_matches('/'),
            credentials.installation_id
        );
        let body = crate::support::php_json(&payload);
        let pending = client::post(url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .token(jwt)
            .body(body, "application/json");
        let answer = read(pending, TOKEN_TIMEOUT).await?;
        let unavailable = |reason: &str| -> GitError {
            CredentialsError::InstallationUnavailable {
                installation_id: credentials.installation_id.clone(),
                reason: reason.to_owned(),
            }
            .into()
        };
        match answer.status {
            401 => {
                return Err(CredentialsError::Rejected {
                    provider: "GitHub App".to_owned(),
                }
                .into());
            }
            404 => {
                return Err(unavailable(
                    "it no longer exists — the app was uninstalled, or this id belongs to another app.",
                ));
            }
            422 => {
                return Err(unavailable(
                    "the requested scope was refused — a repository is outside the installation, or a permission was never granted.",
                ));
            }
            status if status >= 400 => return Err(request_error(&answer)),
            _ => {}
        }
        let body = answer.json();
        let token = body
            .get("token")
            .and_then(serde_json::Value::as_str)
            .filter(|token| !token.is_empty());
        let Some(token) = token else {
            return Err(CredentialsError::InvalidKey {
                reason: "the installation token response was malformed.".to_owned(),
            }
            .into());
        };
        let expires = body
            .get("expires_at")
            .and_then(serde_json::Value::as_str)
            .and_then(parse_time)
            .map_or_else(|| unix_now() + 3600, |at| at.timestamp().as_second());
        self.store(&key, token, expires, None).await?;
        Ok(token.to_owned())
    }

    /// The OAuth access token of `credentials`: cached, still valid, or refreshed.
    pub async fn oauth_token(&self, credentials: &OauthToken) -> Result<String, GitError> {
        let key = oauth_cache_key(credentials.refresh_token.expose());
        let cached = self.cached(&key).await?;
        if let Some(cached) = &cached
            && cached.expires_at > unix_now()
        {
            return Ok(cached.token.clone());
        }
        if cached.is_none()
            && credentials
                .expires_at
                .as_ref()
                .is_some_and(|at| at.timestamp().as_second() - SAFETY_MARGIN > unix_now())
        {
            return Ok(credentials.access_token.expose().to_owned());
        }
        // The refresh runs in its own task, awaited here: a caller that gives up (a timeout, a
        // dropped request) can't stop it between the provider rotating the refresh token and the
        // cache write and `OauthTokenRefreshed` that keep the new one, nor leave the lock held.
        let manager = Self {
            config: Arc::clone(&self.config),
        };
        let credentials = credentials.clone();
        let refresh = async move { manager.locked_refresh(&credentials, &key).await };
        let task = if Context::current().is_some() {
            laravel::task::spawn(refresh)
        } else {
            tokio::spawn(refresh)
        };
        task.await.map_err(GitError::framework)?
    }

    async fn locked_refresh(&self, credentials: &OauthToken, key: &str) -> Result<String, GitError> {
        if Context::current().is_none() {
            return self.refresh_unless_refreshed(credentials, key).await;
        }
        let store = cache_store(&self.config)?;
        let lock = store.lock(&format!("{key}:refresh"), LOCK_TTL);
        match lock.block(LOCK_WAIT).await {
            Ok(()) => {
                let outcome = self.refresh_unless_refreshed(credentials, key).await;
                let _ = lock.release().await;
                outcome
            }
            // Waited too long (or the store can't lock): refresh anyway, as PHP does.
            Err(_) => self.refresh_unless_refreshed(credentials, key).await,
        }
    }

    async fn refresh_unless_refreshed(&self, credentials: &OauthToken, key: &str) -> Result<String, GitError> {
        let cached = self.cached(key).await?;
        if let Some(cached) = &cached
            && cached.expires_at > unix_now()
        {
            return Ok(cached.token.clone());
        }
        let presented = cached
            .and_then(|cached| cached.refresh_token)
            .filter(|token| !token.is_empty())
            .unwrap_or_else(|| credentials.refresh_token.expose().to_owned());
        self.refresh(credentials, key, &presented).await
    }

    async fn refresh(&self, credentials: &OauthToken, key: &str, presented: &str) -> Result<String, GitError> {
        let pending = client::post(credentials.token_url.as_str())
            .header("Accept", "application/json")
            .form([
                ("grant_type", "refresh_token"),
                ("refresh_token", presented),
                ("client_id", credentials.client_id.as_str()),
                ("client_secret", credentials.client_secret.expose()),
            ]);
        let answer = read(pending, TOKEN_TIMEOUT).await?;
        let host = url::Url::parse(&credentials.token_url)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .filter(|host| !host.is_empty())
            .unwrap_or_else(|| "OAuth".to_owned());
        if answer.status == 401 {
            return Err(CredentialsError::Rejected { provider: host }.into());
        }
        let body = answer.json();
        if answer.status == 400 && body.get("error").and_then(serde_json::Value::as_str) == Some("invalid_grant") {
            return Err(CredentialsError::RefreshTokenRejected { provider: host }.into());
        }
        if answer.status >= 400 {
            return Err(request_error(&answer));
        }
        let Some(token) = body
            .get("access_token")
            .and_then(serde_json::Value::as_str)
            .filter(|token| !token.is_empty())
        else {
            return Err(CredentialsError::InvalidKey {
                reason: "the OAuth refresh response was malformed.".to_owned(),
            }
            .into());
        };
        // Clamped to ten years: a huge `expires_in` (`1e30`) would overflow the expiry.
        let expires_in = body.get("expires_in").and_then(numeric);
        let expires = unix_now().saturating_add(expires_in.unwrap_or(3600).clamp(0, MAX_EXPIRES_IN));
        let refresh_token = body
            .get("refresh_token")
            .and_then(serde_json::Value::as_str)
            .filter(|rotated| !rotated.is_empty())
            .unwrap_or(presented)
            .to_owned();
        let mut stored = self.store(key, token, expires, Some(&refresh_token)).await;
        if stored.is_ok() && refresh_token != presented {
            stored = self
                .store(&oauth_cache_key(&refresh_token), token, expires, Some(&refresh_token))
                .await;
        }
        // Announced even when the cache write failed: the provider has already rotated the
        // refresh token, and the host must persist the new one.
        if Context::current().is_some() {
            OauthTokenRefreshed {
                credentials: credentials.clone(),
                access_token: Secret::new(token),
                refresh_token: Secret::new(refresh_token),
                expires_at: from_unix(expires),
            }
            .dispatch()
            .await
            .map_err(GitError::framework)?;
        }
        stored?;
        Ok(token.to_owned())
    }

    fn base_url(&self, credentials: &GithubAppToken) -> String {
        credentials
            .api_base_url
            .clone()
            .or_else(|| self.config.github.url.clone().filter(|url| !url.trim().is_empty()))
            .unwrap_or_else(|| ProviderName::Github.api_base_url().to_owned())
    }

    async fn cached(&self, key: &str) -> Result<Option<CachedToken>, GitError> {
        if Context::current().is_none() {
            return Ok(None);
        }
        Ok(cache_store(&self.config)?.get::<CachedToken>(key).await.ok().flatten())
    }

    async fn store(
        &self,
        key: &str,
        token: &str,
        expires_at: i64,
        refresh_token: Option<&str>,
    ) -> Result<(), GitError> {
        let entry = CachedToken {
            token: token.to_owned(),
            expires_at: expires_at.saturating_sub(SAFETY_MARGIN),
            refresh_token: refresh_token.map(str::to_owned),
        };
        if Context::current().is_none() {
            return Ok(());
        }
        let ttl = expires_at
            .saturating_sub(SAFETY_MARGIN)
            .saturating_sub(unix_now())
            .max(1);
        cache_store(&self.config)?
            .put(key, entry, Duration::from_secs(u64::try_from(ttl).unwrap_or(1)))
            .await
            .map_err(GitError::framework)
    }
}

// PHP reads an `expires_in` such as `3600.0` with an `(int)` cast, which truncates.
#[allow(clippy::cast_possible_truncation)]
fn numeric(value: &serde_json::Value) -> Option<i64> {
    match value {
        serde_json::Value::Number(number) => number.as_i64().or_else(|| number.as_f64().map(|float| float as i64)),
        serde_json::Value::String(text) => text.trim().parse::<f64>().ok().map(|float| float as i64),
        _ => None,
    }
}

fn request_error(answer: &Answer) -> GitError {
    answer.clone().into_error()
}

/// The cache key of an installation token (`git:app:{sha256(base)}:{app}:{installation}[:{scope}]`).
pub(crate) fn installation_cache_key(base_url: &str, credentials: &GithubAppToken) -> String {
    let key = format!(
        "git:app:{}:{}:{}",
        sha256(base_url),
        credentials.app_id,
        credentials.installation_id
    );
    match &credentials.scope {
        Some(scope) => format!("{key}:{}", scope.digest()),
        None => key,
    }
}

/// The cache key of a refreshed OAuth token.
pub(crate) fn oauth_cache_key(refresh_token: &str) -> String {
    format!("git:oauth:{}", sha256(refresh_token))
}
