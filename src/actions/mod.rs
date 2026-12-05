//! The package's use cases at manager level. Provider operations live on the
//! [`Provider`](crate::Provider), as in the PHP twin; these build providers, resolve their
//! credentials and receive webhooks.

mod make_provider;
mod receive_webhook;
mod resolve_app_credentials;
mod resolve_credentials;
mod verify_webhook_signature;

pub use make_provider::MakeProvider;
pub use receive_webhook::{ReceiveWebhook, WebhookOutcome};
pub use resolve_app_credentials::ResolveAppCredentials;
pub use resolve_credentials::ResolveCredentials;
pub use verify_webhook_signature::VerifyWebhookSignature;
