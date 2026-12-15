//! How a provider authenticates. No credential prints its secret: `Debug` and the
//! serialized form show `••••`.

use std::fmt;

use laravel::time::ZonedDateTime;
use package_toolkit_for_rust_laravel::config::Secret;
use serde::ser::SerializeMap;
use serde::{Serialize, Serializer};

use crate::data::InstallationTokenScope;
use crate::error::{CredentialsError, GitError};
use crate::support::{is_digits, iso8601};

const MASK: &str = "••••";

/// A credential for a provider.
#[derive(Clone, PartialEq)]
pub enum Credentials {
    /// A personal, project or app access token, sent as a bearer token.
    Token(Secret),
    /// A login and password (or app password).
    Password {
        /// The login.
        login: String,
        /// The password.
        password: Secret,
    },
    /// A private key.
    PrivateKey(Secret),
    /// A GitHub App, authenticating as the app itself (a JWT).
    GithubApp(GithubApp),
    /// A GitHub App installation (an installation token, minted and cached).
    GithubAppToken(GithubAppToken),
    /// An OAuth access token that refreshes itself.
    OauthToken(OauthToken),
}

impl Credentials {
    /// A token credential.
    pub fn token(token: impl Into<String>) -> Self {
        Self::Token(Secret::new(token))
    }

    /// A login-and-password credential.
    pub fn password(login: impl Into<String>, password: impl Into<String>) -> Self {
        Self::Password {
            login: login.into(),
            password: Secret::new(password),
        }
    }

    /// A private-key credential.
    pub fn private_key(key: impl Into<String>) -> Self {
        Self::PrivateKey(Secret::new(key))
    }

    /// The PHP class name of the credential kind (`Token`, `GithubAppToken`, …), as error
    /// messages name it.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Token(_) => "Token",
            Self::Password { .. } => "Password",
            Self::PrivateKey(_) => "PrivateKey",
            Self::GithubApp(_) => "GithubApp",
            Self::GithubAppToken(_) => "GithubAppToken",
            Self::OauthToken(_) => "OauthToken",
        }
    }

    /// The kind as a headline (`Github App Token`).
    pub fn name(&self) -> &'static str {
        match self {
            Self::Token(_) => "Token",
            Self::Password { .. } => "Password",
            Self::PrivateKey(_) => "Private Key",
            Self::GithubApp(_) => "Github App",
            Self::GithubAppToken(_) => "Github App Token",
            Self::OauthToken(_) => "Oauth Token",
        }
    }

    /// The static secret, when the credential carries one (`Token`, `PrivateKey`, the password).
    pub(crate) fn static_secret(&self) -> Option<&str> {
        match self {
            Self::Token(secret) | Self::PrivateKey(secret) => Some(secret.expose()),
            Self::Password { password, .. } => Some(password.expose()),
            _ => None,
        }
    }
}

impl From<GithubApp> for Credentials {
    fn from(app: GithubApp) -> Self {
        Self::GithubApp(app)
    }
}

impl From<GithubAppToken> for Credentials {
    fn from(token: GithubAppToken) -> Self {
        Self::GithubAppToken(token)
    }
}

impl From<OauthToken> for Credentials {
    fn from(token: OauthToken) -> Self {
        Self::OauthToken(token)
    }
}

impl fmt::Debug for Credentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Token(_) => formatter.write_str("Token(••••)"),
            Self::PrivateKey(_) => formatter.write_str("PrivateKey(••••)"),
            Self::Password { login, .. } => formatter
                .debug_struct("Password")
                .field("login", login)
                .field("password", &MASK)
                .finish(),
            Self::GithubApp(app) => app.fmt(formatter),
            Self::GithubAppToken(token) => token.fmt(formatter),
            Self::OauthToken(token) => token.fmt(formatter),
        }
    }
}

