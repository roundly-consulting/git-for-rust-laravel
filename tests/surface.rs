//! The rest of the public surface: features a forge lacks, every repository handle method,
//! the event and data helpers, the error helpers and credential resolution from settings.

mod common;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::TryStreamExt as _;
use git_for_rust_laravel::data::{
    Credentials, NewBranch, NewComment, NewFile, NewPullRequest, NewRelease, NewRepository, NewReview, NewTag,
    NewWebhook, NewWorkflowDispatch, UpdatedFile,
};
use git_for_rust_laravel::enums::{MergeMethod, ProviderName, ReviewEvent};
use git_for_rust_laravel::events::{PullRequestEventReceived, PushReceived};
use git_for_rust_laravel::{GitApi, GitConfig, GitError, GitFake, GitManager, GitProvider, WebhookEvent, git};
use laravel::http::client::{self, Request};
use laravel::testing::prelude::*;
use package_toolkit_for_rust_laravel::config::Secret;
use package_toolkit_for_rust_laravel::retry_after::RetryAfter as _;
use serde_json::{Value, json};

/// The call is refused as unsupported (the feature names, PHP's method names, are pinned by
/// the exchange goldens).
fn unsupported<T: std::fmt::Debug>(result: &Result<T, GitError>, call: &str) {
    assert!(
        matches!(result, Err(GitError::FeatureNotSupported { .. })),
        "{call}: expected FeatureNotSupported, got {result:?}"
    );
}

#[laravel::test(app = common::create)]
async fn bitbucket_answers_every_missing_feature_with_feature_not_supported(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let _http = client::fake().prevent_stray_requests();
    let bitbucket = git().await?.bitbucket(Some(Credentials::token("t")))?;
    let path = "team/repo";
    unsupported(&bitbucket.issues(path, "open", 30).await, "issues");
    unsupported(&bitbucket.issue(path, 1).await, "issue");
    unsupported(&bitbucket.tags(path, 30).await, "tags");
    unsupported(&bitbucket.releases(path, 30).await, "releases");
    unsupported(&bitbucket.release(path, "v1").await, "release");
    unsupported(&bitbucket.contents(path, "a", None).await, "contents");
    unsupported(&bitbucket.compare(path, "a", "b").await, "compare");
    unsupported(&bitbucket.contributors(path, 30).await, "contributors");
    unsupported(&bitbucket.languages(path).await, "languages");
    unsupported(&bitbucket.search_repositories("x", 30).await, "search_repositories");
    unsupported(&bitbucket.activity(path, None, 30, None).await, "activity");
    unsupported(
        &bitbucket
            .dispatch_workflow(path, NewWorkflowDispatch::new("ci.yml", "main")?)
            .await,
        "dispatch_workflow",
    );
    unsupported(&bitbucket.workflow_runs(path, None), "workflow_runs");
    unsupported(&bitbucket.workflow_run(path, "1").await, "workflow_run");
    unsupported(&bitbucket.workflow_jobs(path, "1"), "workflow_jobs");
    unsupported(&bitbucket.cancel_workflow_run(path, "1").await, "cancel_workflow_run");
    unsupported(
        &bitbucket.create_branch(path, NewBranch::new("a", "main")?).await,
        "create_branch",
    );
    unsupported(
        &bitbucket.create_file(path, NewFile::new("a", "x", "m", "main")?).await,
        "create_file",
    );
    unsupported(
        &bitbucket
            .update_file(path, UpdatedFile::new("a", "x", "m", "main", "s")?)
            .await,
        "update_file",
    );
    unsupported(&bitbucket.close_pull_request(path, 1).await, "close_pull_request");
    unsupported(
        &bitbucket.approve_pull_request(path, 1, None).await,
        "approve_pull_request",
    );
    unsupported(
        &bitbucket
            .review_pull_request(path, 1, NewReview::new(ReviewEvent::Approve, None)?)
            .await,
        "review_pull_request",
    );
    unsupported(
        &bitbucket.pull_request_reviews(path, 1, 30, 1).await,
        "pull_request_reviews",
    );
    unsupported(
        &bitbucket
            .merge_pull_request(path, 1, MergeMethod::Merge, None, None, None)
            .await,
        "merge_pull_request",
    );
    unsupported(
        &bitbucket.create_release(path, NewRelease::new("v1")?).await,
        "create_release",
    );
    unsupported(
        &bitbucket.create_tag(path, NewTag::new("v1", "main")?).await,
        "create_tag",
    );
    unsupported(
        &bitbucket.installation_repositories(30).await,
        "installation_repositories",
    );
    unsupported(
        &bitbucket
            .all_installation_repositories(30)
            .try_collect::<Vec<_>>()
            .await,
        "installation_repositories",
    );
    unsupported(&bitbucket.installation("1").await, "installation");
    unsupported(&bitbucket.list_installations(30).await, "installations");
    unsupported(&bitbucket.organization_installation("acme").await, "installation");
    unsupported(&bitbucket.user_installation("jane").await, "installation");
    unsupported(&bitbucket.batch().contents(path, ["a"], None).await, "contentsUrl");
    assert!(!bitbucket.supports_any(&[]));
    assert!(bitbucket.supports_all(&[]));
    assert!(bitbucket.rate_limit().is_none());
    assert_eq!(bitbucket.description(), "Bitbucket Provider");

    let gitlab = git().await?.gitlab(Some(Credentials::token("t")))?;
    unsupported(&gitlab.activity("g/p", None, 30, None).await, "activity");
    unsupported(&gitlab.installation("1").await, "installation");
    unsupported(
        &gitlab
            .merge_pull_request("g/p", 1, MergeMethod::Merge, None, None, None)
            .await,
        "merge_pull_request",
    );
    Ok(())
}

