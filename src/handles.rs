//! Handles scoped to one repository, pull request, the CI actions or the app's installations
//! (`Handles\*`). Every argument is guarded before it reaches a URL.

use std::sync::Arc;

use crate::data::{
    Activity, Branch, Comment, Commit, Comparison, Contributor, Credentials, DispatchedWorkflow, FileContent,
    Installation, Issue, Languages, NewBranch, NewComment, NewFile, NewPullRequest, NewRelease, NewReview, NewTag,
    NewWorkflowDispatch, Page, PullRequest, PullRequestReview, PullRequestReviews, Release, Repository, Tag,
    UpdatedFile, WorkflowInput, WorkflowRun,
};
use crate::enums::{CommentTarget, MergeMethod};
use crate::error::{GitError, ScopeError};
use crate::providers::Provider;
use crate::query::{CommitQuery, WorkflowJobQuery, WorkflowRunQuery};
use crate::support::path_guard;
use crate::webhooks::Webhooks;

/// One repository on one provider.
#[derive(Clone, Debug)]
pub struct RepositoryHandle {
    provider: Arc<dyn Provider>,
    path: String,
}

impl RepositoryHandle {
    /// A handle on `path` (`owner/name`).
    ///
    /// # Errors
    ///
    /// When `path` isn't a repository path.
    pub fn new(provider: Arc<dyn Provider>, path: &str) -> Result<Self, GitError> {
        path_guard::repository(path)?;
        Ok(Self {
            provider,
            path: path.to_owned(),
        })
    }

    /// The repository path.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The repository.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn get(&self) -> Result<Repository, GitError> {
        self.provider.repository(&self.path).await
    }

    /// The first page of branch names.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn branches(&self, per_page: i64) -> Result<Page<String>, GitError> {
        self.provider.branches(&self.path, per_page).await
    }

    /// One branch and its head.
    ///
    /// # Errors
    ///
    /// When `name` isn't a ref or the request fails.
    pub async fn branch(&self, name: &str) -> Result<Branch, GitError> {
        self.provider
            .branch(&self.path, path_guard::r#ref("branch", name)?)
            .await
    }

    /// Creates a branch; answers its full ref.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn create_branch(&self, data: NewBranch) -> Result<String, GitError> {
        self.provider.create_branch(&self.path, data).await
    }

    /// One commit.
    ///
    /// # Errors
    ///
    /// When `sha` isn't a ref or the request fails.
    pub async fn commit(&self, sha: &str) -> Result<Commit, GitError> {
        self.provider
            .commit(&self.path, path_guard::r#ref("commit ref", sha)?)
            .await
    }

    /// A query over the commits.
    ///
    /// # Errors
    ///
    /// When the provider can't list commits.
    pub fn commits(&self) -> Result<CommitQuery, GitError> {
        self.provider.commits(&self.path)
    }

    /// The first page of pull requests in `state`.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn pull_requests(&self, state: &str, per_page: i64) -> Result<Page<PullRequest>, GitError> {
        self.provider.pull_requests(&self.path, state, per_page).await
    }

    /// A handle on pull request `number`.
    ///
    /// # Errors
    ///
    /// When `number` is below 1.
    pub fn pull_request(&self, number: i64) -> Result<PullRequestHandle, GitError> {
        PullRequestHandle::new(Arc::clone(&self.provider), &self.path, number)
    }

    /// Opens a pull request.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn create_pull_request(&self, data: NewPullRequest) -> Result<PullRequest, GitError> {
        self.provider.create_pull_request(&self.path, data).await
    }

    /// The first page of issues in `state`.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn issues(&self, state: &str, per_page: i64) -> Result<Page<Issue>, GitError> {
        self.provider.issues(&self.path, state, per_page).await
    }

    /// One issue.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn issue(&self, number: i64) -> Result<Issue, GitError> {
        self.provider.issue(&self.path, number).await
    }

    /// Comments on an issue or pull request.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn comment(&self, data: NewComment) -> Result<Comment, GitError> {
        self.provider.comment(&self.path, data).await
    }

    /// The first page of tags.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn tags(&self, per_page: i64) -> Result<Page<Tag>, GitError> {
        self.provider.tags(&self.path, per_page).await
    }

    /// Creates a tag.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn create_tag(&self, data: NewTag) -> Result<Tag, GitError> {
        self.provider.create_tag(&self.path, data).await
    }

    /// The first page of releases.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn releases(&self, per_page: i64) -> Result<Page<Release>, GitError> {
        self.provider.releases(&self.path, per_page).await
    }

    /// One release, by tag or id.
    ///
    /// # Errors
    ///
    /// When `tag_or_id` isn't a ref or the request fails.
    pub async fn release(&self, tag_or_id: &str) -> Result<Release, GitError> {
        self.provider
            .release(&self.path, path_guard::r#ref("release tag or id", tag_or_id)?)
            .await
    }

    /// Publishes a release.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn create_release(&self, data: NewRelease) -> Result<Release, GitError> {
        self.provider.create_release(&self.path, data).await
    }

    /// One file.
    ///
    /// # Errors
    ///
    /// When `file_path` leaves the repository or the request fails.
    pub async fn contents(&self, file_path: &str, r#ref: Option<&str>) -> Result<FileContent, GitError> {
        self.provider
            .contents(&self.path, path_guard::file(file_path)?, r#ref)
            .await
    }

    /// Commits a new file.
    ///
    /// # Errors
    ///
    /// When the path leaves the repository or the request fails.
    pub async fn create_file(&self, data: NewFile) -> Result<Commit, GitError> {
        path_guard::file(&data.path)?;
        self.provider.create_file(&self.path, data).await
    }

    /// Commits a new version of a file.
    ///
    /// # Errors
    ///
    /// When the path leaves the repository or the request fails.
    pub async fn update_file(&self, data: UpdatedFile) -> Result<Commit, GitError> {
        path_guard::file(&data.path)?;
        self.provider.update_file(&self.path, data).await
    }

    /// How `head` differs from `base`.
    ///
    /// # Errors
    ///
    /// When a ref is invalid or the request fails.
    pub async fn compare(&self, base: &str, head: &str) -> Result<Comparison, GitError> {
        self.provider
            .compare(
                &self.path,
                path_guard::r#ref("base ref", base)?,
                path_guard::r#ref("head ref", head)?,
            )
            .await
    }

    /// The first page of contributors.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn contributors(&self, per_page: i64) -> Result<Page<Contributor>, GitError> {
        self.provider.contributors(&self.path, per_page).await
    }

    /// A page of activity.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn activity(
        &self,
        r#ref: Option<&str>,
        per_page: i64,
        cursor: Option<&str>,
    ) -> Result<Page<Activity>, GitError> {
        self.provider.activity(&self.path, r#ref, per_page, cursor).await
    }

    /// The languages.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn languages(&self) -> Result<Languages, GitError> {
        self.provider.languages(&self.path).await
    }

    /// The CI actions.
    pub fn actions(&self) -> ActionsHandle {
        ActionsHandle {
            provider: Arc::clone(&self.provider),
            path: self.path.clone(),
        }
    }

    /// The webhooks.
    pub fn webhooks(&self) -> Webhooks {
        Webhooks::new(Arc::clone(&self.provider), &self.path)
    }

    /// An authenticated clone URL (it holds the secret: never log it).
    ///
    /// # Errors
    ///
    /// When the credential can't clone.
    pub async fn clone_url(&self, username: &str, credentials: &Credentials) -> Result<String, GitError> {
        self.provider
            .clone_url_for_repository(&self.path, username, credentials)
            .await
    }
}

