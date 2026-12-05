use std::sync::Arc;

use http::HeaderMap;
use package_toolkit_for_rust_laravel::config::Secret;

use crate::GitConfig;
use crate::enums::ProviderName;
use crate::webhooks::verify_signature;

/// Whether a delivery carries a valid signature under the provider's configured webhook secret
/// (`SignatureVerifier`). Constant-time; without a secret nothing verifies.
#[derive(Debug, Clone)]
pub struct VerifyWebhookSignature {
    config: Arc<GitConfig>,
}

impl VerifyWebhookSignature {
    /// The action on `config`.
    pub fn new(config: Arc<GitConfig>) -> Self {
        Self { config }
    }

    /// Whether `body` with `headers` is a genuine delivery from `provider`.
    pub fn execute(&self, provider: ProviderName, headers: &HeaderMap, body: &[u8]) -> bool {
        let secret = self
            .config
            .provider(provider)
            .webhook_secret
            .as_ref()
            .map(Secret::expose);
        verify_signature(provider, secret, headers, body)
    }
}
