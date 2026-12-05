use laravel::console::{Console, command};

use super::{Target, target};

/// List the repositories the configured credential can reach (a GitHub App: its installation's)
#[command("git:repos")]
pub async fn repos(
    /// The provider: github, gitlab or bitbucket.
    provider: String,
    /// Print the repositories as JSON.
    #[arg(long)]
    json: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let Target::Ready {
        provider, installation, ..
    } = target(&provider, console).await?
    else {
        return Ok(1);
    };
    // An installation token has no user behind it (`/user/repos` answers 403), so a
    // configured GitHub App lists what its installation can reach instead.
    let page = if installation {
        provider.installation_repositories(30).await?
    } else {
        provider.repositories(30).await?
    };
    if json {
        console.line(crate::support::php_json(&serde_json::to_value(&page.items)?));
        return Ok(0);
    }
    console.table(
        ["Name", "Path", "Default branch"],
        page.items.iter().map(|repository| {
            [
                repository.name.clone(),
                repository.path.clone(),
                repository.default_branch.clone(),
            ]
        }),
    );
    Ok(0)
}
