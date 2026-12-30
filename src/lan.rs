//! Watches for "Open to LAN" worlds on this machine.
//!
//! The game picks a random port and announces it every 1.5 seconds by UDP
//! multicast, as `[MOTD]name[/MOTD][AD]port[/AD]` (the same since Java 1.3).

use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use tokio::net::UdpSocket;
use tokio::sync::watch;
use tokio::time::sleep;

const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 2, 60);
const PORT: u16 = 4445;

pub fn listen() -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};

    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    // Minecraft's own multiplayer screen listens on the same port.
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, PORT)).into())?;

    socket.join_multicast_v4(&GROUP, &Ipv4Addr::UNSPECIFIED)?;
    // The game may announce on any adapter (VPNs and virtual switches), so join all.
    for interface in if_addrs::get_if_addrs().unwrap_or_default() {
        if let std::net::IpAddr::V4(ip) = interface.ip() {
            let _ = socket.join_multicast_v4(&GROUP, &ip);
        }
    }
    socket.set_nonblocking(true)?;
    UdpSocket::from_std(socket.into())
}

/// The port of the next announcement sent by this machine.
pub async fn next_world(socket: &UdpSocket) -> u16 {
    let mut buf = [0u8; 2048];
    loop {
        match socket.recv_from(&mut buf).await {
            Ok((n, from)) => {
                // Binding only works for our own addresses, which filters out
                // worlds opened by other people on the same network.
                if std::net::UdpSocket::bind((from.ip(), 0)).is_err() {
                    continue;
                }
                if let Some(port) = parse_announcement(&String::from_utf8_lossy(&buf[..n])) {
                    return port;
                }
            }
            Err(_) => sleep(Duration::from_millis(200)).await,
        }
    }
}

/// Returns a port that switches to the new one when the world is closed and
/// opened again, so the public address stays the same.
pub fn follow(socket: UdpSocket, port: u16) -> watch::Receiver<u16> {
    let (sender, receiver) = watch::channel(port);
    tokio::spawn(async move {
        let mut last_seen = Instant::now();
        loop {
            let port = next_world(&socket).await;
            let current = *sender.borrow();
            if port == current {
                last_seen = Instant::now();
            } else if last_seen.elapsed() > Duration::from_secs(5) {
                // The old world has gone quiet, so this is not a second game instance.
                println!("World reopened on port {port}. The address stays the same.");
                sender.send_replace(port);
                last_seen = Instant::now();
            }
        }
    });
    receiver
}

fn parse_announcement(text: &str) -> Option<u16> {
    let (_, rest) = text.rsplit_once("[AD]")?;
    let (address, _) = rest.split_once("[/AD]")?;
    // Usually a bare port, but `ip:port` is also accepted by the game.
    let port = address.rsplit(':').next()?;
    port.trim().parse().ok().filter(|&port| port > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_lan_announcements() {
        let p = parse_announcement;
        assert_eq!(
            p("[MOTD]Steve - New World[/MOTD][AD]54321[/AD]"),
            Some(54321)
        );
        assert_eq!(
            p("[MOTD][AD]1[/AD][/MOTD][AD]192.168.1.2:25570[/AD]"),
            Some(25570)
        );
        assert_eq!(p("[MOTD]x[/MOTD]"), None);
        assert_eq!(p("[AD]0[/AD]"), None);
    }
}
