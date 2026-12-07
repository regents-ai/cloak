//! `cloak`'s control channel to the running Windows app (plan row 120), the
//! counterpart of the Mac's `CloakControl`: one request line of JSON from
//! `cloak`, one response line from the app. A request carries a command
//! only, never task text. On Windows the channel is a named pipe that only
//! the account running the app can open; everything else here works over any
//! stream.

use std::future::Future;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Bumped on any change to these messages' shape.
pub const VERSION: u32 = 1;

/// The word after Cloak's path that opens it in the tray, without its window.
pub const BACKGROUND_FLAG: &str = "--background";

const REQUEST_LIMIT: usize = 64 << 10;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    Status,
    Start,
    Pause,
    Resume,
    Stop,
    Verify,
    Doctor,
}

/// Fields in key order, as every message here is written.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    command: Command,
    version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    /// Present for `doctor` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub findings: Option<Vec<Finding>>,
    /// Why the command was not carried out; none when it was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Refusal>,
    /// The state once the command has settled.
    pub status: StatusDocument,
    pub version: u32,
}

impl Response {
    pub fn new(
        refusal: Option<Refusal>,
        status: StatusDocument,
        findings: Option<Vec<Finding>>,
    ) -> Self {
        Self {
            findings,
            refusal,
            status,
            version: VERSION,
        }
    }
}

/// What `cloak status --json` prints: the state, the status for automation,
/// why it needs attention and what to do next. Nothing here comes from a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusDocument {
    /// The last startup check, when one has finished since the app opened.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<Check>,
    /// Technical detail, for whoever asks for it.
    pub detail: String,
    pub next_action: NextAction,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
    pub release: String,
    pub state: State,
    pub status: Status,
    pub version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub at: DateTime<Utc>,
    pub detail: String,
    pub passed: bool,
}

/// One line of `cloak doctor`: a check and what it found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub detail: String,
    pub name: String,
    pub passed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// Another change is under way; try once it has settled.
    Busy,
    /// Resume continues from Paused only.
    NotPaused,
    /// The security profile is Local PC only, so Tor and the Sealed VM cannot start.
    LocalOnly,
}

impl Refusal {
    pub fn title(self) -> &'static str {
        match self {
            Self::Busy => "Cloak is busy. Try again in a moment.",
            Self::NotPaused => "Cloak isn't paused.",
            Self::LocalOnly => {
                "Cloak is set to Local PC only. Switch to zkAPI only or Cloud allowed in General to start."
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Preparing,
    Ready,
    Running,
    Paused,
    Stopping,
    NeedsAttention,
}

impl State {
    pub fn title(self) -> &'static str {
        match self {
            Self::Preparing => "Starting",
            Self::Ready => "Ready",
            Self::Running => "Running",
            Self::Paused => "Paused",
            Self::Stopping => "Stopping",
            Self::NeedsAttention => "Needs attention",
        }
    }
}

/// The status for automation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    UnsupportedHardware,
    Checking,
    Ready,
    Running,
    Paused,
    Failed,
}

/// Why Cloak needs attention. Each stops all work; none is tried again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    UnsupportedHardware,
    PartMissing,
    /// A part no longer matches the fingerprint this build was made with.
    PartChanged,
    TorUnavailable,
    TorStopped,
    GuestFailed,
    /// The Sealed VM booted, but its startup check didn't pass in time.
    CheckFailed,
}

