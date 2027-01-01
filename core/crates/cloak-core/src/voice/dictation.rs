//! Native speech and TinyASR share language selection, draft corrections and pause detection.
use super::SpeechPause;
use std::time::{Duration, Instant};

pub const MAX_TRANSCRIPT_BYTES: usize = 128_000;

#[derive(Clone, Copy, Debug)]
pub struct SpeechLanguage {
    pub locale: &'static str,
    pub label: &'static str,
    pub sample: Option<&'static str>,
}

pub const SPEECH_LANGUAGES: &[SpeechLanguage] = &[
    SpeechLanguage {
        locale: "en-US",
        label: "English",
        sample: Some("The agreement requires thirty days’ written notice."),
    },
    SpeechLanguage {
        locale: "es-ES",
        label: "Español",
        sample: Some("El contrato exige un aviso por escrito con treinta días de antelación."),
    },
    SpeechLanguage {
        locale: "fr-FR",
        label: "Français",
        sample: Some("Le contrat exige un préavis écrit de trente jours."),
    },
    SpeechLanguage {
        locale: "de-DE",
        label: "Deutsch",
        sample: Some("Die schriftliche Kündigungsfrist beträgt dreißig Tage."),
    },
    SpeechLanguage {
        locale: "it-IT",
        label: "Italiano",
        sample: Some("Il contratto richiede un preavviso scritto di trenta giorni."),
    },
    SpeechLanguage {
        locale: "pt-BR",
        label: "Português",
        sample: Some("O contrato exige aviso por escrito com trinta dias de antecedência."),
    },
    SpeechLanguage {
        locale: "ja-JP",
        label: "日本語",
        sample: Some("契約では、三十日前までに書面で通知する必要があります。"),
    },
    SpeechLanguage {
        locale: "ko-KR",
        label: "한국어",
        sample: Some("계약에 따라 삼십 일 전에 서면으로 통지해야 합니다."),
    },
    SpeechLanguage {
        locale: "ar-SA",
        label: "العربية",
        sample: Some("يتطلب العقد إشعارًا كتابيًا قبل ثلاثين يومًا."),
    },
    SpeechLanguage {
        locale: "hi-IN",
        label: "हिन्दी",
        sample: Some("समझौते के अनुसार तीस दिन पहले लिखित सूचना देनी होगी।"),
    },
    SpeechLanguage {
        locale: "tr-TR",
        label: "Türkçe",
        sample: Some("Sözleşme otuz gün önceden yazılı bildirim gerektiriyor."),
    },
    SpeechLanguage {
        locale: "zh-CN",
        label: "简体中文",
        sample: None,
    },
];

/// Use the downloaded recognizer only for languages in the recommended pack.
pub fn tinyasr_language(tag: &str) -> Option<&'static str> {
    let code = tag.split(['-', '_']).next()?;
    ["en", "es", "it", "pt"]
        .into_iter()
        .find(|lang| lang.eq_ignore_ascii_case(code))
}

pub const DICTATION_PUNCTUATION: &[char] = &[
    ',', '.', ';', ':', '?', '!', '，', '。', '、', '！', '？', '；', '：',
];

pub fn compose_dictated_draft(prefix: &str, transcript: &str) -> String {
    let text = transcript.trim();
    let unspaced = |c: char| {
        matches!(c, '、' | '。' | '，' | '！' | '？' |
        '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
    };
    let join = prefix.is_empty()
        || text.is_empty()
        || prefix.ends_with(char::is_whitespace)
        || prefix.ends_with(['(', '[', '{', '“', '‘'])
        || text.starts_with(DICTATION_PUNCTUATION)
        || text.starts_with([')', ']', '}'])
        || prefix.ends_with(unspaced) && text.starts_with(unspaced);
    let space = if join { "" } else { " " };
    format!("{prefix}{space}{text}")
}

#[derive(Clone, Default)]
pub struct DictationDraft {
    // None until audio actually reaches the recognizer. No samples or levels are persisted.
    pub input_level: Option<u8>,
    pub pitch_hz: u16,
    // Voice since the last recognized words. Reading a previous question must
    // not clear a correction that started after its final transcript.
    pub speech_pending: Option<Instant>,
    quiet_since: Option<Instant>,
    streaming_final: bool,
    pub offer_mac_mic: bool,
    pub language: Option<&'static SpeechLanguage>,
    pub revision: VoiceRevision,
    pause: SpeechPause,
    committed: usize,
    partial: bool,
    pub text: String,
    pub result: Option<Result<(), String>>,
}

/// One identity for every wording of a sentence in this microphone session.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct VoiceRevision {
    pub phrase: u64,
    pub revision: u64,
}

