//! GitHub payloads into the package's data (`Mapping\GithubMapper`).

use serde_json::Value;

use crate::data::{
    Activity, Author, Commit, Installation, Issue, JobStep, Owner, PullRequest, PullRequestReview,
    PullRequestReviewComment, Release, Repository, Tag, WorkflowJob, WorkflowRun,
};
use crate::enums::{ActivityType, DiffSide, ProviderName, ResourceState, WorkflowConclusion, WorkflowStatus};
use crate::error::GitError;
use crate::providers::json::{
    at, boolean, filled, id, int, numeric, object, opt_bool, opt_str, opt_time, req_str, time, unix_time,
};
use crate::support::{now, parse_time};

const PROVIDER: ProviderName = ProviderName::Github;

pub(crate) fn repository(raw: &Value) -> Result<Repository, GitError> {
    let created_at = time(raw, &["created_at"])?;
    let last_activity_at = match at(raw, &["pushed_at"]) {
        Some(number) if number.is_number() => match unix_time(number) {
            Some(pushed) if number.as_f64() != Some(0.0) => pushed,
            Some(_) => created_at.clone(),
            None => return Err(GitError::unexpected("[pushed_at] is not a date")),
        },
        _ => match filled(raw, &["pushed_at"]).filter(|pushed| pushed != "0") {
            Some(pushed) => parse_time(&pushed).ok_or_else(|| GitError::unexpected("[pushed_at] is not a date"))?,
            None => created_at.clone(),
        },
    };
    Ok(Repository {
        provider: PROVIDER,
        id: id(raw, &["id"])?,
        path: req_str(raw, &["full_name"])?,
        name: req_str(raw, &["name"])?,
        description: opt_str(raw, &["description"]),
        default_branch: req_str(raw, &["default_branch"])?,
        owner: Owner {
            id: id(raw, &["owner", "id"])?,
            name: req_str(raw, &["owner", "login"])?,
            avatar: opt_str(raw, &["owner", "avatar_url"]),
            raw: at(raw, &["owner"]).cloned().unwrap_or(Value::Null),
        },
        created_at,
        last_activity_at,
        raw: raw.clone(),
        private: opt_bool(raw, &["private"]),
        language: filled(raw, &["language"]),
        web_url: filled(raw, &["html_url"]),
    })
}

pub(crate) fn installation(raw: &Value) -> Result<Installation, GitError> {
    let installation_id = match at(raw, &["id"]) {
        Some(Value::Number(number)) if number.is_i64() || number.is_u64() => number.to_string(),
        Some(Value::String(text)) if !text.is_empty() => text.clone(),
        _ => {
            return Err(GitError::invalid_argument(
                "A GitHub installation payload carried no usable id.",
            ));
        }
    };
    let permissions = object(raw, &["permissions"]).map_or_default(|map| {
        map.iter()
            .filter(|(_, access)| access.is_string())
            .map(|(name, access)| (name.clone(), access.clone()))
            .collect()
    });
    let suspended_at = filled(raw, &["suspended_at"]).map(|text| parse_time(&text).unwrap_or_else(now));
    Ok(Installation {
        provider: PROVIDER,
        id: installation_id,
        account_login: object(raw, &["account"])
            .and_then(|_| filled_or_string(raw, &["account", "login"]))
            .unwrap_or_default(),
        account_type: at(raw, &["account", "type"])
            .and_then(Value::as_str)
            .map_or_else(|| "Organization".to_owned(), str::to_owned),
        repository_selection: if at(raw, &["repository_selection"]).and_then(Value::as_str) == Some("all") {
            "all".to_owned()
        } else {
            "selected".to_owned()
        },
        permissions,
        suspended_at,
        raw: raw.clone(),
    })
}

fn filled_or_string(raw: &Value, path: &[&str]) -> Option<String> {
    at(raw, path).and_then(Value::as_str).map(str::to_owned)
}

