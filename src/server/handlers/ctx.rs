//! Context-mode tool handlers (ctx_execute, ctx_fetch).
//!
//! Each handler delegates to the corresponding module's entry point,
//! translating MCP params into the module's request type and formatting
//! the result (or error) as a user-facing string.
//!
//! Note: ctx_resume logic has been merged into memory(action=recall).
//! Note: ctx_meta logic has been merged into system(action=compress|doctor|stats).

use crate::ctx_execute::{self, ExecuteRequest, ScriptLang};
use crate::ctx_fetch::{self, FetchRequest};
use crate::envelope::Origin;

use super::super::params::{CtxExecuteParams, CtxFetchParams};
use super::super::McpServer;

impl McpServer {
    /// Handle the ctx_execute tool — sandboxed script execution.
    pub async fn handle_ctx_execute(&self, params: CtxExecuteParams) -> String {
        let lang = match params.lang.to_lowercase().as_str() {
            "bash" | "sh" | "shell" => ScriptLang::Bash,
            "python" | "python3" | "py" => ScriptLang::Python,
            other => {
                return format!("❌ Invalid lang '{}'. Use 'bash' or 'python'.", other);
            }
        };

        let handle_store = match &self.state.handle_store {
            Some(store) => store.clone(),
            None => {
                return "❌ ctx_execute not configured: handle store not initialized.".to_string();
            }
        };

        let req = ExecuteRequest {
            lang,
            script: params.script,
            timeout_ms: params.timeout_ms,
        };

        let origin = self.make_origin("ctx_execute");

        match ctx_execute::ctx_execute(req, handle_store.as_ref(), origin) {
            Ok(response) => {
                let summary = &response.envelope.payload.summary;
                let data = response
                    .envelope
                    .payload
                    .data
                    .as_ref()
                    .map(|v| serde_json::to_string_pretty(v).unwrap_or_default())
                    .unwrap_or_else(|| "[handle mode — use ctx_fetch to retrieve]".to_string());
                format!("✅ {summary}\n\n{data}")
            }
            Err(e) => format!("❌ ctx_execute error: {e}"),
        }
    }

    /// Handle the ctx_fetch tool — resolve an execution artifact handle.
    pub async fn handle_ctx_fetch(&self, params: CtxFetchParams) -> String {
        let handle_store = match &self.state.handle_store {
            Some(store) => store.clone(),
            None => {
                return "❌ ctx_fetch not configured: handle store not initialized.".to_string();
            }
        };

        let req = FetchRequest {
            doc_id: params.handle,
        };

        match ctx_fetch::ctx_fetch(req, handle_store.as_ref()) {
            Ok(response) => {
                let summary = &response.envelope.payload.summary;
                let data = response
                    .envelope
                    .payload
                    .data
                    .as_ref()
                    .map(|v| serde_json::to_string_pretty(v).unwrap_or_default())
                    .unwrap_or_else(|| "[no data]".to_string());
                format!("✅ {summary}\n\n{data}")
            }
            Err(e) => format!("❌ ctx_fetch error: {e}"),
        }
    }

    /// Build an `Origin` for the given tool name.
    pub(crate) fn make_origin(&self, agent: &str) -> Origin {
        Origin {
            tool: "openkb".to_string(),
            agent: agent.to_string(),
            project: Some(self.state.project_name.clone()),
        }
    }
}
