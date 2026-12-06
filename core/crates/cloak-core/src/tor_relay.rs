//! The host end of the Sealed VM's Tor port, the guest's one way out (the Mac's
//! `host/Sources/CloakHost/TorRelay.swift`). Each connection the guest opens to its Tor port
//! must open with a SOCKS5 greeting (RFC 1928) that offers only no authentication or a user
//! name and password (RFC 1929), which is what torsocks, the daemon and the payer send;
//! anything else is closed without a byte sent anywhere. The greeting and everything after it
//! go to tor's SOCKS port on this PC, and tor's answers come back, until either end closes.
//! The relay takes no address from the guest: its one destination is tor, and while tor is
//! not running, nothing.

use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use crate::hyperv_guest::validate_socks5_greeting;

/// How long each read of the greeting may wait (`TorRelay.greetingTimeout`).
const GREETING_TIMEOUT: Duration = Duration::from_secs(10);

/// The guest's end of one connection to its Tor port, as the relay uses it: on Windows, the
/// Hyper-V socket the Sealed VM opened.
pub trait GuestSocket: Read + Write + Send + Sized + 'static {
    /// Limits how long each read waits; `None` lifts the limit.
    fn limit_reads(&self, limit: Option<Duration>) -> io::Result<()>;
    /// Another handle on the same connection, for its other direction.
    fn try_clone(&self) -> io::Result<Self>;
    /// Ends the connection both ways, from whichever of its handles.
    fn hang_up(&self);
}

#[cfg(windows)]
impl GuestSocket for socket2::Socket {
    fn limit_reads(&self, limit: Option<Duration>) -> io::Result<()> {
        self.set_read_timeout(limit)
    }

    fn try_clone(&self) -> io::Result<Self> {
        socket2::Socket::try_clone(self)
    }

    fn hang_up(&self) {
        let _ = self.shutdown(Shutdown::Both);
    }
}

/// Carries the guest's connections to its Tor port to tor, each on threads of its own, as
/// streams through Tor run side by side and for as long as they last (`TorRelay.accept`).
pub struct TorRelay {
    /// The guest's connections being carried now.
    open: Arc<AtomicUsize>,
    /// Takes a line for the session log, which never holds an address or the guest's bytes.
    note: Arc<dyn Fn(&'static str) + Send + Sync>,
}

impl TorRelay {
    /// The most connections the guest has at once. Each holds two threads on this PC, so a
    /// guest that keeps opening them is hung up on past this many.
    const MAX_CONNECTIONS: usize = 256;