fn path_of(request: &Request) -> String {
    let url = request.url();
    url.split_once("api.github.com")
        .map_or(url, |(_, path)| path)
        .to_owned()
}

#[laravel::test(app = common::create)]
async fn every_repository_handle_method_reaches_its_provider(app: Application) -> laravel::Result<()> {
    app.travel_to(common::contract_now());
    let fake = GitFake::new();
    app.swap_as(Arc::new(fake.clone()) as Arc<dyn GitApi>);
    let provider = fake.fake_for(ProviderName::Github);
    provider.seed_branches(["main".to_owned()]);
    let repo = git().await?.github(Some(Credentials::token("t")))?.repo("o/r")?;
    assert_eq!(repo.path(), "o/r");
    assert_eq!(repo.branches(30).await?.len(), 1);
    assert!(repo.branch("main").await.is_err());
    assert!(repo.commit("abc").await.is_err());
    assert_eq!(repo.pull_requests("open", 30).await?.len(), 0);
    assert_eq!(
        repo.create_pull_request(NewPullRequest::new("T", "h", "main")?)
            .await?
            .title,
        "T"
    );
    assert_eq!(repo.issues("open", 30).await?.len(), 0);
    assert!(repo.issue(1).await.is_err());
    assert_eq!(repo.comment(NewComment::new(1, "hi")?).await?.body, "hi");
    assert_eq!(repo.tags(30).await?.len(), 0);
    assert_eq!(repo.create_tag(NewTag::new("v1", "main")?).await?.name, "v1");
    assert_eq!(repo.releases(30).await?.len(), 0);
    assert!(repo.release("v1").await.is_err());
    assert_eq!(repo.create_release(NewRelease::new("v1")?).await?.tag_name, "v1");
    assert!(repo.contents("a.md", None).await.is_err());
    assert_eq!(
        repo.create_file(NewFile::new("a", "x", "Add", "main")?).await?.message,
        "Add"
    );
    assert_eq!(
        repo.update_file(UpdatedFile::new("a", "y", "Edit", "main", "s")?)
            .await?
            .message,
        "Edit"
    );
    assert_eq!(repo.compare("main", "dev").await?.base, "main");
    assert_eq!(repo.contributors(30).await?.len(), 0);
    assert_eq!(repo.activity(Some("main"), 30, None).await?.len(), 0);
    assert_eq!(repo.languages().await?.len(), 0);
    assert_eq!(repo.commits()?.per_page(10)?.filters().branch, None);
    let pull = repo.pull_request(4)?;
    assert_eq!(pull.number(), 4);
    assert_eq!(pull.close().await?.number, 4);
    assert_eq!(
        pull.review(NewReview::new(ReviewEvent::Comment, Some("why".to_owned()))?)
            .await?
            .state,
        "COMMENTED"
    );
    assert_eq!(pull.comment("done").await?.body, "done");
    assert!(repo.pull_request(0).is_err());
    let actions = repo.actions();
    assert_eq!(actions.path(), "o/r");
    assert!(actions.run("1").await.is_err());
    assert_eq!(repo.webhooks().all().await?.len(), 0);
    assert!(
        repo.webhooks()
            .register(Some("https://example.com/h"), &["push"], None)
            .await?
            .active
    );
    assert!(!repo.webhooks().registered("https://example.com/h").await?);
    assert!(!repo.webhooks().delete_by_url("https://example.com/h").await?);
    repo.webhooks().delete("1").await?;
    assert_eq!(
        repo.clone_url("me", &Credentials::token("tok")).await?,
        "https://token:tok@fake/o/r.git"
    );
    let created = git()
        .await?
        .github(Some(Credentials::token("t")))?
        .create_repository(NewRepository::new("x")?)
        .await?;
    assert_eq!(created.default_branch, "");
    let handle = git().await?.github(None)?.repo_of(&created)?;
    assert_eq!(handle.path(), "x");
    let anonymous = git().await?.github(None)?;
    assert!(
        common::message(anonymous.create_webhook("o/r", NewWebhook::new("https://x")?).await)
            .contains("requires authentication")
    );
    fake.assert_sent(ProviderName::Github, "commits");
    Ok(())
}

