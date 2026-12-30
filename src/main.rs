//! e4mc without the mod: forwards players from an e4mc relay to a local TCP port.
//!
//! The relay hands us raw Minecraft connections, one QUIC stream each, and we copy
//! the bytes to the server untouched. Nothing here depends on the game version.

mod lan;
mod relay;

use std::io::Write;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{mpsc, watch};
use tokio::time::{interval, timeout};

const BROKER: &str = "https://broker.e4mc.link/getBestRelay";
const DEFAULT_PORT: u16 = 25565;

const HELP: &str = "\
Share a Minecraft Java server or LAN world over the internet, like the e4mc mod.

Usage: e4mc [PORT | HOST:PORT] [options]

With no port, e4mc finds your \"Open to LAN\" world or a server on 25565,
and asks for the port if it sees neither.

Options:
  -p, --port <PORT>     Same as giving PORT on its own
      --relay <H:PORT>  Use this relay instead of asking the broker
      --broker <URL>    Ask a different broker for the relay
      --no-copy         Do not copy the address to the clipboard
  -h, --help            Show this help
  -V, --version         Show the version";

const HOW_TO: &str = r#"
Which port should be shared?

  Your own world:
    1. In Minecraft press Esc, choose "Open to LAN", then "Start LAN World".
    2. It should be picked up by itself. If it is not, the chat says:
       Local game hosted on port 12345
    3. Type that number here and press Enter.

  A server: type its port, or just press Enter for 25565.
"#;

/// Where players are forwarded to. The port can change while running (LAN worlds).
#[derive(Clone)]
pub struct Target {
    pub host: String,
    pub port: watch::Receiver<u16>,
}

struct Args {
    host: String,
    port: Option<u16>,
    relay: Option<(String, u16)>,
    broker: String,
    copy: bool,
}

