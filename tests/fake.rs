//! `GitFake`: seeded answers, recorded calls, the real drivers' rules, and the assertions
//! (the PHP twin's `GitFakeTest`, `ProviderFakeTest` and `ActionsFakeTest`).

mod common;

use std::sync::Arc;

use futures_util::TryStreamExt as _;
use git_for_rust_laravel::data::{
    BatchError, BatchResult, Credentials, FileContent, GithubApp, GithubAppToken, Installation, NewBranch, NewComment,
    NewFile, NewPullRequest, NewRelease, NewRepository, NewReview, NewTag, NewWebhook, NewWorkflowDispatch, OauthToken,
    Owner, Repository, UpdatedFile, Webhook, WorkflowInput,
};
use git_for_rust_laravel::enums::{MergeMethod, ProviderName, ReviewEvent, WorkflowStatus};
use git_for_rust_laravel::{Argument, GitApi, GitConfig, GitError, GitFake, Provider as _, git};
use laravel::testing::prelude::*;
use serde_json::Value;

fn owner(name: &str) -> Owner {
    Owner {
        id: "1".to_owned(),
        name: name.to_owned(),
        avatar: None,
        raw: Value::Null,
    }
}

fn repository(path: &str) -> Repository {
    let now = laravel::now();
    let (owner_name, name) = path.split_once('/').unwrap_or(("o", path));
    Repository {
        provider: ProviderName::Github,
        id: "1".to_owned(),
        path: path.to_owned(),
        name: name.to_owned(),
        description: None,
        default_branch: "main".to_owned(),
        owner: owner(owner_name),
        created_at: now.clone(),
        last_activity_at: now,
        raw: Value::Null,
        private: Some(false),
        language: None,
        web_url: None,
    }
}

fn installation() -> Installation {
    Installation {
        provider: ProviderName::Github,
        id: "51234567".to_owned(),
        account_login: "acme-inc".to_owned(),
        account_type: "Organization".to_owned(),
        repository_selection: "selected".to_owned(),
        permissions: serde_json::Map::new(),
        suspended_at: None,
        raw: Value::Null,
    }
}

fn token() -> Credentials {
    Credentials::token("t")
}

fn swapped(app: &Application) -> GitFake {
    let fake = GitFake::new();
    app.swap_as(Arc::new(fake.clone()) as Arc<dyn GitApi>);
    fake
}

