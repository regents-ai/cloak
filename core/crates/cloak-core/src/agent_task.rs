//! The owner's agent tasks in the Sealed VM: the host end of the guest's runner
//! (`guest/runner`, the Mac's `Runner.swift`), the lines Pi writes there (`PiEvent.swift`), and
//! how a task's lines end it (`Agent.answer`).

use std::io::{self, Read, Write};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The largest frame taken from the runner: a line of Pi's longer than this ends its task.
pub const RUNNER_MAX_FRAME_BYTES: usize = 16 << 20;

const TASK: u8 = b'T';
const OUTPUT: u8 = b'O';
const ERROR: u8 = b'E';
const EXIT: u8 = b'X';
const REFUSED: u8 = b'N';

/// One task. The runner refuses it ([`RunnerStop::Invalid`]) unless the session is one Pi
/// takes (letters, digits, ".", "_" and "-", beginning and ending with a letter or digit, at
/// most 128), the model's name is at most 256 bytes with no control characters, the pass is a
/// box pass and the task is not blank.
#[derive(Debug, Clone, Serialize)]
pub struct RunnerRequest {
    /// What the owner asked; Pi reads it on its standard input.
    pub task: String,
    /// The conversation: the first task in it starts Pi's session, and each later one
    /// continues it.
    pub session: String,
    /// The model, as the door's `/v1/models` names it.
    pub model: String,
    /// The conversation's box pass, from the door.
    pub pass: String,
}

/// How a task ended in the guest: its last frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct RunnerExit {
    pub status: i32,
    pub signalled: bool,
}

/// Why a task's lines ended without its exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunnerStop {
    /// No guest was serving to run it.
    NotRunning,
    /// Cloak stopped the Sealed VM with the task under way.
    Stopped,
    /// A task in the same conversation was under way; nothing ran.
    Busy,
    /// The runner refused the request (see [`RunnerRequest`]); nothing ran.
    Invalid,
    /// The connection ended, or carried what does not read, before the task's exit: the guest
    /// went away, the runner could not run it, or the task was ended from this side.
    Ended,
}

/// Runs `request` on `stream`, the connection to the runner's port: sends it, then hands each
/// line Pi writes on its standard output to `line`, without its line end, until the exit.
/// Standard error says nothing Pi's own lines don't, so its lines are read and dropped.
/// Shutting the connection from another thread ends the task and everything it started.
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
    let length = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "frame too large"))?;
    let mut frame = Vec::with_capacity(5 + payload.len());
    frame.push(kind);
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(payload);
    stream.write_all(&frame)?;
    stream.flush()
}

/// One frame: its kind, then its payload. A frame longer than [`RUNNER_MAX_FRAME_BYTES`] is
/// refused before any of it is read.
fn read_frame(stream: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0u8; 5];
    stream.read_exact(&mut head)?;
    let length = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if length > RUNNER_MAX_FRAME_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut payload = vec![0u8; length];
    stream.read_exact(&mut payload)?;
    Ok((head[0], payload))
}

/// A tool the agent started using, for its task's steps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStep {
    pub tool: String,
    /// The command a shell step ran, or the file a read, edit or write step used.
    pub detail: Option<String>,
}

/// What one line of the agent's output says for its task's card. The agent is Pi in JSON
/// mode, one event a line: a tool it starts using is a step; an answer of the model's that
/// ends its work is the task's answer; a model request that failed is a failure, with the
/// door's own sentence when the door refused it. Pi retries some failures, so of the answers
/// and failures, the last one stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PiEvent {
    Step(AgentStep),
    Answer(String),
    /// The door's sentence, or `None` when the failure has none.
    Failure(Option<String>),
}

