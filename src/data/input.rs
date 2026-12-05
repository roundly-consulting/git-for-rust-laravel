//! What write operations take. Each `new` checks what the PHP twin's constructor checks and
//! fails with its message; providers check again before they send, so a struct built field by
//! field is held to the same rules.

use package_toolkit_for_rust_laravel::config::Secret;
use serde_json::Value;

use crate::enums::{CommentTarget, DiffSide, ReviewEvent};
use crate::error::GitError;
use crate::support::path_guard;

fn require(value: &str, message: &str) -> Result<(), GitError> {
    if value.trim().is_empty() {
        Err(GitError::invalid_argument(message))
    } else {
        Ok(())
    }
}

/// A branch to create.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewBranch {
    /// The branch name.
    pub name: String,
    /// The ref it starts at (a branch, tag or sha).
    pub from_ref: String,
}

impl NewBranch {
    /// A branch `name` from `from_ref`.
    pub fn new(name: impl Into<String>, from_ref: impl Into<String>) -> Result<Self, GitError> {
        let branch = Self {
            name: name.into(),
            from_ref: from_ref.into(),
        };
        branch.validate()?;
        Ok(branch)
    }

    /// Checks the fields.
    pub fn validate(&self) -> Result<(), GitError> {
        require(&self.name, "Branch name must not be empty.")?;
        require(&self.from_ref, "Base ref must not be empty.")
    }
}

/// A comment on an issue or pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewComment {
    /// The issue or pull request number.
    pub number: u64,
    /// The body.
    pub body: String,
    /// What it comments on (GitLab needs it).
    pub target: Option<CommentTarget>,
}

impl NewComment {
    /// A comment on `number`.
    pub fn new(number: u64, body: impl Into<String>) -> Result<Self, GitError> {
        let comment = Self {
            number,
            body: body.into(),
            target: None,
        };
        comment.validate()?;
        Ok(comment)
    }

    /// The same comment, on `target`.
    #[must_use]
    pub fn target(mut self, target: CommentTarget) -> Self {
        self.target = Some(target);
        self
    }

    /// Checks the fields.
    pub fn validate(&self) -> Result<(), GitError> {
        require(&self.body, "Comment body must not be empty.")
    }
}

/// A file to create.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewFile {
    /// The path.
    pub path: String,
    /// The contents.
    pub content: Vec<u8>,
    /// The commit message.
    pub message: String,
    /// The branch to commit to.
    pub branch: String,
}

impl NewFile {
    /// A file at `path`.
    pub fn new(
        path: impl Into<String>,
        content: impl Into<Vec<u8>>,
        message: impl Into<String>,
        branch: impl Into<String>,
    ) -> Result<Self, GitError> {
        let file = Self {
            path: path.into(),
            content: content.into(),
            message: message.into(),
            branch: branch.into(),
        };
        file.validate()?;
        Ok(file)
    }

    /// Checks the fields.
    pub fn validate(&self) -> Result<(), GitError> {
        require(&self.path, "File path must not be empty.")?;
        require(&self.message, "Commit message must not be empty.")?;
        require(&self.branch, "Branch must not be empty.")
    }
}

/// A new version of an existing file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatedFile {
    /// The path.
    pub path: String,
    /// The new contents.
    pub content: Vec<u8>,
    /// The commit message.
    pub message: String,
    /// The branch to commit to.
    pub branch: String,
    /// The sha of the blob being replaced.
    pub sha: String,
}

impl UpdatedFile {
    /// An update of the file at `path`.
    pub fn new(
        path: impl Into<String>,
        content: impl Into<Vec<u8>>,
        message: impl Into<String>,
        branch: impl Into<String>,
        sha: impl Into<String>,
    ) -> Result<Self, GitError> {
        let file = Self {
            path: path.into(),
            content: content.into(),
            message: message.into(),
            branch: branch.into(),
            sha: sha.into(),
        };
        file.validate()?;
        Ok(file)
    }

    /// Checks the fields.
    pub fn validate(&self) -> Result<(), GitError> {
        require(&self.path, "File path must not be empty.")?;
        require(&self.message, "Commit message must not be empty.")?;
        require(&self.branch, "Branch must not be empty.")?;
        require(&self.sha, "File sha must not be empty.")
    }
}

/// A pull request to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPullRequest {
    /// The title.
    pub title: String,
    /// The branch to merge from.
    pub head: String,
    /// The branch to merge into.
    pub base: String,
    /// The description.
    pub body: Option<String>,
}

