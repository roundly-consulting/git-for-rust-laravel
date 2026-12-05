use std::sync::Arc;

use http::HeaderMap;

use super::VerifyWebhookSignature;
use crate::GitConfig;
use crate::enums::ProviderName;
use crate::error::GitError;
use crate::events::{PullRequestEventReceived, PushReceived, WebhookReceived};
use crate::webhooks::{WebhookEvent, event_type, payload};

/// What became of a delivery.
#[derive(Debug, Clone, PartialEq)]
pub enum WebhookOutcome {
    /// The provider segment names no known provider (404).
    UnknownProvider,
    /// The signature is missing or wrong (403).
    InvalidSignature,
    /// Verified; the events were dispatched.
    Received(WebhookEvent),
}

/// Verifies a delivery and dispatches `WebhookReceived`, then `PushReceived` or
/// `PullRequestEventReceived` (`WebhookController`).
#[derive(Debug, Clone)]
pub struct ReceiveWebhook {
    verify: VerifyWebhookSignature,
}

impl ReceiveWebhook {
    /// The action on `config`.
    pub fn new(config: Arc<GitConfig>) -> Self {
        Self {
            verify: VerifyWebhookSignature::new(config),
        }
    }

    /// Handles a delivery for the provider key `provider`.
    ///
    /// # Errors
    ///
    /// [`GitError::NoApplication`] outside a running application, or a listener's error.
    pub async fn execute(&self, provider: &str, headers: &HeaderMap, body: &[u8]) -> Result<WebhookOutcome, GitError> {
        let Some(name) = ProviderName::from_key(provider) else {
            return Ok(WebhookOutcome::UnknownProvider);
        };
        if !self.verify.execute(name, headers, body) {
            return Ok(WebhookOutcome::InvalidSignature);
        }
        // Dispatching needs the application; outside one it is an error, never a panic.
        if laravel::context::Context::current().is_none() {
            return Err(GitError::NoApplication);
        }
        let event = WebhookEvent {
            provider: name,
            r#type: event_type(name, headers),
            payload: payload(headers, body),
        };
        WebhookReceived { event: event.clone() }
            .dispatch()
            .await
            .map_err(GitError::framework)?;
        if event.is_push() {
            PushReceived { event: event.clone() }
                .dispatch()
                .await
                .map_err(GitError::framework)?;
        }
        if event.is_pull_request() {
            PullRequestEventReceived { event: event.clone() }
                .dispatch()
                .await
                .map_err(GitError::framework)?;
        }
        Ok(WebhookOutcome::Received(event))
    }
}
