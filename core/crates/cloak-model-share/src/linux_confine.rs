//! Linux confinement of `cloak-share-worker` (`D06`, PRD §5.2).
//!
//! The launcher builds everything before `fork` ([`LinuxConfinement::build`]) and the forked child
//! applies it before `exec` ([`LinuxConfinement::apply_in_child`]) with raw syscalls only:
//! 1. `close_range(3, ~0, CLOSE_RANGE_CLOEXEC)` so no descriptor of the app reaches the worker;
//! 2. `PR_SET_NO_NEW_PRIVS`;
//! 3. `landlock_restrict_self` with a Landlock ABI v4 ruleset (filesystem + TCP bind);
//! 4. a seccomp filter refusing what Landlock does not cover: sockets other than IPv4/IPv6, socket
//!    pairs other than stream pairs, processes other than threads, and in download mode `listen`
//!    and `accept` (a never-bound socket's `listen` takes a port without passing Landlock's bind rule).
//!
//! The worker then calls [`lock_worker_before_threads`] from `main`: it refuses `execve` and
//! `execveat` for the rest of its life and checks that the launcher's confinement is in force.

use std::io;
use std::mem::offset_of;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};

use landlock::{
    ABI, Access, AccessFs, AccessNet, CompatLevel, Compatible, NetPort, PathBeneath, PathFd,
    PathFdError, Ruleset, RulesetAttr, RulesetCreated, RulesetCreatedAttr, RulesetError,
};
use thiserror::Error;

use crate::sandbox::SandboxConfig;

#[cfg(not(all(target_endian = "little", any(target_arch = "x86_64", target_arch = "aarch64"))))]
compile_error!("cloak-share-worker Linux confinement supports only little-endian x86_64 and aarch64");

/// ELF loader named in the worker's `PT_INTERP`; `exec` opens it under the Landlock domain.
#[cfg(target_arch = "x86_64")]
const ELF_LOADER: &str = "/lib64/ld-linux-x86-64.so.2";
#[cfg(target_arch = "aarch64")]
const ELF_LOADER: &str = "/lib/ld-linux-aarch64.so.1";

/// `AUDIT_ARCH_*` of the native ABI (`EM_*` | `__AUDIT_ARCH_64BIT` | `__AUDIT_ARCH_LE`).
#[cfg(target_arch = "x86_64")]
const NATIVE_AUDIT_ARCH: u32 = 0xC000_003E;
#[cfg(target_arch = "aarch64")]
const NATIVE_AUDIT_ARCH: u32 = 0xC000_00B7;

/// System paths the worker may read when present: shared libraries for the loader, the files the
/// C library reads to resolve tracker host names, and the public CA bundle that the transfer engine's
/// HTTPS client loads when a session starts (the bundle file only, never the certificate folders).
const OPTIONAL_READ_ONLY: &[&str] = &[
    "/usr/lib",
    "/usr/lib64",
    "/lib",
    "/lib64",
    "/etc/ld.so.cache",
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/nsswitch.conf",
    "/etc/gai.conf",
    "/etc/host.conf",
    "/run/systemd/resolve",
    "/etc/ssl/certs/ca-certificates.crt",                // Debian, Ubuntu, Arch
    "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem", // Fedora, RHEL
    "/etc/ssl/ca-bundle.pem",                            // openSUSE
];

/// `LANDLOCK_CREATE_RULESET_VERSION`: asks `landlock_create_ruleset` for the highest supported ABI.
const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;

// Syscall numbers from 424 upward are identical on x86_64 and aarch64; `libc` does not define
// these three for aarch64.
const SYS_FCHMODAT2: libc::c_long = 452;
const SYS_SETXATTRAT: libc::c_long = 463;
const SYS_REMOVEXATTRAT: libc::c_long = 466;

