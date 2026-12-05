use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use zterm_core::{ai_chat_stream, AiStreamSink, ChatMessage, CoreError, Vault};

struct Sink {
    deltas: Mutex<Vec<String>>,
    cancel_after: Option<usize>,
    cancelled: AtomicBool,
}

impl Sink {
    fn new(cancel_after: Option<usize>) -> Arc<Self> {
        Arc::new(Self { deltas: Mutex::new(Vec::new()), cancel_after, cancelled: AtomicBool::new(false) })
    }

    fn text(&self) -> String {
        self.deltas.lock().unwrap().concat()
    }
}

impl AiStreamSink for Sink {
    fn on_delta(&self, text: String) {
        let mut deltas = self.deltas.lock().unwrap();
        deltas.push(text);
        if self.cancel_after == Some(deltas.len()) {
            self.cancelled.store(true, Ordering::SeqCst);
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

struct Mock {
    port: u16,
    request: Arc<Mutex<Vec<u8>>>,
    task: tokio::task::JoinHandle<()>,
}

async fn start_mock(response: Vec<u8>, split_at: Option<usize>) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let request = Arc::new(Mutex::new(Vec::new()));
    let seen = request.clone();
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = Vec::new();
        let mut tmp = [0u8; 8192];
        loop {
            let n = socket.read(&mut tmp).await.unwrap();
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(head_end) = find(&buf, b"\r\n\r\n").map(|p| p + 4) {
                let head = String::from_utf8_lossy(&buf[..head_end]).to_ascii_lowercase();
                let len = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if buf.len() >= head_end + len {
                    break;
                }
            }
        }
        *seen.lock().unwrap() = buf;
        if let Some(split) = split_at {
            let _ = socket.write_all(&response[..split]).await;
            let _ = socket.flush().await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            let _ = socket.write_all(&response[split..]).await;
        } else {
            socket.write_all(&response).await.unwrap();
        }
        let _ = socket.shutdown().await;
    });
    Mock { port, request, task }
}

