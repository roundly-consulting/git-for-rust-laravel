//! The closed sets: providers, features, states and the wire values of reviews and workflows.
//! Each case's value is the PHP twin's backed-enum value.

use enums_for_rust_laravel::Helpers;
use serde::{Deserialize, Serialize};

use crate::data::FeatureInfo;

/// A git host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Helpers)]
#[serde(rename_all = "snake_case")]
pub enum ProviderName {
    /// GitHub (github.com, GHE.com and GitHub Enterprise Server).
    Github,
    /// GitLab (gitlab.com and self-managed).
    Gitlab,
    /// Bitbucket Cloud.
    Bitbucket,
}

impl ProviderName {
    /// Every provider.
    pub const ALL: [Self; 3] = [Self::Github, Self::Gitlab, Self::Bitbucket];

    /// The config and URL key: `github`, `gitlab` or `bitbucket`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Github => "github",
            Self::Gitlab => "gitlab",
            Self::Bitbucket => "bitbucket",
        }
    }

    /// The display name: `GitHub`, `GitLab` or `Bitbucket`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Github => "GitHub",
            Self::Gitlab => "GitLab",
            Self::Bitbucket => "Bitbucket",
        }
    }

    /// The public API's base URL.
    pub fn api_base_url(self) -> &'static str {
        match self {
            Self::Github => "https://api.github.com",
            Self::Gitlab => "https://gitlab.com",
            Self::Bitbucket => "https://api.bitbucket.org",
        }
    }

    /// The provider named `key` (`github`, `gitlab` or `bitbucket`).
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|name| name.key() == key)
    }
}

/// Something a provider may be able to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Helpers)]
#[allow(missing_docs)]
pub enum Feature {
    #[serde(rename = "repositories")]
    ListRepositories,
    #[serde(rename = "repository")]
    FindRepository,
    #[serde(rename = "commits")]
    ListCommits,
    #[serde(rename = "commit")]
    FindCommit,
    #[serde(rename = "branches")]
    ListRepositoryBranches,
    #[serde(rename = "branch")]
    FindBranch,
    #[serde(rename = "pull_requests")]
    ListPullRequests,
    #[serde(rename = "pull_request")]
    FindPullRequest,
    #[serde(rename = "issues")]
    ListIssues,
    #[serde(rename = "issue")]
    FindIssue,
    #[serde(rename = "tags")]
    ListTags,
    #[serde(rename = "releases")]
    ListReleases,
    #[serde(rename = "release")]
    FindRelease,
    #[serde(rename = "contents")]
    FileContents,
    #[serde(rename = "compare")]
    Compare,
    #[serde(rename = "contributors")]
    ListContributors,
    #[serde(rename = "languages")]
    Languages,
    #[serde(rename = "search_repositories")]
    SearchRepositories,
    #[serde(rename = "create_repository")]
    CreateRepository,
    #[serde(rename = "generate_from_template")]
    GenerateFromTemplate,
    #[serde(rename = "create_branch")]
    CreateBranch,
    #[serde(rename = "create_file")]
    CreateFile,
    #[serde(rename = "update_file")]
    UpdateFile,
    #[serde(rename = "create_pull_request")]
    CreatePullRequest,
    #[serde(rename = "close_pull_request")]
    ClosePullRequest,
    #[serde(rename = "approve_pull_request")]
    ApprovePullRequest,
    #[serde(rename = "review_pull_request")]
    ReviewPullRequest,
    #[serde(rename = "pull_request_reviews")]
    ListPullRequestReviews,
    #[serde(rename = "merge_pull_request")]
    MergePullRequest,
    #[serde(rename = "create_comment")]
    CreateComment,
    #[serde(rename = "create_release")]
    CreateRelease,
    #[serde(rename = "create_tag")]
    CreateTag,
    #[serde(rename = "create_webhook")]
    CreateWebhook,
    #[serde(rename = "delete_webhook")]
    DeleteWebhook,
    #[serde(rename = "list_webhooks")]
    ListWebhooks,
    #[serde(rename = "installation")]
    FindInstallation,
    #[serde(rename = "installations")]
    ListInstallations,
    #[serde(rename = "installation_repositories")]
    ListInstallationRepositories,
    #[serde(rename = "activity")]
    RepositoryActivity,
    #[serde(rename = "dispatch_workflow")]
    DispatchWorkflow,
    #[serde(rename = "workflow_runs")]
    ListWorkflowRuns,
    #[serde(rename = "workflow_run")]
    FindWorkflowRun,
    #[serde(rename = "workflow_jobs")]
    ListWorkflowJobs,
    #[serde(rename = "cancel_workflow_run")]
    CancelWorkflowRun,
}

