use std::sync::Arc;

use package_toolkit_for_rust_laravel::config::Secret;

use crate::GitConfig;
use crate::data::GithubApp;
use crate::enums::ProviderName;
use crate::error::{CredentialsError, GitError};

/// The configured GitHub App, authenticating as the app itself (`GitManager::appCredentials`).
#[derive(Debug, Clone)]
pub struct ResolveAppCredentials {
    config: Arc<GitConfig>,
}

impl ResolveAppCredentials {
    /// The action on `config`.
    pub fn new(config: Arc<GitConfig>) -> Self {
        Self { config }
    }

    /// The app of `provider`; fails when its id or private key isn't configured.
    pub fn execute(&self, provider: ProviderName) -> Result<GithubApp, GitError> {
        let settings = self.config.provider(provider);
        let filled = |value: Option<&str>| value.filter(|value| !value.trim().is_empty()).map(str::to_owned);
        let missing = |key: &str| -> GitError {
            CredentialsError::MissingAppConfig {
                provider: provider.key().to_owned(),
                key: key.to_owned(),
            }
            .into()
        };
        let app_id = filled(settings.app_id.as_deref()).ok_or_else(|| missing("id"))?;
        let private_key =
            filled(settings.app_private_key.as_ref().map(Secret::expose)).ok_or_else(|| missing("private_key"))?;
        let app = GithubApp::new(app_id, private_key)?;
        Ok(match filled(settings.url.as_deref()) {
            Some(url) => app.api_base_url(url),
            None => app,
        })
    }
}
