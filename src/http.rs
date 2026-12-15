//! Requests to a provider's API, as the PHP twin's `BaseProvider` sends them: JSON headers, the
//! configured user agent, a bearer token, retries for reads, client-side rate limits, `ETag`
//! caching, a timeout that covers the whole answer and a bounded body.

use std::future::Future;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use http::{HeaderMap, Method};
use http_client_rate_limits_for_rust_laravel::{Limit, RateLimit, RateLimitError, rate_limits};
use laravel::cache::Repository;
use laravel::context::Context;
use laravel::http::client;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::auth::TokenManager;
use crate::data::{Credentials, Page, RateLimitStatus};
use crate::enums::ProviderName;
use crate::error::{CredentialsError, GitError};
use crate::support::{form_query_string, from_unix, query_string, sha256};
use crate::{GitConfig, ProviderSettings};

/// The most of an answer read into memory (16 MiB).
pub(crate) const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
/// The most of a failed answer's body an error keeps (64 KiB).
const MAX_ERROR_BODY: usize = 64 * 1024;
/// The largest page size providers accept.
pub(crate) const MAX_PER_PAGE: u32 = 100;
/// The most pages of webhooks listed.
pub(crate) const MAX_WEBHOOK_PAGES: u32 = 50;

/// A provider's answer.
#[derive(Debug, Clone)]
pub(crate) struct Answer {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Answer {
    /// A header's value, or `""` (as Laravel's `header()`).
    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
    }

    /// The body as JSON; `null` for an empty or non-JSON body (as Laravel's `json()`).
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn failed(&self) -> bool {
        self.status >= 400
    }

    /// Whether the answer carries rate-limit signal.
    pub fn rate_limited(&self) -> bool {
        !self.header("Retry-After").is_empty() || self.header("X-RateLimit-Remaining") == "0"
    }

    pub fn into_error(self) -> GitError {
        let limit = self.body.len().min(MAX_ERROR_BODY);
        GitError::Request {
            status: self.status,
            body: String::from_utf8_lossy(self.body.get(..limit).unwrap_or_default()).into_owned(),
            rate_limited: self.rate_limited(),
        }
    }
}

/// One query value: a scalar, or a list sent as repeated keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum QueryValue {
    One(String),
    Many(Vec<String>),
}

/// One query string, built in order; `None` values are left out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Query(pub Vec<(String, QueryValue)>);

impl Query {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    // Takes any id or number the way callers hold it; the `to_string` copy is the point.
    #[allow(clippy::needless_pass_by_value)]
    pub fn with(mut self, key: &str, value: impl ToString) -> Self {
        self.0.push((key.to_owned(), QueryValue::One(value.to_string())));
        self
    }

    #[must_use]
    pub fn with_many(mut self, key: &str, values: Vec<String>) -> Self {
        self.0.push((key.to_owned(), QueryValue::Many(values)));
        self
    }

    #[must_use]
    pub fn with_opt(self, key: &str, value: Option<impl ToString>) -> Self {
        match value {
            Some(value) => self.with(key, value),
            None => self,
        }
    }

    /// What goes on the wire (`BaseProvider::wireQuery` + Guzzle's RFC 3986 build): pairs,
    /// lists as repeated keys.
    pub fn wire(&self) -> String {
        let mut pairs = Vec::new();
        for (key, value) in &self.0 {
            match value {
                QueryValue::One(one) => pairs.push((key.clone(), one.clone())),
                QueryValue::Many(many) => pairs.extend(many.iter().map(|item| (key.clone(), item.clone()))),
            }
        }
        query_string(&pairs)
    }

    /// PHP's `http_build_query`: form encoding, lists as `key[0]=…`.
    pub fn form(&self) -> String {
        let mut pairs = Vec::new();
        for (key, value) in &self.0 {
            match value {
                QueryValue::One(one) => pairs.push((key.clone(), one.clone())),
                QueryValue::Many(many) => {
                    pairs.extend(
                        many.iter()
                            .enumerate()
                            .map(|(index, item)| (format!("{key}[{index}]"), item.clone())),
                    );
                }
            }
        }
        form_query_string(&pairs)
    }
}

