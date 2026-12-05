//! The crate's error.
//!
//! The messages are the PHP twin's exception messages, word for word (pinned by the
//! `errors.json` golden). They are operator-facing, so they stay English. No message ever
//! carries a token, a secret or a private key.

use std::time::Duration;

use package_toolkit_for_rust_laravel::retry_after::RetryAfter;

use crate::data::BatchError;

/// Everything that can go wrong talking to a git host.
#[derive(Debug, thiserror::Error, laravel::errors::Status)]
pub enum GitError {
    /// The provider can't do this (`FeatureNotSupportedException::for`).
    #[error("Feature [{feature}] is not supported by provider [{provider}].")]
    #[status(500)]
    FeatureNotSupported {
        /// The feature, or the method that needs it.
        feature: String,
        /// The provider's label.
        provider: String,
    },

    /// The provider's commits endpoint can't filter by these (`FeatureNotSupportedException::commitFilters`).
    #[error("Provider [{provider}] cannot filter commits by [{}]; its commits endpoint only takes {supported}.", filters.join(", "))]
    #[status(500)]
    UnsupportedCommitFilters {
        /// The filters asked for.
        filters: Vec<String>,
        /// The provider's label.
        provider: String,
        /// What the endpoint takes.
        supported: String,
    },

    /// A credential is missing, refused or unusable (`InvalidCredentialsException`).
    #[error(transparent)]
    #[status(500)]
    InvalidCredentials(#[from] CredentialsError),

    /// An argument names something outside the repository or isn't an identifier
    /// (`OutOfScopeException`).
    #[error(transparent)]
    #[status(500)]
    OutOfScope(#[from] ScopeError),

    /// The client-side rate limit would wait longer than allowed (`RateLimitExceededException`).
    #[error("Rate limit for provider [{provider}] exceeded. Retry in {retry_after_seconds} second(s).")]
    #[status(429)]
    RateLimitExceeded {
        /// The provider's key.
        provider: String,
        /// Seconds until a slot frees up.
        retry_after_seconds: u64,
    },

    /// A batch had failed keys and the caller asked to fail (`BatchRequestException`).
    #[error("Batch request failed for keys: [{}].", errors.iter().map(|error| error.key.as_str()).collect::<Vec<_>>().join(", "))]
    #[status(500)]
    Batch {
        /// Every failed key, in input order.
        errors: Vec<BatchError>,
    },

    /// The provider answered with an error status (Laravel's `RequestException`).
    #[error("HTTP request returned status code {status}{}", summary(body))]
    #[status(500)]
    Request {
        /// The status code.
        status: u16,
        /// The start of the answer's body (at most 64 KiB).
        body: String,
        /// Whether the answer carried rate-limit signal (`Retry-After`, or
        /// `X-RateLimit-Remaining: 0`).
        rate_limited: bool,
    },

    /// No answer arrived: the host is unreachable, TLS failed, or the request timed out.
    #[error("{0}")]
    #[status(503)]
    Connection(String),

    /// The answer was larger than the crate reads into memory.
    #[error("The provider's answer is larger than {limit} bytes.")]
    #[status(502)]
    ResponseTooLarge {
        /// The limit in bytes.
        limit: usize,
    },

    /// A setting holds a value the crate can't use (`InvalidConfigurationException`).
    #[error("{0}")]
    #[status(500)]
    InvalidConfiguration(String),

    /// An argument is invalid (`InvalidArgumentException`).
    #[error("{0}")]
    #[status(500)]
    InvalidArgument(String),

    /// The provider answered, but not with what was asked for (`UnexpectedValueException`).
    #[error("{0}")]
    #[status(502)]
    UnexpectedValue(String),

    /// The provider's answer doesn't have the shape the crate reads (PHP would fail with a type
    /// error here; the crate never panics on a provider's answer).
    #[error("The provider's answer is not what the crate expected: {0}")]
    #[status(502)]
    UnexpectedResponse(String),

    /// The crate's API ran outside a Laravel application (no container, config or cache).
    #[error("The git API needs a running Laravel application.")]
    #[status(500)]
    NoApplication,

    /// The rate limits crate failed (its store, or its provider isn't registered).
    #[error(transparent)]
    #[status(500)]
    RateLimits(#[from] http_client_rate_limits_for_rust_laravel::RateLimitError),

    /// A fake read found nothing seeded (`ProviderFake`'s `RuntimeException`): the message names
    /// the seeder to call.
    #[error("No {what} seeded on the [{provider}] fake. Call {seeder} before the code under test runs.")]
    #[status(500)]
    NotSeeded {
        /// What was read.
        what: String,
        /// The provider label.
        provider: String,
        /// The seeder to call.
        seeder: String,
    },

    /// The cache or another framework service failed.
    #[error("{0}")]
    #[status(500)]
    Framework(String),
}

fn summary(body: &str) -> String {
    if body.is_empty() {
        return String::new();
    }
    // Laravel's `RequestException::$truncateAt`.
    let short: String = body.chars().take(120).collect();
    let ellipsis = if short.len() < body.len() {
        " (truncated...)"
    } else {
        ""
    };
    format!(":\n{short}{ellipsis}\n")
}

impl GitError {
    /// `FeatureNotSupportedException::for($feature, $provider)`.
    pub fn feature_not_supported(feature: impl Into<String>, provider: impl Into<String>) -> Self {
        Self::FeatureNotSupported {
            feature: feature.into(),
            provider: provider.into(),
        }
    }

    /// An invalid argument with the PHP twin's message.
    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::InvalidArgument(message.into())
    }

    /// The HTTP status of a [`Request`](Self::Request) error.
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Request { status, .. } => Some(*status),
            _ => None,
        }
    }

