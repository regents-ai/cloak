//! Local voice turn detection, playback text and echo matching. No audio storage or device access.
pub mod dictation;
pub mod packs;
#[cfg(feature = "tinyasr")]
pub mod recognition;

use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;

pub mod guide;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceCommand {
    EndVoice,
    CancelTurn,
}

/// Only a complete command controls the mic. “Cancel the meeting” and “don't stop” are speech.
pub fn voice_command(transcript: &str) -> Option<VoiceCommand> {
    fn intent(words: &str) -> Option<VoiceCommand> {
        let words = words
            .trim_start_matches("hey cloak ")
            .trim_start_matches("cloak ")
            .trim_start_matches("hey quill ")
            .trim_start_matches("quill ");
        let words = words
            .trim_start_matches("please ")
            .trim_start_matches("por favor ")
            .trim_end_matches(" please")
            .trim_end_matches(" por favor");
        match words {
            "stop listening" | "end voice" | "stop voice" | "end voice mode" | "exit voice"
            | "turn off voice" | "deja de escuchar" | "para de escuchar" | "termina la voz"
            | "apaga la voz" => Some(VoiceCommand::EndVoice),
            "stop" | "wait" | "pause" | "hold on" | "cancel" | "actually" | "mejor"
            | "cancel that" | "stop reading" | "stop speaking" | "stop talking" | "never mind"
            | "nevermind" | "para" | "espera" | "pausa" | "cancela" | "cancela eso" | "detente"
            | "basta" | "deja de leer" | "deja de hablar" | "un momento" => {
                Some(VoiceCommand::CancelTurn)
            }
            _ => None,
        }
    }
    if let Some(cmd) = intent(&speech_words(transcript, false)) {
        return Some(cmd);
    }
    // Recognition can join a choice and a subsequent stop in one utterance.
    let breaks = [',', '.', '!', '?', ';', '…', '—', '\n'];
    let text = transcript.trim_end_matches(|c: char| c.is_whitespace() || breaks.contains(&c));
    let tail = text.rsplit_once(breaks)?.1.trim_start();
    if tail.starts_with(['"', '“', '‘', '\'']) {
        return None;
    }
    intent(&speech_words(tail, false)).filter(|cmd| *cmd == VoiceCommand::EndVoice)
}

/// Continue waiting for a correction only when speech returns after a final transcript.
#[derive(Clone, Default)]
pub struct SpeechPause {
    finalized_at: Option<Instant>,
    ambient: Option<f32>,
    activity: Option<(Instant, Instant)>,
    resumed: bool,
}

impl SpeechPause {
    pub fn ready(&self) -> bool {
        let grace = Duration::from_millis(if self.resumed { 1250 } else { 480 });
        self.finalized_at.is_some_and(|at| at.elapsed() >= grace)
            && self
                .activity
                .is_none_or(|(start, _)| start.elapsed() >= Duration::from_millis(120))
    }

    // Only a final starts the pause. A new partial or a consumed question cancels it.
    pub fn update(&mut self, is_final: bool) {
        self.finalized_at = is_final.then(Instant::now);
        self.activity = None;
        self.resumed = false;
    }

    pub fn observe(&mut self, level: u8, pitch: u16, previous_pitch: u16, between_phrases: bool) {
        // Follow quiet frames immediately. A short utterance should barely raise the floor.
        let volume = f32::from(level);
        if between_phrases {
            self.ambient = Some(volume.min(self.ambient.unwrap_or(volume) + 0.025));
        }
        if self.resumed || self.finalized_at.is_none() || self.ready() {
            return;
        }
        let voiced = pitch != 0 && previous_pitch != 0 && pitch.abs_diff(previous_pitch) > 15;
        if level < 2 || (volume <= self.ambient.unwrap_or_default().round() && !voiced) {
            self.activity = None;
            return;
        }
        // A tap can span two meter frames. Wait for sustained sound, even at a soft level.
        let now = Instant::now();
        let start = self
            .activity
            .filter(|(_, last)| now.duration_since(*last) < Duration::from_millis(120))
            .map_or(now, |(start, _)| start);
        self.resumed = now.duration_since(start) >= Duration::from_millis(80);
        self.activity = (!self.resumed).then_some((start, now));
    }
}

