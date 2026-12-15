use super::{Emit, Event, jobs::run_request};
use crate::{domain::Settings, inference};

pub(crate) fn spawn_models(settings: Settings, generation: u64, emit: Emit) {
    spawn_models_from(settings, generation, emit, inference::CATALOG_URL);
}

pub(crate) fn spawn_models_from(
    settings: Settings,
    generation: u64,
    emit: Emit,
    catalog_url: &str,
) {
    let catalog_url = catalog_url.to_owned();
    std::thread::spawn(move || {
        let result = run_request(async {
            let (discovery, moved) = inference::fetch_models(&settings).await?;
            if let Some(to) = moved {
                emit(Event::ServiceMoved {
                    service: settings.id,
                    from: settings.base_url.clone(),
                    to,
                    key: settings.api_key.clone(),
                });
            }
            let names = discovery.models;
            // Deliver selectable names before waiting for the public catalog.
            emit(Event::Models {
                service: settings.id,
                generation,
                result: Ok(names.clone()),
            });
            emit(Event::ModelReasoning {
                service: settings.id,
                generation,
                profiles: settings
                    .reasoning_profiles
                    .iter()
                    .filter(|(name, _)| names.contains(name))
                    .map(|(name, profile)| (name.clone(), profile.clone()))
                    .chain(discovery.reasoning.clone())
                    .collect(),
            });
            let cached = inference::cached_contexts(&settings, &names, &discovery.contexts);
            if !cached.is_empty() {
                emit(Event::ModelContexts {
                    service: settings.id,
                    generation,
                    contexts: cached,
                    updated_at: settings.model_contexts_updated_at,
                });
            }
            let (contexts, mut profiles, updated_at) =
                inference::enrich_models(&settings, &names, &discovery.contexts, &catalog_url)
                    .await;
            profiles.extend(discovery.reasoning);
            emit(Event::ModelReasoning {
                service: settings.id,
                generation,
                profiles,
            });
            emit(Event::ModelContexts {
                service: settings.id,
                generation,
                contexts,
                updated_at,
            });
            Ok(())
        });
        if let Err(error) = result {
            emit(Event::Models {
                service: settings.id,
                generation,
                result: Err(error),
            });
        }
    });
}

/// Looks for a preset provider's key in the environment, and for Ollama, then LM
/// Studio, on their usual local addresses, so a first start without a model service can
/// offer one. Nothing is reported when none is there.
pub(crate) fn spawn_local_servers(emit: Emit) {
    // Reading a key may wait for the login shell's environment, which must not hold up
    // finding a local server; the start page offers a key first whenever both are there.
    let offer = emit.clone();
    std::thread::spawn(move || {
        if let Some((provider, variable)) = crate::domain::settings::environment_provider() {
            offer(Event::EnvironmentKey { provider, variable });
        }
    });
    std::thread::spawn(move || {
        for server in crate::domain::settings::LocalServer::ALL {
            let settings = Settings {
                connection: crate::domain::settings::ModelService {
                    provider: server.provider(),
                    base_url: server.base_url().into(),
                    protocol: server.protocol(),
                    ..Default::default()
                },
                ..Default::default()
            };
            if let Ok((discovery, _)) = run_request(inference::fetch_models(&settings))
                && discovery.verified
                && !discovery.models.is_empty()
                && server.serves(discovery.owner.as_deref())
            {
                emit(Event::LocalServer {
                    server,
                    models: discovery.models.len(),
                });
                return;
            }
        }
    });
}
