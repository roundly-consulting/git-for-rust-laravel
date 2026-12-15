//! The `git` settings, read from the PHP twin's environment variables.

use http_client_rate_limits_for_rust_laravel::Timespan;
use laravel::config::{Env, Section};
use laravel::context::Context;
use package_toolkit_for_rust_laravel::config::{Ranged, Secret};

use crate::enums::ProviderName;
use crate::error::GitError;

/// The package's settings. Blank (`KEY=`) means not set; booleans read `true/false`, `1/0`,
/// `on/off`, `yes/no`; an out-of-range number stops the application at boot.
#[derive(Clone, Debug, Section)]
pub struct GitConfig {
    /// GitHub's settings (`GITHUB_*`).
    #[env(with = github_settings, default = ProviderSettings::defaults(ProviderName::Github))]
    pub github: ProviderSettings,

    /// GitLab's settings (`GITLAB_*`).
    #[env(with = gitlab_settings, default = ProviderSettings::defaults(ProviderName::Gitlab))]
    pub gitlab: ProviderSettings,

    /// Bitbucket's settings (`BITBUCKET_*`).
    #[env(with = bitbucket_settings, default = ProviderSettings::defaults(ProviderName::Bitbucket))]
    pub bitbucket: ProviderSettings,

    /// Replay `ETags` with `If-None-Match` and serve a `304` from the cache (`GIT_CACHE_ENABLED`).
    #[env("GIT_CACHE_ENABLED", default = false)]
    pub cache_enabled: bool,

    /// The cache store for `ETags` and minted tokens; unset: the default store (`GIT_CACHE_STORE`).
    #[env("GIT_CACHE_STORE")]
    pub cache_store: Option<String>,

    /// How long a cached answer lives, in seconds (`GIT_CACHE_TTL`).
    #[env("GIT_CACHE_TTL", default = "3600")]
    pub cache_ttl: Ranged<1, { i64::MAX }>,

    /// Log each request's method, URL, status and duration at debug level
    /// (`GIT_LOGGING_ENABLED`). Never a header or a body.
    #[env("GIT_LOGGING_ENABLED", default = false)]
    pub logging_enabled: bool,

    /// The `channel` field of each request log line (target `git`); unset: `default`
    /// (`GIT_LOGGING_CHANNEL`). Laravel Rust has one `tracing` pipeline, so a subscriber filters
    /// on the field rather than PHP's named log channel.
    #[env("GIT_LOGGING_CHANNEL")]
    pub logging_channel: Option<String>,

    /// Mount the webhook receiver (`GIT_WEBHOOKS_ENABLED`).
    #[env("GIT_WEBHOOKS_ENABLED", default = false)]
    pub webhooks_enabled: bool,

    /// The receiver's path below the site root (`GIT_WEBHOOKS_PATH`).
    #[env("GIT_WEBHOOKS_PATH", default = "git/webhooks")]
    pub webhooks_path: String,

    /// The most requests a batch sends at once (`GIT_BATCH_CONCURRENCY`).
    #[env("GIT_BATCH_CONCURRENCY", default = "25")]
    pub batch_concurrency: Ranged<1, 1000>,
}

impl GitConfig {
    /// The running application's settings; the defaults outside one. Never panics.
    pub fn current() -> Self {
        Context::current()
            .and_then(|_| laravel::config().get::<Self>().cloned())
            .unwrap_or_default()
    }

    /// The settings of `provider`.
    pub fn provider(&self, provider: ProviderName) -> &ProviderSettings {
        match provider {
            ProviderName::Github => &self.github,
            ProviderName::Gitlab => &self.gitlab,
            ProviderName::Bitbucket => &self.bitbucket,
        }
    }

    /// The settings of `provider`, to change in code (`with_config`).
    pub fn provider_mut(&mut self, provider: ProviderName) -> &mut ProviderSettings {
        match provider {
            ProviderName::Github => &mut self.github,
            ProviderName::Gitlab => &mut self.gitlab,
            ProviderName::Bitbucket => &mut self.bitbucket,
        }
    }

    /// The webhook receiver's path: trimmed of slashes; blank means `git/webhooks`.
    pub fn webhook_path(&self) -> Result<String, GitError> {
        let raw = if self.webhooks_path.trim().is_empty() {
            "git/webhooks"
        } else {
            self.webhooks_path.as_str()
        };
        let path =
            raw.trim_matches(|character: char| character.is_whitespace() || character == '/' || character == '\0');
        if path.is_empty() {
            return Err(GitError::InvalidConfiguration(format!(
                "Configuration value [git.webhooks.path] must be a path below the site root, ['{}'] given.",
                self.webhooks_path
            )));
        }
        Ok(path.to_owned())
    }
}

