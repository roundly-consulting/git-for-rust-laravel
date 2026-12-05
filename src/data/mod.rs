//! What providers answer (the PHP twin's DTOs) and what they take ([`input`]).
//!
//! Every struct serializes as the PHP twin's `toArray()`: camelCase keys in the PHP property
//! order, enums as their values, times as ISO 8601 with their offset, and without the raw
//! payload (read it with `raw`).

mod credentials;
pub mod input;
mod scope;

use laravel::time::ZonedDateTime;
use serde::Serialize;
use serde_json::Value;

pub use credentials::{Credentials, GithubApp, GithubAppToken, OauthToken};
pub use input::{
    NewBranch, NewComment, NewFile, NewPullRequest, NewRelease, NewRepository, NewReview, NewReviewComment, NewTag,
    NewWebhook, NewWorkflowDispatch, UpdatedFile, WorkflowInput,
};
pub use scope::InstallationTokenScope;

use crate::enums::{
    ActivityType, ComparisonStatus, DiffSide, Feature, ProviderName, ResourceState, WorkflowConclusion, WorkflowStatus,
};
use crate::support::{serialize_optional_time, serialize_time};

/// A user or organization.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Owner {
    /// The provider's id.
    pub id: String,
    /// The login or name.
    pub name: String,
    /// The avatar URL.
    pub avatar: Option<String>,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

/// The author of a commit, comment or review.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Author {
    /// The name or login.
    pub name: String,
    /// The email; empty when the provider doesn't share it.
    pub email: String,
    /// The avatar URL.
    pub avatar: Option<String>,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

/// A repository.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Repository {
    /// The provider it lives on.
    pub provider: ProviderName,
    /// The provider's id.
    pub id: String,
    /// The full path (`owner/name`).
    pub path: String,
    /// The name.
    pub name: String,
    /// The description.
    pub description: Option<String>,
    /// The default branch; empty for a repository without commits.
    pub default_branch: String,
    /// The owner.
    pub owner: Owner,
    /// When it was created.
    #[serde(serialize_with = "serialize_time")]
    pub created_at: ZonedDateTime,
    /// When it last changed.
    #[serde(serialize_with = "serialize_time")]
    pub last_activity_at: ZonedDateTime,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
    /// Whether it is private.
    pub private: Option<bool>,
    /// Its main language.
    pub language: Option<String>,
    /// Its page on the web.
    pub web_url: Option<String>,
}

/// A branch and its head commit.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Branch {
    /// The provider.
    pub provider: ProviderName,
    /// The branch name.
    pub name: String,
    /// The head commit's sha.
    pub sha: String,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

/// A commit.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    /// The provider.
    pub provider: ProviderName,
    /// The sha.
    pub sha: String,
    /// The message.
    pub message: String,
    /// The author.
    pub author: Author,
    /// Its page on the web.
    pub url: Option<String>,
    /// When it was authored.
    #[serde(serialize_with = "serialize_time")]
    pub commit_at: ZonedDateTime,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

/// A comment.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Comment {
    /// The provider's id.
    pub id: String,
    /// The body.
    pub body: String,
    /// The author.
    pub author: Option<Author>,
    /// Its page on the web.
    pub url: Option<String>,
    /// When it was written.
    #[serde(serialize_with = "serialize_time")]
    pub created_at: ZonedDateTime,
}

/// A file changed between two refs.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ComparisonFile {
    /// The file name.
    pub filename: String,
    /// What happened to it (`added`, `modified`, …).
    pub status: String,
    /// Lines added.
    pub additions: i64,
    /// Lines removed.
    pub deletions: i64,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

/// How two refs differ.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    /// The base ref.
    pub base: String,
    /// The head ref.
    pub head: String,
    /// Commits the head has that the base lacks.
    pub ahead_by: i64,
    /// Commits the base has that the head lacks.
    pub behind_by: i64,
    /// The changed files.
    pub files: Vec<ComparisonFile>,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
    /// How the refs relate, when the provider says.
    pub status: Option<ComparisonStatus>,
    /// The number of commits, when the provider says.
    pub total_commits: Option<i64>,
    /// The commits between them.
    pub commits: Vec<Commit>,
}

