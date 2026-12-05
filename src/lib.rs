//! Git for Laravel Rust: one API for GitHub, GitLab and Bitbucket.
//!
//! The public API comes in three layers that run the same code:
//!
//! - [`git()`]: the facade stand-in, resolving the [`GitApi`] contract from the container (a
//!   test swaps in [`GitFake`]);
//! - [`GitManager`]: the contract's implementation, for dependency injection;
//! - [`actions`]: the use cases themselves.
//!
//! Register [`GitServiceProvider`] with the rate-limits provider (requests are paced by default):
//!
//! ```ignore
//! Application::configure().with_providers(|providers| {
//!     providers.add(http_client_rate_limits_for_rust_laravel::HttpClientRateLimitsServiceProvider);
//!     providers.add(git_for_rust_laravel::GitServiceProvider);
//! });
//! ```

use laravel::container::Inject;

pub mod actions;
mod auth;
mod batch;
mod commands;
mod config;
mod contract;
pub mod data;
pub mod enums;
mod error;
pub mod events;
mod fake;
mod handles;
mod http;
mod manager;
mod mapping;
mod provider;
mod providers;
mod query;
mod support;
pub mod webhooks;

pub use auth::GithubAppJwt;
pub use batch::Batch;
pub use config::{GitConfig, ProviderSettings};
pub use contract::GitApi;
/// Re-exported for the enums' `label()` and `options()`, so hosts need no enums line.
pub use enums_for_rust_laravel::Helpers;
pub use error::{CredentialsError, GitError, ScopeError};
pub use fake::{Argument, GitFake, ProviderFake, RecordedCall};
pub use handles::{ActionsHandle, InstallationsHandle, PullRequestHandle, RepositoryHandle};
pub use http::{conditional_cache_key, rate_limit_status};
pub use manager::GitManager;
pub use provider::GitServiceProvider;
pub use providers::{Bitbucket, GitProvider, Github, Gitlab, PageStream, Provider};
pub use query::{
    CommitFilters, CommitQuery, Query, RunStatus, WorkflowJobFilters, WorkflowJobQuery, WorkflowRunFilters,
    WorkflowRunQuery,
};
pub use webhooks::{WebhookEvent, Webhooks};

/// The package's API, as registered in the container: the manager, or a fake in tests.
///
/// # Errors
///
/// The toolkit's [`NoApplication`](package_toolkit_for_rust_laravel::app::NoApplication)
/// outside a running application (never a panic), or the container's error when the service
/// provider isn't registered.
pub async fn git() -> laravel::Result<Inject<dyn GitApi>> {
    package_toolkit_for_rust_laravel::app::resolve::<dyn GitApi>().await
}
