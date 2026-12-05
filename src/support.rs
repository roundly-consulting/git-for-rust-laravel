//! PHP-parity helpers: URL encoding, dates, JSON, base64 and the path guard.

use std::fmt::Write as _;
use std::sync::LazyLock;

use crypto_for_rust_laravel::hash::{Digest, HashAlgorithm};
use laravel::context::Context;
use laravel::time::tz::{Offset, TimeZone};
use laravel::time::{Timestamp, ZonedDateTime};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use serde::Serializer;

use crate::enums::ProviderName;
use crate::error::{GitError, ScopeError};

/// PHP's `rawurlencode` (RFC 3986): everything but `A-Z a-z 0-9 - _ . ~`.
const RAW: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');
/// PHP's `urlencode` (RFC 1738) before the space becomes `+`: everything but `A-Z a-z 0-9 - _ .`.
const FORM: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.');

/// PHP's `rawurlencode`.
pub(crate) fn rawurlencode(value: &str) -> String {
    utf8_percent_encode(value, RAW).to_string()
}

/// PHP's `urlencode`.
pub(crate) fn urlencode(value: &str) -> String {
    utf8_percent_encode(value, FORM).to_string().replace("%20", "+")
}

/// PHP's `rawurldecode`: `%XX` sequences only; invalid ones stay as they are.
pub(crate) fn rawurldecode(value: &str) -> String {
    percent_encoding::percent_decode_str(value)
        .decode_utf8_lossy()
        .into_owned()
}

/// A query string, as Guzzle builds it (RFC 3986), keys repeated for lists.
pub(crate) fn query_string(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", rawurlencode(key), rawurlencode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// `http_build_query` (RFC 1738), as PHP's conditional cache keys its URLs.
pub(crate) fn form_query_string(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", urlencode(key), urlencode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// The SHA-256 hex digest of `value`.
pub(crate) fn sha256(value: impl AsRef<[u8]>) -> String {
    Digest::new(HashAlgorithm::Sha256).hex(value)
}

/// The current time: the application's clock (which tests can move), or the system's outside
/// an application. Never panics.
pub(crate) fn now() -> ZonedDateTime {
    if Context::current().is_some() {
        laravel::now()
    } else {
        Timestamp::now().to_zoned_datetime(TimeZone::UTC)
    }
}

/// The current Unix time in whole seconds.
pub(crate) fn unix_now() -> i64 {
    now().timestamp().as_second()
}

/// The UTC time of a Unix timestamp (`Carbon::createFromTimestamp`).
pub(crate) fn from_unix(seconds: i64) -> ZonedDateTime {
    Timestamp::from_second(seconds)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_zoned_datetime(TimeZone::UTC)
}

static DATE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^\s*(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2})(?::(\d{2})(?:[.,]\d+)?)?)?\s*(Z|UTC|GMT|[+-]\d{2}(?::?\d{2})?)?\s*$",
    )
    .ok()
});

/// `Carbon::parse` for the formats git hosts send: ISO 8601 / RFC 3339 with `Z` or an offset,
/// fractions, `Y-m-d H:i:s UTC`, a bare date, and `now`. The offset is kept (as Carbon keeps it);
/// no offset means UTC.
pub(crate) fn parse_time(value: &str) -> Option<ZonedDateTime> {
    let trimmed = value.trim();
    if trimmed.eq_ignore_ascii_case("now") {
        return Some(now());
    }
    let captures = DATE.as_ref()?.captures(trimmed)?;
    let number =
        |index: usize| -> Option<i64> { captures.get(index).map_or(Some(0), |found| found.as_str().parse().ok()) };
    let offset_seconds = match captures.get(7).map(|found| found.as_str()) {
        None => 0,
        Some(zone)
            if zone.eq_ignore_ascii_case("z")
                || zone.eq_ignore_ascii_case("utc")
                || zone.eq_ignore_ascii_case("gmt") =>
        {
            0
        }
        Some(zone) => {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let digits: String = zone.chars().filter(char::is_ascii_digit).collect();
            let hours: i32 = digits.get(0..2)?.parse().ok()?;
            let minutes: i32 = digits.get(2..4).map_or(Some(0), |minutes| minutes.parse().ok())?;
            sign * (hours * 3600 + minutes * 60)
        }
    };
    // `Date::new`, not `civil::date`: an impossible date (`2023-02-29`, `0000-00-00`) is no date,
    // never a panic.
    let date = laravel::time::civil::Date::new(
        i16::try_from(number(1)?).ok()?,
        i8::try_from(number(2)?).ok()?,
        i8::try_from(number(3)?).ok()?,
    )
    .ok()?;
    let time = laravel::time::civil::Time::new(
        i8::try_from(number(4)?).ok()?,
        i8::try_from(number(5)?).ok()?,
        i8::try_from(number(6)?).ok()?,
        0,
    )
    .ok()?;
    let zone = TimeZone::fixed(Offset::from_seconds(offset_seconds).ok()?);
    date.to_datetime(time).to_zoned_datetime(zone).ok()
}

