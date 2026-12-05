//! Paged queries with filters (`Query\CommitQuery`, `WorkflowRunQuery`, `WorkflowJobQuery`).

use std::sync::Arc;

use futures_util::TryStreamExt;
use futures_util::future::BoxFuture;
use laravel::time::ZonedDateTime;

use crate::data::{Commit, Page, WorkflowJob, WorkflowRun};
use crate::enums::{WorkflowConclusion, WorkflowStatus};
use crate::error::GitError;
use crate::providers::{PageStream, lazy_pages};
use crate::support::iso8601;

/// Fetches page `page` of `per_page` with the query's filters.
pub(crate) type Fetcher<F, T> = Arc<dyn Fn(F, u32, u32) -> BoxFuture<'static, Result<Page<T>, GitError>> + Send + Sync>;

/// A filtered, paged read: `per_page`, then `get`, `first`, `collect` or `lazy`.
pub struct Query<F, T> {
    fetcher: Fetcher<F, T>,
    filters: F,
    per_page: u32,
}

impl<F: Clone, T> Clone for Query<F, T> {
    fn clone(&self) -> Self {
        Self {
            fetcher: Arc::clone(&self.fetcher),
            filters: self.filters.clone(),
            per_page: self.per_page,
        }
    }
}

impl<F: std::fmt::Debug, T> std::fmt::Debug for Query<F, T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Query")
            .field("filters", &self.filters)
            .field("per_page", &self.per_page)
            .finish_non_exhaustive()
    }
}

impl<F, T> Query<F, T>
where
    F: Clone + Default + Send + Sync + 'static,
    T: Send + 'static,
{
    pub(crate) fn new(fetcher: Fetcher<F, T>) -> Self {
        Self {
            fetcher,
            filters: F::default(),
            per_page: 30,
        }
    }

    /// The filters set so far.
    pub fn filters(&self) -> &F {
        &self.filters
    }

    /// Results per page (the provider caps it at 100).
    ///
    /// # Errors
    ///
    /// When `per_page` is below 1.
    pub fn per_page(mut self, per_page: i64) -> Result<Self, GitError> {
        if per_page < 1 {
            return Err(GitError::invalid_argument(format!(
                "Results per page must be at least 1; got [{per_page}]."
            )));
        }
        self.per_page = u32::try_from(per_page).unwrap_or(u32::MAX);
        Ok(self)
    }

    /// Page `page` (from 1).
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn get(&self, page: u32) -> Result<Page<T>, GitError> {
        (self.fetcher)(self.filters.clone(), page, self.per_page).await
    }

    /// The items of page `page`.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn collect(&self, page: u32) -> Result<Vec<T>, GitError> {
        Ok(self.get(page).await?.items)
    }

    /// The first item of the first page.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn first(&self) -> Result<Option<T>, GitError> {
        Ok(self.get(1).await?.items.into_iter().next())
    }

    /// Every item, page by page; drop the stream to stop.
    pub fn lazy(&self) -> PageStream<T> {
        let fetcher = Arc::clone(&self.fetcher);
        let filters = self.filters.clone();
        let per_page = self.per_page;
        lazy_pages(move |page| fetcher(filters.clone(), page, per_page))
    }

    /// Every item, collected.
    ///
    /// # Errors
    ///
    /// When a request fails.
    pub async fn all(&self) -> Result<Vec<T>, GitError> {
        self.lazy().try_collect().await
    }

    fn with(mut self, change: impl FnOnce(&mut F)) -> Self {
        change(&mut self.filters);
        self
    }
}

/// The filters of a commit listing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommitFilters {
    /// The branch (or ref) to list from.
    pub branch: Option<String>,
    /// The author (login or email).
    pub author: Option<String>,
    /// Only commits touching this path.
    pub path: Option<String>,
    /// Not before this ISO 8601 time.
    pub since: Option<String>,
    /// Not after this ISO 8601 time.
    pub until: Option<String>,
}

impl CommitFilters {
    /// The names of the filters set, in the PHP twin's order.
    pub fn names(&self) -> Vec<&'static str> {
        [
            ("branch", self.branch.is_some()),
            ("author", self.author.is_some()),
            ("path", self.path.is_some()),
            ("since", self.since.is_some()),
            ("until", self.until.is_some()),
        ]
        .into_iter()
        .filter_map(|(name, set)| set.then_some(name))
        .collect()
    }
}

/// A query over a repository's commits.
pub type CommitQuery = Query<CommitFilters, Commit>;

impl CommitQuery {
    /// Commits of `branch`.
    #[must_use]
    pub fn branch(self, branch: impl Into<String>) -> Self {
        let branch = branch.into();
        self.with(|filters| filters.branch = Some(branch))
    }

    /// Commits by `author`.
    #[must_use]
    pub fn author(self, author: impl Into<String>) -> Self {
        let author = author.into();
        self.with(|filters| filters.author = Some(author))
    }

    /// Commits touching `path`.
    #[must_use]
    pub fn path(self, path: impl Into<String>) -> Self {
        let path = path.into();
        self.with(|filters| filters.path = Some(path))
    }

    /// Commits since `since`.
    #[must_use]
    pub fn since(self, since: &ZonedDateTime) -> Self {
        let since = iso8601(since);
        self.with(|filters| filters.since = Some(since))
    }

    /// Commits since `since`, as given (an ISO 8601 string).
    #[must_use]
    pub fn since_str(self, since: impl Into<String>) -> Self {
        let since = since.into();
        self.with(|filters| filters.since = Some(since))
    }

