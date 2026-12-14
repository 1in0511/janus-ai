use crate::domain::Settings;
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

#[derive(Debug)]
pub(super) struct Failure {
    pub message: String,
    pub retryable: bool,
    pub delay: Option<Duration>,
    /// The service answered, but the model's answer was unusable, as an empty one: asked
    /// again once on the same service, which is not held to be failing for it.
    pub unusable: bool,
    /// This service will not take the request soon, but another one may: a key it
    /// refuses, a balance or quota used up, a model it does not have. Not tried again
    /// here, but on the next service that serves the model.
    pub elsewhere: bool,
    /// What to use once asking again is done: a turn whose garbled tool arguments are
    /// marked, so the model is told of them instead of the request ending.
    pub fallback: Option<Fallback>,
}

/// A usable turn kept with a failure.
pub(super) struct Fallback(pub Box<super::Turn>);

impl std::fmt::Debug for Fallback {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Fallback")
    }
}
impl Failure {
    pub(super) fn transient(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: true,
            delay: None,
            unusable: false,
            elsewhere: false,
            fallback: None,
        }
    }
    pub(super) fn unusable(message: impl Into<String>) -> Self {
        Self {
            unusable: true,
            ..Self::transient(message)
        }
    }
    pub(super) fn http(status: u16, message: String, retry_after: Option<Duration>) -> Self {
        let settled = message.contains("requires --jinja");
        Self {
            message,
            // 529 is Anthropic's "overloaded"; 520-524 are a proxy (Cloudflare) failing
            // to reach the service.
            // llama.cpp refuses tools with a 500 when started without `--jinja`, which
            // no later try changes.
            retryable: matches!(status, 408 | 429 | 500 | 502..=504 | 520..=524 | 529) && !settled,
            delay: retry_after,
            unusable: false,
            elsewhere: matches!(status, 401..=404),
            fallback: None,
        }
    }
    /// Out of credit, or a day's quota used up: no try soon goes through on this service.
    pub(super) fn out_of_quota(mut self, quota: bool) -> Self {
        if quota {
            self.retryable = false;
            self.elsewhere = true;
        }
        self
    }
    pub(super) fn connection(error: reqwest::Error) -> Self {
        // A dropped or reset connection, before or during the response, is worth
        // another try; only a request that could not be built is not.
        let retryable =
            !error.is_builder() && super::transport::Unreachable::of(&error).retryable();
        Self {
            message: super::transport::connection_error(error),
            retryable,
            delay: None,
            unusable: false,
            elsewhere: false,
            fallback: None,
        }
    }
}
impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            message,
            retryable: false,
            delay: None,
            unusable: false,
            elsewhere: false,
            fallback: None,
        }
    }
}
impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}
impl From<Failure> for String {
    fn from(error: Failure) -> Self {
        error.message
    }
}
pub(super) type Result<T> = std::result::Result<T, Failure>;

#[derive(Default)]
struct Health {
    failures: usize,
    until: Option<Instant>,
}
fn health() -> &'static Mutex<HashMap<String, Health>> {
    static HEALTH: OnceLock<Mutex<HashMap<String, Health>>> = OnceLock::new();
    HEALTH.get_or_init(Default::default)
}
fn key(settings: &Settings) -> String {
    format!(
        "{}:{}:{:?}",
        settings.id,
        settings.base_url,
        (settings.provider, settings.protocol)
    )
}
pub(crate) fn available(settings: &Settings) -> bool {
    health()
        .lock()
        .ok()
        .and_then(|h| h.get(&key(settings)).and_then(|h| h.until))
        .is_none_or(|until| Instant::now() >= until)
}
pub(super) fn success(settings: &Settings) {
    if let Ok(mut health) = health().lock() {
        health.remove(&key(settings));
    }
}
pub(super) fn failed(settings: &Settings) {
    if let Ok(mut health) = health().lock() {
        if health.len() >= 256 {
            health.retain(|_, h| h.until.is_some_and(|t| t > Instant::now()));
        }
        let entry = health.entry(key(settings)).or_default();
        entry.failures += 1;
        if entry.failures >= 2 {
            entry.until = Some(Instant::now() + Duration::from_secs(30));
        }
    }
}
/// Tries per service. With another service for the same model, a failing one gets a
/// few quick tries before the next takes over; the last one keeps trying for about
/// half a minute, enough to ride out a dropped Wi-Fi, VPN or proxy connection.
pub(super) const FAILOVER_ATTEMPTS: usize = 3;
pub(super) const ATTEMPTS: usize = 6;
const BACKOFF: Duration = if cfg!(test) {
    Duration::from_millis(10)
} else {
    Duration::from_secs(1)
};

/// Longer than this, a wait a service asks for is not waited out where another service
/// serves the model.
pub(super) const QUICK_WAIT: Duration = if cfg!(test) {
    Duration::from_millis(40)
} else {
    Duration::from_secs(4)
};

/// Wait before the next try: what the service asked for, else 1, 2, 4, 8, 16 seconds.
pub(super) fn delay(attempt: usize, requested: Option<Duration>) -> Duration {
    requested.unwrap_or(BACKOFF * (1u32 << attempt.min(4)))
}

pub(super) fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let value = headers.get("retry-after")?.to_str().ok()?;
    value
        .parse::<u64>()
        .ok()
        .map(Duration::from_secs)
        .or_else(|| {
            httpdate::parse_http_date(value).ok().map(|at| {
                at.duration_since(std::time::SystemTime::now())
                    .unwrap_or_default()
            })
        })
}