impl Feature {
    /// The wire value, such as `pull_requests`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ListRepositories => "repositories",
            Self::FindRepository => "repository",
            Self::ListCommits => "commits",
            Self::FindCommit => "commit",
            Self::ListRepositoryBranches => "branches",
            Self::FindBranch => "branch",
            Self::ListPullRequests => "pull_requests",
            Self::FindPullRequest => "pull_request",
            Self::ListIssues => "issues",
            Self::FindIssue => "issue",
            Self::ListTags => "tags",
            Self::ListReleases => "releases",
            Self::FindRelease => "release",
            Self::FileContents => "contents",
            Self::Compare => "compare",
            Self::ListContributors => "contributors",
            Self::Languages => "languages",
            Self::SearchRepositories => "search_repositories",
            Self::CreateRepository => "create_repository",
            Self::GenerateFromTemplate => "generate_from_template",
            Self::CreateBranch => "create_branch",
            Self::CreateFile => "create_file",
            Self::UpdateFile => "update_file",
            Self::CreatePullRequest => "create_pull_request",
            Self::ClosePullRequest => "close_pull_request",
            Self::ApprovePullRequest => "approve_pull_request",
            Self::ReviewPullRequest => "review_pull_request",
            Self::ListPullRequestReviews => "pull_request_reviews",
            Self::MergePullRequest => "merge_pull_request",
            Self::CreateComment => "create_comment",
            Self::CreateRelease => "create_release",
            Self::CreateTag => "create_tag",
            Self::CreateWebhook => "create_webhook",
            Self::DeleteWebhook => "delete_webhook",
            Self::ListWebhooks => "list_webhooks",
            Self::FindInstallation => "installation",
            Self::ListInstallations => "installations",
            Self::ListInstallationRepositories => "installation_repositories",
            Self::RepositoryActivity => "activity",
            Self::DispatchWorkflow => "dispatch_workflow",
            Self::ListWorkflowRuns => "workflow_runs",
            Self::FindWorkflowRun => "workflow_run",
            Self::ListWorkflowJobs => "workflow_jobs",
            Self::CancelWorkflowRun => "cancel_workflow_run",
        }
    }

    /// The feature with the wire value `value`.
    pub fn from_value(value: &str) -> Option<Self> {
        Self::CASES.iter().copied().find(|feature| feature.as_str() == value)
    }

    /// What the feature does, in one sentence.
    pub fn description(self) -> &'static str {
        match self {
            Self::ListRepositories => "List of all repositories accessible by credentials.",
            Self::FindRepository => "Get details of specific repository by name, accessible by credentials.",
            Self::ListCommits => "List of all branch commits accessible by credentials.",
            Self::FindCommit => "Get details of specific commit by sha hash, accessible by credentials.",
            Self::ListRepositoryBranches => "List of all repository branches.",
            Self::FindBranch => "Get the head commit of one branch, by its exact name.",
            Self::ListPullRequests => "List pull/merge requests for a repository.",
            Self::FindPullRequest => "Get a single pull/merge request by number.",
            Self::ListIssues => "List issues for a repository.",
            Self::FindIssue => "Get a single issue by number.",
            Self::ListTags => "List tags for a repository.",
            Self::ListReleases => "List releases for a repository.",
            Self::FindRelease => "Get a single release by tag or id.",
            Self::FileContents => "Fetch the decoded contents of a file.",
            Self::Compare => "Compare two refs and list changed files.",
            Self::ListContributors => "List contributors for a repository.",
            Self::Languages => "List the languages used in a repository.",
            Self::SearchRepositories => "Search repositories by query.",
            Self::CreateRepository => "Create a new repository.",
            Self::GenerateFromTemplate => {
                "Create a new repository from a template repository, with its initial commit already in place."
            }
            Self::CreateBranch => "Create a branch from a base ref.",
            Self::CreateFile => "Create a new file in a repository.",
            Self::UpdateFile => "Update an existing file in a repository.",
            Self::CreatePullRequest => "Open a new pull/merge request.",
            Self::ClosePullRequest => "Close a pull/merge request without merging it.",
            Self::ApprovePullRequest => "Approve a pull/merge request as the authenticated account.",
            Self::ReviewPullRequest => "Publish a review on a pull/merge request, with inline comments.",
            Self::ListPullRequestReviews => {
                "Read the reviews left on a pull/merge request, with their inline comments."
            }
            Self::MergePullRequest => "Merge a pull/merge request.",
            Self::CreateComment => "Add a comment to a pull request, merge request, or issue.",
            Self::CreateRelease => "Create a new release.",
            Self::CreateTag => "Create a new tag.",
            Self::CreateWebhook => "Register a repository webhook.",
            Self::DeleteWebhook => "Remove a repository webhook.",
            Self::ListWebhooks => "List the webhooks registered on a repository.",
            Self::FindInstallation => "Get a single app installation (authenticated as the app itself).",
            Self::ListInstallations => "List every account this app is installed on (authenticated as the app itself).",
            Self::ListInstallationRepositories => "List the repositories one installation can reach.",
            Self::RepositoryActivity => {
                "List the pushes, force pushes, branch creations and deletions, and merges on a repository, newest first."
            }
            Self::DispatchWorkflow => "Start a CI workflow on a ref, with inputs.",
            Self::ListWorkflowRuns => "List the CI workflow runs of a repository or of one workflow, newest first.",
            Self::FindWorkflowRun => "Get a single CI workflow run by id.",
            Self::ListWorkflowJobs => "List the jobs (and their steps) of a CI workflow run.",
            Self::CancelWorkflowRun => "Cancel a CI workflow run.",
        }
    }

    /// The feature as a [`FeatureInfo`].
    pub fn info(self, supported: bool) -> FeatureInfo {
        FeatureInfo {
            id: self,
            description: self.description().to_owned(),
            supported,
        }
    }
}

