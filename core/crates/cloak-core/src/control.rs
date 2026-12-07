//! `cloak`'s control channel to the running app: one request line of JSON from `cloak`,
//! one response line from the app. Requests carry commands only, never task text.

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

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    command: Command,
    version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub findings: Option<Vec<Finding>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Refusal>,
    pub status: StatusDocument,
    pub version: u32,
}

impl Response {
    pub fn new(refusal: Option<Refusal>, status: StatusDocument, findings: Option<Vec<Finding>>) -> Self {
        Self { findings, refusal, status, version: VERSION }
    }
}

/// What `cloak status --json` prints: state, status for automation, reason, and next action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusDocument {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<Check>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub detail: String,
    pub name: String,
    pub passed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    Busy,
    NotPaused,
    LocalOnly,
}

impl Refusal {
    pub fn title(self) -> &'static str {
        match self {
            Self::Busy => "Cloak is busy. Try again in a moment.",
            Self::NotPaused => "Cloak isn't paused.",
            Self::LocalOnly => "Cloak is set to Local PC only. Switch to zkAPI only or Cloud allowed in General to start.",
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    UnsupportedHardware,
    PartMissing,
    PartChanged,
    TorUnavailable,
    TorStopped,
    GuestFailed,
    CheckFailed,
}

impl Reason {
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

    pub fn remedy(self) -> &'static str {
        match self {
            Self::UnsupportedHardware => "It likely runs an older Windows, or Virtual Machine Platform is off. Use Windows 10 or 11 (build 19041 or later) with Virtual Machine Platform on.",
            Self::PartMissing => "A file Cloak needs may have been moved or deleted. Reinstall Cloak.",
            Self::PartChanged => "A file Cloak needs may have been edited or replaced. Reinstall Cloak.",
            Self::TorUnavailable => "The internet may be down, or this network may block Tor. Check your connection, then start again.",
            Self::TorStopped => "It may have quit unexpectedly, or been closed by another app. Start again.",
            Self::GuestFailed => "This PC may be short of memory, or Windows may not have let Cloak start it. Quit some apps, then start again.",
            Self::CheckFailed => "This PC may have been too busy to finish it in time. Start again.",
        }
    }

