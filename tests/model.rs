use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use keeper::model::mock::{MockProvider, ScriptedItem};
use keeper::model::rig::RigProvider;
use keeper::model::{
    ChatMessage, CompletionRequest, CompletionResponse, Provider, Role, ToolCall, ToolSpec,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
struct FakeState {
    status: u16,
    reply: Value,
    bodies: Arc<Mutex<Vec<Value>>>,
    auth: Arc<Mutex<Option<String>>>,
}

async fn fake_handler(
    State(st): State<FakeState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    st.bodies.lock().unwrap().push(body);
    *st.auth.lock().unwrap() = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let code = StatusCode::from_u16(st.status).unwrap();
    (code, Json(st.reply.clone()))
}

async fn spawn_fake(
    status: u16,
    reply: Value,
) -> (String, Arc<Mutex<Vec<Value>>>, Arc<Mutex<Option<String>>>) {
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let auth = Arc::new(Mutex::new(None));
    let st = FakeState {
        status,
        reply,
        bodies: bodies.clone(),
        auth: auth.clone(),
    };
    let app = Router::new()
        .route("/v1/chat/completions", post(fake_handler))
        .with_state(st);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}/v1"), bodies, auth)
}

fn req() -> CompletionRequest {
    CompletionRequest {
        system: "you are keeper".into(),
        messages: vec![ChatMessage::user("hello")],
        tools: vec![ToolSpec {
            name: "list_notes".into(),
            description: "List notes".into(),
            parameters: json!({"type":"object","properties":{}}),
        }],
    }
}

#[tokio::test]
async fn scripted_returns_in_order_and_records_requests() {
    let tc = ToolCall {
        id: "c1".into(),
        name: "list_notes".into(),
        args: json!({}),
    };
    let p = MockProvider::scripted(vec![
        CompletionResponse::text("a").into(),
        CompletionResponse::tool_calls(vec![tc.clone()]).into(),
    ]);
    let r1 = p.complete(&req()).await.unwrap();
    assert_eq!(r1.text, "a");
    let r2 = p.complete(&req()).await.unwrap();
    assert_eq!(r2.tool_calls, vec![tc]);
    assert_eq!(p.requests().len(), 2);
    assert_eq!(p.requests()[0].system, "you are keeper");
    let m = ChatMessage::tool("c1", "list_notes", "res");
    assert_eq!(m.role, Role::Tool);
    assert_eq!(m.tool_call_id.as_deref(), Some("c1"));
    assert_eq!(m.tool_name.as_deref(), Some("list_notes"));
}

#[tokio::test]
async fn script_exhaustion_and_error_items() {
    let p = MockProvider::scripted(vec![ScriptedItem::Response(CompletionResponse::text(
        "once",
    ))]);
    assert!(p.complete(&req()).await.is_ok());
    let err = p.complete(&req()).await.unwrap_err();
    assert!(err.to_string().contains("exhausted"), "{err}");
    let p = MockProvider::scripted(vec![ScriptedItem::Error("boom".into())]);
    assert!(
        p.complete(&req())
            .await
            .unwrap_err()
            .to_string()
            .contains("boom")
    );
}

#[tokio::test]
async fn heuristic_rules() {
    let p = MockProvider::heuristic();
    let heartbeat = CompletionRequest {
        system: "s".into(),
        messages: vec![ChatMessage::user("[timer] Heartbeat: check commitments")],
        tools: vec![],
    };
    let r = p.complete(&heartbeat).await.unwrap();
    assert_eq!(r.text, "");
    assert!(r.tool_calls.is_empty());

    let mut remind = req();
    remind.messages = vec![ChatMessage::user(
        "Please remind me about the pricing draft",
    )];
    remind.tools.push(ToolSpec {
        name: "send_reminder".into(),
        description: "Send a nudge".into(),
        parameters: json!({"type":"object"}),
    });
    let r = p.complete(&remind).await.unwrap();
    assert_eq!(r.tool_calls.len(), 1);
    assert_eq!(r.tool_calls[0].name, "send_reminder");

    let mut no_tools = remind.clone();
    no_tools.tools = vec![];
    let r = p.complete(&no_tools).await.unwrap();
    assert!(r.tool_calls.is_empty());
    assert!(r.text.starts_with("Noted:"));

    let mut after_tool = req();
    after_tool.messages = vec![ChatMessage::tool(
        "c1",
        "send_reminder",
        "error: denied by user",
    )];
    let r = p.complete(&after_tool).await.unwrap();
    assert!(r.text.contains("won't"), "{}", r.text);
}

