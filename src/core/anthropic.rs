//! Claude API provider: streams directly from the Anthropic Messages API with an
//! API key kept in the OS credential store. Unlike the Claude Code provider it
//! starts no process per answer, so the first word arrives in well under a second.
//!
//! The session reference (metadata and background) is marked for prompt caching,
//! so a long resume or job description is not reprocessed for every question.
use crate::core::{
    context,
    ollama::{ChatRequest, ChatResult, TokenEvent},
};
use futures_util::{
    future::{AbortHandle, Abortable},
    StreamExt,
};
use keyring::{Entry, Error as KeyringError};
use reqwest::Client;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

const ENDPOINT: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2023-06-01";
const KEY_ACCOUNT: &str = "anthropic-api-key";
const MAX_EVENT: usize = 512 * 1024;
const MAX_ANSWER: usize = 200_000;
pub const MODELS: &[(&str, &str)] = &[
    ("claude-haiku-5-5", "Claude Haiku 5.5 · fastest"),
    ("claude-sonnet-5-5", "Claude Sonnet 5.5 · stronger"),
];

pub struct AnthropicService {
    client: Client,
    keyring_service: String,
    requests: Mutex<HashMap<String, AbortHandle>>,
}

fn validate_key(key: &str) -> Result<(), String> {
    let key = key.trim();
    if !key.starts_with("sk-ant-")
        || key.len() < 24
        || key.len() > 256
        || !key.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
    {
        return Err("Enter an Anthropic API key (it starts with sk-ant-).".into());
    }
    Ok(())
}

fn validate_model(model: &str) -> Result<(), String> {
    if !model.starts_with("claude-")
        || model.len() > 128
        || !model.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    {
        return Err("Choose a Claude model, such as claude-haiku-5-5.".into());
    }
    Ok(())
}

