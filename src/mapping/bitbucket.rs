//! Bitbucket payloads into the package's data (`Mapping\BitbucketMapper`).

use serde_json::Value;

use crate::data::{Author, Commit, Owner, PullRequest, Repository};
use crate::enums::{ProviderName, ResourceState};
use crate::error::GitError;
use crate::providers::json::{at, boolean, filled, id, int, object, opt_bool, opt_str, req_str, time};
use crate::support::parse_time;

const PROVIDER: ProviderName = ProviderName::Bitbucket;

/// Laravel's `Str::after`: the part after the first `search`, or the whole string.
fn after<'a>(subject: &'a str, search: &str) -> &'a str {
    subject.split_once(search).map_or(subject, |(_, rest)| rest)
}

/// Laravel's `Str::before`: the part before the first `search`, or the whole string.
fn before<'a>(subject: &'a str, search: &str) -> &'a str {
    subject.split_once(search).map_or(subject, |(head, _)| head)
}

/// Laravel's `Str::beforeLast`.
fn before_last<'a>(subject: &'a str, search: &str) -> &'a str {
    subject.rsplit_once(search).map_or(subject, |(head, _)| head)
}

pub(crate) fn repository(raw: &Value) -> Result<Repository, GitError> {
    let full_name = req_str(raw, &["full_name"])?;
    let created_at = time(raw, &["created_on"])?;
    let last_activity_at = match filled(raw, &["updated_on"]).filter(|at| at != "0") {
        Some(updated) => parse_time(&updated).ok_or_else(|| GitError::unexpected("[updated_on] is not a date"))?,
        None => created_at.clone(),
    };
    Ok(Repository {
        provider: PROVIDER,
        id: id(raw, &["uuid"])?,
        name: after(&full_name, "/").to_owned(),
        path: full_name.clone(),
        description: opt_str(raw, &["description"]),
        default_branch: opt_str(raw, &["mainbranch", "name"]).unwrap_or_default(),
        owner: Owner {
            id: opt_str(raw, &["owner", "uuid"]).unwrap_or_default(),
            name: opt_str(raw, &["owner", "username"])
                .or_else(|| opt_str(raw, &["owner", "display_name"]))
                .unwrap_or_default(),
            avatar: opt_str(raw, &["owner", "links", "avatar", "href"]),
            raw: object(raw, &["owner"]).map_or_else(|| Value::Array(Vec::new()), |owner| Value::Object(owner.clone())),
        },
        created_at,
        last_activity_at,
        raw: raw.clone(),
        private: opt_bool(raw, &["is_private"]),
        language: filled(raw, &["language"]),
        web_url: filled(raw, &["links", "html", "href"]),
    })
}

fn commit_author(raw: &Value) -> Author {
    let author = object(raw, &["author"]).map_or(Value::Null, |author| Value::Object(author.clone()));
    let mut name = at(&author, &["user", "display_name"])
        .and_then(Value::as_str)
        .map(str::to_owned);
    let raw_author = at(&author, &["raw"]).map(|value| crate::support::scalar_string(value).unwrap_or_default());
    if name.is_none()
        && let Some(raw_author) = &raw_author
    {
        name = Some(before(raw_author, "<").trim().to_owned());
    }
    let email = raw_author.map_or_else(String::new, |raw_author| {
        before_last(after(&raw_author, "<"), ">").to_owned()
    });
    Author {
        name: name.unwrap_or_default(),
        email,
        avatar: opt_str(&author, &["user", "links", "avatar", "href"]),
        raw: if author.is_null() {
            Value::Array(Vec::new())
        } else {
            author
        },
    }
}

pub(crate) fn commit(raw: &Value) -> Result<Commit, GitError> {
    Ok(Commit {
        provider: PROVIDER,
        sha: req_str(raw, &["hash"])?,
        message: req_str(raw, &["message"])?,
        author: commit_author(raw),
        url: opt_str(raw, &["links", "html", "href"]),
        commit_at: time(raw, &["date"])?,
        raw: raw.clone(),
    })
}

pub(crate) fn pull_request(raw: &Value) -> Result<PullRequest, GitError> {
    Ok(PullRequest {
        provider: PROVIDER,
        id: id(raw, &["id"])?,
        number: int(raw, &["id"]),
        title: req_str(raw, &["title"])?,
        body: opt_str(raw, &["description"]),
        state: ResourceState::from_provider(PROVIDER, &opt_str(raw, &["state"]).unwrap_or_default()),
        source_branch: opt_str(raw, &["source", "branch", "name"]).unwrap_or_default(),
        target_branch: opt_str(raw, &["destination", "branch", "name"]).unwrap_or_default(),
        author: at(raw, &["author"]).map(|author| Author {
            name: opt_str(author, &["display_name"]).unwrap_or_default(),
            email: String::new(),
            avatar: opt_str(author, &["links", "avatar", "href"]),
            raw: author.clone(),
        }),
        url: opt_str(raw, &["links", "html", "href"]),
        created_at: time(raw, &["created_on"])?,
        draft: boolean(raw, &["draft"], false),
        raw: raw.clone(),
        head_sha: filled(raw, &["source", "commit", "hash"]),
        head_repository: filled(raw, &["source", "repository", "full_name"]),
    })
}
