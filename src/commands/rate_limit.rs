use laravel::console::{Console, command};

use super::{Target, target};

/// Show the current rate-limit status for a provider
#[command("git:rate-limit")]
pub async fn rate_limit(
    /// The provider: github, gitlab or bitbucket.
    provider: String,
    console: &mut Console,
) -> laravel::Result<u8> {
    let Target::Ready {
        provider, installation, ..
    } = target(&provider, console).await?
    else {
        return Ok(1);
    };
    // Any authenticated read carries the rate-limit headers. An installation token can't read
    // `/user` (403), so a configured GitHub App asks its installation.
    if installation {
        provider.installation_repositories(1).await?;
    } else {
        provider.user().await?;
    }
    let Some(status) = provider.rate_limit() else {
        console.warn("No rate-limit information available from the last response.");
        return Ok(0);
    };
    console.table(
        ["Limit", "Remaining", "Used", "Resets at"],
        [[
            status.limit.to_string(),
            status.remaining.to_string(),
            status.used.to_string(),
            status
                .reset_at
                .map_or_else(|| "—".to_owned(), |at| at.strftime("%Y-%m-%d %H:%M:%S").to_string()),
        ]],
    );
    Ok(0)
}
