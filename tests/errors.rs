//! `errors.json`: every validation and exception message, word for word.

mod common;

use git_for_rust_laravel::data::{
    BatchError, GithubApp, GithubAppToken, InstallationTokenScope, NewBranch, NewComment, NewFile, NewPullRequest,
    NewRelease, NewRepository, NewReview, NewReviewComment, NewTag, NewWebhook, NewWorkflowDispatch, OauthToken, Owner,
    Repository, UpdatedFile,
};
use git_for_rust_laravel::enums::{ProviderName, ReviewEvent};
use git_for_rust_laravel::{CredentialsError, GitApi, GitConfig, GitError, GitManager, GithubAppJwt, ScopeError};
use laravel::http::client;
use laravel::testing::prelude::*;
use package_toolkit_for_rust_laravel::config::Secret;
use serde_json::{Value, json};

fn outcome<T>(result: Result<T, GitError>) -> Value {
    match result {
        Ok(_) => Value::Null,
        Err(error) => common::error(&error),
    }
}

fn credentials(error: CredentialsError) -> Value {
    common::error(&GitError::from(error))
}

fn scope(error: ScopeError) -> Value {
    common::error(&GitError::from(error))
}

fn text(value: &str) -> String {
    value.to_owned()
}

#[allow(clippy::too_many_lines)]
async fn cases() -> Vec<(&'static str, Value)> {
    let now = laravel::now();
    let manager = GitManager::with_config(GitConfig::current());
    let review_comment = |start: i64| NewReviewComment::new("p", 3, "b").map(|comment| comment.start_line(start));
    vec![
        ("NewBranch empty name", outcome(NewBranch::new(" ", "main"))),
        ("NewBranch empty base", outcome(NewBranch::new("x", ""))),
        ("NewComment empty body", outcome(NewComment::new(1, "\n"))),
        ("NewFile empty path", outcome(NewFile::new("", "c", "m", "b"))),
        ("NewFile empty message", outcome(NewFile::new("p", "c", "", "b"))),
        ("NewFile empty branch", outcome(NewFile::new("p", "c", "m", ""))),
        ("NewPullRequest empty title", outcome(NewPullRequest::new("", "h", "b"))),
        ("NewPullRequest empty head", outcome(NewPullRequest::new("t", "", "b"))),
        ("NewPullRequest empty base", outcome(NewPullRequest::new("t", "h", ""))),
        ("NewRelease empty tag", outcome(NewRelease::new(""))),
        ("NewRepository empty name", outcome(NewRepository::new(""))),
        (
            "NewRepository bad template",
            outcome(NewRepository::new("x").and_then(|repository| repository.template("just-a-name").validate())),
        ),
        (
            "NewRepository template with three parts",
            outcome(NewRepository::new("x").and_then(|repository| repository.template("a/b/c").validate())),
        ),
        (
            "NewRepository default branch without commit",
            outcome(NewRepository::new("x").and_then(|repository| repository.default_branch("trunk").validate())),
        ),
        (
            "NewReview comment without body",
            outcome(NewReview::new(ReviewEvent::Comment, None)),
        ),
        (
            "NewReviewComment empty path",
            outcome(NewReviewComment::new("", 1, "b")),
        ),
        (
            "NewReviewComment empty body",
            outcome(NewReviewComment::new("p", 1, "")),
        ),
        ("NewReviewComment line 0", outcome(NewReviewComment::new("p", 0, "b"))),
        (
            "NewReviewComment start line 0",
            outcome(review_comment(0).and_then(|comment| comment.validate())),
        ),
        (
            "NewReviewComment start after line",
            outcome(review_comment(3).and_then(|comment| comment.validate())),
        ),
        ("NewTag empty name", outcome(NewTag::new("", "r"))),
        ("NewTag empty ref", outcome(NewTag::new("n", ""))),
        ("NewWebhook empty url", outcome(NewWebhook::new(""))),
        (
            "NewWebhook no events",
            outcome(NewWebhook::new("https://x").and_then(|webhook| webhook.events(Vec::<String>::new()).validate())),
        ),
        (
            "NewWorkflowDispatch bad workflow",
            outcome(NewWorkflowDispatch::new("build", "main")),
        ),
        (
            "NewWorkflowDispatch bad ref",
            outcome(NewWorkflowDispatch::new("build.yml", "a b")),
        ),
        (
            "NewWorkflowDispatch positional input",
            outcome(
                NewWorkflowDispatch::new("build.yml", "main").and_then(|data| data.inputs_from_json(&json!(["x"]))),
            ),
        ),
        (
            "NewWorkflowDispatch non-scalar input",
            outcome(
                NewWorkflowDispatch::new("build.yml", "main")
                    .and_then(|data| data.inputs_from_json(&json!({"x": ["y"]}))),
            ),
        ),
        (
            "NewWorkflowDispatch null input",
            outcome(
                NewWorkflowDispatch::new("build.yml", "main")
                    .and_then(|data| data.inputs_from_json(&json!({"x": null}))),
            ),
        ),
        (
            "UpdatedFile empty sha",
            outcome(UpdatedFile::new("p", "c", "m", "b", "")),
        ),
        (
            "UpdatedFile empty path",
            outcome(UpdatedFile::new("", "c", "m", "b", "s")),
        ),
        ("GithubApp non-numeric app id", outcome(GithubApp::new("abc", "k"))),
        (
            "GithubAppToken non-numeric installation id",
            outcome(GithubAppToken::new("1", "x2", "k")),
        ),
        (
            "GithubAppToken empty app id",
            outcome(GithubAppToken::new("", "2", "k")),
        ),
        (
            "InstallationTokenScope non-numeric repository id",
            outcome(InstallationTokenScope::new(
                ["web"],
                Vec::<String>::new(),
                Vec::<(String, String)>::new(),
            )),
        ),
        (
            "GithubAppJwt unreadable key",
            outcome(GithubAppJwt::new("1", "not a key").issue().await),
        ),
        (
            "OauthToken without client id",
            outcome(OauthToken::for_provider(ProviderName::Github, "a", "r")),
        ),
        ("githubApp without app id", outcome(manager.github_app(None))),
        (
            "FeatureNotSupported for",
            common::error(&GitError::FeatureNotSupported {
                feature: text("compare"),
                provider: text("Bitbucket"),
            }),
        ),
        (
            "FeatureNotSupported commitFilters",
            common::error(&GitError::UnsupportedCommitFilters {
                filters: vec![text("since"), text("until")],
                provider: text("Bitbucket"),
                supported: text("a branch and a path"),
            }),
        ),
        (
            "InvalidCredentials missing",
            credentials(CredentialsError::Missing {
                provider: text("GitHub"),
            }),
        ),
        (
            "InvalidCredentials rejected",
            credentials(CredentialsError::Rejected {
                provider: text("GitHub"),
            }),
        ),
        (
            "InvalidCredentials refreshTokenRejected",
            credentials(CredentialsError::RefreshTokenRejected {
                provider: text("gitlab.com"),
            }),
        ),
        (
            "InvalidCredentials invalidKey default",
            credentials(CredentialsError::InvalidKey {
                reason: text("The supplied private key could not be read."),
            }),
        ),
        (
            "InvalidCredentials invalidKey reason",
            credentials(CredentialsError::InvalidKey {
                reason: text("signing failed."),
            }),
        ),
        (
            "InvalidCredentials installationUnavailable",
            credentials(CredentialsError::InstallationUnavailable {
                installation_id: text("22"),
                reason: text("gone."),
            }),
        ),
        (
            "InvalidCredentials invalidRepositorySelector",
            credentials(CredentialsError::InvalidRepositorySelector { id: text("web") }),
        ),
        (
            "InvalidCredentials invalidAppIdentifier",
            credentials(CredentialsError::InvalidAppIdentifier {
                label: text("app id"),
                value: text("x"),
            }),
        ),
        (
            "InvalidCredentials unscopedInstallationToken",
            credentials(CredentialsError::UnscopedInstallationToken),
        ),
        (
            "InvalidCredentials missingPermission",
            credentials(CredentialsError::MissingPermission {
                provider: text("GitHub"),
                permission: text("administration: write"),
                operation: text("create a repository"),
            }),
        ),
        (
            "InvalidCredentials wrongCredentialType",
            credentials(CredentialsError::WrongCredentialType {
                provider: text("GitHub"),
                required: text("GithubAppToken"),
                given: None,
            }),
        ),
        (
            "InvalidCredentials missingAppConfig",
            credentials(CredentialsError::MissingAppConfig {
                provider: text("github"),
                key: text("slug"),
            }),
        ),
        (
            "InvalidCredentials missingOauthConfig",
            credentials(CredentialsError::MissingOauthConfig {
                provider: text("gitlab"),
                key: text("token_url"),
            }),
        ),
        (
            "InvalidCredentials unsupported",
            credentials(CredentialsError::Unsupported {
                provider: text("GitLab"),
                credentials: text("GithubApp"),
                supported: vec![text("Token"), text("OauthToken")],
            }),
        ),
        ("OutOfScope notAFile", scope(ScopeError::NotAFile(text("src")))),
        ("OutOfScope pullRequestNumber", scope(ScopeError::PullRequestNumber(-1))),
        (
            "OutOfScope foreignRepository",
            outcome(manager.github(None).and_then(|github| {
                github.repo_of(&Repository {
                    provider: ProviderName::Gitlab,
                    id: text("1"),
                    path: text("g/p"),
                    name: text("p"),
                    description: None,
                    default_branch: text("main"),
                    owner: Owner {
                        id: text("1"),
                        name: text("g"),
                        avatar: None,
                        raw: Value::Null,
                    },
                    created_at: now.clone(),
                    last_activity_at: now.clone(),
                    raw: Value::Null,
                    private: None,
                    language: None,
                    web_url: None,
                })
            })),
        ),
        (
            "RateLimitExceeded for",
            common::error(&GitError::RateLimitExceeded {
                provider: text("github"),
                retry_after_seconds: 3,
            }),
        ),
        (
            "BatchRequest",
            common::error(&GitError::Batch {
                errors: ["o/a", "o/b"]
                    .into_iter()
                    .map(|key| BatchError {
                        key: text(key),
                        status: None,
                        message: String::new(),
                    })
                    .collect(),
            }),
        ),
        (
            "derived webhook url while disabled",
            outcome(register(&manager, None).await),
        ),
    ]
}

async fn register(manager: &GitManager, secret: Option<&str>) -> Result<(), GitError> {
    let github = manager.github(Some(git_for_rust_laravel::data::Credentials::token("t")))?;
    github
        .repo("o/r")?
        .webhooks()
        .register(None, &["push"], secret)
        .await
        .map(|_| ())
}

#[laravel::test(app = common::create)]
async fn every_error_reads_as_php(app: Application) -> laravel::Result<()> {
    app.travel_to(common::contract_now());
    let mut actual: Vec<Value> = cases()
        .await
        .into_iter()
        .map(|(case, error)| json!({"case": case, "error": error}))
        .collect();

    let _http = client::fake().with("*", client::response().json(json!([])));
    for (case, configured, passed) in [
        ("derived webhook url without a configured secret", None, None),
        (
            "derived webhook url with another secret",
            Some("configured"),
            Some("other"),
        ),
    ] {
        let mut config = GitConfig::current();
        config.webhooks_enabled = true;
        config.github.webhook_secret = configured.map(Secret::new);
        let manager = GitManager::with_config(config);
        actual.push(json!({"case": case, "error": outcome(register(&manager, passed).await)}));
    }

    assert_eq!(Value::Array(actual), common::golden("errors.json")["errors"]);
    Ok(())
}
