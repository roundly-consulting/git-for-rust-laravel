//! Regressions from the claude.ai chat review (2026-12-15).

mod common;

use std::sync::Arc;
use std::time::Duration;

use git_for_rust_laravel::data::{Branch, Credentials, NewTag, OauthToken};
use git_for_rust_laravel::enums::ProviderName;
use git_for_rust_laravel::events::OauthTokenRefreshed;
use git_for_rust_laravel::{GitApi, GitConfig, GitFake, Provider as _, git};
use laravel::event;
use laravel::http::client::{self, Request};
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

fn swapped(app: &Application) -> GitFake {
    let fake = GitFake::new();
    app.swap_as(Arc::new(fake.clone()) as Arc<dyn GitApi>);
    fake
}

fn host_mounted_with(api: bool) -> Application {
    common::configure()
        .with_envs([("GIT_WEBHOOKS_PATH", "hooks/git"), ("GITLAB_WEBHOOK_SECRET", "s")])
        .with_routing(move |routing, config| {
            let config = config.section::<GitConfig>().clone();
            if api {
                routing.api(move |route| git_for_rust_laravel::webhooks::routes(route, &config));
            } else {
                routing.routes(move |route| git_for_rust_laravel::webhooks::routes(route, &config));
            }
        })
        .create()
}

fn host_mounted() -> Application {
    host_mounted_with(false)
}

fn host_mounted_under_api() -> Application {
    host_mounted_with(true)
}

fn path_of(url: &str) -> String {
    url::Url::parse(url).map_or_else(|_| url.to_owned(), |url| url.path().to_owned())
}

// 1: a receiver the host mounts (webhooks off) still gives `register(None, ..)` its URL.
#[laravel::test(app = host_mounted)]
async fn f1_a_host_mounted_receiver_derives_the_webhook_url(app: Application) -> laravel::Result<()> {
    let _fake = swapped(&app);
    let hook = git()
        .await?
        .gitlab(Some(Credentials::token("t")))?
        .repo("g/p")?
        .webhooks()
        .register(None, &["push"], None)
        .await?;
    assert_eq!(path_of(&hook.url), "/hooks/git/gitlab");
    app.post(path_of(&hook.url))
        .header("X-Gitlab-Token", "s")
        .header("X-Gitlab-Event", "Push Hook")
        .body("{}")
        .await
        .assert_ok();
    Ok(())
}

#[laravel::test(app = host_mounted_under_api)]
async fn f1_a_receiver_mounted_under_the_api_group_derives_its_prefixed_url(app: Application) -> laravel::Result<()> {
    let _fake = swapped(&app);
    let hook = git()
        .await?
        .gitlab(Some(Credentials::token("t")))?
        .repo("g/p")?
        .webhooks()
        .register(None, &["push"], None)
        .await?;
    assert_eq!(path_of(&hook.url), "/api/hooks/git/gitlab");
    app.post(path_of(&hook.url))
        .header("X-Gitlab-Token", "s")
        .header("X-Gitlab-Event", "Push Hook")
        .body("{}")
        .await
        .assert_ok();
    Ok(())
}

// 2: a self-hosted forge's OAuth refresh never posts its secrets to the public host.
// The test app has to be running; nothing here awaits.
#[allow(clippy::unused_async)]
#[laravel::test(app = common::create)]
async fn f2_a_self_hosted_forge_derives_its_own_oauth_token_url(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let mut config = GitConfig::current();
    for (provider, url) in [
        (ProviderName::Gitlab, "https://git.acme.test"),
        (ProviderName::Github, "https://ghe.acme.test/api/v3"),
    ] {
        let settings = config.provider_mut(provider);
        settings.url = Some(url.to_owned());
        settings.oauth_client_id = Some("client".to_owned());
        settings.oauth_client_secret = Some(package_toolkit_for_rust_laravel::config::Secret::new("secret"));
    }
    let gitlab = OauthToken::for_provider_in(&config, ProviderName::Gitlab, "a", "r")?;
    assert_eq!(gitlab.token_url, "https://git.acme.test/oauth/token");
    let github = OauthToken::for_provider_in(&config, ProviderName::Github, "a", "r")?;
    assert_eq!(github.token_url, "https://ghe.acme.test/login/oauth/access_token");

    // The public default, as the PHP twin's published config carries it, counts as unset.
    config.gitlab.oauth_token_url = Some("https://gitlab.com/oauth/token".to_owned());
    let public = OauthToken::for_provider_in(&config, ProviderName::Gitlab, "a", "r")?;
    assert_eq!(public.token_url, "https://git.acme.test/oauth/token");

    config.gitlab.oauth_token_url = Some("https://sso.acme.test/token".to_owned());
    let explicit = OauthToken::for_provider_in(&config, ProviderName::Gitlab, "a", "r")?;
    assert_eq!(explicit.token_url, "https://sso.acme.test/token");
    Ok(())
}

