use std::sync::Arc;

use super::ResolveCredentials;
use crate::GitConfig;
use crate::data::Credentials;
use crate::enums::ProviderName;
use crate::error::GitError;
use crate::providers::{Bitbucket, GitProvider, Github, Gitlab, Provider};

/// A provider driver, authenticated with `credentials` or the configured credential
/// (`GitManager::provider`).
#[derive(Debug, Clone)]
pub struct MakeProvider {
    config: Arc<GitConfig>,
    credentials: ResolveCredentials,
}

impl MakeProvider {
    /// The action on `config`.
    pub fn new(config: Arc<GitConfig>) -> Self {
        Self {
            credentials: ResolveCredentials::new(Arc::clone(&config)),
            config,
        }
    }

    /// The unauthenticated driver of `provider`.
    pub fn driver(&self, provider: ProviderName) -> Arc<dyn Provider> {
        match provider {
            ProviderName::Github => Arc::new(Github::new(Arc::clone(&self.config))),
            ProviderName::Gitlab => Arc::new(Gitlab::new(Arc::clone(&self.config))),
            ProviderName::Bitbucket => Arc::new(Bitbucket::new(Arc::clone(&self.config))),
        }
    }

    /// The driver of `provider`, authenticated.
    pub fn execute(&self, provider: ProviderName, credentials: Option<Credentials>) -> Result<GitProvider, GitError> {
        let driver = self.driver(provider);
        let credentials = match credentials {
            Some(credentials) => Some(credentials),
            None => self.credentials.execute(provider)?,
        };
        if let Some(credentials) = credentials {
            driver.authenticate(credentials)?;
        }
        Ok(GitProvider::new(driver))
    }
}