impl NewPullRequest {
    /// A pull request merging `head` into `base`.
    pub fn new(title: impl Into<String>, head: impl Into<String>, base: impl Into<String>) -> Result<Self, GitError> {
        let pull = Self {
            title: title.into(),
            head: head.into(),
            base: base.into(),
            body: None,
        };
        pull.validate()?;
        Ok(pull)
    }

    /// The same pull request, with a description.
    #[must_use]
    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = Some(body.into());
        self
    }

    /// Checks the fields.
    pub fn validate(&self) -> Result<(), GitError> {
        require(&self.title, "Pull request title must not be empty.")?;
        require(&self.head, "Pull request head ref must not be empty.")?;
        require(&self.base, "Pull request base ref must not be empty.")
    }
}

/// A release to publish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRelease {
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
}

impl NewRelease {
    /// A release of `tag_name`.
    pub fn new(tag_name: impl Into<String>) -> Result<Self, GitError> {
        let release = Self {
            tag_name: tag_name.into(),
            name: None,
            body: None,
            draft: false,
            prerelease: false,
        };
        release.validate()?;
        Ok(release)
    }

    /// The same release, titled.
    #[must_use]
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// The same release, with notes.
    #[must_use]
    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = Some(body.into());
        self
    }

    /// The same release, as a draft.
    #[must_use]
    pub fn draft(mut self, draft: bool) -> Self {
        self.draft = draft;
        self
    }

    /// The same release, as a pre-release.
    #[must_use]
    pub fn prerelease(mut self, prerelease: bool) -> Self {
        self.prerelease = prerelease;
        self
    }

    /// Checks the fields.
    pub fn validate(&self) -> Result<(), GitError> {
        require(&self.tag_name, "Release tag name must not be empty.")
    }
}

/// A repository to create.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NewRepository {
    /// The name.
    pub name: String,
    /// Whether it is private.
    pub private: bool,
    /// The description.
    pub description: Option<String>,
    /// The organization or namespace; `None`: the authenticated account.
    pub owner: Option<String>,
    /// The template repository (`owner/repo`) to generate it from.
    pub template: Option<String>,
    /// Whether to commit a README so it has a branch.
    pub auto_init: bool,
    /// The default branch (needs an initial commit: `auto_init` or a template).
    pub default_branch: Option<String>,
}

impl NewRepository {
    /// A repository named `name`.
    pub fn new(name: impl Into<String>) -> Result<Self, GitError> {
        let repository = Self {
            name: name.into(),
            ..Self::default()
        };
        repository.validate()?;
        Ok(repository)
    }

    /// The same repository, private or public.
    #[must_use]
    pub fn private(mut self, private: bool) -> Self {
        self.private = private;
        self
    }

    /// The same repository, described.
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// The same repository, in `owner`.
    #[must_use]
    pub fn owner(mut self, owner: impl Into<String>) -> Self {
        self.owner = Some(owner.into());
        self
    }

    /// The same repository, generated from `template` (`owner/repo`).
    #[must_use]
    pub fn template(mut self, template: impl Into<String>) -> Self {
        self.template = Some(template.into());
        self
    }

    /// The same repository, with an initial commit.
    #[must_use]
    pub fn auto_init(mut self, auto_init: bool) -> Self {
        self.auto_init = auto_init;
        self
    }

    /// The same repository, with `branch` as its default branch.
    #[must_use]
    pub fn default_branch(mut self, branch: impl Into<String>) -> Self {
        self.default_branch = Some(branch.into());
        self
    }

    /// Checks the fields, including that a default branch has an initial commit to name.
    pub fn validate(&self) -> Result<(), GitError> {
        require(&self.name, "Repository name must not be empty.")?;
        if let Some(template) = &self.template {
            let parts: Vec<&str> = template.split('/').collect();
            let valid =
                matches!(parts.as_slice(), [owner, name] if !owner.trim().is_empty() && !name.trim().is_empty());
            if !valid {
                return Err(GitError::invalid_argument(format!(
                    "Repository template [{template}] must be a \"owner/repo\" selector."
                )));
            }
        }
        if self.default_branch.is_some() && !self.auto_init && self.template.is_none() {
            return Err(GitError::invalid_argument(
                "A default branch requires an initial commit — set autoInit or template.",
            ));
        }
        Ok(())
    }
}

