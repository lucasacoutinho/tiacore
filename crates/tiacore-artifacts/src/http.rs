use std::{
    collections::BTreeMap,
    io::{self, Read},
    time::{Duration, Instant},
};

use serde_json::Value;
use tiacore_wire::TiaError;
use url::Url;

use crate::support::io_error;

pub const REQUEST_TIMEOUT_MS: u64 = 60_000;
pub const MAX_LISTING_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_REDIRECTS: usize = 5;

pub type Headers = BTreeMap<String, String>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HttpError {
    Failed,
    TimedOut,
}

pub struct HttpResponse {
    pub status: u16,
    pub location: Option<String>,
    pub content_length: Option<u64>,
    pub body: Option<Box<dyn Read>>,
}

pub trait HttpClient {
    /// Performs one GET. The timeout covers both the response headers and
    /// subsequent reads of its body.
    fn get(
        &self,
        url: &Url,
        headers: &Headers,
        timeout: Duration,
    ) -> Result<HttpResponse, HttpError>;
}

pub struct UreqHttpClient {
    agent: ureq::Agent,
}

impl Default for UreqHttpClient {
    fn default() -> Self {
        let config = ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .build();
        Self {
            agent: config.into(),
        }
    }
}

impl HttpClient for UreqHttpClient {
    fn get(
        &self,
        url: &Url,
        headers: &Headers,
        timeout: Duration,
    ) -> Result<HttpResponse, HttpError> {
        let mut request = self.agent.get(url.as_str());
        for (name, value) in headers {
            request = request.header(name.as_str(), value.as_str());
        }
        let response = request
            .config()
            .timeout_global(Some(timeout))
            .build()
            .call()
            .map_err(|error| match error {
                ureq::Error::Timeout(_) => HttpError::TimedOut,
                ureq::Error::Io(error) if error.kind() == io::ErrorKind::TimedOut => {
                    HttpError::TimedOut
                }
                _ => HttpError::Failed,
            })?;
        let status = response.status().as_u16();
        let location = response
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let content_length = response
            .headers()
            .get("content-length")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse().ok());
        Ok(HttpResponse {
            status,
            location,
            content_length,
            body: (!matches!(status, 204 | 205 | 304))
                .then(|| Box::new(response.into_body().into_reader()) as Box<dyn Read>),
        })
    }
}

pub(crate) fn is_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
}

fn failed() -> TiaError {
    io_error("TIA artifact request failed")
}

fn timed_out() -> TiaError {
    io_error("TIA artifact request timed out")
}

fn remaining(deadline: Instant) -> Result<Duration, TiaError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        Err(timed_out())
    } else {
        Ok(remaining)
    }
}

/// Follows redirects with a shared deadline. Once a hop leaves the initial
/// origin, all later hops omit caller headers.
pub fn get_bytes(
    client: &(impl HttpClient + ?Sized),
    url: &str,
    headers: &Headers,
    maximum_bytes: u64,
) -> Result<Option<Vec<u8>>, TiaError> {
    let deadline = Instant::now() + Duration::from_millis(REQUEST_TIMEOUT_MS);
    let mut target = Url::parse(url).ok().filter(is_web).ok_or_else(failed)?;
    let origin = target.origin();
    let empty_headers = Headers::new();
    let mut sent = headers;
    for redirects in 0..=MAX_REDIRECTS {
        let mut response = client
            .get(&target, sent, remaining(deadline)?)
            .map_err(|error| match error {
                HttpError::Failed => failed(),
                HttpError::TimedOut => timed_out(),
            })?;
        remaining(deadline)?;
        if !matches!(response.status, 301 | 302 | 303 | 307 | 308) {
            if !(200..300).contains(&response.status)
                || response
                    .content_length
                    .is_some_and(|size| size > maximum_bytes)
            {
                return Ok(None);
            }
            return match response.body.take() {
                Some(body) => read_bounded_response(body, maximum_bytes, deadline),
                None => Ok(None),
            };
        }
        if redirects == MAX_REDIRECTS {
            return Err(failed());
        }
        let Some(next) = response
            .location
            .as_deref()
            .and_then(|location| target.join(location).ok())
            .filter(is_web)
        else {
            return Ok(None);
        };
        if next.origin() != origin {
            sent = &empty_headers;
        }
        target = next;
    }
    unreachable!("redirect loop returns at its limit")
}

fn read_bounded_response(
    mut body: impl Read,
    maximum_bytes: u64,
    deadline: Instant,
) -> Result<Option<Vec<u8>>, TiaError> {
    let mut bytes = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        remaining(deadline)?;
        let limit = maximum_bytes - bytes.len() as u64;
        let len = limit.saturating_add(1).min(chunk.len() as u64) as usize;
        let read = body.read(&mut chunk[..len]);
        remaining(deadline)?;
        let size = match read {
            Ok(size) => size,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error)
                if error.kind() == io::ErrorKind::TimedOut
                    || error
                        .get_ref()
                        .and_then(|error| error.downcast_ref::<ureq::Error>())
                        .is_some_and(|error| matches!(error, ureq::Error::Timeout(_))) =>
            {
                return Err(timed_out());
            }
            Err(_) => return Ok(None),
        };
        if size == 0 {
            return Ok(Some(bytes));
        }
        if size as u64 > limit {
            return Ok(None);
        }
        bytes.extend_from_slice(&chunk[..size]);
    }
}

pub fn get_json(
    client: &(impl HttpClient + ?Sized),
    url: &str,
    headers: &Headers,
    maximum_bytes: u64,
) -> Result<Option<Value>, TiaError> {
    Ok(
        get_bytes(client, url, headers, maximum_bytes)?.and_then(|bytes| {
            serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).ok()
        }),
    )
}

// Matches encodeURIComponent for API path components and the GitHub name query.
pub(crate) fn encode_component(value: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            write!(encoded, "%{byte:02X}").expect("writing to String cannot fail");
        }
    }
    encoded
}