impl PiEvent {
    /// The event `line` is for the card; `None` for every other line, and for one that does
    /// not read.
    pub fn read(line: &[u8]) -> Option<Self> {
        let event: Value = serde_json::from_slice(line).ok()?;
        match event.get("type")?.as_str()? {
            "tool_execution_start" => {
                let tool = event.get("toolName")?.as_str()?.to_string();
                let argument = |key: &str| {
                    event
                        .get("args")
                        .and_then(|args| args.get(key))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                };
                let detail = match tool.as_str() {
                    "bash" => argument("command"),
                    "read" | "edit" | "write" => argument("path"),
                    _ => None,
                };
                Some(Self::Step(AgentStep { tool, detail }))
            }
            "message_end" => {
                let message = event.get("message")?;
                if message.get("role")?.as_str()? != "assistant" {
                    return None;
                }
                match message.get("stopReason")?.as_str()? {
                    "stop" | "length" => {
                        let blocks = message.get("content").and_then(Value::as_array);
                        let texts: Vec<&str> = blocks
                            .into_iter()
                            .flatten()
                            .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                            .filter_map(|block| block.get("text")?.as_str())
                            .collect();
                        Some(Self::Answer(texts.join("\n")))
                    }
                    "error" | "aborted" => Some(Self::Failure(
                        message
                            .get("errorMessage")
                            .and_then(Value::as_str)
                            .and_then(sentence),
                    )),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// The door's sentence in a failure as Pi writes a refused request's: its status, then the
/// OpenAI error the door answered with (`formatProviderError` in Pi's bundle).
fn sentence(error: &str) -> Option<String> {
    static REFUSED_REQUEST: OnceLock<Regex> = OnceLock::new();
    let pattern = REFUSED_REQUEST
        .get_or_init(|| Regex::new(r"(?s)\A\d{3}: (\{.*\})\z").expect("valid pattern"));
    let object: Value = serde_json::from_str(pattern.captures(error)?.get(1)?.as_str()).ok()?;
    Some(object.get("message")?.as_str()?.to_string())
}

/// How a task ended (`Agent.End` on the Mac, with the answer beside it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TaskEnd {
    /// The agent's answer.
    Answered { answer: String },
    /// Its owner pressed Stop.
    Stopped,
    /// Cloak stopped the Sealed VM with the task under way, or it was not running.
    CloakStopped,
    /// The door was not open to the guest, so the agent had no way to the model.
    Unreachable,
    /// The agent ended without an answer: the door's sentence for why, when the door refused
    /// its last request.
    Failed { sentence: Option<String> },
}

/// A task's lines so far, for how it ends (`Agent.answer`).
#[derive(Debug, Default)]
pub struct TaskLines {
    /// The last answer or failure, unless a step came after it.
    last: Option<PiEvent>,
}

impl TaskLines {
    /// Takes the event of one line Pi wrote: the step it starts, when it starts one.
    pub fn take(&mut self, event: PiEvent) -> Option<AgentStep> {
        match event {
            // A retried request went through: an earlier failure is not why it ends.
            PiEvent::Step(step) => {
                self.last = None;
                Some(step)
            }
            event => {
                self.last = Some(event);
                None
            }
        }
    }

    /// How the task ended once its lines stopped, with `stop` the runner's stop when they
    /// ended with one: its answer when there is one; else its owner's Stop; else the Sealed VM
    /// no longer running; else its last failure, unless the agent went on after it.
    pub fn ending(self, stop: Option<RunnerStop>, stopped_by_owner: bool) -> TaskEnd {
        match (self.last, stop) {
            // A blank answer is no answer: the task did not finish.
            (Some(PiEvent::Answer(answer)), _) if !answer.trim().is_empty() => {
                TaskEnd::Answered { answer }
            }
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

    /// A guest's frame head claiming more than the limit ends the task before the host reads
    /// or holds any of it.
    #[test]
    fn an_oversized_frame_from_the_guest_ends_the_task_unread() {
        struct Guest {
            answer: io::Cursor<Vec<u8>>,
        }
        impl Read for Guest {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.answer.read(buf)
            }
        }
        impl Write for Guest {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let mut answer = vec![OUTPUT];
        answer.extend_from_slice(&(RUNNER_MAX_FRAME_BYTES as u32 + 1).to_be_bytes());
        let mut guest = Guest {
            answer: io::Cursor::new(answer),
        };
        let request = RunnerRequest {
            task: "List the files".to_string(),
            session: "chat-1".to_string(),
            model: "m".to_string(),
            pass: format!("cloak-{}", "0".repeat(64)),
        };
        let mut lines = 0;
        assert_eq!(
            run_task(&mut guest, &request, |_| lines += 1),
            Err(RunnerStop::Ended)
        );
        assert_eq!(lines, 0);
        assert_eq!(guest.answer.position(), 5);
    }
}
