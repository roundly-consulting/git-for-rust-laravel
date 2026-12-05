//! The provider contract (`Interfaces\Provider`) and the three hosts that implement it.

pub(crate) mod bitbucket;
pub(crate) mod github;
pub(crate) mod gitlab;
pub(crate) mod json;

use std::fmt::Debug;
use std::ops::Deref;
use std::sync::Arc;

use enums_for_rust_laravel::Helpers as _;
use futures_util::stream::BoxStream;
use package_toolkit_for_rust_laravel::async_trait;

use crate::batch::Batch;
use crate::data::{
    Activity, BatchResult, Branch, Comment, Commit, Comparison, Contributor, Credentials, DispatchedWorkflow,
    FeatureInfo, FileContent, Installation, Issue, Languages, NewBranch, NewComment, NewFile, NewPullRequest,
    NewRelease, NewRepository, NewReview, NewTag, NewWebhook, NewWorkflowDispatch, Owner, Page, PullRequest,
    PullRequestReview, PullRequestReviews, RateLimitStatus, Release, Repository, Tag, UpdatedFile, Webhook,
    WorkflowRun,
};
use crate::enums::{Feature, MergeMethod, ProviderName};
use crate::error::{CredentialsError, GitError, ScopeError};
use crate::handles::{InstallationsHandle, RepositoryHandle};
use crate::query::{CommitFilters, CommitQuery, WorkflowJobQuery, WorkflowRunQuery};
use crate::support::path_guard;

pub use bitbucket::Bitbucket;
pub use github::Github;
pub use gitlab::Gitlab;

/// A stream of items fetched page by page; drop it to stop paging.
pub type PageStream<T> = BoxStream<'static, Result<T, GitError>>;

/// The error of an operation a provider doesn't implement (`featureNotSupported()`).
pub(crate) fn not_supported<T>(provider: &(impl Provider + ?Sized), method: &str) -> Result<T, GitError> {
    Err(GitError::feature_not_supported(method, provider.name()))
}

