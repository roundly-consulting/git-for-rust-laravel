//! Review fixes: input checked before it is sent, providers that don't share credentials, the
//! request timeout, panics outside an app, OAuth refresh edge cases and webhook routes.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use git_for_rust_laravel::data::{Credentials, InstallationTokenScope, NewRepository, NewWebhook, OauthToken};
use git_for_rust_laravel::events::{OauthTokenRefreshed, PushReceived, WebhookReceived};
use git_for_rust_laravel::{GitApi as _, GitConfig, GitError, GitManager, git};
use laravel::event::{self, Event};
use laravel::http::client::{self, Client};
use laravel::testing::prelude::*;
use serde_json::json;

fn invalid(result: Result<impl std::fmt::Debug, GitError>, message: &str) {
    match result {
        Err(GitError::InvalidArgument(text)) => assert_eq!(text, message),
        other => panic!("expected InvalidArgument({message}), got {other:?}"),
    }
}

#[laravel::test(app = common::create)]
async fn writes_check_struct_built_input_before_sending(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let http = client::fake().with("*/hooks*", json!([])).prevent_stray_requests();
    let github = git().await?.github(Some(Credentials::token("t")))?;
    let repository = NewRepository {
        name: "x".to_owned(),
        default_branch: Some("main".to_owned()),
        ..NewRepository::default()
    };
    invalid(
        github.create_repository(repository).await,
        "A default branch requires an initial commit — set autoInit or template.",
    );
    let hook = NewWebhook {
        url: "https://example.com/h".to_owned(),
        events: Vec::new(),
        secret: None,
        active: true,
    };
    invalid(
        github.create_webhook("o/r", hook).await,
        "Webhook must subscribe to at least one event.",
    );
    invalid(
        github
            .repo("o/r")?
            .webhooks()
            .register(Some("https://example.com/h"), &[], None)
            .await,
        "Webhook must subscribe to at least one event.",
    );
    http.assert_not_sent(|request| request.method() == http::Method::POST);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_fake_checks_struct_built_input_too(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let fake = git_for_rust_laravel::GitFake::new();
    let github = fake.github(Some(Credentials::token("t")))?;
    let repository = NewRepository {
        name: " ".to_owned(),
        ..NewRepository::default()
    };
    invalid(
        github.create_repository(repository).await,
        "Repository name must not be empty.",
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn authenticating_a_clone_leaves_the_original_alone(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let base = git().await?.github(None)?;
    let user = base.clone().authenticated(Credentials::token("user-token"))?;
    assert!(user.is_authenticated());
    assert!(!base.is_authenticated());
    let other = base.clone().authenticated(Credentials::token("other-token"))?;
    assert!(other.is_authenticated() && user.is_authenticated() && !base.is_authenticated());

    let fake = git_for_rust_laravel::GitFake::new();
    let faked = fake.github(None)?;
    let signed_in = faked.clone().authenticated(Credentials::token("t"))?;
    assert!(signed_in.is_authenticated());
    assert!(!faked.is_authenticated());
    Ok(())
}

#[tokio::test]
async fn a_request_outside_an_app_is_an_error_not_a_panic() {
    let outcome = tokio::spawn(async {
        let mut config = GitConfig::default();
        config.github.rate_limit_enabled = false;
        let github = GitManager::with_config(config).github(Some(Credentials::token("t")))?;
        github.repo("o/r")?.languages().await
    })
    .await;
    match outcome {
        Ok(Err(GitError::NoApplication)) => {}
        other => panic!("expected Err(NoApplication), got {other:?}"),
    }
}

/// A server that answers `/repos/o/r/languages` after `delay`.
async fn slow_server(delay: Duration) -> String {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let address = listener.local_addr().unwrap_or_else(|error| panic!("{error}"));
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0_u8; 4096];
                let _ = socket.read(&mut buffer).await;
                tokio::time::sleep(delay).await;
                let body = r#"{"Rust":10}"#;
                let answer = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(answer.as_bytes()).await;
            });
        }
    });
    format!("http://{address}")
}

/// The application's HTTP client gives up after one second; `GITHUB_TIMEOUT` is three.
fn short_client() -> Application {
    common::configure()
        .with_envs([("GITHUB_TIMEOUT", "3"), ("GITHUB_RETRY_TIMES", "0")])
        .with_services(|app| {
            app.instance(Client::new().timeout(1.second()));
        })
        .create()
}

#[laravel::test(app = short_client)]
async fn the_provider_timeout_replaces_the_clients_own(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let url = slow_server(Duration::from_millis(1500)).await;
    let mut config = GitConfig::current();
    config.github.url = Some(url);
    let github = GitManager::with_config(config).github(Some(Credentials::token("t")))?;
    let languages = github.repo("o/r")?.languages().await?;
    assert_eq!(languages.first().map(|(name, _)| name.as_str()), Some("Rust"));
    Ok(())
}

fn refreshing() -> OauthToken {
    OauthToken::new("", "refresh-1", "client", "secret", "https://oauth.example/token")
}