/// Syscalls refused with `EPERM` (process creation other than threads, signals to other processes,
/// IPC and keyrings, memory-only program files, io_uring, and file attributes Landlock does not cover).
const DENIED_SYSCALLS: &[libc::c_long] = &[
    libc::SYS_io_uring_setup,
    libc::SYS_execveat,
    libc::SYS_unshare,
    libc::SYS_setns,
    libc::SYS_ptrace,
    libc::SYS_process_vm_readv,
    libc::SYS_process_vm_writev,
    libc::SYS_pidfd_getfd,
    libc::SYS_kill,
    libc::SYS_tkill,
    libc::SYS_tgkill,
    libc::SYS_rt_sigqueueinfo,
    libc::SYS_rt_tgsigqueueinfo,
    libc::SYS_pidfd_send_signal,
    libc::SYS_shmget,
    libc::SYS_shmat,
    libc::SYS_shmctl,
    libc::SYS_msgget,
    libc::SYS_msgsnd,
    libc::SYS_msgrcv,
    libc::SYS_msgctl,
    libc::SYS_semget,
    libc::SYS_semop,
    libc::SYS_semtimedop,
    libc::SYS_semctl,
    libc::SYS_mq_open,
    libc::SYS_mq_unlink,
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_keyctl,
    libc::SYS_memfd_create,
    libc::SYS_memfd_secret,
    libc::SYS_fchmod,
    libc::SYS_fchmodat,
    SYS_FCHMODAT2,
    libc::SYS_fchown,
    libc::SYS_fchownat,
    libc::SYS_setxattr,
    libc::SYS_lsetxattr,
    libc::SYS_fsetxattr,
    libc::SYS_removexattr,
    libc::SYS_lremovexattr,
    libc::SYS_fremovexattr,
    SYS_SETXATTRAT,
    SYS_REMOVEXATTRAT,
    libc::SYS_utimensat,
    libc::SYS_inotify_add_watch,
    libc::SYS_fanotify_init,
];

/// Refused in download mode only: the downloader never accepts connections.
const DOWNLOAD_DENIED_SYSCALLS: [libc::c_long; 3] = [libc::SYS_listen, libc::SYS_accept, libc::SYS_accept4];

/// Legacy syscalls that exist only on x86_64.
#[cfg(target_arch = "x86_64")]
const DENIED_LEGACY_SYSCALLS: &[libc::c_long] = &[
    libc::SYS_fork,
    libc::SYS_vfork,
    libc::SYS_chmod,
    libc::SYS_chown,
    libc::SYS_lchown,
    libc::SYS_utime,
    libc::SYS_utimes,
    libc::SYS_futimesat,
];
#[cfg(target_arch = "aarch64")]
const DENIED_LEGACY_SYSCALLS: &[libc::c_long] = &[];

