//! `exchanges.json`, replayed: every scenario the PHP twin recorded runs against the same
//! scripted answers, and must send the same requests and map the same results and errors.

mod common;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use futures_util::TryStreamExt as _;
use git_for_rust_laravel::data::{
    Credentials, GithubApp, GithubAppToken, InstallationTokenScope, NewBranch, NewComment, NewFile, NewPullRequest,
    NewRelease, NewRepository, NewReview, NewReviewComment, NewTag, NewWebhook, NewWorkflowDispatch, OauthToken,
    UpdatedFile,
};
use git_for_rust_laravel::enums::{
    CommentTarget, DiffSide, MergeMethod, ProviderName, ReviewEvent, WorkflowConclusion, WorkflowStatus,
};
use git_for_rust_laravel::events::OauthTokenRefreshed;
use git_for_rust_laravel::{
    ActionsHandle, Batch, CommitQuery, GitApi, GitConfig, GitError, GitManager, GitProvider, InstallationsHandle,
    PullRequestHandle, RepositoryHandle, RunStatus, Webhooks, WorkflowJobQuery, WorkflowRunQuery,
};
use laravel::event;
use laravel::http::client::{self, Request};
use laravel::testing::prelude::*;
use laravel::time::ZonedDateTime;
use package_toolkit_for_rust_laravel::config::{Ranged, Secret};
use serde::Serialize;
use serde_json::{Map, Value, json};

type Outcome = Result<Step, GitError>;

/// Where a call chain stands.
enum Step {
    Provider(GitProvider),
    Repo(RepositoryHandle),
    Pull(PullRequestHandle),
    Actions(ActionsHandle),
    Installations(InstallationsHandle),
    Webhooks(Webhooks),
    Batch(Batch),
    Commits(CommitQuery),
    Runs(WorkflowRunQuery),
    Jobs(WorkflowJobQuery),
    BatchResult(Value, Option<GitError>),
    Value(Value),
}

// Every arm of the interpreter answers an `Outcome`.
#[allow(clippy::unnecessary_wraps)]
fn value(serializable: impl Serialize) -> Outcome {
    Ok(Step::Value(serde_json::to_value(serializable).unwrap_or(Value::Null)))
}

/// A `BatchResult` as PHP's `gitContractValue` writes it: keyed objects, `[]` when empty.
// Every arm of the interpreter answers an `Outcome`.
#[allow(clippy::unnecessary_wraps)]
fn batch_value<T: Serialize + Clone>(
    result: &git_for_rust_laravel::data::BatchResult<T>,
    render: impl Fn(&T) -> Value,
) -> Outcome {
    let keyed = |pairs: Vec<(String, Value)>| {
        if pairs.is_empty() {
            Value::Array(Vec::new())
        } else {
            Value::Object(pairs.into_iter().collect())
        }
    };
    let results = keyed(
        result
            .results
            .iter()
            .map(|(key, value)| (key.clone(), render(value)))
            .collect(),
    );
    let errors = keyed(
        result
            .errors
            .iter()
            .map(|(key, error)| (key.clone(), serde_json::to_value(error).unwrap_or(Value::Null)))
            .collect(),
    );
    let thrown = result.clone().throw_on_error().err();
    Ok(Step::BatchResult(json!({"results": results, "errors": errors}), thrown))
}

fn json_of(value: &impl Serialize) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn languages_json(languages: &[(String, i64)]) -> Value {
    if languages.is_empty() {
        return json!([]);
    }
    Value::Object(
        languages
            .iter()
            .map(|(name, size)| (name.clone(), json!(size)))
            .collect(),
    )
}

/// Languages as PHP's array: an object, `[]` when empty.
// Every arm of the interpreter answers an `Outcome`.
#[allow(clippy::unnecessary_wraps)]
fn languages(languages: &[(String, i64)]) -> Outcome {
    Ok(Step::Value(languages_json(languages)))
}

fn text(args: &[Value], index: usize) -> String {
    args.get(index).and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn opt_text(args: &[Value], index: usize) -> Option<String> {
    args.get(index).and_then(Value::as_str).map(str::to_owned)
}

fn int(args: &[Value], index: usize, default: i64) -> i64 {
    args.get(index).and_then(Value::as_i64).unwrap_or(default)
}

fn texts(args: &[Value], index: usize) -> Vec<String> {
    args.get(index)
        .and_then(Value::as_array)
        .map_or_default(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect())
}

fn typed<'a>(value: &'a Value, kind: &str) -> &'a Value {
    &value[kind]
}

fn field<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value.get(name).and_then(Value::as_str)
}

