//! Bridge the guest's only outbound port to Cloak's current local Tor socket.
use super::super::TorSocksResolver;
use std::io;
use std::net::SocketAddr;
use std::os::unix::net::UnixStream;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

pub(super) async fn serve(
    mut incoming: mpsc::Receiver<UnixStream>,
    (_resolver, address): (TorSocksResolver, SocketAddr),
) {
    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            stream = incoming.recv() => {
                let Some(stream) = stream else { break };
                clients.spawn(relay(stream, address));
            }
            _ = clients.join_next(), if !clients.is_empty() => {}
        }
    }
}

async fn relay(stream: UnixStream, address: SocketAddr) -> io::Result<()> {
    stream.set_nonblocking(true)?;
    let mut guest = tokio::net::UnixStream::from_std(stream)?;
    let mut greeting = [0; 2];
    guest.read_exact(&mut greeting).await?;
    if greeting[0] != 5 || greeting[1] == 0 {
        return Ok(());
    }
    let mut methods = vec![0; greeting[1] as usize];
    guest.read_exact(&mut methods).await?;
    if !methods.iter().all(|m| matches!(m, 0 | 2)) {
        return Ok(());
    }
    let mut tor = TcpStream::connect(address).await?;
    tor.write_all(&greeting).await?;
    tor.write_all(&methods).await?;
    let (mut gr, mut gw) = guest.split();
    let (mut tr, mut tw) = tor.split();
    tokio::select! {
        res = tokio::io::copy(&mut gr, &mut tw) => res.map(|_| ()),
        res = async {
            let mut method = [0; 2];
            tr.read_exact(&mut method).await?;
            gw.write_all(&method).await?;
            if method[1] == 2 {
                let mut auth = [0; 2];
                tr.read_exact(&mut auth).await?;
                gw.write_all(&auth).await?;
            }
            // The guest's torsocks expects an IPv4 bound address for Tor's all-zero reply.
            let mut reply = [0; 4];
            tr.read_exact(&mut reply).await?;
            if reply[3] == 4 {
                let mut bound = [0; 18];
                tr.read_exact(&mut bound).await?;
                if bound == [0; 18] {
                    reply[3] = 1;
                    gw.write_all(&reply).await?;
                    gw.write_all(&[0; 6]).await?;
                } else {
                    gw.write_all(&reply).await?;
                    gw.write_all(&bound).await?;
                }
            } else {
                gw.write_all(&reply).await?;
            }
            tokio::io::copy(&mut tr, &mut gw).await
        } => res.map(|_| ()),
    }
}
