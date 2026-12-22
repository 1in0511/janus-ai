//! What a service charges for input it still holds, and how long it holds it.
use crate::{
    domain::{Settings, model::Price},
    inference,
};
use janus_context::CachePrice;
use std::time::Duration;

#[derive(Clone, Copy, Debug)]
pub(in crate::agent) struct Cache {
    pub price: CachePrice,
    /// How long after a request the service still holds it, as far as is known.
    pub lifetime: Duration,
}

pub(in crate::agent) fn cache(settings: &Settings) -> Cache {
    // A server of one's own computes again what it does not hold, but charges nothing
    // for what it does: only the size of the frame is a reason to fold.
    if inference::self_hosted(settings) {
        return Cache {
            price: CachePrice {
                read: 0,
                write: 1000,
            },
            lifetime: Duration::from_secs(5 * 60),
        };
    }
    let rate = |rate: f64| (rate.clamp(0., 4.) * 1000.).round() as u32;
    let price = settings.model_price(&settings.model);
    let read = price
        .as_ref()
        .filter(|price| price.cache_read.is_some())
        .map_or(0.1, Price::read_rate)
        // Reading is never quite free: a frame that only grows is also slower to answer.
        .max(0.02);
    let write = price.map_or_else(
        || inference::cache_rates(&settings.connection, &settings.model).1,
        |price| price.write_rate(),
    );
    Cache {
        price: CachePrice {
            read: rate(read),
            write: rate(write),
        },
        lifetime: inference::cache_lifetime(settings),
    }
}