fn echo_phrase(text: &str, english: bool) -> String {
    // “42 days?” can be a follow-up to the statement “42 days.”
    let clauses = text
        .split(['?', '？', '؟'])
        .map(|s| speech_words(s, english))
        .collect::<Vec<_>>();
    format!(" {} ", clauses.join(" ? ").trim())
}

/// Compare the recognizer with the words that were actually sent to playback.
pub struct SpokenReply {
    words: String,
    english: bool,
}

impl SpokenReply {
    pub fn new(reply: &str, english: bool) -> Self {
        Self {
            words: echo_phrase(&spoken_text_from_markdown(reply), english),
            english,
        }
    }
    pub fn filter(&self, text: &mut String, ready: bool) -> bool {
        // Speech can finalize the playback and the start of a follow-up in
        // one update. Remove only a complete matching sentence before it.
        let mut rest = text.as_str();
        while let Some((i, mark)) = rest
            .match_indices(['.', '!', '?', '。', '！', '？', '؟'])
            .next()
        {
            let (sentence, tail) = rest.split_at(i + mark.len());
            if tail.trim().is_empty()
                || tail.starts_with(char::is_numeric)
                || !self.matches(sentence, true)
            {
                break;
            }
            rest = tail.trim_start();
        }
        let matched = self.matches(rest, ready);
        text.drain(..text.len() - rest.len());
        matched
    }

    fn matches(&self, text: &str, ready: bool) -> bool {
        let heard = echo_phrase(text, self.english);
        // A partial can end mid-word. A final must match whole words.
        let matches = |phrase: &str| {
            self.words
                .contains(if ready { phrase } else { phrase.trim_end() })
        };
        if matches(&heard) {
            return true;
        }
        // Apple can hear “in” as “and”. Only tolerate one such substitution
        // in a longer statement when every other word agrees with playback.
        self.english
            && !heard.contains('?')
            && heard.split_whitespace().count() >= 5
            && matches(&heard.replacen(" and ", " in ", 1))
    }
}

