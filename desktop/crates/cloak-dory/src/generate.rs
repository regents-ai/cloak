use crate::{
    CONTEXT, Cancel, DoryLoops, Error, Model, Result, check,
    tokenizer::{ANSWER, END, FIRST, THINK},
};
use rand::Rng;
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    Assistant,
}

pub struct Message {
    pub role: Role,
    pub content: Zeroizing<String>,
}

impl Message {
    pub fn new(role: Role, content: &str) -> Self {
        Self {
            role,
            content: Zeroizing::new(content.to_owned()),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Options {
    pub loops: DoryLoops,
    pub max_tokens: usize,
    pub thinking_tokens: usize,
    pub temperature: f32,
    pub top_p: f32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            loops: DoryLoops::default(),
            max_tokens: 512,
            thinking_tokens: 0,
            temperature: 1.0,
            top_p: 0.95,
        }
    }
}

pub struct Usage {
    pub input_tokens: usize,
    pub output_tokens: usize,
}

impl Model {
    pub fn prompt_ids(
        &self,
        messages: &[Message],
        thinking: bool,
        stop: Cancel<'_>,
    ) -> Result<Vec<u32>> {
        check(stop)?;
        if messages.len() > CONTEXT
            || messages.iter().map(|m| m.content.len()).sum::<usize>() > 1024 * 1024
        {
            return Err(Error::Input(
                "Shorten the conversation or start a new chat.",
            ));
        }
        self.tokenizer
            .as_ref()
            .ok_or(Error::Unsupported("missing tokenizer"))?
            .format(messages, thinking, stop)
    }

    pub fn generate(
        &self,
        messages: &[Message],
        opts: &Options,
        stop: Cancel<'_>,
        mut emit: impl FnMut(&str) -> bool,
    ) -> Result<Usage> {
        let tok = self
            .tokenizer
            .as_ref()
            .ok_or(Error::Unsupported("missing tokenizer"))?;
        if !(0.0..=2.0).contains(&opts.temperature)
            || !opts.top_p.is_finite()
            || opts.top_p <= 0.0
            || opts.top_p > 1.0
            || opts.max_tokens == 0
            || opts.thinking_tokens >= opts.max_tokens
        {
            return Err(Error::Input("Check the sampling and answer limits."));
        }
        let thinking = opts.thinking_tokens > 0;
        let ids = Zeroizing::new(self.prompt_ids(messages, thinking, stop)?);
        // Thinking is an upper bound. Keep the complete history and reply
        // allowance, then use only the room left for private reasoning.
        let answer = opts.max_tokens - opts.thinking_tokens;
        let max_tokens = opts.max_tokens.min(CONTEXT.saturating_sub(ids.len()));
        if max_tokens < answer || (thinking && max_tokens == answer) {
            return Err(Error::Input(
                "Dory needs room for both the conversation and reply. Start a shorter chat.",
            ));
        }
        // Closing the reasoning block also consumes one token.
        let thinking_budget = max_tokens - answer - usize::from(thinking);
        let mut session = self.start(opts.loops, CONTEXT, stop)?;
        let mut scores = Zeroizing::new(Vec::new());
        for (i, &id) in ids.iter().enumerate() {
            *scores = session.advance(id, i + 1 == ids.len(), stop)?;
        }
        let mut usage = Usage {
            input_tokens: ids.len(),
            output_tokens: 0,
        };
        let mut decoder = Decoder {
            thinking,
            ..Default::default()
        };
        for n in 0..max_tokens {
            check(stop)?;
            let id = if decoder.thinking && n >= thinking_budget {
                ANSWER
            } else {
                sample(&scores, opts)?
            };
            usage.output_tokens += 1;
            check(stop)?;
            if decoder.push(id, tok.piece(id)?, &mut emit)? {
                break;
            }
            if n + 1 != max_tokens {
                scores.zeroize();
                *scores = session.step(id, stop)?;
            }
        }
        check(stop)?;
        decoder.finish(&mut emit)?;
        if !decoder.visible {
            return Err(Error::Input(
                "Dory produced no visible answer. Try a shorter question or turn off thinking.",
            ));
        }
        Ok(usage)
    }
}

fn sample(scores: &[f32], opts: &Options) -> Result<u32> {
    let (best, &max) = scores
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.total_cmp(b))
        .ok_or(Error::NonFinite)?;
    if opts.temperature == 0.0 {
        return Ok(best as u32);
    }
    let mut probs: Vec<_> = scores
        .iter()
        .enumerate()
        .map(|(i, &x)| (i as u32, ((x - max) / opts.temperature).exp()))
        .filter(|(_, p)| *p > 0.0)
        .collect();
    probs.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
    let cutoff = opts.top_p * probs.iter().map(|(_, p)| p).sum::<f32>();
    let mut total = 0.0;
    for (_, p) in &probs {
        total += p;
        if total >= cutoff {
            break;
        }
    }
    let mut pick = rand::thread_rng().gen_range(0.0..total);
    for (id, p) in probs {
        pick -= p;
        if pick <= 0.0 {
            return Ok(id);
        }
    }
    Ok(best as u32)
}