#[laravel::test(app = common::create)]
async fn a_huge_expires_in_caches_the_token_without_overflowing(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let http = client::fake()
        .with(
            "oauth.example/*",
            json!({"access_token": "fresh", "expires_in": 1e30, "refresh_token": "refresh-1"}),
        )
        .with("api.github.com/*", json!({"Rust": 1}))
        .prevent_stray_requests();
    let github = git().await?.github(Some(Credentials::OauthToken(refreshing())))?;
    github.repo("o/r")?.languages().await?;
    github.repo("o/r")?.languages().await?;
    let refreshes = http
        .sent()
        .iter()
        .filter(|request| request.url().contains("oauth.example"))
        .count();
    assert_eq!(refreshes, 1);
    Ok(())
}

type Seen = Arc<Mutex<Vec<String>>>;

fn seen() -> &'static Seen {
    static SEEN: std::sync::OnceLock<Seen> = std::sync::OnceLock::new();
    SEEN.get_or_init(Seen::default)
}

fn listening() -> Application {
    common::configure()
        .with_envs([("DB_CONNECTION", "sqlite"), ("DATABASE_URL", "sqlite::memory:")])
        .with_events(|events, _config| {
            events.listen(async |event: Event<OauthTokenRefreshed>| {
                if let Ok(mut seen) = seen().lock() {
                    seen.push(event.refresh_token.expose().to_owned());
                }
            });
        })
        .create()
}

#[laravel::test(app = listening)]
async fn a_rotated_refresh_token_is_announced_even_when_the_transaction_rolls_back(
    app: Application,
) -> laravel::Result<()> {
    let _ = &app;
    let _http = client::fake()
        .with(
            "oauth.example/*",
            json!({"access_token": "fresh", "expires_in": 3600, "refresh_token": "rotated-in-rollback"}),
        )
        .with("api.github.com/*", json!({"Rust": 1}))
        .prevent_stray_requests();
    let github = git().await?.github(Some(Credentials::OauthToken(refreshing())))?;
    let rolled_back: laravel::Result<()> = laravel::db::transaction(async |_tx| {
        github.repo("o/r")?.languages().await?;
        Err(laravel::Error::msg("roll back"))
    })
    .await;
    assert!(
        rolled_back
            .as_ref()
            .is_err_and(|error| error.to_string() == "roll back"),
        "{rolled_back:?}"
    );
    let announced = seen().lock().map_or_else(|_| Vec::new(), |seen| seen.clone());
    assert!(announced.contains(&"rotated-in-rollback".to_owned()), "{announced:?}");
    Ok(())
}

fn host_mounted() -> Application {
    common::configure()
        .with_envs([("GIT_WEBHOOKS_PATH", "hooks/git"), ("GITLAB_WEBHOOK_SECRET", "s")])
        .with_routing(|routing, config| {
            let config = config.section::<GitConfig>().clone();
            routing.routes(move |route| git_for_rust_laravel::webhooks::routes(route, &config));
        })
        .create()
}

#[laravel::test(app = host_mounted)]
async fn host_mounted_routes_follow_the_configured_path(app: Application) -> laravel::Result<()> {
    let events = event::fake();
    app.post("/hooks/git/gitlab")
        .header("X-Gitlab-Token", "s")
        .header("X-Gitlab-Event", "Push Hook")
        .body("{}")
        .await
        .assert_ok();
    events
        .assert_dispatched::<WebhookReceived>()
        .assert_dispatched::<PushReceived>();
    Ok(())
}

fn overridden_permissions() -> GitConfig {
    let mut config = GitConfig::default();
    config.github.app_permissions = vec![("issues".to_owned(), "write".to_owned())];
    config
}

#[test]
fn a_scope_can_take_its_permissions_from_a_given_config() -> Result<(), GitError> {
    let scope = InstallationTokenScope::for_repositories_in(&overridden_permissions(), ["1"], Vec::<String>::new())?;
    assert_eq!(scope.permissions, vec![("issues".to_owned(), "write".to_owned())]);
    Ok(())
}

#[test]
fn github_push_timestamps_may_be_unix_seconds() -> Result<(), GitError> {
    let event = git_for_rust_laravel::WebhookEvent {
        provider: git_for_rust_laravel::enums::ProviderName::Github,
        r#type: "push".to_owned(),
        payload: json!({"ref": "refs/heads/main", "repository": {
            "id": 1, "full_name": "o/r", "name": "r", "default_branch": "main",
            "owner": {"id": 1, "login": "o"},
            "created_at": 1_296_068_472, "pushed_at": 1_296_068_473,
        }}),
    };
    let repository = event.repository()?.unwrap_or_else(|| panic!("no repository"));
    assert_eq!(repository.created_at.timestamp().as_second(), 1_296_068_472);
    assert_eq!(repository.last_activity_at.timestamp().as_second(), 1_296_068_473);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn an_unreadable_blob_is_an_error_not_an_empty_file(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let sha = "a".repeat(40);
    let _http = client::fake()
        .with(
            "*/contents/*",
            json!({"type": "file", "path": "big.bin", "sha": sha, "size": 5, "encoding": "none", "content": ""}),
        )
        .with(
            "*/git/blobs/*",
            json!({"sha": sha, "encoding": "base64", "content": "not base64!"}),
        )
        .prevent_stray_requests();
    let github = git().await?.github(Some(Credentials::token("t")))?;
    let answer = github.repo("o/r")?.contents("big.bin", None).await;
    assert!(matches!(answer, Err(GitError::UnexpectedValue(_))), "{answer:?}");
    Ok(())
}
