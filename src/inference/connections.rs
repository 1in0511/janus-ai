//! The HTTP clients of model requests, kept from one round of a request to the next with the
//! connections they hold open.
//!
//! A request of the user's runs on a thread and a runtime of its own, and a connection ends
//! with the runtime it was opened on. So each thread keeps the clients of its own runtime
//! and none is shared with another request, whose reply would break off when this one ends.
use super::{Result, transport};
use crate::domain::{
    Settings,
    settings::{NetworkSettings, ProxyMode},
};
use reqwest::{Client, Response, Version, header::CONNECTION};
use std::{
    cell::RefCell,
    collections::HashSet,
    time::{Duration, Instant, SystemTime},
};
use tokio::runtime::{Handle, Id};
use url::Origin;

/// How long a connection nothing uses stays open. A round whose tools take longer pays for
/// a new one, which is little beside them, while a service or something on the way there may
/// have dropped one that old.
pub(super) const IDLE: Duration = Duration::from_secs(30);

/// The most clients a thread keeps, as for services tried in turn.
const KEPT: usize = 4;

/// What a client is made for. One made for the same has the connections to use again; one
/// made for other network settings must not be used.
#[derive(PartialEq)]
struct Route {
    connect_seconds: u64,
    /// None where a proxy is never used.
    proxy: Option<String>,
    /// The file of root certificates trusted besides the built-in ones, as it is now.
    certificates: Option<(String, Option<SystemTime>, u64)>,
}

impl Route {
    fn to(target: &str, settings: &Settings) -> Self {
        let network = &settings.network;
        let proxy = match network.for_model() {
            _ if transport::direct(settings, target) => None,
            ProxyMode::Direct => None,
            ProxyMode::Auto => Some(format!("{:?}", NetworkSettings::auto_proxies())),
            ProxyMode::Custom => Some(network.proxy_url.clone()),
        };
        let chosen = network.ca_certificates.trim();
        let file = match network.certificates_from_environment(true) {
            Some((_, path)) => Some(path),
            None => (!chosen.is_empty()).then(|| chosen.to_owned()),
        };
        Self {
            connect_seconds: settings.requests.connect_seconds,
            proxy,
            certificates: file.map(|path| {
                let read = std::fs::metadata(&path).ok();
                let size = read.as_ref().map_or(0, std::fs::Metadata::len);
                (path, read.and_then(|read| read.modified().ok()), size)
            }),
        }
    }
}

struct Kept {
    route: Route,
    client: Client,
    /// When it was made, by a clock that may stand still while the computer sleeps and by
    /// one that does not.
    since: (Instant, SystemTime),
}

impl Kept {
    /// Whether the computer has slept since, which connections do not survive.
    fn slept(&self) -> bool {
        let (awake, wall) = &self.since;
        let passed = wall.elapsed().unwrap_or_default();
        passed.saturating_sub(awake.elapsed()) > IDLE
    }
}

#[derive(Default)]
struct Clients {
    runtime: Option<Id>,
    kept: Vec<Kept>,
    /// The services that answered on a connection they left open, which they may close at
    /// any time.
    open: HashSet<Origin>,
}

thread_local! {
    static CLIENTS: RefCell<Clients> = RefCell::default();
}

fn with<T>(act: impl FnOnce(&mut Clients) -> T) -> T {
    CLIENTS.with_borrow_mut(|clients| {
        let runtime = Handle::try_current().ok().map(|runtime| runtime.id());
        if clients.runtime != runtime {
            *clients = Clients {
                runtime,
                ..Clients::default()
            };
        }
        act(clients)
    })
}

/// The client for requests to `target`, made by `make` unless one is kept.
pub(super) fn client(
    settings: &Settings,
    target: &str,
    make: impl FnOnce() -> Result<Client>,
) -> Result<Client> {
    let route = Route::to(target, settings);
    with(|clients| {
        clients.kept.retain(|kept| !kept.slept());
        if let Some(kept) = clients.kept.iter().find(|kept| kept.route == route) {
            return Ok(kept.client.clone());
        }
        let client = make()?;
        if clients.kept.len() >= KEPT {
            clients.kept.remove(0);
        }
        clients.kept.push(Kept {
            route,
            client: client.clone(),
            since: (Instant::now(), SystemTime::now()),
        });
        Ok(client)
    })
}

/// Notes that a service answered, and whether it leaves the connection open.
pub(super) fn answered(response: &Response) {
    let closes = response
        .headers()
        .get(CONNECTION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("close"));
    if response.version() == Version::HTTP_11 && !closes {
        with(|clients| clients.open.insert(response.url().origin()));
    }
}

/// After a connection to `service` broke before it answered: whether that may be one left
/// open by an earlier answer and closed since, which shows only once something is written to
/// it. Then the clients kept are dropped with all their connections, and the request can go
/// out again at once.
pub(super) fn stale(service: &Origin) -> bool {
    with(|clients| {
        let open = clients.open.remove(service);
        if open {
            clients.kept.clear();
        }
        open
    })
}

/// Reads what follows a finished reply, which is no more than the end of the transfer, so
/// that its connection can take the next request.
pub(super) fn finish(mut response: Response) {
    tokio::spawn(async move {
        let mut left: usize = 64 << 10;
        let _ = tokio::time::timeout(Duration::from_secs(2), async {
            while let Ok(Some(chunk)) = response.chunk().await
                && chunk.len() < left
            {
                left -= chunk.len();
            }
        })
        .await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_is_kept_only_for_the_network_settings_it_was_made_with() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("roots.pem");
        std::fs::write(&file, "one").unwrap();
        let mut settings = Settings::default();
        settings.network.mode = ProxyMode::Custom;
        settings.network.proxy_url = "http://proxy.example:7890".into();
        settings.network.ca_certificates = file.display().to_string();
        let service = "https://service.example/v1";
        let kept = Route::to(service, &settings);
        assert!(Route::to("https://other.example/v1", &settings) == kept);
        assert!(Route::to("http://localhost:11434", &settings) != kept);
        let changes: [fn(&mut Settings); 3] = [
            |settings| settings.requests.connect_seconds += 1,
            |settings| settings.network.proxy_url = "http://proxy.example:7891".into(),
            |settings| settings.network.mode = ProxyMode::Direct,
        ];
        for change in changes {
            let mut settings = settings.clone();
            change(&mut settings);
            assert!(Route::to(service, &settings) != kept);
        }
        std::fs::write(&file, "another").unwrap();
        assert!(Route::to(service, &settings) != kept);
    }

    #[test]
    fn connections_from_before_the_computer_slept_are_not_used() {
        let made = |wall: SystemTime| Kept {
            route: Route::to("https://service.example/v1", &Settings::default()),
            client: Client::new(),
            since: (Instant::now(), wall),
        };
        let (now, hour) = (SystemTime::now(), Duration::from_secs(3600));
        assert!(made(now - hour).slept());
        assert!(!made(now).slept());
        // A clock that was set back says nothing of sleep.
        assert!(!made(now + hour).slept());
    }
}