/// Compare a live transcript to spoken output without changing the user's words.
pub fn speech_words(text: &str, english: bool) -> String {
    const DIGITS: [&str; 10] = [
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    ];
    const TENS: [&str; 9] = [
        "ten", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    let lower = text.to_lowercase().replace(['’', '‘'], "'");
    if !english {
        return lower.unicode_words().collect::<Vec<_>>().join(" ");
    }
    // Apple can render "6 × 7 = 42" as "6x7 equals 42". Preserve both operands
    // and the operator, including the prefix while the second operand is pending.
    let spoken = lower
        .replace(['×', '*'], " times ")
        .replace('=', " equals ")
        .replace('+', " plus ");
    let mut words = Vec::new();
    let mut input = spoken.unicode_words().peekable();
    while let Some(word) = input.next() {
        if let Some((a, b)) = word.split_once('x')
            && !a.is_empty()
            && a.bytes().chain(b.bytes()).all(|d| d.is_ascii_digit())
        {
            words.push(format!("{a} times {b}"));
            continue;
        }
        if let Some((a, b)) = word.split_once(',')
            && (1..=3).contains(&a.len())
            && !a.starts_with('0')
            && b.len() == 3
            && a.bytes().chain(b.bytes()).all(|d| d.is_ascii_digit())
        {
            words.push(format!("{a}{b}"));
            continue;
        }
        // “Forty-two” and “forty two” are both 42. Don't merge two numeric tokens.
        if let Some(i) = TENS.iter().position(|&d| d == word) {
            let mut n = (i + 1) * 10;
            if n >= 20
                && let Some(unit @ 1..) = input
                    .peek()
                    .and_then(|next| DIGITS.iter().position(|d| d == next))
            {
                input.next();
                n += unit;
            }
            words.push(n.to_string());
        } else {
            let n = DIGITS.iter().position(|&d| d == word);
            words.push(n.map_or_else(|| word.to_owned(), |n| n.to_string()));
        }
    }
    // “One thousand [and] eight” and “1,008” denote the same integer.
    if let Some(i @ 1..) = words.iter().position(|s| s == "thousand") {
        let j = i + 1 + usize::from(words.get(i + 1).is_some_and(|s| s == "and"));
        if let Ok(high @ 1..=999) = words[i - 1].parse::<u32>()
            && let Some(low @ 1..=999) = words.get(j).and_then(|s| s.parse::<u32>().ok())
            && !words
                .get(j + 1)
                .is_some_and(|s| matches!(s.as_str(), "hundred" | "thousand" | "million"))
        {
            words.splice(i - 1..=j, [(high * 1000 + low).to_string()]);
        }
    }
    words.join(" ")
}

/// Text shared by playback and its echo comparison, excluding unspoken links and code.
pub fn spoken_text_from_markdown(markdown: &str) -> String {
    let (mut visible, mut rest) = (String::new(), markdown.trim());
    while let Some((before, hidden)) = rest.split_once("<think>") {
        visible.push_str(before);
        let Some((_, after)) = hidden.split_once("</think>") else {
            rest = "";
            break;
        };
        visible.push(' ');
        rest = after;
    }
    visible.push_str(rest);

    let (mut lines_out, mut in_fence) = (Vec::new(), false);
    for line in visible.lines().map(str::trim) {
        if line.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        let is_rule = {
            let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
            compact.len() >= 3 && compact.chars().all(|c| matches!(c, '-' | '*' | '_'))
        };
        if in_fence || line.is_empty() || is_rule {
            continue;
        }
        let mut stripped = line;
        loop {
            let hashes = stripped.bytes().take_while(|&b| b == b'#').count();
            let next = if (1..=6).contains(&hashes) {
                stripped[hashes..].strip_prefix(' ')
            } else {
                [">", "- ", "* ", "+ "]
                    .iter()
                    .find_map(|p| stripped.strip_prefix(p))
            };
            let Some(next) = next else { break };
            stripped = next.trim_start();
        }
        let collapsed = clean_inline_markdown(stripped)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if !collapsed.is_empty() && collapsed != "." {
            lines_out.push(collapsed);
        }
    }
    let normalized = lines_out.join(". ").replace("..", ".").replace(". .", ".");
    let trimmed = normalized.trim();
    if trimmed == "." {
        String::new()
    } else {
        trimmed.to_owned()
    }
}

fn clean_inline_markdown(line: &str) -> String {
    let (mut out, mut rest) = (String::with_capacity(line.len()), line);
    while let Some(ch) = rest.chars().next() {
        let after = &rest[ch.len_utf8()..];
        if ch == '['
            && let Some((label, target)) = after.split_once(']')
            && let Some((_, tail)) = target.strip_prefix('(').and_then(|u| u.split_once(')'))
        {
            out.push_str(label);
            rest = tail;
            continue;
        }
        if matches!(ch, 'h' | 'H')
            && ["http://", "https://"].iter().any(|s| {
                rest.get(..s.len())
                    .is_some_and(|p| p.eq_ignore_ascii_case(s))
            })
        {
            out.push_str("link");
            rest = rest.trim_start_matches(|c: char| !c.is_whitespace());
            continue;
        }
        let skip = match ch {
            '`' | '*' | '~' => true,
            '!' => after.starts_with('['),
            '_' => {
                !line[..line.len() - rest.len()].ends_with(char::is_alphanumeric)
                    || !after.starts_with(char::is_alphanumeric)
            }
            _ => false,
        };
        if !skip {
            out.push(ch);
        }
        rest = after;
    }
    out
}