/// An inline comment of a review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewReviewComment {
    /// The file.
    pub path: String,
    /// The (last) line.
    pub line: i64,
    /// The body.
    pub body: String,
    /// The diff side.
    pub side: DiffSide,
    /// The first line of a multi-line span.
    pub start_line: Option<i64>,
}

impl NewReviewComment {
    /// A comment on `line` of `path`, on the new side.
    pub fn new(path: impl Into<String>, line: i64, body: impl Into<String>) -> Result<Self, GitError> {
        let comment = Self {
            path: path.into(),
            line,
            body: body.into(),
            side: DiffSide::Right,
            start_line: None,
        };
        comment.validate()?;
        Ok(comment)
    }

    /// The same comment, on `side`.
    #[must_use]
    pub fn side(mut self, side: DiffSide) -> Self {
        self.side = side;
        self
    }

    /// The same comment, spanning from `start_line`.
    #[must_use]
    pub fn start_line(mut self, start_line: i64) -> Self {
        self.start_line = Some(start_line);
        self
    }

    /// Checks the fields.
    pub fn validate(&self) -> Result<(), GitError> {
        require(&self.path, "Review comment path must not be empty.")?;
        require(&self.body, "Review comment body must not be empty.")?;
        if self.line < 1 {
            return Err(GitError::invalid_argument("Review comment line must be 1 or greater."));
        }
        if let Some(start) = self.start_line {
            if start < 1 {
                return Err(GitError::invalid_argument(
                    "Review comment start line must be 1 or greater.",
                ));
            }
            if start >= self.line {
                return Err(GitError::invalid_argument(
                    "Review comment start line must come before its line.",
                ));
            }
        }
        Ok(())
    }
}

/// A review to publish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewReview {
    /// Approve, comment or request changes.
    pub event: ReviewEvent,
    /// The body (required unless approving).
    pub body: Option<String>,
    /// The inline comments.
    pub comments: Vec<NewReviewComment>,
}

impl NewReview {
    /// A review.
    pub fn new(event: ReviewEvent, body: Option<String>) -> Result<Self, GitError> {
        let review = Self {
            event,
            body,
            comments: Vec::new(),
        };
        review.validate()?;
        Ok(review)
    }

    /// The same review, with inline comments.
    #[must_use]
    pub fn comments(mut self, comments: impl IntoIterator<Item = NewReviewComment>) -> Self {
        self.comments = comments.into_iter().collect();
        self
    }

    /// Checks the fields.
    pub fn validate(&self) -> Result<(), GitError> {
        if self.event != ReviewEvent::Approve && self.body.as_deref().is_none_or(|body| body.trim().is_empty()) {
            return Err(GitError::invalid_argument(
                "A review that is not an approval must have a body.",
            ));
        }
        self.comments.iter().try_for_each(NewReviewComment::validate)
    }
}

/// A tag to create.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTag {
    /// The tag name.
    pub name: String,
    /// The ref it points at.
    pub r#ref: String,
}

impl NewTag {
    /// A tag `name` at `ref`.
    pub fn new(name: impl Into<String>, r#ref: impl Into<String>) -> Result<Self, GitError> {
        let tag = Self {
            name: name.into(),
            r#ref: r#ref.into(),
        };
        tag.validate()?;
        Ok(tag)
    }

    /// Checks the fields.
    pub fn validate(&self) -> Result<(), GitError> {
        require(&self.name, "Tag name must not be empty.")?;
        require(&self.r#ref, "Tag ref must not be empty.")
    }
}

/// A webhook to register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWebhook {
    /// Where deliveries go.
    pub url: String,
    /// The events (canonical `push`, `pull_request`, `issues`, or the provider's own names).
    pub events: Vec<String>,
    /// The signing secret.
    pub secret: Option<Secret>,
    /// Whether it delivers.
    pub active: bool,
}

impl NewWebhook {
    /// A webhook to `url` for `push` events.
    pub fn new(url: impl Into<String>) -> Result<Self, GitError> {
        let webhook = Self {
            url: url.into(),
            events: vec!["push".to_owned()],
            secret: None,
            active: true,
        };
        webhook.validate()?;
        Ok(webhook)
    }

    /// The same webhook, for `events`.
    #[must_use]
    pub fn events(mut self, events: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.events = events.into_iter().map(Into::into).collect();
        self
    }

    /// The same webhook, signed with `secret`.
    #[must_use]
    pub fn secret(mut self, secret: impl Into<String>) -> Self {
        self.secret = Some(Secret::new(secret));
        self
    }