/// One provider's settings.
#[derive(Clone, Debug)]
pub struct ProviderSettings {
    /// The API URL; `None`: the provider's public API (`{P}_API_URL`).
    pub url: Option<String>,
    /// The default access token (`{P}_TOKEN`).
    pub token: Option<Secret>,
    /// The webhook signing secret (`{P}_WEBHOOK_SECRET`).
    pub webhook_secret: Option<Secret>,
    /// The request timeout in seconds, 0–3600; 0: none (`{P}_TIMEOUT`).
    pub timeout: Ranged<0, 3600>,
    /// How many times a read is tried, 0–100 (`{P}_RETRY_TIMES`).
    pub retry_times: Ranged<0, 100>,
    /// The wait between tries in milliseconds, 0–600000 (`{P}_RETRY_BACKOFF`).
    pub retry_backoff: Ranged<0, 600_000>,
    /// Pace requests client-side (`{P}_RATELIMIT_ENABLED`).
    pub rate_limit_enabled: bool,
    /// Who shares a budget (`{P}_RATELIMIT_OWNER`).
    pub rate_limit_owner: String,
    /// The budget per window (`{P}_RATELIMIT`).
    pub rate_limit: Ranged<1, { i64::MAX }>,
    /// The window (`{P}_RATELIMIT_TIMESPAN`).
    pub rate_limit_timespan: Timespan,
    /// Back off when the provider says so (`{P}_RATELIMIT_ADAPTIVE`).
    pub rate_limit_adaptive: bool,
    /// The longest wait for a slot in milliseconds (`{P}_RATELIMIT_MAX_WAIT`).
    pub rate_limit_max_wait: Option<u64>,
    /// Random extra wait in milliseconds (`{P}_RATELIMIT_JITTER`).
    pub rate_limit_jitter: Option<u64>,
    /// The `User-Agent` (`GIT_USER_AGENT`, then `APP_NAME`).
    pub user_agent: String,
    /// GitHub's `X-GitHub-Api-Version` (`GITHUB_API_VERSION`); `None` for the others.
    pub api_version: Option<String>,
    /// More headers on every request (code only).
    pub headers: Vec<(String, String)>,
    /// The GitHub App id (`GITHUB_APP_ID`).
    pub app_id: Option<String>,
    /// The GitHub App installation id (`GITHUB_APP_INSTALLATION_ID`).
    pub app_installation_id: Option<String>,
    /// The GitHub App private key, PEM or a path (`GITHUB_APP_PRIVATE_KEY`).
    pub app_private_key: Option<Secret>,
    /// The GitHub App slug, for install URLs (`GITHUB_APP_SLUG`).
    pub app_slug: Option<String>,
    /// The permissions of scoped installation tokens (code only, as in the PHP twin's
    /// `config/git.php`; see `InstallationTokenScope::for_repositories_in`).
    pub app_permissions: Vec<(String, String)>,
    /// The OAuth client id (`{P}_OAUTH_CLIENT_ID`).
    pub oauth_client_id: Option<String>,
    /// The OAuth client secret (`{P}_OAUTH_CLIENT_SECRET`).
    pub oauth_client_secret: Option<Secret>,
    /// The OAuth token endpoint (`{P}_OAUTH_TOKEN_URL`); `None`: on the forge's web host, derived
    /// from `url` (see [`ProviderSettings::resolved_oauth_token_url`]).
    pub oauth_token_url: Option<String>,
}

impl ProviderSettings {
    /// The PHP twin's defaults for `provider`.
    pub fn defaults(provider: ProviderName) -> Self {
        let (rate, timespan) = match provider {
            ProviderName::Github => (5000, Timespan::Hour),
            ProviderName::Gitlab => (10, Timespan::Second),
            ProviderName::Bitbucket => (1000, Timespan::Hour),
        };
        let github = provider == ProviderName::Github;
        Self {
            url: None,
            token: None,
            webhook_secret: None,
            timeout: Ranged::from(10),
            retry_times: Ranged::from(1),
            retry_backoff: Ranged::from(0),
            rate_limit_enabled: true,
            rate_limit_owner: "app".to_owned(),
            rate_limit: Ranged::from(rate),
            rate_limit_timespan: timespan,
            rate_limit_adaptive: true,
            rate_limit_max_wait: None,
            rate_limit_jitter: None,
            user_agent: "GitHttp/1.0".to_owned(),
            api_version: github.then(|| "2022-11-28".to_owned()),
            headers: Vec::new(),
            app_id: None,
            app_installation_id: None,
            app_private_key: None,
            app_slug: None,
            app_permissions: if github {
                vec![
                    ("contents".to_owned(), "write".to_owned()),
                    ("pull_requests".to_owned(), "write".to_owned()),
                    ("metadata".to_owned(), "read".to_owned()),
                ]
            } else {
                Vec::new()
            },
            oauth_client_id: None,
            oauth_client_secret: None,
            oauth_token_url: None,
        }
    }