fn time(value: &Value) -> ZonedDateTime {
    let text = value["Carbon"].as_str().unwrap_or_default();
    let timestamp: laravel::time::Timestamp = text.parse().unwrap_or_else(|error| panic!("{text}: {error}"));
    timestamp.to_zoned_datetime(laravel::time::tz::TimeZone::UTC)
}

fn credentials(value: &Value, key: &str) -> Result<Credentials, GitError> {
    let key_of = |text: Option<&str>| {
        if text == Some("@key") {
            key.to_owned()
        } else {
            text.unwrap_or_default().to_owned()
        }
    };
    if let Some(token) = value.get("Token").and_then(Value::as_str) {
        return Ok(Credentials::token(token));
    }
    if let Some(password) = value.get("Password") {
        return Ok(Credentials::password(
            field(password, "login").unwrap_or_default(),
            field(password, "password").unwrap_or_default(),
        ));
    }
    if let Some(app) = value.get("GithubApp") {
        return Ok(Credentials::GithubApp(GithubApp::new(
            field(app, "appId").unwrap_or_default(),
            key_of(field(app, "privateKey")),
        )?));
    }
    if let Some(token) = value.get("GithubAppToken") {
        let mut credentials = GithubAppToken::new(
            field(token, "appId").unwrap_or_default(),
            field(token, "installationId").unwrap_or_default(),
            key_of(field(token, "privateKey")),
        )?;
        if let Some(scope) = token.get("scope") {
            let scope = &scope["InstallationTokenScope"];
            let list = |name: &str| texts(&[scope.get(name).cloned().unwrap_or(Value::Null)], 0);
            let permissions: Vec<(String, String)> = scope
                .get("permissions")
                .and_then(Value::as_object)
                .map_or_default(|map| {
                    map.iter()
                        .map(|(name, access)| (name.clone(), access.as_str().unwrap_or_default().to_owned()))
                        .collect()
                });
            credentials = credentials.for_scope(InstallationTokenScope::new(
                list("repositoryIds"),
                list("repositories"),
                permissions,
            )?);
        }
        return Ok(Credentials::GithubAppToken(credentials));
    }
    if let Some(token) = value.get("OauthToken") {
        let mut credentials = OauthToken::new(
            field(token, "accessToken").unwrap_or_default(),
            field(token, "refreshToken").unwrap_or_default(),
            field(token, "clientId").unwrap_or_default(),
            field(token, "clientSecret").unwrap_or_default(),
            field(token, "tokenUrl").unwrap_or_default(),
        );
        if let Some(at) = token.get("expiresAt") {
            credentials = credentials.expires_at(time(at));
        }
        return Ok(Credentials::OauthToken(credentials));
    }
    panic!("unknown credentials {value}");
}

fn review_comment(value: &Value) -> Result<NewReviewComment, GitError> {
    let data = typed(value, "NewReviewComment");
    let mut comment = NewReviewComment::new(
        field(data, "path").unwrap_or_default(),
        data["line"].as_i64().unwrap_or_default(),
        field(data, "body").unwrap_or_default(),
    )?;
    if let Some(side) = data["side"]["DiffSide"].as_str() {
        comment = comment.side(DiffSide::from_value(side).unwrap_or(DiffSide::Right));
    }
    if let Some(start) = data["startLine"].as_i64() {
        comment = comment.start_line(start);
    }
    comment.validate()?;
    Ok(comment)
}

fn new_repository(value: &Value) -> Result<NewRepository, GitError> {
    let data = typed(value, "NewRepository");
    let mut repository = NewRepository::new(field(data, "name").unwrap_or_default())?;
    if let Some(private) = data["private"].as_bool() {
        repository = repository.private(private);
    }
    if let Some(description) = field(data, "description") {
        repository = repository.description(description);
    }
    if let Some(owner) = field(data, "owner") {
        repository = repository.owner(owner);
    }
    if let Some(template) = field(data, "template") {
        repository = repository.template(template);
    }
    if let Some(auto_init) = data["autoInit"].as_bool() {
        repository = repository.auto_init(auto_init);
    }
    if let Some(branch) = field(data, "defaultBranch") {
        repository = repository.default_branch(branch);
    }
    repository.validate()?;
    Ok(repository)
}

fn new_release(value: &Value) -> Result<NewRelease, GitError> {
    let data = typed(value, "NewRelease");
    let mut release = NewRelease::new(field(data, "tagName").unwrap_or_default())?;
    if let Some(name) = field(data, "name") {
        release = release.name(name);
    }
    if let Some(body) = field(data, "body") {
        release = release.body(body);
    }
    if let Some(draft) = data["draft"].as_bool() {
        release = release.draft(draft);
    }
    if let Some(prerelease) = data["prerelease"].as_bool() {
        release = release.prerelease(prerelease);
    }
    Ok(release)
}

