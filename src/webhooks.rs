//! Webhooks: signature checks, the receiving route, the delivered events and their payload
//! mappers, and the register/list/delete lifecycle on a repository (`Webhooks\*`).

use std::sync::Arc;

use crypto_for_rust_laravel::hash::{HashAlgorithm, Hmac, constant_time_equals};
use http::HeaderMap;
use laravel::context::Context;
use laravel::prelude::{Json, Params, Request, Response, Router, StatusCode};
use serde::Serialize;
use serde_json::{Value, json};

use crate::GitConfig;
use crate::data::{Author, Commit, NewWebhook, PullRequest, Repository, Webhook};
use crate::enums::ProviderName;
use crate::error::GitError;
use crate::mapping::{bitbucket, github, gitlab};
use crate::providers::Provider;
use crate::providers::json::{at, object};
use crate::support::{parse_time, path_guard};

/// A verified webhook delivery (`Dto\WebhookEvent`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WebhookEvent {
    /// The host that sent it.
    pub provider: ProviderName,
    /// The event header (`X-GitHub-Event`, `X-Gitlab-Event`, `X-Event-Key`).
    pub r#type: String,
    /// The decoded payload (an empty object when the body held none).
    pub payload: Value,
}

impl WebhookEvent {
    /// Whether it reports a push (`push`, `repo:push`, `Push Hook`, `Tag Push Hook`).
    pub fn is_push(&self) -> bool {
        matches!(
            self.r#type.as_str(),
            "push" | "repo:push" | "Push Hook" | "Tag Push Hook"
        )
    }

    /// Whether it reports a pull (merge) request.
    pub fn is_pull_request(&self) -> bool {
        matches!(
            self.r#type.as_str(),
            "pull_request"
                | "pullrequest:created"
                | "pullrequest:updated"
                | "pullrequest:fulfilled"
                | "pullrequest:rejected"
                | "Merge Request Hook"
        )
    }

    /// The payload.
    pub fn payload(&self) -> &Value {
        &self.payload
    }

    /// The pushed commits.
    ///
    /// # Errors
    ///
    /// When a commit lacks a field every commit has.
    pub fn commits(&self) -> Result<Vec<Commit>, GitError> {
        let payload = &self.payload;
        match self.provider {
            ProviderName::Github => crate::providers::json::list(payload, &["commits"])
                .iter()
                .map(|commit| github::commit(object_or_empty(commit)))
                .collect(),
            ProviderName::Gitlab => crate::providers::json::list(payload, &["commits"])
                .iter()
                .map(|commit| gitlab::commit(&normalize_gitlab_commit(commit)))
                .collect(),
            ProviderName::Bitbucket => bitbucket_changes(payload)
                .iter()
                .flat_map(|change| crate::providers::json::list(change, &["commits"]).iter())
                .map(|commit| bitbucket::commit(object_or_empty(commit)))
                .collect(),
        }
    }

    /// The pull request it is about.
    ///
    /// # Errors
    ///
    /// When it lacks a field every pull request has.
    pub fn pull_request(&self) -> Result<Option<PullRequest>, GitError> {
        let payload = &self.payload;
        match self.provider {
            ProviderName::Github => object(payload, &["pull_request"])
                .map(|_| github::pull_request(&payload["pull_request"]))
                .transpose(),
            ProviderName::Gitlab => gitlab_merge_request(payload)
                .map(|request| {
                    let user = object(payload, &["user"]).map(|_| &payload["user"]);
                    gitlab::pull_request(&normalize_gitlab_merge_request(request, user))
                })
                .transpose(),
            ProviderName::Bitbucket => object(payload, &["pullrequest"])
                .map(|_| bitbucket::pull_request(&payload["pullrequest"]))
                .transpose(),
        }
    }

    /// The repository.
    ///
    /// # Errors
    ///
    /// When it lacks a field every repository has.
    pub fn repository(&self) -> Result<Option<Repository>, GitError> {
        let payload = &self.payload;
        match self.provider {
            ProviderName::Github => object(payload, &["repository"])
                .map(|_| github::repository(&payload["repository"]))
                .transpose(),
            ProviderName::Gitlab => object(payload, &["project"])
                .map(|_| gitlab::repository(&normalize_gitlab_project(&payload["project"], payload)))
                .transpose(),
            ProviderName::Bitbucket => object(payload, &["repository"])
                .map(|_| bitbucket::repository(&payload["repository"]))
                .transpose(),
        }
    }

