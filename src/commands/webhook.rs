use laravel::console::{Console, command};

use super::{Target, refuse, target};
use crate::error::GitError;

/// Register, list, or delete a repository webhook for a provider
#[command("git:webhook")]
#[allow(clippy::too_many_arguments)]
pub async fn webhook(
    /// The provider: github, gitlab or bitbucket.
    provider: String,
    /// The repository path (`owner/name`).
    repo: String,
    /// The URL deliveries go to; the package's own receiver when left out.
    #[arg(long)]
    url: Option<String>,
    /// The events, comma-separated.
    #[arg(long, default_value = "push")]
    events: String,
    /// The secret deliveries are signed with.
    #[arg(long)]
    secret: Option<String>,
    /// List the repository's webhooks.
    #[arg(long)]
    list: bool,
    /// Delete the webhook with this id.
    #[arg(long)]
    delete: Option<String>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let Target::Ready { provider, .. } = target(&provider, console).await? else {
        return Ok(1);
    };
    let webhooks = match provider.repo(&repo) {
        Ok(handle) => handle.webhooks(),
        Err(error) => return refuse(error, console, |error| matches!(error, GitError::OutOfScope(_))),
    };
    if list {
        let hooks = webhooks.all().await?;
        console.table(
            ["ID", "URL", "Events", "Active"],
            hooks.iter().map(|hook| {
                [
                    hook.id.clone(),
                    hook.url.clone(),
                    hook.events.join(", "),
                    if hook.active { "yes" } else { "no" }.to_owned(),
                ]
            }),
        );
        return Ok(0);
    }
    if let Some(id) = delete.filter(|id| !id.is_empty()) {
        if let Err(error) = webhooks.delete(&id).await {
            return refuse(error, console, |error| matches!(error, GitError::OutOfScope(_)));
        }
        console.info(format!("Deleted webhook [{id}]."));
        return Ok(0);
    }
    let events: Vec<&str> = events
        .split(',')
        .map(str::trim)
        .filter(|event| !event.is_empty())
        .collect();
    let url = url.filter(|url| !url.is_empty());
    let secret = secret.filter(|secret| !secret.is_empty());
    // A refusal (no URL to derive, no verifiable secret, a hook with other events) is the
    // operator's to fix: a line, not an error report.
    match webhooks.register(url.as_deref(), &events, secret.as_deref()).await {
        Ok(hook) => {
            console.info(format!("Webhook [{}] registered at {}.", hook.id, hook.url));
            Ok(0)
        }
        Err(error) => refuse(error, console, |error| matches!(error, GitError::InvalidArgument(_))),
    }
}