fn new_review(value: &Value) -> Result<NewReview, GitError> {
    let data = typed(value, "NewReview");
    let event = ReviewEvent::from_value(data["event"]["ReviewEvent"].as_str().unwrap_or_default())
        .unwrap_or(ReviewEvent::Comment);
    let comments = data["comments"]
        .as_array()
        .map(|items| items.iter().map(review_comment).collect::<Result<Vec<_>, _>>())
        .transpose()?
        .unwrap_or_default();
    Ok(NewReview::new(event, field(data, "body").map(str::to_owned))?.comments(comments))
}

fn new_webhook(value: &Value) -> Result<NewWebhook, GitError> {
    let data = typed(value, "NewWebhook");
    let mut webhook = NewWebhook::new(field(data, "url").unwrap_or_default())?;
    if data.get("events").is_some() {
        webhook = webhook.events(texts(&[data["events"].clone()], 0));
    }
    if let Some(secret) = field(data, "secret") {
        webhook = webhook.secret(secret);
    }
    if let Some(active) = data["active"].as_bool() {
        webhook = webhook.active(active);
    }
    webhook.validate()?;
    Ok(webhook)
}

fn new_dispatch(value: &Value) -> Result<NewWorkflowDispatch, GitError> {
    let data = typed(value, "NewWorkflowDispatch");
    let dispatch = NewWorkflowDispatch::new(
        field(data, "workflow").unwrap_or_default(),
        field(data, "ref").unwrap_or_default(),
    )?;
    match data.get("inputs") {
        Some(inputs) => dispatch.inputs_from_json(inputs),
        None => Ok(dispatch),
    }
}

fn new_comment(value: &Value) -> Result<NewComment, GitError> {
    let data = typed(value, "NewComment");
    let mut comment = NewComment::new(
        data["number"].as_u64().unwrap_or_default(),
        field(data, "body").unwrap_or_default(),
    )?;
    if let Some(target) = data["target"]["CommentTarget"].as_str() {
        comment = comment.target(CommentTarget::from_value(target).unwrap_or(CommentTarget::PullRequest));
    }
    Ok(comment)
}

fn run_status(value: &Value) -> RunStatus {
    if let Some(status) = value["WorkflowStatus"].as_str() {
        return RunStatus::Status(WorkflowStatus::from_value(status).unwrap_or(WorkflowStatus::Unknown));
    }
    RunStatus::Conclusion(
        WorkflowConclusion::from_value(value["WorkflowConclusion"].as_str().unwrap_or_default())
            .unwrap_or(WorkflowConclusion::Unknown),
    )
}