#[tokio::test]
async fn rig_maps_request_and_parses_tool_calls() {
    let reply = json!({
        "id": "chatcmpl-1", "object": "chat.completion", "model": "test-model",
        "choices": [{"index":0,"finish_reason":"tool_calls","message":{"role":"assistant","content":null,
            "tool_calls":[{"id":"call_abc","type":"function","function":{"name":"list_notes","arguments":"{\"a\":1}"}}]}}],
        "usage": {"prompt_tokens": 11, "completion_tokens": 7, "total_tokens": 18}
    });
    let (base, bodies, auth) = spawn_fake(200, reply).await;
    let p = RigProvider::openai_compatible(&base, "test-key", "test-model", "fireworks");
    let request = CompletionRequest {
        system: "you are keeper".into(),
        messages: vec![
            ChatMessage::user("check my notes"),
            ChatMessage::assistant(
                "",
                vec![ToolCall {
                    id: "call_1".into(),
                    name: "list_notes".into(),
                    args: json!({"a":1}),
                }],
            ),
            ChatMessage::tool("call_1", "list_notes", "result text"),
            ChatMessage::user("what did you find?"),
        ],
        tools: vec![ToolSpec {
            name: "list_notes".into(),
            description: "List notes".into(),
            parameters: json!({"type":"object","properties":{}}),
        }],
    };
    let resp = p.complete(&request).await.unwrap();
    assert_eq!(p.name(), "fireworks");
    assert_eq!(resp.text, "");
    assert_eq!(resp.tool_calls.len(), 1);
    assert_eq!(resp.tool_calls[0].id, "call_abc");
    assert_eq!(resp.tool_calls[0].name, "list_notes");
    assert_eq!(resp.tool_calls[0].args, json!({"a": 1}));
    assert_eq!((resp.usage.input_tokens, resp.usage.output_tokens), (11, 7));

    assert_eq!(*auth.lock().unwrap(), Some("Bearer test-key".to_string()));
    let bodies = bodies.lock().unwrap();
    let body = &bodies[0];
    assert_eq!(body["model"], "test-model");
    let msgs = body["messages"].as_array().unwrap();
    assert!(msgs.iter().any(|m| m["role"] == "system"));
    let assistant = msgs
        .iter()
        .find(|m| m["role"] == "assistant")
        .expect("assistant msg");
    assert_eq!(assistant["tool_calls"][0]["id"], "call_1");
    assert_eq!(assistant["tool_calls"][0]["function"]["name"], "list_notes");
    let tool = msgs.iter().find(|m| m["role"] == "tool").expect("tool msg");
    assert_eq!(tool["tool_call_id"], "call_1");
    assert!(tool["content"].as_str().unwrap().contains("result text"));
    assert_eq!(body["tools"][0]["function"]["name"], "list_notes");
}

#[tokio::test]
async fn rig_text_reply_and_http_error() {
    let reply = json!({"choices":[{"message":{"content":"hi"},"finish_reason":"stop"}]});
    let (base, _b, _a) = spawn_fake(200, reply).await;
    let p = RigProvider::openai_compatible(&base, "k", "m", "openai");
    let r = p.complete(&req()).await.unwrap();
    assert_eq!(r.text, "hi");
    assert!(r.tool_calls.is_empty());

    let (bad, _b, _a) = spawn_fake(500, json!({"error":"nope"})).await;
    let p = RigProvider::openai_compatible(&bad, "k", "m", "openai");
    let err = p.complete(&req()).await.unwrap_err();
    assert!(err.to_string().contains("rig:"), "{err}");
}
