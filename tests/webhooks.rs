//! `webhooks.json`, replayed: signature checks, deliveries through the mounted route, and the
//! payload mapping of every recorded delivery.

mod common;

use git_for_rust_laravel::enums::ProviderName;
use git_for_rust_laravel::events::{PullRequestEventReceived, PushReceived, WebhookReceived};
use git_for_rust_laravel::{GitApi as _, GitConfig, GitError, GitManager, WebhookEvent};
use http::{HeaderMap, HeaderName, HeaderValue};
use laravel::event;
use laravel::testing::prelude::*;
use package_toolkit_for_rust_laravel::config::Secret;
use serde::Serialize;
use serde_json::{Value, json};

fn headers(value: &Value) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, header) in value.as_object().into_iter().flatten() {
        if let (Ok(name), Ok(header)) = (
            HeaderName::try_from(name.as_str()),
            HeaderValue::from_str(header.as_str().unwrap_or_default()),
        ) {
            headers.insert(name, header);
        }
    }
    headers
}

fn provider(value: &Value) -> ProviderName {
    ProviderName::from_key(value.as_str().unwrap_or_default()).unwrap_or_else(|| panic!("provider {value}"))
}

// The test macro runs async tests only.
#[allow(clippy::unused_async)]
#[laravel::test(app = common::create)]
async fn signatures_verify_as_php(app: Application) -> laravel::Result<()> {
    let _ = &app;
    for case in common::golden("webhooks.json")["signatures"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let name = provider(&case["provider"]);
        let secret = case["secret"].as_str();
        let headers = headers(&case["headers"]);
        let body = case["body"].as_str().unwrap_or_default().as_bytes();
        let expected = case["valid"].as_bool().unwrap_or_default();

        assert_eq!(
            git_for_rust_laravel::webhooks::verify_signature(name, secret, &headers, body),
            expected,
            "{case}"
        );
        let mut config = GitConfig::current();
        config.provider_mut(name).webhook_secret = secret.map(Secret::new);
        assert_eq!(
            GitManager::with_config(config).verify_webhook(name, &headers, body),
            expected,
            "{case}"
        );
    }
    Ok(())
}

fn delivering() -> Application {
    common::create_with(&[
        ("GIT_WEBHOOKS_ENABLED", "true"),
        ("GITHUB_WEBHOOK_SECRET", "top-secret"),
        ("GITLAB_WEBHOOK_SECRET", "top-secret"),
        ("BITBUCKET_WEBHOOK_SECRET", "top-secret"),
    ])
}

fn recorded(name: &str, event: &WebhookEvent) -> Value {
    json!({"event": name, "type": event.r#type, "payload": common::php_empty(&event.payload)})
}

#[laravel::test(app = delivering)]
async fn deliveries_through_the_route_match_php(app: Application) -> laravel::Result<()> {
    for case in common::golden("webhooks.json")["deliveries"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let events = event::fake();
        let mut request = app
            .post(format!(
                "/git/webhooks/{}",
                case["provider"].as_str().unwrap_or_default()
            ))
            .body(case["body"].as_str().unwrap_or_default().to_owned());
        for (name, header) in case["headers"].as_object().into_iter().flatten() {
            request = request.header(name, header.as_str().unwrap_or_default());
        }
        let response = request.await;
        response.assert_status(u16::try_from(case["status"].as_u64().unwrap_or_default()).unwrap_or_default());
        let expected: Value = serde_json::from_str(case["response"].as_str().unwrap_or_default())?;
        assert_eq!(response.json(), expected, "{case}");

        let mut dispatched = Vec::new();
        dispatched.extend(
            events
                .dispatched::<WebhookReceived>()
                .iter()
                .map(|e| recorded("WebhookReceived", &e.event)),
        );
        dispatched.extend(
            events
                .dispatched::<PushReceived>()
                .iter()
                .map(|e| recorded("PushReceived", &e.event)),
        );
        dispatched.extend(
            events
                .dispatched::<PullRequestEventReceived>()
                .iter()
                .map(|e| recorded("PullRequestEventReceived", &e.event)),
        );
        assert_eq!(Value::Array(dispatched), case["events"], "{case}");
    }
    Ok(())
}

fn value<T: Serialize>(result: Result<T, GitError>) -> Value {
    match result {
        Ok(value) => serde_json::to_value(value).unwrap_or(Value::Null),
        Err(error) => json!({"error": common::error(&error)}),
    }
}

// The test macro runs async tests only.
#[allow(clippy::unused_async)]
#[laravel::test(app = common::create)]
async fn payloads_map_as_php(app: Application) -> laravel::Result<()> {
    app.travel_to(common::contract_now());
    for case in common::golden("webhooks.json")["mapping"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let event = WebhookEvent {
            provider: provider(&case["provider"]),
            r#type: case["type"].as_str().unwrap_or_default().to_owned(),
            payload: case["payload"].clone(),
        };
        let actual = json!({
            "provider": case["provider"],
            "type": case["type"],
            "payload": case["payload"],
            "commits": value(event.commits()),
            "pullRequest": value(event.pull_request()),
            "repository": value(event.repository()),
            "ref": event.r#ref(),
            "pusher": event.pusher(),
            "isPush": event.is_push(),
            "isPullRequest": event.is_pull_request(),
        });
        assert_eq!(&actual, case, "{} {}", case["provider"], case["type"]);
    }
    Ok(())
}

#[laravel::test(app = delivering)]
async fn a_bad_signature_is_refused_and_dispatches_nothing(app: Application) -> laravel::Result<()> {
    let events = event::fake();
    app.post("/git/webhooks/github")
        .header("X-GitHub-Event", "push")
        .header("X-Hub-Signature-256", "sha256=00")
        .body("{}")
        .await
        .assert_status(403);
    events.assert_nothing_dispatched();
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_route_is_absent_until_enabled(app: Application) -> laravel::Result<()> {
    app.post("/git/webhooks/github").body("{}").await.assert_status(404);
    Ok(())
}

fn custom_path() -> Application {
    common::create_with(&[
        ("GIT_WEBHOOKS_ENABLED", "true"),
        ("GIT_WEBHOOKS_PATH", "/hooks/git/"),
        ("GITLAB_WEBHOOK_SECRET", "s"),
    ])
}

#[laravel::test(app = custom_path)]
async fn the_route_follows_the_configured_path(app: Application) -> laravel::Result<()> {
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
