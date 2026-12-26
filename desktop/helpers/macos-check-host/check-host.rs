//! A single guest and a single outbound virtual socket. No host-side command
//! execution, storage attachment, host directory, networking, or device relay.

#[cfg(not(target_os = "macos"))]
compile_error!("cloak-check-host requires macOS and Virtualization.framework");

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    host::run_main()
}

#[cfg(target_os = "macos")]
mod host {
    use block2::RcBlock;
    use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
    use objc2::AnyThread;
    use objc2::ffi::NSUInteger;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2_foundation::{NSArray, NSError, NSFileHandle, NSString, NSURL};
    use objc2_virtualization::{
        VZEntropyDeviceConfiguration, VZFileHandleSerialPortAttachment, VZLinuxBootLoader,
        VZSerialPortConfiguration, VZSocketDeviceConfiguration,
        VZVirtioConsoleDeviceSerialPortConfiguration, VZVirtioEntropyDeviceConfiguration,
        VZVirtioSocketConnection, VZVirtioSocketDevice, VZVirtioSocketDeviceConfiguration,
        VZVirtualMachine, VZVirtualMachineConfiguration, VZVirtualMachineState,
    };
    use std::ffi::{c_int, c_void};
    use std::fmt;
    use std::fs::File;
    use std::io::{self, Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::process::ExitCode;
    use std::ptr::NonNull;
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::thread;
    use std::time::{Duration, Instant};

    const PROCESS_ALARM_SECS: libc::c_uint = 55;
    const GUEST_CPU_COUNT: NSUInteger = 2;
    const GUEST_MEMORY_BYTES: u64 = 768 * 1024 * 1024;
    const KERNEL_CMDLINE: &str = "console=hvc0 rdinit=/init quiet panic=1";
    const VSOCK_PORT: u32 = 41370;
    const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
    const CONNECT_RETRY_DELAY: Duration = Duration::from_millis(65);
    const MAX_GUEST_FRAME_BYTES: usize = 256 << 10;
    const MAX_REQUEST_FRAME_BYTES: usize = 16 << 20;

    #[link(name = "Virtualization", kind = "framework")]
    unsafe extern "C" {
        // Anchors a direct Mach-O symbol reference into `Virtualization.framework`
        // so `objc_getClass` always resolves `VZ*` classes even if `-dead_strip_dylibs`
        // is enabled at link time.
        #[link_name = "OBJC_CLASS_$_VZVirtualMachine"]
        static OBJC_CLASS_VZ_VIRTUAL_MACHINE: c_void;
    }

    enum Failure {
        Unsupported,
        Boot,
        Disconnected,
        Frame,
        Message(String),
        Io(io::Error),
    }

    impl fmt::Display for Failure {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::Unsupported => f.write_str("unsupported"),
                Self::Boot => f.write_str("boot"),
                Self::Disconnected => f.write_str("disconnected"),
                Self::Frame => f.write_str("frame"),
                Self::Message(msg) => f.write_str(msg),
                Self::Io(err) => fmt::Display::fmt(err, f),
            }
        }
    }

    /// Raw retained `VZVirtualMachine` pointer confined to its owning serial `DispatchQueue`.
    #[derive(Clone, Copy)]
    struct QueuePtr(NonNull<VZVirtualMachine>);

    // SAFETY: `QueuePtr` is private to `VmHandle` and its inner `VZVirtualMachine` is only
    // dereferenced or released inside closures executed on its owning serial `DispatchQueue`.
    unsafe impl Send for QueuePtr {}

    impl QueuePtr {
        /// # Safety
        /// Must run on the VM's serial `DispatchQueue` while the owning `VmHandle` is alive.
        unsafe fn as_ref(&self) -> &VZVirtualMachine {
            // SAFETY: Caller guarantees serial-queue execution and live ownership.
            unsafe { self.0.as_ref() }
        }

        /// # Safety
        /// Must run once during `VmHandle::drop` on the VM's serial `DispatchQueue`.
        unsafe fn release(self) {
            // SAFETY: `self.0` holds the sole `+1` retain count from `Retained::into_raw`.
            let _ = unsafe { Retained::from_raw(self.0.as_ptr()) };
        }
    }

    struct VmHandle {
        queue: DispatchRetained<DispatchQueue>,
        vm: QueuePtr,
    }

    impl VmHandle {
        fn new(kernel: &str, initrd: &str) -> Result<Self, Failure> {
            let queue =
                DispatchQueue::new("sh.regents.cloak.check-host.vm", DispatchQueueAttr::SERIAL);
            let mut created: Option<Result<QueuePtr, Failure>> = None;
            let created_slot = &mut created;
            let queue_ref: &DispatchQueue = &queue;
            queue.exec_sync(move || {
                *created_slot = Some(autoreleasepool(|_| {
                    let config = build_configuration(kernel, initrd)?;
                    // SAFETY: `config` passed `validateWithError:` and `queue_ref` is a
                    // serial `DispatchQueue` (`DispatchQueueAttr::SERIAL`).
                    let vm = unsafe {
                        VZVirtualMachine::initWithConfiguration_queue(
                            VZVirtualMachine::alloc(),
                            &config,
                            queue_ref,
                        )
                    };
                    let ptr = NonNull::new(Retained::into_raw(vm))
                        .expect("Retained::into_raw always returns a non-null pointer");
                    Ok(QueuePtr(ptr))
                }));
            });
            let vm = created.expect("serial dispatch queue closure always executes")?;
            Ok(Self { queue, vm })
        }

        fn on_queue<R: Send>(&self, f: impl FnOnce(&VZVirtualMachine) -> R + Send) -> R {
            let ptr = self.vm;
            let mut out = None;
            let out_slot = &mut out;
            self.queue.exec_sync(move || {
                // SAFETY: Running synchronously on the VM's serial `DispatchQueue` while
                // `&self` guarantees `self.vm` stays alive.
                let vm = unsafe { ptr.as_ref() };
                *out_slot = Some(f(vm));
            });
            out.expect("serial dispatch queue closure always executes")
        }

        fn start(&self) -> Result<(), Failure> {
            let (tx, rx) = mpsc::sync_channel(1);
            self.on_queue(move |vm| {
                let block = error_completion_block(tx);
                // SAFETY: Running on the VM's serial `DispatchQueue`; `block` is a
                // heap-allocated Objective-C block with `Send + 'static` captures.
                unsafe { vm.startWithCompletionHandler(&block) };
            });
            rx.recv().map_err(|_| Failure::Boot)?
        }

        fn stop_if_possible(&self) -> Result<(), Failure> {
            let (tx, rx) = mpsc::sync_channel(1);
            let started = self.on_queue(move |vm| {
                // SAFETY: Running on the VM's serial `DispatchQueue`.
                if !unsafe { vm.canStop() } {
                    return false;
                }
                let block = error_completion_block(tx);
                // SAFETY: Running on the VM's serial `DispatchQueue`; `block` is a
                // heap-allocated Objective-C block with `Send + 'static` captures.
                unsafe { vm.stopWithCompletionHandler(&block) };
                true
            });
            if !started {
                return Ok(());
            }
            match rx.recv() {
                Ok(Ok(())) => Ok(()),
                Ok(Err(err)) => {
                    // SAFETY (closure): Running on the VM's serial `DispatchQueue`.
                    if self.on_queue(|vm| unsafe { vm.state() }) == VZVirtualMachineState::Stopped {
                        Ok(())
                    } else {
                        Err(err)
                    }
                }
                Err(_) => Err(Failure::Boot),
            }
        }

        fn open_socket(&self) -> Result<File, Failure> {
            let deadline = Instant::now() + CONNECT_TIMEOUT;
            loop {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    return Err(Failure::Boot);
                };
                let (tx, rx) = mpsc::sync_channel::<c_int>(1);
                let dispatched = self.on_queue(move |vm| {
                    autoreleasepool(|_| {
                        // SAFETY: Running on the VM's serial `DispatchQueue`.
                        if unsafe { vm.state() } != VZVirtualMachineState::Running {
                            return false;
                        }
                        // SAFETY: Running on the VM's serial `DispatchQueue`.
                        let Some(device) = unsafe { vm.socketDevices() }
                            .firstObject()
                            .and_then(|dev| dev.downcast::<VZVirtioSocketDevice>().ok())
                        else {
                            return false;
                        };
                        let block = RcBlock::new(
                            move |conn: *mut VZVirtioSocketConnection, err: *mut NSError| {
                                autoreleasepool(|_| {
                                    let fd = duplicate_and_close_connection(conn, err);
                                    if tx.try_send(fd).is_err() && fd >= 0 {
                                        // SAFETY: `fd` is a freshly duplicated descriptor owned
                                        // solely by this callback; the waiter already timed out.
                                        unsafe { libc::close(fd) };
                                    }
                                });
                            },
                        );
                        // SAFETY: Running on the VM's serial `DispatchQueue`; `block` is a
                        // heap-allocated Objective-C block with `Send + 'static` captures.
                        unsafe { device.connectToPort_completionHandler(VSOCK_PORT, &block) };
                        true
                    })
                });
                if !dispatched {
                    return Err(Failure::Boot);
                }

                match rx.recv_timeout(remaining) {
                    Ok(fd) if fd >= 0 => return configure_blocking_channel(fd),
                    Ok(_) => {
                        if let Some(left) = deadline.checked_duration_since(Instant::now()) {
                            thread::sleep(CONNECT_RETRY_DELAY.min(left));
                        }
                    }
                    Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                        return Err(Failure::Boot);
                    }
                }
            }
        }
    }

    impl Drop for VmHandle {
        fn drop(&mut self) {
            let ptr = self.vm;
            self.queue.exec_sync(move || {
                // SAFETY: `VmHandle::drop` runs once and releases the retained
                // `VZVirtualMachine` synchronously on its owning serial `DispatchQueue`.
                unsafe { ptr.release() };
            });
        }
    }

    pub(crate) fn run_main() -> ExitCode {
        // SAFETY: POSIX `alarm(55)` has no pointer or aliasing invariants and enforces a
        // hard 55-second ceiling on helper execution.
        unsafe {
            libc::alarm(PROCESS_ALARM_SECS);
        }
        match run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                let _ = writeln!(io::stderr().lock(), "Cloak Linux helper: {err}");
                ExitCode::FAILURE
            }
        }
    }

    fn run() -> Result<(), Failure> {
        let args: Vec<_> = std::env::args_os().collect();
        if args.len() != 3 {
            return Err(Failure::Unsupported);
        }
        let (Some(kernel), Some(initrd)) = (
            args[1].to_str().filter(|path| !path.is_empty()),
            args[2].to_str().filter(|path| !path.is_empty()),
        ) else {
            return Err(Failure::Unsupported);
        };
        ensure_virtualization_framework_linked();
        // SAFETY: This class query does not access a guest or any queue-bound state.
        if !unsafe { VZVirtualMachine::isSupported() } {
            return Err(Failure::Unsupported);
        }

        let vm = VmHandle::new(kernel, initrd)?;
        vm.start()?;
        let outcome = (|| -> Result<(), Failure> {
            let channel = vm.open_socket()?;
            exchange(channel)
        })();
        match outcome {
            Ok(()) => vm.stop_if_possible(),
            Err(err) => {
                let _ = vm.stop_if_possible();
                Err(err)
            }
        }
    }

    fn ensure_virtualization_framework_linked() {
        // SAFETY: Taking the raw address of an exported Mach-O class symbol never
        // dereferences it and keeps `Virtualization.framework` linked into the binary.
        let class_sym = &raw const OBJC_CLASS_VZ_VIRTUAL_MACHINE;
        std::hint::black_box(class_sym);
    }

    fn build_configuration(
        kernel: &str,
        initrd: &str,
    ) -> Result<Retained<VZVirtualMachineConfiguration>, Failure> {
        let kernel_url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(kernel), false);
        let initrd_url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(initrd), false);
        // SAFETY: Build the guest on its own serial queue using local file URLs,
        // a write-only console and a single virtual socket. Validate before use.
        unsafe {
            let loader =
                VZLinuxBootLoader::initWithKernelURL(VZLinuxBootLoader::alloc(), &kernel_url);
            loader.setInitialRamdiskURL(Some(&initrd_url));
            loader.setCommandLine(&NSString::from_str(KERNEL_CMDLINE));

            let stderr = NSFileHandle::fileHandleWithStandardError();
            let attachment =
                VZFileHandleSerialPortAttachment::initWithFileHandleForReading_fileHandleForWriting(
                    VZFileHandleSerialPortAttachment::alloc(),
                    None,
                    Some(&stderr),
                );
            let console = VZVirtioConsoleDeviceSerialPortConfiguration::new();
            console.setAttachment(Some(attachment.as_ref()));

            let entropy = VZVirtioEntropyDeviceConfiguration::new();
            let socket = VZVirtioSocketDeviceConfiguration::new();

            let config = VZVirtualMachineConfiguration::new();
            config.setCPUCount(GUEST_CPU_COUNT);
            config.setMemorySize(GUEST_MEMORY_BYTES);
            config.setBootLoader(Some(loader.as_ref()));
            config.setSerialPorts(&NSArray::<VZSerialPortConfiguration>::from_slice(&[
                console.as_ref(),
            ]));
            config.setEntropyDevices(&NSArray::<VZEntropyDeviceConfiguration>::from_slice(&[
                entropy.as_ref(),
            ]));
            config.setSocketDevices(&NSArray::<VZSocketDeviceConfiguration>::from_slice(&[
                socket.as_ref(),
            ]));
            config
                .validateWithError()
                .map_err(|err| Failure::Message(err.to_string()))?;
            Ok(config)
        }
    }

    fn error_completion_block(
        tx: mpsc::SyncSender<Result<(), Failure>>,
    ) -> RcBlock<dyn Fn(*mut NSError)> {
        RcBlock::new(move |err: *mut NSError| {
            autoreleasepool(|_| {
                let _ = tx.try_send(nserror_to_result(err));
            });
        })
    }

    fn nserror_to_result(err: *mut NSError) -> Result<(), Failure> {
        // SAFETY: Virtualization.framework passes either null (success) or a valid `NSError`
        // pointer for the synchronous lifetime of the completion handler.
        match unsafe { err.as_ref() } {
            None => Ok(()),
            Some(err) => Err(Failure::Message(err.to_string())),
        }
    }

    fn duplicate_and_close_connection(
        conn: *mut VZVirtioSocketConnection,
        err: *mut NSError,
    ) -> c_int {
        // SAFETY: Virtualization.framework passes either null or a valid
        // `VZVirtioSocketConnection` pointer for the synchronous lifetime of the callback.
        let Some(conn) = (unsafe { conn.as_ref() }) else {
            return -1;
        };
        let dup_fd = if err.is_null() {
            // SAFETY: Connection remains live until we close it on the callback queue.
            let raw_fd = unsafe { conn.fileDescriptor() };
            if raw_fd >= 0 {
                // SAFETY: `raw_fd` is an open descriptor owned by `conn` until `conn.close()`.
                // `F_DUPFD_CLOEXEC` duplicates it atomically with `FD_CLOEXEC` set.
                unsafe { libc::fcntl(raw_fd, libc::F_DUPFD_CLOEXEC, 0) }
            } else {
                -1
            }
        } else {
            -1
        };
        // SAFETY: The callback owns this still-open connection.
        unsafe { conn.close() };
        dup_fd
    }

    fn configure_blocking_channel(fd: c_int) -> Result<File, Failure> {
        // SAFETY: `fd` is a valid, freshly duplicated descriptor (`>= 0`) with sole ownership.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        // SAFETY: `owned` holds an open descriptor valid for the duration of this call.
        let flags = unsafe { libc::fcntl(owned.as_raw_fd(), libc::F_GETFL) };
        if flags < 0 {
            return Err(Failure::Boot);
        }
        if (flags & libc::O_NONBLOCK) != 0 {
            // SAFETY: `owned` holds an open descriptor; we preserve all status flags except
            // `O_NONBLOCK` so `Read`/`Write` block on the vsock stream.
            if unsafe { libc::fcntl(owned.as_raw_fd(), libc::F_SETFL, flags & !libc::O_NONBLOCK) }
                < 0
            {
                return Err(Failure::Boot);
            }
        }
        Ok(File::from(owned))
    }

    fn exchange(mut channel: File) -> Result<(), Failure> {
        let mut stdin = io::stdin().lock();
        let mut stdout = io::stdout().lock();
        forward(&mut channel, &mut stdout, MAX_GUEST_FRAME_BYTES)?; // guest ready
        forward(&mut stdin, &mut channel, MAX_REQUEST_FRAME_BYTES)?; // host snapshot and request
        forward(&mut channel, &mut stdout, MAX_GUEST_FRAME_BYTES)?; // snapshot loaded, command running
        forward(&mut channel, &mut stdout, MAX_GUEST_FRAME_BYTES)?; // final exit and excerpt
        drop(channel);
        Ok(())
    }

    fn forward<R: Read, W: Write>(
        input: &mut R,
        output: &mut W,
        maximum: usize,
    ) -> Result<(), Failure> {
        let mut header = [0u8; 4];
        read_exact_frame(input, &mut header)?;
        let size = usize::try_from(u32::from_be_bytes(header)).map_err(|_| Failure::Frame)?;
        if !(1..=maximum).contains(&size) {
            return Err(Failure::Frame);
        }
        let mut payload = vec![0u8; size];
        read_exact_frame(input, &mut payload)?;
        output.write_all(&header).map_err(Failure::Io)?;
        output.write_all(&payload).map_err(Failure::Io)?;
        output.flush().map_err(Failure::Io)?;
        Ok(())
    }

    fn read_exact_frame<R: Read>(input: &mut R, buf: &mut [u8]) -> Result<(), Failure> {
        input.read_exact(buf).map_err(|err| {
            if err.kind() == io::ErrorKind::UnexpectedEof {
                Failure::Disconnected
            } else {
                Failure::Io(err)
            }
        })
    }
}
