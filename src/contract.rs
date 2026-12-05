use http::HeaderMap;
use package_toolkit_for_rust_laravel::async_trait;

use crate::actions::WebhookOutcome;
use crate::data::{Credentials, GithubApp};
use crate::enums::{Feature, ProviderName};
use crate::error::GitError;
use crate::providers::GitProvider;

/// Everything the package offers an application (`Facades\Git`): the manager, or [`GitFake`](crate::GitFake)
/// in tests.
#[async_trait]
pub trait GitApi: Send + Sync {
    /// GitHub, with `credentials` or the configured ones.
    fn github(&self, credentials: Option<Credentials>) -> Result<GitProvider, GitError> {
        self.provider(ProviderName::Github, credentials)
    }

    /// GitHub as the configured (or given) GitHub App itself, for installation lookups.
    fn github_app(&self, credentials: Option<GithubApp>) -> Result<GitProvider, GitError>;

    /// GitLab, with `credentials` or the configured ones.
    fn gitlab(&self, credentials: Option<Credentials>) -> Result<GitProvider, GitError> {
        self.provider(ProviderName::Gitlab, credentials)
    }

    /// Bitbucket, with `credentials` or the configured ones.
    fn bitbucket(&self, credentials: Option<Credentials>) -> Result<GitProvider, GitError> {
        self.provider(ProviderName::Bitbucket, credentials)
    }

    /// `provider`, with `credentials` or the configured ones.
    fn provider(&self, provider: ProviderName, credentials: Option<Credentials>) -> Result<GitProvider, GitError>;

    /// Every feature with whether `provider` supports it.
    fn capabilities(&self, provider: ProviderName) -> Vec<(Feature, bool)>;

    /// The configured credential of `provider`: a GitHub App installation, else the token.
    fn credentials(&self, provider: ProviderName) -> Result<Option<Credentials>, GitError>;

    /// Whether a delivery carries a valid signature under the configured webhook secret.
    fn verify_webhook(&self, provider: ProviderName, headers: &HeaderMap, body: &[u8]) -> bool;

    /// Verifies a delivery for the provider key `provider` and dispatches its events.
    async fn receive_webhook(
        &self,
        provider: &str,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Result<WebhookOutcome, GitError>;
}
