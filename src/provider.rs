use std::sync::Arc;

use http_client_rate_limits_for_rust_laravel::RateLimitsApi;
use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;

use crate::{GitApi, GitConfig, GitManager};

/// Registers the package: its config, API, commands and (when `GIT_WEBHOOKS_ENABLED`) the
/// webhook receiver at `POST {GIT_WEBHOOKS_PATH}/{provider}`.
///
/// Booting fails when `GIT_WEBHOOKS_ENABLED` is on and `GIT_WEBHOOKS_PATH` holds only slashes,
/// or when any provider paces its requests (`{P}_RATELIMIT_ENABLED`, on by default as in the PHP
/// twin) without `HttpClientRateLimitsServiceProvider`.
#[derive(Debug, Clone, Copy, Default)]
pub struct GitServiceProvider;

impl ServiceProvider for GitServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        package_toolkit_for_rust_laravel::configure(config, env);
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.instance_as(Arc::new(GitManager::new()) as Arc<dyn GitApi>);
        app.discover(env!("CARGO_CRATE_NAME"));
        let config = app.config().section::<GitConfig>().clone();
        // A slash-only path would mount the receiver at the site root: it isn't mounted, and
        // `boot` stops the app, as the PHP twin throws while loading its routes.
        if config.webhooks_enabled
            && let Ok(path) = config.webhook_path()
        {
            let uri = format!("/{path}/{{provider}}");
            // Stateless, like PHP's `api` group (which adds no prefix there): no session, no CSRF.
            app.routing().routes(move |route| {
                route.post(&uri, crate::webhooks::receive);
            });
        }
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        let config = app.config().section::<GitConfig>();
        if config.webhooks_enabled {
            config
                .webhook_path()
                .map_err(|error| laravel::Error::msg(error.to_string()))?;
        }
        let paced = [&config.github, &config.gitlab, &config.bitbucket]
            .iter()
            .any(|settings| settings.rate_limit_enabled);
        if paced && app.resolve::<dyn RateLimitsApi>().await.is_err() {
            return Err(laravel::Error::msg(
                "git rate limits need HttpClientRateLimitsServiceProvider: register it, or turn the limits off \
                 (GITHUB_RATELIMIT_ENABLED, GITLAB_RATELIMIT_ENABLED, BITBUCKET_RATELIMIT_ENABLED=false)",
            ));
        }
        Ok(())
    }
}
