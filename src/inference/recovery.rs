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
    /// The number the service has the request under.
    pub request: Option<String>,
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
/// What a service says about trying a refused request again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Advice {
    /// Whether to, which counts for more than what the status suggests.
    pub again: Option<bool>,
    /// How long to wait before.
    pub wait: Option<Duration>,
}

impl Advice {
    pub(super) fn of(headers: &reqwest::header::HeaderMap) -> Self {
        let text = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
        // Some services give fractions of a second, or milliseconds in a header apart.
        let number = |name: &str, unit: f64| {
            let number = text(name)?.trim().parse::<f64>().ok()?;
            Duration::try_from_secs_f64(number * unit).ok()
        };
        let date = || {
            let at = httpdate::parse_http_date(text("retry-after")?).ok()?;
            at.duration_since(std::time::SystemTime::now()).ok()
        };
        Self {
            again: match text("x-should-retry") {
                Some("true") => Some(true),
                Some("false") => Some(false),
                _ => None,
            },
            wait: number("retry-after-ms", 0.001)
                .or_else(|| number("retry-after", 1.0))
                .or_else(date)
                .filter(|wait| !wait.is_zero()),
        }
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
            request: None,
            fallback: None,
        }
    }
    pub(super) fn unusable(message: impl Into<String>) -> Self {
        Self {
            unusable: true,
            ..Self::transient(message)
        }
    }
    pub(super) fn http(status: u16, message: String, advice: Advice) -> Self {
        // llama.cpp refuses tools with a 500 when started without `--jinja`, which no
        // later try changes.
        let settled = message.contains("requires --jinja");
        // 409 is a request that met another one at work on the same thing; 529 is
        // Anthropic's "overloaded"; 520-524 are a proxy (Cloudflare) failing to reach the
        // service.
        let passing =
            !settled && matches!(status, 408 | 409 | 429 | 500 | 502..=504 | 520..=524 | 529);
        let retryable = advice.again.unwrap_or(passing) && !settled;
        Self {
            message,
            retryable,
            delay: advice.wait,
            unusable: false,
            elsewhere: matches!(status, 401..=404) || passing && !retryable,
            request: None,
            fallback: None,
        }
    }
    /// This failure, of the request the service has under the number `id`.
    pub(super) fn numbered(mut self, id: Option<String>) -> Self {
        self.request = id;
        self
    }
    /// What the user is told, with that number.
    pub(super) fn told(&self) -> String {
        super::errors::numbered(self.message.clone(), self.request.as_deref())
    }
    /// What it says but for that number, which no two requests share.
    pub(super) fn gist(&self) -> String {
        match &self.request {
            Some(id) => self.message.replace(id.as_str(), ""),
            None => self.message.clone(),
        }
    }
    /// Out of credit, or a limit on what may be spent or used in a day, week or month
    /// reached: no try soon goes through on this service.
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
            request: None,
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
            request: None,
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
        error.told()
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

/// The longest wait a service did not ask for.
const LONGEST: Duration = Duration::from_secs(60);

/// Wait before the next try: what the service asked for, else 1, 2, 4, 8, 16 seconds, less
/// up to a quarter, so that requests that failed together do not come back together.
pub(super) fn delay(attempt: usize, requested: Option<Duration>) -> Duration {
    requested.unwrap_or_else(|| {
        let wait = (BACKOFF * (1u32 << attempt.min(16))).min(LONGEST);
        wait.mul_f64(1.0 - 0.25 * random())
    })
}

/// A number from 0 to 1.
fn random() -> f64 {
    let mut bytes = [0; 4];
    // Without one the wait is only not shortened.
    let _ = getrandom::getrandom(&mut bytes);
    f64::from(u32::from_le_bytes(bytes)) / f64::from(u32::MAX)
}

/// What a request ends with when the service asks for a longer wait than recovery may
/// take: the refusal, how long that is, and what to do.
pub(super) fn asks_to_wait(error: &str, wait: Duration) -> String {
    let wait = spoken(wait);
    tf!(
        "{error}\n服务要求等待 {wait} 后再试，超出了自动恢复的时限：请到时点击重试，或换一个模型服务。",
        "{error}\nThe service asks to wait {wait} before trying again, longer than automatic recovery goes on: click Retry then, or pick another model service."
    )
}

/// A wait in the unit a person would say it in.
pub(super) fn spoken(wait: Duration) -> String {
    let seconds = wait.as_secs().max(1);
    match seconds {
        0..120 => tf!("{seconds} 秒", "{seconds} seconds"),
        120..7200 => tf!("{} 分钟", "{} minutes", seconds.div_ceil(60)),
        7200..172_800 => tf!("{} 小时", "{} hours", seconds.div_ceil(3600)),
        _ => tf!("{} 天", "{} days", seconds.div_ceil(86_400)),
    }
}
