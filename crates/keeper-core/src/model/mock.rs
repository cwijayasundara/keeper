use crate::model::{
    ChatMessage, CompletionRequest, CompletionResponse, Provider, ProviderError, Role, ToolCall,
};
use async_trait::async_trait;
use serde_json::json;
use std::sync::Mutex;

#[derive(Clone, Debug)]
pub enum ScriptedItem {
    Response(CompletionResponse),
    Error(String),
    RetryableError(String),
}

impl From<CompletionResponse> for ScriptedItem {
    fn from(r: CompletionResponse) -> Self {
        ScriptedItem::Response(r)
    }
}

enum Mode {
    Scripted(Mutex<Vec<ScriptedItem>>),
    Heuristic,
}

pub struct MockProvider {
    mode: Mode,
    name: String,
    requests: Mutex<Vec<CompletionRequest>>,
}

impl MockProvider {
    pub fn scripted(items: Vec<ScriptedItem>) -> MockProvider {
        MockProvider {
            mode: Mode::Scripted(Mutex::new(items)),
            name: "mock-scripted".to_string(),
            requests: Mutex::new(Vec::new()),
        }
    }

    pub fn heuristic() -> MockProvider {
        MockProvider {
            mode: Mode::Heuristic,
            name: "mock-heuristic".to_string(),
            requests: Mutex::new(Vec::new()),
        }
    }

    pub fn requests(&self) -> Vec<CompletionRequest> {
        self.requests.lock().unwrap().clone()
    }

    pub fn set_responses(&self, items: Vec<ScriptedItem>) {
        if let Mode::Scripted(cur) = &self.mode {
            *cur.lock().unwrap() = items;
        }
    }
}

fn truncate(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn heuristic_response(req: &CompletionRequest) -> CompletionResponse {
    let last = req.messages.last();
    match last {
        Some(m) if m.role == Role::Tool => {
            let content = &m.content;
            if content.starts_with("error:") || content.to_lowercase().contains("denied") {
                CompletionResponse::text("Understood — I won't do that.")
            } else {
                CompletionResponse::text(&format!("Done: {}", truncate(content, 80)))
            }
        }
        Some(m) => {
            let text = m.content.to_lowercase();
            if text.contains("heartbeat") {
                return CompletionResponse::silent();
            }
            if text.contains("remind") && req.tools.iter().any(|t| t.name == "send_reminder") {
                return CompletionResponse::tool_calls(vec![ToolCall::new(
                    "send_reminder",
                    json!({"commitment": "pricing draft", "note": "Follow up on the pricing draft"}),
                )]);
            }
            CompletionResponse::text(&format!("Noted: {}", truncate(&m.content, 80)))
        }
        None => CompletionResponse::text("Noted: (empty)"),
    }
}

fn chunks(text: &str) -> Vec<&str> {
    // Split on word boundaries keeping trailing spaces so joining reproduces the text exactly.
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b' ' || bytes[i] == b'\n' {
            while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\n') {
                i += 1;
            }
            out.push(&text[start..i]);
            start = i;
        } else {
            i += 1;
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

impl MockProvider {
    fn next(&self, req: &CompletionRequest) -> Result<CompletionResponse, ProviderError> {
        self.requests.lock().unwrap().push(req.clone());
        match &self.mode {
            Mode::Heuristic => Ok(heuristic_response(req)),
            Mode::Scripted(items) => {
                let mut items = items.lock().unwrap();
                if items.is_empty() {
                    return Err(ProviderError::Other("mock script exhausted".into()));
                }
                match items.remove(0) {
                    ScriptedItem::Response(r) => Ok(r),
                    ScriptedItem::Error(e) => Err(ProviderError::Other(e)),
                    ScriptedItem::RetryableError(e) => Err(ProviderError::Retryable(e)),
                }
            }
        }
    }
}

#[async_trait]
impl Provider for MockProvider {
    async fn complete(&self, req: &CompletionRequest) -> Result<CompletionResponse, ProviderError> {
        self.next(req)
    }

    async fn stream(
        &self,
        req: &CompletionRequest,
        on_delta: &(dyn Fn(&str) + Send + Sync),
    ) -> Result<CompletionResponse, ProviderError> {
        static DELAY_MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        let delay = *DELAY_MS.get_or_init(|| {
            std::env::var("KEEPER_MOCK_DELAY_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0)
        });
        let resp = self.next(req)?;
        let parts = chunks(&resp.text);
        for (i, chunk) in parts.iter().enumerate() {
            if delay > 0 && i > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            }
            on_delta(chunk);
        }
        Ok(resp)
    }

    fn name(&self) -> &str {
        &self.name
    }
}

#[allow(dead_code)]
fn _assert_message_types(_: ChatMessage) {}
