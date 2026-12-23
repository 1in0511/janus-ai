//! Built-in provider wire formats, model discovery and reasoning policies.
pub(super) mod binding;
pub(super) mod cache;
pub(super) mod claude;
pub(super) mod decode;
pub(super) mod discovery;
pub(super) mod model;
pub(super) mod notes;
pub(super) mod provider;
pub(super) mod reasoning;
mod schema;

/// The output tokens a request to `service` asks for beyond the usual, if any.
pub(crate) fn requested_output(service: &crate::domain::settings::ModelService) -> Option<u32> {
    reasoning::apply::requested_output(&model::ModelService::from(service).policy())
}
pub(super) mod wire;