/// One step of a chain.
#[allow(clippy::too_many_lines)]
async fn call(target: Step, method: &str, args: &[Value], key: &str) -> Outcome {
    match target {
        Step::Provider(provider) => provider_call(&provider, method, args, key).await,
        Step::Repo(repo) => match method {
            "get" => value(repo.get().await?),
            "commit" => value(repo.commit(&text(args, 0)).await?),
            "createBranch" => {
                let data = typed(&args[0], "NewBranch");
                value(
                    repo.create_branch(NewBranch::new(
                        field(data, "name").unwrap_or_default(),
                        field(data, "fromRef").unwrap_or_default(),
                    )?)
                    .await?,
                )
            }
            "pullRequest" => Ok(Step::Pull(repo.pull_request(int(args, 0, 0))?)),
            "pullRequests" => value(
                repo.pull_requests(
                    &opt_text(args, 0).unwrap_or_else(|| "open".to_owned()),
                    int(args, 1, 30),
                )
                .await?,
            ),
            "actions" => Ok(Step::Actions(repo.actions())),
            "webhooks" => Ok(Step::Webhooks(repo.webhooks())),
            "cloneUrl" => value(repo.clone_url(&text(args, 0), &credentials(&args[1], key)?).await?),
            other => panic!("repo->{other}"),
        },
        Step::Pull(pull) => match method {
            "get" => value(pull.get().await?),
            "merge" => value(pull.merge(MergeMethod::Merge, None, None, None).await?),
            "approve" => value(pull.approve(opt_text(args, 0).as_deref()).await?),
            "review" => value(pull.review(new_review(&args[0])?).await?),
            "reviews" => value(
                pull.reviews(int(args, 0, 100), u32::try_from(int(args, 1, 5)).unwrap_or(5))
                    .await?,
            ),
            "comment" => value(pull.comment(&text(args, 0)).await?),
            "close" => value(pull.close().await?),
            other => panic!("pullRequest->{other}"),
        },
        Step::Actions(actions) => match method {
            "dispatch" => value(
                actions
                    .dispatch(&text(args, 0), &text(args, 1), Vec::<(String, String)>::new())
                    .await?,
            ),
            "run" => value(actions.run(text(args, 0)).await?),
            "cancel" => value(actions.cancel(text(args, 0)).await?),
            "jobs" => Ok(Step::Jobs(
                actions.jobs(args[0].to_string().trim_matches('"').to_owned())?,
            )),
            "runs" => Ok(Step::Runs(actions.runs(opt_text(args, 0).as_deref())?)),
            other => panic!("actions->{other}"),
        },
        Step::Installations(installations) => match method {
            "all" => value(installations.all(int(args, 0, 30)).await?),
            "find" => value(installations.find(&text(args, 0)).await?),
            "forOrganization" => value(installations.for_organization(&text(args, 0)).await?),
            "forUser" => value(installations.for_user(&text(args, 0)).await?),
            "installUrl" => value(installations.install_url(opt_text(args, 0).as_deref())?),
            other => panic!("installations->{other}"),
        },
        Step::Webhooks(webhooks) => match method {
            "register" => {
                let events = if args.len() > 1 {
                    texts(args, 1)
                } else {
                    vec!["push".to_owned()]
                };
                let events: Vec<&str> = events.iter().map(String::as_str).collect();
                value(
                    webhooks
                        .register(opt_text(args, 0).as_deref(), &events, opt_text(args, 2).as_deref())
                        .await?,
                )
            }
            "all" => value(webhooks.all().await?),
            "delete" => {
                webhooks.delete(&text(args, 0)).await?;
                Ok(Step::Value(Value::Null))
            }
            "deleteByUrl" => value(webhooks.delete_by_url(&text(args, 0)).await?),
            "registered" => value(webhooks.registered(&text(args, 0)).await?),
            other => panic!("webhooks->{other}"),
        },
        Step::Batch(batch) => match method {
            "repositories" => batch_value(&batch.repositories(texts(args, 0)).await?, json_of),
            "languages" => batch_value(&batch.languages(texts(args, 0)).await?, |languages| {
                languages_json(languages)
            }),
            "contents" => batch_value(
                &batch
                    .contents(&text(args, 0), texts(args, 1), opt_text(args, 2).as_deref())
                    .await?,
                json_of,
            ),
            "pullRequest" => {
                let references: Vec<(String, String)> = args[0].as_object().map_or_default(|map| {
                    map.iter()
                        .map(|(key, reference)| (key.clone(), reference.as_str().unwrap_or_default().to_owned()))
                        .collect()
                });
                batch_value(&batch.pull_request(references).await?, json_of)
            }
            other => panic!("batch->{other}"),
        },
        Step::BatchResult(result, thrown) => match method {
            "throwOnError" => match thrown {
                Some(error) => Err(error),
                None => Ok(Step::BatchResult(result, None)),
            },
            other => panic!("batchResult->{other}"),
        },
        Step::Commits(query) => match method {
            "branch" => Ok(Step::Commits(query.branch(text(args, 0)))),
            "author" => Ok(Step::Commits(query.author(text(args, 0)))),
            "path" => Ok(Step::Commits(query.path(text(args, 0)))),
            "since" if args[0].is_object() => Ok(Step::Commits(query.since(&time(&args[0])))),
            "since" => Ok(Step::Commits(query.since_str(text(args, 0)))),
            "until" if args[0].is_object() => Ok(Step::Commits(query.until(&time(&args[0])))),
            "until" => Ok(Step::Commits(query.until_str(text(args, 0)))),
            "perPage" => Ok(Step::Commits(query.per_page(int(args, 0, 30))?)),
            "get" => value(query.get(u32::try_from(int(args, 0, 1)).unwrap_or(1)).await?),
            "collect" => value(query.collect(1).await?),
            "first" => value(query.first().await?),
            "lazy" => value(query.lazy().try_collect::<Vec<_>>().await?),
            other => panic!("commits->{other}"),
        },
        Step::Runs(query) => match method {
            "branch" => Ok(Step::Runs(query.branch(text(args, 0)))),
            "event" => Ok(Step::Runs(query.event(text(args, 0)))),
            "status" => Ok(Step::Runs(query.status(run_status(&args[0]))?)),
            "actor" => Ok(Step::Runs(query.actor(text(args, 0)))),
            "headSha" => Ok(Step::Runs(query.head_sha(text(args, 0)))),
            "createdAfter" => Ok(Step::Runs(query.created_after(&time(&args[0])))),
            "createdBefore" => Ok(Step::Runs(query.created_before(&time(&args[0])))),
            "excludePullRequests" => Ok(Step::Runs(query.exclude_pull_requests())),
            "perPage" => Ok(Step::Runs(query.per_page(int(args, 0, 30))?)),
            "get" => value(query.get(u32::try_from(int(args, 0, 1)).unwrap_or(1)).await?),
            "first" => value(query.first().await?),
            other => panic!("runs->{other}"),
        },
        Step::Jobs(query) => match method {
            "allAttempts" => Ok(Step::Jobs(query.all_attempts()?)),
            "attempt" => Ok(Step::Jobs(query.attempt(int(args, 0, 0))?)),
            "get" => value(query.get(u32::try_from(int(args, 0, 1)).unwrap_or(1)).await?),
            other => panic!("jobs->{other}"),
        },
        Step::Value(_) => panic!("{method} on a value"),
    }
}

