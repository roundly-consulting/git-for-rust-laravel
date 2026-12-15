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
    app.post(&path_of(&hook.url))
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
    app.post(&path_of(&hook.url))
        .header("X-Gitlab-Token", "s")
        .header("X-Gitlab-Event", "Push Hook")
        .body("{}")
        .await
        .assert_ok();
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

// 8: the developer's own forge credentials never reach the test app.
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
