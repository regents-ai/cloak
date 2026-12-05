//! A chat completion asked for with `"stream": true`, read as its server-sent
//! events arrive: Venice's, and every OpenAI-compatible server's on this PC.
//! It reads as the Mac's `Venice.read` does: the text of each chunk's
//! `delta.content`, up to `[DONE]`, which must follow a finish reason of
//! `stop` or `length`, and keeps the last `usage` a chunk reports.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// What a provider counted for one reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
}

impl Tokens {
    /// The counts in an OpenAI-shaped `usage`, as the Mac reads them
    /// (`CloakChat/Near.swift:835`); `None` when it has none, or one that
    /// does not read.
    pub fn from_usage(usage: &Value) -> Option<Self> {
        Some(Self {
            input: usage.get("prompt_tokens")?.as_u64()?,
            output: usage.get("completion_tokens")?.as_u64()?,
        })
    }
}

/// A streamed reply read to `[DONE]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamedReply {
    pub text: String,
    /// What the provider counted, when a chunk reported it.
    pub tokens: Option<Tokens>,
}

/// Why a streamed reply ended without a whole answer.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ChatStreamError {
    #[error("a piece of the reply could not be read")]
    Unreadable,
    #[error("the provider ended the reply: {0}")]
    Failed(String),
    #[error("the reply broke off before it finished")]
    Unfinished,
}

/// Reads `response`'s body to `[DONE]`, handing each piece of reply text to
/// `on_text` as it arrives, and returns the whole reply.
pub(crate) async fn read_chat_stream(
    mut response: reqwest::Response,
    mut on_text: impl FnMut(&str),
) -> Result<StreamedReply, ChatStreamError> {
    let mut stream = ChatStream::default();
    while let Some(bytes) = response
        .chunk()
        .await
        .map_err(|_| ChatStreamError::Unfinished)?
    {
        let piece = stream.push(&bytes)?;
        if !piece.is_empty() {
            on_text(&piece);
        }
        if stream.done {
            break;
        }
    }
    if stream.done {
        Ok(StreamedReply {
            text: stream.text,
            tokens: stream.tokens,
        })
    } else {
        Err(ChatStreamError::Unfinished)
    }
}

/// Server-sent events from bytes as they arrive: each event's data lines,
/// joined by line feeds; comments and other fields are left out.
#[derive(Debug, Default)]
struct ChatStream {
    line: Vec<u8>,
    data: Vec<String>,
    text: String,
    finish: Option<String>,
    tokens: Option<Tokens>,
    done: bool,
}

impl ChatStream {
    /// Reads the next bytes and returns the reply text they complete.
    fn push(&mut self, bytes: &[u8]) -> Result<String, ChatStreamError> {
        let mut piece = String::new();
        for &byte in bytes {
            if self.done {
                break;
            }
            if byte != b'\n' {
                self.line.push(byte);
                continue;
            }
            if self.line.last() == Some(&b'\r') {
                self.line.pop();
            }
            let line = String::from_utf8_lossy(&self.line).into_owned();
            self.line.clear();
            if line.is_empty() {
                if !self.data.is_empty() {
                    let event = self.data.join("\n");
                    self.data.clear();
                    piece.push_str(&self.event(&event)?);
                }
            } else if let Some(value) = line.strip_prefix("data:") {
                self.data
                    .push(value.strip_prefix(' ').unwrap_or(value).to_string());
            }
        }
        Ok(piece)
    }

    /// One event's data: a chunk of the completion, or `[DONE]`.
    fn event(&mut self, event: &str) -> Result<String, ChatStreamError> {
        if event == "[DONE]" {
            return match self.finish.as_deref() {
                Some("stop" | "length") => {
                    self.done = true;
                    Ok(String::new())
                }
                other => Err(ChatStreamError::Failed(format!(
                    "finish reason {}",
                    other.unwrap_or("missing")
                ))),
            };
        }
        let chunk: Value = serde_json::from_str(event).map_err(|_| ChatStreamError::Unreadable)?;
        if let Some(error) = chunk.get("error") {
            let said = error
                .get("message")
                .or_else(|| error.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("the provider sent an error");
            return Err(ChatStreamError::Failed(said.to_string()));
        }
        let mut piece = String::new();
        for choice in chunk
            .get("choices")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(content) = choice.pointer("/delta/content").and_then(Value::as_str) {
                piece.push_str(content);
            }
            if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                self.finish = Some(reason.to_string());
            }
        }
        if let Some(tokens) = chunk.get("usage").and_then(Tokens::from_usage) {
            self.tokens = Some(tokens);
        }
        self.text.push_str(&piece);
        Ok(piece)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPLY: &str = concat!(
        ": keep-alive\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"Grüß\"},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\" dich\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\" again\"}}]}\n\n",
    );

    fn response(body: &'static str) -> reqwest::Response {
        reqwest::Response::from(http::Response::new(body))
    }

    #[tokio::test]
    async fn a_streamed_reply_reads_to_done() {
        let mut shown = String::new();
        let text = read_chat_stream(response(REPLY), |piece| shown.push_str(piece))
            .await
            .map(|reply| reply.text);
        assert_eq!(text, Ok("Grüß dich".to_string()));
        assert_eq!(shown, "Grüß dich");
    }

    #[test]
    fn bytes_cut_anywhere_show_each_piece_whole_once_its_event_ends() {
        for size in 1..=REPLY.len() {
            let mut stream = ChatStream::default();
            let mut shown = Vec::new();
            for bytes in REPLY.as_bytes().chunks(size) {
                let piece = stream.push(bytes).unwrap();
                if !piece.is_empty() {
                    shown.push(piece);
                }
            }
            assert!(stream.done);
            assert_eq!(shown.concat(), "Grüß dich");
            if size == 1 {
                assert_eq!(shown, ["Grüß", " dich"]);
            }
        }
    }

    #[tokio::test]
    async fn a_reply_that_breaks_off_or_fails_is_not_an_answer() {
        let cut = "data: {\"choices\":[{\"delta\":{\"content\":\"Grüß\"}}]}\n\n";
        let filtered = "data: {\"choices\":[{\"delta\":{\"content\":\"Grüß\"},\"finish_reason\":\"content_filter\"}]}\n\ndata: [DONE]\n\n";
        let unfinished = "data: [DONE]\n\n";
        let failed = "data: {\"error\":{\"message\":\"rate limited\"}}\n\n";
        let garbled = "data: {\"choices\":\n\n";
        assert_eq!(
            read_chat_stream(response(cut), |_| {}).await,
            Err(ChatStreamError::Unfinished)
        );
        for body in [filtered, unfinished, failed] {
            assert!(matches!(
                read_chat_stream(response(body), |_| {}).await,
                Err(ChatStreamError::Failed(_))
            ));
        }
        assert_eq!(
            read_chat_stream(response(garbled), |_| {}).await,
            Err(ChatStreamError::Unreadable)
        );
    }
}