impl Serialize for Credentials {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Token(_) | Self::PrivateKey(_) => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("credentials", MASK)?;
                map.end()
            }
            Self::Password { login, .. } => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("login", login)?;
                map.serialize_entry("password", MASK)?;
                map.end()
            }
            Self::GithubApp(app) => app.serialize(serializer),
            Self::GithubAppToken(token) => token.serialize(serializer),
            Self::OauthToken(token) => token.serialize(serializer),
        }
    }
}

/// A GitHub App, authenticating as the app itself.
#[derive(Clone, PartialEq)]
pub struct GithubApp {
    /// The app id (digits).
    pub app_id: String,
    /// The PEM private key, or a path to it.
    pub private_key: Secret,
    /// The API base URL (GitHub Enterprise); `None`: the configured one.
    pub api_base_url: Option<String>,
}

impl GithubApp {
    /// The app, after checking its id is numeric.
    pub fn new(app_id: impl Into<String>, private_key: impl Into<String>) -> Result<Self, GitError> {
        let app_id = app_id.into();
        numeric_app_identifier("app id", &app_id)?;
        Ok(Self {
            app_id,
            private_key: Secret::new(private_key),
            api_base_url: None,
        })
    }

    /// The same app on another API base URL.
    #[must_use]
    pub fn api_base_url(mut self, url: impl Into<String>) -> Self {
        self.api_base_url = Some(url.into());
        self
    }
}

impl fmt::Debug for GithubApp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GithubApp")
            .field("app_id", &self.app_id)
            .field("private_key", &MASK)
            .field("api_base_url", &self.api_base_url)
            .finish()
    }
}

impl Serialize for GithubApp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(3))?;
        map.serialize_entry("appId", &self.app_id)?;
        map.serialize_entry("privateKey", MASK)?;
        map.serialize_entry("apiBaseUrl", &self.api_base_url)?;
        map.end()
    }
}

/// A GitHub App installation: its token is minted with the app's key and cached until it
/// expires.
#[derive(Clone, PartialEq)]
pub struct GithubAppToken {
    /// The app id (digits).
    pub app_id: String,
    /// The installation id (digits).
    pub installation_id: String,
    /// The PEM private key, or a path to it.
    pub private_key: Secret,
    /// The API base URL; `None`: the configured one.
    pub api_base_url: Option<String>,
    /// The repositories and permissions the token is narrowed to; `None`: installation-wide.
    pub scope: Option<InstallationTokenScope>,
}

impl GithubAppToken {
    /// The installation, after checking both ids are numeric.
    pub fn new(
        app_id: impl Into<String>,
        installation_id: impl Into<String>,
        private_key: impl Into<String>,
    ) -> Result<Self, GitError> {
        let app_id = app_id.into();
        let installation_id = installation_id.into();
        numeric_app_identifier("app id", &app_id)?;
        numeric_app_identifier("installation id", &installation_id)?;
        Ok(Self {
            app_id,
            installation_id,
            private_key: Secret::new(private_key),
            api_base_url: None,
            scope: None,
        })
    }

    /// The same installation on another API base URL.
    #[must_use]
    pub fn api_base_url(mut self, url: impl Into<String>) -> Self {
        self.api_base_url = Some(url.into());
        self
    }

    /// The same installation, narrowed to `scope` (`forScope`).
    #[must_use]
    pub fn for_scope(mut self, scope: InstallationTokenScope) -> Self {
        self.scope = Some(scope);
        self
    }
}

impl fmt::Debug for GithubAppToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GithubAppToken")
            .field("app_id", &self.app_id)
            .field("installation_id", &self.installation_id)
            .field("private_key", &MASK)
            .field("api_base_url", &self.api_base_url)
            .field("scope", &self.scope.as_ref().map(InstallationTokenScope::digest))
            .finish()
    }
}

impl Serialize for GithubAppToken {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(5))?;
        map.serialize_entry("appId", &self.app_id)?;
        map.serialize_entry("installationId", &self.installation_id)?;
        map.serialize_entry("privateKey", MASK)?;
        map.serialize_entry("apiBaseUrl", &self.api_base_url)?;
        map.serialize_entry("scope", &self.scope.as_ref().map(InstallationTokenScope::digest))?;
        map.end()
    }
}