    /// The pushed ref (`refs/heads/main`).
    pub fn r#ref(&self) -> Option<String> {
        match self.provider {
            ProviderName::Github | ProviderName::Gitlab => {
                at(&self.payload, &["ref"]).and_then(Value::as_str).map(str::to_owned)
            }
            ProviderName::Bitbucket => bitbucket_changes(&self.payload).iter().find_map(|change| {
                let side = object(change, &["new"])
                    .map(|_| &change["new"])
                    .or_else(|| at(change, &["old"]))?;
                let name = at(side, &["name"]).and_then(Value::as_str)?;
                Some(match at(side, &["type"]).and_then(Value::as_str) {
                    Some("branch") => format!("refs/heads/{name}"),
                    Some("tag" | "annotated_tag") => format!("refs/tags/{name}"),
                    _ => name.to_owned(),
                })
            }),
        }
    }

    /// Who pushed.
    pub fn pusher(&self) -> Option<Author> {
        let payload = &self.payload;
        let text = |path: &[&str]| at(payload, path).and_then(Value::as_str).map(str::to_owned);
        match self.provider {
            ProviderName::Github => {
                let pusher = object(payload, &["pusher"]).map(|_| &payload["pusher"])?;
                Some(Author {
                    name: crate::providers::json::opt_str(pusher, &["name"]).unwrap_or_default(),
                    email: crate::providers::json::opt_str(pusher, &["email"]).unwrap_or_default(),
                    avatar: None,
                    raw: pusher.clone(),
                })
            }
            ProviderName::Gitlab => Some(Author {
                name: text(&["user_name"])?,
                email: text(&["user_email"]).unwrap_or_default(),
                avatar: text(&["user_avatar"]),
                raw: payload.clone(),
            }),
            ProviderName::Bitbucket => {
                let actor = object(payload, &["actor"]).map(|_| &payload["actor"])?;
                Some(Author {
                    name: crate::providers::json::opt_str(actor, &["display_name"]).unwrap_or_default(),
                    email: String::new(),
                    avatar: crate::providers::json::opt_str(actor, &["links", "avatar", "href"]),
                    raw: actor.clone(),
                })
            }
        }
    }
}

fn object_or_empty(value: &Value) -> &Value {
    static EMPTY: Value = Value::Null;
    if value.is_object() { value } else { &EMPTY }
}

fn bitbucket_changes(payload: &Value) -> Vec<&Value> {
    crate::providers::json::list(payload, &["push", "changes"])
        .iter()
        .filter(|change| change.is_object())
        .collect()
}

fn set_default(target: &mut serde_json::Map<String, Value>, key: &str, value: Value) {
    if target.get(key).is_none_or(Value::is_null) {
        target.insert(key.to_owned(), value);
    }
}

fn normalize_gitlab_commit(commit: &Value) -> Value {
    let mut commit = commit.as_object().cloned().unwrap_or_default();
    let source = Value::Object(commit.clone());
    set_default(
        &mut commit,
        "authored_date",
        at(&source, &["timestamp"]).cloned().unwrap_or(Value::Null),
    );
    set_default(
        &mut commit,
        "author_name",
        at(&source, &["author", "name"]).cloned().unwrap_or(json!("")),
    );
    set_default(
        &mut commit,
        "author_email",
        at(&source, &["author", "email"]).cloned().unwrap_or(json!("")),
    );
    set_default(
        &mut commit,
        "web_url",
        at(&source, &["url"]).cloned().unwrap_or(Value::Null),
    );
    Value::Object(commit)
}

fn gitlab_merge_request(payload: &Value) -> Option<&Value> {
    let attributes = object(payload, &["object_attributes"]).map(|_| &payload["object_attributes"]);
    let nested = object(payload, &["merge_request"]).map(|_| &payload["merge_request"]);
    match at(payload, &["object_kind"]).and_then(Value::as_str) {
        Some("merge_request") => attributes,
        Some("note") => attributes
            .filter(|attributes| at(attributes, &["noteable_type"]).and_then(Value::as_str) == Some("MergeRequest"))
            .and(nested),
        Some("pipeline") => nested,
        _ => None,
    }
}

fn normalize_gitlab_merge_request(attributes: &Value, user: Option<&Value>) -> Value {
    let mut request = attributes.as_object().cloned().unwrap_or_default();
    let source = Value::Object(request.clone());
    set_default(
        &mut request,
        "web_url",
        at(&source, &["url"]).cloned().unwrap_or(Value::Null),
    );
    set_default(&mut request, "created_at", json!("now"));
    if at(&source, &["author"]).is_none()
        && let Some(user) = user
        && let (Some(user_id), Some(author_id)) = (at(user, &["id"]), at(&source, &["author_id"]))
        && user_id == author_id
    {
        request.insert("author".to_owned(), user.clone());
    }
    Value::Object(request)
}