fn self_hosted_gitlab() -> Application {
    common::create_with(&[
        ("GITLAB_API_URL", "https://git.acme.test"),
        ("GITLAB_OAUTH_CLIENT_ID", "client"),
        ("GITLAB_OAUTH_CLIENT_SECRET", "secret"),
    ])
}

// The test app has to be running; nothing here awaits.
#[allow(clippy::unused_async)]
#[laravel::test(app = self_hosted_gitlab)]
async fn f2_the_env_configured_self_hosted_token_url_is_on_that_host(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let token = OauthToken::for_provider(ProviderName::Gitlab, "a", "r")?;
    assert_eq!(token.token_url, "https://git.acme.test/oauth/token");
    Ok(())
}

// The test app has to be running; nothing here awaits.
#[allow(clippy::unused_async)]
#[laravel::test(app = common::create)]
async fn f2_the_public_forges_keep_their_token_urls(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let mut config = GitConfig::current();
    for provider in [ProviderName::Github, ProviderName::Gitlab] {
        let settings = config.provider_mut(provider);
        settings.oauth_client_id = Some("client".to_owned());
        settings.oauth_client_secret = Some(package_toolkit_for_rust_laravel::config::Secret::new("secret"));
    }
    assert_eq!(
        OauthToken::for_provider_in(&config, ProviderName::Github, "a", "r")?.token_url,
        "https://github.com/login/oauth/access_token"
    );
    assert_eq!(
        OauthToken::for_provider_in(&config, ProviderName::Gitlab, "a", "r")?.token_url,
        "https://gitlab.com/oauth/token"
    );
    Ok(())
}

// 3: the bearer token is read per attempt, after the wait, so one that expired meanwhile is renewed.
fn retrying_gitlab() -> Application {
    common::create_with(&[("GITLAB_RETRY_TIMES", "2"), ("GITLAB_RETRY_BACKOFF", "600")])
}

#[laravel::test(app = retrying_gitlab)]
async fn f3_a_token_that_expires_during_the_backoff_is_renewed(app: Application) -> laravel::Result<()> {
    let http = client::fake()
        .with(
            "oauth.test/*",
            json!({"access_token": "fresh", "expires_in": 3600, "refresh_token": "r2"}),
        )
        .with(
            "gitlab.com/*",
            client::sequence()
                .push(500)
                .push(client::response().json(json!({"Rust": 1}))),
        )
        .prevent_stray_requests();
    let expires = laravel::now()
        .checked_add(61.seconds())
        .unwrap_or_else(|error| panic!("{error}"));
    let credentials = Credentials::OauthToken(
        OauthToken::new("old", "r1", "client", "secret", "https://oauth.test/token").expires_at(expires),
    );
    let gitlab = git().await?.gitlab(Some(credentials))?;
    let repo = gitlab.repo("g/p")?;
    let (languages, ()) = tokio::join!(repo.languages(), async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        app.travel(120.seconds());
    });
    languages?;
    let tokens: Vec<String> = http
        .sent()
        .iter()
        .filter(|request: &&Request| request.url().contains("gitlab.com"))
        .map(|request| request.header("Authorization").unwrap_or_default().to_owned())
        .collect();
    assert_eq!(tokens, vec!["Bearer old".to_owned(), "Bearer fresh".to_owned()]);
    Ok(())
}

// 4: a caller that gives up mid-refresh doesn't lose the rotated refresh token.
#[laravel::test(app = common::create)]
async fn f4_a_cancelled_caller_still_stores_the_rotated_token(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let events = event::fake().only::<OauthTokenRefreshed>();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let server = tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let mut buffer = vec![0_u8; 4096];
        let _ = socket.read(&mut buffer).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let body = r#"{"access_token":"fresh","expires_in":3600,"refresh_token":"rotated"}"#;
        let answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = socket.write_all(answer.as_bytes()).await;
        let _ = socket.shutdown().await;
    });
    let credentials = Credentials::OauthToken(OauthToken::new(
        "",
        "refresh-1",
        "client",
        "secret",
        format!("http://127.0.0.1:{port}/token"),
    ));
    let gitlab = git().await?.gitlab(Some(credentials))?;
    let repo = gitlab.repo("g/p")?;
    let cancelled = tokio::time::timeout(Duration::from_millis(100), repo.languages()).await;
    assert!(cancelled.is_err(), "the caller should have been cut off");
    let _ = tokio::time::timeout(Duration::from_secs(5), server).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    events.assert_dispatched::<OauthTokenRefreshed>();

    let http = client::fake()
        .with("gitlab.com/*", json!({"Rust": 1}))
        .prevent_stray_requests();
    repo.languages().await?;
    let sent: Vec<String> = http
        .sent()
        .iter()
        .map(|request: &Request| {
            format!(
                "{} {}",
                request.url(),
                request.header("Authorization").unwrap_or_default()
            )
        })
        .collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].ends_with("Bearer fresh"), "{sent:?}");
    Ok(())
}