/// One git host: its features, credentials, reads and writes. The HTTP drivers ([`Github`],
/// [`Gitlab`], [`Bitbucket`]) and the fake implement it; an operation a host lacks fails with
/// [`GitError::FeatureNotSupported`].
#[async_trait]
#[allow(unused_variables)]
pub trait Provider: Debug + Send + Sync + 'static {
    /// Which host this is.
    fn provider_name(&self) -> ProviderName;

    /// The host's label (`GitHub`).
    fn name(&self) -> &'static str {
        self.provider_name().label()
    }

    /// `"{label} Provider"`.
    fn description(&self) -> String {
        format!("{} Provider", self.name())
    }

    /// The settings the provider runs on.
    #[doc(hidden)]
    fn settings(&self) -> Arc<crate::GitConfig> {
        Arc::new(crate::GitConfig::current())
    }

    /// The features this host implements, in the PHP twin's order.
    fn features(&self) -> Vec<Feature>;

    /// Whether the host implements `feature`.
    fn supports(&self, feature: Feature) -> bool {
        self.features().contains(&feature)
    }

    /// Every feature with whether the host implements it.
    fn capabilities(&self) -> Vec<(Feature, bool)> {
        Feature::CASES
            .iter()
            .map(|feature| (*feature, self.supports(*feature)))
            .collect()
    }

    /// Whether the host implements every one of `features`.
    fn supports_all(&self, features: &[Feature]) -> bool {
        features.iter().all(|feature| self.supports(*feature))
    }

    /// Whether the host implements any of `features`.
    fn supports_any(&self, features: &[Feature]) -> bool {
        features.iter().any(|feature| self.supports(*feature))
    }

    /// Every feature, described, with whether the host implements it.
    fn feature_matrix(&self) -> Vec<FeatureInfo> {
        Feature::CASES
            .iter()
            .map(|feature| feature.info(self.supports(*feature)))
            .collect()
    }

    /// The host's features, described.
    fn feature_info(&self) -> Vec<FeatureInfo> {
        self.features().into_iter().map(|feature| feature.info(true)).collect()
    }

    /// The credential kinds the host accepts (`Token`, `GithubAppToken`, …).
    fn authentication_methods(&self) -> Vec<&'static str>;

    /// Authenticates later calls with `credentials`.
    ///
    /// # Errors
    ///
    /// [`CredentialsError::Unsupported`] when the host doesn't take that kind.
    fn authenticate(&self, credentials: Credentials) -> Result<(), GitError>;

    /// Whether a credential is set.
    fn is_authenticated(&self) -> bool;

    /// A new, unauthenticated provider on the same settings, so that authenticating it leaves
    /// this one (and every clone sharing it) alone. `None`: the provider can't make one, and
    /// [`GitProvider::authenticated`] authenticates this one.
    fn detached(&self) -> Option<Arc<dyn Provider>> {
        None
    }

    /// The rate limit the last answer reported.
    fn rate_limit(&self) -> Option<RateLimitStatus> {
        None
    }

    /// The webhook events `events` lists as, once registered (duplicates dropped).
    fn listed_webhook_events(&self, events: &[String]) -> Vec<String> {
        unique(events.iter().cloned())
    }

    /// Checks commit filters before a request (Bitbucket takes only a branch and a path).
    ///
    /// # Errors
    ///
    /// [`GitError::UnsupportedCommitFilters`].
    #[doc(hidden)]
    fn validate_commit_filters(&self, filters: &CommitFilters) -> Result<(), GitError> {
        Ok(())
    }

    /// Checks a comment before a request.
    ///
    /// # Errors
    ///
    /// When the host can't take it.
    #[doc(hidden)]
    fn validate_comment(&self, data: &NewComment) -> Result<(), GitError> {
        Ok(())
    }

    /// Checks a repository before a request.
    ///
    /// # Errors
    ///
    /// When the host can't create it.
    #[doc(hidden)]
    fn validate_new_repository(&self, data: &NewRepository) -> Result<(), GitError> {
        Ok(())
    }

    /// Checks a webhook before a request.
    ///
    /// # Errors
    ///
    /// When the host can't register it.
    #[doc(hidden)]
    fn validate_new_webhook(&self, data: &NewWebhook) -> Result<(), GitError> {
        Ok(())
    }

    /// The page size pull requests are listed with (Bitbucket: at most 50).
    ///
    /// # Errors
    ///
    /// When `per_page` is below 1.
    #[doc(hidden)]
    fn pull_request_page_size(&self, per_page: i64) -> Result<u32, GitError> {
        crate::http::page_size(per_page)
    }

    /// The user name a clone URL carries.
    #[doc(hidden)]
    fn clone_username(&self, username: &str, credentials: &Credentials) -> String {
        username.to_owned()
    }

    /// The authenticated account.
    async fn user(&self) -> Result<Owner, GitError> {
        Ok(Owner {
            id: "unknown".to_owned(),
            name: "Unknown".to_owned(),
            avatar: None,
            raw: serde_json::Value::Null,
        })
    }

    /// The first page of the account's repositories.
    async fn repositories(&self, per_page: i64) -> Result<Page<Repository>, GitError> {
        not_supported(self, "repositories")
    }

    /// Every repository of the account, page by page.
    fn all_repositories(&self, per_page: i64) -> PageStream<Repository> {
        error_stream(GitError::feature_not_supported("allRepositories", self.name()))
    }

    /// One repository.
    async fn repository(&self, path: &str) -> Result<Repository, GitError> {
        not_supported(self, "repository")
    }

    /// The first page of a repository's branch names.
    async fn branches(&self, path: &str, per_page: i64) -> Result<Page<String>, GitError> {
        not_supported(self, "branches")
    }

    /// One branch and its head.
    async fn branch(&self, path: &str, name: &str) -> Result<Branch, GitError> {
        not_supported(self, "branch")
    }

    /// One commit.
    async fn commit(&self, path: &str, commit: &str) -> Result<Commit, GitError> {
        not_supported(self, "commit")
    }

    /// A query over a repository's commits.
    ///
    /// # Errors
    ///
    /// When the host can't list commits.
    fn commits(&self, path: &str) -> Result<CommitQuery, GitError> {
        not_supported(self, "commits")
    }

    /// The first page of pull requests in `state` (`open`, `closed`, `merged`, `all`).
    async fn pull_requests(&self, path: &str, state: &str, per_page: i64) -> Result<Page<PullRequest>, GitError> {
        not_supported(self, "pullRequests")
    }

    /// One pull request.
    async fn pull_request(&self, path: &str, number: i64) -> Result<PullRequest, GitError> {
        not_supported(self, "pullRequest")
    }

    /// The first page of issues in `state`.
    async fn issues(&self, path: &str, state: &str, per_page: i64) -> Result<Page<Issue>, GitError> {
        not_supported(self, "issues")
    }

    /// One issue.
    async fn issue(&self, path: &str, number: i64) -> Result<Issue, GitError> {
        not_supported(self, "issue")
    }

    /// The first page of tags.
    async fn tags(&self, path: &str, per_page: i64) -> Result<Page<Tag>, GitError> {
        not_supported(self, "tags")
    }

    /// The first page of releases.
    async fn releases(&self, path: &str, per_page: i64) -> Result<Page<Release>, GitError> {
        not_supported(self, "releases")
    }

    /// One release, by tag (GitHub: or by numeric id).
    async fn release(&self, path: &str, tag_or_id: &str) -> Result<Release, GitError> {
        not_supported(self, "release")
    }

    /// One file at `ref` (or the default branch).
    async fn contents(&self, path: &str, file_path: &str, r#ref: Option<&str>) -> Result<FileContent, GitError> {
        not_supported(self, "contents")
    }

    /// How `head` differs from `base`.
    async fn compare(&self, path: &str, base: &str, head: &str) -> Result<Comparison, GitError> {
        not_supported(self, "compare")
    }

    /// The first page of contributors.
    async fn contributors(&self, path: &str, per_page: i64) -> Result<Page<Contributor>, GitError> {
        not_supported(self, "contributors")
    }

    /// A page of pushes and ref changes; pass a page's `next_cursor` back for the next.
    async fn activity(
        &self,
        path: &str,
        r#ref: Option<&str>,
        per_page: i64,
        cursor: Option<&str>,
    ) -> Result<Page<Activity>, GitError> {
        not_supported(self, "activity")
    }

    /// The repository's languages (GitHub: bytes, GitLab: percent).
    async fn languages(&self, path: &str) -> Result<Languages, GitError> {
        not_supported(self, "languages")
    }

    /// The first page of repositories matching `query`.
    async fn search_repositories(&self, query: &str, per_page: i64) -> Result<Page<Repository>, GitError> {
        not_supported(self, "searchRepositories")
    }

    /// Starts a CI workflow.
    async fn dispatch_workflow(&self, path: &str, data: NewWorkflowDispatch) -> Result<DispatchedWorkflow, GitError> {
        not_supported(self, "dispatchWorkflow")
    }

    /// A query over workflow runs (of one workflow, or all).
    ///
    /// # Errors
    ///
    /// When the host has no workflow runs or `workflow` is no workflow file.
    fn workflow_runs(&self, path: &str, workflow: Option<&str>) -> Result<WorkflowRunQuery, GitError> {
        not_supported(self, "workflowRuns")
    }

    /// One workflow run.
    async fn workflow_run(&self, path: &str, id: &str) -> Result<WorkflowRun, GitError> {
        not_supported(self, "workflowRun")
    }

    /// A query over a run's jobs.
    ///
    /// # Errors
    ///
    /// When the host has no workflow jobs or `run_id` isn't numeric.
    fn workflow_jobs(&self, path: &str, run_id: &str) -> Result<WorkflowJobQuery, GitError> {
        not_supported(self, "workflowJobs")
    }

    /// Cancels a run; `false` when it had already finished.
    async fn cancel_workflow_run(&self, path: &str, run_id: &str) -> Result<bool, GitError> {
        not_supported(self, "cancelWorkflowRun")
    }

    /// Creates a repository.
    async fn create_repository(&self, data: NewRepository) -> Result<Repository, GitError> {
        not_supported(self, "createRepository")
    }

    /// Creates a branch; answers its full ref.
    async fn create_branch(&self, path: &str, data: NewBranch) -> Result<String, GitError> {
        not_supported(self, "createBranch")
    }

    /// Commits a new file.
    async fn create_file(&self, path: &str, data: NewFile) -> Result<Commit, GitError> {
        not_supported(self, "createFile")
    }

    /// Commits a new version of a file.
    async fn update_file(&self, path: &str, data: UpdatedFile) -> Result<Commit, GitError> {
        not_supported(self, "updateFile")
    }

    /// Opens a pull request.
    async fn create_pull_request(&self, path: &str, data: NewPullRequest) -> Result<PullRequest, GitError> {
        not_supported(self, "createPullRequest")
    }

    /// Closes a pull request.
    async fn close_pull_request(&self, path: &str, number: i64) -> Result<PullRequest, GitError> {
        not_supported(self, "closePullRequest")
    }

    /// Approves a pull request; answers the review's state.
    async fn approve_pull_request(&self, path: &str, number: i64, body: Option<&str>) -> Result<String, GitError> {
        not_supported(self, "approvePullRequest")
    }

    /// Submits a review.
    async fn review_pull_request(
        &self,
        path: &str,
        number: i64,
        data: NewReview,
    ) -> Result<PullRequestReview, GitError> {
        not_supported(self, "reviewPullRequest")
    }

    /// The reviews and review comments of a pull request, up to `max_pages` pages each.
    async fn pull_request_reviews(
        &self,
        path: &str,
        number: i64,
        per_page: i64,
        max_pages: u32,
    ) -> Result<PullRequestReviews, GitError> {
        not_supported(self, "pullRequestReviews")
    }

    /// Merges a pull request; answers the merge commit's sha.
    async fn merge_pull_request(
        &self,
        path: &str,
        number: i64,
        method: MergeMethod,
        sha: Option<&str>,
        title: Option<&str>,
        message: Option<&str>,
    ) -> Result<String, GitError> {
        not_supported(self, "mergePullRequest")
    }

    /// Comments on an issue or pull request.
    async fn comment(&self, path: &str, data: NewComment) -> Result<Comment, GitError> {
        not_supported(self, "comment")
    }

    /// Publishes a release.
    async fn create_release(&self, path: &str, data: NewRelease) -> Result<Release, GitError> {
        not_supported(self, "createRelease")
    }

    /// Creates a tag.
    async fn create_tag(&self, path: &str, data: NewTag) -> Result<Tag, GitError> {
        not_supported(self, "createTag")
    }

    /// Registers a webhook.
    async fn create_webhook(&self, path: &str, data: NewWebhook) -> Result<Webhook, GitError> {
        not_supported(self, "createWebhook")
    }

    /// Deletes a webhook.
    async fn delete_webhook(&self, path: &str, id: &str) -> Result<(), GitError> {
        not_supported(self, "deleteWebhook")
    }

    /// Every webhook of a repository.
    async fn list_webhooks(&self, path: &str) -> Result<Vec<Webhook>, GitError> {
        not_supported(self, "listWebhooks")
    }

    /// An authenticated HTTPS clone URL (it holds the secret: never log it).
    ///
    /// # Errors
    ///
    /// When the host has none, or the credential can't clone.
    async fn clone_url_for_repository(
        &self,
        path: &str,
        username: &str,
        credentials: &Credentials,
    ) -> Result<String, GitError> {
        not_supported(self, "cloneUrlForRepository")
    }

    /// The first page of repositories an installation token reaches.
    async fn installation_repositories(&self, per_page: i64) -> Result<Page<Repository>, GitError> {
        not_supported(self, "installationRepositories")
    }

    /// Every repository an installation token reaches, page by page.
    fn all_installation_repositories(&self, per_page: i64) -> PageStream<Repository> {
        error_stream(GitError::feature_not_supported(
            "allInstallationRepositories",
            self.name(),
        ))
    }

    /// One installation of the app.
    async fn installation(&self, id: &str) -> Result<Installation, GitError> {
        not_supported(self, "installation")
    }

    /// The first page of the app's installations.
    async fn list_installations(&self, per_page: i64) -> Result<Page<Installation>, GitError> {
        not_supported(self, "listInstallations")
    }

    /// The app's installation on an organization.
    async fn organization_installation(&self, organization: &str) -> Result<Installation, GitError> {
        not_supported(self, "organizationInstallation")
    }

    /// The app's installation on a user account.
    async fn user_installation(&self, login: &str) -> Result<Installation, GitError> {
        not_supported(self, "userInstallation")
    }

    /// Where a user installs the app, carrying `state` back to the setup URL.
    ///
    /// # Errors
    ///
    /// When the host has no apps or no slug is configured.
    fn install_url(&self, state: Option<&str>) -> Result<String, GitError> {
        not_supported(self, "installUrl")
    }

    /// Fetches many repositories at once; failures land in the result's errors.
    async fn batch_repositories(&self, paths: Vec<String>) -> Result<BatchResult<Repository>, GitError> {
        not_supported(self, "repositoryUrl")
    }

    /// Fetches many repositories' languages at once.
    async fn batch_languages(&self, paths: Vec<String>) -> Result<BatchResult<Languages>, GitError> {
        not_supported(self, "languagesUrl")
    }

    /// Fetches many files of one repository at once.
    async fn batch_contents(
        &self,
        path: &str,
        file_paths: Vec<String>,
        r#ref: Option<&str>,
    ) -> Result<BatchResult<FileContent>, GitError> {
        not_supported(self, "contentsRequest")
    }

    /// Fetches many pull requests (`"owner/repo#number"`, keyed by `references`' keys) at once.
    async fn batch_pull_requests(
        &self,
        references: Vec<(String, String)>,
    ) -> Result<BatchResult<PullRequest>, GitError> {
        not_supported(self, "pullRequestUrl")
    }
}

