//! Reading provider payloads the way the PHP mappers read them, without ever panicking: a
//! missing required field is a [`GitError::UnexpectedResponse`].

use laravel::time::ZonedDateTime;
use serde_json::Value;

use crate::error::GitError;
use crate::support::parse_time;

/// `$raw['a']['b'] ?? null`: the value at `path`, `None` when missing or null.
pub(crate) fn at<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = value;
    for key in path {
        current = match current {
            Value::Object(map) => map.get(*key)?,
            Value::Array(list) => list.get(key.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    (!current.is_null()).then_some(current)
}

/// A string (or number) at `path`, `None` when missing or null.
pub(crate) fn opt_str(value: &Value, path: &[&str]) -> Option<String> {
    match at(value, path)? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(if *flag { "1".to_owned() } else { String::new() }),
        _ => None,
    }
}

/// A non-empty string at `path` (the mappers' `string()` helper).
pub(crate) fn filled(value: &Value, path: &[&str]) -> Option<String> {
    match at(value, path)? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

/// A required string at `path`.
pub(crate) fn req_str(value: &Value, path: &[&str]) -> Result<String, GitError> {
    opt_str(value, path).ok_or_else(|| missing(path))
}

/// `(string) $raw[...]`: required, any scalar.
pub(crate) fn id(value: &Value, path: &[&str]) -> Result<String, GitError> {
    req_str(value, path)
}

/// `(int) ($raw[...] ?? 0)`.
pub(crate) fn int(value: &Value, path: &[&str]) -> i64 {
    at(value, path).map_or(0, php_int)
}

/// `is_numeric($v) ? (int) $v : null`.
pub(crate) fn numeric(value: &Value, path: &[&str]) -> Option<i64> {
    match at(value, path)? {
        Value::Number(number) => number.as_i64().or_else(|| number.as_f64().map(truncate)),
        Value::String(text) => text.trim().parse::<f64>().ok().map(truncate),
        _ => None,
    }
}

#[allow(clippy::cast_possible_truncation)]
fn truncate(float: f64) -> i64 {
    float as i64
}

/// PHP's `(int)` of a JSON value.
pub(crate) fn php_int(value: &Value) -> i64 {
    match value {
        Value::Number(number) => number.as_i64().or_else(|| number.as_f64().map(truncate)).unwrap_or(0),
        Value::String(text) => crate::http::php_int(text),
        Value::Bool(flag) => i64::from(*flag),
        _ => 0,
    }
}

/// `(bool) ($raw[...] ?? $default)`.
pub(crate) fn boolean(value: &Value, path: &[&str], default: bool) -> bool {
    match at(value, path) {
        None => default,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|float| float != 0.0),
        Some(Value::String(text)) => !text.is_empty() && text != "0",
        Some(Value::Array(list)) => !list.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
        Some(Value::Null) => false,
    }
}

/// `is_bool($v) ? $v : null`.
pub(crate) fn opt_bool(value: &Value, path: &[&str]) -> Option<bool> {
    at(value, path).and_then(Value::as_bool)
}

/// `Carbon::parse($raw[...])`: required. A JSON number is a Unix timestamp, as Carbon reads an
/// integer (GitHub's push payloads send `repository.created_at` and `pushed_at` that way).
pub(crate) fn time(value: &Value, path: &[&str]) -> Result<ZonedDateTime, GitError> {
    if let Some(number) = at(value, path).filter(|found| found.is_number()) {
        return unix_time(number).ok_or_else(|| not_a_date(path, &number.to_string()));
    }
    let text = req_str(value, path)?;
    parse_time(&text).ok_or_else(|| not_a_date(path, &text))
}

/// A non-empty date (string, or a Unix timestamp number) at `path`, parsed; `None` when missing
/// or empty.
pub(crate) fn opt_time(value: &Value, path: &[&str]) -> Result<Option<ZonedDateTime>, GitError> {
    if let Some(number) = at(value, path).filter(|found| found.is_number()) {
        return unix_time(number)
            .map(Some)
            .ok_or_else(|| not_a_date(path, &number.to_string()));
    }
    match filled(value, path) {
        None => Ok(None),
        Some(text) => parse_time(&text).map(Some).ok_or_else(|| not_a_date(path, &text)),
    }
}

/// A JSON number as Carbon reads an integer timestamp: UTC seconds since the epoch.
pub(crate) fn unix_time(value: &Value) -> Option<ZonedDateTime> {
    let seconds = value.as_i64().or_else(|| value.as_f64().map(truncate))?;
    laravel::time::Timestamp::from_second(seconds)
        .ok()
        .map(|timestamp| timestamp.to_zoned_datetime(laravel::time::tz::TimeZone::UTC))
}

fn not_a_date(path: &[&str], text: &str) -> GitError {
    GitError::unexpected(format!("[{}] is not a date: {text}", path.join(".")))
}

/// The value as an object (`[]` otherwise), for `is_array($raw[...]) ? … : []`.
pub(crate) fn object<'a>(value: &'a Value, path: &[&str]) -> Option<&'a serde_json::Map<String, Value>> {
    at(value, path).and_then(Value::as_object)
}

/// The list at `path` (empty when missing or not a list).
pub(crate) fn list<'a>(value: &'a Value, path: &[&str]) -> &'a [Value] {
    at(value, path).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn missing(path: &[&str]) -> GitError {
    GitError::unexpected(format!("[{}] is missing", path.join(".")))
}
