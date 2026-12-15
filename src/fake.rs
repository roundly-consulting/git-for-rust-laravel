//! The seedable fake (`Testing\GitFake`, `ProviderFake`, `BatchFake`, `RecordedCall`).
//!
//! [`GitFake`] stands in for the manager: every provider it hands out is a [`ProviderFake`], no
//! HTTP leaves the process, and every provider call (flat, through a `repo()` /
//! `pull_request()` / `installations()` handle, `webhooks()` or `batch()`) is recorded for the
//! `assert_*` methods.
//!
//! Three conventions, as in the PHP twin:
//!
//! - **list reads** answer an empty page when nothing is seeded;
//! - **single-resource reads** fail with [`GitError::NotSeeded`], naming the seeder to call;
//! - **writes** build their result from their input, so a whole create/close/merge flow runs
//!   without seeding.
//!
//! Every call first passes the feature list, input checks and credential kinds of the real
//! driver it stands in for, so a fake Bitbucket refuses a merge as production does.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::sync::{Arc, Mutex, RwLock};

use futures_util::FutureExt as _;
use http::HeaderMap;
use package_toolkit_for_rust_laravel::async_trait;

use crate::actions::{MakeProvider, ReceiveWebhook, ResolveAppCredentials, ResolveCredentials, WebhookOutcome};
use crate::data::{
    Activity, Author, BatchResult, Branch, Comment, Commit, Comparison, Contributor, Credentials, DispatchedWorkflow,
    FileContent, GithubApp, Installation, Issue, Languages, NewBranch, NewComment, NewFile, NewPullRequest, NewRelease,
    NewRepository, NewReview, NewTag, NewWebhook, NewWorkflowDispatch, Owner, Page, PullRequest, PullRequestReview,
    PullRequestReviewComment, PullRequestReviews, Release, Repository, Tag, UpdatedFile, Webhook, WorkflowInput,
    WorkflowJob, WorkflowRun,
};
use crate::enums::{ComparisonStatus, Feature, MergeMethod, ProviderName, ResourceState, ReviewEvent, WorkflowStatus};
use crate::error::{CredentialsError, GitError};
use crate::http::page_size;
use crate::providers::{GitProvider, PageStream, Provider, build_clone_url_on};
use crate::query::{
    CommitFilters, CommitQuery, WorkflowJobFilters, WorkflowJobQuery, WorkflowRunFilters, WorkflowRunQuery,
};
use crate::support::{is_digits, now, parse_time, rawurlencode, urlencode};
use crate::{GitApi, GitConfig, GitManager};

/// The sha a fake tag points at when nothing seeded tells it the ref's commit.
const FAKE_SHA: &str = "0000000000000000000000000000000000000fa4";
/// A fake Bitbucket webhook id: Bitbucket's `{uuid}` shape.
const FAKE_BITBUCKET_WEBHOOK_ID: &str = "{00000000-0000-4000-8000-000000000fa4}";

/// One argument of a recorded call, as the provider method took it.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs)]
pub enum Argument {
    /// An absent optional argument (`null`).
    None,
    Bool(bool),
    Int(i64),
    Text(String),
    Texts(Vec<String>),
    /// `(key, "owner/repo#number")` pairs of a pull request batch.
    References(Vec<(String, String)>),
    MergeMethod(MergeMethod),
    NewBranch(NewBranch),
    NewComment(NewComment),
    NewFile(NewFile),
    UpdatedFile(UpdatedFile),
    NewPullRequest(NewPullRequest),
    NewRelease(NewRelease),
    NewRepository(NewRepository),
    NewReview(NewReview),
    NewTag(NewTag),
    NewWebhook(NewWebhook),
    NewWorkflowDispatch(NewWorkflowDispatch),
    CommitFilters(CommitFilters),
    WorkflowRunFilters(WorkflowRunFilters),
    WorkflowJobFilters(WorkflowJobFilters),
}

impl Argument {
    /// The text, when the argument is one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    /// The integer, when the argument is one.
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(number) => Some(*number),
            _ => None,
        }
    }
}

impl From<&str> for Argument {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<Option<&str>> for Argument {
    fn from(value: Option<&str>) -> Self {
        value.map_or(Self::None, Self::from)
    }
}

impl From<i64> for Argument {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<u32> for Argument {
    fn from(value: u32) -> Self {
        Self::Int(i64::from(value))
    }
}

/// One provider call the fake answered.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedCall {
    /// The provider method (`createRepository`, `batch.repositories`, `commits.get`).
    pub method: String,
    /// Its arguments, positionally.
    pub arguments: Vec<Argument>,
}

type Calls = Arc<Mutex<Vec<(ProviderName, RecordedCall)>>>;

/// The seeds one fake provider shares with every per-call copy (`SeedStore`).
#[derive(Debug, Default)]
struct Seeds {
    user: Option<Owner>,
    repositories: Option<Vec<Repository>>,
    repository: Option<Repository>,
    created_repository: Option<Repository>,
    branches: Option<Vec<String>>,
    branch: BTreeMap<String, Branch>,
    commits: Option<Vec<Commit>>,
    commit: Option<Commit>,
    activity: Option<Vec<Activity>>,
    workflow_runs: Vec<WorkflowRun>,
    workflow_jobs: BTreeMap<String, Vec<WorkflowJob>>,
    dispatch_without_run_details: bool,
    pull_requests: Option<Vec<PullRequest>>,
    pull_request: Option<PullRequest>,
    issues: Option<Vec<Issue>>,
    issue: Option<Issue>,
    tags: Option<Vec<Tag>>,
    releases: Option<Vec<Release>>,
    release: Option<Release>,
    contents: Option<FileContent>,
    comparison: Option<Comparison>,
    contributors: Option<Vec<Contributor>>,
    languages: Option<Languages>,
    search_results: Option<Vec<Repository>>,
    comment: Option<Comment>,
    merge_commit: Option<String>,
    approval_state: Option<String>,
    submitted_review: Option<PullRequestReview>,
    reviews: Vec<PullRequestReview>,
    review_comments: Vec<PullRequestReviewComment>,
    installation: Option<Installation>,
    installations: Option<Vec<Installation>>,
    webhooks: Option<Vec<Webhook>>,
    created_webhook: Option<Webhook>,
    batch_repositories: Option<BatchResult<Repository>>,
    batch_languages: Option<BatchResult<Languages>>,
    batch_contents: Option<BatchResult<FileContent>>,
    batch_pull_requests: Option<BatchResult<PullRequest>>,
}

/// An in-memory provider: seeded answers, recorded calls, the real driver's rules
/// (`ProviderFake`). Clones share seeds and records; each `GitFake::provider` call hands out a
/// copy with its own credential.
#[derive(Clone)]
pub struct ProviderFake {
    name: ProviderName,
    seeds: Arc<Mutex<Seeds>>,
    calls: Calls,
    driver: Arc<dyn Provider>,
    config: Arc<GitConfig>,
    authentication: Arc<RwLock<Option<Credentials>>>,
}

impl fmt::Debug for ProviderFake {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderFake")
            .field("name", &self.name)
            .field("authentication", &self.credentials())
            .finish_non_exhaustive()
    }
}

