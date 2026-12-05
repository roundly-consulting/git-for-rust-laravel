//! GitHub and GitHub Enterprise Server (`Providers\Github`).

use std::sync::{Arc, LazyLock};

use futures_util::FutureExt;
use http::Method;
use package_toolkit_for_rust_laravel::async_trait;
use regex::Regex;
use serde_json::{Map, Value, json};

use super::json::{at, int, opt_str, req_str};
use super::{PageStream, Provider, build_clone_url, clone_secret_for, guard_credentials_kind, lazy_pages, unique};
use crate::GitConfig;
use crate::batch::{record, resolve, split_reference};
use crate::data::{
    Activity, Author, BatchResult, Branch, Comment, Commit, Comparison, ComparisonFile, Contributor, Credentials,
    DispatchedWorkflow, FileContent, Installation, Issue, Languages, NewBranch, NewComment, NewFile, NewPullRequest,
    NewRelease, NewRepository, NewReview, NewReviewComment, NewTag, NewWebhook, NewWorkflowDispatch, Owner, Page,
    PullRequest, PullRequestReview, PullRequestReviews, RateLimitStatus, Release, Repository, Tag, UpdatedFile,
    Webhook, WorkflowRun,
};
use crate::enums::{ComparisonStatus, Feature, MergeMethod, ProviderName};
use crate::error::{CredentialsError, GitError, ScopeError};
use crate::http::{Answer, Core, MAX_PER_PAGE, MAX_WEBHOOK_PAGES, Query, list, next_link_query, page_size};
use crate::mapping::github as mapper;
use crate::query::{
    CommitFilters, CommitQuery, WorkflowJobFilters, WorkflowJobQuery, WorkflowRunFilters, WorkflowRunQuery,
};
use crate::support::{
    base64_decode_strict, base64_encode, is_digits, now, parse_time, path_guard, rawurlencode, urlencode,
};

const FEATURES: [Feature; 44] = [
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
    Feature::GenerateFromTemplate,
    Feature::CreateBranch,
    Feature::CreateFile,
    Feature::UpdateFile,
    Feature::CreatePullRequest,
    Feature::ClosePullRequest,
    Feature::ApprovePullRequest,
    Feature::ReviewPullRequest,
    Feature::ListPullRequestReviews,
    Feature::MergePullRequest,
    Feature::CreateComment,
    Feature::CreateRelease,
    Feature::CreateTag,
    Feature::CreateWebhook,
    Feature::DeleteWebhook,
    Feature::ListWebhooks,
    Feature::FindInstallation,
    Feature::ListInstallations,
    Feature::ListInstallationRepositories,
    Feature::RepositoryActivity,
    Feature::DispatchWorkflow,
    Feature::ListWorkflowRuns,
    Feature::FindWorkflowRun,
    Feature::ListWorkflowJobs,
    Feature::CancelWorkflowRun,
];

static COMMIT_SHA: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)^(?:[0-9a-f]{40}|[0-9a-f]{64})$").ok());
static HEAD_SHA: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^[0-9a-f]{40}$").ok());

/// The GitHub driver.
#[derive(Clone, Debug)]
pub struct Github {
    core: Arc<Core>,
}

impl Github {
    /// A GitHub driver on `config`.
    pub fn new(config: Arc<GitConfig>) -> Self {
        Self {
            core: Arc::new(Core::new(ProviderName::Github, config)),
        }
    }

    fn guard_supported(&self, feature: Feature) -> Result<(), GitError> {
        if FEATURES.contains(&feature) {
            Ok(())
        } else {
            Err(GitError::feature_not_supported(feature.as_str(), self.core.label()))
        }
    }

    fn repos(path: &str) -> Result<String, GitError> {
        Ok(format!("/repos/{}", path_guard::encode(path_guard::repository(path)?)))
    }