    pub fn starts_again(self) -> bool {
        !matches!(self, Self::UnsupportedHardware | Self::PartMissing | Self::PartChanged)
    }
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.title(), self.remedy())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NextAction {
    Start,
    Pause,
    Wait,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlError {
    NotRunning,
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

/// Answers one connection: reads one request line, calls `handler`, and writes one response line.
pub async fn serve_connection<S, H, F>(mut stream: S, handler: H)
where
    S: AsyncRead + AsyncWrite + Unpin,
    H: FnOnce(Command) -> F,
    F: Future<Output = Response>,
{
    let Ok(Some(request)) = tokio::time::timeout(REQUEST_TIMEOUT, read_request(&mut stream)).await else { return };
    let Ok(mut line) = serde_json::to_vec(&handler(request.command).await) else { return };
    line.push(b'\n');
    if stream.write_all(&line).await.is_err() {
        return;
    }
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
    let (line, rest) = data.split_at(data.iter().position(|&b| b == b'\n')?);
    if rest.len() != 1 {
        return None;
    }
    let request: Request = serde_json::from_slice(line).ok()?;
    (request.version == VERSION).then_some(request)
}

/// Sends `command` over `stream` and returns the answer.
pub fn exchange<S: Read + Write>(mut stream: S, command: Command) -> Result<Response, ControlError> {
    let mut line = serde_json::to_vec(&Request { command, version: VERSION })
        .map_err(|e| ControlError::Failed(e.to_string()))?;
    line.push(b'\n');
    stream.write_all(&line).map_err(|_| ControlError::Refused)?;
    let mut answer = Vec::new();
    let _ = BufReader::new(stream).read_until(b'\n', &mut answer);
    if answer.is_empty() {
        return Err(ControlError::Refused);
    }
    serde_json::from_slice(&answer).map_err(|e| ControlError::Failed(format!("unreadable response: {e}")))
}

/// Sends `command` to the running app and returns its answer once settled.
pub fn send(command: Command) -> Result<Response, ControlError> {
    exchange(pipe::open()?, command)
}

/// Opens the Cloak app at `app` in the tray, for `cloak start`.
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

    fn name(sid: &str) -> String {
        format!(r"\\.\pipe\sh.regents.cloak.control.{sid}")
    }

    pub(super) fn keep_own_streams() {
        for stream in [io::stdin().as_raw_handle(), io::stdout().as_raw_handle(), io::stderr().as_raw_handle()] {
            unsafe { SetHandleInformation(stream, HANDLE_FLAG_INHERIT, 0) };
        }
    }

    pub(super) fn open() -> Result<std::fs::File, ControlError> {
        let sid = current_user_sid_string().map_err(|e| ControlError::Failed(format!("cannot read this account: {e}")))?;
        let name = name(&sid);
        let pipe = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(&name)
            .map_err(|e| match e.kind() {
                io::ErrorKind::NotFound => ControlError::NotRunning,
                _ => ControlError::Failed(format!("cannot reach {name}: {e}")),
            })?;
        let unconfirmed = |e: io::Error| ControlError::Failed(format!("cannot confirm who answered for Cloak: {e}"));
        let mut server = 0;
        if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) } == 0 {
            return Err(unconfirmed(io::Error::last_os_error()));
        }
        if !runs_as_this_account(server).map_err(unconfirmed)? {
            return Err(ControlError::Failed("A program from another account answered in place of Cloak, so nothing was sent.".into()));
        }
        Ok(pipe)
    }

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

    fn create(name: &str, sid: &str, first: bool) -> io::Result<NamedPipeServer> {
        let descriptor = OwnerOnly::new(sid)?;
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        };
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(name, (&mut attributes as *mut SECURITY_ATTRIBUTES).cast::<c_void>())
        }
    }

    struct OwnerOnly(PSECURITY_DESCRIPTOR);

    impl OwnerOnly {
        fn new(sid: &str) -> io::Result<Self> {
            let text: Vec<u16> = format!("D:P(A;;GA;;;{sid})").encode_utf16().chain(Some(0)).collect();
            let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            let made = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), SDDL_REVISION_1, &mut descriptor, std::ptr::null_mut())
            };
            if made == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(descriptor))
        }
    }

    impl Drop for OwnerOnly {
        fn drop(&mut self) {
            unsafe { LocalFree(self.0) };
        }
    }
}