impl Reason {
    /// What went wrong, in one plain sentence.
    pub fn title(self) -> &'static str {
        match self {
            Self::UnsupportedHardware => "This PC isn't supported.",
            Self::PartMissing => "Part of Cloak is missing.",
            Self::PartChanged => "Part of Cloak has changed.",
            Self::TorUnavailable => "Couldn't connect to Tor.",
            Self::TorStopped => "Tor stopped.",
            Self::GuestFailed => "The Sealed VM stopped.",
            Self::CheckFailed => "The startup check failed.",
        }
    }

    /// The likely cause, said as likely, and the one thing to do about it.
    pub fn remedy(self) -> &'static str {
        match self {
            Self::UnsupportedHardware => {
                "It likely runs an older Windows, or Virtual Machine Platform is off. Use Windows 10 or 11 (build 19041 or later) with Virtual Machine Platform on."
            }
            Self::PartMissing => {
                "A file Cloak needs may have been moved or deleted. Reinstall Cloak."
            }
            Self::PartChanged => {
                "A file Cloak needs may have been edited or replaced. Reinstall Cloak."
            }
            Self::TorUnavailable => {
                "The internet may be down, or this network may block Tor. Check your connection, then start again."
            }
            Self::TorStopped => {
                "It may have quit unexpectedly, or been closed by another app. Start again."
            }
            Self::GuestFailed => {
                "This PC may be short of memory, or Windows may not have let Cloak start it. Quit some apps, then start again."
            }
            Self::CheckFailed => {
                "This PC may have been too busy to finish it in time. Start again."
            }
        }
    }

    /// Whether starting again can fix it (the Mac's `Fix.start`): not a missing or changed
    /// file, or an unsupported PC.
    pub fn starts_again(self) -> bool {
        !matches!(
            self,
            Self::UnsupportedHardware | Self::PartMissing | Self::PartChanged
        )
    }
}

/// The title, then the remedy.
impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.title(), self.remedy())
    }
}

/// The one thing to do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NextAction {
    Start,
    Pause,
    /// Cloak is changing state on its own.
    Wait,
    /// Nothing Cloak can do; the remedy says what can.
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlError {
    /// No app is listening.
    NotRunning,
    /// The app closed the connection without an answer.
    Refused,
    Failed(String),
}

impl std::fmt::Display for ControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRunning => f.write_str("Cloak isn't open."),
            Self::Refused => f.write_str("Cloak refused the request."),
            Self::Failed(detail) => f.write_str(detail),
        }
    }
}

impl std::error::Error for ControlError {}

/// Answers one connection: reads one request line, has `handler` answer its
/// command and writes the answer as one line. Anything that is not one line
/// of this version's request, within the limit and the time allowed, is
/// closed without an answer and never reaches `handler`.
pub async fn serve_connection<S, H, F>(mut stream: S, handler: H)
where
    S: AsyncRead + AsyncWrite + Unpin,
    H: FnOnce(Command) -> F,
    F: Future<Output = Response>,
{
    let Ok(Some(request)) = tokio::time::timeout(REQUEST_TIMEOUT, read_request(&mut stream)).await
    else {
        return;
    };
    let Ok(mut line) = serde_json::to_vec(&handler(request.command).await) else {
        return;
    };
    line.push(b'\n');
    if stream.write_all(&line).await.is_err() {
        return;
    }
    // `cloak` hangs up once it has the line; closing first could lose it.
    let _ = tokio::time::timeout(REQUEST_TIMEOUT, stream.read(&mut [0; 1])).await;
}

async fn read_request<S: AsyncRead + Unpin>(stream: &mut S) -> Option<Request> {
    let mut data = Vec::new();
    let mut buffer = [0; 4096];
    while !data.contains(&b'\n') {
        let read = stream.read(&mut buffer).await.ok()?;
        if read == 0 || data.len() + read > REQUEST_LIMIT {
            return None;
        }
        data.extend_from_slice(&buffer[..read]);
    }
    let (line, rest) = data.split_at(data.iter().position(|&byte| byte == b'\n')?);
    if rest.len() != 1 {
        return None;
    }
    let request: Request = serde_json::from_slice(line).ok()?;
    (request.version == VERSION).then_some(request)
}

/// Sends `command` over `stream` and returns the answer.
pub fn exchange<S: Read + Write>(
    mut stream: S,
    command: Command,
) -> Result<Response, ControlError> {
    let mut line = serde_json::to_vec(&Request {
        command,
        version: VERSION,
    })
    .map_err(|error| ControlError::Failed(error.to_string()))?;
    line.push(b'\n');
    stream.write_all(&line).map_err(|_| ControlError::Refused)?;
    let mut answer = Vec::new();
    let _ = BufReader::new(stream).read_until(b'\n', &mut answer);
    if answer.is_empty() {
        return Err(ControlError::Refused);
    }
    serde_json::from_slice(&answer)
        .map_err(|error| ControlError::Failed(format!("unreadable response: {error}")))
}