#[allow(clippy::too_many_lines)]
async fn provider_call(provider: &GitProvider, method: &str, args: &[Value], key: &str) -> Outcome {
    let path = || text(args, 0);
    match method {
        "name" => value(provider.name()),
        "description" => value(provider.description()),
        "isAuthenticated" => value(provider.is_authenticated()),
        "rateLimit" => value(provider.rate_limit()),
        "features" => {
            use enums_for_rust_laravel::Helpers as _;
            let options = git_for_rust_laravel::enums::Feature::to_options();
            value(provider.features().iter().map(|_| options.clone()).collect::<Vec<_>>())
        }
        "supports" => value(
            git_for_rust_laravel::enums::Feature::from_value(&text(args, 0))
                .is_some_and(|feature| provider.supports(feature)),
        ),
        "supportsAll" => value(provider.supports_all(&[])),
        "supportsAny" => value(provider.supports_any(&[])),
        "featureInfo" => value(provider.feature_info()),
        "featureMatrix" => value(provider.feature_matrix()),
        "capabilities" => value(
            provider
                .capabilities()
                .into_iter()
                .map(|(feature, supported)| (feature.as_str().to_owned(), Value::Bool(supported)))
                .collect::<Map<_, _>>(),
        ),
        "user" => value(provider.user().await?),
        "repositories" => value(provider.repositories(int(args, 0, 30)).await?),
        "allRepositories" => value(
            provider
                .all_repositories(int(args, 0, 30))
                .try_collect::<Vec<_>>()
                .await?,
        ),
        "repository" => value(provider.repository(&path()).await?),
        "branches" => value(provider.branches(&path(), int(args, 1, 30)).await?),
        "branch" => value(provider.branch(&path(), &text(args, 1)).await?),
        "commit" => value(provider.commit(&path(), &text(args, 1)).await?),
        "commits" => Ok(Step::Commits(provider.commits(&path())?)),
        "pullRequests" => value(
            provider
                .pull_requests(
                    &path(),
                    &opt_text(args, 1).unwrap_or_else(|| "open".to_owned()),
                    int(args, 2, 30),
                )
                .await?,
        ),
        "pullRequest" => value(provider.pull_request(&path(), int(args, 1, 0)).await?),
        "issues" => value(
            provider
                .issues(
                    &path(),
                    &opt_text(args, 1).unwrap_or_else(|| "open".to_owned()),
                    int(args, 2, 30),
                )
                .await?,
        ),
        "issue" => value(provider.issue(&path(), int(args, 1, 0)).await?),
        "tags" => value(provider.tags(&path(), int(args, 1, 30)).await?),
        "releases" => value(provider.releases(&path(), int(args, 1, 30)).await?),
        "release" => value(provider.release(&path(), &text(args, 1)).await?),
        "contents" => value(
            provider
                .contents(&path(), &text(args, 1), opt_text(args, 2).as_deref())
                .await?,
        ),
        "compare" => value(provider.compare(&path(), &text(args, 1), &text(args, 2)).await?),
        "contributors" => value(provider.contributors(&path(), int(args, 1, 30)).await?),
        "activity" => value(
            provider
                .activity(
                    &path(),
                    opt_text(args, 1).as_deref(),
                    int(args, 2, 30),
                    opt_text(args, 3).as_deref(),
                )
                .await?,
        ),
        "languages" => languages(&provider.languages(&path()).await?),
        "searchRepositories" => value(provider.search_repositories(&path(), int(args, 1, 30)).await?),
        "dispatchWorkflow" => value(provider.dispatch_workflow(&path(), new_dispatch(&args[1])?).await?),
        "workflowRuns" => Ok(Step::Runs(
            provider.workflow_runs(&path(), opt_text(args, 1).as_deref())?,
        )),
        "workflowRun" => value(provider.workflow_run(&path(), &text(args, 1)).await?),
        "workflowJobs" => Ok(Step::Jobs(provider.workflow_jobs(&path(), &text(args, 1))?)),
        "cancelWorkflowRun" => value(provider.cancel_workflow_run(&path(), &text(args, 1)).await?),
        "createRepository" => value(provider.create_repository(new_repository(&args[0])?).await?),
        "createBranch" => {
            let data = typed(&args[1], "NewBranch");
            value(
                provider
                    .create_branch(
                        &path(),
                        NewBranch::new(
                            field(data, "name").unwrap_or_default(),
                            field(data, "fromRef").unwrap_or_default(),
                        )?,
                    )
                    .await?,
            )
        }
        "createFile" => {
            let data = typed(&args[1], "NewFile");
            let file = NewFile::new(
                field(data, "path").unwrap_or_default(),
                field(data, "content").unwrap_or_default(),
                field(data, "message").unwrap_or_default(),
                field(data, "branch").unwrap_or_default(),
            )?;
            value(provider.create_file(&path(), file).await?)
        }
        "updateFile" => {
            let data = typed(&args[1], "UpdatedFile");
            let file = UpdatedFile::new(
                field(data, "path").unwrap_or_default(),
                field(data, "content").unwrap_or_default(),
                field(data, "message").unwrap_or_default(),
                field(data, "branch").unwrap_or_default(),
                field(data, "sha").unwrap_or_default(),
            )?;
            value(provider.update_file(&path(), file).await?)
        }
        "createPullRequest" => {
            let data = typed(&args[1], "NewPullRequest");
            let mut pull = NewPullRequest::new(
                field(data, "title").unwrap_or_default(),
                field(data, "head").unwrap_or_default(),
                field(data, "base").unwrap_or_default(),
            )?;
            if let Some(body) = field(data, "body") {
                pull = pull.body(body);
            }
            value(provider.create_pull_request(&path(), pull).await?)
        }
        "closePullRequest" => value(provider.close_pull_request(&path(), int(args, 1, 0)).await?),
        "approvePullRequest" => value(
            provider
                .approve_pull_request(&path(), int(args, 1, 0), opt_text(args, 2).as_deref())
                .await?,
        ),
        "reviewPullRequest" => value(
            provider
                .review_pull_request(&path(), int(args, 1, 0), new_review(&args[2])?)
                .await?,
        ),
        "pullRequestReviews" => value(
            provider
                .pull_request_reviews(
                    &path(),
                    int(args, 1, 0),
                    int(args, 2, 100),
                    u32::try_from(int(args, 3, 5)).unwrap_or(5),
                )
                .await?,
        ),
        "mergePullRequest" => {
            let method = args
                .get(2)
                .and_then(|method| method["MergeMethod"].as_str())
                .and_then(MergeMethod::from_value)
                .unwrap_or_default();
            value(
                provider
                    .merge_pull_request(
                        &path(),
                        int(args, 1, 0),
                        method,
                        opt_text(args, 3).as_deref(),
                        opt_text(args, 4).as_deref(),
                        opt_text(args, 5).as_deref(),
                    )
                    .await?,
            )
        }
        "comment" => value(provider.comment(&path(), new_comment(&args[1])?).await?),
        "createRelease" => value(provider.create_release(&path(), new_release(&args[1])?).await?),
        "createTag" => {
            let data = typed(&args[1], "NewTag");
            value(
                provider
                    .create_tag(
                        &path(),
                        NewTag::new(
                            field(data, "name").unwrap_or_default(),
                            field(data, "ref").unwrap_or_default(),
                        )?,
                    )
                    .await?,
            )
        }
        "createWebhook" => value(provider.create_webhook(&path(), new_webhook(&args[1])?).await?),
        "deleteWebhook" => {
            provider.delete_webhook(&path(), &text(args, 1)).await?;
            Ok(Step::Value(Value::Null))
        }
        "listWebhooks" => value(provider.list_webhooks(&path()).await?),
        "cloneUrlForRepository" => value(
            provider
                .clone_url_for_repository(&path(), &text(args, 1), &credentials(&args[2], key)?)
                .await?,
        ),
        "installationRepositories" => value(provider.installation_repositories(int(args, 0, 30)).await?),
        "allInstallationRepositories" => value(
            provider
                .all_installation_repositories(int(args, 0, 30))
                .try_collect::<Vec<_>>()
                .await?,
        ),
        "installation" => value(provider.installation(&path()).await?),
        "listInstallations" => value(provider.list_installations(int(args, 0, 30)).await?),
        "organizationInstallation" => value(provider.organization_installation(&path()).await?),
        "userInstallation" => value(provider.user_installation(&path()).await?),
        "installUrl" => value(provider.install_url(opt_text(args, 0).as_deref())?),
        "repo" => Ok(Step::Repo(provider.repo(&path())?)),
        "installations" => Ok(Step::Installations(provider.installations())),
        "batch" => Ok(Step::Batch(provider.batch())),
        other => panic!("provider->{other}"),
    }
}

