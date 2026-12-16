use super::{ReasonAtom, RuntimeMessage, filter_response_text};
use crate::engine::annotation_hook::{collect_annotations, verify_annotations};
use crate::engine::output_guardrail::{
    ArmedGuardrail, OutputGuardrailContext, PostGenerationOutputContext, TrippedGuardrail,
    evaluate_post_generation_guardrails,
};
use std::sync::Arc;

use crate::engine::annotation_hook::{AnnotationProvider, VerifierProvider};
use crate::engine::capabilities::CapabilityRegistry;
use crate::engine::output_guardrail::{
    OutputGuardrail, PostGenerationProvider, post_generation_guardrail_text,
};
use everruns_contracts::reasoning::ReasoningContentPart;

pub(super) fn client_visible_guardrail_text(
    text: &str,
    streamed_reasoning: &str,
    reasoning: &[ReasoningContentPart],
    citation_annotations: &[crate::engine::message::TextAnnotation],
) -> String {
    let mut guarded = streamed_reasoning.to_string();
    if guarded.is_empty() {
        for item_text in reasoning
            .iter()
            .filter_map(ReasoningContentPart::display_text)
        {
            if !guarded.is_empty() {
                guarded.push_str("\n\n");
            }
            guarded.push_str(&item_text);
        }
    }

    let prose = post_generation_guardrail_text(text, citation_annotations);
    if !guarded.is_empty() && !prose.is_empty() {
        guarded.push_str("\n\n");
    }
    guarded.push_str(&prose);
    guarded
}

/// The provider's own web citations for the `citation_web` feed, if the
/// stream completed with any.
pub(super) fn web_citations(
    metadata: &Option<everruns_contracts::driver_registry::LlmCompletionMetadata>,
) -> &[everruns_contracts::web_citation::WebCitation] {
    metadata
        .as_ref()
        .map_or(&[], |m| m.web_citations.as_slice())
}

pub(super) struct OutputHooks {
    pub(super) streaming: Vec<(String, serde_json::Value, Arc<dyn OutputGuardrail>)>,
    pub(super) post_generation: Vec<PostGenerationProvider>,
    pub(super) annotations: Vec<AnnotationProvider>,
    pub(super) citation_verifiers: Vec<VerifierProvider>,
}

pub(super) struct Candidate<'a> {
    pub system_prompt: &'a str,
    pub configs: &'a [crate::engine::CapabilityRef],
    pub messages: &'a [RuntimeMessage],
    pub thinking: &'a str,
    pub reasoning: &'a [ReasoningContentPart],
    pub web_citations: &'a [everruns_contracts::web_citation::WebCitation],
    pub has_tools: bool,
}

impl OutputHooks {
    pub fn arm(&self, system_prompt: &str) -> Vec<ArmedGuardrail> {
        self.streaming
            .iter()
            .filter_map(|(capability_id, config, provider)| {
                let run = provider.arm(&OutputGuardrailContext {
                    system_prompt,
                    config,
                })?;
                Some(ArmedGuardrail {
                    capability_id: capability_id.clone(),
                    guardrail_id: provider.id().to_string(),
                    run,
                })
            })
            .collect()
    }

    pub fn buffers_output(&self) -> bool {
        !self.post_generation.is_empty()
    }

    /// Filter before computing citation offsets. Check the entire visible
    /// payload once, including annotations, before any verification or release.
    pub async fn after_model(
        &self,
        atom: &ReasonAtom,
        candidate: Candidate<'_>,
        text: &mut String,
    ) -> Result<Vec<crate::engine::message::TextAnnotation>, TrippedGuardrail> {
        let mut annotations = Vec::new();
        if !self.annotations.is_empty() && !text.is_empty() && !candidate.has_tools {
            *text = filter_response_text(
                &atom.capability_registry,
                candidate.configs,
                std::mem::take(text),
            );
            let collected = collect_annotations(
                &self.annotations,
                candidate.system_prompt,
                text,
                candidate.messages,
                candidate.web_citations,
                atom.utility_llm_service.as_ref(),
            )
            .await;
            *text = collected.text;
            annotations = collected.annotations;
        }
        if self.buffers_output()
            && (!text.is_empty()
                || !candidate.thinking.is_empty()
                || !candidate.reasoning.is_empty()
                || !annotations.is_empty())
        {
            let guarded_output = client_visible_guardrail_text(
                text,
                candidate.thinking,
                candidate.reasoning,
                &annotations,
            );
            let ctx = PostGenerationOutputContext {
                system_prompt: candidate.system_prompt,
                message_text: &guarded_output,
                utility_llm_service: atom.utility_llm_service.as_ref(),
                decisions: atom.decisions.as_ref(),
                mcp_invoker: atom.mcp_invoker.as_ref(),
            };
            if let Some(block) =
                evaluate_post_generation_guardrails(&self.post_generation, &ctx).await
            {
                return Err(block);
            }
        }
        if !annotations.is_empty() && !self.citation_verifiers.is_empty() {
            annotations = verify_annotations(
                &self.citation_verifiers,
                text,
                atom.utility_llm_service.as_ref(),
                annotations,
            )
            .await;
        }
        Ok(annotations)
    }
}

pub(super) fn collect_output_hooks(
    registry: &CapabilityRegistry,
    configs: &[crate::engine::CapabilityRef],
) -> OutputHooks {
    let streaming = configs
        .iter()
        .filter_map(|config| {
            let capability_id = config.capability_id();
            let capability = registry.get(capability_id)?;
            let guardrails = capability.output_guardrails();
            (!guardrails.is_empty()).then(|| {
                guardrails
                    .into_iter()
                    .map(|guardrail| {
                        (
                            capability_id.to_string(),
                            config.config_value().clone(),
                            guardrail,
                        )
                    })
                    .collect::<Vec<_>>()
            })
        })
        .flatten()
        .collect();

    let post_generation = configs
        .iter()
        .filter_map(|config| {
            let capability_id = config.capability_id();
            let capability = registry.get(capability_id)?;
            let providers = capability.post_output_guardrails_with_config(config.config_value());
            (!providers.is_empty()).then(|| {
                providers
                    .into_iter()
                    .map(|provider| PostGenerationProvider {
                        capability_id: capability_id.to_string(),
                        provider,
                    })
                    .collect::<Vec<_>>()
            })
        })
        .flatten()
        .collect();

    let annotations = configs
        .iter()
        .filter_map(|config| {
            let capability_id = config.capability_id();
            let capability = registry.get(capability_id)?;
            let providers =
                capability.post_output_annotation_hooks_with_config(config.config_value());
            (!providers.is_empty()).then(|| {
                providers
                    .into_iter()
                    .map(|provider| AnnotationProvider {
                        capability_id: capability_id.to_string(),
                        provider,
                    })
                    .collect::<Vec<_>>()
            })
        })
        .flatten()
        .collect();

    let citation_verifiers = configs
        .iter()
        .filter_map(|config| {
            let capability_id = config.capability_id();
            let capability = registry.get(capability_id)?;
            let provider = capability.citation_verifier_with_config(config.config_value())?;
            Some(VerifierProvider {
                capability_id: capability_id.to_string(),
                provider,
            })
        })
        .collect();

    OutputHooks {
        streaming,
        post_generation,
        annotations,
        citation_verifiers,
    }
}