impl AnthropicService {
    pub fn new(keyring_service: &str) -> Result<Self, String> {
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(180))
            .build()
            .map_err(|_| "The Claude API client could not be initialized.".to_owned())?;
        Ok(Self {
            client,
            keyring_service: keyring_service.to_owned(),
            requests: Mutex::new(HashMap::new()),
        })
    }

    fn credential(&self) -> Result<Entry, String> {
        Entry::new(&self.keyring_service, KEY_ACCOUNT)
            .map_err(|_| "Secure credential storage is unavailable.".to_owned())
    }

    pub fn configured(&self) -> Result<bool, String> {
        match self.credential()?.get_password() {
            Ok(key) => Ok(validate_key(&key).is_ok()),
            Err(KeyringError::NoEntry) => Ok(false),
            Err(_) => Err("Secure credential storage is unavailable.".into()),
        }
    }

    pub fn save_key(&self, key: &str) -> Result<(), String> {
        validate_key(key)?;
        self.credential()?
            .set_password(key.trim())
            .map_err(|_| "The API key could not be saved in secure credential storage.".to_owned())
    }

    pub fn delete_key(&self) -> Result<(), String> {
        match self.credential()?.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(_) => Err("The API key could not be removed from secure credential storage.".into()),
        }
    }

    pub async fn chat<F>(&self, request: ChatRequest, on_token: F) -> Result<ChatResult, String>
    where
        F: Fn(TokenEvent) + Send + Sync,
    {
        context::validate_request(&request)?;
        validate_model(&request.model)?;
        let (abort, registration) = AbortHandle::new_pair();
        {
            let mut requests = self
                .requests
                .lock()
                .map_err(|_| "The Claude API service is unavailable.")?;
            if requests.contains_key(&request.request_id) {
                return Err("This answer is already running.".into());
            }
            if requests.len() >= 2 {
                return Err("Please wait for the current answers to finish.".into());
            }
            requests.insert(request.request_id.clone(), abort);
        }
        let id = request.request_id.clone();
        let result = tokio::time::timeout(
            Duration::from_secs(180),
            Abortable::new(self.chat_inner(request, on_token), registration),
        )
        .await;
        if let Ok(mut requests) = self.requests.lock() {
            requests.remove(&id);
        }
        match result {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("Answer generation was cancelled.".into()),
            Err(_) => Err("Claude took too long to respond. Try again.".into()),
        }
    }

    async fn chat_inner<F>(&self, request: ChatRequest, on_token: F) -> Result<ChatResult, String>
    where
        F: Fn(TokenEvent) + Send + Sync,
    {
        let started = Instant::now();
        let key = match self.credential()?.get_password() {
            Ok(key) => key,
            Err(KeyringError::NoEntry) => {
                return Err("Add your Anthropic API key in Settings to use the Claude API.".into())
            }
            Err(_) => return Err("Secure credential storage is unavailable.".into()),
        };
        validate_key(&key)?;
        let body = request_body(&request);
        let response = self
            .client
            .post(ENDPOINT)
            .header("x-api-key", key.trim())
            .header("anthropic-version", API_VERSION)
            .json(&body)
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() || error.is_connect() {
                    "Cannot reach the Claude API. Check your internet connection.".to_string()
                } else {
                    "The Claude API request failed. Try again.".to_string()
                }
            })?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let text = response.text().await.unwrap_or_default();
            return Err(api_error(status, &text));
        }
        let mut stream = response.bytes_stream();
        let mut parser = SseParser::default();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| "The Claude API stream was interrupted.".to_string())?;
            for token in parser.feed(&chunk)? {
                on_token(TokenEvent {
                    request_id: request.request_id.clone(),
                    token,
                });
            }
            if parser.done {
                break;
            }
        }
        if parser.text.trim().is_empty() {
            return Err("Claude returned no answer. Try again.".into());
        }
        Ok(ChatResult {
            text: parser.text,
            model: request.model,
            duration_ms: started.elapsed().as_millis(),
        })
    }

    pub fn cancel(&self, request_id: &str) -> Result<(), String> {
        if let Some(handle) = self
            .requests
            .lock()
            .map_err(|_| "The Claude API service is unavailable.")?
            .get(request_id)
        {
            handle.abort();
        }
        Ok(())
    }

    pub fn shutdown(&self) {
        if let Ok(mut requests) = self.requests.lock() {
            for handle in requests.values() {
                handle.abort();
            }
            requests.clear();
        }
    }
}

fn request_body(request: &ChatRequest) -> Value {
    let summary = request.kind.as_deref() == Some("summary");
    let parts = context::prompt_parts(request);
    json!({
        "model": request.model,
        "max_tokens": if summary { 1_500 } else { 450 },
        "stream": true,
        "temperature": if summary { 0.3 } else { 0.5 },
        "system": [
            {"type": "text", "text": parts.system},
            {"type": "text", "text": parts.reference, "cache_control": {"type": "ephemeral"}}
        ],
        "messages": [{"role": "user", "content": parts.dynamic}]
    })
}

fn api_error(status: u16, body: &str) -> String {
    let kind = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| value["error"]["type"].as_str().map(str::to_string));
    match (status, kind.as_deref()) {
        (401, _) | (_, Some("authentication_error")) => {
            "The Claude API rejected the key. Check it in Settings.".into()
        }
        (403, _) | (_, Some("permission_error")) => {
            "This API key cannot use the selected Claude model.".into()
        }
        (404, _) | (_, Some("not_found_error")) => {
            "The selected Claude model is not available. Choose another in Settings.".into()
        }
        (429, _) | (_, Some("rate_limit_error")) => {
            "The Claude API is rate limiting requests. Wait a moment and try again.".into()
        }
        (529, _) | (_, Some("overloaded_error")) => {
            "The Claude API is busy right now. Try again in a moment.".into()
        }
        (400, _) => "The Claude API could not process this request. Shorten the background and try again.".into(),
        _ => format!("The Claude API returned HTTP {status}. Try again."),
    }
}

/// Server-sent events: `event:` / `data:` lines separated by blank lines.
#[derive(Default)]
struct SseParser {
    buffer: Vec<u8>,
    text: String,
    done: bool,
}