/// One pull request.
#[derive(Clone, Debug)]
pub struct PullRequestHandle {
    provider: Arc<dyn Provider>,
    path: String,
    number: i64,
}

impl PullRequestHandle {
    /// A handle on pull request `number` of `path`.
    ///
    /// # Errors
    ///
    /// When `path` isn't a repository path or `number` is below 1.
    pub fn new(provider: Arc<dyn Provider>, path: &str, number: i64) -> Result<Self, GitError> {
        path_guard::repository(path)?;
        if number < 1 {
            return Err(ScopeError::PullRequestNumber(number).into());
        }
        Ok(Self {
            provider,
            path: path.to_owned(),
            number,
        })
    }

    /// The number.
    pub fn number(&self) -> i64 {
        self.number
    }

    /// The pull request.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn get(&self) -> Result<PullRequest, GitError> {
        self.provider.pull_request(&self.path, self.number).await
    }

    /// Merges it; answers the merge commit's sha.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn merge(
        &self,
        method: MergeMethod,
        sha: Option<&str>,
        title: Option<&str>,
        message: Option<&str>,
    ) -> Result<String, GitError> {
        self.provider
            .merge_pull_request(&self.path, self.number, method, sha, title, message)
            .await
    }

    /// Approves it.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn approve(&self, body: Option<&str>) -> Result<String, GitError> {
        self.provider.approve_pull_request(&self.path, self.number, body).await
    }

    /// Submits a review.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn review(&self, review: NewReview) -> Result<PullRequestReview, GitError> {
        self.provider.review_pull_request(&self.path, self.number, review).await
    }

    /// Its reviews and review comments.
    ///
    /// # Errors
    ///
    /// When a request fails.
    pub async fn reviews(&self, per_page: i64, max_pages: u32) -> Result<PullRequestReviews, GitError> {
        self.provider
            .pull_request_reviews(&self.path, self.number, per_page, max_pages)
            .await
    }

    /// Closes it.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn close(&self) -> Result<PullRequest, GitError> {
        self.provider.close_pull_request(&self.path, self.number).await
    }

    /// Comments on it.
    ///
    /// # Errors
    ///
    /// When the body is empty or the request fails.
    pub async fn comment(&self, body: &str) -> Result<Comment, GitError> {
        let number = u64::try_from(self.number).unwrap_or(1);
        let comment = NewComment::new(number, body)?.target(CommentTarget::PullRequest);
        self.provider.comment(&self.path, comment).await
    }
}

