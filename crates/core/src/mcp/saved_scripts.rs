//! SavedScriptStore backed by a declared MCP runtime service.
use async_trait::async_trait;
use everruns_contracts::runtime::mcp_saved_scripts::{SavedScriptsRequest, SavedScriptsResponse};
use everruns_contracts::runtime::saved_scripts::{SavedScript, SavedScriptStore};
use std::sync::Arc;

/// Session-bound transport supplied by a host. The input is trusted runtime
/// context, never part of the request body; hosts mint exact-turn credentials.
#[async_trait]
pub trait SavedScriptsTransport: Send + Sync {
    async fn request(
        &self,
        input: Option<uuid::Uuid>,
        request: SavedScriptsRequest,
    ) -> Result<SavedScriptsResponse, String>;
}

#[derive(Clone)]
pub struct McpSavedScripts {
    transport: Arc<dyn SavedScriptsTransport>,
    input: Option<uuid::Uuid>,
}

impl McpSavedScripts {
    pub fn new(transport: Arc<dyn SavedScriptsTransport>) -> Self {
        Self {
            transport,
            input: None,
        }
    }
}

#[async_trait]
impl SavedScriptStore for McpSavedScripts {
    async fn list(&self) -> Result<Vec<SavedScript>, String> {
        // Listing is also used by unattended script triggers. It acts as the
        // session itself and never borrows a concurrently open turn's person.
        match self
            .transport
            .request(None, SavedScriptsRequest::List {})
            .await?
        {
            SavedScriptsResponse::Listed { scripts } => Ok(scripts),
            _ => Err("the saved-script service answered a different operation".into()),
        }
    }
    async fn save(&self, script: SavedScript) -> Result<SavedScript, String> {
        let input = self
            .input
            .ok_or("saving a script requires a management-authorized turn; this one has none")?;
        match self
            .transport
            .request(Some(input), SavedScriptsRequest::Save { script })
            .await?
        {
            SavedScriptsResponse::Saved { script } => Ok(script),
            _ => Err("the saved-script service answered a different operation".into()),
        }
    }
    fn for_execution(&self, input: uuid::Uuid) -> Option<Arc<dyn SavedScriptStore>> {
        Some(Arc::new(Self {
            input: Some(input),
            ..self.clone()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    struct Transport {
        calls: Mutex<Vec<(Option<uuid::Uuid>, SavedScriptsRequest)>>,
        wrong: bool,
    }
    fn script() -> SavedScript {
        SavedScript {
            name: "hello".into(),
            description: "Print hello".into(),
            input_schema: None,
            body: "echo hello".into(),
        }
    }
    #[async_trait]
    impl SavedScriptsTransport for Transport {
        async fn request(
            &self,
            input: Option<uuid::Uuid>,
            request: SavedScriptsRequest,
        ) -> Result<SavedScriptsResponse, String> {
            let save = matches!(request, SavedScriptsRequest::Save { .. });
            self.calls.lock().unwrap().push((input, request));
            if save != self.wrong {
                Ok(SavedScriptsResponse::Saved { script: script() })
            } else {
                Ok(SavedScriptsResponse::Listed {
                    scripts: vec![script()],
                })
            }
        }
    }
    #[tokio::test]
    async fn unattended_lists_and_bound_saves_use_different_authority() {
        let transport = Arc::new(Transport {
            calls: Default::default(),
            wrong: false,
        });
        let store = McpSavedScripts::new(transport.clone());
        assert!(store.save(script()).await.is_err());
        assert!(transport.calls.lock().unwrap().is_empty());
        let input = uuid::Uuid::new_v4();
        let bound = store.for_execution(input).unwrap();
        assert_eq!(bound.list().await.unwrap(), vec![script()]);
        assert_eq!(bound.save(script()).await.unwrap(), script());
        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls[0].0, None);
        assert_eq!(calls[1].0, Some(input));
    }
    #[tokio::test]
    async fn wrong_operation_responses_fail_instead_of_becoming_empty_successes() {
        let transport = Arc::new(Transport {
            calls: Default::default(),
            wrong: true,
        });
        let store = McpSavedScripts::new(transport);
        assert!(
            store
                .list()
                .await
                .unwrap_err()
                .contains("different operation")
        );
        assert!(
            store
                .for_execution(uuid::Uuid::new_v4())
                .unwrap()
                .save(script())
                .await
                .unwrap_err()
                .contains("different operation")
        );
    }
}