macro_rules! wire_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident => $value:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Helpers)]
        pub enum $name {
            $($(#[$vmeta])* #[serde(rename = $value)] $variant,)+
        }

        impl $name {
            /// The wire value.
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $value,)+ }
            }

            /// The case with the wire value `value`.
            pub fn from_value(value: &str) -> Option<Self> {
                match value { $($value => Some(Self::$variant),)+ _ => None }
            }
        }
    };
}

wire_enum!(
    /// What happened on a repository (GitHub's activity API).
    ActivityType {
        /// A push.
        Push => "push",
        /// A force push.
        ForcePush => "force_push",
        /// A branch was created.
        BranchCreation => "branch_creation",
        /// A branch was deleted.
        BranchDeletion => "branch_deletion",
        /// A pull request was merged.
        PullRequestMerge => "pr_merge",
        /// The merge queue merged.
        MergeQueueMerge => "merge_queue_merge",
        /// A value GitHub didn't document.
        Unknown => "unknown",
    }
);

wire_enum!(
    /// What a comment is attached to (GitLab numbers issues and merge requests separately).
    CommentTarget {
        /// An issue.
        Issue => "issue",
        /// A pull or merge request.
        PullRequest => "pull_request",
    }
);

wire_enum!(
    /// How two refs relate.
    ComparisonStatus {
        /// The head is ahead of the base.
        Ahead => "ahead",
        /// The head is behind the base.
        Behind => "behind",
        /// They are the same commit.
        Identical => "identical",
        /// Both have commits the other lacks.
        Diverged => "diverged",
    }
);

wire_enum!(
    /// The side of a diff a review comment is anchored to.
    DiffSide {
        /// The old file.
        Left => "left",
        /// The new file.
        Right => "right",
    }
);