#[derive(Default)]
pub struct Decoder {
    thinking: bool,
    visible: bool,
    pending: Zeroizing<Vec<u8>>,
}

impl Decoder {
    /// Preserve incomplete UTF-8 and possible control-marker prefixes across
    /// token boundaries. Private deliberation is discarded as it arrives.
    pub fn push(
        &mut self,
        id: u32,
        bytes: &[u8],
        emit: &mut impl FnMut(&str) -> bool,
    ) -> Result<bool> {
        if id < FIRST {
            self.finish(emit)?;
            match id {
                THINK => self.thinking = true,
                ANSWER => self.thinking = false,
                END | 2 => return Ok(true),
                _ => return Err(Error::Unsupported("non-text reply")),
            }
            return Ok(false);
        }
        self.pending.extend_from_slice(bytes);
        const TAGS: [&[u8]; 6] = [
            b"<think>",
            b"</think>",
            b"<|im_end|>",
            b"<|im_start|>",
            b"<tool_call>",
            b"<tool_response>",
        ];
        while !self.pending.is_empty() {
            let data = self.pending.as_slice();
            if let Some(tag) = TAGS.iter().find(|tag| data.starts_with(tag)) {
                match *tag {
                    b"<think>" => self.thinking = true,
                    b"</think>" => self.thinking = false,
                    _ => {
                        self.pending.zeroize();
                        return Ok(true);
                    }
                }
                self.pending.drain(..tag.len());
                continue;
            }
            if TAGS.iter().any(|tag| tag.starts_with(data)) {
                break;
            }
            let end = data[1..]
                .iter()
                .position(|&b| b == b'<')
                .map_or(data.len(), |i| i + 1);
            let used = if self.thinking {
                end
            } else {
                let text = match std::str::from_utf8(&data[..end]) {
                    Ok(text) => text,
                    Err(e) if e.error_len().is_none() && end == data.len() => {
                        std::str::from_utf8(&data[..e.valid_up_to()]).unwrap_or_default()
                    }
                    Err(_) => {
                        return Err(Error::Input("Dory produced unreadable text. Try again."));
                    }
                };
                if text.is_empty() {
                    break;
                }
                self.visible |= !text.trim().is_empty();
                if !emit(text) {
                    return Err(Error::Cancelled);
                }
                text.len()
            };
            self.pending.drain(..used);
        }
        Ok(false)
    }

    /// A trailing '<' may be ordinary text. Never carry it across a control boundary.
    pub fn finish(&mut self, emit: &mut impl FnMut(&str) -> bool) -> Result<()> {
        if !self.thinking && !self.pending.is_empty() {
            let text = std::str::from_utf8(&self.pending)
                .map_err(|_| Error::Input("Dory produced unreadable text. Try again."))?;
            self.visible |= !text.trim().is_empty();
            if !emit(text) {
                return Err(Error::Cancelled);
            }
        }
        self.pending.zeroize();
        Ok(())
    }
}
