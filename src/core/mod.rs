//! Runtime primitives shared by the app and the library: cancellation and model events.
mod cancellation;

mod interface;

mod lock;

pub use cancellation::Cancellation;

pub use interface::{ModelEvent, ToolCall};

pub use lock::Lock;