/// System recognizers may repeat the entire clause in a revision. TinyASR always
/// sends the next segment, even when it happens to repeat a previous phrase.
pub enum SpeechUpdate<'a> {
    Native(&'a str),
    Segment { text: &'a str, finalized: bool },
}

impl DictationDraft {
    pub fn new(native: bool) -> Self {
        Self {
            input_level: (!native).then_some(0),
            ..Default::default()
        }
    }

    pub fn with_edits(&self, prefix: &str, tail: &str) -> String {
        // Drop only the recognizer's full stop or matching mark. The typed tail belongs to the user.
        let text = self.text.trim();
        let text = match tail.chars().next() {
            Some(mark) if DICTATION_PUNCTUATION.contains(&mark) => {
                text.strip_suffix(['.', '。', mark]).unwrap_or(text)
            }
            Some(' ') if tail.trim_start_matches(' ').starts_with(char::is_lowercase) => {
                text.strip_suffix('.').unwrap_or(text)
            }
            _ => text,
        };
        let mut draft = compose_dictated_draft(prefix, text);
        draft.push_str(tail);
        draft
    }

    pub fn has_final(&self) -> bool {
        !self.partial && self.committed > 0
    }

    pub fn ready(&self) -> bool {
        self.has_final() && self.pause.ready()
    }

    /// TinyASR already waits for silence before committing a turn. Count that
    /// quiet once, leaving time for the next meter frames to report a correction.
    /// Named screen presses still use the full pause after the final.
    pub fn ready_for_reply(&self) -> bool {
        self.ready()
            || self.streaming_final
                && self.has_final()
                && !self.pause.resumed
                && self
                    .quiet_since
                    .is_some_and(|at| at.elapsed() >= Duration::from_millis(480))
                && self
                    .pause
                    .finalized_at
                    .is_some_and(|at| at.elapsed() >= Duration::from_millis(100))
    }

    pub fn take_question(&mut self) -> String {
        self.committed = 0;
        self.partial = false;
        self.pause.update(false);
        std::mem::take(&mut self.text)
    }

    /// Return whether the display changed. None ends an overlong stream.
    pub fn apply(&mut self, update: SpeechUpdate<'_>, live: bool, late: bool) -> Option<bool> {
        let (part, finalized, incremental) = match update {
            SpeechUpdate::Segment { text, finalized } => (text, finalized, true),
            SpeechUpdate::Native(line) => {
                if let Some(code) = line.strip_prefix("LANGUAGE: ") {
                    self.language = SPEECH_LANGUAGES
                        .iter()
                        .find(|l| l.locale.split('-').next() == Some(code));
                    return Some(false);
                }
                if line == "TRY_BUILTIN" {
                    self.offer_mac_mic = true;
                    return Some(true);
                }
                if line == "READY" || line.starts_with("LEVEL:") {
                    let mut fields = line.split_ascii_whitespace().skip(1);
                    let level = fields
                        .next()
                        .and_then(|n| n.parse::<u8>().ok())
                        .unwrap_or(0)
                        .min(5);
                    let pitch = fields.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                    if live && line != "READY" {
                        if level < 2 && pitch == 0 {
                            self.quiet_since.get_or_insert_with(Instant::now);
                        } else {
                            self.quiet_since = None;
                        }
                        if level >= 2 && (pitch != 0 || level >= 4) {
                            self.speech_pending = Some(Instant::now());
                        }
                        self.pause
                            .observe(level, pitch, self.pitch_hz, self.text.is_empty());
                    }
                    let changed = self.pitch_hz != pitch || self.input_level != Some(level);
                    self.pitch_hz = pitch;
                    self.input_level = Some(level);
                    return Some(changed);
                }
                match line.split_once(':') {
                    Some(("FINAL", text)) => (text.trim(), true, false),
                    Some(("PARTIAL", text)) => (text.trim(), false, false),
                    _ if live => return Some(false),
                    _ => (line, true, false),
                }
            }
        };

        // Apple can produce punctuation for silence. Never interrupt real words with it.
        if (live && (!part.contains(char::is_alphanumeric) || part.contains('\u{fffd}')))
            || (self.committed == 0 && matches!(part, "." | "。"))
        {
            return Some(false);
        }
        let prefix = &self.text[..self.committed];
        let combined = if !incremental
            && prefix.contains(' ')
            && part.strip_prefix(prefix).is_some_and(|s| {
                (live && s.is_empty())
                    || (s.starts_with(char::is_whitespace)
                        && (live || !prefix.ends_with(['.', '?', '!'])))
            }) {
            if part == prefix && !self.partial {
                return Some(false);
            }
            part.to_owned()
        } else {
            compose_dictated_draft(prefix, part)
        };
        if combined.len() > MAX_TRANSCRIPT_BYTES {
            return None;
        }
        if !finalized && self.partial && self.text == combined {
            return Some(false);
        }
        self.partial = !finalized || part.is_empty() || late;
        if finalized {
            self.committed = combined.len();
        }
        self.input_level.get_or_insert(0);
        if live {
            if self.text.is_empty() {
                self.revision.phrase += 1;
            }
            if self.text != combined {
                self.revision.revision += 1;
            }
            self.speech_pending = None;
            self.streaming_final = incremental && finalized;
            self.pause.update(finalized);
        }
        self.text = combined;
        Some(true)
    }
}