/// The scenario's settings, over the contract defaults.
fn settings(scenario: &Value) -> GitConfig {
    let mut config = GitConfig::current();
    for name in ProviderName::ALL {
        let provider = config.provider_mut(name);
        provider.user_agent = "GitContract/1.0".to_owned();
        provider.token = None;
        provider.webhook_secret = None;
        provider.rate_limit_enabled = false;
    }
    config.github.app_id = None;
    config.github.app_slug = None;
    if let Some(overrides) = scenario["config"].as_object() {
        for (key, setting) in overrides {
            let text = || setting.as_str().map(str::to_owned);
            match key.as_str() {
                "git.batch.concurrency" => {
                    config.batch_concurrency =
                        Ranged::new(setting.as_i64().unwrap_or(25)).unwrap_or_else(|error| panic!("{error}"));
                }
                "git.cache.enabled" => config.cache_enabled = setting.as_bool().unwrap_or(false),
                "git.webhooks.enabled" => config.webhooks_enabled = setting.as_bool().unwrap_or(false),
                "git.providers.github.app.slug" => config.github.app_slug = text(),
                "git.providers.github.retry.times" => {
                    config.github.retry_times =
                        Ranged::new(setting.as_i64().unwrap_or(1)).unwrap_or_else(|error| panic!("{error}"));
                }
                "git.providers.github.url" => config.github.url = text(),
                "git.providers.github.webhook_secret" => config.github.webhook_secret = text().map(Secret::new),
                "git.providers.gitlab.url" => config.gitlab.url = text(),
                other => panic!("unknown setting {other}"),
            }
        }
    }
    config
}