/// A contributor.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Contributor {
    /// The provider's id (GitLab: the email, or the name).
    pub id: String,
    /// The login or name.
    pub name: String,
    /// The avatar URL.
    pub avatar: Option<String>,
    /// The number of contributions.
    pub contributions: i64,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

/// A workflow dispatch.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchedWorkflow {
    /// The provider.
    pub provider: ProviderName,
    /// The workflow (file name or id).
    pub workflow: String,
    /// The ref it runs on.
    pub r#ref: String,
    /// The run's id, when the provider answers with it.
    pub run_id: Option<String>,
    /// The run's API URL.
    pub api_url: Option<String>,
    /// The run's page.
    pub url: Option<String>,
    /// When it was dispatched.
    #[serde(serialize_with = "serialize_time")]
    pub dispatched_at: ZonedDateTime,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

/// A feature, described.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FeatureInfo {
    /// The feature.
    pub id: Feature,
    /// What it does.
    pub description: String,
    /// Whether the provider supports it.
    pub supported: bool,
}

/// A file's decoded contents.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileContent {
    /// The path.
    pub path: String,
    /// The contents (binary-safe as raw bytes; see [`bytes`](Self::bytes)).
    #[serde(serialize_with = "serialize_lossy")]
    pub content: Vec<u8>,
    /// The blob sha.
    pub sha: Option<String>,
    /// The size in bytes.
    pub size: i64,
    /// Its page on the web.
    pub url: Option<String>,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

impl FileContent {
    /// The contents as text (invalid UTF-8 replaced).
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.content).into_owned()
    }

    /// The contents as bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.content
    }
}

fn serialize_lossy<S: serde::Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&String::from_utf8_lossy(bytes))
}

/// A GitHub App installation.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Installation {
    /// The provider.
    pub provider: ProviderName,
    /// The installation id.
    pub id: String,
    /// The account it is installed on.
    pub account_login: String,
    /// `User` or `Organization`.
    pub account_type: String,
    /// `all` or `selected`.
    pub repository_selection: String,
    /// The permissions granted, in the provider's order.
    pub permissions: serde_json::Map<String, Value>,
    /// When it was suspended.
    #[serde(serialize_with = "serialize_optional_time")]
    pub suspended_at: Option<ZonedDateTime>,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

impl Installation {
    /// Whether it is suspended.
    pub fn is_suspended(&self) -> bool {
        self.suspended_at.is_some()
    }

    /// Whether it reaches every repository of the account.
    pub fn reaches_every_repository(&self) -> bool {
        self.repository_selection == "all"
    }
}

/// An issue.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    /// The provider.
    pub provider: ProviderName,
    /// The provider's id.
    pub id: String,
    /// The number.
    pub number: i64,
    /// The title.
    pub title: String,
    /// The body.
    pub body: Option<String>,
    /// The state.
    pub state: ResourceState,
    /// The author.
    pub author: Option<Author>,
    /// Its page on the web.
    pub url: Option<String>,
    /// When it was opened.
    #[serde(serialize_with = "serialize_time")]
    pub created_at: ZonedDateTime,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

/// One step of a workflow job.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobStep {
    /// Its number.
    pub number: i64,
    /// Its name.
    pub name: String,
    /// Where it is.
    pub status: WorkflowStatus,
    /// How it ended.
    pub conclusion: Option<WorkflowConclusion>,
    /// When it started.
    #[serde(serialize_with = "serialize_optional_time")]
    pub started_at: Option<ZonedDateTime>,
    /// When it ended.
    #[serde(serialize_with = "serialize_optional_time")]
    pub completed_at: Option<ZonedDateTime>,
}

