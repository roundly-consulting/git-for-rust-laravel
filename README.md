<!-- roundly-hero:start -->
<p align="center">
  <a href="https://roundly-consulting.com/open-source/docs/git-for-rust-laravel?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=git-for-rust-laravel">
    <img src="https://raw.githubusercontent.com/roundly-consulting/git-for-rust-laravel/main/art/hero.png" alt="Git for Rust Laravel — Roundly open source" width="100%">
  </a>
</p>
<!-- roundly-hero:end -->

<!-- roundly-badges:start -->
<p align="center">
  <a href="https://crates.io/crates/git-for-rust-laravel"><img src="https://img.shields.io/crates/v/git-for-rust-laravel?style=flat-square&label=release" alt="Latest release"></a>
  <a href="https://docs.rs/git-for-rust-laravel"><img src="https://img.shields.io/docsrs/git-for-rust-laravel?style=flat-square&label=docs.rs" alt="docs.rs"></a>
  <a href="https://github.com/roundly-consulting/git-for-rust-laravel/actions/workflows/run-tests.yml"><img src="https://img.shields.io/github/actions/workflow/status/roundly-consulting/git-for-rust-laravel/run-tests.yml?branch=main&style=flat-square&label=tests" alt="Tests"></a>
  <a href="https://github.com/roundly-consulting/git-for-rust-laravel/actions/workflows/lint.yml"><img src="https://img.shields.io/github/actions/workflow/status/roundly-consulting/git-for-rust-laravel/lint.yml?branch=main&style=flat-square&label=lint" alt="Lint"></a>
  <a href="https://donate.stripe.com/dRmeVe8FX5PF1Qd9pXcEw00"><img src="https://img.shields.io/badge/donate-support%20our%20open%20source-F24E29?style=flat-square&logo=stripe&logoColor=white" alt="Donate"></a>
  <a href="https://www.patreon.com/cw/roundly"><img src="https://img.shields.io/badge/patreon-become%20a%20patron-F96854?style=flat-square&logo=patreon&logoColor=white" alt="Patreon"></a>
  <a href="https://roundly-consulting.com/support-us?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=git-for-rust-laravel#crypto"><img src="https://img.shields.io/badge/crypto-BTC%20%C2%B7%20ETH%20%C2%B7%20BNB%20%C2%B7%20SOL-F7931A?style=flat-square&logo=bitcoin&logoColor=white" alt="Crypto"></a>
</p>
<!-- roundly-badges:end -->

# Git for Rust Laravel

One Laravel Rust API for GitHub, GitLab and Bitbucket: page through repositories and commits,
read pull requests, issues, releases and files, open and merge pull requests, receive signed
webhooks as typed events, and authenticate with tokens, GitHub Apps or OAuth — every answer a
typed, provider-agnostic struct.

## Installation

Requires Rust 1.99 and Laravel Rust 0.3.

```bash
cargo add git-for-rust-laravel
cargo add http-client-rate-limits-for-rust-laravel
```

The crate's `sqlite`, `postgres` and `mysql` features are for standalone builds, tests and docs.rs
only: the host's own `laravel-rust` driver feature (`database-sqlite`, `database-postgres` or
`database-mysql`) completes the build.

Register `GitServiceProvider` with `HttpClientRateLimitsServiceProvider` (requests are paced by
default), and set `GITHUB_TOKEN` (or `GITLAB_TOKEN`, `BITBUCKET_TOKEN`):

```rust
Application::configure().with_providers(|providers| {
    providers.add(http_client_rate_limits_for_rust_laravel::HttpClientRateLimitsServiceProvider);
    providers.add(git_for_rust_laravel::GitServiceProvider);
});
```

## Usage

Pick a forge and scope it to one repository:

```rust
use futures_util::TryStreamExt as _;
use git_for_rust_laravel::data::{NewBranch, NewFile, NewPullRequest};
use git_for_rust_laravel::enums::MergeMethod;
use git_for_rust_laravel::git;

let repo = git().await?.github(None)?.repo("acme/app")?; // also gitlab(), bitbucket()

repo.get().await?.default_branch;                      // "main"
repo.pull_requests("open", 30).await?;                 // Page<PullRequest>
repo.contents("Cargo.toml", None).await?.text();       // the decoded file

let mut commits = repo.commits()?.branch("main").lazy(); // streams across every page
while let Some(commit) = commits.try_next().await? {
    println!("{}", commit.sha);
}

// Writes take typed input structs:
repo.create_branch(NewBranch::new("feature/ci", "main")?).await?;
repo.create_file(NewFile::new("ci.yml", yaml, "Add CI", "feature/ci")?).await?;
let pr = repo.create_pull_request(NewPullRequest::new("Add CI", "feature/ci", "main")?).await?;
repo.pull_request(pr.number)?.comment("Ready to ship").await?;
repo.pull_request(pr.number)?.merge(MergeMethod::Squash, None, None, None).await?; // the merge sha
```

Not every forge offers every call: GitLab cannot `merge()` here, and Bitbucket has no
`contents()`, `since()` filter, `create_branch()`, `create_file()` or `merge()`. Ask
`provider.supports(Feature::…)` first: an unsupported call answers
`GitError::FeatureNotSupported`.

<!-- roundly-docs:start -->
## Documentation

The full documentation (configuration, every feature and its API, and testing) lives on our
website: **[roundly-consulting.com/open-source/docs/git-for-rust-laravel](https://roundly-consulting.com/open-source/docs/git-for-rust-laravel?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=git-for-rust-laravel)**

Release notes are in [CHANGELOG.md](CHANGELOG.md). To contribute, see the
[contributing guide](https://github.com/roundly-consulting/.github/blob/main/CONTRIBUTING.md).
<!-- roundly-docs:end -->

<!-- roundly-support:start -->
## Support our work

This crate is free and open source, built and maintained by
[Roundly Consulting](https://roundly-consulting.com/open-source?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=git-for-rust-laravel).
If it saves you time, please consider supporting our open-source work — a one-time donation, a
monthly pledge on Patreon or a crypto donation helps fund maintenance, new features and new
packages.

<a href="https://donate.stripe.com/dRmeVe8FX5PF1Qd9pXcEw00"><img src="https://img.shields.io/badge/Donate-Support%20Roundly%20open%20source-F24E29?style=for-the-badge&logo=stripe&logoColor=white" alt="Donate to Roundly open source"></a>
<a href="https://www.patreon.com/cw/roundly"><img src="https://img.shields.io/badge/Patreon-Become%20a%20patron-F96854?style=for-the-badge&logo=patreon&logoColor=white" alt="Become a patron on Patreon"></a>
<a href="https://roundly-consulting.com/support-us?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=git-for-rust-laravel#crypto"><img src="https://img.shields.io/badge/Crypto-BTC%20%C2%B7%20ETH%20%C2%B7%20BNB%20%C2%B7%20SOL-F7931A?style=for-the-badge&logo=bitcoin&logoColor=white" alt="Donate crypto: BTC, ETH, BNB or SOL"></a>
<!-- roundly-support:end -->

## License

The MIT License (MIT). See [LICENSE.md](LICENSE.md).