fn required_id(raw: &Value, field: &str, resource: &str) -> Result<String, GitError> {
    match at(raw, &[field]) {
        Some(Value::Number(number)) if number.is_i64() || number.is_u64() => Ok(number.to_string()),
        Some(Value::String(text)) if !text.is_empty() => Ok(text.clone()),
        _ => Err(GitError::invalid_argument(format!(
            "A GitHub {resource} payload carried no usable [{field}]."
        ))),
    }
}

fn commit_or_null(raw: &Value, field: &str) -> Option<String> {
    filled(raw, &[field]).filter(|sha| !sha.trim_matches('0').is_empty())
}

pub(crate) fn owner(user: Option<&Value>) -> Option<Owner> {
    let user = user?;
    let login = filled(user, &["login"])?;
    Some(Owner {
        id: match at(user, &["id"]) {
            Some(Value::Number(number)) => number.to_string(),
            Some(Value::String(text)) => text.clone(),
            _ => String::new(),
        },
        name: login,
        avatar: at(user, &["avatar_url"]).and_then(Value::as_str).map(str::to_owned),
        raw: user.clone(),
    })
}

pub(crate) fn activity(raw: &Value) -> Result<Activity, GitError> {
    Ok(Activity {
        provider: PROVIDER,
        id: required_id(raw, "id", "activity")?,
        r#type: at(raw, &["activity_type"])
            .and_then(Value::as_str)
            .and_then(ActivityType::from_value)
            .unwrap_or(ActivityType::Unknown),
        r#ref: at(raw, &["ref"]).and_then(Value::as_str).unwrap_or_default().to_owned(),
        before: commit_or_null(raw, "before"),
        after: commit_or_null(raw, "after"),
        actor: owner(at(raw, &["actor"])),
        occurred_at: opt_time(raw, &["timestamp"])?
            .ok_or_else(|| GitError::invalid_argument("A GitHub activity payload carried no usable [timestamp]."))?,
        raw: raw.clone(),
    })
}

pub(crate) fn workflow_run(raw: &Value) -> Result<WorkflowRun, GitError> {
    let created_at = opt_time(raw, &["created_at"])?
        .ok_or_else(|| GitError::invalid_argument("A GitHub workflow run payload carried no usable [created_at]."))?;
    Ok(WorkflowRun {
        provider: PROVIDER,
        id: required_id(raw, "id", "workflow run")?,
        workflow_id: required_id(raw, "workflow_id", "workflow run")?,
        display_title: filled(raw, &["display_title"]).unwrap_or_default(),
        status: WorkflowStatus::from_wire(at(raw, &["status"])),
        event: filled(raw, &["event"]).unwrap_or_default(),
        path: filled(raw, &["path"]).unwrap_or_default(),
        head_sha: filled(raw, &["head_sha"]).unwrap_or_default(),
        updated_at: opt_time(raw, &["updated_at"])?.unwrap_or_else(|| created_at.clone()),
        created_at,
        conclusion: WorkflowConclusion::from_wire(at(raw, &["conclusion"])),
        name: filled(raw, &["name"]),
        head_branch: filled(raw, &["head_branch"]),
        head_repository: object(raw, &["head_repository"]).and_then(|_| filled(raw, &["head_repository", "full_name"])),
        run_number: numeric(raw, &["run_number"]).unwrap_or(1),
        run_attempt: numeric(raw, &["run_attempt"]).unwrap_or(1),
        actor: owner(at(raw, &["actor"])),
        triggering_actor: owner(at(raw, &["triggering_actor"])),
        url: filled(raw, &["html_url"]),
        run_started_at: opt_time(raw, &["run_started_at"])?,
        raw: raw.clone(),
    })
}

