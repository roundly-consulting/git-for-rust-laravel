//! The `git:*` console commands.

mod common;

use laravel::http::client::{self, Request};
use laravel::testing::prelude::*;
use serde_json::{Value, json};

fn repository() -> Value {
    json!({
        "id": 1_296_269,
        "full_name": "octocat/Hello-World",
        "name": "Hello-World",
        "description": "demo",
        "default_branch": "main",
        "owner": {"id": 1, "login": "octocat"},
        "created_at": "2011-01-26T19:01:12Z",
        "pushed_at": "2011-01-26T19:06:43Z",
        "private": false,
    })
}

fn commit() -> Value {
    json!({
        "sha": "6dcb09b5b57875f334f61aebed695e2e4193db5e",
        "commit": {
            "message": "Fix all the bugs in a message that is much longer than fifty characters",
            "author": {"name": "Monalisa Octocat", "email": "support@github.com", "date": "2011-04-14T16:00:49Z"},
        },
        "html_url": "https://github.com/octocat/Hello-World/commit/6dcb09b",
    })
}

fn signed_in() -> Application {
    common::create_with(&[
        ("GITHUB_TOKEN", "test-token"),
        ("BITBUCKET_TOKEN", "bb-token"),
        ("GITHUB_RETRY_TIMES", "0"),
    ])
}

fn output(run: &laravel::testing::TestCommandResult) -> String {
    format!("{}{}", run.output(), run.error_output())
}

#[laravel::test(app = common::create)]
async fn commands_refuse_an_unknown_provider_or_missing_credentials(app: Application) -> laravel::Result<()> {
    let run = app.command("git:repos gitea").await;
    run.assert_exit_code(1);
    assert!(output(&run).contains("Unknown provider."));

    let run = app.command("git:repos github").await;
    run.assert_exit_code(1);
    assert!(
        output(&run).contains("No credentials for [GitHub]. Set the provider token in config (e.g. GITHUB_TOKEN).")
    );
    Ok(())
}

#[laravel::test(app = signed_in)]
async fn repos_lists_a_table_or_json(app: Application) -> laravel::Result<()> {
    let http = client::fake().with("*", client::response().json(json!([repository()])));
    let run = app.command("git:repos github").await;
    run.assert_successful();
    let shown = output(&run);
    assert!(
        shown.contains("Hello-World") && shown.contains("octocat/Hello-World") && shown.contains("main"),
        "{shown}"
    );
    assert!(
        http.sent()
            .iter()
            .any(|request: &Request| request.url().contains("/user/repos"))
    );

    let run = app.command("git:repos github --json").await;
    run.assert_successful();
    let shown = output(&run);
    assert!(shown.contains(r#""path":"octocat\/Hello-World""#), "{shown}");
    Ok(())
}

#[laravel::test(app = signed_in)]
async fn commits_lists_a_table_and_refuses_what_the_provider_cannot(app: Application) -> laravel::Result<()> {
    let http = client::fake().with("*", client::response().json(json!([commit()])));
    let run = app
        .command("git:commits github octocat/Hello-World --branch main --since 2024-01-01")
        .await;
    run.assert_successful();
    let shown = output(&run);
    assert!(
        shown.contains("6dcb09b5") && shown.contains("Monalisa Octocat"),
        "{shown}"
    );
    assert!(
        shown.contains("Fix all the bugs in a message that is much longer..."),
        "{shown}"
    );
    assert!(
        http.sent()
            .iter()
            .any(|request: &Request| request.url().contains("sha=main") && request.url().contains("since=2024-01-01"))
    );

    let run = app.command("git:commits github ../etc").await;
    run.assert_exit_code(1);
    assert!(output(&run).contains("is not a repository path"));

    let run = app.command("git:commits bitbucket team/repo --since 2024-01-01").await;
    run.assert_exit_code(1);
    assert!(
        output(&run).contains("Provider [Bitbucket] cannot filter commits by [since]"),
        "{}",
        output(&run)
    );
    Ok(())
}

#[laravel::test(app = signed_in)]
async fn webhook_lists_deletes_and_registers(app: Application) -> laravel::Result<()> {
    let hooks = json!([{"id": 1, "config": {"url": "https://a.example/h"}, "events": ["push"], "active": true}]);
    let _http = client::fake().with("*", move |request: &Request| {
        if request.method().as_str() == "POST" {
            client::response()
                .status(201)
                .json(json!({"id": 2, "config": {"url": "https://b.example/h"}, "events": ["push"], "active": true}))
        } else if request.method().as_str() == "DELETE" {
            client::response().status(204)
        } else if request.url().contains("page=1") {
            client::response().json(hooks.clone())
        } else {
            client::response().json(json!([]))
        }
    });

    let run = app.command("git:webhook github o/r --list").await;
    run.assert_successful();
    assert!(output(&run).contains("https://a.example/h"), "{}", output(&run));

    let run = app.command("git:webhook github o/r --delete 1").await;
    run.assert_successful();
    assert!(output(&run).contains("Deleted webhook [1]."));

    let run = app.command("git:webhook github o/r --delete {x}").await;
    run.assert_exit_code(1);
    assert!(output(&run).contains("is not a valid webhook id"));

    let run = app
        .command("git:webhook github o/r --url https://b.example/h --events push")
        .await;
    run.assert_successful();
    assert!(
        output(&run).contains("Webhook [2] registered at https://b.example/h."),
        "{}",
        output(&run)
    );

    let run = app.command("git:webhook github o/r").await;
    run.assert_exit_code(1);
    assert!(
        output(&run).contains("Cannot derive the webhook URL"),
        "{}",
        output(&run)
    );

    let run = app.command("git:webhook github o//r --list").await;
    run.assert_exit_code(1);
    Ok(())
}

#[laravel::test(app = signed_in)]
async fn rate_limit_shows_the_last_answer(app: Application) -> laravel::Result<()> {
    let _http = client::fake().with(
        "*",
        client::response()
            .header("X-RateLimit-Limit", "5000")
            .header("X-RateLimit-Remaining", "4990")
            .header("X-RateLimit-Used", "10")
            .header("X-RateLimit-Reset", "1717243200")
            .json(json!({"id": 1, "login": "octocat"})),
    );
    let run = app.command("git:rate-limit github").await;
    run.assert_successful();
    let shown = output(&run);
    assert!(
        shown.contains("5000") && shown.contains("4990") && shown.contains("2024-06-01 12:00:00"),
        "{shown}"
    );

    let _http = client::fake().with("*", client::response().json(json!({"id": 1, "login": "octocat"})));
    let run = app.command("git:rate-limit github").await;
    run.assert_successful();
    assert!(output(&run).contains("No rate-limit information available from the last response."));
    Ok(())
}
