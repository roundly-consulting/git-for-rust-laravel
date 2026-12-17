# Changelog

All notable changes to `git-for-rust-laravel` are documented in this file. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## 0.2.0 - 2026-12-17

### Changed

- Builds on Laravel Rust 0.4 (`laravel-rust = "0.4"`) and the 0.2 roundly crates.

## 0.1.0 - 2026-12-16

### Added

- The Laravel Rust twin of `git-for-laravel` 2.0: one API for GitHub, GitLab and Bitbucket
  (repositories, branches, commits, pull requests and reviews, issues, tags, releases, files,
  compare, contributors, languages, activity, search, GitHub Actions workflows, webhooks).
- Writes through typed input structs, lazy page streams, commit and workflow-run queries, batches.
- Token, password, GitHub App (JWT + installation tokens, scoped), and OAuth credentials with
  refresh and the `OauthTokenRefreshed` event.
- Conditional requests (`ETag`), client-side rate limits, bounded answers and request timeouts.
- The webhook receiver (`POST {GIT_WEBHOOKS_PATH}/{provider}`), constant-time signature checks,
  typed payload mapping and the `WebhookReceived`, `PushReceived` and `PullRequestEventReceived`
  events; registration helpers per repository.
- `git:repos`, `git:commits`, `git:webhook` and `git:rate-limit` commands.
- `GitFake` with seeded providers and `assert_*` methods.
- Byte-identical wire format with the PHP twin, pinned by its contract goldens.

### Changed

- Builds on Laravel Rust 0.3 (`laravel-rust = "0.3"`).

### Fixed

- `Webhooks::register` and `git:webhook` without a URL now find a receiver the host mounted with
  `webhooks::routes` (with any prefix, `GIT_WEBHOOKS_ENABLED=false`) instead of always failing, and
  the doc example mounts it with `routing.routes` (`routing.api` adds `/api`). `webhooks::routes`
  refuses a slash-only `GIT_WEBHOOKS_PATH` instead of mounting the default path. Rust-only: the PHP
  twin has no host-mounted receiver.
- The OAuth token endpoint now defaults to the configured forge's web host (GitLab
  `{web}/oauth/token`, GitHub Enterprise `{web}/login/oauth/access_token`), so a self-hosted
  forge's refresh no longer posts its client secret and refresh token to gitlab.com or github.com.
  `ProviderSettings::oauth_token_url` stays `None` unless `{P}_OAUTH_TOKEN_URL` sets it, and
  `ProviderSettings::resolved_oauth_token_url` gives the endpoint. Same in the PHP twin.
- The bearer token is now read for each attempt, after any rate-limit wait or retry backoff
  (batches too), so a cached installation or OAuth token that expires meanwhile is renewed instead
  of coming back as a 401 "reconnect required". Same in the PHP twin.
- An OAuth refresh now runs to the end in its own task when its caller is cancelled, so a rotated
  refresh token is still cached and announced with `OauthTokenRefreshed`, and the refresh lock is
  released. Rust-only: a PHP request isn't cancelled midway.
- `GitFake`: created webhooks get an id of the provider's shape (`1`, Bitbucket's `{uuid}`), so
  `Webhooks::delete` takes it; `delete_webhook` checks ids as the drivers do; `create_tag` answers
  a commit sha (a full-sha ref, the seeded branch head, the seeded commit, or a stand-in) instead
  of the ref's name. Same in the PHP twin.
- `resolved_oauth_token_url` treats the public forge's endpoint as unset, as the PHP twin does for
  its published configs.