/// Serves `responses` in order to every request.
fn queue(responses: Vec<Value>) -> impl Fn(&Request) -> client::FakeResponse + Send + Sync + 'static {
    let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
    move |_request: &Request| {
        let next = queue.lock().ok().and_then(|mut queue| queue.pop_front());
        match next {
            Some(Value::Number(status)) => {
                client::response().status(u16::try_from(status.as_u64().unwrap_or(500)).unwrap_or(500))
            }
            Some(body) => client::response().json(body),
            None => client::response().status(404).json(json!({"message": "Not Found"})),
        }
    }
}

fn github(app: &Application) -> GitProvider {
    let _ = app;
    let mut config = GitConfig::current();
    config.github.token = Some(Secret::new("t"));
    config.github.rate_limit_enabled = false;
    config.github.retry_times = package_toolkit_for_rust_laravel::config::Ranged::new(0).unwrap_or_default();
    GitManager::with_config(config)
        .github(None)
        .unwrap_or_else(|error| panic!("{error}"))
}

#[laravel::test(app = common::create)]
async fn review_and_run_helpers_read_their_values(app: Application) -> laravel::Result<()> {
    let _http = client::fake().with(
        "*",
        queue(vec![
            json!([
                {"id": 1, "state": "COMMENTED", "body": "a", "user": {"login": "x"}, "submitted_at": "2024-01-01T00:00:00Z"},
                {"id": 2, "state": "APPROVED", "body": null, "submitted_at": "2024-02-01T00:00:00Z"},
                {"id": 3, "state": "PENDING", "body": null, "submitted_at": null},
            ]),
            json!([
                {"id": 10, "body": "nit", "path": "a.php", "line": 3, "side": "RIGHT", "pull_request_review_id": 1},
                {"id": 11, "body": "old", "path": "a.php", "line": null, "pull_request_review_id": 2},
            ]),
            json!({"id": 5, "name": "Build", "head_branch": "main", "head_sha": "abc", "path": ".github/workflows/ci.yml",
                   "display_title": "Build", "run_number": 3, "run_attempt": 1, "event": "push", "status": "completed",
                   "conclusion": "cancelled", "workflow_id": 9, "created_at": "2024-01-01T00:00:00Z",
                   "updated_at": "2024-01-01T00:00:00Z"}),
            json!({"total_count": 1, "jobs": [{"id": 7, "run_id": 5, "name": "test", "status": "completed",
                   "conclusion": "success", "head_sha": "abc", "run_attempt": 1, "labels": ["ubuntu"],
                   "steps": [{"number": 1, "name": "checkout", "status": "completed", "conclusion": "success"}]}]}),
        ]),
    );
    let github = github(&app);
    let reviews = github.pull_request_reviews("o/r", 7, 100, 1).await?;
    assert_eq!(reviews.latest().map(|review| review.id.as_str()), Some("2"));
    assert_eq!(reviews.comments_for("1").len(), 1);
    assert!(reviews.comments_for("2").iter().all(|comment| comment.is_outdated()));
    assert!(!reviews.is_empty());

    let run = github.workflow_run("o/r", "5").await?;
    assert!(run.was_cancelled() && !run.succeeded() && !run.is_active());
    let jobs = github.workflow_jobs("o/r", "5")?.all_attempts()?.get(1).await?;
    let job = jobs.first().cloned().unwrap_or_else(|| panic!("a job"));
    assert!(job.succeeded());
    assert_eq!(job.step("checkout").map(|step| step.number), Some(1));
    assert_eq!(jobs.into_items().len(), 1);
    Ok(())
}

