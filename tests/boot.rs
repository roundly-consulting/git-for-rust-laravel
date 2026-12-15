//! Boot: settings from the environment, the checks that stop a misconfigured app, the helper,
//! and no class name in anything the crate serializes.

mod common;

use git_for_rust_laravel::enums::ProviderName;
use git_for_rust_laravel::{GitConfig, git};
use laravel::testing::prelude::*;

fn configured() -> Application {
    common::create_with(&[
        ("GITHUB_API_URL", "https://ghe.example.com/api/v3"),
        ("GITHUB_TOKEN", "ghp_from_env"),
        ("GITHUB_TIMEOUT", "30"),
        ("GITLAB_RATELIMIT", "50"),
        ("GITLAB_RATELIMIT_TIMESPAN", "minute"),
        ("GIT_CACHE_ENABLED", "true"),
        ("GIT_BATCH_CONCURRENCY", "5"),
        ("GIT_WEBHOOKS_PATH", " /hooks/ "),
        ("GITHUB_APP_ID", " "),
    ])
}

#[laravel::test(app = configured)]
async fn settings_come_from_the_php_twins_environment(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let config = GitConfig::current();
    assert_eq!(config.github.url.as_deref(), Some("https://ghe.example.com/api/v3"));
    assert_eq!(
        config
            .github
            .token
            .as_ref()
            .map(|token| token.expose().to_owned())
            .as_deref(),
        Some("ghp_from_env")
    );
    assert_eq!(config.github.timeout.get(), 30);
    assert_eq!(config.gitlab.rate_limit.get(), 50);
    assert!(config.cache_enabled);
    assert_eq!(config.batch_concurrency.get(), 5);
    assert_eq!(config.webhook_path()?, "hooks");
    // Blank means not set.
    assert_eq!(config.github.app_id, None);
    assert_eq!(config.github.api_version.as_deref(), Some("2022-11-28"));
    assert_eq!(config.gitlab.api_version, None);
    assert!(!format!("{config:?}").contains("ghp_from_env"));

    let github = git().await?.github(None)?;
    assert!(github.is_authenticated());
    assert_eq!(git().await?.credentials(ProviderName::Gitlab)?, None);
    Ok(())
}

#[test]
#[should_panic(expected = "GIT_BATCH_CONCURRENCY")]
fn an_out_of_range_concurrency_stops_the_app() {
    let _ = common::create_with(&[("GIT_BATCH_CONCURRENCY", "0")]);
}

#[test]
#[should_panic(expected = "GITHUB_TIMEOUT")]
fn an_out_of_range_timeout_stops_the_app() {
    let _ = common::create_with(&[("GITHUB_TIMEOUT", "3601")]);
}

#[laravel::test]
async fn a_root_webhook_path_stops_the_boot() {
    let error = common::configure()
        .with_envs([("GIT_WEBHOOKS_ENABLED", "true"), ("GIT_WEBHOOKS_PATH", "///")])
        .create()
        .boot()
        .await
        .expect_err("booting should fail")
        .to_string();
    assert!(
        error.contains("Configuration value [git.webhooks.path] must be a path below the site root, ['///'] given."),
        "{error}"
    );
}

#[test]
fn settings_outside_an_app_are_the_defaults() {
    let config = GitConfig::current();
    assert_eq!(config.webhooks_path, "git/webhooks");
    assert_eq!(config.github.rate_limit.get(), 5000);
    assert_eq!(config.gitlab.rate_limit.get(), 10);
    assert_eq!(config.bitbucket.rate_limit.get(), 1000);
    assert_eq!(
        config
            .gitlab
            .resolved_oauth_token_url(git_for_rust_laravel::enums::ProviderName::Gitlab)
            .as_deref(),
        Some("https://gitlab.com/oauth/token")
    );
}

#[test]
fn nothing_serialized_carries_a_class_name() {
    for name in ["exchanges.json", "webhooks.json", "errors.json"] {
        testing_for_rust_laravel::json::assert_no_class_names(&common::golden(name));
    }
}

#[laravel::test]
async fn pacing_without_the_rate_limits_provider_stops_the_boot() {
    let error = common::configure()
        .with_envs([("GITHUB_RATELIMIT_ENABLED", "true")])
        .create()
        .boot()
        .await
        .expect_err("booting should fail")
        .to_string();
    assert!(error.contains("HttpClientRateLimitsServiceProvider"), "{error}");
}

fn paced() -> Application {
    Application::configure()
        .for_testing(common::DIR)
        .with_providers(|providers| {
            providers.add(http_client_rate_limits_for_rust_laravel::HttpClientRateLimitsServiceProvider);
            providers.add(git_for_rust_laravel::GitServiceProvider);
        })
        .with_envs(common::QUIET)
        .with_envs([
            ("GITHUB_RATELIMIT_ENABLED", "true"),
            ("GITHUB_RATELIMIT", "1"),
            ("GITHUB_RATELIMIT_TIMESPAN", "minute"),
            ("GITHUB_RATELIMIT_MAX_WAIT", "0"),
            ("GITHUB_RATELIMIT_JITTER", "0"),
            ("GITHUB_TOKEN", "t"),
        ])
        .create()
}

#[laravel::test(app = paced)]
async fn a_spent_budget_answers_rate_limit_exceeded(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let _http = laravel::http::client::fake().with(
        "*",
        laravel::http::client::response().json(serde_json::json!({"id": 1, "login": "octocat"})),
    );
    let github = git().await?.github(None)?;
    assert_eq!(github.user().await?.name, "octocat");
    match github.user().await {
        Err(git_for_rust_laravel::GitError::RateLimitExceeded { provider, .. }) => assert_eq!(provider, "github"),
        other => panic!("expected RateLimitExceeded, got {other:?}"),
    }
    Ok(())
}

#[laravel::test(app = paced)]
async fn a_batch_past_the_budget_marks_the_rest_rate_limited(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let _http = laravel::http::client::fake().with(
        "*",
        laravel::http::client::response().json(serde_json::json!({
            "id": 1, "full_name": "o/a", "name": "a", "default_branch": "main", "owner": {"id": 1, "login": "o"},
            "created_at": "2020-01-01T00:00:00Z", "pushed_at": "2020-01-01T00:00:00Z",
        })),
    );
    let result = git()
        .await?
        .github(None)?
        .batch()
        .repositories(["o/a", "o/b", "o/c"])
        .await?;
    assert_eq!(result.len(), 1);
    let failed: Vec<(&str, &str)> = result
        .errors
        .iter()
        .map(|(key, error)| (key.as_str(), error.message.as_str()))
        .collect();
    assert_eq!(failed, [("o/b", "rate limited"), ("o/c", "rate limited")]);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn an_oversized_answer_is_refused(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let _http = laravel::http::client::fake().with(
        "*",
        laravel::http::client::response().body(vec![b' '; 16 * 1024 * 1024 + 1]),
    );
    let github = git()
        .await?
        .github(Some(git_for_rust_laravel::data::Credentials::token("t")))?;
    assert!(matches!(
        github.user().await,
        Err(git_for_rust_laravel::GitError::ResponseTooLarge { .. })
    ));
    Ok(())
}