#[laravel::test(app = common::create)]
async fn seeded_repositories_come_back_and_the_call_is_recorded(app: Application) -> laravel::Result<()> {
    let fake = swapped(&app);
    fake.assert_nothing_sent(None);
    fake.fake_for(ProviderName::Github)
        .seed_repositories([repository("octocat/Hello-World")]);

    let repositories = git().await?.github(None)?.repositories(30).await?;
    assert_eq!(
        repositories.first().map(|repository| repository.name.as_str()),
        Some("Hello-World")
    );
    fake.assert_sent(ProviderName::Github, "repositories");
    fake.assert_sent_times(ProviderName::Github, "repositories", 1);
    fake.assert_sent_with(ProviderName::Github, "repositories", |arguments| {
        arguments == [Argument::Int(30)]
    });
    fake.assert_not_sent(ProviderName::Gitlab, "repositories");
    fake.assert_not_sent_with(ProviderName::Github, "repositories", |arguments| {
        arguments == [Argument::Int(5)]
    });
    assert_eq!(fake.recorded(ProviderName::Github, None).len(), 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_user_and_a_repository_are_seeded(app: Application) -> laravel::Result<()> {
    let fake = swapped(&app);
    fake.fake_for(ProviderName::Github)
        .seed_user(owner("jane"))
        .seed_repository(repository("octocat/one"));
    let github = git().await?.github(None)?;
    assert_eq!(github.user().await?.name, "jane");
    assert_eq!(github.repository("octocat/one").await?.name, "one");
    assert_eq!(github.repo("octocat/one")?.get().await?.name, "one");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn an_unseeded_read_names_its_seeder(app: Application) -> laravel::Result<()> {
    let fake = swapped(&app);
    let github = git().await?.github(None)?;
    let error = common::message(github.repository("o/r").await);
    assert_eq!(
        error,
        "No repository seeded on the [GitHub] fake. Call seed_repository() before the code under test runs."
    );
    assert!(common::message(github.commit("o/r", "abc").await).contains("seed_commit()"));
    assert!(common::message(github.branch("o/r", "main").await).contains("seed_branch()"));
    assert!(common::message(github.contents("o/r", "a.md", None).await).contains("seed_contents()"));
    assert!(common::message(github.issue("o/r", 1).await).contains("seed_issue()"));
    assert!(common::message(github.release("o/r", "v1").await).contains("seed_release()"));
    assert!(common::message(github.workflow_run("o/r", "1").await).contains("seed_workflow_run()"));
    fake.assert_sent(ProviderName::Github, "repository");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn created_repositories_are_asserted_by_name_owner_and_template(app: Application) -> laravel::Result<()> {
    let fake = swapped(&app);
    fake.assert_no_repository_created();
    let github = git().await?.github(Some(token()))?;
    let created = github
        .create_repository(NewRepository::new("svc")?.owner("acme").template("acme/template"))
        .await?;
    assert_eq!(created.path, "acme/svc");
    assert_eq!(created.default_branch, "main");
    fake.assert_repository_created("svc", None, None);
    fake.assert_repository_created("svc", Some("acme"), Some("acme/template"));
    let missing = std::panic::catch_unwind(|| fake.assert_repository_created("svc", Some("other"), None));
    assert!(missing.is_err());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn writes_need_a_credential_like_the_real_drivers(app: Application) -> laravel::Result<()> {
    let _fake = swapped(&app);
    let anonymous = git().await?.github(None)?;
    assert!(!anonymous.is_authenticated());
    assert_eq!(
        common::message(
            anonymous
                .repo("acme/app")?
                .create_branch(NewBranch::new("feature", "main")?)
                .await
        ),
        "Provider [GitHub] requires authentication for this operation. Provide a credential or set the provider token in config."
    );
    let signed_in = git().await?.github(Some(token()))?;
    assert!(signed_in.is_authenticated());
    assert_eq!(
        signed_in
            .repo("acme/app")?
            .create_branch(NewBranch::new("feature", "main")?)
            .await?,
        "refs/heads/feature"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn credentials_a_provider_refuses_are_refused_by_its_fake(app: Application) -> laravel::Result<()> {
    let fake = swapped(&app);
    let refused = git().await?.bitbucket(Some(Credentials::OauthToken(OauthToken::new(
        "a",
        "r",
        "c",
        "s",
        "https://token.test",
    ))));
    assert!(common::message(refused).contains("is not supported by provider [Bitbucket]"));
    for name in ProviderName::ALL {
        assert_eq!(
            fake.fake_for(name).authentication_methods(),
            git_for_rust_laravel::GitManager::new()
                .provider(name, None)?
                .authentication_methods()
        );
    }
    Ok(())
}

#[laravel::test(app = common::create)]
async fn installations_need_the_app_credential(app: Application) -> laravel::Result<()> {
    let fake = swapped(&app);
    fake.fake_for(ProviderName::Github).seed_installation(installation());
    let user = git().await?.github(Some(token()))?;
    assert!(common::message(user.installations().find("1").await).contains("requires [GithubApp] credentials"));
    assert!(common::message(user.installation_repositories(30).await).contains("requires [GithubAppToken]"));
    assert!(common::message(git().await?.github_app(None)).contains("git.providers.github.app.id"));

    let app_provider = git().await?.github_app(Some(GithubApp::new("1", common::app_key())?))?;
    let installations = app_provider.installations();
    assert_eq!(installations.find("51234567").await?.account_login, "acme-inc");
    assert_eq!(installations.for_organization("acme-inc").await?.id, "51234567");
    assert_eq!(installations.for_user("jane").await?.id, "51234567");
    assert_eq!(installations.all(30).await?.len(), 1);

    let scoped = git()
        .await?
        .github(Some(Credentials::GithubAppToken(GithubAppToken::new(
            "1",
            "51234567",
            common::app_key(),
        )?)))?;
    fake.fake_for(ProviderName::Github)
        .seed_repositories([repository("acme/web")]);
    assert_eq!(scoped.installation_repositories(30).await?.len(), 1);
    assert_eq!(
        scoped
            .all_installation_repositories(30)
            .try_collect::<Vec<_>>()
            .await?
            .len(),
        1
    );
    fake.assert_sent(ProviderName::Github, "installation");
    fake.assert_sent(ProviderName::Github, "organizationInstallation");
    fake.assert_sent(ProviderName::Github, "userInstallation");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_install_url_needs_a_slug(app: Application) -> laravel::Result<()> {
    let fake = swapped(&app);
    assert!(common::message(git().await?.github(None)?.install_url(Some("s1"))).contains("app.slug"));
    let mut config = GitConfig::current();
    config.github.app_slug = Some("my app/v2".to_owned());
    let configured = GitFake::with_config(config);
    assert_eq!(
        configured.github(None)?.install_url(Some("s1"))?,
        "https://fake/apps/my%20app%2Fv2/installations/new?state=s1"
    );
    assert_eq!(
        configured.github(None)?.install_url(None)?,
        "https://fake/apps/my%20app%2Fv2/installations/new"
    );
    assert!(common::message(configured.gitlab(None)?.install_url(None)).contains("installUrl"));
    fake.assert_nothing_sent(Some(ProviderName::Github));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn workflows_dispatch_run_list_and_cancel(app: Application) -> laravel::Result<()> {
    app.travel_to(common::contract_now());
    let fake = swapped(&app);
    fake.assert_no_workflow_dispatched();
    fake.assert_no_workflow_run_cancelled();
    let actions = git().await?.github(Some(token()))?.repo("acme/app")?.actions();

    let dispatched = actions
        .dispatch(
            "deploy.yml",
            "main",
            [("env", WorkflowInput::from("prod")), ("dry", WorkflowInput::from(true))],
        )
        .await?;
    assert_eq!(dispatched.run_id.as_deref(), Some("1"));
    assert_eq!(dispatched.url.as_deref(), Some("https://fake/acme/app/actions/runs/1"));
    fake.assert_workflow_dispatched("deploy.yml", None, None, None);
    fake.assert_workflow_dispatched(
        "deploy.yml",
        Some("main"),
        Some(&[("dry", WorkflowInput::from(true)), ("env", WorkflowInput::from("prod"))]),
        Some("acme/app"),
    );
    let wrong = std::panic::catch_unwind(|| fake.assert_workflow_dispatched("deploy.yml", Some("dev"), None, None));
    assert!(wrong.is_err());

    let run = actions.run("1").await?;
    assert_eq!(run.status, WorkflowStatus::Queued);
    assert_eq!(run.path, ".github/workflows/deploy.yml");
    assert_eq!(run.head_branch.as_deref(), Some("main"));
    let runs = actions.runs(Some("deploy.yml"))?.branch("main").get(1).await?;
    assert_eq!(runs.total, Some(1));
    assert_eq!(actions.runs(None)?.branch("other").get(1).await?.len(), 0);
    assert!(actions.runs(None)?.first().await?.is_some());

    assert!(actions.cancel("1").await?);
    fake.assert_workflow_run_cancelled("1", None);
    fake.assert_workflow_run_cancelled(1, Some("acme/app"));
    assert_eq!(actions.jobs("1")?.get(1).await?.len(), 0);

    let mut quiet = GitFake::new();
    quiet.fake_for(ProviderName::Github).seed_dispatch_without_run_details();
    let dispatched = quiet
        .github(Some(token()))?
        .dispatch_workflow("acme/app", NewWorkflowDispatch::new("12", "refs/heads/main")?)
        .await?;
    assert_eq!(dispatched.run_id, None);
    quiet = quiet.clone();
    quiet.assert_sent(ProviderName::Github, "dispatchWorkflow");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn every_write_answers_from_its_input(app: Application) -> laravel::Result<()> {
    let fake = swapped(&app);
    let github = git().await?.github(Some(token()))?;
    let repo = github.repo("o/r")?;
    let path = "o/r";

    assert_eq!(
        github
            .create_file(path, NewFile::new("a.md", "x", "Add", "main")?)
            .await?
            .message,
        "Add"
    );
    assert_eq!(
        github
            .update_file(path, UpdatedFile::new("a.md", "y", "Edit", "main", "s")?)
            .await?
            .sha,
        "fake-sha"
    );
    let pull = github
        .create_pull_request(path, NewPullRequest::new("T", "feat", "main")?.body("B"))
        .await?;
    assert_eq!((pull.title.as_str(), pull.body.as_deref()), ("T", Some("B")));
    assert_eq!(github.close_pull_request(path, 3).await?.number, 3);
    assert_eq!(github.approve_pull_request(path, 3, None).await?, "APPROVED");
    let review = github
        .review_pull_request(
            path,
            3,
            NewReview::new(ReviewEvent::RequestChanges, Some("fix".to_owned()))?,
        )
        .await?;
    assert_eq!(review.state, "CHANGES_REQUESTED");
    assert_eq!(
        github
            .merge_pull_request(path, 3, MergeMethod::Squash, None, None, None)
            .await?,
        "fake-merge-sha"
    );
    assert_eq!(github.comment(path, NewComment::new(3, "hi")?).await?.body, "hi");
    let release = github
        .create_release(path, NewRelease::new("v1")?.name("One").draft(true))
        .await?;
    assert!(release.draft);
    assert_eq!(
        github
            .create_tag(path, NewTag::new("v1", "main")?)
            .await?
            .sha
            .map(|sha| sha.len()),
        Some(40)
    );
    let hook = github
        .create_webhook(path, NewWebhook::new("https://example.com/h")?.events(["push"]))
        .await?;
    assert_eq!(hook.events, vec!["push".to_owned()]);
    github.delete_webhook(path, "1").await?;
    assert_eq!(github.list_webhooks(path).await?.len(), 0);

    let pull_handle = repo.pull_request(3)?;
    assert_eq!(pull_handle.get().await?.number, 3);
    assert_eq!(
        pull_handle.merge(MergeMethod::Merge, None, None, None).await?,
        "fake-merge-sha"
    );
    assert_eq!(pull_handle.reviews(100, 5).await?.reviews.len(), 0);

    fake.fake_for(ProviderName::Github)
        .seed_merge_commit("m1")
        .seed_approval_state("COMMENTED");
    assert_eq!(pull_handle.merge(MergeMethod::Rebase, None, None, None).await?, "m1");
    assert_eq!(pull_handle.approve(Some("ok")).await?, "COMMENTED");
    fake.assert_sent_with(ProviderName::Github, "mergePullRequest", |arguments| {
        arguments.get(2) == Some(&Argument::MergeMethod(MergeMethod::Rebase))
    });
    Ok(())
}

#[laravel::test(app = common::create)]
async fn reads_page_seeded_lists(app: Application) -> laravel::Result<()> {
    let fake = swapped(&app);
    let provider = fake.fake_for(ProviderName::Github);
    provider
        .seed_branches(["main".to_owned(), "dev".to_owned()])
        .seed_languages([("Rust", 10), ("PHP", 5)])
        .seed_contents(FileContent {
            path: "a.md".to_owned(),
            content: b"hi".to_vec(),
            sha: Some("s".to_owned()),
            size: 2,
            url: None,
            raw: Value::Null,
        })
        .seed_repositories([repository("o/a"), repository("o/b"), repository("o/c")]);
    let github = git().await?.github(None)?;
    let branches = github.branches("o/r", 1).await?;
    assert_eq!((branches.len(), branches.has_more), (1, true));
    assert_eq!(
        github.languages("o/r").await?.first().map(|(name, _)| name.as_str()),
        Some("Rust")
    );
    assert_eq!(github.contents("o/r", "a.md", Some("dev")).await?.text(), "hi");
    assert_eq!(github.all_repositories(1).try_collect::<Vec<_>>().await?.len(), 3);
    assert_eq!(github.search_repositories("x", 2).await?.len(), 2);
    assert_eq!(github.compare("o/r", "main", "dev").await?.files.len(), 0);
    assert!(github.tags("o/r", 30).await?.is_empty());
    assert!(github.releases("o/r", 30).await?.is_empty());
    assert!(github.issues("o/r", "open", 30).await?.is_empty());
    assert!(github.contributors("o/r", 30).await?.is_empty());
    assert!(github.pull_requests("o/r", "open", 30).await?.is_empty());
    assert!(github.commits("o/r")?.branch("main").get(1).await?.is_empty());
    assert!(common::message(github.repositories(0).await).contains("at least 1"));
    assert!(common::message(github.all_repositories(0).try_collect::<Vec<_>>().await).contains("at least 1"));

    let page = github.activity("o/r", None, 30, None).await?;
    assert!(page.is_empty());
    assert!(common::message(github.activity("o/r", None, 30, Some("nope")).await).contains("is not a cursor"));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn batches_answer_their_seeds_and_are_asserted(app: Application) -> laravel::Result<()> {
    let fake = swapped(&app);
    fake.fake_for(ProviderName::Github)
        .seed_batch_repositories(BatchResult {
            results: vec![("o/a".to_owned(), repository("o/a"))],
            errors: vec![(
                "o/b".to_owned(),
                BatchError {
                    key: "o/b".to_owned(),
                    status: Some(404),
                    message: "Not Found".to_owned(),
                },
            )],
        });
    fake.assert_not_batched(ProviderName::Github, "repositories");
    let batch = git().await?.github(None)?.batch();
    let result = batch.repositories(["o/a", "o/b"]).await?;
    assert_eq!(result.len(), 1);
    assert!(result.failed());
    assert!(matches!(result.throw_on_error(), Err(GitError::Batch { .. })));
    assert!(batch.languages(["o/a"]).await?.is_empty());
    assert!(batch.contents("o/a", ["README.md"], None).await?.successful());
    assert!(batch.pull_request([("first", "o/a#1")]).await?.is_empty());
    fake.assert_batched(ProviderName::Github, "repositories");
    fake.assert_batched(ProviderName::Github, "pullRequest");
    assert!(
        common::message(git().await?.bitbucket(None)?.batch().languages(["a/b"]).await)
            .contains("Feature [languages] is not supported by provider [Bitbucket]")
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn clone_urls_hold_a_fake_secret(app: Application) -> laravel::Result<()> {
    let _fake = swapped(&app);
    let github = git().await?.github(None)?;
    assert_eq!(
        github
            .clone_url_for_repository("o/r", "me", &Credentials::token("p@ss"))
            .await?,
        "https://token:p%40ss@fake/o/r.git"
    );
    let app_token = Credentials::GithubAppToken(GithubAppToken::new("1", "2", common::app_key())?);
    assert_eq!(
        github.clone_url_for_repository("o/r", "me", &app_token).await?,
        "https://x-access-token:ghs_fake@fake/o/r.git"
    );
    let app_credential = Credentials::GithubApp(GithubApp::new("1", common::app_key())?);
    assert!(
        common::message(github.clone_url_for_repository("o/r", "me", &app_credential).await)
            .contains("[GithubApp] was supplied")
    );
    Ok(())
}

#[test]
#[should_panic(expected = "Expected [repositories] to be sent to [Bitbucket]")]
fn a_missing_call_fails_assert_sent() {
    GitFake::new().assert_sent(ProviderName::Bitbucket, "repositories");
}

#[test]
fn the_fake_debug_output_holds_no_secret() {
    let fake = GitFake::new();
    let shown = format!("{fake:?} {:?}", fake.fake_for(ProviderName::Github));
    assert!(!shown.contains("ghs_"));
}

#[test]
fn webhook_values_compare() {
    let hook = Webhook {
        provider: ProviderName::Github,
        id: "1".to_owned(),
        url: "u".to_owned(),
        events: Vec::new(),
        active: true,
        raw: Value::Null,
    };
    assert_eq!(hook.clone(), hook);
}
