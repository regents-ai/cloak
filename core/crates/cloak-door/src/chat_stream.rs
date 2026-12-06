//! A chat completion asked for with `"stream": true`, read as its server-sent
//! events arrive: Venice's, and every OpenAI-compatible server's on this PC.
//! It reads as the Mac's `Venice.read` does: the text of each chunk's
//! `delta.content`, up to `[DONE]`, which must follow a finish reason of
//! `stop` or `length`, and keeps the last `usage` a chunk reports. A reply
//! read for one model stops at a chunk that names another (`Venice.swift:646`).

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
    #[error("the reply came from a different model")]
    OtherModel,
}

/// A body that arrives in pieces: a response from a server on this PC, or a
/// Venice answer coming through `cloak-sender`.
pub(crate) trait Pieces {
    /// The next piece; `None` once the body has ended whole.
    async fn next_piece(&mut self) -> Result<Option<Vec<u8>>, ChatStreamError>;
}

impl Pieces for reqwest::Response {
    async fn next_piece(&mut self) -> Result<Option<Vec<u8>>, ChatStreamError> {
        let bytes = self.chunk().await.map_err(|_| ChatStreamError::Unfinished)?;
        Ok(bytes.map(|bytes| bytes.to_vec()))
    }
}

/// Reads `body` to `[DONE]`, handing each piece of reply text to `on_text`
/// as it arrives, and returns the whole reply. With `model`, a chunk may
/// name only that model.
pub(crate) async fn read_chat_stream(
    mut body: impl Pieces,
    model: Option<&str>,
    mut on_text: impl FnMut(&str),
) -> Result<StreamedReply, ChatStreamError> {
    let mut stream = ChatStream {
        model: model.map(str::to_string),
        ..ChatStream::default()
    };
    while let Some(bytes) = body.next_piece().await? {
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
    /// The model asked for, when a chunk may name no other.
    model: Option<String>,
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
        if let Some(asked) = &self.model {
            match chunk.get("model") {
                None | Some(Value::Null) => {}
                Some(Value::String(named)) if named == asked => {}
                Some(Value::String(_)) => return Err(ChatStreamError::OtherModel),
                Some(_) => return Err(ChatStreamError::Unreadable),
            }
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
        let text = read_chat_stream(response(REPLY), None, |piece| shown.push_str(piece))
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
            read_chat_stream(response(cut), None, |_| {}).await,
            Err(ChatStreamError::Unfinished)
        );
        for body in [filtered, unfinished, failed] {
            assert!(matches!(
                read_chat_stream(response(body), None, |_| {}).await,
                Err(ChatStreamError::Failed(_))
            ));
        }
        assert_eq!(
            read_chat_stream(response(garbled), None, |_| {}).await,
            Err(ChatStreamError::Unreadable)
        );
        let named = "data: {\"model\":\"m\",\"choices\":[{\"delta\":{\"content\":\"Hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        let same = read_chat_stream(response(named), Some("m"), |_| {}).await;
        assert!(same.is_ok());
        assert_eq!(
            read_chat_stream(response(named), Some("M"), |_| {}).await,
            Err(ChatStreamError::OtherModel)
        );
    }
}