impl DiffSide {
    /// The value GitHub's API takes: `LEFT` or `RIGHT`.
    pub fn wire(self) -> &'static str {
        match self {
            Self::Left => "LEFT",
            Self::Right => "RIGHT",
        }
    }
}

wire_enum!(
    /// How a pull request is merged.
    MergeMethod {
        /// A merge commit.
        Merge => "merge",
        /// One squashed commit.
        Squash => "squash",
        /// The commits rebased onto the base.
        Rebase => "rebase",
    }
);

// `wire_enum!` derives a fixed set, so the default can't be a `#[default]` attribute.
#[allow(clippy::derivable_impls)]
impl Default for MergeMethod {
    fn default() -> Self {
        Self::Merge
    }
}

wire_enum!(
    /// The state of a pull request or issue, across providers.
    ResourceState {
        /// Open.
        Open => "open",
        /// Closed without merging.
        Closed => "closed",
        /// Merged.
        Merged => "merged",
        /// A draft.
        Draft => "draft",
        /// A value the provider didn't document.
        Unknown => "unknown",
    }
);

impl ResourceState {
    /// The state a provider's raw value means.
    pub fn from_provider(provider: ProviderName, raw: &str) -> Self {
        let value = raw.to_lowercase();
        match (provider, value.as_str()) {
            (ProviderName::Github | ProviderName::Bitbucket, "open") | (ProviderName::Gitlab, "opened") => Self::Open,
            (ProviderName::Github, "closed")
            | (ProviderName::Gitlab, "closed" | "locked")
            | (ProviderName::Bitbucket, "declined" | "superseded") => Self::Closed,
            (_, "merged") => Self::Merged,
            _ => Self::Unknown,
        }
    }
}

wire_enum!(
    /// The kind of review to publish.
    ReviewEvent {
        /// A comment, neither approving nor blocking.
        Comment => "comment",
        /// An approval.
        Approve => "approve",
        /// A request for changes.
        RequestChanges => "request_changes",
    }
);

impl ReviewEvent {
    /// The value GitHub's API takes.
    pub fn wire(self) -> &'static str {
        match self {
            Self::Comment => "COMMENT",
            Self::Approve => "APPROVE",
            Self::RequestChanges => "REQUEST_CHANGES",
        }
    }
}

wire_enum!(
    /// How a workflow run or job ended.
    WorkflowConclusion {
        /// Succeeded.
        Success => "success",
        /// Failed.
        Failure => "failure",
        /// Neutral.
        Neutral => "neutral",
        /// Cancelled.
        Cancelled => "cancelled",
        /// Skipped.
        Skipped => "skipped",
        /// Timed out.
        TimedOut => "timed_out",
        /// Waits for an action.
        ActionRequired => "action_required",
        /// Stale.
        Stale => "stale",
        /// Failed to start.
        StartupFailure => "startup_failure",
        /// A value GitHub didn't document.
        Unknown => "unknown",
    }
);

impl WorkflowConclusion {
    /// The conclusion a wire value means: `None` for null, [`Unknown`](Self::Unknown) for an
    /// undocumented value.
    pub fn from_wire(value: Option<&serde_json::Value>) -> Option<Self> {
        match value {
            None | Some(serde_json::Value::Null) => None,
            Some(value) => Some(value.as_str().and_then(Self::from_value).unwrap_or(Self::Unknown)),
        }
    }
}

wire_enum!(
    /// Where a workflow run or job is.
    WorkflowStatus {
        /// Requested.
        Requested => "requested",
        /// Queued.
        Queued => "queued",
        /// Pending.
        Pending => "pending",
        /// Waiting.
        Waiting => "waiting",
        /// Running.
        InProgress => "in_progress",
        /// Done.
        Completed => "completed",
        /// A value GitHub didn't document.
        Unknown => "unknown",
    }
);

impl WorkflowStatus {
    /// The status a wire value means; [`Unknown`](Self::Unknown) for anything undocumented.
    pub fn from_wire(value: Option<&serde_json::Value>) -> Self {
        value
            .and_then(serde_json::Value::as_str)
            .and_then(Self::from_value)
            .unwrap_or(Self::Unknown)
    }
}