/// The answers, in order (or by URL when a response names one), as `gitContractScenario`.
#[derive(Default)]
struct Script {
    queue: VecDeque<Value>,
    by_url: Vec<Value>,
}

fn fake_response(response: &Value) -> client::FakeResponse {
    let mut fake = client::response().status(u16::try_from(response["status"].as_u64().unwrap_or(200)).unwrap_or(200));
    if let Some(headers) = response["headers"].as_object() {
        for (name, header) in headers {
            fake = fake.header(name, header.as_str().unwrap_or_default());
        }
    }
    match &response["body"] {
        Value::String(body) => fake.body(body.clone()),
        Value::Null => fake,
        body => fake.json(body),
    }
}

fn answer(script: &Mutex<Script>, request: &Request) -> client::FakeResponse {
    let not_found = || client::response().status(404).json(json!({"message": "Not Found"}));
    let Ok(mut script) = script.lock() else {
        return not_found();
    };
    if !script.by_url.is_empty() {
        let url = request.url().to_owned();
        if let Some(index) = script
            .by_url
            .iter()
            .position(|response| response["url"].as_str() == Some(url.as_str()))
        {
            let response = script.by_url.remove(index);
            return fake_response(&response);
        }
        return not_found();
    }
    script
        .queue
        .pop_front()
        .map_or_else(not_found, |response| fake_response(&response))
}

/// `gitContractRequest`.
fn recorded(request: &Request) -> Value {
    let mut headers = Map::new();
    for name in [
        "Accept",
        "Content-Type",
        "Authorization",
        "User-Agent",
        "X-GitHub-Api-Version",
        "If-None-Match",
    ] {
        if let Some(header) = request.header(name) {
            let header = if name == "Authorization" && is_jwt(header) {
                "Bearer <jwt>"
            } else if name == "User-Agent" && client_default(header) {
                "GuzzleHttp/8"
            } else {
                header
            };
            headers.insert(name.to_owned(), Value::String(header.to_owned()));
        }
    }
    json!({
        "method": request.method().as_str(),
        "url": request.url(),
        "headers": headers,
        "body": String::from_utf8_lossy(request.body()),
    })
}

/// The client library's own `User-Agent` on the token requests, which send no configured one:
/// Guzzle's in PHP, the framework's here.
fn client_default(header: &str) -> bool {
    header == "GuzzleHttp/8" || header.starts_with("Laravel-Rust/")
}

/// PHP renders an empty map as `[]`.
fn php_arrays(value: &Value) -> Value {
    match value {
        Value::Object(map) if map.is_empty() => Value::Array(Vec::new()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), php_arrays(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(php_arrays).collect()),
        other => other.clone(),
    }
}

fn is_jwt(header: &str) -> bool {
    header
        .strip_prefix("Bearer eyJ")
        .is_some_and(|rest| rest.split('.').count() == 3 && rest.split('.').all(|part| !part.is_empty()))
}