fn normalize_gitlab_project(project: &Value, payload: &Value) -> Value {
    let mut project = project.as_object().cloned().unwrap_or_default();
    let source = Value::Object(project.clone());
    let full = at(&source, &["path_with_namespace"])
        .and_then(crate::support::scalar_string)
        .unwrap_or_default();
    set_default(
        &mut project,
        "path",
        json!(full.rsplit_once('/').map_or(full.as_str(), |(_, last)| last)),
    );
    set_default(&mut project, "default_branch", json!(""));
    set_default(&mut project, "created_at", json!("now"));
    if at(&source, &["visibility"]).is_none()
        && let Some(level) = at(&source, &["visibility_level"]).and_then(Value::as_i64)
        && at(&source, &["visibility_level"]).is_some_and(Value::is_i64)
    {
        let visibility = match level {
            20 => "public",
            10 => "internal",
            _ => "private",
        };
        project.insert("visibility".to_owned(), json!(visibility));
    }
    if at(&source, &["last_activity_at"]).is_none()
        && let Some(time) = gitlab_event_time(payload)
    {
        project.insert("last_activity_at".to_owned(), json!(time));
    }
    if object(&source, &["namespace"]).is_none() {
        let name = at(&source, &["namespace"]).and_then(Value::as_str).map(str::to_owned);
        let mut namespace = serde_json::Map::new();
        namespace.insert(
            "id".to_owned(),
            at(&source, &["namespace_id"]).cloned().unwrap_or(json!("")),
        );
        namespace.insert(
            "path".to_owned(),
            json!(full.rsplit_once('/').map_or(full.as_str(), |(head, _)| head)),
        );
        if let Some(name) = name {
            namespace.insert("name".to_owned(), json!(name));
        }
        project.insert("namespace".to_owned(), Value::Object(namespace));
    }
    Value::Object(project)
}

fn gitlab_event_time(payload: &Value) -> Option<String> {
    let attributes = object(payload, &["object_attributes"]).map_or(Value::Null, |map| Value::Object(map.clone()));
    let field = |value: &Value, key: &str| at(value, &[key]).cloned();
    let candidates: Vec<Option<Value>> = match at(payload, &["object_kind"]).and_then(Value::as_str) {
        Some("push" | "tag_push") => crate::providers::json::list(payload, &["commits"])
            .iter()
            .map(|commit| field(commit, "timestamp"))
            .collect(),
        Some("pipeline") => vec![field(&attributes, "finished_at"), field(&attributes, "created_at")],
        Some("build") => vec![
            field(payload, "build_finished_at"),
            field(payload, "build_started_at"),
            field(payload, "build_created_at"),
        ],
        Some("deployment") => vec![field(payload, "status_changed_at")],
        Some("release") => {
            if at(payload, &["action"]).and_then(Value::as_str) == Some("create") {
                vec![field(payload, "created_at")]
            } else {
                Vec::new()
            }
        }
        _ => vec![field(&attributes, "updated_at")],
    };
    let mut newest: Option<(String, laravel::time::Timestamp)> = None;
    for candidate in candidates.into_iter().flatten() {
        let Some(text) = candidate.as_str().filter(|text| !text.is_empty()) else {
            continue;
        };
        let Some(at) = parse_time(text) else {
            continue;
        };
        if newest.as_ref().is_none_or(|(_, newest_at)| at.timestamp() > *newest_at) {
            newest = Some((text.to_owned(), at.timestamp()));
        }
    }
    newest.map(|(text, _)| text)
}

/// Whether `body` carries a valid signature from `provider` under `secret`
/// (`SignatureVerifier`): GitHub `X-Hub-Signature-256`, Bitbucket `X-Hub-Signature` (both
/// `sha256=` + HMAC-SHA256 hex), GitLab `X-Gitlab-Token`. Compared in constant time; no
/// secret means no delivery verifies.
pub fn verify_signature(provider: ProviderName, secret: Option<&str>, headers: &HeaderMap, body: &[u8]) -> bool {
    let Some(secret) = secret.filter(|secret| !secret.trim().is_empty()) else {
        return false;
    };
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .filter(|value| !value.is_empty())
    };
    match provider {
        ProviderName::Github | ProviderName::Bitbucket => {
            let name = if provider == ProviderName::Github {
                "X-Hub-Signature-256"
            } else {
                "X-Hub-Signature"
            };
            let Some(signature) = header(name) else {
                return false;
            };
            let Ok(expected) = Hmac::new(HashAlgorithm::Sha256).sign_hex(body, secret) else {
                return false;
            };
            constant_time_equals(format!("sha256={expected}"), signature)
        }
        ProviderName::Gitlab => header("X-Gitlab-Token").is_some_and(|token| constant_time_equals(secret, token)),
    }
}