#[derive(Debug, Error)]
pub enum LinuxConfineError {
    #[error("Landlock ABI v4 ruleset unavailable: {0}")]
    Landlock(#[from] RulesetError),
    #[error("cannot open sandbox path: {0}")]
    Path(#[from] PathFdError),
    #[error("cannot inspect sandbox path '{path}': {source}")]
    Inspect { path: PathBuf, source: io::Error },
    #[error("kernel did not enforce the Landlock ruleset")]
    NotEnforced,
}

/// Pre-built Landlock domain and seccomp program, applied in the forked child before `exec`.
pub struct LinuxConfinement {
    ruleset: OwnedFd,
    filter: Vec<libc::sock_filter>,
}

impl LinuxConfinement {
    /// Builds the ruleset and filter in the launcher; fails when the kernel cannot enforce
    /// Landlock ABI v4 or a required path cannot be opened.
    pub fn build(cfg: &SandboxConfig) -> Result<Self, LinuxConfineError> {
        Ok(Self { ruleset: build_ruleset(cfg)?, filter: worker_filter(cfg.readonly_seed_dir.is_some()) })
    }

    /// Runs in the forked child before `exec`. Async-signal-safe: raw syscalls on pre-built data,
    /// no allocation, no locks. Any failure fails the spawn.
    pub fn apply_in_child(&self) -> io::Result<()> {
        let (first_fd, on, unset, no_flags): (libc::c_uint, libc::c_ulong, libc::c_ulong, libc::c_uint) = (3, 1, 0, 0);
        // SAFETY: plain syscalls on integers and a descriptor owned by `self`.
        unsafe {
            if libc::syscall(libc::SYS_close_range, first_fd, libc::c_uint::MAX, libc::CLOSE_RANGE_CLOEXEC) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, on, unset, unset, unset) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::syscall(libc::SYS_landlock_restrict_self, self.ruleset.as_raw_fd(), no_flags) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        install_filter(&self.filter)
    }
}

/// Highest Landlock ABI the running kernel supports, or `None` without Landlock.
pub fn landlock_abi() -> Option<i32> {
    let no_attr_size: libc::size_t = 0;
    // SAFETY: a NULL attribute with size 0 and the VERSION flag only queries the ABI.
    let abi = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<libc::c_void>(),
            no_attr_size,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    (abi > 0).then(|| i32::try_from(abi).ok()).flatten()
}

/// Called by the worker from `main` before any thread exists: refuses `execve`/`execveat` from here
/// on, then checks that the launcher's confinement holds. A worker started any other way stops here.
pub fn lock_worker_before_threads() -> Result<(), String> {
    install_filter(&exec_filter()).map_err(|e| format!("cannot install the exec filter: {e}"))?;
    let unset: libc::c_ulong = 0;
    // SAFETY: read-only prctl queries.
    let (no_new_privs, seccomp_mode) = unsafe {
        (
            libc::prctl(libc::PR_GET_NO_NEW_PRIVS, unset, unset, unset, unset),
            libc::prctl(libc::PR_GET_SECCOMP, unset, unset, unset, unset),
        )
    };
    if no_new_privs != 1 {
        return Err("no_new_privs is not set".into());
    }
    if seccomp_mode != libc::SECCOMP_MODE_FILTER as libc::c_int {
        return Err("seccomp filter mode is not active".into());
    }
    if std::fs::File::open("/").is_ok() {
        return Err("the filesystem root is readable".into());
    }
    // SAFETY: socket(2) with constant arguments; a returned descriptor is closed at once.
    let unix_fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if unix_fd >= 0 {
        // SAFETY: `unix_fd` was just returned by socket(2) and is owned here.
        unsafe { libc::close(unix_fd) };
        return Err("UNIX sockets can be created".into());
    }
    Ok(())
}

fn build_ruleset(cfg: &SandboxConfig) -> Result<OwnedFd, LinuxConfineError> {
    let mut ruleset: RulesetCreated = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(AccessFs::from_all(ABI::V4))?
        .handle_access(AccessNet::BindTcp)?
        .create()?;

    // File rules carry only file-applicable rights.
    for exe in [cfg.worker_exe_path.as_path(), Path::new(ELF_LOADER)] {
        ruleset = ruleset.add_rule(PathBeneath::new(PathFd::new(exe)?, AccessFs::Execute | AccessFs::ReadFile))?;
    }
    for path in OPTIONAL_READ_ONLY.iter().map(Path::new) {
        let meta = match std::fs::metadata(path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(source) => return Err(LinuxConfineError::Inspect { path: path.to_path_buf(), source }),
        };
        let read = if meta.is_dir() { AccessFs::ReadFile | AccessFs::ReadDir } else { AccessFs::ReadFile.into() };
        ruleset = ruleset.add_rule(PathBeneath::new(PathFd::new(path)?, read))?;
    }
    if let Some(stage) = &cfg.writable_staging_dir {
        let staging = AccessFs::ReadFile
            | AccessFs::ReadDir
            | AccessFs::WriteFile
            | AccessFs::Truncate
            | AccessFs::MakeReg
            | AccessFs::MakeDir
            | AccessFs::RemoveFile
            | AccessFs::RemoveDir;
        ruleset = ruleset.add_rule(PathBeneath::new(PathFd::new(stage)?, staging))?;
    }
    if let Some(seed) = &cfg.readonly_seed_dir {
        ruleset = ruleset.add_rule(PathBeneath::new(PathFd::new(seed)?, AccessFs::ReadFile | AccessFs::ReadDir))?;
        // Seeding listens on a kernel-assigned port only; download mode may bind nothing.
        ruleset = ruleset.add_rule(NetPort::new(0, AccessNet::BindTcp))?;
    }
    Option::<OwnedFd>::from(ruleset).ok_or(LinuxConfineError::NotEnforced)
}

fn install_filter(filter: &[libc::sock_filter]) -> io::Result<()> {
    let prog = libc::sock_fprog { len: filter.len() as libc::c_ushort, filter: filter.as_ptr().cast_mut() };
    let no_flags: libc::c_uint = 0;
    // SAFETY: `prog` points at `filter`, which outlives the call; the kernel copies the program.
    let rc = unsafe { libc::syscall(libc::SYS_seccomp, libc::SECCOMP_SET_MODE_FILTER, no_flags, &raw const prog) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

const LOAD_WORD: u32 = libc::BPF_LD | libc::BPF_W | libc::BPF_ABS;
const JUMP_EQ: u32 = libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K;
#[cfg(target_arch = "x86_64")]
const JUMP_GE: u32 = libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K;
const JUMP_SET: u32 = libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K;
const AND: u32 = libc::BPF_ALU | libc::BPF_AND | libc::BPF_K;
const RETURN: u32 = libc::BPF_RET | libc::BPF_K;

const ALLOW: u32 = libc::SECCOMP_RET_ALLOW;
const DENY_EPERM: u32 = libc::SECCOMP_RET_ERRNO | (libc::EPERM as u32 & libc::SECCOMP_RET_DATA);
const DENY_ENOSYS: u32 = libc::SECCOMP_RET_ERRNO | (libc::ENOSYS as u32 & libc::SECCOMP_RET_DATA);

/// Low 32 bits of the first and second syscall arguments (little-endian).
const ARG0_LOW: usize = offset_of!(libc::seccomp_data, args);
const ARG1_LOW: usize = ARG0_LOW + 8;
/// `SOCK_TYPE_MASK`: the socket type without `SOCK_NONBLOCK` / `SOCK_CLOEXEC`.
const SOCK_TYPE_MASK: u32 = 0xf;

/// Classic BPF program builder; every branch target is a forward jump inside a fixed block.
struct Bpf(Vec<libc::sock_filter>);

impl Bpf {
    fn op(&mut self, code: u32, k: u32, jt: u8, jf: u8) {
        self.0.push(libc::sock_filter { code: code as u16, jt, jf, k });
    }

    fn load(&mut self, offset: usize) {
        self.op(LOAD_WORD, offset as u32, 0, 0);
    }

    fn ret(&mut self, action: u32) {
        self.op(RETURN, action, 0, 0);
    }

    /// Native architecture or kill; then the syscall number stays in the accumulator.
    fn prologue() -> Self {
        let mut b = Self(Vec::with_capacity(160));
        b.load(offset_of!(libc::seccomp_data, arch));
        b.op(JUMP_EQ, NATIVE_AUDIT_ARCH, 1, 0);
        b.ret(libc::SECCOMP_RET_KILL_PROCESS);
        b.load(offset_of!(libc::seccomp_data, nr));
        // x32 syscalls carry `__X32_SYSCALL_BIT` (0x40000000).
        #[cfg(target_arch = "x86_64")]
        {
            b.op(JUMP_GE, 0x4000_0000, 0, 1);
            b.ret(DENY_EPERM);
        }
        b
    }

    /// `if nr == syscall { return action }` with the accumulator untouched.
    fn refuse(&mut self, syscall: libc::c_long, action: u32) {
        self.op(JUMP_EQ, syscall as u32, 0, 1);
        self.ret(action);
    }
}

/// Launcher filter; `seed_mode` keeps `listen`/`accept`/`accept4`, which download mode refuses.
fn worker_filter(seed_mode: bool) -> Vec<libc::sock_filter> {
    let mut b = Bpf::prologue();

    // socket(domain, ..): only AF_INET and AF_INET6. Every path of this block returns.
    b.op(JUMP_EQ, libc::SYS_socket as u32, 0, 5);
    b.load(ARG0_LOW);
    b.op(JUMP_EQ, libc::AF_INET as u32, 2, 0);
    b.op(JUMP_EQ, libc::AF_INET6 as u32, 1, 0);
    b.ret(DENY_EPERM);
    b.ret(ALLOW);

    // socketpair(domain, type, ..): stream pairs only (the async runtime's signal wakeup). A datagram
    // pair could send to any UNIX datagram socket, abstract ones included. Every path returns.
    b.op(JUMP_EQ, libc::SYS_socketpair as u32, 0, 5);
    b.load(ARG1_LOW);
    b.op(AND, SOCK_TYPE_MASK, 0, 0);
    b.op(JUMP_EQ, libc::SOCK_STREAM as u32, 1, 0);
    b.ret(DENY_EPERM);
    b.ret(ALLOW);

    // clone(flags, ..): threads only. Every path of this block returns.
    b.op(JUMP_EQ, libc::SYS_clone as u32, 0, 4);
    b.load(ARG0_LOW);
    b.op(JUMP_SET, libc::CLONE_THREAD as u32, 1, 0);
    b.ret(DENY_EPERM);
    b.ret(ALLOW);

    // clone3 cannot be inspected (flags live in user memory); ENOSYS makes glibc use clone.
    b.refuse(libc::SYS_clone3, DENY_ENOSYS);
    for &syscall in DENIED_SYSCALLS.iter().chain(DENIED_LEGACY_SYSCALLS) {
        b.refuse(syscall, DENY_EPERM);
    }
    if !seed_mode {
        for syscall in DOWNLOAD_DENIED_SYSCALLS {
            b.refuse(syscall, DENY_EPERM);
        }
    }
    b.ret(ALLOW);
    b.0
}

fn exec_filter() -> Vec<libc::sock_filter> {
    let mut b = Bpf::prologue();
    b.refuse(libc::SYS_execve, DENY_EPERM);
    b.refuse(libc::SYS_execveat, DENY_EPERM);
    b.ret(ALLOW);
    b.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const JUMP_GE_ANY_ARCH: u32 = libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K;

    /// The kernel's `struct seccomp_data` layout: nr, arch, instruction pointer, six arguments.
    fn data_bytes(arch: u32, nr: libc::c_long, args: [u64; 6]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(size_of::<libc::seccomp_data>());
        bytes.extend((nr as i32).to_ne_bytes());
        bytes.extend(arch.to_ne_bytes());
        bytes.extend(0u64.to_ne_bytes());
        for arg in args {
            bytes.extend(arg.to_ne_bytes());
        }
        assert_eq!(bytes.len(), size_of::<libc::seccomp_data>());
        bytes
    }

    /// Classic BPF interpreter for the instructions the filters use.
    fn run(filter: &[libc::sock_filter], data: &[u8]) -> u32 {
        let mut acc = 0u32;
        let mut pc = 0usize;
        loop {
            let ins = filter.get(pc).unwrap_or_else(|| panic!("jump past the end at {pc}"));
            pc += 1;
            let jump = |taken: bool| usize::from(if taken { ins.jt } else { ins.jf });
            match u32::from(ins.code) {
                LOAD_WORD => {
                    let at = ins.k as usize;
                    acc = u32::from_ne_bytes(data[at..at + 4].try_into().expect("word"));
                }
                AND => acc &= ins.k,
                JUMP_EQ => pc += jump(acc == ins.k),
                JUMP_GE_ANY_ARCH => pc += jump(acc >= ins.k),
                JUMP_SET => pc += jump(acc & ins.k != 0),
                RETURN => return ins.k,
                other => panic!("unexpected opcode {other:#x}"),
            }
        }
    }

    fn call(filter: &[libc::sock_filter], nr: libc::c_long, args: [u64; 6]) -> u32 {
        run(filter, &data_bytes(NATIVE_AUDIT_ARCH, nr, args))
    }

    fn arg0(value: libc::c_int) -> [u64; 6] {
        [value as u64, 0, 0, 0, 0, 0]
    }

    fn socket_type(ty: libc::c_int) -> [u64; 6] {
        [libc::AF_UNIX as u64, ty as u64, 0, 0, 0, 0]
    }

    #[test]
    fn filters_refuse_and_allow_the_intended_syscalls() {
        let download = worker_filter(false);
        let seed = worker_filter(true);
        let exec = exec_filter();
        let no_args = [0u64; 6];

        for filter in [&download, &seed, &exec] {
            let foreign_arch = NATIVE_AUDIT_ARCH ^ 0x0000_00ff;
            assert_eq!(run(filter, &data_bytes(foreign_arch, libc::SYS_read, no_args)), libc::SECCOMP_RET_KILL_PROCESS);
            #[cfg(target_arch = "x86_64")]
            assert_eq!(call(filter, libc::SYS_read | 0x4000_0000, no_args), DENY_EPERM);
        }

        for filter in [&download, &seed] {
            for &nr in DENIED_SYSCALLS.iter().chain(DENIED_LEGACY_SYSCALLS) {
                assert_eq!(call(filter, nr, no_args), DENY_EPERM, "syscall {nr}");
            }
            assert_eq!(call(filter, libc::SYS_clone3, no_args), DENY_ENOSYS);

            for family in [libc::AF_INET, libc::AF_INET6] {
                assert_eq!(call(filter, libc::SYS_socket, arg0(family)), ALLOW, "family {family}");
            }
            for family in [libc::AF_UNIX, libc::AF_NETLINK, libc::AF_PACKET] {
                assert_eq!(call(filter, libc::SYS_socket, arg0(family)), DENY_EPERM, "family {family}");
            }

            for ty in [libc::SOCK_STREAM, libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC] {
                assert_eq!(call(filter, libc::SYS_socketpair, socket_type(ty)), ALLOW, "type {ty:#x}");
            }
            for ty in [libc::SOCK_DGRAM, libc::SOCK_SEQPACKET] {
                assert_eq!(call(filter, libc::SYS_socketpair, socket_type(ty)), DENY_EPERM, "type {ty:#x}");
            }

            let thread = libc::CLONE_VM
                | libc::CLONE_FS
                | libc::CLONE_FILES
                | libc::CLONE_SIGHAND
                | libc::CLONE_THREAD
                | libc::CLONE_SYSVSEM;
            assert_eq!(call(filter, libc::SYS_clone, arg0(thread)), ALLOW);
            for flags in [libc::SIGCHLD, libc::CLONE_VM | libc::CLONE_VFORK | libc::SIGCHLD] {
                assert_eq!(call(filter, libc::SYS_clone, arg0(flags)), DENY_EPERM, "flags {flags:#x}");
            }

            for nr in [
                libc::SYS_read,
                libc::SYS_write,
                libc::SYS_openat,
                libc::SYS_connect,
                libc::SYS_bind,
                libc::SYS_futex,
                libc::SYS_mmap,
                libc::SYS_execve,
            ] {
                assert_eq!(call(filter, nr, no_args), ALLOW, "syscall {nr}");
            }
        }

        for nr in DOWNLOAD_DENIED_SYSCALLS {
            assert_eq!(call(&download, nr, no_args), DENY_EPERM, "download syscall {nr}");
            assert_eq!(call(&seed, nr, no_args), ALLOW, "seed syscall {nr}");
        }

        for nr in [libc::SYS_execve, libc::SYS_execveat] {
            assert_eq!(call(&exec, nr, no_args), DENY_EPERM, "exec filter syscall {nr}");
        }
        assert_eq!(call(&exec, libc::SYS_read, no_args), ALLOW);
    }
}
