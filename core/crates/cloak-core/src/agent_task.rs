//! Host end of the Sealed VM agent runner (`guest/runner`, `Runner.swift`, `PiEvent.swift`).

use std::io::{self, Read, Write};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Largest frame taken from the runner; a longer line ends the task unread.
pub const RUNNER_MAX_FRAME_BYTES: usize = 16 << 20;

const TASK: u8 = b'T';
const OUTPUT: u8 = b'O';
const ERROR: u8 = b'E';
const EXIT: u8 = b'X';
const REFUSED: u8 = b'N';

#[derive(Debug, Clone, Serialize)]
pub struct RunnerRequest {
    pub task: String,
    pub session: String,
    pub model: String,
    pub pass: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct RunnerExit {
    pub status: i32,
    pub signalled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunnerStop {
    NotRunning,
    Stopped,
    Busy,
    Invalid,
    Ended,
}

/// Runs `request` on `stream`, passing each Pi stdout line to `line` until exit.
pub fn run_task<S: Read + Write>(
    stream: &mut S,
    request: &RunnerRequest,
    mut line: impl FnMut(&[u8]),
) -> Result<RunnerExit, RunnerStop> {
    let payload = serde_json::to_vec(request).map_err(|_| RunnerStop::Ended)?;
    write_frame(stream, TASK, &payload).map_err(|_| RunnerStop::Ended)?;
    loop {
        let (kind, payload) = read_frame(stream).map_err(|_| RunnerStop::Ended)?;
        match kind {
            OUTPUT => line(&payload),
            ERROR => {}
            EXIT => return serde_json::from_slice(&payload).map_err(|_| RunnerStop::Ended),
            REFUSED => {
                return Err(match payload.as_slice() {
                    b"busy" => RunnerStop::Busy,
                    b"invalid" => RunnerStop::Invalid,
                    _ => RunnerStop::Ended,
                });
            }
            _ => return Err(RunnerStop::Ended),
        }
    }
}

fn write_frame(stream: &mut impl Write, kind: u8, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "frame too large"))?;
    let mut frame = Vec::with_capacity(5 + payload.len());
    frame.push(kind);
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(payload);
    stream.write_all(&frame)?;
    stream.flush()
}

fn read_frame(stream: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0u8; 5];
    stream.read_exact(&mut head)?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > RUNNER_MAX_FRAME_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload)?;
    Ok((head[0], payload))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStep {
    pub tool: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PiEvent {
    Step(AgentStep),
    Answer(String),
    Failure(Option<String>),
}

impl PiEvent {
    pub fn read(line: &[u8]) -> Option<Self> {
        let event: Value = serde_json::from_slice(line).ok()?;
        match event.get("type")?.as_str()? {
            "tool_execution_start" => {
                let tool = event.get("toolName")?.as_str()?.to_string();
                let arg = |k: &str| event.get("args").and_then(|a| a.get(k)).and_then(Value::as_str).map(str::to_string);
                let detail = match tool.as_str() {
                    "bash" => arg("command"),
                    "read" | "edit" | "write" => arg("path"),
                    _ => None,
                };
                Some(Self::Step(AgentStep { tool, detail }))
            }
            "message_end" => {
                let msg = event.get("message")?;
                if msg.get("role")?.as_str()? != "assistant" { return None; }
                match msg.get("stopReason")?.as_str()? {
                    "stop" | "length" => {
                        let texts: Vec<&str> = msg
                            .get("content")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                            .filter_map(|b| b.get("text")?.as_str())
                            .collect();
                        Some(Self::Answer(texts.join("\n")))
                    }
                    "error" | "aborted" => Some(Self::Failure(msg.get("errorMessage").and_then(Value::as_str).and_then(sentence))),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

fn sentence(error: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?s)\A\d{3}: (\{.*\})\z").expect("valid pattern"));
    let obj: Value = serde_json::from_str(re.captures(error)?.get(1)?.as_str()).ok()?;
    Some(obj.get("message")?.as_str()?.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TaskEnd {
    Answered { answer: String },
    Stopped,
    CloakStopped,
    Unreachable,
    Failed { sentence: Option<String> },
}

#[derive(Debug, Default)]
pub struct TaskLines {
    last: Option<PiEvent>,
}

impl TaskLines {
    pub fn take(&mut self, event: PiEvent) -> Option<AgentStep> {
        match event {
            PiEvent::Step(step) => { self.last = None; Some(step) }
            event => { self.last = Some(event); None }
        }
    }

    pub fn ending(self, stop: Option<RunnerStop>, stopped_by_owner: bool) -> TaskEnd {
        match (self.last, stop) {
            (Some(PiEvent::Answer(answer)), _) if !answer.trim().is_empty() => TaskEnd::Answered { answer },
            _ if stopped_by_owner => TaskEnd::Stopped,
            (_, Some(RunnerStop::Stopped | RunnerStop::NotRunning)) => TaskEnd::CloakStopped,
            (Some(PiEvent::Failure(sentence)), _) => TaskEnd::Failed { sentence },
            _ => TaskEnd::Failed { sentence: None },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_oversized_frame_from_the_guest_ends_the_task_unread() {
        struct Guest(io::Cursor<Vec<u8>>);
        impl Read for Guest { fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> { self.0.read(buf) } }
        impl Write for Guest {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> { Ok(buf.len()) }
            fn flush(&mut self) -> io::Result<()> { Ok(()) }
        }
        let mut answer = vec![OUTPUT];
        answer.extend_from_slice(&(RUNNER_MAX_FRAME_BYTES as u32 + 1).to_be_bytes());
        let mut guest = Guest(io::Cursor::new(answer));
        let req = RunnerRequest { task: "List the files".into(), session: "chat-1".into(), model: "m".into(), pass: format!("cloak-{}", "0".repeat(64)) };
        let mut lines = 0;
        assert_eq!(run_task(&mut guest, &req, |_| lines += 1), Err(RunnerStop::Ended));
        assert_eq!((lines, guest.0.position()), (0, 5));
    }
}
