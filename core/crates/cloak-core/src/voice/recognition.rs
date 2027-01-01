//! Offline TinyASR. No recording, device access, or network calls.
use super::dictation::{MAX_TRANSCRIPT_BYTES, SpeechUpdate, tinyasr_language};
use super::packs::TINYASR_PINS;
use crate::storage::read_bounded_regular_file_if_present;
use flate2::read::GzDecoder;
use hound::{SampleFormat, WavReader};
use std::{io::Read, path::Path};
use tinyasr::{Event, Files, Models, SAMPLE_RATE, Session, Word};

const REINSTALL: &str = "TinyASR couldn't verify its files. Download the pack again.";
const INVALID_WAV: &str = "Choose a mono or stereo PCM WAV recording.";
const BLOCK: usize = SAMPLE_RATE as usize / 5;
const IDENTIFY: usize = SAMPLE_RATE as usize * 30;

pub struct Recognizer {
    speech: Models,
    detector: Option<tinyasr::lid::Model>,
}

impl Recognizer {
    pub fn load(root: &Path, detect_language: bool) -> Result<Self, &'static str> {
        // Check the exact bytes being decoded, including when a saved pack is reused.
        let unpack = |(name, size, sha): (&str, u64, &str)| {
            let bytes =
                read_bounded_regular_file_if_present(&root.join(name), size, "speech model")
                    .ok()
                    .flatten()
                    .ok_or(REINSTALL)?;
            if bytes.len() as u64 != size || crate::sha256_hex(&bytes) != sha {
                return Err(REINSTALL);
            }
            let mut decoded = Vec::new();
            GzDecoder::new(bytes.as_slice())
                .read_to_end(&mut decoded)
                .map_err(|_| REINSTALL)?;
            Ok(decoded)
        };
        let asr = unpack(TINYASR_PINS[0])?;
        let vad = unpack(TINYASR_PINS[1])?;
        let speech = Models::load(Files {
            asr: &asr,
            vad: &vad,
        })
        .map_err(|_| "This TinyASR pack is incompatible with Cloak.")?;
        let detector = if detect_language {
            let mut model = tinyasr::lid::Model::from_bytes(&unpack(TINYASR_PINS[2])?)
                .map_err(|_| REINSTALL)?;
            model.set_vad(&vad).map_err(|_| REINSTALL)?;
            Some(model)
        } else {
            None
        };
        Ok(Self { speech, detector })
    }

    fn session(&self, language: &str) -> Result<Session<'_>, &'static str> {
        let code = tinyasr_language(language)
            .ok_or("Choose English, Spanish, Italian or Portuguese for TinyASR.")?;
        Session::new(&self.speech, code, Default::default())
            .map_err(|_| "This speech language is unavailable in the installed pack.")
    }

    /// Feed recordings through the same recognizer in bounded chunks. Keep fractional
    /// frame position across chunks, including for 44.1 kHz and stereo recordings.
    pub fn transcribe(
        &self,
        bytes: &[u8],
        language: Option<&str>,
        cancelled: impl Fn() -> bool,
    ) -> Result<String, &'static str> {
        let reader = WavReader::new(bytes).map_err(|_| INVALID_WAV)?;
        let spec = reader.spec();
        if !(1..=2).contains(&spec.channels) || !(8_000..=192_000).contains(&spec.sample_rate) {
            return Err(INVALID_WAV);
        }
        // Imports lack a chosen language. Inspect a bounded first segment, then
        // continue with the same streaming decoder used for live dictation.
        let mut stream = language.map(|code| self.session(code)).transpose()?;
        let mut transcript = String::new();
        let mut append = |events: Vec<Event>| -> Result<(), &'static str> {
            for event in events {
                if let Event::Commit(words) = event {
                    append_words(&mut transcript, &words);
                    if transcript.len() > MAX_TRANSCRIPT_BYTES {
                        return Err("The transcript is too long. Choose a shorter recording.");
                    }
                }
            }
            Ok(())
        };
        let mut decode = |samples: &mut Vec<f32>, last: bool| -> Result<usize, &'static str> {
            if cancelled() {
                return Err("Transcription stopped.");
            }
            if stream.is_none() {
                let detector = self
                    .detector
                    .as_ref()
                    .ok_or("Choose a language for this recording.")?;
                let Some((lang, _)) = detector.detect(samples, &[]) else {
                    // A quiet lead-in can outlast one detection window. Keep enough
                    // overlap to catch a first syllable that straddles the boundary.
                    samples.drain(..samples.len().saturating_sub(SAMPLE_RATE as usize / 2));
                    return Ok(IDENTIFY);
                };
                stream = Some(self.session(&lang)?);
            }
            if let Some(session) = &mut stream {
                for chunk in samples.chunks(BLOCK) {
                    if cancelled() {
                        return Err("Transcription stopped.");
                    }
                    append(session.push(chunk))?;
                }
                if last {
                    append(session.finish())?;
                }
            }
            samples.clear();
            Ok(BLOCK)
        };
        let mut next = if language.is_some() { BLOCK } else { IDENTIFY };
        let mut block = Vec::with_capacity(BLOCK);
        let (mut phase, mut sum, mut count) = (0u32, 0.0f32, 0u16);
        let mut feed = |sample: f32| {
            if !sample.is_finite() {
                return Err(INVALID_WAV);
            }
            sum += sample;
            count += 1;
            if !count.is_multiple_of(spec.channels) {
                return Ok(());
            }
            phase += SAMPLE_RATE;
            if phase >= spec.sample_rate {
                while phase >= spec.sample_rate {
                    block.push((sum / f32::from(count)).clamp(-1., 1.));
                    phase -= spec.sample_rate;
                }
                (sum, count) = (0., 0);
            }
            if block.len() >= next {
                next = decode(&mut block, false)?;
            }
            Ok(())
        };
        match spec.sample_format {
            SampleFormat::Int if matches!(spec.bits_per_sample, 8 | 16 | 24 | 32) => {
                let scale = (1u32 << (spec.bits_per_sample - 1)) as f32;
                for sample in reader.into_samples::<i32>() {
                    feed(sample.map_err(|_| INVALID_WAV)? as f32 / scale)?;
                }
            }
            SampleFormat::Float if spec.bits_per_sample == 32 => {
                for sample in reader.into_samples::<f32>() {
                    feed(sample.map_err(|_| INVALID_WAV)?)?;
                }
            }
            _ => return Err(INVALID_WAV),
        }
        decode(&mut block, true)?;
        if !transcript.contains(char::is_alphanumeric) {
            return Err("No speech was detected in this WAV recording.");
        }
        Ok(transcript)
    }
}