    pub(crate) fn framework(error: impl std::fmt::Display) -> Self {
        Self::Framework(error.to_string())
    }

    pub(crate) fn unexpected(what: impl Into<String>) -> Self {
        Self::UnexpectedResponse(what.into())
    }
}

impl RetryAfter for GitError {
    fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::RateLimitExceeded {
                retry_after_seconds, ..
            } => Some(Duration::from_secs(*retry_after_seconds)),
            _ => None,
        }
    }
}

/// Why a credential can't be used (`InvalidCredentialsException`'s named constructors).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CredentialsError {
    /// No credential, but the operation needs one.
    #[error(
        "Provider [{provider}] requires authentication for this operation. Provide a credential or set the provider token in config."
    )]
    Missing {
        /// The provider's label.
        provider: String,
    },
    /// The provider answered 401.
    #[error("Provider [{provider}] rejected the credential (401): it is invalid, revoked, or expired.")]
    Rejected {
        /// The provider's label, or the token endpoint's host.
        provider: String,
    },
    /// The OAuth token endpoint answered `400 invalid_grant`.
    #[error(
        "Provider [{provider}] refused the refresh token (invalid_grant): it expired, was revoked, or was already used."
    )]
    RefreshTokenRejected {
        /// The token endpoint's host.
        provider: String,
    },
    /// The GitHub App key can't sign, or the token answer was malformed.
    #[error("Invalid GitHub App private key: {reason}")]
    InvalidKey {
        /// Why.
        reason: String,
    },
    /// The installation can't mint a token.
    #[error("GitHub App installation [{installation_id}] cannot issue a token: {reason}")]
    InstallationUnavailable {
        /// The installation id.
        installation_id: String,
        /// Why.
        reason: String,
    },
    /// A repository id in a token scope isn't numeric.
    #[error(
        "A GitHub repository id must be numeric; received [{id}]. Use the `repositories` selector for a name, or the numeric id for `repositoryIds`."
    )]
    InvalidRepositorySelector {
        /// The id given.
        id: String,
    },
    /// An app or installation id isn't numeric.
    #[error("A GitHub App {label} must be numeric; received [{value}].")]
    InvalidAppIdentifier {
        /// `app id` or `installation id`.
        label: String,
        /// The value given.
        value: String,
    },
    /// A token scope names no repository.
    #[error(
        "This installation token scope names no repository, which would mint a token for EVERY repository the installation can reach. Name the repositories, or pass no scope at all when a connection-wide token is genuinely intended."
    )]
    UnscopedInstallationToken,
    /// The app lacks a permission (a 403 without rate-limit signal).
    #[error(
        "The [{provider}] app is not permitted to {operation}. Grant it [{permission}] on the installation — an organization owner approves it — and try again."
    )]
    MissingPermission {
        /// The provider's label.
        provider: String,
        /// The permission to grant.
        permission: String,
        /// What was attempted.
        operation: String,
    },
    /// The operation needs another kind of credential.
    #[error("This [{provider}] operation requires [{required}] credentials, but [{}] was supplied.", given.as_deref().unwrap_or("none"))]
    WrongCredentialType {
        /// The provider's label.
        provider: String,
        /// The kind needed.
        required: String,
        /// The kind given, if any.
        given: Option<String>,
    },
    /// A GitHub App setting is missing.
    #[error("Provider [{provider}] has no GitHub App {key} configured. Set [git.providers.{provider}.app.{key}].")]
    MissingAppConfig {
        /// The provider's key.
        provider: String,
        /// The setting.
        key: String,
    },
    /// An OAuth setting is missing.
    #[error(
        "Provider [{provider}] has no OAuth {key} configured. Set [git.providers.{provider}.oauth.{key}], or pass the value explicitly to OauthToken::for()."
    )]
    MissingOauthConfig {
        /// The provider's key.
        provider: String,
        /// The setting.
        key: String,
    },
    /// The provider doesn't take this kind of credential.
    #[error("Authentication with [{credentials}] is not supported by provider [{provider}]. Supported authentication methods are [{}].", supported.join(", "))]
    Unsupported {
        /// The provider's label.
        provider: String,
        /// The kind given.
        credentials: String,
        /// The kinds the provider takes.
        supported: Vec<String>,
    },
}

/// Why an argument is out of scope (`OutOfScopeException`'s named constructors).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScopeError {
    /// Not an `owner/name` repository path.
    #[error(
        "[{0}] is not a repository path: expected slash-separated segments (owner/name) with no empty, '.' or '..' segment and no '?', '#', '\\' or whitespace."
    )]
    RepositoryPath(String),
    /// Not a file path inside the repository.
    #[error(
        "[{0}] is not a file path inside the repository: it must be non-empty, with no empty, '.' or '..' segment and no '\\' or NUL."
    )]
    FilePath(String),
    /// A directory where one file was asked for.
    #[error("[{0}] is a directory, not a file: contents() reads one file.")]
    NotAFile(String),
    /// Not a valid identifier of its kind.
    #[error("[{value}] is not a valid {label}.")]
    Identifier {
        /// What kind of identifier.
        label: String,
        /// The value given.
        value: String,
    },
    /// A pull request number below 1.
    #[error("Pull request numbers start at 1; got [{0}].")]
    PullRequestNumber(i64),
    /// A repository of another provider.
    #[error("The repository [{path}] belongs to {owner}, not to this {handle} provider.")]
    ForeignRepository {
        /// The repository's path.
        path: String,
        /// The label of the provider it belongs to.
        owner: String,
        /// The label of this provider.
        handle: String,
    },
}

impl ScopeError {
    pub(crate) fn identifier(label: &str, value: &str) -> Self {
        Self::Identifier {
            label: label.to_owned(),
            value: value.to_owned(),
        }
    }
}