    /// The same webhook, active or not.
    #[must_use]
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Checks the fields.
    pub fn validate(&self) -> Result<(), GitError> {
        require(&self.url, "Webhook url must not be empty.")?;
        if self.events.is_empty() {
            return Err(GitError::invalid_argument(
                "Webhook must subscribe to at least one event.",
            ));
        }
        Ok(())
    }
}

/// A workflow input: a string, number or boolean.
#[derive(Debug, Clone, PartialEq)]
pub enum WorkflowInput {
    /// Text.
    String(String),
    /// An integer.
    Int(i64),
    /// A float.
    Float(f64),
    /// A boolean.
    Bool(bool),
}

impl WorkflowInput {
    pub(crate) fn to_json(&self) -> Value {
        match self {
            Self::String(text) => Value::from(text.as_str()),
            Self::Int(number) => Value::from(*number),
            Self::Float(number) => Value::from(*number),
            Self::Bool(flag) => Value::from(*flag),
        }
    }

    /// The input a JSON scalar holds; `None` for null, arrays and objects.
    pub fn from_json(value: &Value) -> Option<Self> {
        match value {
            Value::String(text) => Some(Self::String(text.clone())),
            Value::Bool(flag) => Some(Self::Bool(*flag)),
            Value::Number(number) => number
                .as_i64()
                .map(Self::Int)
                .or_else(|| number.as_f64().map(Self::Float)),
            _ => None,
        }
    }
}

impl From<&str> for WorkflowInput {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<String> for WorkflowInput {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<i64> for WorkflowInput {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<bool> for WorkflowInput {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<f64> for WorkflowInput {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

/// A workflow to start.
#[derive(Debug, Clone, PartialEq)]
pub struct NewWorkflowDispatch {
    /// The workflow: a `.yml` file name or a numeric id.
    pub workflow: String,
    /// The ref to run on.
    pub r#ref: String,
    /// The inputs, by name.
    pub inputs: Vec<(String, WorkflowInput)>,
}

impl NewWorkflowDispatch {
    /// A dispatch of `workflow` on `ref`.
    pub fn new(workflow: impl Into<String>, r#ref: impl Into<String>) -> Result<Self, GitError> {
        let dispatch = Self {
            workflow: workflow.into(),
            r#ref: r#ref.into(),
            inputs: Vec::new(),
        };
        dispatch.validate()?;
        Ok(dispatch)
    }

    /// The same dispatch, with `inputs`.
    #[must_use]
    pub fn inputs(mut self, inputs: impl IntoIterator<Item = (impl Into<String>, impl Into<WorkflowInput>)>) -> Self {
        self.inputs = inputs
            .into_iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect();
        self
    }

    /// The same dispatch, with inputs from JSON (an object of strings, numbers and booleans), as
    /// a host receives them. A list or a non-scalar value fails with the PHP twin's message.
    pub fn inputs_from_json(mut self, inputs: &Value) -> Result<Self, GitError> {
        let entries: Vec<(String, &Value)> = match inputs {
            Value::Object(map) => map.iter().map(|(name, value)| (name.clone(), value)).collect(),
            Value::Array(list) => {
                if !list.is_empty() {
                    return Err(GitError::invalid_argument(
                        "Workflow inputs are keyed by input name; got the positional key [0].",
                    ));
                }
                Vec::new()
            }
            Value::Null => Vec::new(),
            _ => {
                return Err(GitError::invalid_argument(
                    "Workflow inputs are keyed by input name; got the positional key [0].",
                ));
            }
        };
        let mut parsed = Vec::with_capacity(entries.len());
        for (name, value) in entries {
            let input = WorkflowInput::from_json(value).ok_or_else(|| {
                GitError::invalid_argument(format!("Workflow input [{name}] must be a string, number or boolean."))
            })?;
            parsed.push((name, input));
        }
        self.inputs = parsed;
        Ok(self)
    }

    /// Checks the workflow and ref.
    pub fn validate(&self) -> Result<(), GitError> {
        path_guard::workflow(&self.workflow)?;
        path_guard::r#ref("workflow ref", &self.r#ref)?;
        Ok(())
    }

    pub(crate) fn inputs_json(&self) -> serde_json::Map<String, Value> {
        self.inputs
            .iter()
            .map(|(name, value)| (name.clone(), value.to_json()))
            .collect()
    }
}
