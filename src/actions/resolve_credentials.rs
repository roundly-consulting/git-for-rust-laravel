use std::sync::Arc;

use package_toolkit_for_rust_laravel::config::Secret;

use crate::GitConfig;
use crate::data::{Credentials, GithubAppToken};
use crate::enums::ProviderName;
use crate::error::GitError;

/// The credential a provider uses when none is passed (`GitManager::credentials`): a GitHub
/// App installation (app id + installation id + private key), else the configured token, else
/// none.
#[derive(Debug, Clone)]
pub struct ResolveCredentials {
    config: Arc<GitConfig>,
}

impl ResolveCredentials {
    /// The action on `config`.
    pub fn new(config: Arc<GitConfig>) -> Self {
        Self { config }
    }

    /// The configured credential of `provider`.
    pub fn execute(&self, provider: ProviderName) -> Result<Option<Credentials>, GitError> {
        let settings = self.config.provider(provider);
        let filled = |value: Option<&str>| value.filter(|value| !value.trim().is_empty()).map(str::to_owned);
        if let Some(app_id) = filled(settings.app_id.as_deref())
            && let Some(installation_id) = filled(settings.app_installation_id.as_deref())
            && let Some(private_key) = filled(settings.app_private_key.as_ref().map(Secret::expose))
        {
            let mut token = GithubAppToken::new(app_id, installation_id, private_key)?;
            if let Some(url) = filled(settings.url.as_deref()) {
                token = token.api_base_url(url);
            }
            return Ok(Some(Credentials::GithubAppToken(token)));
        }
        Ok(filled(settings.token.as_ref().map(Secret::expose)).map(Credentials::token))
    }
}
