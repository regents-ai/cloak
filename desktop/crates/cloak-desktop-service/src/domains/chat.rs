//! Chat domain methods on `DesktopService` (streaming replay & user draft append).

use crate::domains::types::{ChatMessage, ChatReplayState, STREAM_CHUNKS};
use crate::service::DesktopService;

impl DesktopService {
    pub fn chat_state(&self) -> ChatReplayState {
        self.inner.lock().expect("service lock").chat.clone()
    }

    /// Advances the large streaming chat replay by one chunk without blocking wallet operations.
    pub fn tick_chat_stream(&self) -> ChatReplayState {
        let mut g = self.inner.lock().expect("service lock");
        if !g.chat.streaming_active {
            return g.chat.clone();
        }
        let chunk = STREAM_CHUNKS[g.chat_stream_cursor % STREAM_CHUNKS.len()];
        g.chat_stream_cursor = g.chat_stream_cursor.wrapping_add(1);
        g.chat.total_chunks_emitted = g.chat.total_chunks_emitted.saturating_add(1);
        let rollover_next_id = match g.chat.messages.last_mut() {
            Some(last) if last.content.len().saturating_add(chunk.len()) > 4096 => {
                last.streaming = false;
                Some(last.id.saturating_add(1))
            }
            Some(last) => {
                last.content.push_str(chunk);
                None
            }
            None => Some(1),
        };
        if let Some(next_id) = rollover_next_id {
            g.chat.messages.push(ChatMessage {
                id: next_id,
                role: "assistant".into(),
                content: chunk.to_owned(),
                streaming: true,
            });
        }
        g.chat.clone()
    }
}