fn http(status: u16, reason: &str, content_type: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn sse(events: &[&str]) -> Vec<u8> {
    let body: String = events.iter().map(|e| format!("{e}\n\n")).collect();
    http(200, "OK", "text/event-stream", &body)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn test_vault() -> (Arc<Vault>, String) {
    let path = std::env::temp_dir().join(format!("zterm-ai-test-{}.zterm", uuid::Uuid::new_v4()));
    let path = path.to_string_lossy().into_owned();
    let vault = Vault::create(path.clone(), "test-password-123".into()).unwrap();
    (vault, path)
}

fn user(text: &str) -> ChatMessage {
    ChatMessage { role: "user".into(), content: text.into() }
}

#[tokio::test(flavor = "multi_thread")]
async fn openai_streaming_and_request_shape() {
    let mock = start_mock(
        sse(&[
            r#"data: {"choices":[{"delta":{"content":"Halo"}}]}"#,
            r#"data: {"choices":[{"delta":{"content":" dunia"}}]}"#,
            "data: [DONE]",
        ]),
        None,
    )
    .await;
    let (vault, path) = test_vault();
    vault.set_ai_settings("openai".into(), format!("http://127.0.0.1:{}/v1", mock.port), "test-model".into()).unwrap();
    vault.set_ai_api_key(Some("sk-test".into())).unwrap();

    let sink = Sink::new(None);
    let answer = ai_chat_stream(
        vault,
        vec![user("Halo")],
        Some("total 4\ndrwxr-xr-x 2 root root".into()),
        sink.clone(),
    )
    .await
    .unwrap();
    assert_eq!(answer, "Halo dunia");
    assert_eq!(sink.text(), "Halo dunia");

    mock.task.await.unwrap();
    let raw = mock.request.lock().unwrap().clone();
    let head_end = find(&raw, b"\r\n\r\n").unwrap() + 4;
    let head = String::from_utf8_lossy(&raw[..head_end]).to_ascii_lowercase();
    let body: serde_json::Value = serde_json::from_slice(&raw[head_end..]).unwrap();
    assert!(head.starts_with("post /v1/chat/completions "), "{head}");
    assert!(head.contains("authorization: bearer sk-test"), "{head}");
    assert_eq!(body["model"], "test-model");
    assert_eq!(body["stream"], true);
    assert_eq!(body["messages"][1]["role"], "user");
    assert!(body["messages"][0]["content"].as_str().unwrap().contains("total 4"));
    let _ = std::fs::remove_file(path);
}

#[tokio::test(flavor = "multi_thread")]
async fn anthropic_streaming_uses_messages_api() {
    let mock = start_mock(
        sse(&[
            r#"event: message_start
data: {"type":"message_start"}"#,
            r#"event: content_block_delta
data: {"type":"content_block_delta","delta":{"type":"text_delta","text":"Hai"}}"#,
            r#"event: message_stop
data: {"type":"message_stop"}"#,
        ]),
        None,
    )
    .await;
    let (vault, path) = test_vault();
    vault.set_ai_settings("anthropic".into(), format!("http://127.0.0.1:{}", mock.port), "claude-test".into()).unwrap();
    vault.set_ai_api_key(Some("sk-ant".into())).unwrap();

    let sink = Sink::new(None);
    let answer = ai_chat_stream(vault, vec![user("Hai")], None, sink.clone()).await.unwrap();
    assert_eq!(answer, "Hai");
    assert_eq!(sink.text(), "Hai");

    mock.task.await.unwrap();
    let raw = mock.request.lock().unwrap().clone();
    let head_end = find(&raw, b"\r\n\r\n").unwrap() + 4;
    let head = String::from_utf8_lossy(&raw[..head_end]).to_ascii_lowercase();
    let body: serde_json::Value = serde_json::from_slice(&raw[head_end..]).unwrap();
    assert!(head.starts_with("post /v1/messages "), "{head}");
    assert!(head.contains("x-api-key: sk-ant"), "{head}");
    assert!(head.contains("anthropic-version: 2023-06-01"), "{head}");
    assert_eq!(body["system"].as_str().unwrap().contains("<terminal_context>"), false);
    let _ = std::fs::remove_file(path);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancellation_stops_mid_stream() {
    let response = sse(&[
        r#"data: {"choices":[{"delta":{"content":"satu"}}]}"#,
        r#"data: {"choices":[{"delta":{"content":"dua"}}]}"#,
    ]);
    let head_end = find(&response, b"\r\n\r\n").unwrap() + 4;
    let first_event_end = find(&response[head_end..], b"\n\n").unwrap() + head_end + 2;
    let mock = start_mock(response, Some(first_event_end)).await;
    let (vault, path) = test_vault();
    vault.set_ai_settings("openai".into(), format!("http://127.0.0.1:{}/v1", mock.port), "m".into()).unwrap();
    vault.set_ai_api_key(Some("sk".into())).unwrap();

    let sink = Sink::new(Some(1));
    let err = ai_chat_stream(vault, vec![user("Halo")], None, sink.clone()).await.unwrap_err();
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");
    assert_eq!(sink.text(), "satu");
    let _ = std::fs::remove_file(path);
}

#[tokio::test(flavor = "multi_thread")]
async fn http_error_is_sanitized() {
    let mock = start_mock(
        http(400, "Bad Request", "application/json", r#"{"error":{"message":"bad key sk-secret"}}"#),
        None,
    )
    .await;
    let (vault, path) = test_vault();
    vault.set_ai_settings("openai".into(), format!("http://127.0.0.1:{}/v1", mock.port), "m".into()).unwrap();
    vault.set_ai_api_key(Some("sk-secret".into())).unwrap();

    let sink = Sink::new(None);
    let err = ai_chat_stream(vault, vec![user("Halo")], None, sink).await.unwrap_err();
    let CoreError::Ai { msg } = &err else { panic!("expected Ai, got {err:?}") };
    assert!(msg.contains("HTTP 400"), "{msg}");
    assert!(!msg.contains("sk-secret"), "{msg}");
    mock.task.await.unwrap();
    let _ = std::fs::remove_file(path);
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_key_and_model_are_reported() {
    let (vault, path) = test_vault();
    let sink = Sink::new(None);
    let err = ai_chat_stream(vault.clone(), vec![user("Halo")], None, sink.clone()).await.unwrap_err();
    assert!(matches!(err, CoreError::Ai { .. }), "{err:?}");

    vault.set_ai_settings("openai".into(), "".into(), "m".into()).unwrap();
    let err = ai_chat_stream(vault, vec![user("Halo")], None, sink).await.unwrap_err();
    let CoreError::Ai { msg } = &err else { panic!("expected Ai, got {err:?}") };
    assert!(msg.contains("kunci API"), "{msg}");
    let _ = std::fs::remove_file(path);
}

#[test]
fn ai_settings_roundtrip_and_key_rules() {
    let (vault, path) = test_vault();
    assert_eq!(vault.ai_settings().provider, "anthropic");
    assert!(!vault.ai_settings().has_key);

    vault.set_ai_settings("openai".into(), "https://api.example.com/v1".into(), "m1".into()).unwrap();
    vault.set_ai_api_key(Some("sk-abc".into())).unwrap();
    let view = vault.ai_settings();
    assert_eq!(view.provider, "openai");
    assert_eq!(view.model, "m1");
    assert!(view.has_key);

    // Ganti model pada penyedia yang sama: kunci dipertahankan.
    vault.set_ai_settings("openai".into(), "https://api.example.com/v1".into(), "m2".into()).unwrap();
    assert!(vault.ai_settings().has_key);

    // Ganti penyedia: kunci lama tidak dikirim ke penyedia lain.
    vault.set_ai_settings("anthropic".into(), "".into(), "claude-test".into()).unwrap();
    assert!(!vault.ai_settings().has_key);

    // Simpan ulang dan pastikan bertahan setelah vault dibuka lagi.
    vault.set_ai_api_key(Some("sk-ant".into())).unwrap();
    drop(vault);
    let reopened = Vault::unlock(path.clone(), "test-password-123".into()).unwrap();
    let view = reopened.ai_settings();
    assert_eq!(view.provider, "anthropic");
    assert_eq!(view.model, "claude-test");
    assert!(view.has_key);

    // HTTP biasa hanya untuk host lokal.
    assert!(reopened.set_ai_settings("openai".into(), "http://example.com/v1".into(), "m".into()).is_err());
    assert!(reopened.set_ai_settings("openai".into(), "http://192.168.1.4:11434/v1".into(), "m".into()).is_ok());
    let _ = std::fs::remove_file(path);
}
