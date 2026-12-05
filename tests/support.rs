//! `support.json`: token scopes, cache keys, rate-limit headers, the provider matrix, the
//! GitHub App JWT and the masked credentials, as the PHP twin pins them.

mod common;

use std::fmt::Write as _;

use enums_for_rust_laravel::Helpers as _;
use git_for_rust_laravel::data::{Credentials, GithubApp, GithubAppToken, InstallationTokenScope, OauthToken};
use git_for_rust_laravel::enums::{Feature, ProviderName};
use git_for_rust_laravel::{GitApi, GitManager, GithubAppJwt, conditional_cache_key, rate_limit_status};
use http::{HeaderMap, HeaderName, HeaderValue};
use laravel::testing::prelude::*;
use serde_json::{Map, Value, json};

fn support() -> Value {
    common::golden("support.json")
}

/// PHP's `json_encode`: `\/` and `\uXXXX`.
fn php_json(value: &Value) -> String {
    let mut out = String::new();
    for character in value.to_string().chars() {
        match character {
            '/' => out.push_str("\\/"),
            ascii if ascii.is_ascii() => out.push(ascii),
            other => {
                let mut units = [0_u16; 2];
                for unit in other.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
        }
    }
    out
}

fn pairs(pairs: &[(String, String)]) -> Value {
    if pairs.is_empty() {
        return json!([]);
    }
    Value::Object(pairs.iter().map(|(key, value)| (key.clone(), json!(value))).collect())
}

fn scope_json(scope: &InstallationTokenScope) -> Value {
    json!({
        "repositoryIds": scope.repository_ids,
        "repositories": scope.repositories,
        "permissions": pairs(&scope.permissions),
        "installationWide": scope.installation_wide,
        "payload": php_json(&scope.to_payload()),
        "digest": scope.digest(),
        "isEmpty": scope.is_empty(),
    })
}

#[test]
fn token_scopes_digest_as_php() -> Result<(), git_for_rust_laravel::GitError> {
    let permissions = [("pull_requests", "write"), ("contents", "write"), ("metadata", "read")];
    let scopes = [
        InstallationTokenScope::default(),
        InstallationTokenScope::new(
            ["10", "2"],
            ["acme/web", "zeta", "a/b/c"],
            [("contents", "read"), ("actions", "write")],
        )?,
        InstallationTokenScope::new(Vec::<String>::new(), ["acme/ü-repo"], permissions)?,
        InstallationTokenScope::metadata_only(),
        InstallationTokenScope::administration_only(),
        InstallationTokenScope::new(Vec::<String>::new(), Vec::<String>::new(), [("metadata", "read")])?,
    ];
    let actual: Vec<Value> = scopes.iter().map(scope_json).collect();
    assert_eq!(Value::Array(actual), support()["scopes"]);
    Ok(())
}

#[test]
fn conditional_cache_keys_hash_as_php() {
    let keys = &support()["keys"];
    assert_eq!(
        conditional_cache_key(ProviderName::Github, "/user?", "test-token"),
        keys["conditional"]
    );
    assert_eq!(
        conditional_cache_key(
            ProviderName::Github,
            "/repos/o/r/commits?sha=main&page=1&per_page=30",
            ""
        ),
        keys["conditional_anonymous"]
    );
}

#[test]
fn rate_limit_headers_read_as_php() {
    for case in support()["rate_limit_statuses"].as_array().into_iter().flatten() {
        let mut headers = HeaderMap::new();
        for (name, value) in case["headers"].as_object().into_iter().flatten() {
            if let (Ok(name), Ok(value)) = (
                HeaderName::try_from(name.as_str()),
                HeaderValue::from_str(value.as_str().unwrap_or_default()),
            ) {
                headers.insert(name, value);
            }
        }
        let status = serde_json::to_value(rate_limit_status(&headers)).unwrap_or(Value::Null);
        assert_eq!(status, case["status"], "{case}");
    }
}

// The test macro runs async tests only.
#[allow(clippy::unused_async)]
#[laravel::test(app = common::create)]
async fn the_provider_matrix_matches_php(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let manager = GitManager::new();
    let mut providers = Map::new();
    for name in ProviderName::ALL {
        let provider = manager.provider(name, None)?;
        let capabilities: Map<String, Value> = manager
            .capabilities(name)
            .into_iter()
            .map(|(feature, supported)| (feature.as_str().to_owned(), Value::Bool(supported)))
            .collect();
        providers.insert(
            name.key().to_owned(),
            json!({
                "label": name.label(),
                "apiBaseUrl": name.api_base_url(),
                "features": provider.features().iter().map(|feature| feature.as_str()).collect::<Vec<_>>(),
                "authenticationMethods": provider.authentication_methods(),
                "capabilities": capabilities,
            }),
        );
    }
    assert_eq!(Value::Object(providers), support()["providers"]);

    let descriptions: Map<String, Value> = Feature::CASES
        .iter()
        .map(|feature| (feature.as_str().to_owned(), json!(feature.description())))
        .collect();
    assert_eq!(Value::Object(descriptions), support()["feature_descriptions"]);
    Ok(())
}

fn base64url(segment: &str) -> Vec<u8> {
    let mut bits = 0_u32;
    let mut count = 0;
    let mut out = Vec::new();
    for byte in segment.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => continue,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push(u8::try_from((bits >> count) & 0xff).unwrap_or_default());
        }
    }
    out
}

#[laravel::test(app = common::create)]
async fn the_app_jwt_has_php_shape(app: Application) -> laravel::Result<()> {
    app.travel_to(common::contract_now());
    let before = common::contract_now().as_second();
    let jwt = GithubAppJwt::new("11", &common::app_key()).issue().await?;
    let segments: Vec<&str> = jwt.split('.').collect();
    assert_eq!(segments.len(), 3);
    let header = String::from_utf8(base64url(segments[0]))?;
    let claims: Map<String, Value> = serde_json::from_slice(&base64url(segments[1]))?;
    let shape = json!({
        "header": header,
        "claimOrder": claims.keys().collect::<Vec<_>>(),
        "iatOffset": claims["iat"].as_i64().unwrap_or_default() - before,
        "expOffset": claims["exp"].as_i64().unwrap_or_default() - before,
        "iss": claims["iss"],
    });
    assert_eq!(shape, support()["jwt"]);
    Ok(())
}

#[test]
fn credentials_render_masked_as_php() -> Result<(), Box<dyn std::error::Error>> {
    let key = common::app_key();
    let expires: laravel::time::Timestamp = "2030-01-01T00:00:00Z".parse()?;
    let credentials = [
        Credentials::GithubApp(GithubApp::new("11", key.clone())?),
        Credentials::GithubAppToken(
            GithubAppToken::new("11", "22", key.clone())?.for_scope(InstallationTokenScope::metadata_only()),
        ),
        Credentials::OauthToken(
            OauthToken::new("a", "r", "c", "s", "https://x")
                .expires_at(expires.to_zoned_datetime(laravel::time::tz::TimeZone::UTC)),
        ),
        Credentials::password("me", "pw"),
        Credentials::token("t"),
    ];
    let rendered: Vec<Value> = credentials
        .iter()
        .map(|credentials| serde_json::to_value(credentials).unwrap_or(Value::Null))
        .collect();
    assert_eq!(Value::Array(rendered), support()["credentials"]);
    for credentials in &credentials {
        let shown = format!("{credentials:?}");
        assert!(
            !shown.contains("PRIVATE KEY") && !shown.contains("\"pw\"") && !shown.contains("\"s\""),
            "{shown}"
        );
    }
    Ok(())
}
