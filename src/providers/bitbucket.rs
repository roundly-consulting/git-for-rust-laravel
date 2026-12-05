//! Bitbucket Cloud (`Providers\Bitbucket`).

use std::sync::Arc;

use futures_util::FutureExt;
use http::Method;
use package_toolkit_for_rust_laravel::async_trait;
use serde_json::{Map, Value, json};

use super::json::{at, opt_str, req_str};
use super::{PageStream, Provider, build_clone_url, clone_secret_for, guard_credentials_kind, lazy_pages, unique};
use crate::GitConfig;
use crate::batch::{resolve, split_reference};
use crate::data::{
    Author, BatchResult, Branch, Comment, Commit, Credentials, NewComment, NewPullRequest, NewRepository, NewWebhook,
    Owner, Page, PullRequest, RateLimitStatus, Repository, Webhook,
};
use crate::enums::{CommentTarget, Feature, ProviderName};
use crate::error::GitError;
use crate::http::{Answer, Core, MAX_WEBHOOK_PAGES, Query, page_size};
use crate::mapping::bitbucket as mapper;
use crate::query::{CommitFilters, CommitQuery};
use crate::support::path_guard;

const FEATURES: [Feature; 14] = [
    Feature::ListRepositories,
    Feature::FindRepository,
    Feature::ListCommits,
    Feature::FindCommit,
    Feature::ListRepositoryBranches,
    Feature::FindBranch,
    Feature::ListPullRequests,
    Feature::FindPullRequest,
    Feature::CreateRepository,
    Feature::CreatePullRequest,
    Feature::CreateComment,
    Feature::CreateWebhook,
    Feature::DeleteWebhook,
    Feature::ListWebhooks,
];

const WEBHOOK_PAGE_SIZE: u32 = 10;
const PULL_REQUEST_PAGE_SIZE: u32 = 50;

/// The package's webhook events and Bitbucket's event groups for them.
const WEBHOOK_EVENTS: [(&str, &[&str]); 2] = [
    ("push", &["repo:push"]),
    (
        "pull_request",
        &[
            "pullrequest:created",
            "pullrequest:updated",
            "pullrequest:fulfilled",
            "pullrequest:rejected",
        ],
    ),
];

/// The Bitbucket driver.
#[derive(Clone, Debug)]
pub struct Bitbucket {
    core: Arc<Core>,
}

impl Bitbucket {
    /// A Bitbucket driver on `config`.
    pub fn new(config: Arc<GitConfig>) -> Self {
        Self {
            core: Arc::new(Core::new(ProviderName::Bitbucket, config)),
        }
    }

    fn guard_supported(&self, feature: Feature) -> Result<(), GitError> {
        if FEATURES.contains(&feature) {
            Ok(())
        } else {
            Err(GitError::feature_not_supported(feature.as_str(), self.core.label()))
        }
    }

    fn repository_url(path: &str) -> Result<String, GitError> {
        Ok(format!(
            "/2.0/repositories/{}",
            path_guard::encode(path_guard::repository(path)?)
        ))
    }

    async fn repository_page(&self, page: u32, per_page: i64) -> Result<Page<Repository>, GitError> {
        self.core
            .paginate(
                "/2.0/repositories",
                Query::new().with("role", "member"),
                page,
                page_size(per_page)?,
                Some("values"),
                mapper::repository,
            )
            .await
    }

    fn state_query(state: &str) -> Query {
        match state {
            "open" => Query::new().with("state", "OPEN"),
            "closed" => Query::new().with_many("state", vec!["DECLINED".to_owned(), "SUPERSEDED".to_owned()]),
            "merged" => Query::new().with("state", "MERGED"),
            other => Query::new().with("state", other.to_uppercase()),
        }
    }
}

/// Bitbucket's native events for `events` (`mapWebhookEvents`).
fn native_events(events: &[String]) -> Vec<String> {
    unique(events.iter().flat_map(|event| {
        WEBHOOK_EVENTS.iter().find(|(name, _)| name == event).map_or_else(
            || vec![event.clone()],
            |(_, group)| group.iter().map(|native| (*native).to_owned()).collect(),
        )
    }))
}

/// The package's names for native events: a complete group reads as its event.
fn canonical_events(natives: &[String]) -> Vec<String> {
    unique(natives.iter().map(|event| {
        WEBHOOK_EVENTS
            .iter()
            .find(|(_, group)| {
                group.contains(&event.as_str())
                    && group.iter().all(|member| natives.iter().any(|native| native == member))
            })
            .map_or_else(|| event.clone(), |(name, _)| (*name).to_owned())
    }))
}

#[async_trait]
impl Provider for Bitbucket {
    fn provider_name(&self) -> ProviderName {
        ProviderName::Bitbucket
    }

    fn features(&self) -> Vec<Feature> {
        FEATURES.to_vec()
    }