/// A provider, ready to use: the [`Provider`] methods plus the handles (`repo`, `installations`,
/// `batch`). Cheap to clone.
#[derive(Clone, Debug)]
pub struct GitProvider {
    inner: Arc<dyn Provider>,
}

impl GitProvider {
    /// Wraps `provider`.
    pub fn new(provider: Arc<dyn Provider>) -> Self {
        Self { inner: provider }
    }

    /// The provider behind the handle.
    pub fn inner(&self) -> Arc<dyn Provider> {
        Arc::clone(&self.inner)
    }

    /// A handle on one repository (`owner/name`).
    ///
    /// # Errors
    ///
    /// When `path` isn't a repository path.
    pub fn repo(&self, path: &str) -> Result<RepositoryHandle, GitError> {
        RepositoryHandle::new(self.inner(), path)
    }

    /// A handle on a repository this provider returned.
    ///
    /// # Errors
    ///
    /// When it belongs to another host.
    pub fn repo_of(&self, repository: &Repository) -> Result<RepositoryHandle, GitError> {
        if repository.provider != self.provider_name() {
            return Err(ScopeError::ForeignRepository {
                path: repository.path.clone(),
                owner: repository.provider.label().to_owned(),
                handle: self.provider_name().label().to_owned(),
            }
            .into());
        }
        self.repo(&repository.path)
    }

