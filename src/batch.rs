//! Many reads at once (`Batch\Batch`): requests go out in chunks of `git.batch.concurrency`, and
//! a failed key lands in the result's errors instead of failing the batch.

use std::sync::{Arc, LazyLock};

use regex::Regex;

use crate::data::{BatchError, BatchResult, FileContent, Languages, PullRequest, Repository};
use crate::error::GitError;
use crate::http::{Answer, Core, Query};
use crate::providers::Provider;

/// Batched reads on one provider.
#[derive(Clone, Debug)]
pub struct Batch {
    provider: Arc<dyn Provider>,
}

static REFERENCE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^[^#]+#[1-9][0-9]*$").ok());

impl Batch {
    pub(crate) fn new(provider: Arc<dyn Provider>) -> Self {
        Self { provider }
    }

    /// Many repositories, keyed by path.
    ///
    /// # Errors
    ///
    /// When the provider can't batch, or a request can't be built.
    pub async fn repositories(
        &self,
        paths: impl IntoIterator<Item = impl Into<String>>,
    ) -> Result<BatchResult<Repository>, GitError> {
        self.provider
            .batch_repositories(paths.into_iter().map(Into::into).collect())
            .await
    }

    /// Many repositories' languages, keyed by path.
    ///
    /// # Errors
    ///
    /// When the provider has no languages.
    pub async fn languages(
        &self,
        paths: impl IntoIterator<Item = impl Into<String>>,
    ) -> Result<BatchResult<Languages>, GitError> {
        self.provider
            .batch_languages(paths.into_iter().map(Into::into).collect())
            .await
    }

    /// Many files of `path`, keyed by file path.
    ///
    /// # Errors
    ///
    /// When the provider has no contents.
    pub async fn contents(
        &self,
        path: &str,
        file_paths: impl IntoIterator<Item = impl Into<String>>,
        r#ref: Option<&str>,
    ) -> Result<BatchResult<FileContent>, GitError> {
        self.provider
            .batch_contents(path, file_paths.into_iter().map(Into::into).collect(), r#ref)
            .await
    }

    /// Many pull requests: `(key, "owner/repo#number")`, keyed by `key`.
    ///
    /// # Errors
    ///
    /// When a reference isn't `path#number` with a number of 1 or more.
    pub async fn pull_request(
        &self,
        references: impl IntoIterator<Item = (impl Into<String>, impl Into<String>)>,
    ) -> Result<BatchResult<PullRequest>, GitError> {
        let references: Vec<(String, String)> = references
            .into_iter()
            .map(|(key, reference)| (key.into(), reference.into()))
            .collect();
        guard_pull_request_references(&references)?;
        self.provider.batch_pull_requests(references).await
    }
}

/// Refuses a reference that isn't `path#number` with a number of 1 or more.
pub(crate) fn guard_pull_request_references(references: &[(String, String)]) -> Result<(), GitError> {
    for (key, reference) in references {
        if !REFERENCE.as_ref().is_some_and(|pattern| pattern.is_match(reference)) {
            return Err(GitError::invalid_argument(format!(
                "The pull request reference [{reference}] for [{key}] is not \"path#number\" with a number of 1 or more."
            )));
        }
    }
    Ok(())
}

/// Splits `owner/repo#12` into its path and number.
pub(crate) fn split_reference(reference: &str) -> (String, i64) {
    let (path, number) = reference.rsplit_once('#').unwrap_or((reference, "0"));
    (path.to_owned(), number.parse().unwrap_or(0))
}

/// Sends `specs` (key, URL, query) through the pool and maps each answer; an out-of-scope
/// answer becomes that key's error (`Batch::resolve`).
pub(crate) async fn resolve<T>(
    core: &Core,
    specs: Vec<(String, String, Query)>,
    map: impl Fn(&Answer, &str) -> Result<T, GitError>,
) -> Result<BatchResult<T>, GitError> {
    let mut result = BatchResult {
        results: Vec::new(),
        errors: Vec::new(),
    };
    for (key, outcome) in core.pool(specs).await? {
        let mapped = outcome.map(|answer| map(&answer, &key));
        record(&mut result, key, mapped)?;
    }
    Ok(result)
}

/// Files one key's outcome: a value, a failed request, or an out-of-scope answer as that key's
/// error; any other mapping error fails the batch.
pub(crate) fn record<T>(
    result: &mut BatchResult<T>,
    key: String,
    outcome: Result<Result<T, GitError>, BatchError>,
) -> Result<(), GitError> {
    match outcome {
        Err(error) => result.errors.push((key, error)),
        Ok(Ok(value)) => result.results.push((key, value)),
        Ok(Err(GitError::OutOfScope(error))) => result.errors.push((
            key.clone(),
            BatchError {
                key,
                status: None,
                message: error.to_string(),
            },
        )),
        Ok(Err(other)) => return Err(other),
    }
    Ok(())
}