/// The event header of a delivery.
pub(crate) fn event_type(provider: ProviderName, headers: &HeaderMap) -> String {
    let name = match provider {
        ProviderName::Github => "X-GitHub-Event",
        ProviderName::Gitlab => "X-Gitlab-Event",
        ProviderName::Bitbucket => "X-Event-Key",
    };
    headers.get(name).map_or_else(
        || "unknown".to_owned(),
        |value| String::from_utf8_lossy(value.as_bytes()).into_owned(),
    )
}

/// The payload of a delivery: a JSON body, or a form's `payload` field holding JSON.
pub(crate) fn payload(headers: &HeaderMap, body: &[u8]) -> Value {
    let content_type = headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if content_type == "application/x-www-form-urlencoded" {
        let field = url::form_urlencoded::parse(body)
            .filter(|(key, _)| key == "payload")
            .last()
            .map(|(_, value)| value.into_owned());
        return match field.and_then(|field| serde_json::from_str::<Value>(&field).ok()) {
            Some(value @ (Value::Object(_) | Value::Array(_))) => value,
            _ => Value::Object(serde_json::Map::new()),
        };
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(value @ (Value::Object(_) | Value::Array(_))) => value,
        // PHP casts a decoded scalar to a one-item array.
        Ok(Value::Null) | Err(_) => Value::Object(serde_json::Map::new()),
        Ok(scalar) => Value::Array(vec![scalar]),
    }
}

/// `POST {git.webhooks.path}/{provider}`: verifies the delivery and dispatches
/// `WebhookReceived`, then `PushReceived` / `PullRequestEventReceived`. Answers 404 for an
/// unknown provider, 403 for a bad signature, `{"message":"ok"}` otherwise.
///
/// # Errors
///
/// When a listener fails.
pub async fn receive(Params(provider): Params<String>, request: Request) -> laravel::Result<Response> {
    use laravel::prelude::IntoResponse;
    let body: &[u8] = request.content().map_or(&[], |bytes| bytes.as_ref());
    let outcome = crate::actions::ReceiveWebhook::new(Arc::new(GitConfig::current()))
        .execute(&provider, request.headers(), body)
        .await?;
    Ok(match outcome {
        crate::actions::WebhookOutcome::UnknownProvider => {
            (StatusCode::NOT_FOUND, Json(json!({"message": "Unknown provider."}))).into_response()
        }
        crate::actions::WebhookOutcome::InvalidSignature => {
            (StatusCode::FORBIDDEN, Json(json!({"message": "Invalid signature."}))).into_response()
        }
        crate::actions::WebhookOutcome::Received(_) => Json(json!({"message": "ok"})).into_response(),
    })
}

/// Mounts the receiver at `{GIT_WEBHOOKS_PATH}/{provider}` on `route`, for a host that wraps it
/// in middleware of its own (with `GIT_WEBHOOKS_ENABLED=false`, so the provider doesn't mount
/// it too). Routes are collected before any request, so the path comes from `config`, the
/// section `with_routing` hands over:
///
/// ```ignore
/// .with_routing(|routing, config| {
///     let git = config.section::<GitConfig>().clone();
///     routing.routes(move |route| git_for_rust_laravel::webhooks::routes(route, &git));
/// })
/// ```
///
/// `routing.routes` mounts it at the path as given; `routing.api` would add the `/api` prefix.
/// Either way, [`Webhooks::register`] without a URL finds the receiver where it is mounted.
///
/// # Panics
///
/// When `GIT_WEBHOOKS_PATH` is slash-only: the receiver would sit at the site root, so the app
/// refuses to start (the PHP twin throws while loading its routes).
pub fn routes(route: &mut Router, config: &GitConfig) {
    let path = match config.webhook_path() {
        Ok(path) => path,
        Err(error) => panic!("{error}"),
    };
    route.post(&format!("/{path}/{{provider}}"), receive);
}

/// The webhooks of one repository (`Webhooks\Webhooks`).
#[derive(Clone, Debug)]
pub struct Webhooks {
    provider: Arc<dyn Provider>,
    path: String,
}

impl Webhooks {
    pub(crate) fn new(provider: Arc<dyn Provider>, path: &str) -> Self {
        Self {
            provider,
            path: path.to_owned(),
        }
    }