    /// Commits until `until`.
    #[must_use]
    pub fn until(self, until: &ZonedDateTime) -> Self {
        let until = iso8601(until);
        self.with(|filters| filters.until = Some(until))
    }

    /// Commits until `until`, as given.
    #[must_use]
    pub fn until_str(self, until: impl Into<String>) -> Self {
        let until = until.into();
        self.with(|filters| filters.until = Some(until))
    }
}

/// A run status filter: a status or a conclusion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    /// Where the run is.
    Status(WorkflowStatus),
    /// How it ended.
    Conclusion(WorkflowConclusion),
}

impl From<WorkflowStatus> for RunStatus {
    fn from(status: WorkflowStatus) -> Self {
        Self::Status(status)
    }
}

impl From<WorkflowConclusion> for RunStatus {
    fn from(conclusion: WorkflowConclusion) -> Self {
        Self::Conclusion(conclusion)
    }
}

/// The filters of a workflow run listing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowRunFilters {
    /// Runs on this branch.
    pub branch: Option<String>,
    /// Runs triggered by this event.
    pub event: Option<String>,
    /// A status or conclusion value.
    pub status: Option<String>,
    /// Runs started by this login.
    pub actor: Option<String>,
    /// Runs of this commit.
    pub head_sha: Option<String>,
    /// Created at or after (UTC, `Y-m-d\TH:i:s\Z`).
    pub created_after: Option<String>,
    /// Created at or before.
    pub created_before: Option<String>,
    /// Leave pull request runs out.
    pub exclude_pull_requests: bool,
}

/// A query over workflow runs.
pub type WorkflowRunQuery = Query<WorkflowRunFilters, WorkflowRun>;

fn utc(at: &ZonedDateTime) -> String {
    at.timestamp().strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

impl WorkflowRunQuery {
    /// Runs on `branch`.
    #[must_use]
    pub fn branch(self, branch: impl Into<String>) -> Self {
        let branch = branch.into();
        self.with(|filters| filters.branch = Some(branch))
    }

    /// Runs triggered by `event`.
    #[must_use]
    pub fn event(self, event: impl Into<String>) -> Self {
        let event = event.into();
        self.with(|filters| filters.event = Some(event))
    }

    /// Runs with this status or conclusion.
    ///
    /// # Errors
    ///
    /// For `Unknown`, the package's placeholder.
    pub fn status(self, status: impl Into<RunStatus>) -> Result<Self, GitError> {
        let value = match status.into() {
            RunStatus::Status(WorkflowStatus::Unknown) | RunStatus::Conclusion(WorkflowConclusion::Unknown) => {
                return Err(GitError::invalid_argument(
                    "Runs cannot be filtered by [unknown]: it is the package's placeholder for a value GitHub did not document.",
                ));
            }
            RunStatus::Status(status) => status.as_str(),
            RunStatus::Conclusion(conclusion) => conclusion.as_str(),
        };
        Ok(self.with(|filters| filters.status = Some(value.to_owned())))
    }

    /// Runs started by `login`.
    #[must_use]
    pub fn actor(self, login: impl Into<String>) -> Self {
        let login = login.into();
        self.with(|filters| filters.actor = Some(login))
    }

    /// Runs of commit `sha`.
    #[must_use]
    pub fn head_sha(self, sha: impl Into<String>) -> Self {
        let sha = sha.into();
        self.with(|filters| filters.head_sha = Some(sha))
    }

    /// Runs created at or after `at`.
    #[must_use]
    pub fn created_after(self, at: &ZonedDateTime) -> Self {
        let at = utc(at);
        self.with(|filters| filters.created_after = Some(at))
    }

    /// Runs created at or before `at`.
    #[must_use]
    pub fn created_before(self, at: &ZonedDateTime) -> Self {
        let at = utc(at);
        self.with(|filters| filters.created_before = Some(at))
    }

    /// Leaves pull request runs out.
    #[must_use]
    pub fn exclude_pull_requests(self) -> Self {
        self.with(|filters| filters.exclude_pull_requests = true)
    }
}

/// The filters of a job listing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowJobFilters {
    /// Jobs of every attempt (`filter=all`).
    pub all_attempts: bool,
    /// Jobs of one attempt.
    pub attempt: Option<u32>,
}

/// A query over a run's jobs (the latest attempt by default).
pub type WorkflowJobQuery = Query<WorkflowJobFilters, WorkflowJob>;

impl WorkflowJobQuery {
    /// Jobs of every attempt.
    ///
    /// # Errors
    ///
    /// When one attempt was asked for already.
    pub fn all_attempts(self) -> Result<Self, GitError> {
        if self.filters.attempt.is_some() {
            return Err(GitError::invalid_argument(
                "Ask for every attempt or for one attempt, not both.",
            ));
        }
        Ok(self.with(|filters| filters.all_attempts = true))
    }

    /// Jobs of attempt `attempt` (from 1).
    ///
    /// # Errors
    ///
    /// Below 1, or when every attempt was asked for already.
    pub fn attempt(self, attempt: i64) -> Result<Self, GitError> {
        if attempt < 1 {
            return Err(GitError::invalid_argument(format!(
                "Run attempts start at 1; got [{attempt}]."
            )));
        }
        if self.filters.all_attempts {
            return Err(GitError::invalid_argument(
                "Ask for every attempt or for one attempt, not both.",
            ));
        }
        let attempt = u32::try_from(attempt).unwrap_or(u32::MAX);
        Ok(self.with(|filters| filters.attempt = Some(attempt)))
    }
}
