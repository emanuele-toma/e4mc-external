//! The host side of the e4mc "quiclime" protocol.
//!
//! 1. Ask the broker which relay is closest.
//! 2. Open a QUIC connection (ALPN `quiclime`) and one control stream.
//! 3. Send `request_domain_assignment`, receive `domain_assignment_complete`.
//! 4. The relay opens one stream per player, carrying the raw Minecraft connection.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use quinn::crypto::rustls::QuicClientConfig;
use quinn::{ClientConfig, Connection, Endpoint, RecvStream, SendStream, TransportConfig};
use rustls_platform_verifier::BuilderVerifierExt;
use serde_json::Value;
use tokio::io::{AsyncWriteExt, copy};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::Target;

const TIMEOUT: Duration = Duration::from_secs(15);
static PLAYERS: AtomicU32 = AtomicU32::new(0);

/// Runs one tunnel until the relay connection dies.
pub async fn run(
    broker: &str,
    relay: Option<&(String, u16)>,
    target: &Target,
    on_domain: &mut impl FnMut(&str),
) -> Result<()> {
    let (host, port) = match relay {
        Some(relay) => relay.clone(),
        None => ask_broker(broker.to_string()).await?,
    };
    let (endpoint, conn) = connect(&host, port)
        .await
        .with_context(|| format!("could not reach relay {host}:{port} (is UDP blocked?)"))?;

    // Closes the connection cleanly when this future is dropped (Ctrl+C or error).
    let _guard = CloseOnDrop(conn.clone());

    let (mut send, recv) = conn.open_bi().await?;
    send_message(&mut send, r#"{"kind":"request_domain_assignment"}"#).await?;
    let mut control = Control {
        recv,
        buf: Vec::new(),
    };

    let domain = timeout(TIMEOUT, async {
        loop {
            let msg = control.next().await?;
            if msg["kind"] == "domain_assignment_complete" {
                return msg["domain"]
                    .as_str()
                    .map(str::to_string)
                    .context("relay sent no domain");
            }
        }
    })
    .await
    .context("relay did not assign an address")??;
    on_domain(&domain);

    let result = loop {
        tokio::select! {
            stream = conn.accept_bi() => match stream {
                Ok((send, recv)) => {
                    tokio::spawn(serve(send, recv, target.clone()));
                }
                Err(e) => break Err(e.into()),
            },
            msg = control.next() => match msg {
                Ok(msg) => {
                    if msg["kind"] == "request_message_broadcast"
                        && let Some(text) = msg["message"].as_str()
                    {
                        println!("Message from the relay: {}", text.escape_debug());
                    }
                    // Anything else is ignored, so newer relays can add messages.
                }
                Err(e) => break Err(e),
            },
        }
    };
    drop(endpoint);
    result
}

struct CloseOnDrop(Connection);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.0.close(0u32.into(), b"closed by host");
    }
}

async fn ask_broker(url: String) -> Result<(String, u16)> {
    tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .user_agent(concat!("e4mc-cli/", env!("CARGO_PKG_VERSION")))
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .build()
            .into();
        let body = agent
            .get(&url)
            .header("Accept", "application/json")
            .call()
            .with_context(|| format!("broker {url} is unreachable"))?
            .body_mut()
            .read_to_string()?;
        let json: Value = serde_json::from_str(&body).context("broker sent invalid JSON")?;
        let host = json["host"].as_str().context("broker sent no host")?;
        let port = json["port"]
            .as_u64()
            .and_then(|p| u16::try_from(p).ok())
            .context("broker sent no port")?;
        Ok((host.to_string(), port))
    })
    .await?
}

async fn connect(host: &str, port: u16) -> Result<(Endpoint, Connection)> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_platform_verifier()?
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"quiclime".to_vec()];

    let mut transport = TransportConfig::default();
    transport
        .max_concurrent_bidi_streams(512u32.into())
        .keep_alive_interval(Some(Duration::from_secs(5)))
        .max_idle_timeout(Some(Duration::from_secs(20).try_into()?));
    let mut config = ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls)?));
    config.transport_config(Arc::new(transport));

    let mut last_error = anyhow!("the name did not resolve");
    for addr in tokio::net::lookup_host((host, port)).await? {
        let bind: SocketAddr = if addr.is_ipv4() {
            ([0, 0, 0, 0], 0).into()
        } else {
            (std::net::Ipv6Addr::UNSPECIFIED, 0).into()
        };
        let attempt = async {
            let mut endpoint = Endpoint::client(bind)?;
            endpoint.set_default_client_config(config.clone());
            let conn = timeout(TIMEOUT, endpoint.connect(addr, host)?).await??;
            anyhow::Ok((endpoint, conn))
        };
        match attempt.await {
            Ok(ok) => return Ok(ok),
            Err(e) => last_error = e,
        }
    }
    Err(last_error)
}

/// Writes a control message: VarInt length, then JSON.
async fn send_message(send: &mut SendStream, json: &str) -> Result<()> {
    let mut len = json.len();
    let mut packet = Vec::with_capacity(json.len() + 2);
    while len >= 0x80 {
        packet.push(len as u8 | 0x80);
        len >>= 7;
    }
    packet.push(len as u8);
    packet.extend_from_slice(json.as_bytes());
    send.write_all(&packet).await?;
    Ok(())
}

struct Control {
    recv: RecvStream,
    buf: Vec<u8>,
}

