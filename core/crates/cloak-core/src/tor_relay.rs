//! The host end of the Sealed VM's Tor port (`TorRelay.swift`): validates SOCKS5 greetings
//! (RFC 1928, methods 0 or 2 only) and relays solely to loopback Tor.

use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use crate::hyperv_guest::validate_socks5_greeting;

const GREETING_TIMEOUT: Duration = Duration::from_secs(10);

/// The guest's end of one connection to its Tor port.
pub trait GuestSocket: Read + Write + Send + Sized + 'static {
    fn limit_reads(&self, limit: Option<Duration>) -> io::Result<()>;
    fn try_clone(&self) -> io::Result<Self>;
    fn hang_up(&self);
}

#[cfg(windows)]
impl GuestSocket for socket2::Socket {
    fn limit_reads(&self, limit: Option<Duration>) -> io::Result<()> { self.set_read_timeout(limit) }
    fn try_clone(&self) -> io::Result<Self> { socket2::Socket::try_clone(self) }
    fn hang_up(&self) { let _ = self.shutdown(Shutdown::Both); }
}

/// Carries the guest's connections to its Tor port to loopback Tor (capped at 256 concurrent).
pub struct TorRelay {
    open: Arc<AtomicUsize>,
    note: Arc<dyn Fn(&'static str) + Send + Sync>,
}

impl TorRelay {
    const MAX_CONNECTIONS: usize = 256;