// 5: a slash-only path refuses to mount instead of falling back to the default.
#[test]
fn f5_a_slash_only_path_refuses_to_mount() {
    let built = std::panic::catch_unwind(|| {
        common::configure()
            .with_envs([("GIT_WEBHOOKS_PATH", "/")])
            .with_routing(|routing, config| {
                let config = config.section::<GitConfig>().clone();
                routing.routes(move |route| git_for_rust_laravel::webhooks::routes(route, &config));
            })
            .create()
    });
    let Err(panic) = built else {
        panic!("the receiver mounted at the default path");
    };
    let message = panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_owned()))
        .unwrap_or_default();
    assert!(message.contains("[git.webhooks.path]"), "{message}");
}

// 6: fake webhook ids have the provider's shape, and the fake checks ids like the drivers.
#[laravel::test(app = common::create)]
async fn f6_a_fake_webhook_can_be_deleted_by_its_id(app: Application) -> laravel::Result<()> {
    let fake = swapped(&app);
    for (name, event) in [
        (ProviderName::Github, "push"),
        (ProviderName::Gitlab, "push"),
        (ProviderName::Bitbucket, "repo:push"),
    ] {
        let provider = git().await?.provider(name, Some(Credentials::token("t")))?;
        let webhooks = provider.repo("o/r")?.webhooks();
        let hook = webhooks.register(Some("https://example.com/h"), &[event], None).await?;
        webhooks.delete(&hook.id).await?;
        let refused = fake.fake_for(name).delete_webhook("o/r", "abc").await;
        assert!(refused.is_err(), "{name:?} accepted the webhook id `abc`");
    }
    Ok(())
}

// 7: a fake tag points at a commit sha, never at the ref's name.
#[laravel::test(app = common::create)]
async fn f7_a_fake_tag_resolves_its_ref_to_a_sha(app: Application) -> laravel::Result<()> {
    let fake = swapped(&app);
    let github = fake.fake_for(ProviderName::Github);
    github.authenticate(Credentials::token("t"))?;
    let tag = github.create_tag("o/r", NewTag::new("v1", "main")?).await?;
    let sha = tag.sha.unwrap_or_default();
    assert!(
        sha.len() == 40 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "{sha}"
    );

    let head = "a".repeat(40);
    github.seed_branch(Branch {
        provider: ProviderName::Github,
        name: "main".to_owned(),
        sha: head.clone(),
        raw: Value::Null,
    });
    let tag = github.create_tag("o/r", NewTag::new("v2", "main")?).await?;
    assert_eq!(tag.sha.as_deref(), Some(head.as_str()));

    let full = "b".repeat(40);
    let tag = github.create_tag("o/r", NewTag::new("v3", full.clone())?).await?;
    assert_eq!(tag.sha.as_deref(), Some(full.as_str()));
    Ok(())
}

// 8: the developer's own forge credentials never reach the test app.
// The test app has to be running; nothing here awaits.
#[allow(clippy::unused_async)]
#[laravel::test(app = common::create)]
async fn f8_the_test_app_has_no_credentials_from_the_shell(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let config = GitConfig::current();
    for name in ProviderName::ALL {
        let settings = config.provider(name);
        assert!(settings.token.is_none(), "{name:?} token");
        assert!(settings.webhook_secret.is_none(), "{name:?} webhook secret");
        assert!(settings.oauth_client_id.is_none(), "{name:?} oauth client id");
        assert!(settings.oauth_client_secret.is_none(), "{name:?} oauth client secret");
        assert!(settings.app_id.is_none(), "{name:?} app id");
        assert!(settings.app_installation_id.is_none(), "{name:?} installation id");
        assert!(settings.app_private_key.is_none(), "{name:?} private key");
    }
    Ok(())
}