/// What every provider shares: its settings, credential and last rate-limit status.
pub(crate) struct Core {
    pub name: ProviderName,
    pub config: Arc<GitConfig>,
    credentials: RwLock<Option<Credentials>>,
    rate_limit: Mutex<Option<RateLimitStatus>>,
}

impl std::fmt::Debug for Core {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Provider")
            .field("name", &self.name)
            .field("credentials", &self.credentials())
            .finish_non_exhaustive()
    }
}

impl Core {
    pub fn new(name: ProviderName, config: Arc<GitConfig>) -> Self {
        Self {
            name,
            config,
            credentials: RwLock::new(None),
            rate_limit: Mutex::new(None),
        }
    }

    pub fn label(&self) -> &'static str {
        self.name.label()
    }

    pub fn settings(&self) -> &ProviderSettings {
        self.config.provider(self.name)
    }

    pub fn credentials(&self) -> Option<Credentials> {
        self.credentials.read().ok().and_then(|credentials| credentials.clone())
    }

    pub fn set_credentials(&self, credentials: Credentials) {
        if let Ok(mut slot) = self.credentials.write() {
            *slot = Some(credentials);
        }
    }

    pub fn is_authenticated(&self) -> bool {
        self.credentials().is_some()
    }

    pub fn rate_limit(&self) -> Option<RateLimitStatus> {
        self.rate_limit.lock().ok().and_then(|status| status.clone())
    }

    /// The API URL: the configured one without a trailing slash, or the public API.
    pub fn api_url(&self) -> String {
        self.settings()
            .url
            .as_deref()
            .filter(|url| !url.trim().is_empty())
            .map_or_else(
                || self.name.api_base_url().to_owned(),
                |url| url.trim_end_matches('/').to_owned(),
            )
    }

    /// The web URL: the API URL without `api.` and `/api/v3`.
    pub fn web_url(&self) -> String {
        web_url_of(&self.api_url())
    }

    /// Whether the API is a GitHub Enterprise Server (`…/api/v3`).
    pub fn is_enterprise_server(&self) -> bool {
        url::Url::parse(&self.api_url()).is_ok_and(|parsed| parsed.path().ends_with("/api/v3"))
    }

    pub fn guard_authenticated(&self) -> Result<(), GitError> {
        if self.is_authenticated() {
            Ok(())
        } else {
            Err(CredentialsError::Missing {
                provider: self.label().to_owned(),
            }
            .into())
        }
    }

    /// The credential, when it is of kind `required`.
    pub fn guard_credential(&self, required: &str) -> Result<Credentials, GitError> {
        self.guard_authenticated()?;
        let credentials = self.credentials();
        match credentials {
            Some(credentials) if credentials.kind() == required => Ok(credentials),
            other => Err(CredentialsError::WrongCredentialType {
                provider: self.label().to_owned(),
                required: required.to_owned(),
                given: other.map(|credentials| credentials.kind().to_owned()),
            }
            .into()),
        }
    }

    /// The bearer token: minted or refreshed for app and OAuth credentials.
    pub async fn access_token(&self) -> Result<String, GitError> {
        match self.credentials() {
            None => Ok(String::new()),
            Some(credentials) => access_token_for(&self.config, &credentials).await,
        }
    }

    /// What keys the `ETag` cache: the credential's stable identity.
    pub fn credential_identity(&self) -> String {
        match self.credentials() {
            Some(Credentials::GithubAppToken(token)) => format!(
                "app:{}:{}:{}",
                token.app_id,
                token.installation_id,
                token
                    .scope
                    .as_ref()
                    .map_or_else(|| "wide".to_owned(), crate::data::InstallationTokenScope::digest)
            ),
            Some(Credentials::GithubApp(app)) => format!("app:{}", app.app_id),
            Some(Credentials::OauthToken(token)) => format!("oauth:{}", sha256(token.refresh_token.expose())),
            Some(other) => other.static_secret().unwrap_or_default().to_owned(),
            None => String::new(),
        }
    }

    /// What keys the rate limit: one budget per installation, whatever the token's scope.
    pub fn rate_limit_identity(&self) -> String {
        let identity = match self.credentials() {
            Some(Credentials::GithubAppToken(token)) => format!("app:{}:{}", token.app_id, token.installation_id),
            _ => self.credential_identity(),
        };
        if identity.is_empty() {
            "anon".to_owned()
        } else {
            sha256(identity)
        }
    }

    /// The rate limit of this provider; `None` when pacing is off.
    pub async fn rate_limiter(&self) -> Result<Option<RateLimit>, GitError> {
        let settings = self.settings();
        // Outside a running application there is no limiter store: no pacing, never a panic.
        if !settings.rate_limit_enabled || Context::current().is_none() {
            return Ok(None);
        }
        let api = rate_limits().await.map_err(|error| {
            GitError::framework(format!(
                "Git rate limits need HttpClientRateLimitsServiceProvider: register it, or turn them off with \
             {}_RATELIMIT_ENABLED=false ({error}).",
                self.name.key().to_uppercase()
            ))
        })?;
        let owner = if settings.rate_limit_owner.trim().is_empty() {
            "app"
        } else {
            settings.rate_limit_owner.as_str()
        };
        let max = u32::try_from(i64::from(settings.rate_limit)).unwrap_or(u32::MAX);
        let mut limit = api
            .make(Limit::new(max, settings.rate_limit_timespan))
            .by(format!(
                "git:{}:{owner}:{}",
                self.name.key(),
                self.rate_limit_identity()
            ))
            .adaptive(settings.rate_limit_adaptive);
        if let Some(wait) = settings.rate_limit_max_wait {
            limit = limit.max_wait(Duration::from_millis(wait));
        }
        if let Some(jitter) = settings.rate_limit_jitter {
            limit = limit.jitter(Duration::from_millis(jitter));
        }
        Ok(Some(limit))
    }

    pub fn rate_limit_error(&self, error: RateLimitError) -> GitError {
        match error {
            RateLimitError::RateLimitExceeded { delay_ms, .. } => GitError::RateLimitExceeded {
                provider: self.name.key().to_owned(),
                retry_after_seconds: u64::try_from(delay_ms.max(0)).unwrap_or(0).div_ceil(1000),
            },
            other => GitError::RateLimits(other),
        }
    }

    async fn throttled<F>(&self, work: F) -> Result<Answer, GitError>
    where
        F: Future<Output = Result<Answer, GitError>> + Send,
    {
        let Some(limiter) = self.rate_limiter().await? else {
            return work.await;
        };
        let outcome = limiter
            .handle(work)
            .await
            .map_err(|error| self.rate_limit_error(error))?;
        if let Ok(answer) = &outcome {
            limiter
                .adapt(&answer.headers)
                .await
                .map_err(|error| self.rate_limit_error(error))?;
        }
        outcome
    }

    /// The request every call starts from: JSON in and out, the user agent and the API version.
    /// The bearer token goes on per attempt (see [`Core::attempts`]).
    fn request(&self, method: Method, url: &str, headers: &[(&str, String)]) -> client::PendingRequest {
        let settings = self.settings();
        let full = if url.starts_with("http://") || url.starts_with("https://") {
            url.to_owned()
        } else {
            format!("{}/{}", self.api_url(), url.trim_start_matches('/'))
        };
        let mut pending = client::request(method, full)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .header("User-Agent", settings.user_agent.as_str());
        if let Some(version) = &settings.api_version {
            pending = pending.header("X-GitHub-Api-Version", version.as_str());
        }
        for (name, value) in &settings.headers {
            pending = pending.header(name.as_str(), value.as_str());
        }
        for (name, value) in headers {
            pending = pending.header(name, value.as_str());
        }
        pending
    }

    /// `pending` with the bearer token, when there is one. Read right before each send: a cached
    /// installation or OAuth token can expire while a call waits for the rate limiter or backs
    /// off between attempts, and the provider would refuse it as a revoked credential.
    async fn authorized(&self, pending: client::PendingRequest) -> Result<client::PendingRequest, GitError> {
        let token = self.access_token().await?;
        Ok(if token.is_empty() {
            pending
        } else {
            pending.token(token)
        })
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(u64::try_from(i64::from(self.settings().timeout)).unwrap_or(10))
    }

    /// Sends `pending` up to `attempts` times: again on a connection error, a 429 or a 5xx. Each
    /// attempt carries the token as it is then.
    async fn attempts(&self, attempts: u32, pending: client::PendingRequest) -> Result<Answer, GitError> {
        let backoff = Duration::from_millis(u64::try_from(i64::from(self.settings().retry_backoff)).unwrap_or(0));
        let attempts = attempts.max(1);
        let mut attempt = 1;
        loop {
            let outcome = read(self.authorized(pending.clone()).await?, self.timeout()).await;
            let retryable = match &outcome {
                Ok(answer) => answer.status == 429 || answer.status >= 500,
                Err(GitError::Connection(_)) => true,
                Err(_) => false,
            };
            if !retryable || attempt >= attempts {
                return outcome;
            }
            attempt += 1;
            if !backoff.is_zero() {
                tokio::time::sleep(backoff).await;
            }
        }
    }

    fn capture_rate_limit(&self, answer: &Answer) {
        if let Some(status) = rate_limit_status(&answer.headers)
            && let Ok(mut slot) = self.rate_limit.lock()
        {
            *slot = Some(status);
        }
    }

    fn guard_unauthorized(&self, answer: &Answer) -> Result<(), GitError> {
        if answer.status != 401 {
            return Ok(());
        }
        let provider = self.label().to_owned();
        Err(if self.is_authenticated() {
            CredentialsError::Rejected { provider }
        } else {
            CredentialsError::Missing { provider }
        }
        .into())
    }

    fn log(&self, method: &str, url: &str, status: u16, started: Instant) {
        if !self.config.logging_enabled {
            return;
        }
        let channel = self.config.logging_channel.as_deref().unwrap_or("default");
        tracing::debug!(
            target: "git",
            channel,
            provider = self.name.key(),
            method,
            url,
            status,
            duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            "git request"
        );
    }

    /// A read: conditional (`ETag`) when caching is on, retried, throttled, logged.
    pub async fn get(&self, url: &str, query: &Query) -> Result<Answer, GitError> {
        // Boxed: the request future is large, and every provider method awaits it.
        Box::pin(self.get_unboxed(url, query)).await
    }

    async fn get_unboxed(&self, url: &str, query: &Query) -> Result<Answer, GitError> {
        let cache = ConditionalCache::new(self);
        let cache_key = cache.key(&format!("{url}?{}", query.form()), &self.credential_identity());
        let cached = if cache.enabled() {
            cache.get(&cache_key).await?
        } else {
            None
        };
        let mut headers = Vec::new();
        if let Some(entry) = &cached {
            headers.push(("If-None-Match", entry.etag.clone()));
        }
        let wire = query.wire();
        let target = if wire.is_empty() {
            url.to_owned()
        } else {
            format!("{url}?{wire}")
        };
        let pending = self.request(Method::GET, &target, &headers);
        let started = Instant::now();
        let attempts = u32::try_from(i64::from(self.settings().retry_times)).unwrap_or(1);
        let answer = Box::pin(self.throttled(self.attempts(attempts, pending))).await?;
        self.log("GET", url, answer.status, started);
        self.capture_rate_limit(&answer);
        if let Some(entry) = cached
            && answer.status == 304
        {
            return Ok(Answer {
                status: 200,
                headers: answer.headers,
                body: entry.body.into_bytes(),
            });
        }
        self.guard_unauthorized(&answer)?;
        if answer.failed() {
            return Err(answer.into_error());
        }
        if cache.enabled() {
            let etag = answer.header("ETag");
            if !etag.is_empty() {
                cache.put(&cache_key, etag, &answer.text()).await?;
            }
        }
        Ok(answer)
    }

    /// A write: never retried; no body when the payload is empty.
    pub async fn send(&self, method: Method, url: &str, payload: Option<Value>) -> Result<Answer, GitError> {
        Box::pin(self.send_unboxed(method, url, payload)).await
    }

    async fn send_unboxed(&self, method: Method, url: &str, payload: Option<Value>) -> Result<Answer, GitError> {
        let mut pending = self.request(method.clone(), url, &[]);
        if let Some(payload) = payload.filter(|payload| !is_empty_payload(payload)) {
            // Byte-identical to the PHP twin's body (Guzzle's `json_encode`: `\/`, `\uXXXX`).
            pending = pending.body(crate::support::php_json(&payload), "application/json");
        }
        let started = Instant::now();
        let answer = Box::pin(self.throttled(self.attempts(1, pending))).await?;
        self.log(method.as_str(), url, answer.status, started);
        self.capture_rate_limit(&answer);
        self.guard_unauthorized(&answer)?;
        if answer.failed() {
            return Err(answer.into_error());
        }
        Ok(answer)
    }

    /// One page: `page`/`per_page` parameters, items mapped, `hasMore` from the `Link` header or a
    /// full page.
    pub async fn paginate<T>(
        &self,
        url: &str,
        query: Query,
        page: u32,
        per_page: u32,
        items_key: Option<&str>,
        map: impl Fn(&Value) -> Result<T, GitError>,
    ) -> Result<Page<T>, GitError> {
        let per_page = page_size(i64::from(per_page))?;
        let answer = self.get(url, &self.page_parameters(query, page, per_page)).await?;
        let body = answer.json();
        let raw = match items_key {
            Some(key) => body.get(key).cloned().unwrap_or(Value::Null),
            None => body,
        };
        let items = list(&raw).iter().map(&map).collect::<Result<Vec<_>, _>>()?;
        let has_more = self.has_more_pages(&answer, items.len(), per_page);
        Ok(Page {
            items,
            per_page,
            page,
            has_more,
            next_cursor: None,
            total: None,
        })
    }

    /// Pages 1…`max_pages`, stopping at the last.
    pub async fn collect_pages<T>(
        &self,
        url: &str,
        query: &Query,
        per_page: u32,
        max_pages: u32,
        items_key: Option<&str>,
        map: impl Fn(&Value) -> Result<T, GitError>,
    ) -> Result<Vec<T>, GitError> {
        let mut items = Vec::new();
        for page in 1..=max_pages.max(1) {
            let result = self
                .paginate(url, query.clone(), page, per_page, items_key, &map)
                .await?;
            let more = result.has_more;
            items.extend(result.items);
            if !more {
                break;
            }
        }
        Ok(items)
    }

    /// The page parameters: `page` + `per_page` (Bitbucket: `pagelen`).
    pub fn page_parameters(&self, query: Query, page: u32, per_page: u32) -> Query {
        let key = if self.name == ProviderName::Bitbucket {
            "pagelen"
        } else {
            "per_page"
        };
        query.with("page", page).with(key, per_page)
    }

    /// Whether another page follows, by each provider's signal.
    pub fn has_more_pages(&self, answer: &Answer, count: usize, per_page: u32) -> bool {
        match self.name {
            ProviderName::Github => has_more_pages(answer, count, per_page),
            ProviderName::Gitlab => {
                if !answer.header("X-Next-Page").is_empty() {
                    true
                } else if answer.header("X-Page").is_empty() {
                    count >= usize::try_from(per_page).unwrap_or(usize::MAX)
                } else {
                    false
                }
            }
            ProviderName::Bitbucket => answer.json().get("next").is_some_and(Value::is_string),
        }
    }

    /// Runs one chunk of a batch concurrently: rate-limited keys fail softly.
    pub async fn pool(
        &self,
        specs: Vec<(String, String, Query)>,
    ) -> Result<Vec<(String, Result<Answer, crate::data::BatchError>)>, GitError> {
        Box::pin(self.pool_unboxed(specs)).await
    }

    async fn pool_unboxed(
        &self,
        specs: Vec<(String, String, Query)>,
    ) -> Result<Vec<(String, Result<Answer, crate::data::BatchError>)>, GitError> {
        use crate::data::BatchError;
        let concurrency = usize::try_from(i64::from(self.config.batch_concurrency))
            .unwrap_or(25)
            .max(1);
        let mut outcomes = Vec::with_capacity(specs.len());
        let attempts = u32::try_from(i64::from(self.settings().retry_times)).unwrap_or(1);
        for chunk in specs.chunks(concurrency) {
            let limiter = self.rate_limiter().await?;
            let mut allowed = Vec::new();
            let mut throttled_keys = Vec::new();
            for (key, url, query) in chunk {
                if !throttled_keys.is_empty() {
                    throttled_keys.push(key.clone());
                    continue;
                }
                if let Some(limiter) = &limiter {
                    if limiter
                        .too_many_attempts()
                        .await
                        .map_err(|error| self.rate_limit_error(error))?
                    {
                        throttled_keys.push(key.clone());
                        continue;
                    }
                    limiter
                        .handle(async {})
                        .await
                        .map_err(|error| self.rate_limit_error(error))?;
                }
                allowed.push((key.clone(), url.clone(), query.clone()));
            }
            // A credential that can't give a token fails the whole batch, before anything is
            // sent; each request then reads the token again as it goes out.
            if !allowed.is_empty() {
                self.access_token().await?;
            }
            let mut requests = Vec::with_capacity(allowed.len());
            for (key, url, query) in allowed {
                let wire = query.form();
                let target = if wire.is_empty() { url } else { format!("{url}?{wire}") };
                requests.push((key, self.request(Method::GET, &target, &[])));
            }
            let answers = futures_util::stream::iter(
                requests
                    .into_iter()
                    .map(|(key, pending)| async move { (key, self.attempts(attempts, pending).await) }),
            )
            .buffered(concurrency)
            .collect::<Vec<_>>()
            .await;
            let mut last_successful = None;
            for (key, answer) in answers {
                let outcome = match answer {
                    Err(error) => Err(BatchError {
                        key: key.clone(),
                        status: None,
                        message: error.to_string(),
                    }),
                    Ok(answer) if answer.failed() => Err(BatchError {
                        key: key.clone(),
                        status: Some(answer.status),
                        message: "request failed".to_owned(),
                    }),
                    Ok(answer) => {
                        last_successful = Some(answer.clone());
                        Ok(answer)
                    }
                };
                outcomes.push((key, outcome));
            }
            if let Some(answer) = last_successful {
                self.capture_rate_limit(&answer);
            }
            for key in throttled_keys {
                outcomes.push((
                    key.clone(),
                    Err(BatchError {
                        key,
                        status: None,
                        message: "rate limited".to_owned(),
                    }),
                ));
            }
        }
        Ok(outcomes)
    }
}