    /// The app's installations.
    pub fn installations(&self) -> InstallationsHandle {
        InstallationsHandle::new(self.inner())
    }

    /// Many reads at once.
    pub fn batch(&self) -> Batch {
        Batch::new(self.inner())
    }

    /// A provider on the same settings that authenticates its calls with `credentials`. The
    /// provider it was called on, and its other clones, keep their own credentials, so one
    /// provider held in shared state never carries a user's token to another.
    ///
    /// # Errors
    ///
    /// When the host doesn't take that credential kind.
    pub fn authenticated(self, credentials: Credentials) -> Result<Self, GitError> {
        let inner = self.inner.detached().unwrap_or(self.inner);
        inner.authenticate(credentials)?;
        Ok(Self { inner })
    }
}

impl Deref for GitProvider {
    type Target = dyn Provider;

    fn deref(&self) -> &Self::Target {
        self.inner.as_ref()
    }
}

/// A stream that fails once with `error`.
pub(crate) fn error_stream<T: Send + 'static>(error: GitError) -> PageStream<T> {
    use futures_util::StreamExt;
    futures_util::stream::once(async move { Err(error) }).boxed()
}

/// Pages 1, 2, … from `fetch` until one says there are no more.
pub(crate) fn lazy_pages<T, F>(fetch: F) -> PageStream<T>
where
    T: Send + 'static,
    F: Fn(u32) -> futures_util::future::BoxFuture<'static, Result<Page<T>, GitError>> + Send + Sync + 'static,
{
    use futures_util::StreamExt;
    futures_util::stream::unfold((1_u32, false, fetch), |(page, done, fetch)| async move {
        if done {
            return None;
        }
        match fetch(page).await {
            Ok(result) => {
                let more = result.has_more;
                let items = futures_util::stream::iter(result.items.into_iter().map(Ok)).boxed();
                Some((items, (page.saturating_add(1), !more, fetch)))
            }
            Err(error) => Some((futures_util::stream::iter([Err(error)]).boxed(), (page, true, fetch))),
        }
    })
    .flatten()
    .boxed()
}