    /// A relay that writes what it refuses with `note`.
    pub fn new(note: impl Fn(&'static str) + Send + Sync + 'static) -> Self {
        Self {
            open: Arc::new(AtomicUsize::new(0)),
            note: Arc::new(note),
        }
    }

    /// Carries one connection from the guest to the tor whose SOCKS address `tor` gives once
    /// the greeting has come, on threads of its own; hangs up on it at once when the guest
    /// already has [`Self::MAX_CONNECTIONS`] open.
    pub fn serve<G: GuestSocket>(
        &self,
        guest: G,
        tor: impl FnOnce() -> Option<SocketAddr> + Send + 'static,
    ) {
        if self.open.fetch_add(1, Ordering::SeqCst) >= Self::MAX_CONNECTIONS {
            self.open.fetch_sub(1, Ordering::SeqCst);
            guest.hang_up();
            return;
        }
        let open = Arc::clone(&self.open);
        let note = Arc::clone(&self.note);
        thread::spawn(move || {
            carry(guest, tor, &*note);
            open.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

/// Takes the greeting, then carries the connection to tor until either end closes
/// (`TorRelay.serve`).
fn carry(
    mut guest: impl GuestSocket,
    tor: impl FnOnce() -> Option<SocketAddr>,
    note: &dyn Fn(&'static str),
) {
    let Some(greeting) = greeting(&mut guest) else {
        note("refused a Tor port connection that did not open with a SOCKS5 greeting");
        guest.hang_up();
        return;
    };
    // tor listens on this PC alone, so any other address is never connected to.
    let socks = tor()
        .filter(|address| address.ip().is_loopback())
        .and_then(|address| TcpStream::connect(address).ok());
    let Some(mut socks) = socks else {
        note("cannot reach tor; closed a Tor port connection without an answer");
        guest.hang_up();
        return;
    };
    let (Ok(mut to_guest), Ok(mut from_tor)) = (guest.try_clone(), socks.try_clone()) else {
        end(&guest, &socks);
        return;
    };
    if socks.write_all(&greeting).is_err() {
        end(&guest, &socks);
        return;
    }
    // tor listens on a loopback network port here and answers as on one, so the Mac's rewrite
    // of tor's answers, needed only for the socket file tor listens on there, has no place:
    // after the greeting the connection is a plain byte pipe. Each direction copies until its
    // source ends or its destination fails, then shuts both sockets, which ends the other
    // direction too.
    let answers = thread::spawn(move || {
        let _ = io::copy(&mut from_tor, &mut to_guest);
        end(&to_guest, &from_tor);
    });
    let _ = io::copy(&mut guest, &mut socks);
    end(&guest, &socks);
    let _ = answers.join();
}

/// Version 5, the number of methods, then the methods, each 0 (no authentication) or 2 (user
/// name and password), each read waiting at most [`GREETING_TIMEOUT`], with the limit lifted
/// once it has come (`TorRelay.greeting`); `None` for anything else.
fn greeting(guest: &mut impl GuestSocket) -> Option<Vec<u8>> {
    guest.limit_reads(Some(GREETING_TIMEOUT)).ok()?;
    let mut greeting = vec![0; 2];
    guest.read_exact(&mut greeting).ok()?;
    // Another version is refused before any more is read.
    if greeting[0] != 5 {
        return None;
    }
    greeting.resize(2 + usize::from(greeting[1]), 0);
    guest.read_exact(&mut greeting[2..]).ok()?;
    if !validate_socks5_greeting(&greeting) {
        return None;
    }
    guest.limit_reads(None).ok()?;
    Some(greeting)
}

/// Shuts both ends of a carried connection (`TorRelay.end`).
fn end(guest: &impl GuestSocket, socks: &TcpStream) {
    guest.hang_up();
    let _ = socks.shutdown(Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, TcpListener};

    use super::*;

    /// A TCP connection stands in for the guest's Hyper-V socket.
    impl GuestSocket for TcpStream {
        fn limit_reads(&self, limit: Option<Duration>) -> io::Result<()> {
            self.set_read_timeout(limit)
        }

        fn try_clone(&self) -> io::Result<Self> {
            TcpStream::try_clone(self)
        }

        fn hang_up(&self) {
            let _ = self.shutdown(Shutdown::Both);
        }
    }

    fn loopback_listener() -> TcpListener {
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap()
    }

    /// Opens a connection as the guest would, has `relay` serve its host end with tor at
    /// `tor`, and returns the guest's end.
    fn guest_connects(relay: &TorRelay, tor: Option<SocketAddr>) -> TcpStream {
        let port = loopback_listener();
        let guest = TcpStream::connect(port.local_addr().unwrap()).unwrap();
        let (host_end, _) = port.accept().unwrap();
        relay.serve(host_end, move || tor);
        guest
    }

    /// True once the relay has closed `guest` without sending it a byte; false when a byte
    /// comes or the connection is still open after two seconds.
    fn closed_without_a_byte(guest: &mut TcpStream) -> bool {
        guest.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        match guest.read(&mut [0; 1]) {
            Ok(0) => true,
            Ok(_) => false,
            Err(e) => !matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut),
        }
    }

    /// True when the stand-in tor has a connection waiting.
    fn tor_was_reached(tor: &TcpListener) -> bool {
        tor.set_nonblocking(true).unwrap();
        let reached = tor.accept().is_ok();
        tor.set_nonblocking(false).unwrap();
        reached
    }

    /// Anything that does not open with a SOCKS5 greeting offering only no authentication or
    /// a user name and password is closed without a byte, and tor sees nothing of it.
    #[test]
    fn a_connection_without_a_socks5_greeting_never_reaches_tor() {
        let tor = loopback_listener();
        let relay = TorRelay::new(|_| {});
        let openings: [&[u8]; 5] = [
            b"GET / HTTP/1.1\r\n",
            &[0x04, 0x01, 0x00],
            &[0x05, 0x00],
            &[0x05, 0x01, 0x01],
            &[0x05, 0x02, 0x00, 0x80],
        ];
        for opening in openings {
            let mut guest = guest_connects(&relay, Some(tor.local_addr().unwrap()));
            guest.write_all(opening).unwrap();
            assert!(closed_without_a_byte(&mut guest), "{opening:?}");
            assert!(!tor_was_reached(&tor), "{opening:?}");
        }
        // A greeting cut short ends with the connection.
        let mut guest = guest_connects(&relay, Some(tor.local_addr().unwrap()));
        guest.write_all(&[0x05, 0x02, 0x00]).unwrap();
        guest.shutdown(Shutdown::Write).unwrap();
        assert!(closed_without_a_byte(&mut guest));
        assert!(!tor_was_reached(&tor));
    }

    /// With tor not running, or at an address that is not loopback, a good greeting is
    /// closed unanswered and nothing is connected to. `0.0.0.0` is not a loopback address,
    /// yet this PC would carry a connection to it to the stand-in tor.
    #[test]
    fn the_relay_connects_only_to_a_loopback_tor() {
        let tor = loopback_listener();
        let port = tor.local_addr().unwrap().port();
        let off_loopback = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
        let relay = TorRelay::new(|_| {});
        for address in [None, Some(off_loopback)] {
            let mut guest = guest_connects(&relay, address);
            guest.write_all(&[0x05, 0x01, 0x00]).unwrap();
            assert!(closed_without_a_byte(&mut guest), "{address:?}");
            assert!(!tor_was_reached(&tor), "{address:?}");
        }
    }

    /// After a good greeting tor receives exactly it, bytes pass both ways unchanged, and
    /// either end closing ends the other.
    #[test]
    fn after_a_greeting_bytes_pass_both_ways_until_one_end_closes() {
        let tor = loopback_listener();
        let relay = TorRelay::new(|_| {});
        let greeting = [0x05, 0x02, 0x00, 0x02];

        let mut guest = guest_connects(&relay, Some(tor.local_addr().unwrap()));
        guest.write_all(&greeting).unwrap();
        let (mut socks, _) = tor.accept().unwrap();
        let mut received = [0; 4];
        socks.read_exact(&mut received).unwrap();
        assert_eq!(received, greeting);
        socks.write_all(&[0x05, 0x02]).unwrap();
        let mut answer = [0; 2];
        guest.read_exact(&mut answer).unwrap();
        assert_eq!(answer, [0x05, 0x02]);
        guest.write_all(b"request").unwrap();
        let mut request = [0; 7];
        socks.read_exact(&mut request).unwrap();
        assert_eq!(&request, b"request");
        // The guest closing ends tor's end too, with nothing more sent to it.
        drop(guest);
        let mut rest = Vec::new();
        socks.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty());

        let mut guest = guest_connects(&relay, Some(tor.local_addr().unwrap()));
        guest.write_all(&[0x05, 0x01, 0x00]).unwrap();
        let (mut socks, _) = tor.accept().unwrap();
        socks.read_exact(&mut [0; 3]).unwrap();
        socks.write_all(b"answer").unwrap();
        let mut answer = [0; 6];
        guest.read_exact(&mut answer).unwrap();
        assert_eq!(&answer, b"answer");
        // tor closing ends the guest's end too.
        drop(socks);
        assert!(closed_without_a_byte(&mut guest));
    }

    /// A guest that keeps opening connections is hung up on past the limit, so it cannot use
    /// up this PC's threads; a connection that ends makes room for another.
    #[test]
    fn the_relay_hangs_up_on_connections_past_its_limit() {
        let relay = TorRelay::new(|_| {});
        // Each waits for its greeting, holding its place.
        let mut held: Vec<_> = (0..TorRelay::MAX_CONNECTIONS)
            .map(|_| guest_connects(&relay, None))
            .collect();
        let mut over = guest_connects(&relay, None);
        assert!(closed_without_a_byte(&mut over));

        // The relay lets go of a connection the guest ends, and the next one is kept.
        drop(held.pop());
        for _ in 0..200 {
            let mut next = guest_connects(&relay, None);
            if !closed_without_a_byte(&mut next) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("a connection that ended made no room for another");
    }
}