pub(crate) fn workflow_job(raw: &Value) -> Result<WorkflowJob, GitError> {
    let labels = crate::providers::json::list(raw, &["labels"])
        .iter()
        .filter_map(|label| label.as_str().map(str::to_owned))
        .collect();
    let steps = crate::providers::json::list(raw, &["steps"])
        .iter()
        .filter(|step| step.is_object() || step.is_array())
        .map(|step| {
            Ok(JobStep {
                number: numeric(step, &["number"]).unwrap_or(0),
                name: filled(step, &["name"]).unwrap_or_default(),
                status: WorkflowStatus::from_wire(at(step, &["status"])),
                conclusion: WorkflowConclusion::from_wire(at(step, &["conclusion"])),
                started_at: opt_time(step, &["started_at"])?,
                completed_at: opt_time(step, &["completed_at"])?,
            })
        })
        .collect::<Result<Vec<_>, GitError>>()?;
    Ok(WorkflowJob {
        provider: PROVIDER,
        id: required_id(raw, "id", "workflow job")?,
        run_id: required_id(raw, "run_id", "workflow job")?,
        name: filled(raw, &["name"]).unwrap_or_default(),
        status: WorkflowStatus::from_wire(at(raw, &["status"])),
        head_sha: filled(raw, &["head_sha"]).unwrap_or_default(),
        conclusion: WorkflowConclusion::from_wire(at(raw, &["conclusion"])),
        run_attempt: numeric(raw, &["run_attempt"]).unwrap_or(1),
        workflow_name: filled(raw, &["workflow_name"]),
        head_branch: filled(raw, &["head_branch"]),
        started_at: opt_time(raw, &["started_at"])?,
        completed_at: opt_time(raw, &["completed_at"])?,
        runner_name: filled(raw, &["runner_name"]),
        labels,
        url: filled(raw, &["html_url"]),
        steps,
        raw: raw.clone(),
    })
}

pub(crate) fn commit(raw: &Value) -> Result<Commit, GitError> {
    let sha = opt_str(raw, &["sha"])
        .or_else(|| opt_str(raw, &["id"]))
        .ok_or_else(|| GitError::unexpected("[sha] is missing"))?;
    let date = opt_str(raw, &["commit", "author", "date"])
        .or_else(|| opt_str(raw, &["timestamp"]))
        .or_else(|| opt_str(raw, &["author", "date"]))
        .unwrap_or_else(|| "now".to_owned());
    Ok(Commit {
        provider: PROVIDER,
        sha,
        message: opt_str(raw, &["commit", "message"])
            .or_else(|| opt_str(raw, &["message"]))
            .unwrap_or_default(),
        author: commit_author(raw),
        url: opt_str(raw, &["html_url"]).or_else(|| opt_str(raw, &["url"])),
        commit_at: parse_time(&date).ok_or_else(|| GitError::unexpected(format!("[date] is not a date: {date}")))?,
        raw: raw.clone(),
    })
}

fn commit_author(raw: &Value) -> Author {
    if let Some(author) = at(raw, &["commit", "author"]) {
        return Author {
            name: opt_str(author, &["name"]).unwrap_or_default(),
            email: opt_str(author, &["email"]).unwrap_or_default(),
            avatar: opt_str(raw, &["author", "avatar_url"]),
            raw: author.clone(),
        };
    }
    let author = object(raw, &["author"]).map_or(Value::Null, |map| Value::Object(map.clone()));
    Author {
        name: opt_str(&author, &["name"]).unwrap_or_default(),
        email: opt_str(&author, &["email"]).unwrap_or_default(),
        avatar: opt_str(&author, &["avatar_url"]),
        raw: author,
    }
}

fn user_author(raw: &Value) -> Result<Option<Author>, GitError> {
    match at(raw, &["user"]) {
        None => Ok(None),
        Some(user) => Ok(Some(Author {
            name: req_str(user, &["login"])?,
            email: String::new(),
            avatar: opt_str(user, &["avatar_url"]),
            raw: user.clone(),
        })),
    }
}