    /// Registers a webhook for `events`, once: an existing hook on the same URL with the same
    /// events is returned as is. Without `url`, the package's own receiver is used, which needs
    /// `GIT_WEBHOOKS_ENABLED` and the provider's webhook secret (pass that secret, or none).
    ///
    /// # Errors
    ///
    /// When a hook on the URL has other events, the receiver can't be derived or verify, or a
    /// request fails.
    pub async fn register(
        &self,
        url: Option<&str>,
        events: &[&str],
        secret: Option<&str>,
    ) -> Result<Webhook, GitError> {
        let config = self.provider.settings();
        let name = self.provider.provider_name();
        let configured = config
            .provider(name)
            .webhook_secret
            .as_ref()
            .map(|secret| secret.expose().to_owned())
            .filter(|secret| !secret.trim().is_empty());
        let secret = secret.map(str::to_owned).or_else(|| configured.clone());
        let url = if let Some(url) = url {
            url.to_owned()
        } else {
            let url = derived_url(&config, name)?;
            guard_verifiable(name, secret.as_deref(), configured.as_deref())?;
            url
        };
        let events: Vec<String> = events.iter().map(|event| (*event).to_owned()).collect();
        let wanted = self.provider.listed_webhook_events(&events);
        for existing in self.all().await? {
            if existing.url != url {
                continue;
            }
            if same_events(&existing.events, &wanted) {
                return Ok(existing);
            }
            return Err(GitError::invalid_argument(format!(
                "A webhook for [{url}] already exists (id [{}]) with the events [{}], not [{}]: delete it first, or register the events it has.",
                existing.id,
                existing.events.join(", "),
                wanted.join(", ")
            )));
        }
        let mut data = NewWebhook::new(url)?.events(events);
        if let Some(secret) = secret {
            data = data.secret(secret);
        }
        self.provider.create_webhook(&self.path, data).await
    }

    /// Every webhook of the repository.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn all(&self) -> Result<Vec<Webhook>, GitError> {
        self.provider.list_webhooks(&self.path).await
    }

    /// Deletes webhook `id`.
    ///
    /// # Errors
    ///
    /// When `id` isn't the provider's id shape or the request fails.
    pub async fn delete(&self, id: &str) -> Result<(), GitError> {
        let id = path_guard::webhook_id(self.provider.provider_name(), id)?;
        self.provider.delete_webhook(&self.path, id).await
    }

    /// Deletes every webhook pointing at `url`; `false` when there was none.
    ///
    /// # Errors
    ///
    /// When a request fails.
    pub async fn delete_by_url(&self, url: &str) -> Result<bool, GitError> {
        let mut deleted = false;
        for hook in self.all().await? {
            if hook.url == url {
                self.provider.delete_webhook(&self.path, &hook.id).await?;
                deleted = true;
            }
        }
        Ok(deleted)
    }

    /// Whether a webhook points at `url`.
    ///
    /// # Errors
    ///
    /// When the request fails.
    pub async fn registered(&self, url: &str) -> Result<bool, GitError> {
        Ok(self.all().await?.iter().any(|hook| hook.url == url))
    }
}

fn same_events(existing: &[String], wanted: &[String]) -> bool {
    let mut existing = crate::providers::unique(existing.iter().cloned());
    let mut wanted = wanted.to_vec();
    existing.sort();
    wanted.sort();
    existing == wanted
}

/// The receiver's URL: wherever its route is mounted (by the provider, or by the host through
/// [`routes`], with any prefix), as the PHP twin's `route('git.webhooks')`; else the configured
/// path when the provider mounts it.
fn derived_url(config: &GitConfig, provider: ProviderName) -> Result<String, GitError> {
    let cannot = || {
        GitError::invalid_argument(
            "Cannot derive the webhook URL: enable [git.webhooks.enabled] or pass an explicit $url.",
        )
    };
    if Context::current().is_none() {
        return Err(cannot());
    }
    if let Ok(url) = laravel::url::route(receive, provider.key()) {
        return Ok(url);
    }
    if !config.webhooks_enabled {
        return Err(cannot());
    }
    Ok(laravel::url::to(&format!(
        "/{}/{}",
        config.webhook_path()?,
        provider.key()
    )))
}

fn guard_verifiable(provider: ProviderName, secret: Option<&str>, configured: Option<&str>) -> Result<(), GitError> {
    let key = format!("git.providers.{}.webhook_secret", provider.key());
    let Some(configured) = configured else {
        return Err(GitError::invalid_argument(format!(
            "Cannot register the package's webhook route without a secret it can verify: set [{key}], or pass an explicit $url for a route you own."
        )));
    };
    if secret != Some(configured) {
        return Err(GitError::invalid_argument(format!(
            "The package's webhook route verifies deliveries against [{key}]: pass that secret (or none), or an explicit $url for a route you own."
        )));
    }
    Ok(())
}
