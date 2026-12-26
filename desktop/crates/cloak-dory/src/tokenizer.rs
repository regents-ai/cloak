//! Dory's pixtral byte BPE. The role tokens come only from this formatter.
//! Text provided by a caller is never parsed as a control sequence.
use crate::{Cancel, Error, Message, Result, Role, check};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
};
use zeroize::Zeroizing;

const START: u32 = 10;
pub(crate) const END: u32 = 11;
pub(crate) const THINK: u32 = 12;
pub(crate) const ANSWER: u32 = 13;
pub(crate) const FIRST: u32 = 1000;
const TEMPLATE: &str = "82753bef5cedc4932c1ed509b5c9a12be680fd86d1adb65bc3f7398d11c8eebc";
const BAD_VOCAB: Error = Error::Format("token vocabulary");
const BAD_MERGE: Error = Error::Format("BPE merge");

pub(crate) struct Tokenizer {
    split: Regex,
    raw: Vec<Vec<u8>>,
    direct: HashMap<Vec<u8>, u32>,
    merges: HashMap<(u32, u32), (usize, u32)>,
    max_piece: usize,
}

fn gpt2_byte_table() -> [char; 256] {
    let mut extra = 256u32;
    std::array::from_fn(|i| {
        let b = i as u8;
        match b {
            0x21..=0x7e | 0xa1..=0xac | 0xae..=0xff => char::from(b),
            _ => {
                let ch = char::from_u32(extra).unwrap_or('\0');
                extra += 1;
                ch
            }
        }
    })
}

fn check_context(len: usize) -> Result<()> {
    if len > crate::CONTEXT {
        Err(Error::Input(
            "Shorten the conversation or start a new chat.",
        ))
    } else {
        Ok(())
    }
}

impl Tokenizer {
    pub fn new(
        tokens: Vec<String>,
        types: Vec<i32>,
        merges: Vec<String>,
        template: &str,
        stop: Cancel<'_>,
    ) -> Result<Self> {
        check(stop)?;
        if hex::encode(Sha256::digest(template)) != TEMPLATE {
            return Err(Error::Unsupported("chat template"));
        }
        if tokens.len() != 131072
            || tokens.len() != types.len()
            || merges.len() != 269443
            || tokens[..3] != ["<unk>", "<s>", "</s>"]
            || tokens[10..18]
                != [
                    "<|im_start|>",
                    "<|im_end|>",
                    "<think>",
                    "</think>",
                    "<tool_call>",
                    "</tool_call>",
                    "<tool_response>",
                    "</tool_response>",
                ]
            || types[1..3] != [3, 3]
            || types[10..18] != [3, 3, 4, 4, 4, 4, 4, 4]
            || !types[..FIRST as usize]
                .iter()
                .all(|&t| (2..=4).contains(&t))
            || !types[FIRST as usize..].iter().all(|&t| t == 1)
        {
            return Err(BAD_VOCAB);
        }
        let table = gpt2_byte_table();
        let mut bytes = HashMap::new();
        bytes.try_reserve(256).map_err(|_| Error::Capacity)?;
        for (i, (t, expected)) in tokens[1000..1256].iter().zip(table).enumerate() {
            let mut chars = t.chars();
            if chars.next() != Some(expected) || chars.next().is_some() {
                return Err(BAD_VOCAB);
            }
            bytes.insert(expected, i as u8);
        }
        let mut ids = HashMap::new();
        ids.try_reserve(tokens.len()).map_err(|_| Error::Capacity)?;
        let mut raw = Vec::new();
        raw.try_reserve_exact(tokens.len())
            .map_err(|_| Error::Capacity)?;
        let mut direct = HashMap::new();
        direct
            .try_reserve(tokens.len() - FIRST as usize)
            .map_err(|_| Error::Capacity)?;
        let mut max_piece = 1usize;
        for (i, token) in tokens.iter().enumerate() {
            if i.is_multiple_of(2048) {
                check(stop)?;
            }
            if token.is_empty() || ids.insert(token.as_str(), i as u32).is_some() {
                return Err(BAD_VOCAB);
            }
            let value = if i < FIRST as usize {
                Vec::new()
            } else {
                let v = token
                    .chars()
                    .map(|c| bytes.get(&c).copied().ok_or(BAD_VOCAB))
                    .collect::<Result<Vec<_>>>()?;
                max_piece = max_piece.max(v.len());
                if direct.insert(v.clone(), i as u32).is_some() {
                    return Err(BAD_VOCAB);
                }
                v
            };
            raw.push(value);
        }
        let mut pairs = HashMap::new();
        pairs
            .try_reserve(merges.len())
            .map_err(|_| Error::Capacity)?;
        for (i, pair) in merges.into_iter().enumerate() {
            if i.is_multiple_of(2048) {
                check(stop)?;
            }
            let (a, b) = pair.split_once(' ').ok_or(BAD_MERGE)?;
            let get = |s: &str| {
                ids.get(s)
                    .copied()
                    .filter(|&id| id >= FIRST)
                    .ok_or(BAD_MERGE)
            };
            if pairs
                .insert((get(a)?, get(b)?), (i, get(&[a, b].concat())?))
                .is_some()
            {
                return Err(BAD_MERGE);
            }
        }
        let split = Regex::new(concat!(
            r"^[^\r\n\p{L}\p{N}]?[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]*[\p{Ll}\p{Lm}\p{Lo}\p{M}]+",
            r"|^[^\r\n\p{L}\p{N}]?[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]+[\p{Ll}\p{Lm}\p{Lo}\p{M}]*",
            r"|^\p{N}|^ ?[^\s\p{L}\p{N}]+[\r\n/]*|^\s*[\r\n]+|^\s+"
        ))
        .map_err(|_| BAD_VOCAB)?;
        Ok(Self {
            split,
            raw,
            direct,
            merges: pairs,
            max_piece,
        })
    }

