//! The repositories and permissions a GitHub App installation token is narrowed to.

use serde_json::{Map, Value, json};

use crate::error::{CredentialsError, GitError};
use crate::support::{is_digits, php_json, sha256};

/// What an installation token may reach (`Dto\Input\InstallationTokenScope`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InstallationTokenScope {
    /// Repository ids (digits).
    pub repository_ids: Vec<String>,
    /// Repository names (`owner/name` is sent as `name`).
    pub repositories: Vec<String>,
    /// Permissions, such as `contents` → `read`, in the order given.
    pub permissions: Vec<(String, String)>,
    /// Whether the token deliberately reaches every repository of the installation.
    pub installation_wide: bool,
}

impl InstallationTokenScope {
    /// A scope, after checking every repository id is numeric.
    pub fn new(
        repository_ids: impl IntoIterator<Item = impl Into<String>>,
        repositories: impl IntoIterator<Item = impl Into<String>>,
        permissions: impl IntoIterator<Item = (impl Into<String>, impl Into<String>)>,
    ) -> Result<Self, GitError> {
        let scope = Self {
            repository_ids: repository_ids.into_iter().map(Into::into).collect(),
            repositories: repositories.into_iter().map(Into::into).collect(),
            permissions: permissions
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
            installation_wide: false,
        };
        scope.validate()?;
        Ok(scope)
    }

    /// A scope for these repositories with the running application's GitHub App permissions
    /// (`forRepositories`). Those are set in code only, as in the PHP twin (where they live in
    /// `config/git.php`): `ProviderSettings::app_permissions`.
    pub fn for_repositories(
        repository_ids: impl IntoIterator<Item = impl Into<String>>,
        repositories: impl IntoIterator<Item = impl Into<String>>,
    ) -> Result<Self, GitError> {
        Self::for_repositories_in(&crate::GitConfig::current(), repository_ids, repositories)
    }

    /// [`for_repositories`](Self::for_repositories) with the permissions of `config`, such as the
    /// one a `GitManager::with_config` override or `provider.settings()` holds.
    pub fn for_repositories_in(
        config: &crate::GitConfig,
        repository_ids: impl IntoIterator<Item = impl Into<String>>,
        repositories: impl IntoIterator<Item = impl Into<String>>,
    ) -> Result<Self, GitError> {
        Self::new(repository_ids, repositories, config.github.app_permissions.clone())
    }

    /// Installation-wide, `metadata: read` only.
    pub fn metadata_only() -> Self {
        Self {
            permissions: vec![("metadata".to_owned(), "read".to_owned())],
            installation_wide: true,
            ..Self::default()
        }
    }

    /// Installation-wide, `administration: write` only.
    pub fn administration_only() -> Self {
        Self {
            permissions: vec![("administration".to_owned(), "write".to_owned())],
            installation_wide: true,
            ..Self::default()
        }
    }

    /// Checks every repository id is numeric.
    pub fn validate(&self) -> Result<(), GitError> {
        match self.repository_ids.iter().find(|id| !is_digits(id)) {
            Some(id) => Err(CredentialsError::InvalidRepositorySelector { id: id.clone() }.into()),
            None => Ok(()),
        }
    }

    /// Whether it names no repository and isn't deliberately installation-wide.
    pub fn is_empty(&self) -> bool {
        self.repository_ids.is_empty() && self.repositories.is_empty() && !self.installation_wide
    }

    /// The body of the access-token request; `[]` (PHP's empty array) when the scope names
    /// nothing.
    pub fn to_payload(&self) -> Value {
        let mut payload = Map::new();
        if !self.repository_ids.is_empty() {
            payload.insert(
                "repository_ids".to_owned(),
                Value::Array(self.ids().into_iter().map(Value::from).collect()),
            );
        }
        if !self.repositories.is_empty() {
            let names = self
                .repositories
                .iter()
                .map(|repository| Value::from(repository.rsplit('/').next().unwrap_or(repository)))
                .collect();
            payload.insert("repositories".to_owned(), Value::Array(names));
        }
        if !self.permissions.is_empty() {
            payload.insert("permissions".to_owned(), Value::Object(self.permission_map()));
        }
        if payload.is_empty() {
            return Value::Array(Vec::new());
        }
        Value::Object(payload)
    }

    /// The PHP-identical digest that keys the token cache.
    pub fn digest(&self) -> String {
        let mut ids = self.ids();
        ids.sort_unstable();
        let mut names = self.repositories.clone();
        names.sort();
        let mut permissions = self.permissions.clone();
        permissions.sort_by(|left, right| left.0.cmp(&right.0));
        let permissions = if permissions.is_empty() {
            json!([])
        } else {
            Value::Object(
                permissions
                    .into_iter()
                    .map(|(key, value)| (key, Value::from(value)))
                    .collect(),
            )
        };
        sha256(php_json(&json!([ids, names, permissions, self.installation_wide])))
    }

    fn ids(&self) -> Vec<i64> {
        self.repository_ids
            .iter()
            .map(|id| id.parse().unwrap_or(i64::MAX))
            .collect()
    }

    fn permission_map(&self) -> Map<String, Value> {
        self.permissions
            .iter()
            .map(|(key, value)| (key.clone(), Value::from(value.as_str())))
            .collect()
    }
}
