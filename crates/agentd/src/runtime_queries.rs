//! Fixed typed query adapters supplied by an operator-installed capability.
use super::runtime_services::Binding;
use crate::mcp::{Acting, ControllerServer};
use crate::providers::OrgMaterial;
use async_trait::async_trait;
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::knowledge::{
    KnowledgeCatalog, KnowledgeCatalogQuery, KnowledgeQuery, KnowledgeResults, KnowledgeRuntime,
    KnowledgeRuntimeExt,
};
use everruns_contracts::runtime::mcp_runtime_queries::{
    KNOWLEDGE_QUERY_TOOL, KnowledgeRequest, SESSION_SPEND_TOOL, SpendRequest,
};
use everruns_contracts::runtime::session_spend::{
    SessionSpend, SessionSpendReader, SessionSpendReaderExt,
};
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
use everruns_core::host::HostBackends;
use std::sync::{Arc, Weak};
#[derive(Clone)]
struct Queries {
    material: Weak<dyn OrgMaterial>,
    session: SessionId,
    binding: Binding,
}
impl Queries {
    async fn ask<Q: serde::Serialize, R: serde::de::DeserializeOwned>(
        &self,
        tool: &str,
        query: &Q,
    ) -> Result<R> {
        let server = ControllerServer::acting(
            Some(&self.material),
            self.session,
            Acting::NoOne,
            &self.binding.name,
            &self.binding.url,
        )
        .ok_or_else(|| {
            AgentLoopError::config("runtime queries require an MCP session-token signer")
        })?;
        let params = serde_json::to_value(query)
            .map_err(|_| AgentLoopError::config("invalid runtime query"))?;
        let text = server
            .call_tool(tool, params)
            .await
            .map_err(|_| AgentLoopError::store("runtime query service unavailable"))?;
        serde_json::from_str(&text)
            .map_err(|_| AgentLoopError::store("invalid runtime query response"))
    }
}
#[async_trait]
impl KnowledgeRuntime for Queries {
    async fn search(&self, _session: SessionId, query: KnowledgeQuery) -> Result<KnowledgeResults> {
        self.ask(KNOWLEDGE_QUERY_TOOL, &KnowledgeRequest::Search { query })
            .await
    }
    async fn files(
        &self,
        _session: SessionId,
        catalog: KnowledgeCatalogQuery,
    ) -> Result<KnowledgeCatalog> {
        self.ask(KNOWLEDGE_QUERY_TOOL, &KnowledgeRequest::Files { catalog })
            .await
    }
    async fn automatic_context(
        &self,
        _session: SessionId,
        _input: MessageId,
        _query: String,
    ) -> Result<Option<String>> {
        Ok(None)
    }
}
#[async_trait]
impl SessionSpendReader for Queries {
    async fn session_spend(
        &self,
        _session: SessionId,
        turn_id: Option<TurnId>,
    ) -> Result<Option<SessionSpend>> {
        self.ask(SESSION_SPEND_TOOL, &SpendRequest { turn_id })
            .await
            .map(Some)
    }
}
pub(super) fn attach(
    mut backends: HostBackends,
    material: Weak<dyn OrgMaterial>,
    session: SessionId,
    knowledge: Option<Binding>,
    spend: Option<Binding>,
) -> HostBackends {
    let previous = backends.tool_context_extensions_factory.take();
    let knowledge = knowledge.map(|binding| {
        Arc::new(KnowledgeRuntimeExt(Arc::new(Queries {
            material: material.clone(),
            session,
            binding,
        })))
    });
    let spend = spend.map(|binding| {
        Arc::new(SessionSpendReaderExt(Arc::new(Queries {
            material: material.clone(),
            session,
            binding,
        })))
    });
    backends.tool_context_extensions_factory = Some(Arc::new(move |org, id| {
        let mut extensions = previous
            .as_ref()
            .map(|factory| factory(org, id))
            .unwrap_or_default();
        if let Some(knowledge) = &knowledge {
            extensions.insert(knowledge.clone());
        }
        if let Some(spend) = &spend {
            extensions.insert(spend.clone());
        }
        extensions
    }));
    backends
}

#[cfg(test)]
#[path = "runtime_queries_tests.rs"]
mod tests;