    fn ref_segments(label: &str, value: &str) -> Result<String, GitError> {
        Ok(path_guard::encode(path_guard::r#ref(label, value)?))
    }

    fn file_segments(path: &str) -> Result<String, GitError> {
        Ok(path_guard::encode(path_guard::file(path)?))
    }

    fn account_segment(label: &str, value: &str) -> Result<String, GitError> {
        Ok(rawurlencode(path_guard::segment(label, value)?))
    }

    async fn repository_page(
        &self,
        url: &str,
        page: u32,
        per_page: i64,
        key: Option<&str>,
    ) -> Result<Page<Repository>, GitError> {
        self.core
            .paginate(url, Query::new(), page, clamp(per_page)?, key, mapper::repository)
            .await
    }

    fn content_request(path: &str, file_path: &str, r#ref: Option<&str>) -> Result<(String, Query), GitError> {
        Ok((
            format!("{}/contents/{}", Self::repos(path)?, Self::file_segments(file_path)?),
            Query::new().with_opt("ref", r#ref),
        ))
    }

    async fn file_content(&self, path: &str, file_path: &str, raw: &Value) -> Result<FileContent, GitError> {
        if raw.is_array() {
            return Err(ScopeError::NotAFile(file_path.to_owned()).into());
        }
        let file = map_file_content(raw)?;
        let Some(sha) = file
            .sha
            .clone()
            .filter(|_| at(raw, &["encoding"]).and_then(Value::as_str) == Some("none"))
        else {
            return Ok(file);
        };
        let blob = self
            .core
            .get(
                &format!(
                    "{}/git/blobs/{}",
                    Self::repos(path)?,
                    Self::ref_segments("blob sha", &sha)?
                ),
                &Query::new(),
            )
            .await?
            .json();
        // A missing or unreadable body is an error, never `""`: a caller writing that back with
        // the real sha would empty the file.
        let unreadable =
            || GitError::UnexpectedValue(format!("GitHub did not answer readable content for blob [{sha}]."));
        let content = blob
            .get("content")
            .and_then(Value::as_str)
            .ok_or_else(unreadable)?
            .to_owned();
        let content = if opt_str(&blob, &["encoding"]).unwrap_or_else(|| "base64".to_owned()) == "base64" {
            base64_decode_strict(&content).ok_or_else(unreadable)?
        } else {
            content.into_bytes()
        };
        Ok(FileContent {
            content,
            raw: raw.clone(),
            ..file
        })
    }

    async fn commit_sha(&self, path: &str, r#ref: &str, label: &str) -> Result<String, GitError> {
        if COMMIT_SHA.as_ref().is_some_and(|pattern| pattern.is_match(r#ref)) {
            return Ok(r#ref.to_owned());
        }
        let answer = self
            .core
            .get(
                &format!("{}/commits/{}", Self::repos(path)?, Self::ref_segments(label, r#ref)?),
                &Query::new(),
            )
            .await?;
        Ok(opt_str(&answer.json(), &["sha"]).unwrap_or_default())
    }

    async fn send_repository_creation(&self, data: &NewRepository) -> Result<Repository, GitError> {
        let answer = if let Some(template) = &data.template {
            let mut body = Map::new();
            if let Some(owner) = &data.owner {
                body.insert("owner".into(), json!(owner));
            }
            body.insert("name".into(), json!(data.name));
            body.insert("private".into(), json!(data.private));
            body.insert("description".into(), json!(data.description));
            body.insert("include_all_branches".into(), json!(false));
            self.core
                .send(
                    Method::POST,
                    &format!("{}/generate", Self::repos(template)?),
                    Some(Value::Object(body)),
                )
                .await?
        } else {
            let url = match &data.owner {
                Some(owner) => format!("/orgs/{}/repos", Self::account_segment("owner", owner)?),
                None => "/user/repos".to_owned(),
            };
            self.core
                .send(
                    Method::POST,
                    &url,
                    Some(json!({
                        "name": data.name,
                        "private": data.private,
                        "description": data.description,
                        "auto_init": data.auto_init,
                    })),
                )
                .await?
        };
        let mut created = answer.json();
        let repository = mapper::repository(&created)?;
        let Some(default_branch) = data.default_branch.as_ref() else {
            return Ok(repository);
        };
        if repository.default_branch.is_empty() || &repository.default_branch == default_branch {
            return Ok(repository);
        }
        self.core
            .send(
                Method::POST,
                &format!(
                    "{}/branches/{}/rename",
                    Self::repos(&repository.path)?,
                    Self::ref_segments("branch", &repository.default_branch)?
                ),
                Some(json!({"new_name": default_branch})),
            )
            .await?;
        if let Some(object) = created.as_object_mut() {
            object.insert("default_branch".into(), json!(default_branch));
        }
        mapper::repository(&created)
    }

    fn workflow_run_query(&self, url: String) -> WorkflowRunQuery {
        let core = Arc::clone(&self.core);
        WorkflowRunQuery::new(Arc::new(move |filters: WorkflowRunFilters, page, per_page| {
            let core = Arc::clone(&core);
            let url = url.clone();
            async move {
                envelope_page(
                    &core,
                    &url,
                    workflow_run_filters(&filters),
                    page,
                    per_page,
                    "workflow_runs",
                    mapper::workflow_run,
                )
                .await
            }
            .boxed()
        }))
    }
}

/// `Page` size from a public `i64`.
fn clamp(per_page: i64) -> Result<u32, GitError> {
    page_size(per_page)
}

fn map_file_content(raw: &Value) -> Result<FileContent, GitError> {
    Ok(FileContent {
        path: req_str(raw, &["path"])?,
        content: base64_decode_strict(&opt_str(raw, &["content"]).unwrap_or_default()).unwrap_or_default(),
        sha: opt_str(raw, &["sha"]),
        size: int(raw, &["size"]),
        url: opt_str(raw, &["html_url"]),
        raw: raw.clone(),
    })
}

fn workflow_run_filters(filters: &WorkflowRunFilters) -> Query {
    let created = match (&filters.created_after, &filters.created_before) {
        (Some(after), Some(before)) => Some(format!("{after}..{before}")),
        (Some(after), None) => Some(format!(">={after}")),
        (None, Some(before)) => Some(format!("<={before}")),
        (None, None) => None,
    };
    Query::new()
        .with_opt("branch", filters.branch.as_deref())
        .with_opt("event", filters.event.as_deref())
        .with_opt("status", filters.status.as_deref())
        .with_opt("actor", filters.actor.as_deref())
        .with_opt("head_sha", filters.head_sha.as_deref())
        .with_opt("created", created)
        .with_opt("exclude_pull_requests", filters.exclude_pull_requests.then_some("true"))
}

async fn envelope_page<T>(
    core: &Core,
    url: &str,
    query: Query,
    page: u32,
    per_page: u32,
    key: &str,
    map: impl Fn(&Value) -> Result<T, GitError>,
) -> Result<Page<T>, GitError> {
    let per_page = page_size(i64::from(per_page))?;
    let answer = core.get(url, &core.page_parameters(query, page, per_page)).await?;
    let body = answer.json();
    let items = super::json::list(&body, &[key])
        .iter()
        .map(&map)
        .collect::<Result<Vec<_>, _>>()?;
    let total = super::json::numeric(&body, &["total_count"]);
    Ok(Page {
        has_more: core.has_more_pages(&answer, items.len(), per_page),
        items,
        per_page,
        page,
        next_cursor: None,
        total,
    })
}

fn review_comment(comment: &NewReviewComment) -> Value {
    let mut body = Map::new();
    body.insert("path".into(), json!(comment.path));
    body.insert("line".into(), json!(comment.line));
    body.insert("side".into(), json!(comment.side.wire()));
    body.insert("body".into(), json!(comment.body));
    if let Some(start) = comment.start_line {
        body.insert("start_line".into(), json!(start));
        // GitHub defaults `start_side` only when it is absent, never when it is null.
        body.insert("start_side".into(), json!(comment.side.wire()));
    }
    Value::Object(body)
}

fn webhook(
    provider: ProviderName,
    hook: &Value,
    url: &str,
    events: &[String],
    active: bool,
) -> Result<Webhook, GitError> {
    Ok(Webhook {
        provider,
        id: req_str(hook, &["id"])?,
        url: opt_str(hook, &["config", "url"]).unwrap_or_else(|| url.to_owned()),
        events: match at(hook, &["events"]).and_then(Value::as_array) {
            Some(listed) => listed
                .iter()
                .filter_map(|event| event.as_str().map(str::to_owned))
                .collect(),
            None => events.to_vec(),
        },
        active: super::json::boolean(hook, &["active"], active),
        raw: hook.clone(),
    })
}

fn commit_from_content_response(commit: &Value) -> Result<Commit, GitError> {
    let date = opt_str(commit, &["author", "date"]).unwrap_or_else(|| "now".to_owned());
    Ok(Commit {
        provider: ProviderName::Github,
        sha: req_str(commit, &["sha"])?,
        message: req_str(commit, &["message"])?,
        author: Author {
            name: opt_str(commit, &["author", "name"]).unwrap_or_default(),
            email: opt_str(commit, &["author", "email"]).unwrap_or_default(),
            avatar: None,
            raw: Value::Null,
        },
        url: opt_str(commit, &["html_url"]),
        commit_at: parse_time(&date).ok_or_else(|| GitError::unexpected("[commit.author.date] is not a date"))?,
        raw: commit.clone(),
    })
}

#[async_trait]
impl Provider for Github {
    fn provider_name(&self) -> ProviderName {
        ProviderName::Github
    }

    fn features(&self) -> Vec<Feature> {
        FEATURES.to_vec()
    }

    fn authentication_methods(&self) -> Vec<&'static str> {
        vec!["Token", "GithubAppToken", "GithubApp", "OauthToken"]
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

    fn clone_username(&self, _username: &str, credentials: &Credentials) -> String {
        if matches!(credentials, Credentials::GithubAppToken(_)) {
            "x-access-token"
        } else {
            "token"
        }
        .to_owned()
    }

    async fn user(&self) -> Result<Owner, GitError> {
        let user = self.core.get("/user", &Query::new()).await?.json();
        Ok(Owner {
            id: req_str(&user, &["id"])?,
            name: req_str(&user, &["login"])?,
            avatar: opt_str(&user, &["avatar_url"]),
            raw: user,
        })
    }

    async fn repositories(&self, per_page: i64) -> Result<Page<Repository>, GitError> {
        self.repository_page("/user/repos", 1, per_page, None).await
    }

    fn all_repositories(&self, per_page: i64) -> PageStream<Repository> {
        let driver = self.clone();
        lazy_pages(move |page| {
            let driver = driver.clone();
            async move { driver.repository_page("/user/repos", page, per_page, None).await }.boxed()
        })
    }

    async fn repository(&self, path: &str) -> Result<Repository, GitError> {
        mapper::repository(&self.core.get(&Self::repos(path)?, &Query::new()).await?.json())
    }

    async fn installation_repositories(&self, per_page: i64) -> Result<Page<Repository>, GitError> {
        self.guard_supported(Feature::ListInstallationRepositories)?;
        self.core.guard_credential("GithubAppToken")?;
        self.repository_page("/installation/repositories", 1, per_page, Some("repositories"))
            .await
    }

    fn all_installation_repositories(&self, per_page: i64) -> PageStream<Repository> {
        if let Err(error) = self
            .guard_supported(Feature::ListInstallationRepositories)
            .and_then(|()| self.core.guard_credential("GithubAppToken").map(|_| ()))
        {
            return super::error_stream(error);
        }
        let driver = self.clone();
        lazy_pages(move |page| {
            let driver = driver.clone();
            async move {
                driver
                    .repository_page("/installation/repositories", page, per_page, Some("repositories"))
                    .await
            }
            .boxed()
        })
    }

    async fn installation(&self, id: &str) -> Result<Installation, GitError> {
        self.guard_supported(Feature::FindInstallation)?;
        self.core.guard_credential("GithubApp")?;
        let url = format!("/app/installations/{}", path_guard::numeric("installation id", id)?);
        mapper::installation(&self.core.get(&url, &Query::new()).await?.json())
    }

    async fn list_installations(&self, per_page: i64) -> Result<Page<Installation>, GitError> {
        self.guard_supported(Feature::ListInstallations)?;
        self.core.guard_credential("GithubApp")?;
        self.core
            .paginate(
                "/app/installations",
                Query::new(),
                1,
                clamp(per_page)?,
                None,
                mapper::installation,
            )
            .await
    }

    async fn organization_installation(&self, organization: &str) -> Result<Installation, GitError> {
        self.guard_supported(Feature::FindInstallation)?;
        self.core.guard_credential("GithubApp")?;
        let url = format!(
            "/orgs/{}/installation",
            Self::account_segment("organization", organization)?
        );
        mapper::installation(&self.core.get(&url, &Query::new()).await?.json())
    }

    async fn user_installation(&self, login: &str) -> Result<Installation, GitError> {
        self.guard_supported(Feature::FindInstallation)?;
        self.core.guard_credential("GithubApp")?;
        let url = format!("/users/{}/installation", Self::account_segment("login", login)?);
        mapper::installation(&self.core.get(&url, &Query::new()).await?.json())
    }

    fn install_url(&self, state: Option<&str>) -> Result<String, GitError> {
        let slug = self
            .core
            .settings()
            .app_slug
            .clone()
            .filter(|slug| !slug.trim().is_empty())
            .ok_or_else(|| CredentialsError::MissingAppConfig {
                provider: "github".to_owned(),
                key: "slug".to_owned(),
            })?;
        // GitHub Enterprise Server serves app pages under `/github-apps/`, github.com under `/apps/`.
        let apps = if self.core.is_enterprise_server() {
            "github-apps"
        } else {
            "apps"
        };
        let url = format!(
            "{}/{apps}/{}/installations/new",
            self.core.web_url(),
            rawurlencode(&slug)
        );
        Ok(match state.filter(|state| !state.is_empty()) {
            Some(state) => format!("{url}?state={}", urlencode(state)),
            None => url,
        })
    }

    async fn branches(&self, path: &str, per_page: i64) -> Result<Page<String>, GitError> {
        self.core
            .paginate(
                &format!("{}/branches", Self::repos(path)?),
                Query::new(),
                1,
                clamp(per_page)?,
                None,
                |item| req_str(item, &["name"]),
            )
            .await
    }

    async fn branch(&self, path: &str, name: &str) -> Result<Branch, GitError> {
        self.guard_supported(Feature::FindBranch)?;
        let url = format!(
            "{}/git/ref/heads/{}",
            Self::repos(path)?,
            Self::ref_segments("branch", name)?
        );
        let reference = self.core.get(&url, &Query::new()).await?.json();
        let sha = at(&reference, &["object", "sha"])
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let valid = reference.is_object()
            && at(&reference, &["ref"]).and_then(Value::as_str) == Some(format!("refs/heads/{name}").as_str())
            && at(&reference, &["object", "type"]).and_then(Value::as_str) == Some("commit")
            && HEAD_SHA.as_ref().is_some_and(|pattern| pattern.is_match(&sha));
        if !valid {
            return Err(GitError::UnexpectedValue(format!(
                "GitHub did not answer the head of branch [{name}] (expected refs/heads/{name} pointing at a commit)."
            )));
        }
        Ok(Branch {
            provider: ProviderName::Github,
            name: name.to_owned(),
            sha,
            raw: reference,
        })
    }

    fn commits(&self, path: &str) -> Result<CommitQuery, GitError> {
        let url = format!("{}/commits", Self::repos(path)?);
        let core = Arc::clone(&self.core);
        Ok(CommitQuery::new(Arc::new(
            move |filters: CommitFilters, page, per_page| {
                let core = Arc::clone(&core);
                let url = url.clone();
                async move {
                    let query = Query::new()
                        .with_opt("sha", filters.branch)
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
            "{}/commits/{}",
            Self::repos(path)?,
            Self::ref_segments("commit ref", commit)?
        );
        mapper::commit(&self.core.get(&url, &Query::new()).await?.json())
    }

    async fn pull_requests(&self, path: &str, state: &str, per_page: i64) -> Result<Page<PullRequest>, GitError> {
        self.guard_supported(Feature::ListPullRequests)?;
        self.core
            .paginate(
                &format!("{}/pulls", Self::repos(path)?),
                Query::new().with("state", state),
                1,
                clamp(per_page)?,
                None,
                mapper::pull_request,
            )
            .await
    }

    async fn pull_request(&self, path: &str, number: i64) -> Result<PullRequest, GitError> {
        self.guard_supported(Feature::FindPullRequest)?;
        mapper::pull_request(
            &self
                .core
                .get(&format!("{}/pulls/{number}", Self::repos(path)?), &Query::new())
                .await?
                .json(),
        )
    }

    async fn issues(&self, path: &str, state: &str, per_page: i64) -> Result<Page<Issue>, GitError> {
        self.guard_supported(Feature::ListIssues)?;
        let page = self
            .core
            .paginate(
                &format!("{}/issues", Self::repos(path)?),
                Query::new().with("state", state),
                1,
                clamp(per_page)?,
                None,
                |issue| {
                    if at(issue, &["pull_request"]).is_some() {
                        Ok(None)
                    } else {
                        mapper::issue(issue).map(Some)
                    }
                },
            )
            .await?;
        Ok(Page {
            items: page.items.into_iter().flatten().collect(),
            per_page: page.per_page,
            page: page.page,
            has_more: page.has_more,
            next_cursor: None,
            total: None,
        })
    }

    async fn issue(&self, path: &str, number: i64) -> Result<Issue, GitError> {
        self.guard_supported(Feature::FindIssue)?;
        let issue = self
            .core
            .get(&format!("{}/issues/{number}", Self::repos(path)?), &Query::new())
            .await?
            .json();
        if issue.is_object() && issue.get("pull_request").is_some() {
            return Err(GitError::Request {
                status: 404,
                body: r#"{"message":"Not Found","documentation_url":"https:\/\/docs.github.com\/rest\/issues\/issues#get-an-issue","status":"404"}"#.to_owned(),
                rate_limited: false,
            });
        }
        mapper::issue(&issue)
    }

    async fn tags(&self, path: &str, per_page: i64) -> Result<Page<Tag>, GitError> {
        self.guard_supported(Feature::ListTags)?;
        self.core
            .paginate(
                &format!("{}/tags", Self::repos(path)?),
                Query::new(),
                1,
                clamp(per_page)?,
                None,
                mapper::tag,
            )
            .await
    }

    async fn releases(&self, path: &str, per_page: i64) -> Result<Page<Release>, GitError> {
        self.guard_supported(Feature::ListReleases)?;
        self.core
            .paginate(
                &format!("{}/releases", Self::repos(path)?),
                Query::new(),
                1,
                clamp(per_page)?,
                None,
                mapper::release,
            )
            .await
    }

    async fn release(&self, path: &str, tag_or_id: &str) -> Result<Release, GitError> {
        self.guard_supported(Feature::FindRelease)?;
        let by_tag = format!(
            "{}/releases/tags/{}",
            Self::repos(path)?,
            Self::ref_segments("release tag", tag_or_id)?
        );
        match self.core.get(&by_tag, &Query::new()).await {
            Ok(answer) => return mapper::release(&answer.json()),
            Err(GitError::Request { status: 404, .. }) if is_digits(tag_or_id) => {}
            Err(error) => return Err(error),
        }
        let by_id = format!(
            "{}/releases/{}",
            Self::repos(path)?,
            path_guard::numeric("release id", tag_or_id)?
        );
        mapper::release(&self.core.get(&by_id, &Query::new()).await?.json())
    }

    async fn contents(&self, path: &str, file_path: &str, r#ref: Option<&str>) -> Result<FileContent, GitError> {
        self.guard_supported(Feature::FileContents)?;
        let (url, query) = Self::content_request(path, file_path, r#ref)?;
        let raw = self.core.get(&url, &query).await?.json();
        self.file_content(path, file_path, &raw).await
    }

    async fn compare(&self, path: &str, base: &str, head: &str) -> Result<Comparison, GitError> {
        self.guard_supported(Feature::Compare)?;
        let url = format!(
            "{}/compare/{}...{}",
            Self::repos(path)?,
            Self::ref_segments("base ref", base)?,
            Self::ref_segments("head ref", head)?
        );
        let data = self.core.get(&url, &Query::new()).await?.json();
        let files = super::json::list(&data, &["files"])
            .iter()
            .map(|file| {
                Ok(ComparisonFile {
                    filename: req_str(file, &["filename"])?,
                    status: req_str(file, &["status"])?,
                    additions: int(file, &["additions"]),
                    deletions: int(file, &["deletions"]),
                    raw: file.clone(),
                })
            })
            .collect::<Result<Vec<_>, GitError>>()?;
        let commits = super::json::list(&data, &["commits"])
            .iter()
            .filter(|commit| commit.is_object())
            .map(mapper::commit)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Comparison {
            base: base.to_owned(),
            head: head.to_owned(),
            ahead_by: int(&data, &["ahead_by"]),
            behind_by: int(&data, &["behind_by"]),
            files,
            status: at(&data, &["status"])
                .and_then(Value::as_str)
                .and_then(ComparisonStatus::from_value),
            total_commits: super::json::numeric(&data, &["total_commits"]),
            commits,
            raw: data,
        })
    }

    async fn contributors(&self, path: &str, per_page: i64) -> Result<Page<Contributor>, GitError> {
        self.guard_supported(Feature::ListContributors)?;
        self.core
            .paginate(
                &format!("{}/contributors", Self::repos(path)?),
                Query::new(),
                1,
                clamp(per_page)?,
                None,
                |contributor| {
                    Ok(Contributor {
                        id: req_str(contributor, &["id"])?,
                        name: req_str(contributor, &["login"])?,
                        avatar: opt_str(contributor, &["avatar_url"]),
                        contributions: int(contributor, &["contributions"]),
                        raw: contributor.clone(),
                    })
                },
            )
            .await
    }

    async fn activity(
        &self,
        path: &str,
        r#ref: Option<&str>,
        per_page: i64,
        cursor: Option<&str>,
    ) -> Result<Page<Activity>, GitError> {
        self.guard_supported(Feature::RepositoryActivity)?;
        let per_page = clamp(per_page)?;
        let query = Query::new()
            .with_opt("ref", r#ref.filter(|value| !value.is_empty()))
            .with("per_page", per_page)
            .with_opt("after", cursor.filter(|value| !value.is_empty()));
        let answer = self
            .core
            .get(&format!("{}/activity", Self::repos(path)?), &query)
            .await?;
        let items = list(&answer.json())
            .iter()
            .map(mapper::activity)
            .collect::<Result<Vec<_>, _>>()?;
        let next = next_link_query(&answer)
            .into_iter()
            .find(|(key, _)| key == "after")
            .map(|(_, value)| value);
        Ok(Page {
            items,
            per_page,
            page: 1,
            has_more: next.is_some(),
            next_cursor: next.filter(|next| !next.is_empty()),
            total: None,
        })
    }

    async fn languages(&self, path: &str) -> Result<Languages, GitError> {
        self.guard_supported(Feature::Languages)?;
        Ok(normalize_languages(
            &self
                .core
                .get(&format!("{}/languages", Self::repos(path)?), &Query::new())
                .await?
                .json(),
            false,
        ))
    }

    async fn search_repositories(&self, query: &str, per_page: i64) -> Result<Page<Repository>, GitError> {
        self.guard_supported(Feature::SearchRepositories)?;
        self.core
            .paginate(
                "/search/repositories",
                Query::new().with("q", query),
                1,
                clamp(per_page)?,
                Some("items"),
                mapper::repository,
            )
            .await
    }

    async fn dispatch_workflow(&self, path: &str, data: NewWorkflowDispatch) -> Result<DispatchedWorkflow, GitError> {
        data.validate()?;
        self.guard_supported(Feature::DispatchWorkflow)?;
        self.core.guard_authenticated()?;
        let url = format!(
            "{}/actions/workflows/{}/dispatches",
            Self::repos(path)?,
            rawurlencode(path_guard::workflow(&data.workflow)?)
        );
        let dispatched_at = now();
        let mut body = Map::new();
        body.insert("ref".into(), json!(data.r#ref));
        let inputs = data.inputs_json();
        if !inputs.is_empty() {
            body.insert("inputs".into(), Value::Object(inputs));
        }
        if !self.core.is_enterprise_server() {
            body.insert("return_run_details".into(), json!(true));
        }
        let answer = self.core.send(Method::POST, &url, Some(Value::Object(body))).await?;
        let details = if answer.status == 200 {
            answer.json()
        } else {
            Value::Null
        };
        let details = if details.is_object() {
            details
        } else {
            Value::Array(Vec::new())
        };
        let run_id = match at(&details, &["workflow_run_id"]) {
            Some(Value::Number(number)) if number.is_i64() || number.is_u64() => Some(number.to_string()),
            Some(Value::String(text)) if is_digits(text) => Some(text.clone()),
            _ => None,
        };
        Ok(DispatchedWorkflow {
            provider: ProviderName::Github,
            workflow: data.workflow,
            r#ref: data.r#ref,
            run_id,
            api_url: at(&details, &["run_url"]).and_then(Value::as_str).map(str::to_owned),
            url: at(&details, &["html_url"]).and_then(Value::as_str).map(str::to_owned),
            dispatched_at,
            raw: details,
        })
    }

    fn workflow_runs(&self, path: &str, workflow: Option<&str>) -> Result<WorkflowRunQuery, GitError> {
        self.guard_supported(Feature::ListWorkflowRuns)?;
        let url = match workflow {
            None => format!("{}/actions/runs", Self::repos(path)?),
            Some(workflow) => format!(
                "{}/actions/workflows/{}/runs",
                Self::repos(path)?,
                rawurlencode(path_guard::workflow(workflow)?)
            ),
        };
        Ok(self.workflow_run_query(url))
    }

    async fn workflow_run(&self, path: &str, id: &str) -> Result<WorkflowRun, GitError> {
        self.guard_supported(Feature::FindWorkflowRun)?;
        let url = format!(
            "{}/actions/runs/{}",
            Self::repos(path)?,
            path_guard::numeric("workflow run id", id)?
        );
        mapper::workflow_run(&self.core.get(&url, &Query::new()).await?.json())
    }

    fn workflow_jobs(&self, path: &str, run_id: &str) -> Result<WorkflowJobQuery, GitError> {
        self.guard_supported(Feature::ListWorkflowJobs)?;
        let run = format!(
            "{}/actions/runs/{}",
            Self::repos(path)?,
            path_guard::numeric("workflow run id", run_id)?
        );
        let core = Arc::clone(&self.core);
        Ok(WorkflowJobQuery::new(Arc::new(
            move |filters: WorkflowJobFilters, page, per_page| {
                let core = Arc::clone(&core);
                let url = match filters.attempt {
                    Some(attempt) => format!("{run}/attempts/{attempt}/jobs"),
                    None => format!("{run}/jobs"),
                };
                async move {
                    let query = Query::new().with_opt("filter", filters.all_attempts.then_some("all"));
                    envelope_page(&core, &url, query, page, per_page, "jobs", mapper::workflow_job).await
                }
                .boxed()
            },
        )))
    }

    async fn cancel_workflow_run(&self, path: &str, run_id: &str) -> Result<bool, GitError> {
        self.guard_supported(Feature::CancelWorkflowRun)?;
        self.core.guard_authenticated()?;
        let url = format!(
            "{}/actions/runs/{}/cancel",
            Self::repos(path)?,
            path_guard::numeric("workflow run id", run_id)?
        );
        match self.core.send(Method::POST, &url, None).await {
            Ok(_) => Ok(true),
            Err(GitError::Request { status: 409, .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }

    async fn create_repository(&self, data: NewRepository) -> Result<Repository, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreateRepository)?;
        if data.template.is_some() {
            self.guard_supported(Feature::GenerateFromTemplate)?;
        }
        self.core.guard_authenticated()?;
        let operation = match &data.owner {
            Some(owner) => format!("create a repository in [{owner}]"),
            None => "create a repository".to_owned(),
        };
        let outcome = self.send_repository_creation(&data).await;
        permission_failure(&self.core, operation, outcome)
    }

    async fn create_branch(&self, path: &str, data: NewBranch) -> Result<String, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreateBranch)?;
        self.core.guard_authenticated()?;
        let sha = self.commit_sha(path, &data.from_ref, "base ref").await?;
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/git/refs", Self::repos(path)?),
                Some(json!({"ref": format!("refs/heads/{}", data.name), "sha": sha})),
            )
            .await?;
        Ok(opt_str(&answer.json(), &["ref"]).unwrap_or_default())
    }

    async fn create_file(&self, path: &str, data: NewFile) -> Result<Commit, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreateFile)?;
        self.core.guard_authenticated()?;
        let url = format!("{}/contents/{}", Self::repos(path)?, Self::file_segments(&data.path)?);
        let answer = self
            .core
            .send(
                Method::PUT,
                &url,
                Some(json!({"message": data.message, "content": base64_encode(&data.content), "branch": data.branch})),
            )
            .await?;
        commit_from_content_response(at(&answer.json(), &["commit"]).unwrap_or(&Value::Null))
    }

    async fn update_file(&self, path: &str, data: UpdatedFile) -> Result<Commit, GitError> {
        data.validate()?;
        self.guard_supported(Feature::UpdateFile)?;
        self.core.guard_authenticated()?;
        let url = format!("{}/contents/{}", Self::repos(path)?, Self::file_segments(&data.path)?);
        let answer = self
            .core
            .send(
                Method::PUT,
                &url,
                Some(json!({
                    "message": data.message,
                    "content": base64_encode(&data.content),
                    "branch": data.branch,
                    "sha": data.sha,
                })),
            )
            .await?;
        commit_from_content_response(at(&answer.json(), &["commit"]).unwrap_or(&Value::Null))
    }

    async fn create_pull_request(&self, path: &str, data: NewPullRequest) -> Result<PullRequest, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreatePullRequest)?;
        self.core.guard_authenticated()?;
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/pulls", Self::repos(path)?),
                Some(json!({"title": data.title, "head": data.head, "base": data.base, "body": data.body})),
            )
            .await?;
        mapper::pull_request(&answer.json())
    }

    async fn close_pull_request(&self, path: &str, number: i64) -> Result<PullRequest, GitError> {
        self.guard_supported(Feature::ClosePullRequest)?;
        self.core.guard_authenticated()?;
        let answer = self
            .core
            .send(
                Method::PATCH,
                &format!("{}/pulls/{number}", Self::repos(path)?),
                Some(json!({"state": "closed"})),
            )
            .await?;
        mapper::pull_request(&answer.json())
    }

    async fn approve_pull_request(&self, path: &str, number: i64, body: Option<&str>) -> Result<String, GitError> {
        self.guard_supported(Feature::ApprovePullRequest)?;
        self.core.guard_authenticated()?;
        let mut payload = Map::new();
        payload.insert("event".into(), json!("APPROVE"));
        if let Some(body) = body {
            payload.insert("body".into(), json!(body));
        }
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/pulls/{number}/reviews", Self::repos(path)?),
                Some(Value::Object(payload)),
            )
            .await?;
        // The review's own state, so a caller reports what happened rather than assuming it.
        Ok(opt_str(&answer.json(), &["state"]).unwrap_or_else(|| "APPROVED".to_owned()))
    }

    async fn review_pull_request(
        &self,
        path: &str,
        number: i64,
        data: NewReview,
    ) -> Result<PullRequestReview, GitError> {
        data.validate()?;
        self.guard_supported(Feature::ReviewPullRequest)?;
        self.core.guard_authenticated()?;
        let mut payload = Map::new();
        payload.insert("event".into(), json!(data.event.wire()));
        if let Some(body) = &data.body {
            payload.insert("body".into(), json!(body));
        }
        if !data.comments.is_empty() {
            payload.insert(
                "comments".into(),
                Value::Array(data.comments.iter().map(review_comment).collect()),
            );
        }
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/pulls/{number}/reviews", Self::repos(path)?),
                Some(Value::Object(payload)),
            )
            .await?;
        mapper::pull_request_review(&answer.json())
    }

    async fn pull_request_reviews(
        &self,
        path: &str,
        number: i64,
        per_page: i64,
        max_pages: u32,
    ) -> Result<PullRequestReviews, GitError> {
        self.guard_supported(Feature::ListPullRequestReviews)?;
        let per_page = clamp(per_page)?;
        let repos = Self::repos(path)?;
        let reviews = self
            .core
            .collect_pages(
                &format!("{repos}/pulls/{number}/reviews"),
                &Query::new(),
                per_page,
                max_pages,
                None,
                mapper::pull_request_review,
            )
            .await?;
        let comments = self
            .core
            .collect_pages(
                &format!("{repos}/pulls/{number}/comments"),
                &Query::new(),
                per_page,
                max_pages,
                None,
                mapper::pull_request_review_comment,
            )
            .await?;
        Ok(PullRequestReviews { reviews, comments })
    }

    async fn merge_pull_request(
        &self,
        path: &str,
        number: i64,
        method: MergeMethod,
        sha: Option<&str>,
        title: Option<&str>,
        message: Option<&str>,
    ) -> Result<String, GitError> {
        self.guard_supported(Feature::MergePullRequest)?;
        self.core.guard_authenticated()?;
        let mut payload = Map::new();
        payload.insert("merge_method".into(), json!(method.as_str()));
        for (key, value) in [("sha", sha), ("commit_title", title), ("commit_message", message)] {
            if let Some(value) = value {
                payload.insert(key.into(), json!(value));
            }
        }
        let answer = self
            .core
            .send(
                Method::PUT,
                &format!("{}/pulls/{number}/merge", Self::repos(path)?),
                Some(Value::Object(payload)),
            )
            .await?;
        Ok(opt_str(&answer.json(), &["sha"]).unwrap_or_default())
    }

    async fn comment(&self, path: &str, data: NewComment) -> Result<Comment, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreateComment)?;
        self.core.guard_authenticated()?;
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/issues/{}/comments", Self::repos(path)?, data.number),
                Some(json!({"body": data.body})),
            )
            .await?;
        let comment = answer.json();
        Ok(Comment {
            id: req_str(&comment, &["id"])?,
            body: req_str(&comment, &["body"])?,
            author: match at(&comment, &["user"]) {
                Some(user) => Some(Author {
                    name: req_str(user, &["login"])?,
                    email: String::new(),
                    avatar: opt_str(user, &["avatar_url"]),
                    raw: Value::Null,
                }),
                None => None,
            },
            url: opt_str(&comment, &["html_url"]),
            created_at: super::json::time(&comment, &["created_at"])?,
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
                &format!("{}/releases", Self::repos(path)?),
                Some(json!({
                    "tag_name": data.tag_name,
                    "name": data.name,
                    "body": data.body,
                    "draft": data.draft,
                    "prerelease": data.prerelease,
                })),
            )
            .await?;
        mapper::release(&answer.json())
    }

    async fn create_tag(&self, path: &str, data: NewTag) -> Result<Tag, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreateTag)?;
        self.core.guard_authenticated()?;
        let sha = self.commit_sha(path, &data.r#ref, "tag ref").await?;
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/git/refs", Self::repos(path)?),
                Some(json!({"ref": format!("refs/tags/{}", data.name), "sha": sha})),
            )
            .await?;
        let reference = answer.json();
        Ok(Tag {
            provider: ProviderName::Github,
            name: data.name,
            sha: opt_str(&reference, &["object", "sha"]).or(Some(sha)),
            url: opt_str(&reference, &["url"]),
            raw: reference,
        })
    }

    async fn create_webhook(&self, path: &str, data: NewWebhook) -> Result<Webhook, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreateWebhook)?;
        self.core.guard_authenticated()?;
        let mut config = Map::new();
        config.insert("url".into(), json!(data.url));
        config.insert("content_type".into(), json!("json"));
        if let Some(secret) = &data.secret {
            config.insert("secret".into(), json!(secret.expose()));
        }
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/hooks", Self::repos(path)?),
                Some(json!({"config": config, "events": data.events, "active": data.active})),
            )
            .await?;
        webhook(
            ProviderName::Github,
            &answer.json(),
            &data.url,
            &data.events,
            data.active,
        )
    }

    async fn delete_webhook(&self, path: &str, id: &str) -> Result<(), GitError> {
        self.guard_supported(Feature::DeleteWebhook)?;
        self.core.guard_authenticated()?;
        let url = format!(
            "{}/hooks/{}",
            Self::repos(path)?,
            rawurlencode(path_guard::webhook_id(ProviderName::Github, id)?)
        );
        self.core.send(Method::DELETE, &url, None).await.map(|_| ())
    }

    async fn list_webhooks(&self, path: &str) -> Result<Vec<Webhook>, GitError> {
        self.guard_supported(Feature::ListWebhooks)?;
        self.core.guard_authenticated()?;
        self.core
            .collect_pages(
                &format!("{}/hooks", Self::repos(path)?),
                &Query::new(),
                MAX_PER_PAGE,
                MAX_WEBHOOK_PAGES,
                None,
                |hook| webhook(ProviderName::Github, hook, "", &[], true),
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
        build_clone_url(&self.core.web_url(), &user, &secret, path)
    }

    async fn batch_repositories(&self, paths: Vec<String>) -> Result<BatchResult<Repository>, GitError> {
        let specs = paths
            .into_iter()
            .map(|path| Ok((path.clone(), Self::repos(&path)?, Query::new())))
            .collect::<Result<Vec<_>, GitError>>()?;
        resolve(&self.core, specs, |answer: &Answer, _: &str| {
            mapper::repository(&answer.json())
        })
        .await
    }

    async fn batch_languages(&self, paths: Vec<String>) -> Result<BatchResult<Languages>, GitError> {
        let specs = paths
            .into_iter()
            .map(|path| Ok((path.clone(), format!("{}/languages", Self::repos(&path)?), Query::new())))
            .collect::<Result<Vec<_>, GitError>>()?;
        resolve(&self.core, specs, |answer: &Answer, _: &str| {
            Ok(normalize_languages(&answer.json(), false))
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
                let (url, query) = Self::content_request(path, &file_path, r#ref)?;
                Ok((file_path, url, query))
            })
            .collect::<Result<Vec<_>, GitError>>()?;
        let mut result = BatchResult {
            results: Vec::new(),
            errors: Vec::new(),
        };
        for (file_path, outcome) in self.core.pool(specs).await? {
            let mapped = match outcome {
                Ok(answer) => Ok(self.file_content(path, &file_path, &answer.json()).await),
                Err(error) => Err(error),
            };
            record(&mut result, file_path, mapped)?;
        }
        Ok(result)
    }

    async fn batch_pull_requests(
        &self,
        references: Vec<(String, String)>,
    ) -> Result<BatchResult<PullRequest>, GitError> {
        let specs = references
            .into_iter()
            .map(|(key, reference)| {
                let (path, number) = split_reference(&reference);
                Ok((key, format!("{}/pulls/{number}", Self::repos(&path)?), Query::new()))
            })
            .collect::<Result<Vec<_>, GitError>>()?;
        resolve(&self.core, specs, |answer: &Answer, _: &str| {
            mapper::pull_request(&answer.json())
        })
        .await
    }

    fn listed_webhook_events(&self, events: &[String]) -> Vec<String> {
        unique(events.iter().cloned())
    }
}

/// A 403 without rate-limit signal on a write that needs administration rights is a missing
/// permission (`asPermissionFailure`); a throttled 403 stays the HTTP failure it was.
fn permission_failure<T>(core: &Core, operation: String, outcome: Result<T, GitError>) -> Result<T, GitError> {
    match outcome {
        Err(GitError::Request {
            status: 403,
            rate_limited: false,
            ..
        }) => Err(CredentialsError::MissingPermission {
            provider: core.label().to_owned(),
            permission: "administration: write".to_owned(),
            operation,
        }
        .into()),
        other => other,
    }
}

/// Languages as integers in the provider's order (`normalizeLanguages`): GitLab's percentages
/// are rounded.
pub(crate) fn normalize_languages(raw: &Value, round: bool) -> Languages {
    raw.as_object().map_or_default(|map| {
        map.iter()
            .map(|(language, value)| {
                let number = if round {
                    let float = match value {
                        Value::Number(number) => number.as_f64().unwrap_or(0.0),
                        Value::String(text) => text.trim().parse::<f64>().unwrap_or(0.0),
                        Value::Bool(flag) => f64::from(u8::from(*flag)),
                        _ => 0.0,
                    };
                    php_round(float)
                } else {
                    super::json::php_int(value)
                };
                (language.clone(), number)
            })
            .collect()
    })
}

/// PHP's `round()`: half away from zero.
#[allow(clippy::cast_possible_truncation)]
fn php_round(value: f64) -> i64 {
    value.round() as i64
}
