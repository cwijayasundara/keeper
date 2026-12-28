use crate::model::{
    ChatMessage, CompletionRequest, CompletionResponse, Provider, ProviderError, Role, ToolCall,
    ToolSpec, Usage,
};
use async_trait::async_trait;
use rig::completion::message::{AssistantContent, AssistantMessage, CallId, Message, ToolName};
use rig::completion::{CompletionRequest as RigRequest, ToolDefinition};
use rig::providers::openai::OpenAIConfig;
use rig::providers::openai::wire::Chat;

fn map_rig_error(e: impl std::fmt::Display) -> ProviderError {
    let msg = format!("rig: {e}");
    let lower = msg.to_lowercase();
    let retryable = [
        "timeout",
        "timed out",
        "429",
        "rate limit",
        "too many requests",
        "500",
        "502",
        "503",
        "504",
        "overloaded",
        "service unavailable",
        "connection",
        "reset",
        "temporarily",
    ]
    .iter()
    .any(|k| lower.contains(k));
    if retryable {
        ProviderError::Retryable(msg)
    } else {
        ProviderError::Other(msg)
    }
}

pub struct RigProvider {
    model: rig::driver::Model<Chat>,
    name: String,
}

impl RigProvider {
    pub fn openai_compatible(
        base_url: &str,
        api_key: &str,
        model: &str,
        display_name: &str,
    ) -> RigProvider {
        let client = OpenAIConfig::new(api_key).with_base_url(base_url).client();
        RigProvider {
            model: client.chat(model),
            name: display_name.to_string(),
        }
    }
}

fn tool_name(name: &str) -> Result<ToolName, ProviderError> {
    ToolName::new(name)
        .map_err(|e| ProviderError::Other(format!("rig: invalid tool name {name}: {e}")))
}

fn to_rig_message(msg: &ChatMessage) -> Result<Message, ProviderError> {
    match msg.role {
        Role::User => Ok(Message::user(msg.content.clone())),
        Role::Assistant => {
            let mut parts: Vec<AssistantContent> = Vec::new();
            if !msg.content.is_empty() {
                parts.push(AssistantContent::text(msg.content.clone()));
            }
            for call in &msg.tool_calls {
                parts.push(AssistantContent::tool_call(
                    call.id.clone(),
                    tool_name(&call.name)?,
                    call.args.clone(),
                ));
            }
            if parts.is_empty() {
                parts.push(AssistantContent::text(String::new()));
            }
            Ok(Message::Assistant(AssistantMessage::new(parts)))
        }
        Role::Tool => {
            let call_id = msg
                .tool_call_id
                .clone()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ProviderError::Other("rig: tool message missing call id".into()))?;
            let name = msg
                .tool_name
                .clone()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ProviderError::Other("rig: tool message missing tool name".into())
                })?;
            Ok(Message::tool_result(
                CallId::from_wire(call_id),
                tool_name(&name)?,
                msg.content.clone(),
            ))
        }
    }
}

fn to_rig_tool(spec: &ToolSpec) -> Result<ToolDefinition, ProviderError> {
    Ok(ToolDefinition::new(
        tool_name(&spec.name)?,
        spec.description.clone(),
        spec.parameters.clone(),
    ))
}

fn to_rig_request(req: &CompletionRequest) -> Result<RigRequest, ProviderError> {
    let mut messages = req.messages.as_slice();
    let last = match messages.split_last() {
        Some((last, rest)) => {
            messages = rest;
            last
        }
        None => {
            let empty = Message::user("");
            let mut r = RigRequest::new(empty).preamble(req.system.clone());
            let mut tools = Vec::with_capacity(req.tools.len());
            for t in &req.tools {
                tools.push(to_rig_tool(t)?);
            }
            if !tools.is_empty() {
                r = r.tools(tools);
            }
            return Ok(r);
        }
    };
    let mut r = RigRequest::new(to_rig_message(last)?).preamble(req.system.clone());
    let mut history = Vec::with_capacity(messages.len());
    for m in messages {
        history.push(to_rig_message(m)?);
    }
    if !history.is_empty() {
        r = r.messages(history);
    }
    let mut tools = Vec::with_capacity(req.tools.len());
    for t in &req.tools {
        tools.push(to_rig_tool(t)?);
    }
    if !tools.is_empty() {
        r = r.tools(tools);
    }
    Ok(r)
}

fn map_response(
    resp: &rig::completion::CompletionResponse,
) -> Result<CompletionResponse, ProviderError> {
    let text = AssistantContent::concat_text(&resp.choice);
    let tool_calls: Vec<ToolCall> = resp
        .choice
        .iter()
        .filter_map(AssistantContent::as_tool_call)
        .map(|tc| ToolCall {
            id: tc.id.to_string(),
            name: tc.function.name.to_string(),
            args: tc.function.arguments_value(),
        })
        .collect();
    if let Some(error) = &resp.error
        && tool_calls.is_empty()
    {
        return Err(map_rig_error(format!("turn failed: {error}")));
    }
    if resp.choice.is_empty() && tool_calls.is_empty() && text.is_empty() {
        return Ok(CompletionResponse::silent());
    }
    Ok(CompletionResponse {
        text,
        tool_calls,
        usage: Usage {
            input_tokens: resp.usage.input_tokens.unwrap_or(0) as u32,
            output_tokens: resp.usage.output_tokens.unwrap_or(0) as u32,
        },
    })
}

#[async_trait]
impl Provider for RigProvider {
    async fn complete(&self, req: &CompletionRequest) -> Result<CompletionResponse, ProviderError> {
        let rig_req = to_rig_request(req)?;
        let resp = self.model.call(rig_req).await.map_err(map_rig_error)?;
        map_response(&resp)
    }

    async fn stream(
        &self,
        req: &CompletionRequest,
        on_delta: &(dyn Fn(&str) + Send + Sync),
    ) -> Result<CompletionResponse, ProviderError> {
        use futures_util::StreamExt;
        use rig::streaming::{Item, StreamEvent};
        let rig_req = to_rig_request(req)?;
        let mut streamed = self.model.stream(rig_req).map_err(map_rig_error)?;
        while let Some(item) = streamed.next().await {
            match item {
                Ok(Item::Event(StreamEvent::Text { text, .. })) => {
                    if !text.is_empty() {
                        on_delta(&text);
                    }
                }
                Ok(_) => {}
                Err(e) => return Err(map_rig_error(e)),
            }
        }
        let resp = streamed.finish().await.map_err(map_rig_error)?;
        map_response(&resp)
    }

    fn name(&self) -> &str {
        &self.name
    }
}
