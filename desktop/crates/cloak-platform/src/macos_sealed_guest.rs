//! The small host side of the macOS payment VM. No caller gets a general purpose
//! virtual socket, filesystem share or network device.
use std::ffi::{CString, c_char, c_int, c_void};
use std::io;
use std::os::fd::{FromRawFd, IntoRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::ptr::NonNull;

unsafe extern "C" {
    fn cloak_guest_disk_key(blank: bool, owner_profile: bool, output: *mut u8) -> i32;
    fn cloak_guest_boot(
        kernel: *const c_char,
        initrd: *const c_char,
        disk: *const c_char,
        disk_fd: c_int,
        console: c_int,
        context: *mut c_void,
        accept: unsafe extern "C" fn(*mut c_void, c_int),
    ) -> *mut c_void;
    fn cloak_guest_connect(handle: *mut c_void, port: u32) -> c_int;
    fn cloak_guest_running(handle: *mut c_void) -> bool;
    fn cloak_guest_reclaim(handle: *mut c_void);
    fn cloak_guest_close(handle: *mut c_void);
}

pub struct MacSealedGuest {
    handle: NonNull<c_void>,
    // Kept alive until shutdown has drained the framework's serial queue.
    _relay: Box<dyn Fn(UnixStream) + Send + Sync>,
}

// SAFETY: Each VZVirtualMachine is accessed exclusively on its own dispatch queue.
// The callback is Send + Sync. close() synchronously clears the pointer on that queue.
unsafe impl Send for MacSealedGuest {}
unsafe impl Sync for MacSealedGuest {}

unsafe extern "C" fn relay<F: Fn(UnixStream)>(ctx: *mut c_void, fd: c_int) {
    // SAFETY: the native delegate hands us a distinct open descriptor and the boxed
    // callback passed to boot(). It cannot call this after cloak_guest_close().
    let listener = unsafe { &*ctx.cast::<F>() };
    listener(unsafe { UnixStream::from_raw_fd(fd) });
}

impl MacSealedGuest {
    /// Read the existing 0.11.12 disk key. Never replace a key in place.
    pub fn disk_key(blank: bool, owner_profile: bool, output: &mut [u8; 32]) -> Result<(), String> {
        // SAFETY: the caller owns all 32 bytes and the synchronous call retains no pointer.
        match unsafe { cloak_guest_disk_key(blank, owner_profile, output.as_mut_ptr()) } {
            0 => Ok(()),
            -25300 => Err(
                "This payment disk needs its original Keychain key. The disk was left in place."
                    .into(),
            ),
            -128 => Err("Keychain access canceled.".into()),
            code => Err(format!(
                "Couldn’t open the payment key in Keychain ({code})."
            )),
        }
    }

    /// Blocks during boot. Use a worker, never the main event loop.
    pub fn start<F: Fn(UnixStream) + Send + Sync + 'static>(
        kernel: &Path,
        initrd: &Path,
        disk: Option<(&Path, std::fs::File)>,
        console: UnixStream,
        on_tor: F,
    ) -> io::Result<Self> {
        let path = |p: &Path| CString::new(p.as_os_str().as_bytes());
        let kernel = path(kernel)?;
        let initrd = path(initrd)?;
        let (disk, disk_fd) = match disk {
            Some((image, lock)) => (Some(path(image)?), lock.into_raw_fd()),
            None => (None, -1),
        };
        let mut listener = Box::new(on_tor);
        // SAFETY: all paths live through boot(), which owns both descriptors,
        // copies its URLs, and retains only the stable listener pointer on success.
        let raw = unsafe {
            cloak_guest_boot(
                kernel.as_ptr(),
                initrd.as_ptr(),
                disk.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
                disk_fd,
                console.into_raw_fd(),
                std::ptr::from_mut(&mut *listener).cast(),
                relay::<F>,
            )
        };
        let handle =
            NonNull::new(raw).ok_or_else(|| io::Error::other("Couldn’t start the sealed VM."))?;
        Ok(Self {
            handle,
            _relay: listener,
        })
    }

    pub fn running(&self) -> bool {
        // SAFETY: the handle is retained until Drop.
        unsafe { cloak_guest_running(self.handle.as_ptr()) }
    }

    pub fn reclaim_idle_memory(&self) {
        // SAFETY: the asynchronous balloon operation retains the native object.
        unsafe { cloak_guest_reclaim(self.handle.as_ptr()) }
    }

    pub fn payment_stream(&self) -> io::Result<UnixStream> {
        self.connect(8021)
    }
    pub fn sender_stream(&self) -> io::Result<UnixStream> {
        self.connect(8020)
    }

    fn connect(&self, port: u32) -> io::Result<UnixStream> {
        // SAFETY: the handle is retained until Drop. A successful call returns a
        // newly owned descriptor and leaves no VZ objects on this thread.
        let fd = unsafe { cloak_guest_connect(self.handle.as_ptr(), port) };
        if fd < 0 {
            return Err(io::ErrorKind::NotConnected.into());
        }
        Ok(unsafe { UnixStream::from_raw_fd(fd) })
    }
}

impl Drop for MacSealedGuest {
    fn drop(&mut self) {
        // SAFETY: release the unique retained handle before dropping the listener.
        unsafe { cloak_guest_close(self.handle.as_ptr()) };
    }
}