pub(crate) fn pull_request(raw: &Value) -> Result<PullRequest, GitError> {
    let mut state = ResourceState::from_provider(PROVIDER, &opt_str(raw, &["state"]).unwrap_or_default());
    if at(raw, &["merged_at"]).is_some() {
        state = ResourceState::Merged;
    }
    Ok(PullRequest {
        provider: PROVIDER,
        id: id(raw, &["id"])?,
        number: int(raw, &["number"]),
        title: req_str(raw, &["title"])?,
        body: opt_str(raw, &["body"]),
        state,
        source_branch: opt_str(raw, &["head", "ref"]).unwrap_or_default(),
        target_branch: opt_str(raw, &["base", "ref"]).unwrap_or_default(),
        author: user_author(raw)?,
        url: opt_str(raw, &["html_url"]),
        created_at: time(raw, &["created_at"])?,
        draft: boolean(raw, &["draft"], false),
        raw: raw.clone(),
        head_sha: filled(raw, &["head", "sha"]),
        head_repository: object(raw, &["head", "repo"]).and_then(|_| filled(raw, &["head", "repo", "full_name"])),
    })
}

fn review_author(raw: &Value) -> Option<Author> {
    let user = at(raw, &["user"]).filter(|user| user.is_object())?;
    let login = opt_str(user, &["login"]).filter(|login| !login.is_empty())?;
    Some(Author {
        name: login,
        email: String::new(),
        avatar: opt_str(user, &["avatar_url"]),
        raw: user.clone(),
    })
}

pub(crate) fn pull_request_review(raw: &Value) -> Result<PullRequestReview, GitError> {
    Ok(PullRequestReview {
        provider: PROVIDER,
        id: id(raw, &["id"])?,
        state: opt_str(raw, &["state"]).unwrap_or_default(),
        body: opt_str(raw, &["body"]).filter(|body| !body.is_empty()),
        author: review_author(raw),
        url: opt_str(raw, &["html_url"]),
        submitted_at: opt_time(raw, &["submitted_at"])?,
        raw: raw.clone(),
    })
}

pub(crate) fn pull_request_review_comment(raw: &Value) -> Result<PullRequestReviewComment, GitError> {
    Ok(PullRequestReviewComment {
        provider: PROVIDER,
        id: id(raw, &["id"])?,
        body: opt_str(raw, &["body"]).unwrap_or_default(),
        path: opt_str(raw, &["path"]).unwrap_or_default(),
        line: numeric(raw, &["line"]),
        side: DiffSide::from_value(&opt_str(raw, &["side"]).unwrap_or_default().to_lowercase()),
        author: review_author(raw),
        url: opt_str(raw, &["html_url"]),
        created_at: opt_time(raw, &["created_at"])?,
        review_id: match at(raw, &["pull_request_review_id"]) {
            Some(Value::Number(number)) if number.is_i64() || number.is_u64() => Some(number.to_string()),
            Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
            _ => None,
        },
        raw: raw.clone(),
    })
}

pub(crate) fn issue(raw: &Value) -> Result<Issue, GitError> {
    Ok(Issue {
        provider: PROVIDER,
        id: id(raw, &["id"])?,
        number: int(raw, &["number"]),
        title: req_str(raw, &["title"])?,
        body: opt_str(raw, &["body"]),
        state: ResourceState::from_provider(PROVIDER, &opt_str(raw, &["state"]).unwrap_or_default()),
        author: user_author(raw)?,
        url: opt_str(raw, &["html_url"]),
        created_at: time(raw, &["created_at"])?,
        raw: raw.clone(),
    })
}

pub(crate) fn release(raw: &Value) -> Result<Release, GitError> {
    Ok(Release {
        provider: PROVIDER,
        id: id(raw, &["id"])?,
        tag_name: req_str(raw, &["tag_name"])?,
        name: opt_str(raw, &["name"]),
        body: opt_str(raw, &["body"]),
        draft: boolean(raw, &["draft"], false),
        prerelease: boolean(raw, &["prerelease"], false),
        url: opt_str(raw, &["html_url"]),
        created_at: match at(raw, &["created_at"]) {
            Some(_) => Some(time(raw, &["created_at"])?),
            None => None,
        },
        raw: raw.clone(),
    })
}

pub(crate) fn tag(raw: &Value) -> Result<Tag, GitError> {
    Ok(Tag {
        provider: PROVIDER,
        name: req_str(raw, &["name"])?,
        sha: opt_str(raw, &["commit", "sha"]),
        url: opt_str(raw, &["commit", "url"]),
        raw: raw.clone(),
    })
}
