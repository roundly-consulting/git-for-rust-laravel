//! The README's usage example, run as written against a faked GitHub.

mod common;

use futures_util::TryStreamExt as _;
use git_for_rust_laravel::data::{NewBranch, NewFile, NewPullRequest};
use git_for_rust_laravel::enums::{Feature, MergeMethod};
use git_for_rust_laravel::{GitError, git};
use laravel::http::client::{self, Request};
use laravel::testing::prelude::*;
use serde_json::{Value, json};

fn commit() -> Value {
    json!({
        "sha": "6dcb09b5b57875f334f61aebed695e2e4193db5e",
        "commit": {
            "message": "Fix all the bugs",
            "author": {"name": "Monalisa Octocat", "email": "support@github.com", "date": "2011-04-14T16:00:49Z"},
        },
    })
}

fn pull_request() -> Value {
    json!({
        "id": 101, "number": 7, "title": "Add CI", "body": null, "state": "open", "draft": false,
        "head": {"ref": "feature/ci", "sha": "abc"}, "base": {"ref": "main"},
        "user": {"login": "octocat"}, "created_at": "2024-01-01T00:00:00Z",
    })
}

fn github(request: &Request) -> client::FakeResponse {
    let method = request.method().as_str().to_owned();
    let path = request.url().split('?').next().unwrap_or_default().to_owned();
    let path = path.trim_start_matches("https://api.github.com");
    let answer = match (method.as_str(), path) {
        ("GET", "/repos/acme/app") => json!({
            "id": 1, "full_name": "acme/app", "name": "app", "description": null, "default_branch": "main",
            "owner": {"id": 2, "login": "acme"}, "created_at": "2020-01-01T00:00:00Z", "pushed_at": "2020-01-02T00:00:00Z",
        }),
        ("GET", "/repos/acme/app/pulls") => json!([pull_request()]),
        ("GET", "/repos/acme/app/contents/Cargo.toml") => json!({
            "type": "file", "path": "Cargo.toml", "sha": "f00", "size": 9, "encoding": "base64",
            "content": "W3BhY2thZ2Vd",
        }),
        ("GET", "/repos/acme/app/commits") => json!([commit()]),
        ("GET", "/repos/acme/app/commits/main") => commit(),
        ("POST", "/repos/acme/app/git/refs") => json!({"ref": "refs/heads/feature/ci"}),
        ("PUT", "/repos/acme/app/contents/ci.yml") => json!({"commit": {
            "sha": "c0ffee", "message": "Add CI",
            "author": {"name": "Bot", "email": "bot@example.com", "date": "2024-05-05T05:05:05Z"},
        }}),
        ("POST", "/repos/acme/app/pulls") => pull_request(),
        ("POST", "/repos/acme/app/issues/7/comments") => json!({
            "id": 9, "body": "Ready to ship", "user": {"login": "octocat"}, "created_at": "2024-01-01T00:00:00Z",
        }),
        ("PUT", "/repos/acme/app/pulls/7/merge") => json!({"sha": "m3rg3d", "merged": true}),
        _ => return client::response().status(404).json(json!({"message": "Not Found"})),
    };
    client::response().json(answer)
}

fn signed_in() -> Application {
    common::create_with(&[("GITHUB_TOKEN", "test-token")])
}

#[laravel::test(app = signed_in)]
async fn the_readme_example_works(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let http = client::fake().with("*", github).prevent_stray_requests();
    let yaml = "on: push\n";

    let repo = git().await?.github(None)?.repo("acme/app")?; // also gitlab(), bitbucket()

    assert_eq!(repo.get().await?.default_branch, "main");
    assert_eq!(repo.pull_requests("open", 30).await?.len(), 1);
    assert_eq!(repo.contents("Cargo.toml", None).await?.text(), "[package]");

    let mut commits = repo.commits()?.branch("main").lazy(); // streams across every page
    let mut shas = Vec::new();
    while let Some(commit) = commits.try_next().await? {
        shas.push(commit.sha);
    }
    assert_eq!(shas, ["6dcb09b5b57875f334f61aebed695e2e4193db5e"]);

    repo.create_branch(NewBranch::new("feature/ci", "main")?).await?;
    repo.create_file(NewFile::new("ci.yml", yaml, "Add CI", "feature/ci")?)
        .await?;
    let pr = repo
        .create_pull_request(NewPullRequest::new("Add CI", "feature/ci", "main")?)
        .await?;
    repo.pull_request(pr.number)?.comment("Ready to ship").await?;
    let sha = repo
        .pull_request(pr.number)?
        .merge(MergeMethod::Squash, None, None, None)
        .await?;
    assert_eq!(sha, "m3rg3d");
    assert_eq!(http.sent().len(), 10);

    let bitbucket = git().await?.bitbucket(None)?;
    assert!(!bitbucket.supports(Feature::FileContents));
    assert!(matches!(
        bitbucket.contents("team/repo", "a", None).await,
        Err(GitError::FeatureNotSupported { .. })
    ));
    Ok(())
}
