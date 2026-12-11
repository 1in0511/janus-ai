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
            let discovery = inference::fetch_models(&settings).await?;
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

/// Looks for Ollama on its usual local address, so a first start without a model
/// service can offer it. Nothing is reported when it is not there.
pub(crate) fn spawn_local_ollama(emit: Emit) {
    std::thread::spawn(move || {
        let mut settings = Settings::default();
        settings.provider = crate::domain::settings::Provider::Ollama;
        settings.base_url = settings.provider.base_url().into();
        if let Ok(discovery) = run_request(inference::fetch_models(&settings))
            && !discovery.models.is_empty()
        {
            emit(Event::LocalOllama {
                models: discovery.models.len(),
            });
        }
    });
}
