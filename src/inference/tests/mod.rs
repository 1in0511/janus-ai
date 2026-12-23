mod agent_tools;
mod attachments;
mod completion;
mod connections;
mod context;
mod workspace_permissions;

mod effort;
mod interruptions;

mod model_contexts;
mod providers;
mod reasoning;
mod requests;
mod robustness;
mod settings;
mod streaming;
pub(crate) mod support;
mod thinking;
mod tool_batches;
mod tool_markup;
mod usage;
mod workflows;

use super::{decoder::Decoder, transport::endpoint};
use crate::{
    agent::{Emit, Event, run_request, spawn_chat, spawn_connection_test, stream_chat},
    domain::{Message, Role, Settings},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    net::TcpListener,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};
use support::{
    SSE_HEAD, paced_service, read_request, request_body, scripted_service, service, set_protocol,
};

mod recovery;
mod transcript;
