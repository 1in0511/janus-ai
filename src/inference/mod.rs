mod codec;
mod decoder;
mod errors;
mod images;
mod models;
mod native;
mod protocol;
mod reasoning;
mod recovery;
mod wire_types;
pub(crate) use recovery::available as service_healthy;
mod transport;
mod turn;
mod types;
mod usage;
mod watch;

pub(crate) use codec::provider_profile;
pub(crate) use errors::CONTEXT_LIMIT_TAG;
pub(crate) use native::binding::CACHE_POINT;
pub(crate) use native::cache::rates as cache_rates;
pub(crate) use native::requested_output;

pub(crate) use models::{CATALOG_URL, cached_contexts, enrich_models};
pub(crate) use models::{fetch_models, test_connection};
#[cfg(test)]
pub(crate) use protocol::Api;
pub(crate) use protocol::text_fits_window;
pub(crate) use protocol::{attachment_text, prepare_attachments};
pub(crate) use protocol::{cache_key, request_body};

pub(crate) use transport::endpoint;
pub(crate) use turn::{request_once, request_round, request_turn};
pub(crate) use types::{ToolCall, Turn, TurnProgress};
pub(crate) type Result<T> = std::result::Result<T, String>;

#[cfg(test)]
pub(crate) mod tests;