/// Carbon's `toIso8601String`: `2024-01-01T10:00:00+02:00`.
pub(crate) fn iso8601(time: &ZonedDateTime) -> String {
    time.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

/// Serializes a time as [`iso8601`].
pub(crate) fn serialize_time<S: Serializer>(time: &ZonedDateTime, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&iso8601(time))
}

/// Serializes an optional time as [`iso8601`] or `null`.
#[allow(clippy::ref_option)]
pub(crate) fn serialize_optional_time<S: Serializer>(
    time: &Option<ZonedDateTime>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match time {
        Some(time) => serializer.serialize_str(&iso8601(time)),
        None => serializer.serialize_none(),
    }
}

/// PHP's `json_encode` with the default flags: `/` escaped, non-ASCII as `\uXXXX`.
pub(crate) fn php_json(value: &serde_json::Value) -> String {
    let compact = value.to_string();
    let mut out = String::with_capacity(compact.len());
    for character in compact.chars() {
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

/// PHP's `base64_decode($value, true)`: whitespace skipped, missing padding accepted, anything
/// else outside the alphabet refused. A refused value decodes to `None`.
pub(crate) fn base64_decode_strict(value: &str) -> Option<Vec<u8>> {
    let mut sextets = Vec::with_capacity(value.len());
    let mut padding = 0_usize;
    for byte in value.bytes() {
        let sextet = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                padding += 1;
                continue;
            }
            b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c => continue,
            _ => return None,
        };
        if padding > 0 {
            return None;
        }
        sextets.push(sextet);
    }
    if sextets.len() % 4 == 1 || padding > 2 || (padding > 0 && !(sextets.len() + padding).is_multiple_of(4)) {
        return None;
    }
    let mut out = Vec::with_capacity(sextets.len() * 3 / 4);
    for chunk in sextets.chunks(4) {
        let mut buffer = 0_u32;
        for (index, sextet) in chunk.iter().enumerate() {
            buffer |= u32::from(*sextet) << (18 - 6 * index);
        }
        let bytes = buffer.to_be_bytes();
        out.extend_from_slice(bytes.get(1..chunk.len()).unwrap_or_default());
    }
    Some(out)
}

/// PHP's `base64_encode`.
pub(crate) fn base64_encode(value: impl AsRef<[u8]>) -> String {
    crypto_for_rust_laravel::codec::base64::encode(value)
}

/// PHP's `ctype_digit`: non-empty, ASCII digits only.
pub(crate) fn is_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

/// A JSON scalar the way PHP casts it to a string (`(string)`), `None` for arrays and objects.
pub(crate) fn scalar_string(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        serde_json::Value::Bool(true) => Some("1".to_owned()),
        serde_json::Value::Bool(false) | serde_json::Value::Null => Some(String::new()),
        _ => None,
    }
}

/// Repository paths, file paths, refs and ids, checked before they reach a URL
/// (`Handles\PathGuard`).
pub mod path_guard {
    use super::{GitError, LazyLock, ProviderName, Regex, ScopeError, is_digits, rawurldecode, rawurlencode};

    const MAX_DECODES: usize = 4;
    const REFUSED_IN_REPOSITORY: &[char] = &['?', '#', '\\', '\0'];
    const REFUSED_IN_FILE: &[char] = &['\\', '\0'];
    const REFUSED_IN_REF: &[char] = &['?', '\\', '\0'];

