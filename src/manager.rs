use std::sync::Arc;

use http::HeaderMap;
use package_toolkit_for_rust_laravel::async_trait;

use crate::actions::{
    MakeProvider, ReceiveWebhook, ResolveAppCredentials, ResolveCredentials, VerifyWebhookSignature, WebhookOutcome,
};
use crate::data::{Credentials, GithubApp};
use crate::enums::{Feature, ProviderName};
use crate::error::GitError;
use crate::providers::GitProvider;
use crate::{GitApi, GitConfig};

/// The package's API: thin methods that run an action each (`GitManager`).
#[derive(Debug, Clone, Default)]
pub struct GitManager {
    config: Option<Arc<GitConfig>>,
}

impl GitManager {
    /// A manager on the running application's settings (read per call).
    pub fn new() -> Self {
        Self::default()
    }

    /// A manager on fixed settings.
    pub fn with_config(config: GitConfig) -> Self {
        Self {
            config: Some(Arc::new(config)),
        }
    }

    pub(crate) fn config(&self) -> Arc<GitConfig> {
        self.config.clone().unwrap_or_else(|| Arc::new(GitConfig::current()))
    }
}

#[async_trait]
impl GitApi for GitManager {
    fn github_app(&self, credentials: Option<GithubApp>) -> Result<GitProvider, GitError> {
        let app = match credentials {
            Some(app) => app,
            None => ResolveAppCredentials::new(self.config()).execute(ProviderName::Github)?,
        };
        self.provider(ProviderName::Github, Some(Credentials::GithubApp(app)))
    }

    fn provider(&self, provider: ProviderName, credentials: Option<Credentials>) -> Result<GitProvider, GitError> {
        MakeProvider::new(self.config()).execute(provider, credentials)
    }

    fn capabilities(&self, provider: ProviderName) -> Vec<(Feature, bool)> {
        MakeProvider::new(self.config()).driver(provider).capabilities()
    }

    fn credentials(&self, provider: ProviderName) -> Result<Option<Credentials>, GitError> {
        ResolveCredentials::new(self.config()).execute(provider)
    }

    fn verify_webhook(&self, provider: ProviderName, headers: &HeaderMap, body: &[u8]) -> bool {
        VerifyWebhookSignature::new(self.config()).execute(provider, headers, body)
    }

    async fn receive_webhook(
        &self,
        provider: &str,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Result<WebhookOutcome, GitError> {
        ReceiveWebhook::new(self.config())
            .execute(provider, headers, body)
            .await
    }
}
