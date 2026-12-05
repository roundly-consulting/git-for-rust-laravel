//! GitLab and self-managed GitLab (`Providers\Gitlab`).

use std::sync::Arc;

use futures_util::FutureExt;
use http::Method;
use package_toolkit_for_rust_laravel::async_trait;
use serde_json::{Map, Value, json};

use super::github::normalize_languages;
use super::json::{at, int, opt_str, req_str};
use super::{PageStream, Provider, build_clone_url, clone_secret_for, guard_credentials_kind, lazy_pages, unique};
use crate::GitConfig;
use crate::batch::{resolve, split_reference};
use crate::data::{
    Author, BatchResult, Branch, Comment, Commit, Comparison, ComparisonFile, Contributor, Credentials, FileContent,
    Issue, Languages, NewBranch, NewComment, NewFile, NewPullRequest, NewRelease, NewRepository, NewTag, NewWebhook,
    Owner, Page, PullRequest, RateLimitStatus, Release, Repository, Tag, UpdatedFile, Webhook,
};
use crate::enums::{CommentTarget, Feature, ProviderName};
use crate::error::GitError;
use crate::http::{Answer, Core, MAX_PER_PAGE, MAX_WEBHOOK_PAGES, Query, page_size};
use crate::mapping::gitlab as mapper;
use crate::query::{CommitFilters, CommitQuery};
use crate::support::{base64_decode_strict, base64_encode, is_digits, path_guard, rawurlencode};

const FEATURES: [Feature; 29] = [
    Feature::ListRepositories,
    Feature::FindRepository,
    Feature::ListCommits,
    Feature::FindCommit,
    Feature::ListRepositoryBranches,
    Feature::FindBranch,
    Feature::ListPullRequests,
    Feature::FindPullRequest,
    Feature::ListIssues,
    Feature::FindIssue,
    Feature::ListTags,
    Feature::ListReleases,
    Feature::FindRelease,
    Feature::FileContents,
    Feature::Compare,
    Feature::ListContributors,
    Feature::Languages,
    Feature::SearchRepositories,
    Feature::CreateRepository,
    Feature::CreateBranch,
    Feature::CreateFile,
    Feature::UpdateFile,
    Feature::CreatePullRequest,
    Feature::CreateComment,
    Feature::CreateRelease,
    Feature::CreateTag,
    Feature::CreateWebhook,
    Feature::DeleteWebhook,
    Feature::ListWebhooks,
];

/// The package's webhook events and GitLab's flags for them.
const WEBHOOK_EVENTS: [(&str, &str); 3] = [
    ("push", "push_events"),
    ("pull_request", "merge_requests_events"),
    ("issues", "issues_events"),
];

/// The GitLab driver.
#[derive(Clone, Debug)]
pub struct Gitlab {
    core: Arc<Core>,
}

impl Gitlab {
    /// A GitLab driver on `config`.
    pub fn new(config: Arc<GitConfig>) -> Self {
        Self {
            core: Arc::new(Core::new(ProviderName::Gitlab, config)),
        }
    }

    fn guard_supported(&self, feature: Feature) -> Result<(), GitError> {
        if FEATURES.contains(&feature) {
            Ok(())
        } else {
            Err(GitError::feature_not_supported(feature.as_str(), self.core.label()))
        }
    }

    /// `/api/v4/projects/{group%2Fproject}`: the path encoded whole.
    fn project(path: &str) -> Result<String, GitError> {
        Ok(format!(
            "/api/v4/projects/{}",
            rawurlencode(path_guard::repository(path)?)
        ))
    }

    fn map_state(state: &str) -> &str {
        match state {
            "open" => "opened",
            other => other,
        }
    }

    fn contents_request(path: &str, file_path: &str, r#ref: Option<&str>) -> Result<(String, Query), GitError> {
        Ok((
            format!(
                "{}/repository/files/{}",
                Self::project(path)?,
                rawurlencode(path_guard::file(file_path)?)
            ),
            Query::new().with("ref", r#ref.unwrap_or("HEAD")),
        ))
    }

    async fn repository_page(&self, page: u32, per_page: i64) -> Result<Page<Repository>, GitError> {
        self.core
            .paginate(
                "/api/v4/projects",
                Query::new().with("membership", "true"),
                page,
                page_size(per_page)?,
                None,
                mapper::repository,
            )
            .await
    }

    async fn commit_file(
        &self,
        path: &str,
        action: &str,
        file_path: &str,
        content: &[u8],
        message: &str,
        branch: &str,
    ) -> Result<Commit, GitError> {
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/repository/commits", Self::project(path)?),
                Some(json!({
                    "branch": branch,
                    "commit_message": message,
                    "actions": [{
                        "action": action,
                        "file_path": path_guard::file(file_path)?,
                        "content": base64_encode(content),
                        "encoding": "base64",
                    }],
                })),
            )
            .await?;
        mapper::commit(&answer.json())
    }