impl JobStep {
    /// Whether it completed successfully.
    pub fn succeeded(&self) -> bool {
        self.status == WorkflowStatus::Completed && self.conclusion == Some(WorkflowConclusion::Success)
    }
}

/// One page of results.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page<T> {
    /// The items.
    pub items: Vec<T>,
    /// The page size asked for (capped at 100).
    pub per_page: u32,
    /// The page number.
    pub page: u32,
    /// Whether another page follows.
    pub has_more: bool,
    /// The cursor of the next page (GitHub's activity API).
    pub next_cursor: Option<String>,
    /// The total, when the provider says.
    pub total: Option<i64>,
}

impl<T> Page<T> {
    /// The number of items.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the page is empty.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The first item.
    pub fn first(&self) -> Option<&T> {
        self.items.first()
    }

    /// The items.
    pub fn into_items(self) -> Vec<T> {
        self.items
    }
}

impl<T> IntoIterator for Page<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

/// A pull (or merge) request.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequest {
    /// The provider.
    pub provider: ProviderName,
    /// The provider's id.
    pub id: String,
    /// The number.
    pub number: i64,
    /// The title.
    pub title: String,
    /// The body.
    pub body: Option<String>,
    /// The state.
    pub state: ResourceState,
    /// The branch it merges from.
    pub source_branch: String,
    /// The branch it merges into.
    pub target_branch: String,
    /// The author.
    pub author: Option<Author>,
    /// Its page on the web.
    pub url: Option<String>,
    /// When it was opened.
    #[serde(serialize_with = "serialize_time")]
    pub created_at: ZonedDateTime,
    /// Whether it is a draft.
    pub draft: bool,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
    /// The head commit's sha.
    pub head_sha: Option<String>,
    /// The repository the head branch lives in (a fork's path).
    pub head_repository: Option<String>,
}

/// A review of a pull request.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestReview {
    /// The provider.
    pub provider: ProviderName,
    /// The provider's id.
    pub id: String,
    /// The provider's state (`APPROVED`, `COMMENTED`, …).
    pub state: String,
    /// The body.
    pub body: Option<String>,
    /// The reviewer.
    pub author: Option<Author>,
    /// Its page on the web.
    pub url: Option<String>,
    /// When it was submitted; `None` for a pending review.
    #[serde(serialize_with = "serialize_optional_time")]
    pub submitted_at: Option<ZonedDateTime>,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

/// An inline review comment.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestReviewComment {
    /// The provider.
    pub provider: ProviderName,
    /// The provider's id.
    pub id: String,
    /// The body.
    pub body: String,
    /// The file.
    pub path: String,
    /// The line; `None` once the diff moved on (outdated).
    pub line: Option<i64>,
    /// The diff side.
    pub side: Option<DiffSide>,
    /// The author.
    pub author: Option<Author>,
    /// Its page on the web.
    pub url: Option<String>,
    /// When it was written.
    #[serde(serialize_with = "serialize_optional_time")]
    pub created_at: Option<ZonedDateTime>,
    /// The review it belongs to.
    pub review_id: Option<String>,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

impl PullRequestReviewComment {
    /// Whether the diff moved on since it was written.
    pub fn is_outdated(&self) -> bool {
        self.line.is_none()
    }
}

/// The reviews of a pull request, with their inline comments.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PullRequestReviews {
    /// The reviews.
    pub reviews: Vec<PullRequestReview>,
    /// The inline comments.
    pub comments: Vec<PullRequestReviewComment>,
}

impl PullRequestReviews {
    /// The most recently submitted review.
    pub fn latest(&self) -> Option<&PullRequestReview> {
        let mut latest: Option<&PullRequestReview> = None;
        for review in &self.reviews {
            let Some(at) = &review.submitted_at else { continue };
            if latest
                .and_then(|current| current.submitted_at.as_ref())
                .is_none_or(|current| at.timestamp() > current.timestamp())
            {
                latest = Some(review);
            }
        }
        latest
    }