async fn run(scenario: &Value, key: &str) -> Value {
    laravel::cache::flush().await.unwrap_or_else(|error| panic!("{error}"));
    let config = settings(scenario);
    let events = event::fake().only::<OauthTokenRefreshed>();
    let script = Arc::new(Mutex::new(Script::default()));
    if let (Ok(mut script), Some(responses)) = (script.lock(), scenario["responses"].as_array()) {
        for response in responses {
            let mut response = response.clone();
            if response.get("status").is_none() {
                response["status"] = json!(200);
            }
            if response.get("url").is_some() {
                script.by_url.push(response.clone());
            }
            script.queue.push_back(response);
        }
    }
    let unordered = script.lock().is_ok_and(|script| !script.by_url.is_empty());
    let answers = Arc::clone(&script);
    let http = client::fake()
        .with("*", move |request: &Request| answer(&answers, request))
        .prevent_stray_requests();

    let manager = GitManager::with_config(config);
    let mut results = Vec::new();
    let credentials = scenario
        .get("credentials")
        .map(|credentials| self::credentials(credentials, key))
        .transpose();
    let name =
        ProviderName::from_key(scenario["provider"].as_str().unwrap_or_default()).unwrap_or(ProviderName::Github);
    match credentials.and_then(|credentials| manager.provider(name, credentials)) {
        Err(failure) => results.push(json!({"error": common::error(&failure)})),
        Ok(provider) => {
            for chain in scenario["calls"].as_array().into_iter().flatten() {
                let mut target: Outcome = Ok(Step::Provider(provider.clone()));
                for step in chain.as_array().into_iter().flatten() {
                    let step = step.as_array().cloned().unwrap_or_default();
                    let method = step.first().and_then(Value::as_str).unwrap_or_default().to_owned();
                    target = match target {
                        Ok(current) => call(current, &method, step.get(1..).unwrap_or_default(), key).await,
                        failed => failed,
                    };
                }
                results.push(match target {
                    Ok(Step::Value(result) | Step::BatchResult(result, _)) => json!({"result": php_arrays(&result)}),
                    Ok(_) => json!({"result": {}}),
                    Err(failure) => json!({"error": common::error(&failure)}),
                });
            }
        }
    }

    let requests: Vec<Value> = http.sent().iter().map(recorded).collect();
    let refreshed: Vec<Value> = events
        .dispatched::<OauthTokenRefreshed>()
        .iter()
        .map(|event| {
            json!({
                "event": "OauthTokenRefreshed",
                "accessToken": event.access_token.expose(),
                "refreshToken": event.refresh_token.expose(),
                "rotated": event.rotated(),
            })
        })
        .collect();
    let mut record = json!({"requests": requests, "results": results});
    if !refreshed.is_empty() {
        record["events"] = Value::Array(refreshed);
    }
    if unordered {
        record["unordered"] = json!(true);
    }
    record
}

fn sorted(requests: &Value) -> Vec<String> {
    let mut requests: Vec<String> = requests
        .as_array()
        .into_iter()
        .flatten()
        .map(Value::to_string)
        .collect();
    requests.sort();
    requests
}

#[laravel::test(app = common::create)]
async fn every_exchange_matches_php(app: Application) -> laravel::Result<()> {
    app.travel_to(common::contract_now());
    let golden = common::golden("exchanges.json");
    let key = common::app_key();
    let mut failures = Vec::new();
    for scenario in golden["scenarios"].as_array().into_iter().flatten() {
        let name = format!(
            "{} {}",
            scenario["provider"].as_str().unwrap_or_default(),
            scenario["name"].as_str().unwrap_or_default()
        );
        let actual = run(scenario, &key).await;
        let unordered = scenario["unordered"].as_bool().unwrap_or(false);
        let requests_match = if unordered {
            sorted(&actual["requests"]) == sorted(&scenario["requests"])
        } else {
            actual["requests"] == scenario["requests"]
        };
        if !requests_match {
            failures.push(format!(
                "{name}: requests\n  expected {}\n  actual   {}",
                scenario["requests"], actual["requests"]
            ));
        }
        if actual["results"] != scenario["results"] {
            failures.push(format!(
                "{name}: results\n  expected {}\n  actual   {}",
                scenario["results"], actual["results"]
            ));
        }
        if actual.get("events") != scenario.get("events") {
            failures.push(format!(
                "{name}: events\n  expected {:?}\n  actual   {:?}",
                scenario.get("events"),
                actual.get("events")
            ));
        }
        if actual.get("unordered") != scenario.get("unordered") {
            failures.push(format!("{name}: unordered flag"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures.join("\n\n")
    );
    Ok(())
}