    pub fn piece(&self, id: u32) -> Result<&[u8]> {
        self.raw
            .get(id as usize)
            .map(Vec::as_slice)
            .ok_or(BAD_VOCAB)
    }

    pub fn format(
        &self,
        messages: &[Message],
        thinking: bool,
        stop: Cancel<'_>,
    ) -> Result<Vec<u32>> {
        check(stop)?;
        let mut ids = Zeroizing::new(Vec::new());
        let mut turns = messages.iter().peekable();
        let system = turns
            .next_if(|m| m.role == Role::System)
            .map_or("", |m| m.content.as_str());
        let mut entry = |role: &str, text: &str, previous: bool| -> Result<()> {
            ids.push(START);
            if previous {
                self.encode(role, &mut ids, stop)?;
                ids.extend([THINK, ANSWER]);
                check_context(ids.len())?;
                self.encode(text, &mut ids, stop)?;
            } else {
                // The separator and leading whitespace can form a single BPE token.
                let entry = Zeroizing::new(format!("{role}\n{text}"));
                self.encode(&entry, &mut ids, stop)?;
            }
            ids.extend([END, FIRST + 10]);
            check_context(ids.len())
        };
        entry("system", system, false)?;
        let mut next_user = true;
        for message in turns {
            match (message.role, next_user) {
                (Role::User, true) => entry("user", &message.content, false)?,
                (Role::Assistant, false) => entry("assistant\n", message.content.trim_end(), true)?,
                _ => {
                    return Err(Error::Input(
                        "Dory needs alternating user and assistant messages.",
                    ));
                }
            }
            next_user = !next_user;
        }
        if next_user {
            return Err(Error::Input("End your message with a question or request."));
        }
        ids.push(START);
        self.encode("assistant\n", &mut ids, stop)?;
        ids.extend([THINK, if thinking { FIRST + 10 } else { ANSWER }]);
        check_context(ids.len())?;
        Ok(std::mem::take(&mut *ids))
    }

    fn encode(&self, mut text: &str, out: &mut Vec<u32>, stop: Cancel<'_>) -> Result<()> {
        while !text.is_empty() {
            check(stop)?;
            let found = self.split.find(text).ok_or(BAD_VOCAB)?.as_str();
            let mut n = found.len();
            // Rust regex has no lookahead. The pixtral whitespace branch leaves
            // a trailing space attached to the following word, except at EOF.
            if n < text.len()
                && !found.contains(['\r', '\n'])
                && found.chars().all(char::is_whitespace)
                && let Some((i, _)) = found.char_indices().next_back()
                && i > 0
            {
                n = i;
            }
            self.encode_piece(&text.as_bytes()[..n], out, stop)?;
            text = &text[n..];
        }
        Ok(())
    }

    fn encode_piece(&self, piece: &[u8], out: &mut Vec<u32>, stop: Cancel<'_>) -> Result<()> {
        let remaining = crate::CONTEXT.saturating_sub(out.len());
        if remaining == 0 || piece.len() > remaining.saturating_mul(self.max_piece) {
            return Err(Error::Input(
                "Shorten the conversation or start a new chat.",
            ));
        }
        // The published tokenizer sets ignore_merges=true.
        if let Some(&id) = self.direct.get(piece) {
            out.push(id);
            Ok(())
        } else {
            self.bpe(piece, out, stop)
        }
    }

    fn bpe(&self, bytes: &[u8], out: &mut Vec<u32>, stop: Cancel<'_>) -> Result<()> {
        let mut ids = Zeroizing::new(Vec::new());
        ids.try_reserve_exact(bytes.len())
            .map_err(|_| Error::Capacity)?;
        ids.extend(bytes.iter().map(|&b| u32::from(b) + FIRST));
        let mut next = Vec::new();
        next.try_reserve_exact(ids.len())
            .map_err(|_| Error::Capacity)?;
        next.extend(1..=ids.len());
        let mut prev = Vec::new();
        prev.try_reserve_exact(ids.len())
            .map_err(|_| Error::Capacity)?;
        prev.extend((0..ids.len()).map(|i| i.checked_sub(1)));
        let mut todo = BinaryHeap::new();
        let pair = |i: usize, ids: &[u32], next: &[usize]| {
            let right = *ids.get(next[i])?;
            let &(rank, id) = self.merges.get(&(ids[i], right))?;
            Some(Reverse((rank, i, id)))
        };
        for i in 0..ids.len() {
            if i.is_multiple_of(2048) {
                check(stop)?;
            }
            if let Some(item) = pair(i, ids.as_slice(), &next) {
                todo.push(item);
            }
        }
        let mut count = ids.len();
        while let Some(item @ Reverse((_, i, id))) = todo.pop() {
            check(stop)?;
            if pair(i, ids.as_slice(), &next) != Some(item) {
                continue;
            }
            ids[i] = id;
            let j = next[i];
            ids[j] = 0;
            next[i] = next[j];
            count -= 1;
            if let Some(p) = prev.get_mut(next[i]) {
                *p = Some(i);
            }
            todo.extend(pair(i, ids.as_slice(), &next));
            if let Some(p) = prev[i] {
                todo.extend(pair(p, ids.as_slice(), &next));
            }
        }
        check_context(out.len().saturating_add(count))?;
        out.extend(ids.iter().copied().filter(|&i| i != 0));
        Ok(())
    }
}