impl Control {
    /// Cancel safe: partial data stays in `buf`.
    async fn next(&mut self) -> Result<Value> {
        loop {
            if let Some(msg) = take_message(&mut self.buf) {
                return Ok(msg);
            }
            if self.buf.len() > 64 * 1024 {
                bail!("relay sent an unreadable control message");
            }
            let mut chunk = [0u8; 1024];
            let n = self
                .recv
                .read(&mut chunk)
                .await?
                .context("relay closed the control channel")?;
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }
}

/// Takes the next JSON message out of `buf`, skipping whatever length prefix
/// precedes it. The relay writes a single raw byte where the mod's own messages
/// use a VarInt, so finding the JSON itself works with either.
fn take_message(buf: &mut Vec<u8>) -> Option<Value> {
    let mut from = 0;
    while let Some(offset) = buf[from..].iter().position(|&b| b == b'{') {
        let start = from + offset;
        let mut values = serde_json::Deserializer::from_slice(&buf[start..]).into_iter::<Value>();
        match values.next() {
            Some(Ok(value)) if value.get("kind").is_some() => {
                let end = start + values.byte_offset();
                buf.drain(..end);
                return Some(value);
            }
            Some(Err(e)) if e.is_eof() => break,
            _ => from = start + 1,
        }
    }
    None
}

/// Handles one connection from the internet.
async fn serve(send: SendStream, mut recv: RecvStream, target: Target) {
    // The relay sends the Minecraft handshake first. Peek at it only for logging.
    let mut first = vec![0u8; 2048];
    let Ok(Some(n)) = recv.read(&mut first).await else {
        return;
    };
    first.truncate(n);
    let joining = is_join(&first);

    let port = *target.port.borrow();
    let tcp = match timeout(TIMEOUT, TcpStream::connect((target.host.as_str(), port))).await {
        Ok(Ok(tcp)) => tcp,
        _ => {
            println!(
                "Someone tried to connect, but nothing answers on {}:{port}.",
                target.host
            );
            return;
        }
    };

    let started = Instant::now();
    if joining {
        let online = PLAYERS.fetch_add(1, Ordering::Relaxed) + 1;
        println!("Player connected ({online} online)");
    }
    // Errors here just mean one side hung up.
    let _ = pipe(tcp, &first, send, recv).await;
    if joining {
        let online = PLAYERS.fetch_sub(1, Ordering::Relaxed) - 1;
        let secs = started.elapsed().as_secs();
        println!(
            "Player disconnected after {}m {:02}s ({online} online)",
            secs / 60,
            secs % 60
        );
    }
}

async fn pipe(
    mut tcp: TcpStream,
    first: &[u8],
    mut send: SendStream,
    mut recv: RecvStream,
) -> Result<()> {
    tcp.set_nodelay(true)?;
    tcp.write_all(first).await?;
    let (mut from_server, mut to_server) = tcp.split();

    let up = async {
        copy(&mut from_server, &mut send).await?;
        send.finish()?;
        // Wait for delivery so a final kick message is not cut off.
        let _ = timeout(Duration::from_secs(5), send.stopped()).await;
        anyhow::Ok(())
    };
    let down = async {
        copy(&mut recv, &mut to_server).await?;
        anyhow::Ok(())
    };
    tokio::pin!(up, down);

    tokio::select! {
        result = &mut up => result,
        result = &mut down => {
            // Writing to the server failed: it may still have a kick reason for us.
            if result.is_err() {
                let _ = timeout(Duration::from_secs(2), up).await;
            }
            result
        }
    }
}

/// True if the connection opens with a 1.7+ handshake that asks to log in
/// (as opposed to a server list ping).
fn is_join(data: &[u8]) -> bool {
    fn varint(data: &mut &[u8]) -> Option<u32> {
        let mut value = 0;
        for shift in 0..5 {
            let (&byte, rest) = data.split_first()?;
            *data = rest;
            value |= u32::from(byte & 0x7F) << (7 * shift);
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }
    let parse = || {
        let mut data = data;
        let _length = varint(&mut data)?;
        if varint(&mut data)? != 0 {
            return None;
        }
        let _protocol = varint(&mut data)?;
        let address_length = varint(&mut data)? as usize;
        data = data.get(address_length.checked_add(2)?..)?;
        varint(&mut data)
    };
    matches!(parse(), Some(2 | 3))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(prefix: &[u8], json: &str) -> Vec<u8> {
        [prefix, json.as_bytes()].concat()
    }

    #[test]
    fn reads_messages_with_any_length_prefix() {
        // Raw byte (the relay today), a two byte VarInt, and a length of 123,
        // whose prefix byte is itself an opening brace.
        for prefix in [&[60u8][..], &[0xC8, 0x01], b"{"] {
            let mut buf = frame(prefix, r#"{"kind":"a","x":"{}"}"#);
            buf.extend(frame(prefix, r#"{"kind":"b"}"#));
            assert_eq!(take_message(&mut buf).unwrap()["kind"], "a");
            assert_eq!(take_message(&mut buf).unwrap()["kind"], "b");
            assert!(take_message(&mut buf).is_none());
        }
    }

    #[test]
    fn waits_for_the_rest_of_a_split_message() {
        let whole = frame(&[12], r#"{"kind":"a"}"#);
        let mut buf = Vec::new();
        for (i, &byte) in whole.iter().enumerate() {
            buf.push(byte);
            assert_eq!(take_message(&mut buf).is_some(), i == whole.len() - 1);
        }
    }

    #[test]
    fn tells_joins_from_pings() {
        // length, id 0, protocol 767, address "a", port 25565, next state
        let handshake = |state| [8, 0, 0xFF, 0x05, 1, b'a', 0x63, 0xDD, state];
        assert!(!is_join(&handshake(1)));
        assert!(is_join(&handshake(2)));
        assert!(is_join(&handshake(3)));
        assert!(!is_join(&[0xFE, 0x01]));
        assert!(!is_join(&[]));
    }
}