/// Owner-only Unix domain socket control channel (`0o700` dir, `0o600` socket, peer UID verified).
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
        std::env::var("CLOAK_CONTROL_SOCKET")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| default_runtime_dir().join("control.sock"))
    }

    fn current_euid() -> io::Result<u32> {
        #[cfg(target_os = "linux")]
        {
            Ok(unsafe { libc::geteuid() })
        }
        #[cfg(not(target_os = "linux"))]
        {
            Ok(tempfile::NamedTempFile::new()?.as_file().metadata()?.uid())
        }
    }

    #[cfg(target_os = "linux")]
    fn verify_server_peer_uid(stream: &StdUnixStream, expected_uid: u32) -> Result<(), ControlError> {
        use std::os::unix::io::AsRawFd;
        let mut cred = libc::ucred { pid: 0, uid: u32::MAX, gid: u32::MAX };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let rc = unsafe {
            libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut cred as *mut libc::ucred).cast(), &mut len)
        };
        if rc != 0 {
            return Err(ControlError::Failed(format!("cannot confirm who answered for Cloak: {}", io::Error::last_os_error())));
        }
        if cred.uid != expected_uid {
            return Err(ControlError::Failed("A program from another account answered in place of Cloak, so nothing was sent.".into()));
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
        let expected_uid = current_euid().map_err(|e| ControlError::Failed(format!("cannot read this account: {e}")))?;
        let meta = std::fs::symlink_metadata(path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => ControlError::NotRunning,
            _ => ControlError::Failed(format!("cannot inspect {}: {e}", path.display())),
        })?;
        if meta.uid() != expected_uid {
            return Err(ControlError::Failed("A program from another account owns Cloak's control socket, so nothing was sent.".into()));
        }
        let stream = StdUnixStream::connect(path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => ControlError::NotRunning,
            _ => ControlError::Failed(format!("cannot reach {}: {e}", path.display())),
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
        if let Some(parent) = path.parent() && !parent.as_os_str().is_empty() {
            make_owner_only_dir(parent)?;
        }
        if path.exists() {
            match StdUnixStream::connect(&path) {
                Ok(_) => return Err(io::Error::new(io::ErrorKind::AddrInUse, format!("another Cloak instance is already listening on {}", path.display()))),
                Err(e) if matches!(e.kind(), io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound) => {
                    let _ = std::fs::remove_file(&path);
                }
                Err(e) => return Err(e),
            }
        }
        let listener = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        let _guard = SocketGuard(path);
        loop {
            let (stream, _) = listener.accept().await?;
            if stream.peer_cred().is_ok_and(|c| c.uid() == expected_uid) {
                tokio::spawn(serve_connection(stream, handler.clone()));
            }
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod pipe {
    use std::convert::Infallible;
    use std::io;
    use super::ControlError;
    const UNSUPPORTED: &str = "Cloak's control channel is not supported on this platform.";
    pub(super) fn keep_own_streams() {}
    pub(super) fn open() -> Result<std::fs::File, ControlError> { Err(ControlError::Failed(UNSUPPORTED.into())) }
    pub(super) async fn listen<H>(_handler: H) -> io::Result<Infallible> { Err(io::Error::new(io::ErrorKind::Unsupported, UNSUPPORTED)) }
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
                check: None, detail: String::new(), next_action: NextAction::Start,
                reason: None, release: String::new(), state: State::Paused, status: Status::Paused, version: VERSION,
            },
            None,
        )
    }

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
        let oversized = format!("{{\"command\":\"status\",\"version\":1,\"pad\":\"{}\"}}\n", "a".repeat(REQUEST_LIMIT));
        let malformed: [&[u8]; 12] = [
            b"", b"\n", b"status\n",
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

        for command in [Command::Status, Command::Start, Command::Pause, Command::Resume, Command::Stop, Command::Verify, Command::Doctor] {
            let mut line = serde_json::to_vec(&Request { command, version: VERSION }).unwrap();
            line.push(b'\n');
            let (reached, back) = connect(&line).await;
            assert_eq!(reached, Some(command));
            assert_eq!(back.iter().filter(|&&b| b == b'\n').count(), 1);
            assert_eq!(back.last(), Some(&b'\n'));
            assert_eq!(serde_json::from_slice::<Response>(&back).unwrap(), answer());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_control_socket_roundtrips_and_enforces_single_listener_and_perms() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("rt").join("control.sock");
        assert_eq!(pipe::open_at(&sock).err(), Some(ControlError::NotRunning));

        std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
        { let _stale = std::os::unix::net::UnixListener::bind(&sock).unwrap(); }
        assert!(sock.exists());

        let sock_srv = sock.clone();
        let server = tokio::spawn(async move {
            let _ = pipe::listen_at(sock_srv, |cmd| async move { assert_eq!(cmd, Command::Status); answer() }).await;
        });

        let mut stream = None;
        for _ in 0..40 {
            if let Ok(s) = pipe::open_at(&sock) { stream = Some(s); break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let stream = stream.expect("connect to Unix control socket");
        assert_eq!(std::fs::metadata(sock.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777, 0o600);

        let resp = tokio::task::spawn_blocking(move || exchange(stream, Command::Status)).await.unwrap().expect("exchange Status");
        assert_eq!(resp, answer());
        assert_eq!(pipe::listen_at(sock.clone(), |_| async { answer() }).await.unwrap_err().kind(), io::ErrorKind::AddrInUse);
        server.abort();
    }
}
