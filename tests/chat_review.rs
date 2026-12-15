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
