//! Context windows shorter than the one assumed, as services named them when they found a
//! request too long: a server on this computer may have loaded a model with far less
//! than it has. Kept while the program runs, and for an hour at most, as the model may
//! have been loaded anew since.
use crate::domain::settings::ModelService;
use janus::core::Lock;
use std::{
    collections::HashMap,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const KEPT: Duration = Duration::from_secs(60 * 60);
/// No chat model has less; a smaller number is not a window.
const SHORTEST: u32 = 512;

struct Learned {
    window: u32,
    /// What was assumed until then. Once that is another, because the service was asked
    /// again or the user has set it, it counts.
    assumed: u32,
    at: Instant,
}

/// By service address and model.
static WINDOWS: LazyLock<Mutex<HashMap<(String, String), Learned>>> =
    LazyLock::new(Default::default);
/// Whether there is any: windows are asked for on every drawing of the meter.
static ANY: AtomicBool = AtomicBool::new(false);

fn key(service: &ModelService) -> (String, String) {
    let address = service.base_url.trim().trim_end_matches('/');
    (address.to_owned(), service.model.clone())
}

/// The window to go by where `assumed` is what the service or the settings say.
pub(in crate::domain) fn window(service: &ModelService, assumed: u32) -> u32 {
    if !ANY.load(Ordering::Relaxed) {
        return assumed;
    }
    match WINDOWS.locked().get(&key(service)) {
        Some(known) if known.assumed == assumed && known.at.elapsed() < KEPT => known.window,
        _ => assumed,
    }
}

/// The service said that the model's window is `window` tokens.
pub(crate) fn learn(service: &ModelService, window: usize) {
    let assumed = service.assumed_window();
    let window = u32::try_from(window).unwrap_or(u32::MAX);
    if (SHORTEST..assumed).contains(&window) {
        let at = Instant::now();
        let known = Learned {
            window,
            assumed,
            at,
        };
        WINDOWS.locked().insert(key(service), known);
        ANY.store(true, Ordering::Relaxed);
    }
}

/// Goes by what the service and the settings say again. For when nothing can be done
/// within the shorter window: whoever loads the model anew must not be told of the old one.
pub(crate) fn forget(service: &ModelService) {
    WINDOWS.locked().remove(&key(service));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_a_service_named_counts_until_another_is_known() {
        let mut service = ModelService {
            base_url: "http://learned.test/v1".into(),
            model: "loaded-short".into(),
            context_window_tokens: 131_072,
            ..Default::default()
        };
        assert_eq!(service.context_window(), 131_072);
        // A longer one than assumed is not a reason to have refused the request.
        learn(&service, 200_000);
        learn(&service, 40);
        assert_eq!(service.context_window(), 131_072);
        learn(&service, 8_192);
        assert_eq!(service.context_window(), 8_192);
        // Of this model only, however the address is written.
        service.base_url.push('/');
        assert_eq!(service.context_window(), 8_192);
        service.model = "another".into();
        assert_eq!(service.context_window(), 131_072);
        service.model = "loaded-short".into();
        // The user has set it since, or the service was asked again.
        service.context_window_tokens = 32_768;
        assert_eq!(service.context_window(), 32_768);
        service.context_window_tokens = 131_072;
        forget(&service);
        assert_eq!(service.context_window(), 131_072);
    }
}