    pub fn new(note: impl Fn(&'static str) + Send + Sync + 'static) -> Self {
        Self { open: Arc::new(AtomicUsize::new(0)), note: Arc::new(note) }
    }

    pub fn serve<G: GuestSocket>(&self, guest: G, tor: impl FnOnce() -> Option<SocketAddr> + Send + 'static) {
        if self.open.fetch_add(1, Ordering::SeqCst) >= Self::MAX_CONNECTIONS {
            self.open.fetch_sub(1, Ordering::SeqCst);
            guest.hang_up();
            return;
        }
        let (open, note) = (Arc::clone(&self.open), Arc::clone(&self.note));
        thread::spawn(move || {
            carry(guest, tor, &*note);
            open.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

fn carry(mut guest: impl GuestSocket, tor: impl FnOnce() -> Option<SocketAddr>, note: &dyn Fn(&'static str)) {
    let Some(greeting) = greeting(&mut guest) else {
        note("refused a Tor port connection that did not open with a SOCKS5 greeting");
        guest.hang_up();
        return;
    };
    let socks = tor().filter(|a| a.ip().is_loopback()).and_then(|a| TcpStream::connect(a).ok());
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
    let answers = thread::spawn(move || {
        let _ = io::copy(&mut from_tor, &mut to_guest);
        end(&to_guest, &from_tor);
    });
    let _ = io::copy(&mut guest, &mut socks);
    end(&guest, &socks);
    let _ = answers.join();
}

fn greeting(guest: &mut impl GuestSocket) -> Option<Vec<u8>> {
    guest.limit_reads(Some(GREETING_TIMEOUT)).ok()?;
    let mut buf = vec![0; 2];
    guest.read_exact(&mut buf).ok()?;
    if buf[0] != 5 { return None; }
    buf.resize(2 + usize::from(buf[1]), 0);
    guest.read_exact(&mut buf[2..]).ok()?;
    if !validate_socks5_greeting(&buf) { return None; }
    guest.limit_reads(None).ok()?;
    Some(buf)
}

fn end(guest: &impl GuestSocket, socks: &TcpStream) {
    guest.hang_up();
    let _ = socks.shutdown(Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, TcpListener};
    use super::*;

    impl GuestSocket for TcpStream {
        fn limit_reads(&self, limit: Option<Duration>) -> io::Result<()> { self.set_read_timeout(limit) }
        fn try_clone(&self) -> io::Result<Self> { TcpStream::try_clone(self) }
        fn hang_up(&self) { let _ = self.shutdown(Shutdown::Both); }
    }

    fn loopback_listener() -> TcpListener { TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap() }

    fn guest_connects(relay: &TorRelay, tor: Option<SocketAddr>) -> TcpStream {
        let port = loopback_listener();
        let guest = TcpStream::connect(port.local_addr().unwrap()).unwrap();
        let (host_end, _) = port.accept().unwrap();
        relay.serve(host_end, move || tor);
        guest
    }

    fn closed_without_a_byte(guest: &mut TcpStream) -> bool {
        guest.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        match guest.read(&mut [0; 1]) {
            Ok(0) => true,
            Ok(_) => false,
            Err(e) => !matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut),
        }
    }

    fn tor_was_reached(tor: &TcpListener) -> bool {
        tor.set_nonblocking(true).unwrap();
        let reached = tor.accept().is_ok();
        tor.set_nonblocking(false).unwrap();
        reached
    }

    #[test]
    fn a_connection_without_a_socks5_greeting_never_reaches_tor() {
        let (tor, relay) = (loopback_listener(), TorRelay::new(|_| {}));
        let openings: [&[u8]; 5] = [b"GET / HTTP/1.1\r\n", &[0x04, 0x01, 0x00], &[0x05, 0x00], &[0x05, 0x01, 0x01], &[0x05, 0x02, 0x00, 0x80]];
        for opening in openings {
            let mut guest = guest_connects(&relay, Some(tor.local_addr().unwrap()));
            guest.write_all(opening).unwrap();
            assert!(closed_without_a_byte(&mut guest) && !tor_was_reached(&tor), "{opening:?}");
        }
        let mut guest = guest_connects(&relay, Some(tor.local_addr().unwrap()));
        guest.write_all(&[0x05, 0x02, 0x00]).unwrap();
        guest.shutdown(Shutdown::Write).unwrap();
        assert!(closed_without_a_byte(&mut guest) && !tor_was_reached(&tor));
    }

    #[test]
    fn the_relay_connects_only_to_a_loopback_tor() {
        let (tor, relay) = (loopback_listener(), TorRelay::new(|_| {}));
        let off_loopback = SocketAddr::from((Ipv4Addr::UNSPECIFIED, tor.local_addr().unwrap().port()));
        for address in [None, Some(off_loopback)] {
            let mut guest = guest_connects(&relay, address);
            guest.write_all(&[0x05, 0x01, 0x00]).unwrap();
            assert!(closed_without_a_byte(&mut guest) && !tor_was_reached(&tor), "{address:?}");
        }
    }

    #[test]
    fn after_a_greeting_bytes_pass_both_ways_until_one_end_closes() {
        let (tor, relay) = (loopback_listener(), TorRelay::new(|_| {}));
        let greeting = [0x05, 0x02, 0x00, 0x02];
        let mut guest = guest_connects(&relay, Some(tor.local_addr().unwrap()));
        guest.write_all(&greeting).unwrap();
        let (mut socks, _) = tor.accept().unwrap();
        let (mut recv, mut ans, mut req) = ([0; 4], [0; 2], [0; 7]);
        socks.read_exact(&mut recv).unwrap();
        assert_eq!(recv, greeting);
        socks.write_all(&[0x05, 0x02]).unwrap();
        guest.read_exact(&mut ans).unwrap();
        assert_eq!(ans, [0x05, 0x02]);
        guest.write_all(b"request").unwrap();
        socks.read_exact(&mut req).unwrap();
        assert_eq!(&req, b"request");
        drop(guest);
        let mut rest = Vec::new();
        socks.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty());

        let mut guest = guest_connects(&relay, Some(tor.local_addr().unwrap()));
        guest.write_all(&[0x05, 0x01, 0x00]).unwrap();
        let (mut socks, _) = tor.accept().unwrap();
        socks.read_exact(&mut [0; 3]).unwrap();
        socks.write_all(b"answer").unwrap();
        let mut reply = [0; 6];
        guest.read_exact(&mut reply).unwrap();
        assert_eq!(&reply, b"answer");
        drop(socks);
        assert!(closed_without_a_byte(&mut guest));
    }

    #[test]
    fn the_relay_hangs_up_on_connections_past_its_limit() {
        let relay = TorRelay::new(|_| {});
        let mut held: Vec<_> = (0..TorRelay::MAX_CONNECTIONS).map(|_| guest_connects(&relay, None)).collect();
        let mut over = guest_connects(&relay, None);
        assert!(closed_without_a_byte(&mut over));
        drop(held.pop());
        for _ in 0..200 {
            let mut next = guest_connects(&relay, None);
            if !closed_without_a_byte(&mut next) { return; }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("a connection that ended made no room for another");
    }
}
