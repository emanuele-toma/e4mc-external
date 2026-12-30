# e4mc external: host a Minecraft world online without mods

[![Latest release](https://img.shields.io/github/v/release/emanuele-toma/e4mc-external)](https://github.com/emanuele-toma/e4mc-external/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/emanuele-toma/e4mc-external/total)](https://github.com/emanuele-toma/e4mc-external/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

Play Minecraft Java with friends over the internet from your own PC.
**e4mc external** is a small standalone program that does what the
[e4mc mod](https://github.com/vgskye/e4mc-minecraft-architectury) does, outside
the game: open your world to LAN, run it, and send your friends the address.

- **No mods**, for you or for your friends. Plain vanilla Minecraft works.
- **No port forwarding**, router settings, VPN or account.
- Works with **LAN worlds** and **servers** (vanilla, Paper, Fabric, Forge, NeoForge).
- One file for Windows, Linux and macOS. Nothing to install.

## Download

| System | File |
|---|---|
| Windows | [e4mc-windows-x64.exe](https://github.com/emanuele-toma/e4mc-external/releases/latest/download/e4mc-windows-x64.exe) |
| Linux (x64) | [e4mc-linux-x64.tar.gz](https://github.com/emanuele-toma/e4mc-external/releases/latest/download/e4mc-linux-x64.tar.gz) |
| Linux (ARM64) | [e4mc-linux-arm64.tar.gz](https://github.com/emanuele-toma/e4mc-external/releases/latest/download/e4mc-linux-arm64.tar.gz) |
| macOS (Apple silicon) | [e4mc-macos-arm64.tar.gz](https://github.com/emanuele-toma/e4mc-external/releases/latest/download/e4mc-macos-arm64.tar.gz) |
| macOS (Intel) | [e4mc-macos-x64.tar.gz](https://github.com/emanuele-toma/e4mc-external/releases/latest/download/e4mc-macos-x64.tar.gz) |

The files are not code signed. If Windows SmartScreen appears, choose **More
info**, then **Run anyway**. On macOS, run `xattr -d com.apple.quarantine e4mc`
once after unpacking.

## How to play Minecraft with friends without port forwarding

1. In Minecraft, press Esc, choose **Open to LAN**, then **Start LAN World**.
2. Run e4mc (on Windows, double-click it). It finds your world by itself.
3. Send your friends the address it prints, such as `word-word.eu.e4mc.link`.
   It is already on your clipboard.
4. They add it under **Multiplayer** as a normal server address.

Keep the window open while you play. Closing it, or pressing Ctrl+C, stops the
sharing.

A server on port 25565 is found the same way. If nothing is found, e4mc asks for
the port. You can close and reopen your world while e4mc runs: it follows the new
port and the address stays the same.

## Choose a port and other options

The examples call the program `e4mc`. Use the name of the file you downloaded,
or rename it.

```sh
e4mc                        # find a LAN world or server, or ask
e4mc 25566                  # share this port
e4mc 192.168.1.20:25565     # share a server on another machine in your network
```

Run `e4mc --help` for the rest.

## Which Minecraft versions work

- **Java Edition 1.7 and newer**, snapshots and modded versions included.
- **Future releases** should work without an update. e4mc external copies the
  connection byte for byte and never reads the game protocol, so this holds as
  long as the first packet of a connection stays as it has been since 1.7 and the
  relay keeps its protocol.
- **Not** Bedrock Edition, and not 1.6 or older. The relay only accepts modern Java.

## Questions

### Can I use e4mc without installing the mod?

Yes. That is what this program is for. It speaks to the same public e4mc relay
as the mod, so you can leave your game and server untouched.

### Is it an alternative to Hamachi or port forwarding?

For Minecraft Java, yes. Your friends install nothing and join with an ordinary
address. It does not create a virtual network, so it is not a VPN.

### Why can't my friends connect?

- Check that the e4mc window is still open and the world is still open to LAN.
- Everyone needs the same Minecraft version as the world.
- If it cannot reach the relay, your network may be blocking UDP.
- If your LAN world is not found, type the port from the chat line
  `Local game hosted on port 12345`. On Windows, allow e4mc through the firewall.

### Is it safe to share the address?

Anyone who has the address can try to join, so share it with people you trust.
Your server sees every player as `127.0.0.1`, which means IP bans cannot tell
them apart. Use a whitelist if the address might spread.

### How is it different from the e4mc mod?

- Everything goes through the relay. The mod's direct peer-to-peer mode is not
  included.
- The mod's in-game commands are not included.
- The address changes each time you start the program, or if the relay
  connection drops and it has to reconnect.

## Build from source

Install [Rust](https://rustup.rs), then:

```sh
cargo build --release
```

Every change to the program pushed to `main` is tested, built and released by
[GitHub Actions](.github/workflows/release.yml).

## Credits

[e4mc](https://github.com/vgskye/e4mc-minecraft-architectury) and its relay
[quiclime](https://github.com/vgskye/e4mc-quiclime) are by Skye. Traffic goes
through the public relay they run.

This is an unofficial project. It is not affiliated with or endorsed by e4mc,
Skye, Mojang or Microsoft.

Licensed under the [MIT License](LICENSE).