    /// The OAuth token endpoint: `oauth_token_url` when set, else on the web host of `url` (or the
    /// public forge): GitLab `{web}/oauth/token`, GitHub `{web}/login/oauth/access_token`.
    /// Bitbucket has no default. Deriving it keeps a self-hosted forge's client secret and refresh
    /// token off the public host. The public forge's endpoint counts as unset, as in the PHP twin
    /// (whose published configs still carry it).
    pub fn resolved_oauth_token_url(&self, provider: ProviderName) -> Option<String> {
        let configured = self.oauth_token_url.as_deref().filter(|url| !url.trim().is_empty());
        let suffix = match provider {
            ProviderName::Github => "login/oauth/access_token",
            ProviderName::Gitlab => "oauth/token",
            ProviderName::Bitbucket => return configured.map(str::to_owned),
        };
        let public = format!("{}/{suffix}", crate::http::web_url_of(provider.api_base_url()));
        if let Some(url) = configured.filter(|url| *url != public) {
            return Some(url.to_owned());
        }
        let api = self
            .url
            .as_deref()
            .filter(|url| !url.trim().is_empty())
            .map_or_else(|| provider.api_base_url().to_owned(), |url| url.trim_end_matches('/').to_owned());
        Some(format!("{}/{suffix}", crate::http::web_url_of(&api)))
    }

    /// `provider`'s settings from the environment, over its defaults.
    pub fn from_env(env: &Env, provider: ProviderName) -> Self {
        let defaults = Self::defaults(provider);
        let prefix = provider.key().to_uppercase();
        let key = |suffix: &str| format!("{prefix}_{suffix}");
        let text = |name: &str| env.get::<String>(name).filter(|value| !value.trim().is_empty());
        let secret = |name: &str| text(name).map(Secret::new);
        Self {
            url: text(&key("API_URL")),
            token: secret(&key("TOKEN")),
            webhook_secret: secret(&key("WEBHOOK_SECRET")),
            timeout: env.get(&key("TIMEOUT")).unwrap_or(defaults.timeout),
            retry_times: env.get(&key("RETRY_TIMES")).unwrap_or(defaults.retry_times),
            retry_backoff: env.get(&key("RETRY_BACKOFF")).unwrap_or(defaults.retry_backoff),
            rate_limit_enabled: env
                .get(&key("RATELIMIT_ENABLED"))
                .unwrap_or(defaults.rate_limit_enabled),
            rate_limit_owner: text(&key("RATELIMIT_OWNER")).unwrap_or(defaults.rate_limit_owner),
            rate_limit: env.get(&key("RATELIMIT")).unwrap_or(defaults.rate_limit),
            rate_limit_timespan: env
                .get(&key("RATELIMIT_TIMESPAN"))
                .unwrap_or(defaults.rate_limit_timespan),
            rate_limit_adaptive: env
                .get(&key("RATELIMIT_ADAPTIVE"))
                .unwrap_or(defaults.rate_limit_adaptive),
            rate_limit_max_wait: env.get(&key("RATELIMIT_MAX_WAIT")),
            rate_limit_jitter: env.get(&key("RATELIMIT_JITTER")),
            user_agent: text("GIT_USER_AGENT")
                .or_else(|| text("APP_NAME"))
                .unwrap_or(defaults.user_agent),
            api_version: if provider == ProviderName::Github {
                text("GITHUB_API_VERSION").or(defaults.api_version)
            } else {
                None
            },
            headers: Vec::new(),
            app_id: if provider == ProviderName::Github {
                text("GITHUB_APP_ID")
            } else {
                None
            },
            app_installation_id: if provider == ProviderName::Github {
                text("GITHUB_APP_INSTALLATION_ID")
            } else {
                None
            },
            app_private_key: if provider == ProviderName::Github {
                secret("GITHUB_APP_PRIVATE_KEY")
            } else {
                None
            },
            app_slug: if provider == ProviderName::Github {
                text("GITHUB_APP_SLUG")
            } else {
                None
            },
            app_permissions: defaults.app_permissions,
            oauth_client_id: text(&key("OAUTH_CLIENT_ID")),
            oauth_client_secret: secret(&key("OAUTH_CLIENT_SECRET")),
            oauth_token_url: text(&key("OAUTH_TOKEN_URL")),
        }
    }
}

#[allow(clippy::unnecessary_wraps)]
fn github_settings(env: &Env) -> Option<ProviderSettings> {
    Some(ProviderSettings::from_env(env, ProviderName::Github))
}

#[allow(clippy::unnecessary_wraps)]
fn gitlab_settings(env: &Env) -> Option<ProviderSettings> {
    Some(ProviderSettings::from_env(env, ProviderName::Gitlab))
}

#[allow(clippy::unnecessary_wraps)]
fn bitbucket_settings(env: &Env) -> Option<ProviderSettings> {
    Some(ProviderSettings::from_env(env, ProviderName::Bitbucket))
}
