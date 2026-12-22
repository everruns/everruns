// Data Knowledge capability — retired.
//
// Decision (2026-12-18): this capability only mounted an empty `/knowledge/`
// Open Knowledge Format scaffold for the Data Analyst harness, which is gone
// (harnesses are now the Base, Conversation, Worker and Coding presets). Real
// curated knowledge reaches agents through the `knowledge` capability and its
// knowledge bases, which mount actual content instead of empty indexes.
//
// The capability stays registered as an inert shell so agents and sessions that
// still reference `data_knowledge` keep resolving and running.
// `CapabilityStatus::Retired` contributes nothing at runtime and hides the
// capability from catalogs. See `knowledge/execution/capabilities.md`.

use super::{Capability, CapabilityLocalization, CapabilityStatus};

pub const DATA_KNOWLEDGE_CAPABILITY_ID: &str = "data_knowledge";

pub struct DataKnowledgeCapability;

impl Capability for DataKnowledgeCapability {
    fn id(&self) -> &str {
        DATA_KNOWLEDGE_CAPABILITY_ID
    }

    fn name(&self) -> &str {
        "Data Knowledge"
    }

    fn description(&self) -> &str {
        "Removed. Use the Knowledge capability with a knowledge base to give an agent curated table docs, business rules and query patterns."
    }

    fn localizations(&self) -> Vec<CapabilityLocalization> {
        vec![CapabilityLocalization::text(
            "uk",
            "Знання про дані",
            "Вилучено. Використовуйте можливість «Знання» з базою знань, щоб дати агенту документацію таблиць, бізнес-правила й шаблони запитів.",
        )]
    }

    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Retired
    }

    fn icon(&self) -> Option<&str> {
        Some("book-open")
    }

    fn category(&self) -> Option<&str> {
        Some("Data")
    }
}
