//! Streaming SSE parser for OpenAI-compatible chat completions (including Venice dual-currency `cost`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
}

impl Tokens {
    pub fn from_usage(usage: &Value) -> Option<Self> {
        Some(Self { input: usage.get("prompt_tokens")?.as_u64()?, output: usage.get("completion_tokens")?.as_u64()? })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceCost {
    pub usd: Option<f64>,
    pub diem: Option<f64>,
}

impl VeniceCost {
    fn parse_non_negative(v: Option<&Value>) -> Option<f64> {
        let num = match v {
            Some(Value::Number(n)) => n.as_f64()?,
            Some(Value::String(s)) => s.trim().parse::<f64>().ok()?,
            _ => return None,
        };
        (num.is_finite() && num >= 0.0).then_some(num)
    }

    pub fn from_value(cost: &Value) -> Option<Self> {
        let (usd, diem) = (Self::parse_non_negative(cost.get("usd")), Self::parse_non_negative(cost.get("diem")));
        (usd.is_some() || diem.is_some()).then_some(Self { usd, diem })
    }

    pub fn from_completion_json(bytes: &[u8]) -> Option<Self> {
        Self::from_value(serde_json::from_slice::<Value>(bytes).ok()?.get("cost")?)
    }

    pub fn has_reported_component(&self) -> bool { self.usd.is_some() || self.diem.is_some() }
    pub fn diem_micro_units(&self) -> Option<u64> { self.diem.filter(|&d| d > 0.0).map(|d| (d * 1_000_000.0).round() as u64) }
    pub fn usd_micro_units(&self) -> Option<u64> { self.usd.filter(|&u| u > 0.0).map(|u| (u * 1_000_000.0).round() as u64) }

    pub fn total_compute_micro_usd(&self) -> Option<u64> {
        self.has_reported_component().then(|| self.diem_micro_units().unwrap_or(0).saturating_add(self.usd_micro_units().unwrap_or(0)))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StreamedReply {
    pub text: String,
    pub tokens: Option<Tokens>,
    pub cost: Option<VeniceCost>,
}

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

pub(crate) trait Pieces {
    async fn next_piece(&mut self) -> Result<Option<Vec<u8>>, ChatStreamError>;
}

impl Pieces for reqwest::Response {
    async fn next_piece(&mut self) -> Result<Option<Vec<u8>>, ChatStreamError> {
        Ok(self.chunk().await.map_err(|_| ChatStreamError::Unfinished)?.map(|b| b.to_vec()))
    }
}

pub(crate) async fn read_chat_stream(
    mut body: impl Pieces,
    model: Option<&str>,
    mut on_text: impl FnMut(&str),
) -> Result<StreamedReply, ChatStreamError> {
    let mut stream = ChatStream { model: model.map(str::to_string), ..ChatStream::default() };
    while let Some(bytes) = body.next_piece().await? {
        let piece = stream.push(&bytes)?;
        if !piece.is_empty() { on_text(&piece); }
        if stream.done { break; }
    }
    stream.done
        .then_some(StreamedReply { text: stream.text, tokens: stream.tokens, cost: stream.cost })
        .ok_or(ChatStreamError::Unfinished)
}

#[derive(Debug, Default)]
struct ChatStream {
    model: Option<String>,
    line: Vec<u8>,
    data: Vec<String>,
    text: String,
    finish: Option<String>,
    tokens: Option<Tokens>,
    cost: Option<VeniceCost>,
    done: bool,
}

impl ChatStream {
    fn push(&mut self, bytes: &[u8]) -> Result<String, ChatStreamError> {
        let mut piece = String::new();
        for &byte in bytes {
            if self.done { break; }
            if byte != b'\n' { self.line.push(byte); continue; }
            if self.line.last() == Some(&b'\r') { self.line.pop(); }
            let line = String::from_utf8_lossy(&self.line).into_owned();
            self.line.clear();
            if line.is_empty() {
                if !self.data.is_empty() {
                    let event = self.data.join("\n");
                    self.data.clear();
                    piece.push_str(&self.event(&event)?);
                }
            } else if let Some(v) = line.strip_prefix("data:") {
                self.data.push(v.strip_prefix(' ').unwrap_or(v).to_string());
            }
        }
        Ok(piece)
    }

    fn event(&mut self, event: &str) -> Result<String, ChatStreamError> {
        if event == "[DONE]" {
            return match self.finish.as_deref() {
                Some("stop" | "length") => { self.done = true; Ok(String::new()) }
                other => Err(ChatStreamError::Failed(format!("finish reason {}", other.unwrap_or("missing")))),
            };
        }
        let chunk: Value = serde_json::from_str(event).map_err(|_| ChatStreamError::Unreadable)?;
        if let Some(err) = chunk.get("error") {
            let said = err.get("message").or_else(|| err.get("code")).and_then(Value::as_str).unwrap_or("the provider sent an error");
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
        for choice in chunk.get("choices").and_then(Value::as_array).into_iter().flatten() {
            if let Some(c) = choice.pointer("/delta/content").and_then(Value::as_str) { piece.push_str(c); }
            if let Some(r) = choice.get("finish_reason").and_then(Value::as_str) { self.finish = Some(r.to_string()); }
        }
        if let Some(tokens) = chunk.get("usage").and_then(Tokens::from_usage) { self.tokens = Some(tokens); }
        if let Some(cost) = chunk.get("cost").and_then(VeniceCost::from_value) { self.cost = Some(cost); }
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
    fn response(body: &'static str) -> reqwest::Response { reqwest::Response::from(http::Response::new(body)) }

    #[tokio::test]
    async fn a_streamed_reply_reads_to_done() {
        let mut shown = String::new();
        let text = read_chat_stream(response(REPLY), None, |p| shown.push_str(p)).await.map(|r| r.text);
        assert_eq!(text, Ok("Grüß dich".to_string()));
        assert_eq!(shown, "Grüß dich");
    }

    #[test]
    fn bytes_cut_anywhere_show_each_piece_whole_once_its_event_ends() {
        for size in 1..=REPLY.len() {
            let (mut s, mut shown) = (ChatStream::default(), Vec::new());
            for bytes in REPLY.as_bytes().chunks(size) {
                let p = s.push(bytes).unwrap();
                if !p.is_empty() { shown.push(p); }
            }
            assert!(s.done);
            assert_eq!(shown.concat(), "Grüß dich");
            if size == 1 { assert_eq!(shown, ["Grüß", " dich"]); }
        }
    }

    #[tokio::test]
    async fn a_reply_that_breaks_off_or_fails_is_not_an_answer() {
        assert_eq!(read_chat_stream(response("data: {\"choices\":[{\"delta\":{\"content\":\"Grüß\"}}]}\n\n"), None, |_| {}).await, Err(ChatStreamError::Unfinished));
        for body in [
            "data: {\"choices\":[{\"delta\":{\"content\":\"Grüß\"},\"finish_reason\":\"content_filter\"}]}\n\ndata: [DONE]\n\n",
            "data: [DONE]\n\n",
            "data: {\"error\":{\"message\":\"rate limited\"}}\n\n",
        ] {
            assert!(matches!(read_chat_stream(response(body), None, |_| {}).await, Err(ChatStreamError::Failed(_))));
        }
        assert_eq!(read_chat_stream(response("data: {\"choices\":\n\n"), None, |_| {}).await, Err(ChatStreamError::Unreadable));
        let named = "data: {\"model\":\"m\",\"choices\":[{\"delta\":{\"content\":\"Hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        assert!(read_chat_stream(response(named), Some("m"), |_| {}).await.is_ok());
        assert_eq!(read_chat_stream(response(named), Some("M"), |_| {}).await, Err(ChatStreamError::OtherModel));
    }

    #[tokio::test]
    async fn venice_stream_retains_diem_and_usd_cost_components() {
        let diem = "data: {\"model\":\"qwen\",\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\ndata: {\"model\":\"qwen\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":4},\"cost\":{\"usd\":0,\"diem\":0.25}}\n\ndata: [DONE]\n\n";
        let r = read_chat_stream(response(diem), Some("qwen"), |_| {}).await.unwrap();
        let c = r.cost.unwrap();
        assert_eq!((r.text.as_str(), r.tokens, c.diem_micro_units(), c.usd_micro_units(), c.total_compute_micro_usd()),
                   ("Hi", Some(Tokens { input: 12, output: 4 }), Some(250_000), None, Some(250_000)));
        let mixed = "data: {\"choices\":[{\"delta\":{\"content\":\"Ok\"},\"finish_reason\":\"stop\"}],\"cost\":{\"usd\":\"0.025\",\"diem\":\"0.10\"}}\n\ndata: [DONE]\n\n";
        let cm = read_chat_stream(response(mixed), None, |_| {}).await.unwrap().cost.unwrap();
        assert_eq!((cm.diem_micro_units(), cm.usd_micro_units(), cm.total_compute_micro_usd()), (Some(100_000), Some(25_000), Some(125_000)));
    }
}