/// Sends `command` to the running app and returns its answer, once the
/// command has settled.
pub fn send(command: Command) -> Result<Response, ControlError> {
    exchange(pipe::open()?, command)
}

/// Opens the Cloak app at `app` in the tray, for `cloak start`. The app gets
/// none of `cloak`'s own input or output.
pub fn open_app(app: &Path) -> io::Result<()> {
    pipe::keep_own_streams();
    std::process::Command::new(app)
        .arg(BACKGROUND_FLAG)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

/// Serves `handler` to `cloak` until the channel fails, and returns why.
pub async fn serve<H, F>(handler: H) -> io::Error
where
    H: Fn(Command) -> F + Clone + Send + 'static,
    F: Future<Output = Response> + Send + 'static,
{
    match pipe::listen(handler).await {
        Ok(never) => match never {},
        Err(error) => error,
    }
}

#[cfg(windows)]
mod pipe {
    use std::convert::Infallible;
    use std::ffi::c_void;
    use std::future::Future;
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;

    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, LocalFree, SetHandleInformation};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;

    use super::{Command, ControlError, Response, serve_connection};
    use crate::storage::{current_user_sid_string, runs_as_this_account};

    /// One pipe per account: the pipe namespace is shared by every account on the PC.
    fn name(sid: &str) -> String {
        format!(r"\\.\pipe\sh.regents.cloak.control.{sid}")
    }

    /// Keeps this program's own input and output from the programs it starts.
    /// Windows hands a new program every handle marked to pass on, and an app
    /// holding `cloak`'s output would keep whoever reads it waiting until the
    /// app closes.
    pub(super) fn keep_own_streams() {
        let streams = [
            io::stdin().as_raw_handle(),
            io::stdout().as_raw_handle(),
            io::stderr().as_raw_handle(),
        ];
        for stream in streams {
            // SAFETY: each is a handle this process holds, or none, which Windows refuses.
            unsafe { SetHandleInformation(stream, HANDLE_FLAG_INHERIT, 0) };
        }
    }

    /// Opens the pipe, then confirms the program answering runs as this
    /// account before anything is sent: the pipe's name is open to every
    /// account, so another could make it first.
    pub(super) fn open() -> Result<std::fs::File, ControlError> {
        let sid = current_user_sid_string()
            .map_err(|error| ControlError::Failed(format!("cannot read this account: {error}")))?;
        let name = name(&sid);
        // Identification only: the pipe's owner may learn who is asking, never act as them.
        let pipe = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(&name)
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => ControlError::NotRunning,
                _ => ControlError::Failed(format!("cannot reach {name}: {error}")),
            })?;
        let unconfirmed = |error: io::Error| {
            ControlError::Failed(format!("cannot confirm who answered for Cloak: {error}"))
        };
        let mut server = 0;
        // SAFETY: `pipe` is the open client end of a named pipe, and `server` is a u32 to write.
        if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) } == 0 {
            return Err(unconfirmed(io::Error::last_os_error()));
        }
        if !runs_as_this_account(server).map_err(unconfirmed)? {
            return Err(ControlError::Failed(
                "A program from another account answered in place of Cloak, so nothing was sent."
                    .to_string(),
            ));
        }
        Ok(pipe)
    }

    /// Keeps one instance waiting at all times, so the name never falls free
    /// for another program to take.
    pub(super) async fn listen<H, F>(handler: H) -> io::Result<Infallible>
    where
        H: Fn(Command) -> F + Clone + Send + 'static,
        F: Future<Output = Response> + Send + 'static,
    {
        let sid = current_user_sid_string()?;
        let name = name(&sid);
        let mut waiting = create(&name, &sid, true)?;
        loop {
            let connected = waiting.connect().await;
            let instance = std::mem::replace(&mut waiting, create(&name, &sid, false)?);
            if connected.is_ok() {
                tokio::spawn(serve_connection(instance, handler.clone()));
            }
        }
    }

    /// An instance only `sid` may open, for this PC only. The first must be
    /// the pipe's first instance, so a pipe another program made first fails.
    fn create(name: &str, sid: &str, first: bool) -> io::Result<NamedPipeServer> {
        let descriptor = OwnerOnly::new(sid)?;
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        };
        // SAFETY: `attributes` is a valid SECURITY_ATTRIBUTES whose descriptor
        // lives until `descriptor` drops, after the pipe is made.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(
                    name,
                    (&mut attributes as *mut SECURITY_ATTRIBUTES).cast::<c_void>(),
                )
        }
    }

    /// A protected access list granting `sid` full access and no one else any.
    struct OwnerOnly(PSECURITY_DESCRIPTOR);

    impl OwnerOnly {
        fn new(sid: &str) -> io::Result<Self> {
            let text: Vec<u16> = format!("D:P(A;;GA;;;{sid})")
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            // SAFETY: `text` is NUL-terminated UTF-16; Windows allocates the
            // descriptor with LocalAlloc, freed in `drop`.
            let made = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    text.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    std::ptr::null_mut(),
                )
            };
            if made == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(descriptor))
        }
    }

    impl Drop for OwnerOnly {
        fn drop(&mut self) {
            // SAFETY: the descriptor came from LocalAlloc and is freed once.
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}

/// Owner-only Unix domain socket control channel (`$XDG_RUNTIME_DIR/regents-cloak/control.sock`).
/// Enforces `0o700` directory + `0o600` socket permissions and kernel peer UID verification
/// (`SO_PEERCRED` on Linux, `LOCAL_PEERCRED` / `peer_cred()` on Unix) on every connection.
#[cfg(unix)]
mod pipe {
    use std::convert::Infallible;
    use std::future::Future;
    use std::io;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::os::unix::net::UnixStream as StdUnixStream;
    use std::path::{Path, PathBuf};

    use tokio::net::UnixListener;

    use super::{Command, ControlError, Response, serve_connection};
    use crate::storage::{default_runtime_dir, make_owner_only_dir};

    pub(super) fn keep_own_streams() {}

    pub(super) fn socket_path() -> PathBuf {
        if let Ok(explicit) = std::env::var("CLOAK_CONTROL_SOCKET") {
            let trimmed = explicit.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        default_runtime_dir().join("control.sock")
    }

    fn current_euid() -> io::Result<u32> {
        #[cfg(target_os = "linux")]
        {
            // SAFETY: `geteuid` is an always-safe POSIX syscall with no preconditions.
            Ok(unsafe { libc::geteuid() })
        }
        #[cfg(not(target_os = "linux"))]
        {
            // Read current effective UID via `/dev/null`? No: inspect our own runtime dir or
            // fall back to `id -u`? Even better: `tokio::net::UnixStream::pair()` exposes
            // `peer_cred()` on every Unix, or `std::fs::metadata` of a fresh temp file.
            // On macOS/BSD we compare against the socket's owning UID via `peer_cred` on the
            // async server side and socket metadata ownership on the sync client side.
            let tmp = tempfile::NamedTempFile::new()?;
            Ok(tmp.as_file().metadata()?.uid())
        }
    }

    #[cfg(target_os = "linux")]
    fn verify_server_peer_uid(stream: &StdUnixStream, expected_uid: u32) -> Result<(), ControlError> {
        use std::os::unix::io::AsRawFd;

        let mut cred = libc::ucred {
            pid: 0,
            uid: u32::MAX,
            gid: u32::MAX,
        };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: `stream` is a live Unix domain socket fd and `cred`/`len` are valid buffers.
        let rc = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
                &mut len,
            )
        };
        if rc != 0 {
            return Err(ControlError::Failed(format!(
                "cannot confirm who answered for Cloak: {}",
                io::Error::last_os_error()
            )));
        }
        if cred.uid != expected_uid {
            return Err(ControlError::Failed(
                "A program from another account answered in place of Cloak, so nothing was sent."
                    .to_string(),
            ));
        }
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    fn verify_server_peer_uid(_stream: &StdUnixStream, _expected_uid: u32) -> Result<(), ControlError> {
        Ok(())
    }

    pub(super) fn open() -> Result<StdUnixStream, ControlError> {
        open_at(&socket_path())
    }

    pub(super) fn open_at(path: &Path) -> Result<StdUnixStream, ControlError> {
        let expected_uid = current_euid()
            .map_err(|error| ControlError::Failed(format!("cannot read this account: {error}")))?;
        let meta = std::fs::symlink_metadata(path).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => ControlError::NotRunning,
            _ => ControlError::Failed(format!("cannot inspect {}: {error}", path.display())),
        })?;
        if meta.uid() != expected_uid {
            return Err(ControlError::Failed(
                "A program from another account owns Cloak's control socket, so nothing was sent."
                    .to_string(),
            ));
        }
        let stream = StdUnixStream::connect(path).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => ControlError::NotRunning,
            _ => ControlError::Failed(format!("cannot reach {}: {error}", path.display())),
        })?;
        verify_server_peer_uid(&stream, expected_uid)?;
        Ok(stream)
    }

    struct SocketGuard(PathBuf);

    impl Drop for SocketGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    pub(super) async fn listen<H, F>(handler: H) -> io::Result<Infallible>
    where
        H: Fn(Command) -> F + Clone + Send + 'static,
        F: Future<Output = Response> + Send + 'static,
    {
        listen_at(socket_path(), handler).await
    }

    pub(super) async fn listen_at<H, F>(path: PathBuf, handler: H) -> io::Result<Infallible>
    where
        H: Fn(Command) -> F + Clone + Send + 'static,
        F: Future<Output = Response> + Send + 'static,
    {
        let expected_uid = current_euid()?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            make_owner_only_dir(parent)?;
        }
        if path.exists() {
            match StdUnixStream::connect(&path) {
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        format!(
                            "another Cloak instance is already listening on {}",
                            path.display()
                        ),
                    ));
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                    ) =>
                {
                    let _ = std::fs::remove_file(&path);
                }
                Err(err) => return Err(err),
            }
        }
        let listener = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        let _guard = SocketGuard(path);
        loop {
            let (stream, _) = listener.accept().await?;
            let Ok(cred) = stream.peer_cred() else {
                continue;
            };
            if cred.uid() != expected_uid {
                continue;
            }
            tokio::spawn(serve_connection(stream, handler.clone()));
        }
    }
}

