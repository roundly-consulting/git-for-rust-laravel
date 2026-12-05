//! The `git:*` console commands, the PHP twin's artisan commands.

mod commits;
mod rate_limit;
mod repos;
mod webhook;

use laravel::console::Console;

use crate::data::Credentials;
use crate::enums::ProviderName;
use crate::error::GitError;
use crate::git;
use crate::providers::GitProvider;

/// The authenticated provider a command works on, or the line it fails with.
pub(crate) enum Target {
    /// Ready.
    Ready {
        /// The provider.
        provider: GitProvider,
        /// Whether the configured credential is a GitHub App installation.
        installation: bool,
    },
    /// The command already said why it stops.
    Failed,
}

pub(crate) async fn target(argument: &str, console: &mut Console) -> laravel::Result<Target> {
    let Some(name) = ProviderName::from_key(argument) else {
        console.error("Unknown provider.");
        return Ok(Target::Failed);
    };
    let api = git().await?;
    let provider = api.provider(name, None)?;
    if !provider.is_authenticated() {
        console.error(format!(
            "No credentials for [{}]. Set the provider token in config (e.g. GITHUB_TOKEN).",
            name.label()
        ));
        return Ok(Target::Failed);
    }
    let installation = matches!(api.credentials(name)?, Some(Credentials::GithubAppToken(_)));
    Ok(Target::Ready { provider, installation })
}

/// Prints an operator's error as a line and fails, or passes any other error on.
pub(crate) fn refuse(error: GitError, console: &mut Console, operator: fn(&GitError) -> bool) -> laravel::Result<u8> {
    if operator(&error) {
        console.error(error.to_string());
        return Ok(1);
    }
    Err(error.into())
}

/// PHP's `Str::limit($value, $limit)`: cut to `limit` characters and add `...`.
pub(crate) fn limit(value: &str, limit: usize) -> String {
    if value.chars().count() <= limit {
        return value.to_owned();
    }
    let cut: String = value.chars().take(limit).collect();
    format!("{}...", cut.trim_end())
}