fn parse_args(mut argv: impl Iterator<Item = String>) -> Result<Option<Args>> {
    let mut args = Args {
        host: "127.0.0.1".into(),
        port: None,
        relay: None,
        broker: BROKER.into(),
        copy: true,
    };
    while let Some(arg) = argv.next() {
        let mut value = || argv.next().with_context(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("e4mc {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--no-copy" => args.copy = false,
            "-p" | "--port" => args.port = Some(parse_port(&value()?)?),
            "--broker" => args.broker = value()?,
            "--relay" => {
                let v = value()?;
                let (host, port) = split_host_port(&v).context("--relay wants HOST:PORT")?;
                args.relay = Some((host.to_string(), parse_port(port)?));
            }
            other if other.starts_with('-') => bail!("unknown option {other} (see --help)"),
            other => match split_host_port(other) {
                Some((host, port)) => {
                    args.host = host.to_string();
                    args.port = Some(parse_port(port)?);
                }
                None => args.port = Some(parse_port(other)?),
            },
        }
    }
    Ok(Some(args))
}

/// Splits `host:port` and `[v6]:port`.
fn split_host_port(s: &str) -> Option<(&str, &str)> {
    let (host, port) = s.rsplit_once(':')?;
    Some((host.trim_start_matches('[').trim_end_matches(']'), port))
}

fn parse_port(s: &str) -> Result<u16> {
    match s.parse() {
        Ok(port) if port > 0 => Ok(port),
        _ => bail!("\"{s}\" is not a port number (1-65535)"),
    }
}

async fn is_listening(host: &str, port: u16) -> bool {
    let connect = TcpStream::connect((host, port));
    matches!(
        timeout(Duration::from_millis(500), connect).await,
        Ok(Ok(_))
    )
}

/// Lines typed by the user. Read on a plain thread, so a pending read never
/// keeps the program alive.
fn typed_lines() -> mpsc::UnboundedReceiver<String> {
    let (sender, receiver) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines() {
            let Ok(line) = line else { break };
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    receiver
}

fn prompt() {
    print!("Port: ");
    let _ = std::io::stdout().flush();
}

async fn announced(socket: Option<&UdpSocket>) -> u16 {
    match socket {
        Some(socket) => lan::next_world(socket).await,
        None => std::future::pending().await,
    }
}

/// Finds the port when none was given. A LAN world or a server on 25565 is used
/// straight away. Otherwise it asks, and still picks up either one if it appears.
async fn find_port(
    host: &str,
    socket: Option<UdpSocket>,
    mut typed: mpsc::UnboundedReceiver<String>,
) -> watch::Receiver<u16> {
    let fixed = |port| watch::channel(port).1;

    // LAN worlds win over 25565, so give one announcement time to arrive.
    let mut world = timeout(Duration::from_secs(2), announced(socket.as_ref()))
        .await
        .ok();

    if world.is_none() {
        if is_listening(host, DEFAULT_PORT).await {
            println!("Found a server on port {DEFAULT_PORT}.");
            return fixed(DEFAULT_PORT);
        }
        println!("{HOW_TO}");
        prompt();
        let mut tick = interval(Duration::from_secs(1));
        let mut typing = true;
        while world.is_none() {
            tokio::select! {
                port = announced(socket.as_ref()) => {
                    println!();
                    world = Some(port);
                }
                line = typed.recv(), if typing => match line.as_deref().map(str::trim) {
                    // No keyboard to read from: keep watching.
                    None => typing = false,
                    Some("") => return fixed(DEFAULT_PORT),
                    Some(text) => match parse_port(text) {
                        Ok(port) => return fixed(port),
                        Err(e) => {
                            println!("{e}. Try again.");
                            prompt();
                        }
                    },
                },
                _ = tick.tick() => {
                    if is_listening(host, DEFAULT_PORT).await {
                        println!("\nFound a server on port {DEFAULT_PORT}.");
                        return fixed(DEFAULT_PORT);
                    }
                }
            }
        }
    }

    println!("Found your LAN world.");
    let port = world.expect("the loop only ends with a port");
    match socket {
        Some(socket) => lan::follow(socket, port),
        None => fixed(port),
    }
}

#[tokio::main]
async fn main() {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => return,
        Err(e) => {
            eprintln!("error: {e:#}");
            std::process::exit(2);
        }
    };
    println!("e4mc {}", env!("CARGO_PKG_VERSION"));
    tokio::select! {
        () = run(args) => {}
        _ = tokio::signal::ctrl_c() => println!("\nStopped."),
    }
}

async fn run(args: Args) {
    let port = match args.port {
        Some(port) => watch::channel(port).1,
        None => {
            let socket = lan::listen()
                .inspect_err(|e| println!("Note: cannot watch for LAN worlds ({e})."))
                .ok();
            find_port(&args.host, socket, typed_lines()).await
        }
    };
    let first = *port.borrow();
    if !is_listening(&args.host, first).await {
        println!(
            "Note: nothing is running on {}:{first} yet. Check the number; players only get in once something is there.",
            args.host
        );
    }
    println!("Forwarding to {}:{first}", args.host);
    let target = Target {
        host: args.host.clone(),
        port,
    };

    // Kept alive for the whole run: on Linux the clipboard is served by its owner.
    let mut clipboard = args.copy.then(|| arboard::Clipboard::new().ok()).flatten();
    let mut delay = Duration::from_secs(2);
    let mut previous: Option<String> = None;

    loop {
        let started = Instant::now();
        let mut on_domain = |domain: &str| {
            let copied = clipboard
                .as_mut()
                .is_some_and(|c| c.set_text(domain.to_string()).is_ok());
            if previous.as_deref().is_some_and(|p| p != domain) {
                println!("\nThe address changed. Send your friends the new one.");
            }
            previous = Some(domain.to_string());
            println!(
                "\n    Your address:  {domain}{}\n",
                if copied {
                    "    (copied to clipboard)"
                } else {
                    ""
                }
            );
            println!(
                "Players join with Minecraft Java 1.7 or newer. Keep this window open; Ctrl+C stops."
            );
        };

        if let Err(e) = relay::run(&args.broker, args.relay.as_ref(), &target, &mut on_domain).await
        {
            eprintln!("Relay connection lost: {e:#}");
        }
        if started.elapsed() > Duration::from_secs(60) {
            delay = Duration::from_secs(2);
        }
        eprintln!("Reconnecting in {} seconds...", delay.as_secs());
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(60));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Option<Args>> {
        parse_args(line.split_whitespace().map(String::from))
    }

    #[test]
    fn accepts_every_way_of_naming_a_port() {
        for line in ["1234", "-p 1234", "--port 1234"] {
            assert_eq!(parse(line).unwrap().unwrap().port, Some(1234), "{line}");
        }
        let a = parse("192.168.1.5:25566").unwrap().unwrap();
        assert_eq!((a.host.as_str(), a.port), ("192.168.1.5", Some(25566)));
        let a = parse("[::1]:25566").unwrap().unwrap();
        assert_eq!(a.host, "::1");
    }

    /// Runs the prompt with no LAN socket and a host where nothing answers.
    async fn answer(lines: &[&str]) -> u16 {
        let (sender, receiver) = mpsc::unbounded_channel();
        for line in lines {
            sender.send(line.to_string()).unwrap();
        }
        let port = find_port("192.0.2.1", None, receiver).await;
        *port.borrow()
    }

    #[tokio::test]
    async fn prompt_repeats_until_the_port_is_valid() {
        assert_eq!(answer(&["abc", "0", " 54321 "]).await, 54321);
    }

    #[tokio::test]
    async fn prompt_defaults_on_enter() {
        assert_eq!(answer(&[""]).await, DEFAULT_PORT);
    }

    #[test]
    fn rejects_nonsense() {
        for line in ["0", "70000", "abc", "--port", "--bogus"] {
            assert!(parse(line).is_err(), "{line}");
        }
    }
}
