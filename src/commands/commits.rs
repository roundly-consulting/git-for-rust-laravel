use laravel::console::{Console, command};

use super::{Target, limit, refuse, target};
use crate::error::GitError;

/// List commits for a repository path
#[command("git:commits")]
pub async fn commits(
    /// The provider: github, gitlab or bitbucket.
    provider: String,
    /// The repository path (`owner/name`).
    path: String,
    /// Only the commits on this branch.
    #[arg(long)]
    branch: Option<String>,
    /// Only the commits after this date.
    #[arg(long)]
    since: Option<String>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let Target::Ready { provider, .. } = target(&provider, console).await? else {
        return Ok(1);
    };
    let query = match provider.repo(&path).and_then(|repository| repository.commits()) {
        Ok(query) => query,
        Err(error) => return refuse(error, console, |error| matches!(error, GitError::OutOfScope(_))),
    };
    let mut query = query;
    if let Some(branch) = branch.filter(|branch| !branch.is_empty()) {
        query = query.branch(branch);
    }
    if let Some(since) = since.filter(|since| !since.is_empty()) {
        query = query.since_str(since);
    }
    let commits = match query.collect(1).await {
        Ok(commits) => commits,
        // Bitbucket can't filter by date: say so instead of failing with an error report.
        Err(error) => {
            return refuse(error, console, |error| {
                matches!(
                    error,
                    GitError::FeatureNotSupported { .. } | GitError::UnsupportedCommitFilters { .. }
                )
            });
        }
    };
    console.table(
        ["SHA", "Author", "Message"],
        commits.iter().map(|commit| {
            [
                commit.sha.chars().take(8).collect::<String>(),
                commit.author.name.clone(),
                limit(&commit.message, 50),
            ]
        }),
    );
    Ok(0)
}