/// Whether a payload is PHP's empty array.
fn is_empty_payload(payload: &Value) -> bool {
    match payload {
        Value::Object(map) => map.is_empty(),
        Value::Array(list) => list.is_empty(),
        Value::Null => true,
        _ => false,
    }
}

/// Sends `pending` and reads the whole answer within `timeout` (0: none), at most
/// [`MAX_BODY_BYTES`]. The timeout also replaces the HTTP client's own (30 s by default), so a
/// `{P}_TIMEOUT` above it, or 0, holds. Outside an application it is
/// [`GitError::NoApplication`], never a panic.
pub(crate) async fn read(pending: client::PendingRequest, timeout: Duration) -> Result<Answer, GitError> {
    if Context::current().is_none() {
        return Err(GitError::NoApplication);
    }
    let pending = pending.timeout(timeout);
    let work = async move {
        let streamed = pending.stream().await.map_err(|error| connection(&error))?;
        let status = streamed.status().as_u16();
        let headers = streamed.headers().clone();
        let mut body = Vec::new();
        let mut chunks = streamed.chunks();
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk.map_err(|error| connection(&error))?;
            if body.len() + chunk.len() > MAX_BODY_BYTES {
                return Err(GitError::ResponseTooLarge { limit: MAX_BODY_BYTES });
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Answer { status, headers, body })
    };
    if timeout.is_zero() {
        work.await
    } else {
        tokio::time::timeout(timeout, work)
            .await
            .map_err(|_| GitError::Connection(format!("The request timed out after {} seconds.", timeout.as_secs())))?
    }
}

