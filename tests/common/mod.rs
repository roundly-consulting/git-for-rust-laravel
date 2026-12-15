//! The test application and the PHP twin's contract fixtures.

#![allow(dead_code)]

use git_for_rust_laravel::GitServiceProvider;
use laravel::Application;
use laravel::foundation::ApplicationBuilder;
use laravel::time::Timestamp;
use serde_json::Value;

pub const DIR: &str = env!("CARGO_MANIFEST_DIR");

/// The PHP contract test's settings: its user agent, no tokens, no client-side rate limits.
/// Every credential is blanked (blank means "not set"), so a token exported in the developer's
/// shell never reaches a test.
pub const QUIET: [(&str, &str); 19] = [
    ("GIT_USER_AGENT", "GitContract/1.0"),
    ("GITHUB_RATELIMIT_ENABLED", "false"),
    ("GITLAB_RATELIMIT_ENABLED", "false"),
    ("BITBUCKET_RATELIMIT_ENABLED", "false"),
    ("GITHUB_TOKEN", ""),
    ("GITLAB_TOKEN", ""),
    ("BITBUCKET_TOKEN", ""),
    ("GITHUB_WEBHOOK_SECRET", ""),
    ("GITLAB_WEBHOOK_SECRET", ""),
    ("BITBUCKET_WEBHOOK_SECRET", ""),
    ("GITHUB_APP_ID", ""),
    ("GITHUB_APP_INSTALLATION_ID", ""),
    ("GITHUB_APP_PRIVATE_KEY", ""),
    ("GITHUB_OAUTH_CLIENT_ID", ""),
    ("GITHUB_OAUTH_CLIENT_SECRET", ""),
    ("GITLAB_OAUTH_CLIENT_ID", ""),
    ("GITLAB_OAUTH_CLIENT_SECRET", ""),
    ("BITBUCKET_OAUTH_CLIENT_ID", ""),
    ("BITBUCKET_OAUTH_CLIENT_SECRET", ""),
];

/// The package's test app builder, quiet.
pub fn configure() -> ApplicationBuilder {
    testing_for_rust_laravel::app::configure(DIR, GitServiceProvider).with_envs(QUIET)
}

/// The package's test app, quiet.
pub fn create() -> Application {
    configure().create()
}

/// The test app with extra settings.
pub fn create_with(envs: &[(&str, &str)]) -> Application {
    configure()
        .with_envs(envs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())))
        .create()
}

/// `GIT_CONTRACT_NOW`.
pub fn contract_now() -> Timestamp {
    "2025-06-01T12:00:00Z".parse().unwrap_or_else(|error| panic!("{error}"))
}

/// A contract fixture copied from the PHP twin.
pub fn golden(name: &str) -> Value {
    testing_for_rust_laravel::goldens::json(DIR, &format!("contract/{name}"))
}

/// The RSA key the PHP fixtures were made with.
pub fn app_key() -> String {
    golden("support.json")["app_private_key"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// The error message, or `(no error)`.
pub fn message<T, E: std::fmt::Display>(result: Result<T, E>) -> String {
    match result {
        Ok(_) => "(no error)".to_owned(),
        Err(error) => error.to_string(),
    }
}

/// `gitContractError`: the error's kind and message.
pub fn error(error: &git_for_rust_laravel::GitError) -> Value {
    use git_for_rust_laravel::GitError;
    let kind = match error {
        GitError::FeatureNotSupported { .. } | GitError::UnsupportedCommitFilters { .. } => "feature_not_supported",
        GitError::InvalidCredentials(_) => "invalid_credentials",
        GitError::OutOfScope(_) => "out_of_scope",
        GitError::RateLimitExceeded { .. } => "rate_limit_exceeded",
        GitError::Batch { .. } => "batch",
        GitError::Request { status, .. } => return serde_json::json!({"kind": "request", "status": status}),
        GitError::Connection(_) => "connection",
        GitError::InvalidConfiguration(_) => "invalid_configuration",
        GitError::InvalidArgument(_) => "invalid_argument",
        GitError::UnexpectedValue(_) => "unexpected_value",
        other => return serde_json::json!({"kind": format!("unexpected:{other:?}")}),
    };
    serde_json::json!({"kind": kind, "message": error.to_string()})
}

/// PHP renders an empty payload array as `[]`; the crate keeps an empty object.
pub fn php_empty(value: &Value) -> Value {
    match value {
        Value::Object(map) if map.is_empty() => Value::Array(Vec::new()),
        other => other.clone(),
    }
}