/// An OAuth access token with the refresh token that renews it.
#[derive(Clone, PartialEq)]
pub struct OauthToken {
    /// The access token.
    pub access_token: Secret,
    /// The refresh token.
    pub refresh_token: Secret,
    /// The OAuth client id.
    pub client_id: String,
    /// The OAuth client secret.
    pub client_secret: Secret,
    /// The token endpoint.
    pub token_url: String,
    /// When the access token expires; `None`: unknown (refreshed on first use).
    pub expires_at: Option<ZonedDateTime>,
}

impl OauthToken {
    /// The token with an explicit client (`OauthToken::for`).
    pub fn new(
        access_token: impl Into<String>,
        refresh_token: impl Into<String>,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        token_url: impl Into<String>,
    ) -> Self {
        Self {
            access_token: Secret::new(access_token),
            refresh_token: Secret::new(refresh_token),
            client_id: client_id.into(),
            client_secret: Secret::new(client_secret),
            token_url: token_url.into(),
            expires_at: None,
        }
    }

    /// The token with the provider's configured OAuth client (`OauthToken::forProvider`):
    /// only the per-user half is passed.
    pub fn for_provider(
        provider: crate::enums::ProviderName,
        access_token: impl Into<String>,
        refresh_token: impl Into<String>,
    ) -> Result<Self, GitError> {
        Self::for_provider_in(&crate::GitConfig::current(), provider, access_token, refresh_token)
    }

    /// [`OauthToken::for_provider`] on explicit settings.
    pub fn for_provider_in(
        config: &crate::GitConfig,
        provider: crate::enums::ProviderName,
        access_token: impl Into<String>,
        refresh_token: impl Into<String>,
    ) -> Result<Self, GitError> {
        let settings = config.provider(provider);
        let missing = |key: &str| -> GitError {
            CredentialsError::MissingOauthConfig {
                provider: provider.key().to_owned(),
                key: key.to_owned(),
            }
            .into()
        };
        let filled = |value: Option<&str>| value.filter(|value| !value.trim().is_empty()).map(str::to_owned);
        let client_id = filled(settings.oauth_client_id.as_deref()).ok_or_else(|| missing("client_id"))?;
        let client_secret = filled(settings.oauth_client_secret.as_ref().map(Secret::expose))
            .ok_or_else(|| missing("client_secret"))?;
        let token_url = settings
            .resolved_oauth_token_url(provider)
            .ok_or_else(|| missing("token_url"))?;
        Ok(Self::new(
            access_token,
            refresh_token,
            client_id,
            client_secret,
            token_url,
        ))
    }

    /// The same token, expiring at `at`.
    #[must_use]
    pub fn expires_at(mut self, at: ZonedDateTime) -> Self {
        self.expires_at = Some(at);
        self
    }
}

impl fmt::Debug for OauthToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OauthToken")
            .field("client_id", &self.client_id)
            .field("access_token", &MASK)
            .field("refresh_token", &MASK)
            .field("client_secret", &MASK)
            .field("token_url", &self.token_url)
            .field("expires_at", &self.expires_at.as_ref().map(iso8601))
            .finish()
    }
}

impl Serialize for OauthToken {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(5))?;
        map.serialize_entry("clientId", &self.client_id)?;
        map.serialize_entry("accessToken", MASK)?;
        map.serialize_entry("refreshToken", MASK)?;
        map.serialize_entry("clientSecret", MASK)?;
        map.serialize_entry("expiresAt", &self.expires_at.as_ref().map(iso8601))?;
        map.end()
    }
}

fn numeric_app_identifier(label: &str, value: &str) -> Result<(), GitError> {
    if is_digits(value) {
        Ok(())
    } else {
        Err(CredentialsError::InvalidAppIdentifier {
            label: label.to_owned(),
            value: value.to_owned(),
        }
        .into())
    }
}