    /// The inline comments of one review (by id).
    pub fn comments_for(&self, review_id: &str) -> Vec<&PullRequestReviewComment> {
        self.comments
            .iter()
            .filter(|comment| comment.review_id.as_deref() == Some(review_id))
            .collect()
    }

    /// Whether there are no reviews and no comments.
    pub fn is_empty(&self) -> bool {
        self.reviews.is_empty() && self.comments.is_empty()
    }
}

/// The rate limit the provider reported on its last answer.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitStatus {
    /// The budget.
    pub limit: i64,
    /// What is left.
    pub remaining: i64,
    /// What is used.
    pub used: i64,
    /// When the budget resets.
    #[serde(serialize_with = "serialize_optional_time")]
    pub reset_at: Option<ZonedDateTime>,
}

/// A release.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    /// The provider.
    pub provider: ProviderName,
    /// The provider's id.
    pub id: String,
    /// The tag.
    pub tag_name: String,
    /// The title.
    pub name: Option<String>,
    /// The notes.
    pub body: Option<String>,
    /// Whether it is a draft.
    pub draft: bool,
    /// Whether it is a pre-release.
    pub prerelease: bool,
    /// Its page on the web.
    pub url: Option<String>,
    /// When it was created.
    #[serde(serialize_with = "serialize_optional_time")]
    pub created_at: Option<ZonedDateTime>,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

/// A tag.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tag {
    /// The provider.
    pub provider: ProviderName,
    /// The tag name.
    pub name: String,
    /// The commit it points at.
    pub sha: Option<String>,
    /// Its URL.
    pub url: Option<String>,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

/// A repository webhook.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Webhook {
    /// The provider.
    pub provider: ProviderName,
    /// The provider's id.
    pub id: String,
    /// Where deliveries go.
    pub url: String,
    /// The events it subscribes to.
    pub events: Vec<String>,
    /// Whether it delivers.
    pub active: bool,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

/// A CI workflow run (GitHub Actions).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRun {
    /// The provider.
    pub provider: ProviderName,
    /// The run id.
    pub id: String,
    /// The workflow's id.
    pub workflow_id: String,
    /// The title shown in the UI.
    pub display_title: String,
    /// Where it is.
    pub status: WorkflowStatus,
    /// What triggered it (`push`, `workflow_dispatch`, …).
    pub event: String,
    /// The workflow file.
    pub path: String,
    /// The head commit.
    pub head_sha: String,
    /// When it was created.
    #[serde(serialize_with = "serialize_time")]
    pub created_at: ZonedDateTime,
    /// When it last changed.
    #[serde(serialize_with = "serialize_time")]
    pub updated_at: ZonedDateTime,
    /// How it ended.
    pub conclusion: Option<WorkflowConclusion>,
    /// The workflow's name.
    pub name: Option<String>,
    /// The head branch.
    pub head_branch: Option<String>,
    /// The repository of the head commit.
    pub head_repository: Option<String>,
    /// The run number.
    pub run_number: i64,
    /// The attempt.
    pub run_attempt: i64,
    /// Who started it.
    pub actor: Option<Owner>,
    /// Who started this attempt.
    pub triggering_actor: Option<Owner>,
    /// Its page.
    pub url: Option<String>,
    /// When this attempt started.
    #[serde(serialize_with = "serialize_optional_time")]
    pub run_started_at: Option<ZonedDateTime>,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

impl WorkflowRun {
    /// Whether it completed.
    pub fn is_completed(&self) -> bool {
        self.status == WorkflowStatus::Completed
    }

    /// Whether it is still going.
    pub fn is_active(&self) -> bool {
        !self.is_completed()
    }

    /// Whether it completed successfully.
    pub fn succeeded(&self) -> bool {
        self.is_completed() && self.conclusion == Some(WorkflowConclusion::Success)
    }

