//! GitLab payloads into the package's data (`Mapping\GitlabMapper`).

use serde_json::Value;

use crate::data::{Author, Commit, Issue, Owner, PullRequest, Release, Repository, Tag};
use crate::enums::{ProviderName, ResourceState};
use crate::error::GitError;
use crate::providers::json::{at, boolean, filled, id, int, object, opt_str, req_str, time};
use crate::support::parse_time;

const PROVIDER: ProviderName = ProviderName::Gitlab;

pub(crate) fn repository(raw: &Value) -> Result<Repository, GitError> {
    let created_at = time(raw, &["created_at"])?;
    let last_activity_at = match filled(raw, &["last_activity_at"]).filter(|at| at != "0") {
        Some(last) => parse_time(&last).ok_or_else(|| GitError::unexpected("[last_activity_at] is not a date"))?,
        None => created_at.clone(),
    };
    Ok(Repository {
        provider: PROVIDER,
        id: id(raw, &["id"])?,
        path: req_str(raw, &["path_with_namespace"])?,
        name: req_str(raw, &["path"])?,
        description: opt_str(raw, &["description"]),
        default_branch: req_str(raw, &["default_branch"])?,
        owner: Owner {
            id: id(raw, &["namespace", "id"])?,
            name: req_str(raw, &["namespace", "path"])?,
            avatar: opt_str(raw, &["namespace", "avatar_url"]),
            raw: at(raw, &["namespace"]).cloned().unwrap_or(Value::Null),
        },
        created_at,
        last_activity_at,
        raw: raw.clone(),
        private: at(raw, &["visibility"])
            .and_then(Value::as_str)
            .map(|visibility| visibility != "public"),
        language: None,
        web_url: filled(raw, &["web_url"]),
    })
}

pub(crate) fn commit(raw: &Value) -> Result<Commit, GitError> {
    let date = opt_str(raw, &["authored_date"])
        .or_else(|| opt_str(raw, &["timestamp"]))
        .unwrap_or_else(|| "now".to_owned());
    Ok(Commit {
        provider: PROVIDER,
        sha: req_str(raw, &["id"])?,
        message: req_str(raw, &["message"])?,
        author: Author {
            name: req_str(raw, &["author_name"])?,
            email: req_str(raw, &["author_email"])?,
            avatar: None,
            raw: Value::Null,
        },
        url: opt_str(raw, &["web_url"]).or_else(|| opt_str(raw, &["url"])),
        commit_at: parse_time(&date)
            .ok_or_else(|| GitError::unexpected(format!("[authored_date] is not a date: {date}")))?,
        raw: raw.clone(),
    })
}

fn author(raw: &Value) -> Result<Option<Author>, GitError> {
    match at(raw, &["author"]) {
        None => Ok(None),
        Some(user) => Ok(Some(Author {
            name: req_str(user, &["username"])?,
            email: String::new(),
            avatar: opt_str(user, &["avatar_url"]),
            raw: user.clone(),
        })),
    }
}

pub(crate) fn pull_request(raw: &Value) -> Result<PullRequest, GitError> {
    let head_sha = opt_str(raw, &["sha"])
        .or_else(|| object(raw, &["last_commit"]).and_then(|_| opt_str(raw, &["last_commit", "id"])))
        .filter(|sha| !sha.is_empty());
    Ok(PullRequest {
        provider: PROVIDER,
        id: id(raw, &["id"])?,
        number: int(raw, &["iid"]),
        title: req_str(raw, &["title"])?,
        body: opt_str(raw, &["description"]),
        state: ResourceState::from_provider(PROVIDER, &opt_str(raw, &["state"]).unwrap_or_default()),
        source_branch: opt_str(raw, &["source_branch"]).unwrap_or_default(),
        target_branch: opt_str(raw, &["target_branch"]).unwrap_or_default(),
        author: author(raw)?,
        url: opt_str(raw, &["web_url"]),
        created_at: time(raw, &["created_at"])?,
        draft: boolean(raw, &["draft"], false),
        raw: raw.clone(),
        head_sha,
        head_repository: None,
    })
}

pub(crate) fn issue(raw: &Value) -> Result<Issue, GitError> {
    Ok(Issue {
        provider: PROVIDER,
        id: id(raw, &["id"])?,
        number: int(raw, &["iid"]),
        title: req_str(raw, &["title"])?,
        body: opt_str(raw, &["description"]),
        state: ResourceState::from_provider(PROVIDER, &opt_str(raw, &["state"]).unwrap_or_default()),
        author: author(raw)?,
        url: opt_str(raw, &["web_url"]),
        created_at: time(raw, &["created_at"])?,
        raw: raw.clone(),
    })
}

pub(crate) fn release(raw: &Value) -> Result<Release, GitError> {
    Ok(Release {
        provider: PROVIDER,
        id: opt_str(raw, &["tag_name"]).unwrap_or_default(),
        tag_name: req_str(raw, &["tag_name"])?,
        name: opt_str(raw, &["name"]),
        body: opt_str(raw, &["description"]),
        draft: boolean(raw, &["upcoming_release"], false),
        prerelease: false,
        url: at(raw, &["_links", "self"]).and_then(Value::as_str).map(str::to_owned),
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
        sha: opt_str(raw, &["commit", "id"]),
        url: None,
        raw: raw.clone(),
    })
}