    fn map_webhook(hook: &Value, fallback_url: &str) -> Result<Webhook, GitError> {
        let events = hook.as_object().map_or_default(|map| {
            map.iter()
                .filter(|(key, value)| key.ends_with("_events") && **value == Value::Bool(true))
                .map(|(key, _)| canonical_event(key))
                .collect()
        });
        Ok(Webhook {
            provider: ProviderName::Gitlab,
            id: req_str(hook, &["id"])?,
            url: at(hook, &["url"])
                .and_then(Value::as_str)
                .map_or_else(|| fallback_url.to_owned(), str::to_owned),
            events,
            active: at(hook, &["alert_status"])
                .and_then(Value::as_str)
                .unwrap_or("executable")
                == "executable",
            raw: hook.clone(),
        })
    }
}

fn canonical_event(flag: &str) -> String {
    WEBHOOK_EVENTS
        .iter()
        .find(|(_, native)| *native == flag)
        .map_or_else(|| flag.to_owned(), |(event, _)| (*event).to_owned())
}

/// GitLab's per-event flags for `events` (`webhookFlags`).
fn webhook_flags(events: &[String]) -> Result<Map<String, Value>, GitError> {
    let mut flags: Map<String, Value> = WEBHOOK_EVENTS
        .iter()
        .map(|(_, flag)| ((*flag).to_owned(), json!(false)))
        .collect();
    for event in events {
        let flag = WEBHOOK_EVENTS
            .iter()
            .find(|(name, _)| name == event)
            .map(|(_, flag)| (*flag).to_owned())
            .or_else(|| {
                (event.ends_with("_events") && event.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'_'))
                    .then(|| event.clone())
            });
        let Some(flag) = flag else {
            return Err(GitError::invalid_argument(format!(
                "GitLab has no webhook flag for the event [{event}]. Use push, pull_request, issues, or a native `*_events` flag."
            )));
        };
        flags.insert(flag, json!(true));
    }
    Ok(flags)
}

fn map_file_content(raw: &Value) -> Result<FileContent, GitError> {
    Ok(FileContent {
        path: req_str(raw, &["file_path"])?,
        content: base64_decode_strict(&opt_str(raw, &["content"]).unwrap_or_default()).unwrap_or_default(),
        sha: opt_str(raw, &["blob_id"]),
        size: int(raw, &["size"]),
        url: None,
        raw: raw.clone(),
    })
}

#[async_trait]
impl Provider for Gitlab {
    fn provider_name(&self) -> ProviderName {
        ProviderName::Gitlab
    }

    fn features(&self) -> Vec<Feature> {
        FEATURES.to_vec()
    }