    /// Whether it was cancelled.
    pub fn was_cancelled(&self) -> bool {
        self.is_completed() && self.conclusion == Some(WorkflowConclusion::Cancelled)
    }
}

/// A job of a workflow run.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowJob {
    /// The provider.
    pub provider: ProviderName,
    /// The job id.
    pub id: String,
    /// The run id.
    pub run_id: String,
    /// The name.
    pub name: String,
    /// Where it is.
    pub status: WorkflowStatus,
    /// The head commit.
    pub head_sha: String,
    /// How it ended.
    pub conclusion: Option<WorkflowConclusion>,
    /// The attempt.
    pub run_attempt: i64,
    /// The workflow's name.
    pub workflow_name: Option<String>,
    /// The head branch.
    pub head_branch: Option<String>,
    /// When it started.
    #[serde(serialize_with = "serialize_optional_time")]
    pub started_at: Option<ZonedDateTime>,
    /// When it ended.
    #[serde(serialize_with = "serialize_optional_time")]
    pub completed_at: Option<ZonedDateTime>,
    /// The runner.
    pub runner_name: Option<String>,
    /// The runner labels.
    pub labels: Vec<String>,
    /// Its page.
    pub url: Option<String>,
    /// Its steps.
    pub steps: Vec<JobStep>,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

impl WorkflowJob {
    /// Whether it completed successfully.
    pub fn succeeded(&self) -> bool {
        self.status == WorkflowStatus::Completed && self.conclusion == Some(WorkflowConclusion::Success)
    }

    /// The step named `name`.
    pub fn step(&self, name: &str) -> Option<&JobStep> {
        self.steps.iter().find(|step| step.name == name)
    }
}

/// A push, force push, branch change or merge (GitHub's activity API).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    /// The provider.
    pub provider: ProviderName,
    /// The provider's id.
    pub id: String,
    /// What happened.
    pub r#type: ActivityType,
    /// The ref it happened on.
    pub r#ref: String,
    /// The sha before.
    pub before: Option<String>,
    /// The sha after.
    pub after: Option<String>,
    /// Who did it.
    pub actor: Option<Owner>,
    /// When.
    #[serde(serialize_with = "serialize_time")]
    pub occurred_at: ZonedDateTime,
    /// The provider's payload.
    #[serde(skip)]
    pub raw: Value,
}

/// One failed key of a batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BatchError {
    /// The key (a path, a file, an id).
    pub key: String,
    /// The HTTP status, when an answer arrived.
    pub status: Option<u16>,
    /// What went wrong.
    pub message: String,
}

/// The outcome of a batch: results and errors by key, in input order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BatchResult<T> {
    /// The results by key.
    pub results: Vec<(String, T)>,
    /// The errors by key.
    pub errors: Vec<(String, BatchError)>,
}

impl<T> BatchResult<T> {
    /// Whether every key succeeded.
    pub fn successful(&self) -> bool {
        self.errors.is_empty()
    }

    /// Whether a key failed.
    pub fn failed(&self) -> bool {
        !self.successful()
    }

    /// The result of `key`.
    pub fn get(&self, key: &str) -> Option<&T> {
        self.results
            .iter()
            .find(|(found, _)| found == key)
            .map(|(_, result)| result)
    }

    /// The number of results.
    pub fn len(&self) -> usize {
        self.results.len()
    }

    /// Whether there are no results.
    pub fn is_empty(&self) -> bool {
        self.results.is_empty()
    }

    /// The result, or [`GitError::Batch`](crate::GitError::Batch) when a key failed.
    pub fn throw_on_error(self) -> Result<Self, crate::GitError> {
        if self.failed() {
            return Err(crate::GitError::Batch {
                errors: self.errors.into_iter().map(|(_, error)| error).collect(),
            });
        }
        Ok(self)
    }
}

/// The languages of a repository and their byte counts (GitLab: percentages), in the
/// provider's order.
pub type Languages = Vec<(String, i64)>;