macro_rules! seeder {
    ($(#[$meta:meta])* $name:ident, $field:ident, list $item:ty) => {
        $(#[$meta])*
        pub fn $name(&self, items: impl IntoIterator<Item = $item>) -> &Self {
            let items: Vec<$item> = items.into_iter().collect();
            self.seed(|seeds| seeds.$field = Some(items))
        }
    };
    ($(#[$meta:meta])* $name:ident, $field:ident, one $item:ty) => {
        $(#[$meta])*
        pub fn $name(&self, item: $item) -> &Self {
            self.seed(|seeds| seeds.$field = Some(item))
        }
    };
}

impl ProviderFake {
    fn new(name: ProviderName, calls: Calls, driver: Arc<dyn Provider>, config: Arc<GitConfig>) -> Self {
        Self {
            name,
            seeds: Arc::new(Mutex::new(Seeds::default())),
            calls,
            driver,
            config,
            authentication: Arc::new(RwLock::new(None)),
        }
    }

    /// An unauthenticated copy sharing the seeds and records (`fresh()`).
    fn fresh(&self) -> Self {
        Self {
            authentication: Arc::new(RwLock::new(None)),
            ..self.clone()
        }
    }

    fn seed(&self, change: impl FnOnce(&mut Seeds)) -> &Self {
        if let Ok(mut seeds) = self.seeds.lock() {
            change(&mut seeds);
        }
        self
    }

    fn read<T>(&self, read: impl FnOnce(&Seeds) -> T) -> T
    where
        T: Default,
    {
        self.seeds.lock().map_or_default(|seeds| read(&seeds))
    }

    seeder!(
        /// What `repositories()`, `installation_repositories()` and (unless search results are
        /// seeded) `search_repositories()` list.
        seed_repositories, repositories, list Repository
    );
    seeder!(
        /// What a commit query pages through.
        seed_commits, commits, list Commit
    );
    seeder!(
        /// What `commit()` answers, and what file writes answer.
        seed_commit, commit, one Commit
    );
    seeder!(
        /// What `user()` answers.
        seed_user, user, one Owner
    );
    seeder!(
        /// What `repository()` answers.
        seed_repository, repository, one Repository
    );
    seeder!(
        /// The repository `create_repository()` answers, instead of one built from the input.
        seed_created_repository, created_repository, one Repository
    );
    seeder!(
        /// The branch names `branches()` lists.
        seed_branches, branches, list String
    );
    seeder!(
        /// What `activity()` pages through, newest first as GitHub sends it.
        seed_activity, activity, list Activity
    );
    seeder!(
        /// What `pull_requests()` lists.
        seed_pull_requests, pull_requests, list PullRequest
    );
    seeder!(
        /// What `pull_request()` and `create_pull_request()` answer.
        seed_pull_request, pull_request, one PullRequest
    );
    seeder!(
        /// What `issues()` lists.
        seed_issues, issues, list Issue
    );
    seeder!(
        /// What `issue()` answers.
        seed_issue, issue, one Issue
    );
    seeder!(
        /// What `tags()` lists.
        seed_tags, tags, list Tag
    );
    seeder!(
        /// What `releases()` lists.
        seed_releases, releases, list Release
    );
    seeder!(
        /// What `release()` and `create_release()` answer.
        seed_release, release, one Release
    );
    seeder!(
        /// What `contents()` answers.
        seed_contents, contents, one FileContent
    );
    seeder!(
        /// What `compare()` answers.
        seed_comparison, comparison, one Comparison
    );
    seeder!(
        /// What `contributors()` lists.
        seed_contributors, contributors, list Contributor
    );
    seeder!(
        /// What `search_repositories()` lists.
        seed_search_results, search_results, list Repository
    );
    seeder!(
        /// What `comment()` answers.
        seed_comment, comment, one Comment
    );
    seeder!(
        /// The review `review_pull_request()` answers, instead of one built from the input.
        seed_submitted_review, submitted_review, one PullRequestReview
    );
    seeder!(
        /// What the installation lookups answer.
        seed_installation, installation, one Installation
    );
    seeder!(
        /// What `list_installations()` lists.
        seed_installations, installations, list Installation
    );
    seeder!(
        /// What `list_webhooks()` lists.
        seed_webhooks, webhooks, list Webhook
    );
    seeder!(
        /// The webhook `create_webhook()` answers, instead of one built from the input.
        seed_created_webhook, created_webhook, one Webhook
    );

    /// What `languages()` answers.
    pub fn seed_languages<S: Into<String>>(&self, languages: impl IntoIterator<Item = (S, i64)>) -> &Self {
        let languages: Languages = languages.into_iter().map(|(name, size)| (name.into(), size)).collect();
        self.seed(|seeds| seeds.languages = Some(languages))
    }

    /// One branch head `branch()` answers for its name.
    pub fn seed_branch(&self, branch: Branch) -> &Self {
        self.seed(|seeds| {
            seeds.branch.insert(branch.name.clone(), branch);
        })
    }

    /// The runs `runs()` and `run()` read, replacing any seeded or dispatched before.
    pub fn seed_workflow_runs(&self, runs: impl IntoIterator<Item = WorkflowRun>) -> &Self {
        let runs: Vec<WorkflowRun> = runs.into_iter().collect();
        self.seed(|seeds| seeds.workflow_runs = runs)
    }

    /// One run, upserted by id: what the next `run()` poll reads.
    pub fn seed_workflow_run(&self, run: WorkflowRun) -> &Self {
        self.seed(|seeds| upsert_run(&mut seeds.workflow_runs, run))
    }

    /// The jobs of one run, across its attempts.
    // Takes any id or number the way callers hold it; the `to_string` copy is the point.
    #[allow(clippy::needless_pass_by_value)]
    pub fn seed_workflow_jobs(&self, run_id: impl ToString, jobs: impl IntoIterator<Item = WorkflowJob>) -> &Self {
        let jobs: Vec<WorkflowJob> = jobs.into_iter().collect();
        self.seed(|seeds| {
            seeds.workflow_jobs.insert(run_id.to_string(), jobs);
        })
    }

    /// Answers `dispatch_workflow()` without the run it started, as GitHub Enterprise Server
    /// does; the run is still created.
    pub fn seed_dispatch_without_run_details(&self) -> &Self {
        self.seed(|seeds| seeds.dispatch_without_run_details = true)
    }

    /// The sha `merge_pull_request()` answers.
    pub fn seed_merge_commit(&self, sha: impl Into<String>) -> &Self {
        let sha = sha.into();
        self.seed(|seeds| seeds.merge_commit = Some(sha))
    }

    /// The review state `approve_pull_request()` answers (GitHub sends `APPROVED`).
    pub fn seed_approval_state(&self, state: impl Into<String>) -> &Self {
        let state = state.into();
        self.seed(|seeds| seeds.approval_state = Some(state))
    }

    /// What `pull_request_reviews()` reads back: the reviews and their inline comments.
    pub fn seed_pull_request_reviews(
        &self,
        reviews: impl IntoIterator<Item = PullRequestReview>,
        comments: impl IntoIterator<Item = PullRequestReviewComment>,
    ) -> &Self {
        let reviews: Vec<PullRequestReview> = reviews.into_iter().collect();
        let comments: Vec<PullRequestReviewComment> = comments.into_iter().collect();
        self.seed(|seeds| {
            seeds.reviews = reviews;
            seeds.review_comments = comments;
        })
    }

    /// What `batch().repositories()` answers.
    pub fn seed_batch_repositories(&self, result: BatchResult<Repository>) -> &Self {
        self.seed(|seeds| seeds.batch_repositories = Some(result))
    }

    /// What `batch().languages()` answers.
    pub fn seed_batch_languages(&self, result: BatchResult<Languages>) -> &Self {
        self.seed(|seeds| seeds.batch_languages = Some(result))
    }

    /// What `batch().contents()` answers.
    pub fn seed_batch_contents(&self, result: BatchResult<FileContent>) -> &Self {
        self.seed(|seeds| seeds.batch_contents = Some(result))
    }

    /// What `batch().pull_request()` answers.
    pub fn seed_batch_pull_requests(&self, result: BatchResult<PullRequest>) -> &Self {
        self.seed(|seeds| seeds.batch_pull_requests = Some(result))
    }

    fn credentials(&self) -> Option<Credentials> {
        self.authentication.read().ok().and_then(|slot| slot.clone())
    }

    fn record(&self, method: &str, arguments: Vec<Argument>) {
        if let Ok(mut calls) = self.calls.lock() {
            calls.push((
                self.name,
                RecordedCall {
                    method: method.to_owned(),
                    arguments,
                },
            ));
        }
    }

    fn ensure_supported(&self, feature: Feature) -> Result<(), GitError> {
        if self.supports(feature) {
            Ok(())
        } else {
            Err(GitError::feature_not_supported(feature.as_str(), self.name()))
        }
    }

    fn guard_authenticated(&self) -> Result<(), GitError> {
        if self.is_authenticated() {
            Ok(())
        } else {
            Err(CredentialsError::Missing {
                provider: self.name().to_owned(),
            }
            .into())
        }
    }

    fn guard_credential(&self, required: &str) -> Result<(), GitError> {
        self.guard_authenticated()?;
        let given = self.credentials().map(|credentials| credentials.kind());
        if given == Some(required) {
            return Ok(());
        }
        Err(CredentialsError::WrongCredentialType {
            provider: self.name().to_owned(),
            required: required.to_owned(),
            given: given.map(str::to_owned),
        }
        .into())
    }

    fn unseeded(&self, what: &str, seeder: &str) -> GitError {
        GitError::NotSeeded {
            what: what.to_owned(),
            provider: self.name().to_owned(),
            seeder: seeder.to_owned(),
        }
    }

    fn required<T: Clone>(
        &self,
        read: impl FnOnce(&Seeds) -> Option<T>,
        what: &str,
        seeder: &str,
    ) -> Result<T, GitError> {
        self.read(|seeds| read(seeds))
            .ok_or_else(|| self.unseeded(what, seeder))
    }

    fn seeded_installation(&self) -> Result<Installation, GitError> {
        self.required(
            |seeds| seeds.installation.clone(),
            "installation",
            "seed_installation()",
        )
    }

    fn seeded_pull_request(&self, number: i64) -> PullRequest {
        self.read(|seeds| {
            seeds
                .pull_request
                .clone()
                .or_else(|| seeds.pull_requests.as_ref().and_then(|items| items.first().cloned()))
        })
        .unwrap_or_else(|| PullRequest {
            provider: self.name,
            id: "fake".to_owned(),
            number,
            title: "fake".to_owned(),
            body: None,
            state: ResourceState::Open,
            source_branch: "feature".to_owned(),
            target_branch: "main".to_owned(),
            author: None,
            url: None,
            created_at: now(),
            draft: false,
            raw: serde_json::Value::Null,
            head_sha: None,
            head_repository: None,
        })
    }

    fn written_commit(&self, message: &str) -> Commit {
        self.read(|seeds| seeds.commit.clone()).unwrap_or_else(|| Commit {
            provider: self.name,
            sha: "fake-sha".to_owned(),
            message: message.to_owned(),
            author: fake_author(),
            url: None,
            commit_at: now(),
            raw: serde_json::Value::Null,
        })
    }

    fn list<T: Clone>(&self, read: impl FnOnce(&Seeds) -> Option<&Vec<T>>) -> Vec<T> {
        self.read(|seeds| read(seeds).cloned().unwrap_or_default())
    }
}

fn fake_author() -> Author {
    Author {
        name: "fake".to_owned(),
        email: String::new(),
        avatar: None,
        raw: serde_json::Value::Null,
    }
}

fn upsert_run(runs: &mut Vec<WorkflowRun>, run: WorkflowRun) {
    if let Some(existing) = runs.iter_mut().find(|existing| existing.id == run.id) {
        *existing = run;
    } else {
        runs.push(run);
    }
}

/// One page of a seeded list, sliced as the forge would page it.
fn page<T: Clone>(items: &[T], per_page: u32, page: u32, total: Option<i64>) -> Page<T> {
    let size = usize::try_from(per_page).unwrap_or(usize::MAX);
    let start = usize::try_from(page.max(1) - 1).unwrap_or(0).saturating_mul(size);
    Page {
        items: items.iter().skip(start).take(size).cloned().collect(),
        per_page,
        page,
        has_more: items.len() > start.saturating_add(size),
        next_cursor: None,
        total,
    }
}

/// `main` as GitHub reads it in a ref filter: `refs/heads/main`.
fn full_ref(r#ref: &str) -> String {
    if r#ref.starts_with("refs/") {
        r#ref.to_owned()
    } else {
        format!("refs/heads/{ref}")
    }
}

/// Whether a run belongs to a workflow named by file (`deploy.yml`) or by numeric id.
fn run_of_workflow(run: &WorkflowRun, workflow: &str) -> bool {
    if is_digits(workflow) {
        return run.workflow_id == workflow;
    }
    let path = run.path.split('@').next().unwrap_or_default();
    path.rsplit('/').next().unwrap_or_default() == workflow
}

fn run_matches(run: &WorkflowRun, filters: &WorkflowRunFilters) -> bool {
    let at = |value: &Option<String>| value.as_deref().and_then(parse_time).map(|time| time.timestamp());
    let created = run.created_at.timestamp();
    filters
        .branch
        .as_ref()
        .is_none_or(|branch| run.head_branch.as_ref() == Some(branch))
        && filters.event.as_ref().is_none_or(|event| &run.event == event)
        && filters.status.as_ref().is_none_or(|status| {
            run.status.as_str() == status || run.conclusion.is_some_and(|conclusion| conclusion.as_str() == status)
        })
        && filters
            .actor
            .as_ref()
            .is_none_or(|actor| run.actor.as_ref().is_some_and(|owner| &owner.name == actor))
        && filters.head_sha.as_ref().is_none_or(|sha| &run.head_sha == sha)
        && at(&filters.created_after).is_none_or(|after| created >= after)
        && at(&filters.created_before).is_none_or(|before| created <= before)
}

fn run_number(id: &str) -> i64 {
    id.parse().unwrap_or(0)
}

#[async_trait]
impl Provider for ProviderFake {
    fn provider_name(&self) -> ProviderName {
        self.name
    }

    fn settings(&self) -> Arc<GitConfig> {
        Arc::clone(&self.config)
    }

    fn features(&self) -> Vec<Feature> {
        self.driver.features()
    }

    fn authentication_methods(&self) -> Vec<&'static str> {
        self.driver.authentication_methods()
    }

    fn authenticate(&self, credentials: Credentials) -> Result<(), GitError> {
        crate::providers::guard_credentials_kind(self, &credentials)?;
        if let Ok(mut slot) = self.authentication.write() {
            *slot = Some(credentials);
        }
        Ok(())
    }

    fn is_authenticated(&self) -> bool {
        self.credentials().is_some()
    }

    fn detached(&self) -> Option<Arc<dyn Provider>> {
        Some(Arc::new(self.fresh()))
    }

    fn listed_webhook_events(&self, events: &[String]) -> Vec<String> {
        self.driver.listed_webhook_events(events)
    }

    fn validate_commit_filters(&self, filters: &CommitFilters) -> Result<(), GitError> {
        self.driver.validate_commit_filters(filters)
    }

    fn validate_comment(&self, data: &NewComment) -> Result<(), GitError> {
        self.driver.validate_comment(data)
    }

    fn validate_new_repository(&self, data: &NewRepository) -> Result<(), GitError> {
        self.driver.validate_new_repository(data)
    }

    fn validate_new_webhook(&self, data: &NewWebhook) -> Result<(), GitError> {
        self.driver.validate_new_webhook(data)
    }

    fn pull_request_page_size(&self, per_page: i64) -> Result<u32, GitError> {
        self.driver.pull_request_page_size(per_page)
    }

    fn clone_username(&self, username: &str, credentials: &Credentials) -> String {
        self.driver.clone_username(username, credentials)
    }

    async fn user(&self) -> Result<Owner, GitError> {
        self.record("user", Vec::new());
        Ok(self.read(|seeds| seeds.user.clone()).unwrap_or_else(|| Owner {
            id: "fake".to_owned(),
            name: "fake".to_owned(),
            avatar: None,
            raw: serde_json::Value::Null,
        }))
    }

    async fn repositories(&self, per_page: i64) -> Result<Page<Repository>, GitError> {
        self.ensure_supported(Feature::ListRepositories)?;
        let size = page_size(per_page)?;
        self.record("repositories", vec![per_page.into()]);
        Ok(page(&self.list(|seeds| seeds.repositories.as_ref()), size, 1, None))
    }

    fn all_repositories(&self, per_page: i64) -> PageStream<Repository> {
        if let Err(error) = self.ensure_supported(Feature::ListRepositories) {
            return crate::providers::error_stream(error);
        }
        self.record("allRepositories", vec![per_page.into()]);
        let items = self.list(|seeds| seeds.repositories.as_ref());
        lazy_list(per_page, items)
    }

    async fn installation_repositories(&self, per_page: i64) -> Result<Page<Repository>, GitError> {
        self.ensure_supported(Feature::ListInstallationRepositories)?;
        self.guard_credential("GithubAppToken")?;
        let size = page_size(per_page)?;
        self.record("installationRepositories", vec![per_page.into()]);
        Ok(page(&self.list(|seeds| seeds.repositories.as_ref()), size, 1, None))
    }

    fn all_installation_repositories(&self, per_page: i64) -> PageStream<Repository> {
        if let Err(error) = self
            .ensure_supported(Feature::ListInstallationRepositories)
            .and_then(|()| self.guard_credential("GithubAppToken"))
        {
            return crate::providers::error_stream(error);
        }
        self.record("allInstallationRepositories", vec![per_page.into()]);
        let items = self.list(|seeds| seeds.repositories.as_ref());
        lazy_list(per_page, items)
    }

    async fn installation(&self, id: &str) -> Result<Installation, GitError> {
        self.ensure_supported(Feature::FindInstallation)?;
        self.guard_credential("GithubApp")?;
        self.record("installation", vec![id.into()]);
        self.seeded_installation()
    }

    async fn list_installations(&self, per_page: i64) -> Result<Page<Installation>, GitError> {
        self.ensure_supported(Feature::ListInstallations)?;
        self.guard_credential("GithubApp")?;
        let size = page_size(per_page)?;
        self.record("listInstallations", vec![per_page.into()]);
        let items = self.read(|seeds| {
            seeds
                .installations
                .clone()
                .or_else(|| seeds.installation.clone().map(|installation| vec![installation]))
                .unwrap_or_default()
        });
        Ok(page(&items, size, 1, None))
    }

    async fn organization_installation(&self, organization: &str) -> Result<Installation, GitError> {
        self.ensure_supported(Feature::FindInstallation)?;
        self.guard_credential("GithubApp")?;
        self.record("organizationInstallation", vec![organization.into()]);
        self.seeded_installation()
    }

    async fn user_installation(&self, login: &str) -> Result<Installation, GitError> {
        self.ensure_supported(Feature::FindInstallation)?;
        self.guard_credential("GithubApp")?;
        self.record("userInstallation", vec![login.into()]);
        self.seeded_installation()
    }

    fn install_url(&self, state: Option<&str>) -> Result<String, GitError> {
        if !self.supports(Feature::FindInstallation) {
            return Err(GitError::feature_not_supported("installUrl", self.name()));
        }
        let slug = self
            .config
            .provider(self.name)
            .app_slug
            .clone()
            .filter(|slug| !slug.trim().is_empty())
            .ok_or_else(|| CredentialsError::MissingAppConfig {
                provider: self.name.key().to_owned(),
                key: "slug".to_owned(),
            })?;
        self.record("installUrl", vec![state.into()]);
        let url = format!("https://fake/apps/{}/installations/new", rawurlencode(&slug));
        Ok(match state.filter(|state| !state.is_empty()) {
            Some(state) => format!("{url}?state={}", urlencode(state)),
            None => url,
        })
    }

    async fn repository(&self, path: &str) -> Result<Repository, GitError> {
        self.ensure_supported(Feature::FindRepository)?;
        self.record("repository", vec![path.into()]);
        self.required(|seeds| seeds.repository.clone(), "repository", "seed_repository()")
    }

    async fn branches(&self, path: &str, per_page: i64) -> Result<Page<String>, GitError> {
        self.ensure_supported(Feature::ListRepositoryBranches)?;
        let size = page_size(per_page)?;
        self.record("branches", vec![path.into(), per_page.into()]);
        Ok(page(&self.list(|seeds| seeds.branches.as_ref()), size, 1, None))
    }

    async fn branch(&self, path: &str, name: &str) -> Result<Branch, GitError> {
        self.ensure_supported(Feature::FindBranch)?;
        self.record("branch", vec![path.into(), name.into()]);
        self.read(|seeds| seeds.branch.get(name).cloned())
            .ok_or_else(|| self.unseeded(&format!("branch [{name}]"), "seed_branch()"))
    }

    async fn commit(&self, path: &str, commit: &str) -> Result<Commit, GitError> {
        self.ensure_supported(Feature::FindCommit)?;
        self.record("commit", vec![path.into(), commit.into()]);
        self.required(|seeds| seeds.commit.clone(), "commit", "seed_commit()")
    }

    fn commits(&self, path: &str) -> Result<CommitQuery, GitError> {
        self.ensure_supported(Feature::ListCommits)?;
        self.record("commits", vec![path.into()]);
        let fake = self.clone();
        Ok(CommitQuery::new(Arc::new(
            move |filters: CommitFilters, page_number, per_page| {
                let fake = fake.clone();
                async move {
                    fake.validate_commit_filters(&filters)?;
                    let size = page_size(i64::from(per_page))?;
                    fake.record(
                        "commits.get",
                        vec![Argument::CommitFilters(filters), page_number.into(), per_page.into()],
                    );
                    Ok(page(
                        &fake.list(|seeds| seeds.commits.as_ref()),
                        size,
                        page_number,
                        None,
                    ))
                }
                .boxed()
            },
        )))
    }

    async fn pull_requests(&self, path: &str, state: &str, per_page: i64) -> Result<Page<PullRequest>, GitError> {
        self.ensure_supported(Feature::ListPullRequests)?;
        let size = self.pull_request_page_size(per_page)?;
        self.record("pullRequests", vec![path.into(), state.into(), per_page.into()]);
        Ok(page(&self.list(|seeds| seeds.pull_requests.as_ref()), size, 1, None))
    }

    async fn pull_request(&self, path: &str, number: i64) -> Result<PullRequest, GitError> {
        self.ensure_supported(Feature::FindPullRequest)?;
        self.record("pullRequest", vec![path.into(), number.into()]);
        Ok(self.seeded_pull_request(number))
    }

    async fn issues(&self, path: &str, state: &str, per_page: i64) -> Result<Page<Issue>, GitError> {
        self.ensure_supported(Feature::ListIssues)?;
        let size = page_size(per_page)?;
        self.record("issues", vec![path.into(), state.into(), per_page.into()]);
        Ok(page(&self.list(|seeds| seeds.issues.as_ref()), size, 1, None))
    }

    async fn issue(&self, path: &str, number: i64) -> Result<Issue, GitError> {
        self.ensure_supported(Feature::FindIssue)?;
        self.record("issue", vec![path.into(), number.into()]);
        self.required(
            |seeds| {
                seeds
                    .issue
                    .clone()
                    .or_else(|| seeds.issues.as_ref().and_then(|items| items.first().cloned()))
            },
            "issue",
            "seed_issue()",
        )
    }

    async fn tags(&self, path: &str, per_page: i64) -> Result<Page<Tag>, GitError> {
        self.ensure_supported(Feature::ListTags)?;
        let size = page_size(per_page)?;
        self.record("tags", vec![path.into(), per_page.into()]);
        Ok(page(&self.list(|seeds| seeds.tags.as_ref()), size, 1, None))
    }

    async fn releases(&self, path: &str, per_page: i64) -> Result<Page<Release>, GitError> {
        self.ensure_supported(Feature::ListReleases)?;
        let size = page_size(per_page)?;
        self.record("releases", vec![path.into(), per_page.into()]);
        Ok(page(&self.list(|seeds| seeds.releases.as_ref()), size, 1, None))
    }

    async fn release(&self, path: &str, tag_or_id: &str) -> Result<Release, GitError> {
        self.ensure_supported(Feature::FindRelease)?;
        self.record("release", vec![path.into(), tag_or_id.into()]);
        self.required(
            |seeds| {
                seeds
                    .release
                    .clone()
                    .or_else(|| seeds.releases.as_ref().and_then(|items| items.first().cloned()))
            },
            "release",
            "seed_release()",
        )
    }

    async fn contents(&self, path: &str, file_path: &str, r#ref: Option<&str>) -> Result<FileContent, GitError> {
        self.ensure_supported(Feature::FileContents)?;
        self.record("contents", vec![path.into(), file_path.into(), r#ref.into()]);
        self.required(|seeds| seeds.contents.clone(), "contents", "seed_contents()")
    }

    async fn compare(&self, path: &str, base: &str, head: &str) -> Result<Comparison, GitError> {
        self.ensure_supported(Feature::Compare)?;
        self.record("compare", vec![path.into(), base.into(), head.into()]);
        Ok(self
            .read(|seeds| seeds.comparison.clone())
            .unwrap_or_else(|| Comparison {
                base: base.to_owned(),
                head: head.to_owned(),
                ahead_by: 0,
                behind_by: 0,
                files: Vec::new(),
                raw: serde_json::Value::Null,
                status: Some(ComparisonStatus::Identical),
                total_commits: Some(0),
                commits: Vec::new(),
            }))
    }

    async fn contributors(&self, path: &str, per_page: i64) -> Result<Page<Contributor>, GitError> {
        self.ensure_supported(Feature::ListContributors)?;
        let size = page_size(per_page)?;
        self.record("contributors", vec![path.into(), per_page.into()]);
        Ok(page(&self.list(|seeds| seeds.contributors.as_ref()), size, 1, None))
    }

    async fn activity(
        &self,
        path: &str,
        r#ref: Option<&str>,
        per_page: i64,
        cursor: Option<&str>,
    ) -> Result<Page<Activity>, GitError> {
        self.ensure_supported(Feature::RepositoryActivity)?;
        let size = page_size(per_page)?;
        let offset = match cursor {
            None => 0,
            Some(cursor) => cursor
                .strip_prefix("fake:")
                .filter(|offset| is_digits(offset))
                .and_then(|offset| offset.parse::<usize>().ok())
                .ok_or_else(|| {
                    GitError::invalid_argument(format!(
                        "[{cursor}] is not a cursor the fake handed out; pass a page's nextCursor back."
                    ))
                })?,
        };
        self.record(
            "activity",
            vec![path.into(), r#ref.into(), per_page.into(), cursor.into()],
        );
        let wanted = r#ref.map(full_ref);
        let matching: Vec<Activity> = self
            .list(|seeds| seeds.activity.as_ref())
            .into_iter()
            .filter(|activity| {
                wanted
                    .as_ref()
                    .is_none_or(|wanted| &full_ref(&activity.r#ref) == wanted)
            })
            .collect();
        let size_usize = usize::try_from(size).unwrap_or(usize::MAX);
        let more = matching.len() > offset.saturating_add(size_usize);
        Ok(Page {
            items: matching.into_iter().skip(offset).take(size_usize).collect(),
            per_page: size,
            page: 1,
            has_more: more,
            next_cursor: more.then(|| format!("fake:{}", offset.saturating_add(size_usize))),
            total: None,
        })
    }

    async fn languages(&self, path: &str) -> Result<Languages, GitError> {
        self.ensure_supported(Feature::Languages)?;
        self.record("languages", vec![path.into()]);
        Ok(self.read(|seeds| seeds.languages.clone()).unwrap_or_default())
    }

    async fn search_repositories(&self, query: &str, per_page: i64) -> Result<Page<Repository>, GitError> {
        self.ensure_supported(Feature::SearchRepositories)?;
        let size = page_size(per_page)?;
        self.record("searchRepositories", vec![query.into(), per_page.into()]);
        let items = self.read(|seeds| {
            seeds
                .search_results
                .clone()
                .or_else(|| seeds.repositories.clone())
                .unwrap_or_default()
        });
        Ok(page(&items, size, 1, None))
    }

    async fn dispatch_workflow(&self, path: &str, data: NewWorkflowDispatch) -> Result<DispatchedWorkflow, GitError> {
        data.validate()?;
        self.ensure_supported(Feature::DispatchWorkflow)?;
        self.guard_authenticated()?;
        let dispatched_at = now();
        self.record(
            "dispatchWorkflow",
            vec![path.into(), Argument::NewWorkflowDispatch(data.clone())],
        );
        let (runs, branches) = self.read(|seeds| (seeds.workflow_runs.clone(), seeds.branch.clone()));
        let next = runs
            .iter()
            .filter(|run| is_digits(&run.id))
            .map(|run| run_number(&run.id))
            .max()
            .unwrap_or(0)
            + 1;
        let id = next.to_string();
        let sibling = runs.iter().find(|run| run_of_workflow(run, &data.workflow));
        let branch = data
            .r#ref
            .strip_prefix("refs/heads/")
            .or_else(|| data.r#ref.strip_prefix("refs/tags/"))
            .unwrap_or(&data.r#ref)
            .to_owned();
        let url = format!("https://fake/{path}/actions/runs/{id}");
        let numeric = is_digits(&data.workflow);
        let run = WorkflowRun {
            provider: self.name,
            id: id.clone(),
            workflow_id: if numeric {
                data.workflow.clone()
            } else {
                sibling.map_or_default(|run| run.workflow_id.clone())
            },
            display_title: data.workflow.clone(),
            status: WorkflowStatus::Queued,
            event: "workflow_dispatch".to_owned(),
            path: if numeric {
                sibling.map_or_default(|run| run.path.clone())
            } else {
                format!(".github/workflows/{}", data.workflow)
            },
            head_sha: branches
                .get(&branch)
                .map_or_else(|| "fake-sha".to_owned(), |head| head.sha.clone()),
            created_at: dispatched_at.clone(),
            updated_at: dispatched_at.clone(),
            conclusion: None,
            name: None,
            head_branch: Some(branch),
            head_repository: Some(path.to_owned()),
            run_number: runs
                .iter()
                .filter(|run| run_of_workflow(run, &data.workflow))
                .map(|run| run.run_number)
                .max()
                .unwrap_or(0)
                .max(0)
                + 1,
            run_attempt: 1,
            actor: None,
            triggering_actor: None,
            url: Some(url.clone()),
            run_started_at: Some(dispatched_at.clone()),
            raw: serde_json::Value::Null,
        };
        self.seed_workflow_run(run);
        let details = !self.read(|seeds| seeds.dispatch_without_run_details);
        Ok(DispatchedWorkflow {
            provider: self.name,
            workflow: data.workflow,
            r#ref: data.r#ref,
            run_id: details.then(|| id.clone()),
            api_url: details.then(|| format!("https://fake/repos/{path}/actions/runs/{id}")),
            url: details.then_some(url),
            dispatched_at,
            raw: serde_json::Value::Null,
        })
    }

    fn workflow_runs(&self, path: &str, workflow: Option<&str>) -> Result<WorkflowRunQuery, GitError> {
        self.ensure_supported(Feature::ListWorkflowRuns)?;
        self.record("workflowRuns", vec![path.into(), workflow.into()]);
        let fake = self.clone();
        let workflow = workflow.map(str::to_owned);
        Ok(WorkflowRunQuery::new(Arc::new(
            move |filters: WorkflowRunFilters, page_number, per_page| {
                let fake = fake.clone();
                let workflow = workflow.clone();
                async move {
                    let size = page_size(i64::from(per_page))?;
                    fake.record(
                        "workflowRuns.get",
                        vec![
                            Argument::WorkflowRunFilters(filters.clone()),
                            page_number.into(),
                            per_page.into(),
                        ],
                    );
                    let mut runs: Vec<WorkflowRun> = fake
                        .read(|seeds| seeds.workflow_runs.clone())
                        .into_iter()
                        .filter(|run| {
                            workflow
                                .as_deref()
                                .is_none_or(|workflow| run_of_workflow(run, workflow))
                                && run_matches(run, &filters)
                        })
                        .collect();
                    runs.sort_by(|a, b| {
                        b.created_at
                            .timestamp()
                            .cmp(&a.created_at.timestamp())
                            .then_with(|| run_number(&b.id).cmp(&run_number(&a.id)))
                    });
                    let total = i64::try_from(runs.len()).unwrap_or(i64::MAX);
                    Ok(page(&runs, size, page_number, Some(total)))
                }
                .boxed()
            },
        )))
    }

    async fn workflow_run(&self, path: &str, id: &str) -> Result<WorkflowRun, GitError> {
        self.ensure_supported(Feature::FindWorkflowRun)?;
        self.record("workflowRun", vec![path.into(), id.into()]);
        self.read(|seeds| seeds.workflow_runs.iter().find(|run| run.id == id).cloned())
            .ok_or_else(|| self.unseeded(&format!("workflow run [{id}]"), "seed_workflow_run()"))
    }

    fn workflow_jobs(&self, path: &str, run_id: &str) -> Result<WorkflowJobQuery, GitError> {
        self.ensure_supported(Feature::ListWorkflowJobs)?;
        self.record("workflowJobs", vec![path.into(), run_id.into()]);
        let fake = self.clone();
        let run_id = run_id.to_owned();
        Ok(WorkflowJobQuery::new(Arc::new(
            move |filters: WorkflowJobFilters, page_number, per_page| {
                let fake = fake.clone();
                let run_id = run_id.clone();
                async move {
                    let size = page_size(i64::from(per_page))?;
                    fake.record(
                        "workflowJobs.get",
                        vec![
                            Argument::WorkflowJobFilters(filters.clone()),
                            page_number.into(),
                            per_page.into(),
                        ],
                    );
                    let jobs = fake.read(|seeds| seeds.workflow_jobs.get(&run_id).cloned().unwrap_or_default());
                    let attempt = match (filters.attempt, filters.all_attempts) {
                        (Some(attempt), _) => Some(i64::from(attempt)),
                        (None, true) => None,
                        (None, false) => Some(jobs.iter().map(|job| job.run_attempt).max().unwrap_or(0).max(0)),
                    };
                    let jobs: Vec<WorkflowJob> = jobs
                        .into_iter()
                        .filter(|job| attempt.is_none_or(|attempt| job.run_attempt == attempt))
                        .collect();
                    let total = i64::try_from(jobs.len()).unwrap_or(i64::MAX);
                    Ok(page(&jobs, size, page_number, Some(total)))
                }
                .boxed()
            },
        )))
    }

    async fn cancel_workflow_run(&self, path: &str, run_id: &str) -> Result<bool, GitError> {
        self.ensure_supported(Feature::CancelWorkflowRun)?;
        self.guard_authenticated()?;
        self.record("cancelWorkflowRun", vec![path.into(), run_id.into()]);
        let completed = self.read(|seeds| {
            seeds
                .workflow_runs
                .iter()
                .any(|run| run.id == run_id && run.is_completed())
        });
        Ok(!completed)
    }

    async fn create_repository(&self, data: NewRepository) -> Result<Repository, GitError> {
        data.validate()?;
        self.ensure_supported(Feature::CreateRepository)?;
        if data.template.is_some() {
            self.ensure_supported(Feature::GenerateFromTemplate)?;
        }
        self.validate_new_repository(&data)?;
        self.guard_authenticated()?;
        self.record("createRepository", vec![Argument::NewRepository(data.clone())]);
        if let Some(seeded) = self.read(|seeds| seeds.created_repository.clone()) {
            return Ok(seeded);
        }
        let default_branch = data.default_branch.clone().unwrap_or_else(|| {
            if data.auto_init || data.template.is_some() {
                "main".to_owned()
            } else {
                String::new()
            }
        });
        Ok(Repository {
            provider: self.name,
            id: "fake".to_owned(),
            path: data
                .owner
                .as_ref()
                .map_or_else(|| data.name.clone(), |owner| format!("{owner}/{}", data.name)),
            name: data.name.clone(),
            description: data.description.clone(),
            default_branch,
            owner: Owner {
                id: "fake".to_owned(),
                name: data.owner.clone().unwrap_or_else(|| "fake".to_owned()),
                avatar: None,
                raw: serde_json::Value::Null,
            },
            created_at: now(),
            last_activity_at: now(),
            raw: serde_json::Value::Null,
            private: Some(data.private),
            language: None,
            web_url: None,
        })
    }

    async fn create_branch(&self, path: &str, data: NewBranch) -> Result<String, GitError> {
        data.validate()?;
        self.ensure_supported(Feature::CreateBranch)?;
        self.guard_authenticated()?;
        let name = data.name.clone();
        self.record("createBranch", vec![path.into(), Argument::NewBranch(data)]);
        Ok(format!("refs/heads/{name}"))
    }

    async fn create_file(&self, path: &str, data: NewFile) -> Result<Commit, GitError> {
        data.validate()?;
        self.ensure_supported(Feature::CreateFile)?;
        self.guard_authenticated()?;
        let message = data.message.clone();
        self.record("createFile", vec![path.into(), Argument::NewFile(data)]);
        Ok(self.written_commit(&message))
    }

    async fn update_file(&self, path: &str, data: UpdatedFile) -> Result<Commit, GitError> {
        data.validate()?;
        self.ensure_supported(Feature::UpdateFile)?;
        self.guard_authenticated()?;
        let message = data.message.clone();
        self.record("updateFile", vec![path.into(), Argument::UpdatedFile(data)]);
        Ok(self.written_commit(&message))
    }

    async fn create_pull_request(&self, path: &str, data: NewPullRequest) -> Result<PullRequest, GitError> {
        data.validate()?;
        self.ensure_supported(Feature::CreatePullRequest)?;
        self.guard_authenticated()?;
        self.record(
            "createPullRequest",
            vec![path.into(), Argument::NewPullRequest(data.clone())],
        );
        Ok(self
            .read(|seeds| seeds.pull_request.clone())
            .unwrap_or_else(|| PullRequest {
                provider: self.name,
                id: "fake".to_owned(),
                number: 1,
                title: data.title,
                body: data.body,
                state: ResourceState::Open,
                source_branch: data.head,
                target_branch: data.base,
                author: None,
                url: None,
                created_at: now(),
                draft: false,
                raw: serde_json::Value::Null,
                head_sha: None,
                head_repository: None,
            }))
    }

    async fn close_pull_request(&self, path: &str, number: i64) -> Result<PullRequest, GitError> {
        self.ensure_supported(Feature::ClosePullRequest)?;
        self.guard_authenticated()?;
        self.record("closePullRequest", vec![path.into(), number.into()]);
        Ok(PullRequest {
            state: ResourceState::Closed,
            ..self.seeded_pull_request(number)
        })
    }

    async fn approve_pull_request(&self, path: &str, number: i64, body: Option<&str>) -> Result<String, GitError> {
        self.ensure_supported(Feature::ApprovePullRequest)?;
        self.guard_authenticated()?;
        self.record("approvePullRequest", vec![path.into(), number.into(), body.into()]);
        Ok(self
            .read(|seeds| seeds.approval_state.clone())
            .unwrap_or_else(|| "APPROVED".to_owned()))
    }

    async fn review_pull_request(
        &self,
        path: &str,
        number: i64,
        data: NewReview,
    ) -> Result<PullRequestReview, GitError> {
        data.validate()?;
        self.ensure_supported(Feature::ReviewPullRequest)?;
        self.guard_authenticated()?;
        self.record(
            "reviewPullRequest",
            vec![path.into(), number.into(), Argument::NewReview(data.clone())],
        );
        Ok(self
            .read(|seeds| seeds.submitted_review.clone())
            .unwrap_or_else(|| PullRequestReview {
                provider: self.name,
                id: "fake-review".to_owned(),
                state: match data.event {
                    ReviewEvent::Approve => "APPROVED",
                    ReviewEvent::RequestChanges => "CHANGES_REQUESTED",
                    ReviewEvent::Comment => "COMMENTED",
                }
                .to_owned(),
                body: data.body,
                author: Some(fake_author()),
                url: None,
                submitted_at: Some(now()),
                raw: serde_json::Value::Null,
            }))
    }

    async fn pull_request_reviews(
        &self,
        path: &str,
        number: i64,
        per_page: i64,
        max_pages: u32,
    ) -> Result<PullRequestReviews, GitError> {
        self.ensure_supported(Feature::ListPullRequestReviews)?;
        page_size(per_page)?;
        self.record(
            "pullRequestReviews",
            vec![path.into(), number.into(), per_page.into(), max_pages.into()],
        );
        Ok(self.read(|seeds| PullRequestReviews {
            reviews: seeds.reviews.clone(),
            comments: seeds.review_comments.clone(),
        }))
    }

    async fn merge_pull_request(
        &self,
        path: &str,
        number: i64,
        method: MergeMethod,
        sha: Option<&str>,
        title: Option<&str>,
        message: Option<&str>,
    ) -> Result<String, GitError> {
        self.ensure_supported(Feature::MergePullRequest)?;
        self.guard_authenticated()?;
        self.record(
            "mergePullRequest",
            vec![
                path.into(),
                number.into(),
                Argument::MergeMethod(method),
                sha.into(),
                title.into(),
                message.into(),
            ],
        );
        Ok(self
            .read(|seeds| seeds.merge_commit.clone())
            .unwrap_or_else(|| "fake-merge-sha".to_owned()))
    }

    async fn comment(&self, path: &str, data: NewComment) -> Result<Comment, GitError> {
        data.validate()?;
        self.ensure_supported(Feature::CreateComment)?;
        self.validate_comment(&data)?;
        self.guard_authenticated()?;
        self.record("comment", vec![path.into(), Argument::NewComment(data.clone())]);
        Ok(self.read(|seeds| seeds.comment.clone()).unwrap_or_else(|| Comment {
            id: "fake".to_owned(),
            body: data.body,
            author: Some(fake_author()),
            url: None,
            created_at: now(),
        }))
    }

    async fn create_release(&self, path: &str, data: NewRelease) -> Result<Release, GitError> {
        data.validate()?;
        self.ensure_supported(Feature::CreateRelease)?;
        self.guard_authenticated()?;
        self.record("createRelease", vec![path.into(), Argument::NewRelease(data.clone())]);
        Ok(self.read(|seeds| seeds.release.clone()).unwrap_or_else(|| Release {
            provider: self.name,
            id: "fake".to_owned(),
            tag_name: data.tag_name,
            name: data.name,
            body: data.body,
            draft: data.draft,
            prerelease: data.prerelease,
            url: None,
            created_at: Some(now()),
            raw: serde_json::Value::Null,
        }))
    }

    async fn create_tag(&self, path: &str, data: NewTag) -> Result<Tag, GitError> {
        data.validate()?;
        self.ensure_supported(Feature::CreateTag)?;
        self.guard_authenticated()?;
        self.record("createTag", vec![path.into(), Argument::NewTag(data.clone())]);
        // The real drivers answer with the commit the ref points at: a full sha as it is, else the
        // seeded head of that branch, the seeded commit, or a stand-in sha.
        let sha = if data.r#ref.len() == 40 && data.r#ref.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            data.r#ref.clone()
        } else {
            self.read(|seeds| {
                seeds
                    .branch
                    .get(&data.r#ref)
                    .map(|branch| branch.sha.clone())
                    .or_else(|| seeds.commit.as_ref().map(|commit| commit.sha.clone()))
            })
            .unwrap_or_else(|| FAKE_SHA.to_owned())
        };
        Ok(Tag {
            provider: self.name,
            name: data.name,
            sha: Some(sha),
            url: None,
            raw: serde_json::Value::Null,
        })
    }

    async fn create_webhook(&self, path: &str, data: NewWebhook) -> Result<Webhook, GitError> {
        data.validate()?;
        self.ensure_supported(Feature::CreateWebhook)?;
        self.validate_new_webhook(&data)?;
        self.guard_authenticated()?;
        self.record("createWebhook", vec![path.into(), Argument::NewWebhook(data.clone())]);
        Ok(self
            .read(|seeds| seeds.created_webhook.clone())
            .unwrap_or_else(|| Webhook {
                provider: self.name,
                // An id of the provider's shape, so `Webhooks::delete` takes it as the drivers' do.
                id: if self.name == ProviderName::Bitbucket {
                    FAKE_BITBUCKET_WEBHOOK_ID.to_owned()
                } else {
                    "1".to_owned()
                },
                url: data.url,
                events: data.events,
                active: data.active,
                raw: serde_json::Value::Null,
            }))
    }

    async fn delete_webhook(&self, path: &str, id: &str) -> Result<(), GitError> {
        self.ensure_supported(Feature::DeleteWebhook)?;
        crate::support::path_guard::webhook_id(self.name, id)?;
        self.guard_authenticated()?;
        self.record("deleteWebhook", vec![path.into(), id.into()]);
        Ok(())
    }

    async fn list_webhooks(&self, path: &str) -> Result<Vec<Webhook>, GitError> {
        self.ensure_supported(Feature::ListWebhooks)?;
        self.guard_authenticated()?;
        self.record("listWebhooks", vec![path.into()]);
        Ok(self.list(|seeds| seeds.webhooks.as_ref()))
    }

    async fn clone_url_for_repository(
        &self,
        path: &str,
        username: &str,
        credentials: &Credentials,
    ) -> Result<String, GitError> {
        self.record("cloneUrlForRepository", vec![path.into(), username.into()]);
        if matches!(credentials, Credentials::GithubApp(_)) {
            return Err(CredentialsError::WrongCredentialType {
                provider: self.name().to_owned(),
                required: "GithubAppToken".to_owned(),
                given: Some("GithubApp".to_owned()),
            }
            .into());
        }
        let secret = match credentials {
            Credentials::GithubAppToken(_) => "ghs_fake",
            Credentials::OauthToken(_) => "fake-refreshed",
            other => other.static_secret().unwrap_or_default(),
        };
        let user = self.clone_username(username, credentials);
        build_clone_url_on("https", "fake", &user, secret, path)
    }

    async fn batch_repositories(&self, paths: Vec<String>) -> Result<BatchResult<Repository>, GitError> {
        self.ensure_supported(Feature::FindRepository)?;
        self.record("batch.repositories", vec![Argument::Texts(paths)]);
        Ok(self
            .read(|seeds| seeds.batch_repositories.clone())
            .unwrap_or_else(empty_batch))
    }

    async fn batch_languages(&self, paths: Vec<String>) -> Result<BatchResult<Languages>, GitError> {
        self.ensure_supported(Feature::Languages)?;
        self.record("batch.languages", vec![Argument::Texts(paths)]);
        Ok(self
            .read(|seeds| seeds.batch_languages.clone())
            .unwrap_or_else(empty_batch))
    }

    async fn batch_contents(
        &self,
        path: &str,
        file_paths: Vec<String>,
        r#ref: Option<&str>,
    ) -> Result<BatchResult<FileContent>, GitError> {
        self.ensure_supported(Feature::FileContents)?;
        self.record(
            "batch.contents",
            vec![path.into(), Argument::Texts(file_paths), r#ref.into()],
        );
        Ok(self
            .read(|seeds| seeds.batch_contents.clone())
            .unwrap_or_else(empty_batch))
    }

    async fn batch_pull_requests(
        &self,
        references: Vec<(String, String)>,
    ) -> Result<BatchResult<PullRequest>, GitError> {
        self.ensure_supported(Feature::FindPullRequest)?;
        self.record("batch.pullRequest", vec![Argument::References(references)]);
        Ok(self
            .read(|seeds| seeds.batch_pull_requests.clone())
            .unwrap_or_else(empty_batch))
    }
}

fn empty_batch<T>() -> BatchResult<T> {
    BatchResult {
        results: Vec::new(),
        errors: Vec::new(),
    }
}

/// The seeded items as a stream, refusing a page size below 1 on the first item (as the real
/// walk refuses it on its first page).
fn lazy_list<T: Send + 'static>(per_page: i64, items: Vec<T>) -> PageStream<T> {
    use futures_util::StreamExt as _;
    match page_size(per_page) {
        Err(error) => crate::providers::error_stream(error),
        Ok(_) => futures_util::stream::iter(items.into_iter().map(Ok)).boxed(),
    }
}

/// The package's API for host tests (`GitFake`): providers are [`ProviderFake`]s and every
/// call is recorded. Clones share the fakes and the records.
///
/// ```ignore
/// let git = GitFake::new();
/// app.swap_as(Arc::new(git.clone()) as Arc<dyn GitApi>);
/// git.fake_for(ProviderName::Github).seed_repository(repository);
/// // … run the code under test …
/// git.assert_sent(ProviderName::Github, "repository");
/// ```
#[derive(Clone, Default)]
pub struct GitFake {
    manager: GitManager,
    providers: Arc<Mutex<BTreeMap<ProviderName, ProviderFake>>>,
    calls: Calls,
}

impl fmt::Debug for GitFake {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GitFake")
            .field("calls", &self.all_calls().len())
            .finish_non_exhaustive()
    }
}

impl GitFake {
    /// A fake on the running application's settings.
    pub fn new() -> Self {
        Self::default()
    }

    /// A fake on fixed settings.
    pub fn with_config(config: GitConfig) -> Self {
        Self {
            manager: GitManager::with_config(config),
            ..Self::default()
        }
    }

    /// The one fake driver per provider: seed it before the code under test runs. It is
    /// unauthenticated; the providers the fake hands out share its seeds.
    pub fn fake_for(&self, name: ProviderName) -> ProviderFake {
        let Ok(mut providers) = self.providers.lock() else {
            return self.make(name);
        };
        providers.entry(name).or_insert_with(|| self.make(name)).clone()
    }

    fn make(&self, name: ProviderName) -> ProviderFake {
        let config = self.manager.config();
        ProviderFake::new(
            name,
            Arc::clone(&self.calls),
            MakeProvider::new(Arc::clone(&config)).driver(name),
            config,
        )
    }

    fn all_calls(&self) -> Vec<(ProviderName, RecordedCall)> {
        self.calls.lock().map_or_default(|calls| calls.clone())
    }

    /// Every recorded call to `provider`, oldest first; only `method`'s when given.
    pub fn recorded(&self, provider: ProviderName, method: Option<&str>) -> Vec<RecordedCall> {
        self.all_calls()
            .into_iter()
            .filter(|(name, call)| *name == provider && method.is_none_or(|method| call.method == method))
            .map(|(_, call)| call)
            .collect()
    }

    fn every_call(&self, method: &str) -> Vec<RecordedCall> {
        self.all_calls()
            .into_iter()
            .map(|(_, call)| call)
            .filter(|call| call.method == method)
            .collect()
    }

    /// Asserts `method` was sent to `provider`.
    ///
    /// # Panics
    ///
    /// When it wasn't.
    #[track_caller]
    pub fn assert_sent(&self, provider: ProviderName, method: &str) {
        self.assert_sent_with(provider, method, |_| true);
    }

    /// Asserts `method` was sent to `provider` with arguments `check` accepts.
    ///
    /// # Panics
    ///
    /// When it wasn't.
    #[track_caller]
    pub fn assert_sent_with(&self, provider: ProviderName, method: &str, check: impl Fn(&[Argument]) -> bool) {
        assert!(
            self.recorded(provider, Some(method))
                .iter()
                .any(|call| check(&call.arguments)),
            "Expected [{method}] to be sent to [{}] but it was not.",
            provider.label()
        );
    }

    /// Asserts `method` was sent to `provider` exactly `times` times.
    ///
    /// # Panics
    ///
    /// When the count differs.
    #[track_caller]
    pub fn assert_sent_times(&self, provider: ProviderName, method: &str, times: usize) {
        let count = self.recorded(provider, Some(method)).len();
        assert_eq!(
            times,
            count,
            "Expected [{method}] to be sent to [{}] {times} time(s), but it was sent {count} time(s).",
            provider.label()
        );
    }

    /// Asserts `method` was not sent to `provider`.
    ///
    /// # Panics
    ///
    /// When it was.
    #[track_caller]
    pub fn assert_not_sent(&self, provider: ProviderName, method: &str) {
        self.assert_not_sent_with(provider, method, |_| true);
    }

    /// Asserts `method` was not sent to `provider` with arguments `check` accepts.
    ///
    /// # Panics
    ///
    /// When it was.
    #[track_caller]
    pub fn assert_not_sent_with(&self, provider: ProviderName, method: &str, check: impl Fn(&[Argument]) -> bool) {
        assert!(
            !self
                .recorded(provider, Some(method))
                .iter()
                .any(|call| check(&call.arguments)),
            "Expected [{method}] not to be sent to [{}] but it was.",
            provider.label()
        );
    }

    /// Asserts no provider call at all, or none to `provider`.
    ///
    /// # Panics
    ///
    /// When there was one.
    #[track_caller]
    pub fn assert_nothing_sent(&self, provider: Option<ProviderName>) {
        match provider {
            Some(provider) => assert!(
                self.recorded(provider, None).is_empty(),
                "Expected no calls to [{}], but some were recorded.",
                provider.label()
            ),
            None => assert!(
                self.all_calls().is_empty(),
                "Expected no provider calls, but some were recorded."
            ),
        }
    }

    /// Asserts a batch `method` (`repositories`, `languages`, `contents`, `pullRequest`) ran.
    ///
    /// # Panics
    ///
    /// When it didn't.
    #[track_caller]
    pub fn assert_batched(&self, provider: ProviderName, method: &str) {
        assert!(
            !self.recorded(provider, Some(&format!("batch.{method}"))).is_empty(),
            "Expected batch [{method}] to be sent to [{}] but it was not.",
            provider.label()
        );
    }

    /// Asserts a batch `method` didn't run.
    ///
    /// # Panics
    ///
    /// When it did.
    #[track_caller]
    pub fn assert_not_batched(&self, provider: ProviderName, method: &str) {
        assert!(
            self.recorded(provider, Some(&format!("batch.{method}"))).is_empty(),
            "Expected batch [{method}] not to be sent to [{}] but it was.",
            provider.label()
        );
    }

    /// Asserts repository `name` was created, optionally under `owner` and from `template`.
    ///
    /// # Panics
    ///
    /// When it wasn't.
    #[track_caller]
    pub fn assert_repository_created(&self, name: &str, owner: Option<&str>, template: Option<&str>) {
        let created = self.every_call("createRepository").iter().any(|call| {
            matches!(call.arguments.first(), Some(Argument::NewRepository(data))
                if data.name == name
                    && owner.is_none_or(|owner| data.owner.as_deref() == Some(owner))
                    && template.is_none_or(|template| data.template.as_deref() == Some(template)))
        });
        let mut detail = owner.map_or_default(|owner| format!(" under [{owner}]"));
        if let Some(template) = template {
            let _ = write!(detail, " from template [{template}]");
        }
        assert!(
            created,
            "Expected repository [{name}]{detail} to be created, but it was not."
        );
    }

    /// Asserts no repository was created.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_no_repository_created(&self) {
        assert!(
            self.every_call("createRepository").is_empty(),
            "Expected no repository to be created, but one was."
        );
    }

    /// Asserts workflow `workflow` was dispatched, optionally on `ref`, with exactly `inputs`
    /// (any order, same types), or in `repository`.
    ///
    /// # Panics
    ///
    /// When it wasn't.
    #[track_caller]
    pub fn assert_workflow_dispatched(
        &self,
        workflow: &str,
        r#ref: Option<&str>,
        inputs: Option<&[(&str, WorkflowInput)]>,
        repository: Option<&str>,
    ) {
        let wanted = inputs.map(|inputs| {
            sorted(
                inputs
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), value.clone()))
                    .collect(),
            )
        });
        let dispatched = self.every_call("dispatchWorkflow").iter().any(|call| {
            let path = call.arguments.first().and_then(Argument::as_str);
            matches!(call.arguments.get(1), Some(Argument::NewWorkflowDispatch(data))
                if data.workflow == workflow
                    && r#ref.is_none_or(|r#ref| data.r#ref == r#ref)
                    && wanted.as_ref().is_none_or(|wanted| &sorted(data.inputs.clone()) == wanted)
                    && repository.is_none_or(|repository| path == Some(repository)))
        });
        let mut detail = r#ref.map_or_default(|r#ref| format!(" on [{ref}]"));
        if let Some(inputs) = inputs {
            let shown: Vec<String> = inputs
                .iter()
                .map(|(name, value)| format!("{name}: {value:?}"))
                .collect();
            let _ = write!(detail, " with inputs {{{}}}", shown.join(", "));
        }
        if let Some(repository) = repository {
            let _ = write!(detail, " in [{repository}]");
        }
        assert!(
            dispatched,
            "Expected workflow [{workflow}]{detail} to be dispatched, but it was not."
        );
    }

    /// Asserts no workflow was dispatched.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_no_workflow_dispatched(&self) {
        assert!(
            self.every_call("dispatchWorkflow").is_empty(),
            "Expected no workflow to be dispatched, but one was."
        );
    }

    /// Asserts run `run_id` was asked to cancel, optionally in `repository`.
    ///
    /// # Panics
    ///
    /// When it wasn't.
    #[track_caller]
    // Takes any id or number the way callers hold it; the `to_string` copy is the point.
    #[allow(clippy::needless_pass_by_value)]
    pub fn assert_workflow_run_cancelled(&self, run_id: impl ToString, repository: Option<&str>) {
        let run_id = run_id.to_string();
        let cancelled = self.every_call("cancelWorkflowRun").iter().any(|call| {
            call.arguments.get(1).and_then(Argument::as_str) == Some(run_id.as_str())
                && repository
                    .is_none_or(|repository| call.arguments.first().and_then(Argument::as_str) == Some(repository))
        });
        let detail = repository.map_or_default(|repository| format!(" in [{repository}]"));
        assert!(
            cancelled,
            "Expected workflow run [{run_id}]{detail} to be cancelled, but it was not."
        );
    }

    /// Asserts no run was asked to cancel.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_no_workflow_run_cancelled(&self) {
        assert!(
            self.every_call("cancelWorkflowRun").is_empty(),
            "Expected no workflow run to be cancelled, but one was."
        );
    }
}

fn sorted(mut inputs: Vec<(String, WorkflowInput)>) -> Vec<(String, WorkflowInput)> {
    inputs.sort_by(|a, b| a.0.cmp(&b.0));
    inputs
}

#[async_trait]
impl GitApi for GitFake {
    fn github_app(&self, credentials: Option<GithubApp>) -> Result<GitProvider, GitError> {
        let app = match credentials {
            Some(app) => app,
            None => ResolveAppCredentials::new(self.manager.config()).execute(ProviderName::Github)?,
        };
        self.provider(ProviderName::Github, Some(Credentials::GithubApp(app)))
    }

    fn provider(&self, provider: ProviderName, credentials: Option<Credentials>) -> Result<GitProvider, GitError> {
        let driver = self.fake_for(provider).fresh();
        let credentials = match credentials {
            Some(credentials) => Some(credentials),
            None => ResolveCredentials::new(self.manager.config()).execute(provider)?,
        };
        if let Some(credentials) = credentials {
            driver.authenticate(credentials)?;
        }
        Ok(GitProvider::new(Arc::new(driver)))
    }

    fn capabilities(&self, provider: ProviderName) -> Vec<(Feature, bool)> {
        self.fake_for(provider).capabilities()
    }

    fn credentials(&self, provider: ProviderName) -> Result<Option<Credentials>, GitError> {
        self.manager.credentials(provider)
    }

    fn verify_webhook(&self, provider: ProviderName, headers: &HeaderMap, body: &[u8]) -> bool {
        self.manager.verify_webhook(provider, headers, body)
    }

    async fn receive_webhook(
        &self,
        provider: &str,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Result<WebhookOutcome, GitError> {
        ReceiveWebhook::new(self.manager.config())
            .execute(provider, headers, body)
            .await
    }
}