#[test]
fn webhook_events_read_their_payload() {
    let push = PushReceived {
        event: WebhookEvent {
            provider: ProviderName::Github,
            r#type: "push".to_owned(),
            payload: json!({
                "ref": "refs/heads/main",
                "pusher": {"name": "octocat", "email": "o@example.com"},
                "commits": [],
            }),
        },
    };
    assert_eq!(push.r#ref().as_deref(), Some("refs/heads/main"));
    assert_eq!(push.pusher().map(|author| author.name), Some("octocat".to_owned()));
    assert_eq!(push.commits().map(|commits| commits.len()).ok(), Some(0));
    assert_eq!(push.repository().ok().flatten(), None);
    assert_eq!(push.event.payload()["ref"], "refs/heads/main");

    let pull = PullRequestEventReceived {
        event: WebhookEvent {
            provider: ProviderName::Bitbucket,
            r#type: "pullrequest:updated".to_owned(),
            payload: json!({}),
        },
    };
    assert_eq!(pull.action(), "pullrequest:updated");
    assert_eq!(pull.pull_request().ok().flatten(), None);
    assert_eq!(pull.repository().ok().flatten(), None);
    assert!(pull.event.is_pull_request() && !pull.event.is_push());
}

#[test]
fn errors_carry_status_retry_and_a_short_body() {
    let long = "x".repeat(300);
    let request = GitError::Request {
        status: 500,
        body: long,
        rate_limited: false,
    };
    assert_eq!(request.status(), Some(500));
    let message = request.to_string();
    assert!(message.starts_with("HTTP request returned status code 500:\n"));
    assert!(message.ends_with(" (truncated...)\n"));
    // Laravel's `RequestException::$truncateAt`: the first 120 characters.
    assert_eq!(
        message,
        format!(
            "HTTP request returned status code 500:\n{} (truncated...)\n",
            "x".repeat(120)
        )
    );
    assert_eq!(
        GitError::Request {
            status: 404,
            body: String::new(),
            rate_limited: false
        }
        .to_string(),
        "HTTP request returned status code 404"
    );
    let limited = GitError::RateLimitExceeded {
        provider: "github".to_owned(),
        retry_after_seconds: 3,
    };
    assert_eq!(limited.retry_after(), Some(Duration::from_secs(3)));
    assert_eq!(limited.status(), None);
    assert_eq!(request.retry_after(), None);
    assert_eq!(
        GitError::feature_not_supported("compare", "Bitbucket").to_string(),
        "Feature [compare] is not supported by provider [Bitbucket]."
    );
}

#[test]
fn credentials_resolve_from_settings() -> Result<(), GitError> {
    let mut config = GitConfig::current();
    config.github.token = Some(Secret::new("tok"));
    let manager = GitManager::with_config(config.clone());
    assert!(matches!(
        manager.credentials(ProviderName::Github)?,
        Some(Credentials::Token(_))
    ));
    assert!(manager.github_app(None).is_err());

    config.github.app_id = Some("11".to_owned());
    config.github.app_installation_id = Some("22".to_owned());
    config.github.app_private_key = Some(Secret::new(common::app_key()));
    config.github.url = Some("https://ghe.example.com/api/v3".to_owned());
    let manager = GitManager::with_config(config.clone());
    assert!(matches!(
        manager.credentials(ProviderName::Github)?,
        Some(Credentials::GithubAppToken(token)) if token.installation_id == "22"
    ));
    assert!(manager.github_app(None)?.is_authenticated());
    assert_eq!(manager.capabilities(ProviderName::Bitbucket).len(), 44);

    config.github.app_private_key = None;
    let manager = GitManager::with_config(config);
    assert!(common::message(manager.github_app(None)).contains("has no GitHub App private_key configured"));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn query_helpers_page_and_collect(app: Application) -> laravel::Result<()> {
    let http = client::fake().with(
        "*",
        queue(vec![
            json!([{"sha": "a", "commit": {"message": "m", "author": {"name": "n", "email": "e", "date": "2024-01-01T00:00:00Z"}}}]),
        ]),
    );
    let github = github(&app);
    let query = github
        .commits("o/r")?
        .author("jane")
        .path("src")
        .since_str("2024-01-01T00:00:00Z")
        .until(&laravel::now());
    assert_eq!(query.filters().names(), ["author", "path", "since", "until"]);
    assert_eq!(query.all().await?.len(), 1);
    assert!(
        http.sent()
            .iter()
            .any(|request| path_of(request).contains("author=jane"))
    );
    let runs = github
        .workflow_runs("o/r", Some("ci.yml"))?
        .event("push")
        .actor("jane")
        .head_sha("abc");
    assert_eq!(runs.filters().event.as_deref(), Some("push"));
    Ok(())
}