/// `array_values(array_unique($events))`.
pub(crate) fn unique(events: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = Vec::new();
    for event in events {
        if !seen.contains(&event) {
            seen.push(event);
        }
    }
    seen
}

/// Refuses credentials the host doesn't list (`guardAgainstInvalidCredentialsType`).
pub(crate) fn guard_credentials_kind(
    provider: &(impl Provider + ?Sized),
    credentials: &Credentials,
) -> Result<(), GitError> {
    let supported = provider.authentication_methods();
    if supported.contains(&credentials.kind()) {
        return Ok(());
    }
    Err(CredentialsError::Unsupported {
        provider: provider.name().to_owned(),
        credentials: credentials.kind().to_owned(),
        supported: supported.into_iter().map(str::to_owned).collect(),
    }
    .into())
}

/// The secret a clone URL carries (`cloneSecretFor`): an app's JWT can't clone.
pub(crate) async fn clone_secret_for(
    provider: &(impl Provider + ?Sized),
    config: &Arc<crate::GitConfig>,
    credentials: &Credentials,
) -> Result<String, GitError> {
    match credentials {
        Credentials::GithubApp(_) => Err(CredentialsError::WrongCredentialType {
            provider: provider.name().to_owned(),
            required: "GithubAppToken".to_owned(),
            given: Some("GithubApp".to_owned()),
        }
        .into()),
        Credentials::GithubAppToken(_) | Credentials::OauthToken(_) => {
            crate::http::access_token_for(config, credentials).await
        }
        other => Ok(other.static_secret().unwrap_or_default().to_owned()),
    }
}

/// `{scheme}://{user}:{secret}@{host}/{path}.git` with both credentials percent-encoded.
pub(crate) fn build_clone_url(base_url: &str, user: &str, secret: &str, path: &str) -> Result<String, GitError> {
    let host = base_url
        .split_once("://")
        .map_or(base_url, |(_, rest)| rest)
        .trim_end_matches('/');
    let scheme = base_url.split_once("://").map_or(base_url, |(scheme, _)| scheme);
    build_clone_url_on(scheme, host, user, secret, path)
}

/// A clone URL on `scheme://host`.
pub(crate) fn build_clone_url_on(
    scheme: &str,
    host: &str,
    user: &str,
    secret: &str,
    path: &str,
) -> Result<String, GitError> {
    Ok(format!(
        "{scheme}://{}:{}@{host}/{}.git",
        crate::support::rawurlencode(user),
        crate::support::rawurlencode(secret),
        path_guard::encode(path_guard::repository(path)?)
    ))
}