/// A repository's CI workflows.
#[derive(Clone, Debug)]
pub struct ActionsHandle {
    provider: Arc<dyn Provider>,
    path: String,
}

impl ActionsHandle {
    /// The repository path.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Starts `workflow` on `ref` with `inputs`.
    ///
    /// # Errors
    ///
    /// When the workflow or ref is invalid, or the request fails.
    pub async fn dispatch(
        &self,
        workflow: &str,
        r#ref: &str,
        inputs: impl IntoIterator<Item = (impl Into<String>, impl Into<WorkflowInput>)>,
    ) -> Result<DispatchedWorkflow, GitError> {
        let data = NewWorkflowDispatch::new(workflow, r#ref)?.inputs(inputs);
        self.provider.dispatch_workflow(&self.path, data).await
    }

    /// A query over runs (of `workflow`, or all).
    ///
    /// # Errors
    ///
    /// When `workflow` is no workflow file or the provider has no runs.
    pub fn runs(&self, workflow: Option<&str>) -> Result<WorkflowRunQuery, GitError> {
        let workflow = workflow.map(path_guard::workflow).transpose()?;
        self.provider.workflow_runs(&self.path, workflow)
    }

    /// One run.
    ///
    /// # Errors
    ///
    /// When `id` isn't numeric or the request fails.
    pub async fn run(&self, id: impl ToString) -> Result<WorkflowRun, GitError> {
        let id = id.to_string();
        self.provider
            .workflow_run(&self.path, path_guard::numeric("workflow run id", &id)?)
            .await
    }

    /// A query over a run's jobs.
    ///
    /// # Errors
    ///
    /// When `run_id` isn't numeric or the provider has no jobs.
    // Takes any id or number the way callers hold it; the `to_string` copy is the point.
    #[allow(clippy::needless_pass_by_value)]
    pub fn jobs(&self, run_id: impl ToString) -> Result<WorkflowJobQuery, GitError> {
        let run_id = run_id.to_string();
        self.provider
            .workflow_jobs(&self.path, path_guard::numeric("workflow run id", &run_id)?)
    }

    /// Cancels a run; `false` when it had already finished.
    ///
    /// # Errors
    ///
    /// When `run_id` isn't numeric or the request fails.
    pub async fn cancel(&self, run_id: impl ToString) -> Result<bool, GitError> {
        let run_id = run_id.to_string();
        self.provider
            .cancel_workflow_run(&self.path, path_guard::numeric("workflow run id", &run_id)?)
            .await
    }
}

/// The app's installations.
#[derive(Clone, Debug)]
pub struct InstallationsHandle {
    provider: Arc<dyn Provider>,
}

impl InstallationsHandle {
    pub(crate) fn new(provider: Arc<dyn Provider>) -> Self {
        Self { provider }
    }

    /// The first page of installations.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn all(&self, per_page: i64) -> Result<Page<Installation>, GitError> {
        self.provider.list_installations(per_page).await
    }

    /// One installation.
    ///
    /// # Errors
    ///
    /// When `id` isn't numeric or the request fails.
    pub async fn find(&self, id: &str) -> Result<Installation, GitError> {
        self.provider
            .installation(path_guard::numeric("installation id", id)?)
            .await
    }

    /// The installation on an organization.
    ///
    /// # Errors
    ///
    /// When the name isn't one segment or the request fails.
    pub async fn for_organization(&self, organization: &str) -> Result<Installation, GitError> {
        self.provider
            .organization_installation(path_guard::segment("organization", organization)?)
            .await
    }

    /// The installation on a user account.
    ///
    /// # Errors
    ///
    /// When the login isn't one segment or the request fails.
    pub async fn for_user(&self, login: &str) -> Result<Installation, GitError> {
        self.provider
            .user_installation(path_guard::segment("login", login)?)
            .await
    }

    /// Where a user installs the app.
    ///
    /// # Errors
    ///
    /// When no slug is configured.
    pub fn install_url(&self, state: Option<&str>) -> Result<String, GitError> {
        self.provider.install_url(state)
    }
}