impl SseParser {
    fn feed(&mut self, bytes: &[u8]) -> Result<Vec<String>, String> {
        self.buffer.extend_from_slice(bytes);
        if self.buffer.len() > MAX_EVENT * 2 {
            return Err("The Claude API sent an oversized event.".into());
        }
        let mut tokens = Vec::new();
        while let Some(end) = find_event_end(&self.buffer) {
            let event: Vec<u8> = self.buffer.drain(..end.0).collect();
            self.buffer.drain(..end.1);
            let event = String::from_utf8_lossy(&event);
            let data: String = event
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(str::trim_start)
                .collect::<Vec<_>>()
                .join("\n");
            if data.is_empty() {
                continue;
            }
            let value: Value =
                serde_json::from_str(&data).map_err(|_| "The Claude API sent an invalid event.")?;
            match value["type"].as_str() {
                Some("content_block_delta") if value["delta"]["type"] == "text_delta" => {
                    if let Some(text) = value["delta"]["text"].as_str() {
                        if self.text.len() + text.len() > MAX_ANSWER {
                            return Err("The answer exceeded the size limit.".into());
                        }
                        self.text.push_str(text);
                        tokens.push(text.to_string());
                    }
                }
                Some("message_stop") => self.done = true,
                Some("error") => {
                    let kind = value["error"]["type"].as_str().unwrap_or_default();
                    return Err(api_error(if kind == "overloaded_error" { 529 } else { 500 }, &data));
                }
                _ => {}
            }
        }
        Ok(tokens)
    }
}

/// Returns (event length, separator length) for the first complete event.
fn find_event_end(buffer: &[u8]) -> Option<(usize, usize)> {
    let lf = buffer.windows(2).position(|window| window == b"\n\n").map(|i| (i, 2));
    let crlf = buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|i| (i, 4));
    match (lf, crlf) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (a, b) => a.or(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_text_deltas_across_split_chunks_and_stops() {
        let mut parser = SseParser::default();
        let events = concat!(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"- Lead\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\" with impact\"}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
        );
        let (first, second) = events.as_bytes().split_at(120);
        let mut tokens = parser.feed(first).unwrap();
        tokens.extend(parser.feed(second).unwrap());
        assert_eq!(tokens, ["- Lead", " with impact"]);
        assert_eq!(parser.text, "- Lead with impact");
        assert!(parser.done);
    }

    #[test]
    fn stream_errors_and_http_errors_are_explained() {
        let mut parser = SseParser::default();
        let error = parser
            .feed(b"event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n")
            .unwrap_err();
        assert!(error.contains("busy"));
        assert!(api_error(401, "").contains("rejected the key"));
        assert!(api_error(404, r#"{"error":{"type":"not_found_error"}}"#).contains("not available"));
    }

    #[test]
    fn the_background_is_cached_and_the_question_comes_last() {
        let request = ChatRequest {
            request_id: "r".into(),
            model: "claude-haiku-5-5".into(),
            question: "Why Rust?".into(),
            context: "Resume: ten years of systems work.".into(),
            ..Default::default()
        };
        let body = request_body(&request);
        assert_eq!(body["system"][1]["cache_control"]["type"], "ephemeral");
        assert!(body["system"][1]["text"].as_str().unwrap().contains("Resume"));
        assert!(body["messages"][0]["content"].as_str().unwrap().contains("Why Rust?"));
        assert_eq!(body["max_tokens"], 450);
    }

    #[test]
    fn keys_and_models_are_validated() {
        assert!(validate_key("sk-ant-api03-abcdefghijklmnopqrstuvwxyz").is_ok());
        assert!(validate_key("sk-openai-123").is_err());
        assert!(validate_key("sk-ant-short").is_err());
        assert!(validate_model("claude-haiku-5-5").is_ok());
        assert!(validate_model("gpt-4o").is_err());
        assert!(validate_model("claude-x/../../etc").is_err());
    }
}
