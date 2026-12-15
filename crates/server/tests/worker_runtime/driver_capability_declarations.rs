#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
//! The published provider table matches what the drivers actually register.
//!
//! `docs/framework/models-and-providers.md` tells readers which drivers exist
//! and what each one can power. That page is the answer to "can Everruns talk
//! to X?", so a driver gaining a service, or a new driver landing unlisted, has
//! to show up here rather than silently making the page wrong.

use everruns_contracts::driver_registry::ServiceKind;
use everruns_contracts::provider::DriverId;
use everruns_server::worker_runtime::adapters::create_driver_registry;

/// The published table, in `docs/framework/models-and-providers.md` order:
/// (driver, display name, services, offers OAuth).
fn published() -> Vec<(DriverId, &'static str, &'static [ServiceKind], bool)> {
    vec![
        (
            DriverId::OpenAI,
            "OpenAI",
            &[
                ServiceKind::Chat,
                ServiceKind::Realtime,
                ServiceKind::Embeddings,
                ServiceKind::Decisions,
                ServiceKind::Images,
            ],
            false,
        ),
        (
            DriverId::external("chatgpt"),
            "ChatGPT Plan",
            &[ServiceKind::Chat],
            true,
        ),
        (
            DriverId::OpenAICompletions,
            "OpenAI (Chat Completions)",
            &[ServiceKind::Chat],
            false,
        ),
        (
            DriverId::AzureOpenAI,
            "Azure OpenAI",
            &[ServiceKind::Chat, ServiceKind::Images],
            false,
        ),
        (
            DriverId::Anthropic,
            "Anthropic",
            &[ServiceKind::Chat],
            false,
        ),
        (
            DriverId::Gemini,
            "Google Gemini",
            &[ServiceKind::Chat, ServiceKind::Decisions],
            false,
        ),
        (
            DriverId::Bedrock,
            "AWS Bedrock",
            &[ServiceKind::Chat],
            false,
        ),
        // API providers can also offer an interactive connect flow.
        (
            DriverId::OpenRouter,
            "OpenRouter",
            &[
                ServiceKind::Chat,
                ServiceKind::Decisions,
                ServiceKind::Extractions,
                ServiceKind::Images,
            ],
            true,
        ),
        (
            DriverId::external("typesafe"),
            "TypeSafe",
            &[ServiceKind::Decisions],
            false,
        ),
        (
            DriverId::Mai,
            "Microsoft MAI",
            &[ServiceKind::Chat, ServiceKind::Decisions],
            false,
        ),
        (
            DriverId::Fireworks,
            "Fireworks AI",
            &[ServiceKind::Chat],
            false,
        ),
        (
            DriverId::Meta,
            "Meta",
            &[ServiceKind::Chat, ServiceKind::Images],
            false,
        ),
        (
            DriverId::Cloudflare,
            "Cloudflare AI Gateway",
            &[ServiceKind::Chat, ServiceKind::Extractions],
            false,
        ),
        (
            DriverId::Vercel,
            "Vercel AI Gateway",
            &[ServiceKind::Chat],
            false,
        ),
        (DriverId::Mistral, "Mistral AI", &[ServiceKind::Chat], false),
        (
            DriverId::LlmSim,
            "LLM Simulator",
            &[ServiceKind::Chat, ServiceKind::Realtime],
            false,
        ),
    ]
}

#[test]
fn the_published_table_lists_every_registered_driver() {
    let registry = create_driver_registry();
    let mut registered: Vec<String> = registry
        .registered_providers()
        .into_iter()
        .map(|id| id.to_string())
        .collect();
    registered.sort();

    let mut published: Vec<String> = published().iter().map(|(id, ..)| id.to_string()).collect();
    published.sort();

    assert_eq!(
        registered, published,
        "a driver landed or was removed without updating \
         docs/framework/models-and-providers.md"
    );
}

#[test]
fn each_driver_powers_the_services_the_page_claims() {
    let registry = create_driver_registry();
    for (id, display_name, services, offers_oauth) in published() {
        let descriptor = registry.descriptor(&id).expect("registered");

        assert_eq!(
            descriptor.display_name, display_name,
            "{id}'s display name changed; the published table names it \
             {display_name}"
        );
        assert_eq!(
            descriptor.services, *services,
            "{id}'s services changed; docs/framework/models-and-providers.md \
             claims {services:?}"
        );
        assert_eq!(
            descriptor.oauth.is_some(),
            offers_oauth,
            "{id}'s interactive connect flow changed; the page says \
             offers_oauth={offers_oauth}"
        );

        for service in [ServiceKind::Decisions, ServiceKind::Extractions] {
            if !services.contains(&service) {
                continue;
            }
            let credentials = if id == DriverId::Cloudflare {
                r#"{"api_key":"synthetic-key","account_id":"synthetic-account"}"#
            } else {
                "synthetic-key"
            };
            let provider = registry
                .create_provider(
                    &everruns_contracts::driver_registry::ProviderConfig::new(id.clone())
                        .with_api_key(credentials),
                )
                .expect("declared account can be built");
            assert!(provider.supports_service(service));
        }

        // A declared service needs a factory behind it, or the page promises
        // something no provider can actually be built for.
        assert_eq!(
            descriptor.chat.is_some(),
            services.contains(&ServiceKind::Chat),
            "{id} declares chat without a factory, or vice versa"
        );
        assert_eq!(
            descriptor.embeddings.is_some(),
            services.contains(&ServiceKind::Embeddings),
            "{id} declares embeddings without a factory, or vice versa"
        );
    }
}