    fn authentication_methods(&self) -> Vec<&'static str> {
        vec!["Token", "OauthToken"]
    }

    fn authenticate(&self, credentials: Credentials) -> Result<(), GitError> {
        guard_credentials_kind(self, &credentials)?;
        self.core.set_credentials(credentials);
        Ok(())
    }

    fn is_authenticated(&self) -> bool {
        self.core.is_authenticated()
    }

    fn detached(&self) -> Option<Arc<dyn Provider>> {
        Some(Arc::new(Self::new(Arc::clone(&self.core.config))))
    }

    fn settings(&self) -> Arc<GitConfig> {
        Arc::clone(&self.core.config)
    }

    fn rate_limit(&self) -> Option<RateLimitStatus> {
        self.core.rate_limit()
    }

    fn listed_webhook_events(&self, events: &[String]) -> Vec<String> {
        unique(events.iter().map(|event| canonical_event(event)))
    }

    fn validate_comment(&self, data: &NewComment) -> Result<(), GitError> {
        if data.target.is_none() {
            return Err(GitError::invalid_argument(
                "GitLab numbers issues and merge requests separately: pass target: CommentTarget::Issue or CommentTarget::PullRequest.",
            ));
        }
        Ok(())
    }

    fn validate_new_repository(&self, data: &NewRepository) -> Result<(), GitError> {
        if let Some(owner) = data.owner.as_deref().filter(|owner| !is_digits(owner)) {
            return Err(GitError::invalid_argument(format!(
                "GitLab needs a numeric namespace id for the owner, got [{owner}]."
            )));
        }
        Ok(())
    }

    fn validate_new_webhook(&self, data: &NewWebhook) -> Result<(), GitError> {
        if !data.active {
            return Err(GitError::feature_not_supported("inactive webhooks", self.name()));
        }
        webhook_flags(&data.events).map(|_| ())
    }

    fn clone_username(&self, _username: &str, _credentials: &Credentials) -> String {
        "oauth2".to_owned()
    }

    async fn user(&self) -> Result<Owner, GitError> {
        let user = self.core.get("/api/v4/user", &Query::new()).await?.json();
        Ok(Owner {
            id: req_str(&user, &["id"])?,
            name: req_str(&user, &["username"])?,
            avatar: opt_str(&user, &["avatar_url"]),
            raw: user,
        })
    }

    async fn repositories(&self, per_page: i64) -> Result<Page<Repository>, GitError> {
        self.repository_page(1, per_page).await
    }

    fn all_repositories(&self, per_page: i64) -> PageStream<Repository> {
        let driver = self.clone();
        lazy_pages(move |page| {
            let driver = driver.clone();
            async move { driver.repository_page(page, per_page).await }.boxed()
        })
    }

    async fn repository(&self, path: &str) -> Result<Repository, GitError> {
        mapper::repository(&self.core.get(&Self::project(path)?, &Query::new()).await?.json())
    }

    async fn branches(&self, path: &str, per_page: i64) -> Result<Page<String>, GitError> {
        self.core
            .paginate(
                &format!("{}/repository/branches", Self::project(path)?),
                Query::new(),
                1,
                page_size(per_page)?,
                None,
                |item| req_str(item, &["name"]),
            )
            .await
    }

    async fn branch(&self, path: &str, name: &str) -> Result<Branch, GitError> {
        self.guard_supported(Feature::FindBranch)?;
        let url = format!(
            "{}/repository/branches/{}",
            Self::project(path)?,
            rawurlencode(path_guard::r#ref("branch", name)?)
        );
        let branch = self.core.get(&url, &Query::new()).await?.json();
        let sha = at(&branch, &["commit", "id"])
            .and_then(Value::as_str)
            .filter(|sha| !sha.is_empty());
        let Some(sha) = sha.map(str::to_owned) else {
            return Err(GitError::UnexpectedValue(format!(
                "GitLab did not answer a head commit for branch [{name}]."
            )));
        };
        Ok(Branch {
            provider: ProviderName::Gitlab,
            name: name.to_owned(),
            sha,
            raw: branch,
        })
    }

    fn commits(&self, path: &str) -> Result<CommitQuery, GitError> {
        let url = format!("{}/repository/commits", Self::project(path)?);
        let core = Arc::clone(&self.core);
        Ok(CommitQuery::new(Arc::new(
            move |filters: CommitFilters, page, per_page| {
                let core = Arc::clone(&core);
                let url = url.clone();
                async move {
                    let query = Query::new()
                        .with_opt("ref_name", filters.branch)
                        .with_opt("author", filters.author)
                        .with_opt("path", filters.path)
                        .with_opt("since", filters.since)
                        .with_opt("until", filters.until);
                    core.paginate(&url, query, page, per_page, None, mapper::commit).await
                }
                .boxed()
            },
        )))
    }

    async fn commit(&self, path: &str, commit: &str) -> Result<Commit, GitError> {
        let url = format!(
            "{}/repository/commits/{}",
            Self::project(path)?,
            rawurlencode(path_guard::r#ref("commit ref", commit)?)
        );
        mapper::commit(&self.core.get(&url, &Query::new()).await?.json())
    }

    async fn pull_requests(&self, path: &str, state: &str, per_page: i64) -> Result<Page<PullRequest>, GitError> {
        self.guard_supported(Feature::ListPullRequests)?;
        self.core
            .paginate(
                &format!("{}/merge_requests", Self::project(path)?),
                Query::new().with("state", Self::map_state(state)),
                1,
                page_size(per_page)?,
                None,
                mapper::pull_request,
            )
            .await
    }

    async fn pull_request(&self, path: &str, number: i64) -> Result<PullRequest, GitError> {
        self.guard_supported(Feature::FindPullRequest)?;
        let url = format!("{}/merge_requests/{number}", Self::project(path)?);
        mapper::pull_request(&self.core.get(&url, &Query::new()).await?.json())
    }

    async fn issues(&self, path: &str, state: &str, per_page: i64) -> Result<Page<Issue>, GitError> {
        self.guard_supported(Feature::ListIssues)?;
        self.core
            .paginate(
                &format!("{}/issues", Self::project(path)?),
                Query::new().with("state", Self::map_state(state)),
                1,
                page_size(per_page)?,
                None,
                mapper::issue,
            )
            .await
    }

    async fn issue(&self, path: &str, number: i64) -> Result<Issue, GitError> {
        self.guard_supported(Feature::FindIssue)?;
        mapper::issue(
            &self
                .core
                .get(&format!("{}/issues/{number}", Self::project(path)?), &Query::new())
                .await?
                .json(),
        )
    }

    async fn tags(&self, path: &str, per_page: i64) -> Result<Page<Tag>, GitError> {
        self.guard_supported(Feature::ListTags)?;
        self.core
            .paginate(
                &format!("{}/repository/tags", Self::project(path)?),
                Query::new(),
                1,
                page_size(per_page)?,
                None,
                mapper::tag,
            )
            .await
    }

    async fn releases(&self, path: &str, per_page: i64) -> Result<Page<Release>, GitError> {
        self.guard_supported(Feature::ListReleases)?;
        self.core
            .paginate(
                &format!("{}/releases", Self::project(path)?),
                Query::new(),
                1,
                page_size(per_page)?,
                None,
                mapper::release,
            )
            .await
    }

    async fn release(&self, path: &str, tag_or_id: &str) -> Result<Release, GitError> {
        self.guard_supported(Feature::FindRelease)?;
        let url = format!(
            "{}/releases/{}",
            Self::project(path)?,
            rawurlencode(path_guard::r#ref("release tag", tag_or_id)?)
        );
        mapper::release(&self.core.get(&url, &Query::new()).await?.json())
    }

    async fn contents(&self, path: &str, file_path: &str, r#ref: Option<&str>) -> Result<FileContent, GitError> {
        self.guard_supported(Feature::FileContents)?;
        let (url, query) = Self::contents_request(path, file_path, r#ref)?;
        map_file_content(&self.core.get(&url, &query).await?.json())
    }

    async fn compare(&self, path: &str, base: &str, head: &str) -> Result<Comparison, GitError> {
        self.guard_supported(Feature::Compare)?;
        let data = self
            .core
            .get(
                &format!("{}/repository/compare", Self::project(path)?),
                &Query::new().with("from", base).with("to", head),
            )
            .await?
            .json();
        let commits = super::json::list(&data, &["commits"])
            .iter()
            .filter(|commit| commit.is_object())
            .map(mapper::commit)
            .collect::<Result<Vec<_>, _>>()?;
        let files = super::json::list(&data, &["diffs"])
            .iter()
            .map(|diff| {
                let status = if super::json::boolean(diff, &["new_file"], false) {
                    "added"
                } else if super::json::boolean(diff, &["deleted_file"], false) {
                    "removed"
                } else {
                    "modified"
                };
                Ok(ComparisonFile {
                    filename: req_str(diff, &["new_path"])?,
                    status: status.to_owned(),
                    additions: 0,
                    deletions: 0,
                    raw: diff.clone(),
                })
            })
            .collect::<Result<Vec<_>, GitError>>()?;
        let count = i64::try_from(commits.len()).unwrap_or(i64::MAX);
        Ok(Comparison {
            base: base.to_owned(),
            head: head.to_owned(),
            ahead_by: count,
            behind_by: 0,
            files,
            raw: data,
            status: None,
            total_commits: Some(count),
            commits,
        })
    }

    async fn contributors(&self, path: &str, per_page: i64) -> Result<Page<Contributor>, GitError> {
        self.guard_supported(Feature::ListContributors)?;
        self.core
            .paginate(
                &format!("{}/repository/contributors", Self::project(path)?),
                Query::new(),
                1,
                page_size(per_page)?,
                None,
                |contributor| {
                    let name = req_str(contributor, &["name"])?;
                    Ok(Contributor {
                        id: opt_str(contributor, &["email"]).unwrap_or_else(|| name.clone()),
                        name,
                        avatar: None,
                        contributions: int(contributor, &["commits"]),
                        raw: contributor.clone(),
                    })
                },
            )
            .await
    }

    async fn languages(&self, path: &str) -> Result<Languages, GitError> {
        self.guard_supported(Feature::Languages)?;
        let raw = self
            .core
            .get(&format!("{}/languages", Self::project(path)?), &Query::new())
            .await?
            .json();
        Ok(normalize_languages(&raw, true))
    }

    async fn search_repositories(&self, query: &str, per_page: i64) -> Result<Page<Repository>, GitError> {
        self.guard_supported(Feature::SearchRepositories)?;
        self.core
            .paginate(
                "/api/v4/projects",
                Query::new().with("search", query),
                1,
                page_size(per_page)?,
                None,
                mapper::repository,
            )
            .await
    }

    async fn create_repository(&self, data: NewRepository) -> Result<Repository, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreateRepository)?;
        if data.template.is_some() {
            self.guard_supported(Feature::GenerateFromTemplate)?;
        }
        self.validate_new_repository(&data)?;
        self.core.guard_authenticated()?;
        let mut body = Map::new();
        body.insert("name".into(), json!(data.name));
        body.insert(
            "visibility".into(),
            json!(if data.private { "private" } else { "public" }),
        );
        body.insert("description".into(), json!(data.description));
        if let Some(owner) = &data.owner {
            body.insert("namespace_id".into(), json!(owner.parse::<i64>().unwrap_or(0)));
        }
        body.insert("initialize_with_readme".into(), json!(data.auto_init));
        if let Some(branch) = &data.default_branch {
            body.insert("default_branch".into(), json!(branch));
        }
        let answer = self
            .core
            .send(Method::POST, "/api/v4/projects", Some(Value::Object(body)))
            .await?;
        mapper::repository(&answer.json())
    }

    async fn create_branch(&self, path: &str, data: NewBranch) -> Result<String, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreateBranch)?;
        self.core.guard_authenticated()?;
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/repository/branches", Self::project(path)?),
                Some(json!({"branch": data.name, "ref": data.from_ref})),
            )
            .await?;
        Ok(format!(
            "refs/heads/{}",
            opt_str(&answer.json(), &["name"]).unwrap_or_default()
        ))
    }

    async fn create_file(&self, path: &str, data: NewFile) -> Result<Commit, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreateFile)?;
        self.core.guard_authenticated()?;
        self.commit_file(path, "create", &data.path, &data.content, &data.message, &data.branch)
            .await
    }

    async fn update_file(&self, path: &str, data: UpdatedFile) -> Result<Commit, GitError> {
        data.validate()?;
        self.guard_supported(Feature::UpdateFile)?;
        self.core.guard_authenticated()?;
        self.commit_file(path, "update", &data.path, &data.content, &data.message, &data.branch)
            .await
    }

    async fn create_pull_request(&self, path: &str, data: NewPullRequest) -> Result<PullRequest, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreatePullRequest)?;
        self.core.guard_authenticated()?;
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/merge_requests", Self::project(path)?),
                Some(json!({
                    "title": data.title,
                    "source_branch": data.head,
                    "target_branch": data.base,
                    "description": data.body,
                })),
            )
            .await?;
        mapper::pull_request(&answer.json())
    }

    async fn comment(&self, path: &str, data: NewComment) -> Result<Comment, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreateComment)?;
        self.validate_comment(&data)?;
        self.core.guard_authenticated()?;
        let collection = if data.target == Some(CommentTarget::Issue) {
            "issues"
        } else {
            "merge_requests"
        };
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/{collection}/{}/notes", Self::project(path)?, data.number),
                Some(json!({"body": data.body})),
            )
            .await?;
        let note = answer.json();
        Ok(Comment {
            id: req_str(&note, &["id"])?,
            body: req_str(&note, &["body"])?,
            author: match at(&note, &["author"]) {
                Some(author) => Some(Author {
                    name: req_str(author, &["username"])?,
                    email: String::new(),
                    avatar: opt_str(author, &["avatar_url"]),
                    raw: Value::Null,
                }),
                None => None,
            },
            url: None,
            created_at: super::json::time(&note, &["created_at"])?,
        })
    }

    async fn create_release(&self, path: &str, data: NewRelease) -> Result<Release, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreateRelease)?;
        self.core.guard_authenticated()?;
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/releases", Self::project(path)?),
                Some(json!({"tag_name": data.tag_name, "name": data.name, "description": data.body})),
            )
            .await?;
        mapper::release(&answer.json())
    }

    async fn create_tag(&self, path: &str, data: NewTag) -> Result<Tag, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreateTag)?;
        self.core.guard_authenticated()?;
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/repository/tags", Self::project(path)?),
                Some(json!({"tag_name": data.name, "ref": data.r#ref})),
            )
            .await?;
        let tag = answer.json();
        Ok(Tag {
            provider: ProviderName::Gitlab,
            name: req_str(&tag, &["name"])?,
            sha: opt_str(&tag, &["commit", "id"]).or(Some(data.r#ref)),
            url: None,
            raw: tag,
        })
    }

    async fn create_webhook(&self, path: &str, data: NewWebhook) -> Result<Webhook, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreateWebhook)?;
        self.validate_new_webhook(&data)?;
        self.core.guard_authenticated()?;
        let mut body = Map::new();
        body.insert("url".into(), json!(data.url));
        body.extend(webhook_flags(&data.events)?);
        body.insert(
            "token".into(),
            json!(data.secret.as_ref().map(|secret| secret.expose().to_owned())),
        );
        body.insert("enable_ssl_verification".into(), json!(true));
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/hooks", Self::project(path)?),
                Some(Value::Object(body)),
            )
            .await?;
        Self::map_webhook(&answer.json(), &data.url)
    }

    async fn delete_webhook(&self, path: &str, id: &str) -> Result<(), GitError> {
        self.guard_supported(Feature::DeleteWebhook)?;
        self.core.guard_authenticated()?;
        let url = format!(
            "{}/hooks/{}",
            Self::project(path)?,
            rawurlencode(path_guard::webhook_id(ProviderName::Gitlab, id)?)
        );
        self.core.send(Method::DELETE, &url, None).await.map(|_| ())
    }

    async fn list_webhooks(&self, path: &str) -> Result<Vec<Webhook>, GitError> {
        self.guard_supported(Feature::ListWebhooks)?;
        self.core.guard_authenticated()?;
        self.core
            .collect_pages(
                &format!("{}/hooks", Self::project(path)?),
                &Query::new(),
                MAX_PER_PAGE,
                MAX_WEBHOOK_PAGES,
                None,
                |hook| Self::map_webhook(hook, ""),
            )
            .await
    }

    async fn clone_url_for_repository(
        &self,
        path: &str,
        username: &str,
        credentials: &Credentials,
    ) -> Result<String, GitError> {
        let user = self.clone_username(username, credentials);
        let secret = clone_secret_for(self, &self.core.config, credentials).await?;
        build_clone_url(&self.core.api_url(), &user, &secret, path)
    }

    async fn batch_repositories(&self, paths: Vec<String>) -> Result<BatchResult<Repository>, GitError> {
        let specs = paths
            .into_iter()
            .map(|path| Ok((path.clone(), Self::project(&path)?, Query::new())))
            .collect::<Result<Vec<_>, GitError>>()?;
        resolve(&self.core, specs, |answer: &Answer, _: &str| {
            mapper::repository(&answer.json())
        })
        .await
    }

    async fn batch_languages(&self, paths: Vec<String>) -> Result<BatchResult<Languages>, GitError> {
        let specs = paths
            .into_iter()
            .map(|path| {
                Ok((
                    path.clone(),
                    format!("{}/languages", Self::project(&path)?),
                    Query::new(),
                ))
            })
            .collect::<Result<Vec<_>, GitError>>()?;
        resolve(&self.core, specs, |answer: &Answer, _: &str| {
            Ok(normalize_languages(&answer.json(), true))
        })
        .await
    }

    async fn batch_contents(
        &self,
        path: &str,
        file_paths: Vec<String>,
        r#ref: Option<&str>,
    ) -> Result<BatchResult<FileContent>, GitError> {
        let specs = file_paths
            .into_iter()
            .map(|file_path| {
                let (url, query) = Self::contents_request(path, &file_path, r#ref)?;
                Ok((file_path, url, query))
            })
            .collect::<Result<Vec<_>, GitError>>()?;
        resolve(&self.core, specs, |answer: &Answer, _: &str| {
            map_file_content(&answer.json())
        })
        .await
    }

    async fn batch_pull_requests(
        &self,
        references: Vec<(String, String)>,
    ) -> Result<BatchResult<PullRequest>, GitError> {
        let specs = references
            .into_iter()
            .map(|(key, reference)| {
                let (path, number) = split_reference(&reference);
                Ok((
                    key,
                    format!("{}/merge_requests/{number}", Self::project(&path)?),
                    Query::new(),
                ))
            })
            .collect::<Result<Vec<_>, GitError>>()?;
        resolve(&self.core, specs, |answer: &Answer, _: &str| {
            mapper::pull_request(&answer.json())
        })
        .await
    }
}