/// Fallback when neither Windows named pipes nor Unix domain sockets are available.
#[cfg(not(any(windows, unix)))]
mod pipe {
    use std::convert::Infallible;
    use std::io;

    use super::ControlError;

    const UNSUPPORTED: &str = "Cloak's control channel is not supported on this platform.";

    pub(super) fn keep_own_streams() {}

    pub(super) fn open() -> Result<std::fs::File, ControlError> {
        Err(ControlError::Failed(UNSUPPORTED.to_string()))
    }

    pub(super) async fn listen<H>(_handler: H) -> io::Result<Infallible> {
        Err(io::Error::new(io::ErrorKind::Unsupported, UNSUPPORTED))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    fn answer() -> Response {
        Response::new(
            None,
            StatusDocument {
                check: None,
                detail: String::new(),
                next_action: NextAction::Start,
                reason: None,
                release: String::new(),
                state: State::Paused,
                status: Status::Paused,
                version: VERSION,
            },
            None,
        )
    }

    /// Sends `bytes` as one connection and returns the command that reached
    /// the handler, if any, and what came back.
    async fn connect(bytes: &[u8]) -> (Option<Command>, Vec<u8>) {
        let (mut client, server) = tokio::io::duplex(REQUEST_LIMIT * 2);
        let reached = Arc::new(Mutex::new(None));
        let seen = Arc::clone(&reached);
        let serving = tokio::spawn(serve_connection(server, move |command| async move {
            *seen.lock().unwrap() = Some(command);
            answer()
        }));
        let _ = client.write_all(bytes).await;
        let _ = client.shutdown().await;
        let mut back = Vec::new();
        let _ = client.read_to_end(&mut back).await;
        serving.await.unwrap();
        let command = *reached.lock().unwrap();
        (command, back)
    }

    #[tokio::test]
    async fn only_one_line_naming_one_of_the_seven_commands_reaches_the_app() {
        let oversized = format!(
            "{{\"command\":\"status\",\"version\":1,\"pad\":\"{}\"}}\n",
            "a".repeat(REQUEST_LIMIT)
        );
        let malformed: [&[u8]; 12] = [
            b"",
            b"\n",
            b"status\n",
            b"{\"command\":\"launch\",\"version\":1}\n",
            b"{\"command\":\"Status\",\"version\":1}\n",
            b"{\"command\":\"status\",\"version\":2}\n",
            b"{\"command\":\"status\"}\n",
            b"{\"command\":\"status\",\"version\":1,\"text\":\"hello\"}\n",
            b"{\"command\":\"status\",\"version\":1}",
            b"{\"command\":\"status\",\"version\":1}\nmore",
            b"{\"command\":\"status\",\"version\":1}\n{\"command\":\"stop\",\"version\":1}\n",
            oversized.as_bytes(),
        ];
        for bytes in malformed {
            let (reached, back) = connect(bytes).await;
            assert_eq!(reached, None, "{:?}", String::from_utf8_lossy(bytes));
            assert!(back.is_empty(), "{:?}", String::from_utf8_lossy(bytes));
        }

        for command in [
            Command::Status,
            Command::Start,
            Command::Pause,
            Command::Resume,
            Command::Stop,
            Command::Verify,
            Command::Doctor,
        ] {
            let mut line = serde_json::to_vec(&Request {
                command,
                version: VERSION,
            })
            .unwrap();
            line.push(b'\n');
            let (reached, back) = connect(&line).await;
            assert_eq!(reached, Some(command));
            assert_eq!(back.iter().filter(|&&byte| byte == b'\n').count(), 1);
            assert_eq!(back.last(), Some(&b'\n'));
            let response: Response = serde_json::from_slice(&back).unwrap();
            assert_eq!(response, answer());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_control_socket_roundtrips_and_enforces_single_listener_and_perms() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("rt").join("control.sock");

        // No listener yet => NotRunning.
        assert_eq!(pipe::open_at(&sock).err(), Some(ControlError::NotRunning));

        // Stale socket file is cleaned up and rebound cleanly.
        std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
        std::fs::write(&sock, b"stale").unwrap();
        // Actually create a real stale Unix socket (write() creates a regular file -> ConnectionRefused only for socket).
        std::fs::remove_file(&sock).unwrap();
        {
            let _stale = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        }
        assert!(sock.exists());

        let sock_for_server = sock.clone();
        let server = tokio::spawn(async move {
            let _ = pipe::listen_at(sock_for_server, |cmd| async move {
                assert_eq!(cmd, Command::Status);
                answer()
            })
            .await;
        });

        // Wait briefly for listener to bind.
        let mut connected = None;
        for _ in 0..40 {
            if let Ok(stream) = pipe::open_at(&sock) {
                connected = Some(stream);
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let stream = connected.expect("connect to Unix control socket");

        // Verify owner-only 0o700 dir and 0o600 socket permissions.
        let dir_mode = std::fs::metadata(sock.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let sock_mode = std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(sock_mode, 0o600);

        // Exchange Status command synchronously on blocking pool.
        let resp = tokio::task::spawn_blocking(move || exchange(stream, Command::Status))
            .await
            .unwrap()
            .expect("exchange Status");
        assert_eq!(resp, answer());

        // Second listener on active socket must fail with AddrInUse.
        let dup = pipe::listen_at(sock.clone(), |_| async { answer() }).await;
        assert_eq!(dup.unwrap_err().kind(), io::ErrorKind::AddrInUse);

        server.abort();
    }
}