fn connection(error: &client::Error) -> GitError {
    GitError::Connection(error.to_string())
}

/// The items of a JSON list (anything else: none).
pub(crate) fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// The bounded page size: at least 1, at most 100.
pub(crate) fn page_size(per_page: i64) -> Result<u32, GitError> {
    if per_page < 1 {
        return Err(GitError::invalid_argument(format!(
            "Results per page must be at least 1; got [{per_page}]."
        )));
    }
    Ok(u32::try_from(per_page.min(i64::from(MAX_PER_PAGE))).unwrap_or(MAX_PER_PAGE))
}

static NEXT_LINK: std::sync::LazyLock<Option<Regex>> =
    std::sync::LazyLock::new(|| Regex::new(r#"(?i)<([^>]*)>\s*;[^,]*\brel="?next"?"#).ok());

/// Whether another page follows: the `Link` header's `rel="next"`, or a full page.
pub(crate) fn has_more_pages(answer: &Answer, count: usize, per_page: u32) -> bool {
    let link = answer.header("Link");
    if !link.is_empty() {
        return NEXT_LINK.as_ref().is_some_and(|pattern| pattern.is_match(link));
    }
    count >= usize::try_from(per_page).unwrap_or(usize::MAX)
}

/// The query of the `Link` header's next page.
pub(crate) fn next_link_query(answer: &Answer) -> Vec<(String, String)> {
    let link = answer.header("Link");
    for part in link.split(',') {
        if let Some(captures) = NEXT_LINK.as_ref().and_then(|pattern| pattern.captures(part))
            && let Some(target) = captures.get(1)
        {
            let query = target.as_str().split_once('?').map_or_default(|(_, query)| query);
            let query = query.split('#').next().unwrap_or_default();
            return url::form_urlencoded::parse(query.as_bytes()).into_owned().collect();
        }
    }
    Vec::new()
}

/// The rate limit an answer's headers report (GitHub and Bitbucket: `X-RateLimit-*`, GitLab:
/// `RateLimit-*`).
pub fn rate_limit_status(headers: &HeaderMap) -> Option<RateLimitStatus> {
    let header = |names: [&str; 2]| {
        names.into_iter().find_map(|name| {
            headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        })
    };
    let limit = header(["X-RateLimit-Limit", "RateLimit-Limit"]);
    let remaining = header(["X-RateLimit-Remaining", "RateLimit-Remaining"]);
    if limit.is_none() && remaining.is_none() {
        return None;
    }
    let reset = header(["X-RateLimit-Reset", "RateLimit-Reset"]);
    let used = header(["X-RateLimit-Used", "RateLimit-Used"]);
    let limit = limit.as_deref().map_or(0, php_int);
    let remaining = remaining.as_deref().map_or(0, php_int);
    Some(RateLimitStatus {
        limit,
        remaining,
        used: used.as_deref().map_or_else(|| (limit - remaining).max(0), php_int),
        reset_at: reset.as_deref().map(|reset| from_unix(php_int(reset))),
    })
}

/// PHP's `(int)` cast of a string: its leading integer, 0 when there is none.
pub(crate) fn php_int(value: &str) -> i64 {
    let trimmed = value.trim_start();
    let (sign, digits) = match trimmed.as_bytes().first() {
        Some(b'-') => (-1, &trimmed[1..]),
        Some(b'+') => (1, &trimmed[1..]),
        _ => (1, trimmed),
    };
    let end = digits.bytes().take_while(u8::is_ascii_digit).count();
    digits
        .get(..end)
        .and_then(|digits| digits.parse::<i64>().ok())
        .map_or(0, |number| sign * number)
}

/// The forge's web host of an API URL (`BaseProvider::webUrl`): only a leading `api.` label and a
/// trailing `/api/v3` path are dropped.
pub(crate) fn web_url_of(api: &str) -> String {
    let Ok(parsed) = url::Url::parse(api) else {
        return api.to_owned();
    };
    let Some(host) = parsed.host_str() else {
        return api.to_owned();
    };
    let host = host.strip_prefix("api.").unwrap_or(host);
    let path = parsed.path().trim_end_matches('/');
    let path = path.strip_suffix("/api/v3").unwrap_or(path);
    let port = parsed.port().map_or_default(|port| format!(":{port}"));
    format!("{}://{host}{port}{path}", parsed.scheme())
}

/// The access token of `credentials`, minting or refreshing it when needed.
pub(crate) async fn access_token_for(config: &Arc<GitConfig>, credentials: &Credentials) -> Result<String, GitError> {
    match credentials {
        Credentials::GithubApp(app) => {
            crate::auth::GithubAppJwt::new(&app.app_id, app.private_key.expose())
                .issue()
                .await
        }
        Credentials::GithubAppToken(token) => TokenManager::new(Arc::clone(config)).installation_token(token).await,
        Credentials::OauthToken(token) => TokenManager::new(Arc::clone(config)).oauth_token(token).await,
        other => Ok(other.static_secret().unwrap_or_default().to_owned()),
    }
}

/// The cache store the package uses (`git.cache.store`, or the default).
pub(crate) fn cache_store(config: &GitConfig) -> Result<Repository, GitError> {
    if Context::current().is_none() {
        return Err(GitError::NoApplication);
    }
    let manager = laravel::cache::manager();
    match config.cache_store.as_deref().filter(|store| !store.trim().is_empty()) {
        Some(name) => manager.store(name),
        None => manager.default_store(),
    }
    .map_err(GitError::framework)
}

#[derive(Debug, Serialize, Deserialize)]
struct CachedAnswer {
    etag: String,
    body: String,
}

/// `ETags` replayed with `If-None-Match` (`Http\ConditionalCache`).
struct ConditionalCache<'a> {
    core: &'a Core,
}

impl<'a> ConditionalCache<'a> {
    fn new(core: &'a Core) -> Self {
        Self { core }
    }

    fn enabled(&self) -> bool {
        self.core.config.cache_enabled && Context::current().is_some()
    }

    fn key(&self, url: &str, token: &str) -> String {
        conditional_cache_key(self.core.name, url, token)
    }

    async fn get(&self, key: &str) -> Result<Option<CachedAnswer>, GitError> {
        Ok(cache_store(&self.core.config)?
            .get::<CachedAnswer>(key)
            .await
            .ok()
            .flatten())
    }

    async fn put(&self, key: &str, etag: &str, body: &str) -> Result<(), GitError> {
        let ttl = Duration::from_secs(u64::try_from(i64::from(self.core.config.cache_ttl)).unwrap_or(3600));
        cache_store(&self.core.config)?
            .put(
                key,
                CachedAnswer {
                    etag: etag.to_owned(),
                    body: body.to_owned(),
                },
                ttl,
            )
            .await
            .map_err(GitError::framework)
    }
}

/// The `ETag` cache key of `url` for `token` (the PHP twin's `ConditionalCache::key`).
pub fn conditional_cache_key(provider: ProviderName, url: &str, token: &str) -> String {
    format!("git:cache:{}:{}:{}", provider.key(), sha256(url), sha256(token))
}
