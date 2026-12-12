#[cfg(test)]
mod chat;

mod context;
mod events;

mod jobs;
pub(crate) mod mcp;
mod models;
pub(crate) mod reporter;
mod runtime;
#[cfg(test)]
mod session_fixture;
mod title;
pub(crate) mod tools;

pub(crate) use events::{Emit, Event};
#[cfg(test)]
pub use jobs::spawn_chat;
#[cfg(test)]
pub use jobs::spawn_chat_with_tools;
pub(crate) use jobs::spawn_connection_test;
pub(crate) use jobs::{RequestEvents, spawn_request};
#[cfg(test)]
pub(crate) use models::spawn_models_from;
pub(crate) use models::{spawn_local_servers, spawn_models};
#[cfg(test)]
pub use session_fixture::run;
pub(crate) use title::{search_query, spawn_title};
pub(crate) use tools::SessionTools;

#[cfg(test)]
pub(crate) use chat::stream_chat;
pub(crate) use jobs::run_request;
#[cfg(test)]
pub(crate) use reporter::Reporter;