fn append_words(text: &mut String, words: &[Word]) {
    for word in words {
        if !text.is_empty() && !word.join {
            text.push(' ');
        }
        text.push_str(&word.text);
    }
}

/// Feed ordinary dictation lines and local PCM recognition into one draft. Raw samples
/// only travel in the private helper pipe and never pass to the text consumer.
pub fn read_dictation(
    mut input: impl std::io::BufRead,
    model: Option<(&Recognizer, &str)>,
    live: bool,
    mut deliver: impl FnMut(SpeechUpdate<'_>) -> bool,
) -> bool {
    let mut stream = match model {
        None => None,
        Some((recognizer, language)) => {
            let Ok(mut session) = recognizer.session(language) else {
                return false;
            };
            // Give the detector a quiet baseline before the first word, even if the
            // user starts immediately. No real audio is buffered or delayed.
            const PREROLL: usize = SAMPLE_RATE as usize * 240 / 1000;
            session.push(&[0.0; PREROLL]);
            // Give only English conversations a small vocabulary hint. Never bias
            // toward Stop, which the recognizer can already confuse with Start.
            if live && session.lang() == "en" {
                session.set_context_phrases(
                    &[
                        "please wait",
                        "wait",
                        "pause",
                        "start",
                        "actually",
                        "cancel",
                        "resume",
                        "continue",
                        "nanocode",
                        "quill",
                    ],
                    1.75,
                );
            }
            Some(session)
        }
    };
    let mut line = String::new();
    let mut frame = Vec::new();
    let mut samples = Vec::new();
    loop {
        line.clear();
        let events = match input.read_line(&mut line) {
            Err(_) => return false,
            Ok(0) => return stream.is_none_or(|mut s| emit(s.finish(), &mut deliver)),
            Ok(_) => {
                let msg = line.trim();
                let Some(bytes) = msg.strip_prefix("PCM: ") else {
                    if !msg.is_empty() && !deliver(SpeechUpdate::Native(msg)) {
                        return false;
                    }
                    continue;
                };
                let Some(s) = stream.as_mut() else {
                    return false;
                };
                let Ok(n) = bytes.parse::<usize>() else {
                    return false;
                };
                if n == 0 || n > SAMPLE_RATE as usize * 4 || !n.is_multiple_of(4) {
                    return false;
                }
                frame.resize(n, 0);
                if input.read_exact(&mut frame).is_err() {
                    return false;
                }
                samples.clear();
                for &part in frame.as_chunks::<4>().0 {
                    let v = f32::from_le_bytes(part);
                    if !v.is_finite() {
                        return false;
                    }
                    samples.push(v.clamp(-1., 1.));
                }
                s.push(&samples)
            }
        };
        if !emit(events, &mut deliver) {
            return false;
        }
    }
}

fn emit(events: Vec<Event>, deliver: &mut impl FnMut(SpeechUpdate<'_>) -> bool) -> bool {
    for event in events {
        let mut text = String::new();
        let finalized = match event {
            Event::Commit(words) => {
                append_words(&mut text, &words);
                true
            }
            Event::Partial { open, tail } => {
                append_words(&mut text, &open);
                append_words(&mut text, &tail);
                false
            }
            _ => continue,
        };
        if text.contains(char::is_alphanumeric)
            && !deliver(SpeechUpdate::Segment {
                text: &text,
                finalized,
            })
        {
            return false;
        }
    }
    true
}