    static BITBUCKET_UUID: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(?i)^\{[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\}$").ok());

    /// A repository path (`owner/name`, or GitLab's `group/sub/project`).
    pub fn repository(path: &str) -> Result<&str, GitError> {
        if safe(path, true, REFUSED_IN_REPOSITORY) {
            Ok(path)
        } else {
            Err(ScopeError::RepositoryPath(path.to_owned()).into())
        }
    }

    /// A file path inside a repository (whitespace allowed).
    pub fn file(path: &str) -> Result<&str, GitError> {
        if safe(path, false, REFUSED_IN_FILE) {
            Ok(path)
        } else {
            Err(ScopeError::FilePath(path.to_owned()).into())
        }
    }

    /// A ref (branch, tag, sha), which may hold slashes.
    pub fn r#ref<'a>(label: &str, value: &'a str) -> Result<&'a str, GitError> {
        if safe(value, true, REFUSED_IN_REF) {
            Ok(value)
        } else {
            Err(ScopeError::identifier(label, value).into())
        }
    }

    /// One path segment (an organization, a login): no slash, even encoded.
    pub fn segment<'a>(label: &str, value: &'a str) -> Result<&'a str, GitError> {
        if safe(value, true, REFUSED_IN_REPOSITORY) && !decoded(value).contains('/') {
            Ok(value)
        } else {
            Err(ScopeError::identifier(label, value).into())
        }
    }

    /// A workflow: a numeric id, or a `.yml` / `.yaml` file name.
    pub fn workflow(workflow: &str) -> Result<&str, GitError> {
        if is_digits(workflow) {
            return Ok(workflow);
        }
        // PHP's `str_ends_with`: case-sensitive, as GitHub's workflow file lookup is.
        #[allow(clippy::case_sensitive_file_extension_comparisons)]
        let yaml = workflow.ends_with(".yml") || workflow.ends_with(".yaml");
        if !yaml || !safe(workflow, true, REFUSED_IN_REPOSITORY) || decoded(workflow).contains('/') {
            return Err(ScopeError::identifier("workflow", workflow).into());
        }
        Ok(workflow)
    }

    /// A numeric id.
    pub fn numeric<'a>(label: &str, value: &'a str) -> Result<&'a str, GitError> {
        if is_digits(value) {
            Ok(value)
        } else {
            Err(ScopeError::identifier(label, value).into())
        }
    }

    /// A webhook id: numeric, or Bitbucket's `{uuid}`.
    pub fn webhook_id(provider: ProviderName, id: &str) -> Result<&str, GitError> {
        match provider {
            ProviderName::Bitbucket => {
                if BITBUCKET_UUID.as_ref().is_some_and(|pattern| pattern.is_match(id)) {
                    Ok(id)
                } else {
                    Err(ScopeError::identifier("webhook id", id).into())
                }
            }
            _ => numeric("webhook id", id),
        }
    }

    /// Each `/`-separated segment `rawurlencode`d.
    pub fn encode(path: &str) -> String {
        path.split('/').map(rawurlencode).collect::<Vec<_>>().join("/")
    }

    fn safe(path: &str, reject_whitespace: bool, refused: &[char]) -> bool {
        if path.is_empty() || (reject_whitespace && path.chars().any(is_php_space)) {
            return false;
        }
        let mut candidate = path.to_owned();
        for _ in 0..=MAX_DECODES {
            if !safe_literal(&candidate, refused) {
                return false;
            }
            let decoded = rawurldecode(&candidate);
            if decoded == candidate {
                return true;
            }
            candidate = decoded;
        }
        false
    }

    /// PCRE's `\s` without the `u` flag: space, `\t`, `\n`, `\v`, `\f`, `\r`.
    fn is_php_space(character: char) -> bool {
        matches!(character, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r')
    }

    fn decoded(value: &str) -> String {
        let mut value = value.to_owned();
        for _ in 0..=MAX_DECODES {
            let decoded = rawurldecode(&value);
            if decoded == value {
                break;
            }
            value = decoded;
        }
        value
    }

    fn safe_literal(path: &str, refused: &[char]) -> bool {
        if path.is_empty() || path.contains(refused) {
            return false;
        }
        path.split('/').all(|segment| {
            let before_query = segment.split(['?', '#']).next().unwrap_or_default();
            !segment.is_empty() && !matches!(segment, "." | "..") && !matches!(before_query, "." | "..")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_base64_reads_like_php() {
        assert_eq!(base64_decode_strict("IyBIaQo=").as_deref(), Some(b"# Hi\n".as_slice()));
        assert_eq!(
            base64_decode_strict("IyBI\naQo=").as_deref(),
            Some(b"# Hi\n".as_slice())
        );
        assert_eq!(base64_decode_strict("IyBIaQo").as_deref(), Some(b"# Hi\n".as_slice()));
        assert_eq!(base64_decode_strict("a").as_deref(), None);
        assert_eq!(base64_decode_strict("ab$c").as_deref(), None);
        assert_eq!(base64_decode_strict("ab==cd").as_deref(), None);
        assert_eq!(base64_decode_strict("").as_deref(), Some(b"".as_slice()));
    }

    #[test]
    fn dates_keep_their_offset() {
        let parsed = parse_time("2024-01-01T10:00:00.123+02:00").map(|time| iso8601(&time));
        assert_eq!(parsed.as_deref(), Some("2024-01-01T10:00:00+02:00"));
        let parsed = parse_time("2011-01-26T19:01:12Z").map(|time| iso8601(&time));
        assert_eq!(parsed.as_deref(), Some("2011-01-26T19:01:12+00:00"));
        let parsed = parse_time("2024-01-01 10:00:00 UTC").map(|time| iso8601(&time));
        assert_eq!(parsed.as_deref(), Some("2024-01-01T10:00:00+00:00"));
        assert!(parse_time("yesterday-ish").is_none());
    }

    #[test]
    fn impossible_dates_are_not_dates() {
        assert!(parse_time("2023-02-29T00:00:00Z").is_none());
        assert!(parse_time("2024-13-01T00:00:00Z").is_none());
        assert!(parse_time("0000-00-00 00:00:00").is_none());
        assert!(parse_time("2024-02-29T00:00:00Z").is_some());
    }

    /// `support.json`'s guard verdicts, URL encodings and webhook ids (the guards are
    /// crate-private, so they are pinned here rather than from `tests/`).
    #[test]
    fn the_guards_match_the_php_golden() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/goldens/contract/support.json");
        let golden: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap_or_default()).unwrap_or_default();
        let verdict = |result: Result<&str, GitError>| match result {
            Ok(value) => serde_json::json!({"result": value}),
            Err(error) => serde_json::json!({"error": {"kind": match error {
                GitError::OutOfScope(_) => "out_of_scope",
                GitError::InvalidArgument(_) => "invalid_argument",
                _ => "other",
            }, "message": error.to_string()}}),
        };
        let cases = golden["path_guard"].as_array().cloned().unwrap_or_default();
        assert_eq!(cases.len(), 60);
        for case in cases {
            let args: Vec<&str> = case["args"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|arg| arg.as_str())
                .collect();
            let first = args.first().copied().unwrap_or_default();
            let second = args.get(1).copied().unwrap_or_default();
            let actual = match case["fn"].as_str().unwrap_or_default() {
                "repository" => verdict(path_guard::repository(first)),
                "file" => verdict(path_guard::file(first)),
                "ref" => verdict(path_guard::r#ref(first, second)),
                "segment" => verdict(path_guard::segment(first, second)),
                "workflow" => verdict(path_guard::workflow(first)),
                "numeric" => verdict(path_guard::numeric(first, second)),
                other => panic!("unknown guard {other}"),
            };
            let expected = case.get("result").map_or_else(
                || serde_json::json!({"error": case["error"]}),
                |result| serde_json::json!({"result": result}),
            );
            assert_eq!(actual, expected, "{case}");
        }
        for case in golden["encode"].as_array().into_iter().flatten() {
            assert_eq!(
                path_guard::encode(case["path"].as_str().unwrap_or_default()),
                case["encoded"],
                "{case}"
            );
        }
        for case in golden["webhook_ids"].as_array().into_iter().flatten() {
            let provider =
                ProviderName::from_key(case["provider"].as_str().unwrap_or_default()).unwrap_or(ProviderName::Github);
            let actual = verdict(path_guard::webhook_id(
                provider,
                case["id"].as_str().unwrap_or_default(),
            ));
            let expected = case.get("result").map_or_else(
                || serde_json::json!({"error": case["error"]}),
                |result| serde_json::json!({"result": result}),
            );
            assert_eq!(actual, expected, "{case}");
        }
    }

    #[test]
    fn json_escapes_like_php() {
        let value = serde_json::json!([["a/b", "ü"], {"k": true}]);
        assert_eq!(php_json(&value), r#"[["a\/b","\u00fc"],{"k":true}]"#);
    }
}
