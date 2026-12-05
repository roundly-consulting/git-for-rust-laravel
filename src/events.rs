//! Events the package dispatches, with the PHP twin's names and payloads.

use laravel::event::Event;
use laravel::time::ZonedDateTime;
use package_toolkit_for_rust_laravel::config::Secret;

use crate::data::{Author, Commit, OauthToken, PullRequest, Repository};
use crate::error::GitError;
use crate::webhooks::WebhookEvent;

/// An OAuth token was refreshed. A rotated refresh token must be persisted by the host: the
/// old one no longer works. Its listeners run at once, as in the PHP twin, even inside a
/// database transaction that later rolls back: the provider has rotated the token either way.
#[derive(Debug, Clone, Event)]
#[event(at_dispatch)]
pub struct OauthTokenRefreshed {
    /// The credential that was refreshed.
    pub credentials: OauthToken,
    /// The new access token.
    pub access_token: Secret,
    /// The refresh token to use next time (rotated, or the one presented).
    pub refresh_token: Secret,
    /// When the new access token expires.
    pub expires_at: ZonedDateTime,
}

impl OauthTokenRefreshed {
    /// Whether the provider rotated the refresh token.
    pub fn rotated(&self) -> bool {
        self.refresh_token != self.credentials.refresh_token
    }
}

/// A verified webhook delivery arrived.
#[derive(Debug, Clone, Event)]
pub struct WebhookReceived {
    /// The delivery.
    pub event: WebhookEvent,
}

/// A verified push delivery arrived.
#[derive(Debug, Clone, Event)]
pub struct PushReceived {
    /// The delivery.
    pub event: WebhookEvent,
}

impl PushReceived {
    /// The pushed commits.
    ///
    /// # Errors
    ///
    /// When a commit lacks a field every commit has.
    pub fn commits(&self) -> Result<Vec<Commit>, GitError> {
        self.event.commits()
    }

    /// The pushed ref.
    pub fn r#ref(&self) -> Option<String> {
        self.event.r#ref()
    }

    /// The repository.
    ///
    /// # Errors
    ///
    /// When it lacks a field every repository has.
    pub fn repository(&self) -> Result<Option<Repository>, GitError> {
        self.event.repository()
    }

    /// Who pushed.
    pub fn pusher(&self) -> Option<Author> {
        self.event.pusher()
    }
}

/// A verified pull (merge) request delivery arrived.
#[derive(Debug, Clone, Event)]
pub struct PullRequestEventReceived {
    /// The delivery.
    pub event: WebhookEvent,
}

impl PullRequestEventReceived {
    /// The pull request.
    ///
    /// # Errors
    ///
    /// When it lacks a field every pull request has.
    pub fn pull_request(&self) -> Result<Option<PullRequest>, GitError> {
        self.event.pull_request()
    }

    /// The event type (`pull_request`, `pullrequest:created`, `Merge Request Hook`).
    pub fn action(&self) -> &str {
        &self.event.r#type
    }

    /// The repository.
    ///
    /// # Errors
    ///
    /// When it lacks a field every repository has.
    pub fn repository(&self) -> Result<Option<Repository>, GitError> {
        self.event.repository()
    }
}