    fn authentication_methods(&self) -> Vec<&'static str> {
        vec!["Token"]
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
        canonical_events(&native_events(events))
    }

    fn validate_commit_filters(&self, filters: &CommitFilters) -> Result<(), GitError> {
        let unsupported: Vec<String> = [
            ("author", filters.author.is_some()),
            ("since", filters.since.is_some()),
            ("until", filters.until.is_some()),
        ]
        .into_iter()
        .filter(|(_, set)| *set)
        .map(|(name, _)| name.to_owned())
        .collect();
        if unsupported.is_empty() {
            return Ok(());
        }
        Err(GitError::UnsupportedCommitFilters {
            filters: unsupported,
            provider: self.name().to_owned(),
            supported: "a branch and a path".to_owned(),
        })
    }

    fn validate_comment(&self, data: &NewComment) -> Result<(), GitError> {
        if data.target == Some(CommentTarget::Issue) {
            return Err(GitError::feature_not_supported("issue comments", self.name()));
        }
        Ok(())
    }

    fn validate_new_repository(&self, data: &NewRepository) -> Result<(), GitError> {
        if data.auto_init || data.default_branch.is_some() {
            return Err(GitError::feature_not_supported("createRepository", self.name()));
        }
        Ok(())
    }

    fn pull_request_page_size(&self, per_page: i64) -> Result<u32, GitError> {
        Ok(page_size(per_page)?.min(PULL_REQUEST_PAGE_SIZE))
    }

    async fn user(&self) -> Result<Owner, GitError> {
        let user = self.core.get("/2.0/user", &Query::new()).await?.json();
        Ok(Owner {
            id: req_str(&user, &["uuid"])?,
            name: req_str(&user, &["username"])?,
            avatar: opt_str(&user, &["links", "avatar", "href"]),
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
        mapper::repository(&self.core.get(&Self::repository_url(path)?, &Query::new()).await?.json())
    }

    async fn branches(&self, path: &str, per_page: i64) -> Result<Page<String>, GitError> {
        self.core
            .paginate(
                &format!("{}/refs/branches", Self::repository_url(path)?),
                Query::new(),
                1,
                page_size(per_page)?,
                Some("values"),
                |item| req_str(item, &["name"]),
            )
            .await
    }

    async fn branch(&self, path: &str, name: &str) -> Result<Branch, GitError> {
        self.guard_supported(Feature::FindBranch)?;
        let url = format!(
            "{}/refs/branches/{}",
            Self::repository_url(path)?,
            path_guard::encode(path_guard::r#ref("branch", name)?)
        );
        let branch = self.core.get(&url, &Query::new()).await?.json();
        let sha = at(&branch, &["target", "hash"])
            .and_then(Value::as_str)
            .filter(|sha| !sha.is_empty());
        let Some(sha) = sha.map(str::to_owned) else {
            return Err(GitError::UnexpectedValue(format!(
                "Bitbucket did not answer a head commit for branch [{name}]."
            )));
        };
        Ok(Branch {
            provider: ProviderName::Bitbucket,
            name: name.to_owned(),
            sha,
            raw: branch,
        })
    }

    fn commits(&self, path: &str) -> Result<CommitQuery, GitError> {
        let url = format!("{}/commits", Self::repository_url(path)?);
        let driver = self.clone();
        Ok(CommitQuery::new(Arc::new(
            move |filters: CommitFilters, page, per_page| {
                let driver = driver.clone();
                let url = url.clone();
                async move {
                    driver.validate_commit_filters(&filters)?;
                    let query = Query::new()
                        .with_opt("include", filters.branch)
                        .with_opt("path", filters.path);
                    driver
                        .core
                        .paginate(&url, query, page, per_page, Some("values"), mapper::commit)
                        .await
                }
                .boxed()
            },
        )))
    }

    async fn commit(&self, path: &str, commit: &str) -> Result<Commit, GitError> {
        let url = format!(
            "{}/commit/{}",
            Self::repository_url(path)?,
            path_guard::encode(path_guard::r#ref("commit ref", commit)?)
        );
        mapper::commit(&self.core.get(&url, &Query::new()).await?.json())
    }

    async fn pull_requests(&self, path: &str, state: &str, per_page: i64) -> Result<Page<PullRequest>, GitError> {
        self.guard_supported(Feature::ListPullRequests)?;
        self.core
            .paginate(
                &format!("{}/pullrequests", Self::repository_url(path)?),
                Self::state_query(state),
                1,
                self.pull_request_page_size(per_page)?,
                Some("values"),
                mapper::pull_request,
            )
            .await
    }

    async fn pull_request(&self, path: &str, number: i64) -> Result<PullRequest, GitError> {
        self.guard_supported(Feature::FindPullRequest)?;
        let url = format!("{}/pullrequests/{number}", Self::repository_url(path)?);
        mapper::pull_request(&self.core.get(&url, &Query::new()).await?.json())
    }

    async fn create_repository(&self, data: NewRepository) -> Result<Repository, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreateRepository)?;
        if data.template.is_some() {
            self.guard_supported(Feature::GenerateFromTemplate)?;
        }
        self.validate_new_repository(&data)?;
        self.core.guard_authenticated()?;
        let path = match &data.owner {
            Some(owner) => format!("{owner}/{}", data.name),
            None => data.name.clone(),
        };
        let answer = self
            .core
            .send(
                Method::POST,
                &Self::repository_url(&path)?,
                Some(json!({"scm": "git", "is_private": data.private, "description": data.description})),
            )
            .await?;
        mapper::repository(&answer.json())
    }

    async fn create_pull_request(&self, path: &str, data: NewPullRequest) -> Result<PullRequest, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreatePullRequest)?;
        self.core.guard_authenticated()?;
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/pullrequests", Self::repository_url(path)?),
                Some(json!({
                    "title": data.title,
                    "source": {"branch": {"name": data.head}},
                    "destination": {"branch": {"name": data.base}},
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
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/pullrequests/{}/comments", Self::repository_url(path)?, data.number),
                Some(json!({"content": {"raw": data.body}})),
            )
            .await?;
        let comment = answer.json();
        Ok(Comment {
            id: req_str(&comment, &["id"])?,
            body: opt_str(&comment, &["content", "raw"]).unwrap_or_else(|| data.body.clone()),
            author: at(&comment, &["user"]).map(|user| Author {
                name: opt_str(user, &["display_name"]).unwrap_or_default(),
                email: String::new(),
                avatar: opt_str(user, &["links", "avatar", "href"]),
                raw: Value::Null,
            }),
            url: opt_str(&comment, &["links", "html", "href"]),
            created_at: super::json::time(&comment, &["created_on"])?,
        })
    }

    async fn create_webhook(&self, path: &str, data: NewWebhook) -> Result<Webhook, GitError> {
        data.validate()?;
        self.guard_supported(Feature::CreateWebhook)?;
        self.core.guard_authenticated()?;
        let mut body = Map::new();
        body.insert("description".into(), json!("git-for-laravel"));
        body.insert("url".into(), json!(data.url));
        body.insert("active".into(), json!(data.active));
        body.insert("events".into(), json!(native_events(&data.events)));
        if let Some(secret) = &data.secret {
            body.insert("secret".into(), json!(secret.expose()));
        }
        let answer = self
            .core
            .send(
                Method::POST,
                &format!("{}/hooks", Self::repository_url(path)?),
                Some(Value::Object(body)),
            )
            .await?;
        let hook = answer.json();
        Ok(Webhook {
            provider: ProviderName::Bitbucket,
            id: req_str(&hook, &["uuid"])?,
            url: opt_str(&hook, &["url"]).unwrap_or_else(|| data.url.clone()),
            events: data.events.clone(),
            active: super::json::boolean(&hook, &["active"], data.active),
            raw: hook,
        })
    }

    async fn delete_webhook(&self, path: &str, id: &str) -> Result<(), GitError> {
        self.guard_supported(Feature::DeleteWebhook)?;
        self.core.guard_authenticated()?;
        let url = format!(
            "{}/hooks/{}",
            Self::repository_url(path)?,
            crate::support::rawurlencode(path_guard::webhook_id(ProviderName::Bitbucket, id)?)
        );
        self.core.send(Method::DELETE, &url, None).await.map(|_| ())
    }

    async fn list_webhooks(&self, path: &str) -> Result<Vec<Webhook>, GitError> {
        self.guard_supported(Feature::ListWebhooks)?;
        self.core.guard_authenticated()?;
        self.core
            .collect_pages(
                &format!("{}/hooks", Self::repository_url(path)?),
                &Query::new(),
                WEBHOOK_PAGE_SIZE,
                MAX_WEBHOOK_PAGES,
                Some("values"),
                |hook| {
                    let natives: Vec<String> = super::json::list(hook, &["events"])
                        .iter()
                        .filter_map(|event| event.as_str().map(str::to_owned))
                        .collect();
                    Ok(Webhook {
                        provider: ProviderName::Bitbucket,
                        id: req_str(hook, &["uuid"])?,
                        url: opt_str(hook, &["url"]).unwrap_or_default(),
                        events: canonical_events(&natives),
                        active: super::json::boolean(hook, &["active"], true),
                        raw: hook.clone(),
                    })
                },
            )
            .await
    }

    async fn clone_url_for_repository(
        &self,
        path: &str,
        username: &str,
        credentials: &Credentials,
    ) -> Result<String, GitError> {
        let secret = clone_secret_for(self, &self.core.config, credentials).await?;
        build_clone_url(&self.core.web_url(), username, &secret, path)
    }

    async fn batch_repositories(&self, paths: Vec<String>) -> Result<BatchResult<Repository>, GitError> {
        let specs = paths
            .into_iter()
            .map(|path| Ok((path.clone(), Self::repository_url(&path)?, Query::new())))
            .collect::<Result<Vec<_>, GitError>>()?;
        resolve(&self.core, specs, |answer: &Answer, _: &str| {
            mapper::repository(&answer.json())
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
                    format!("{}/pullrequests/{number}", Self::repository_url(&path)?),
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
