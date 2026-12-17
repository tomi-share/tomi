<p align="center">
  <img src="docs/images/banner.svg" alt="Tomi: end-to-end encrypted sharing between your own devices" width="100%">
</p>

<p align="center">
  <a href="https://github.com/tomi-share/tomi/actions/workflows/ci.yml"><img src="https://github.com/tomi-share/tomi/actions/workflows/ci.yml/badge.svg" alt="CI status"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-2E4C80" alt="Apache-2.0 license"></a>
  <img src="https://img.shields.io/badge/platforms-Windows%20%C2%B7%20Android%20%C2%B7%20iOS-24324A" alt="Platforms: Windows, Android, iOS">
  <img src="https://img.shields.io/badge/core-Rust-24324A" alt="Core written in Rust">
</p>

**Tomi** is a private back-and-forth between *your own* devices. Copy a link, a note or a password on your
PC, and it shows up on your phone, with a notification, in seconds. Everything is end-to-end encrypted: the
relay in the middle is **blind** and only ever handles opaque bytes.

No account, no cloud drive, no "send to myself" chat to dig through. Just your devices and a relay you control.

## Highlights

- **End-to-end encrypted.** Content is encrypted on your devices. The relay never sees content or keys.
- **Made for one person.** A *space* holds only your own devices. No accounts, and no recipients or per-device
  permissions inside a space.
- **Contacts, if you want them.** You can also send a text, a link or files to another person on the same relay, who accepts
  or refuses each time. Off by default on the relay, and it changes who you trust: see the
  [threat model](docs/threat-model.md#contacts-devices).
- **Text, links, files and images.** Markdown and HTML are rendered safely (no network access from content).
- **Secrets stay secret.** Passwords can be hidden: the title is encrypted too, and revealing, copying or sharing one
  requires biometrics or the screen lock (Windows Hello or the account password on Windows). Copied secrets are wiped from
  the clipboard after 30 seconds.
- **Control how long it lives.** Never (the default), after reading, 1 hour, 1 day, 7 days or 30 days.
- **Pin, archive, search** across devices. Pins and archives sync like everything else.
- **Pair in seconds.** Scan a QR code or type a two-word code, then confirm a 6-digit verification code on both
  devices. New devices can receive your history, sealed for them alone.
- **Native on every platform.** Jetpack Compose on Android, SwiftUI with Liquid Glass on iOS, Tauri and Svelte on
  Windows. One shared Rust core for all the cryptography.
- **Self-hosted relay.** A single small Rust binary with its own storage, easy to run on a cheap VPS.

## How it works

<p align="center">
  <img src="docs/images/how-it-works.svg" alt="Your PC encrypts content, the blind relay forwards opaque bytes, your phone decrypts it" width="100%">
</p>

1. **Pair** your devices once. They share a secret space key that never leaves them.
2. **Send** something from any device. It is encrypted locally, then handed to the relay.
3. **Receive** it on your other devices: the relay rings a doorbell over WebSocket, each device fetches the
   envelope and decrypts it locally.

The relay verifies signatures and routes envelopes, nothing more. Even if it is compromised, it holds nothing it
can read. The details are in [`PROJECT.md`](PROJECT.md) and in the [specification](spec/). What Tomi protects against, and what it does not (a compromised relay still sees metadata, there is no forward secrecy, biometrics are a gate in the app), is stated plainly in the [threat model](docs/threat-model.md).

## Try it

| Platform | How to get it | Notes |
|---|---|---|
| Android | [Latest release](https://github.com/tomi-share/tomi/releases/latest) (`.apk`) | Signed with the project's release key, never a debug build ([how it is checked](docs/RELEASES.md#android-release-signing)) |
| Windows | [Latest release](https://github.com/tomi-share/tomi/releases/latest) (`.exe` installer) | Unsigned for now (SmartScreen will warn): [verify the download](docs/RELEASES.md#verifying-a-download) |
| iOS | Build from source (`apps/apple`) | TestFlight / App Store distribution is planned |
| Relay | [`relay-vX.Y.Z`](https://github.com/tomi-share/tomi/releases) (Linux and Windows binaries) | Deployment guide in [`infra/`](infra/README.md) |

Tomi needs a relay to talk through. Follow [`infra/README.md`](infra/README.md) to run your own, then create your
space from the app's first screen and pair your other devices.

> The apps follow the language of the device, in fifteen languages, with English as the fallback
> ([docs/LOCALIZATION.md](docs/LOCALIZATION.md)). Code, comments and documentation are in English.

### Code signing policy

The Windows installer is not code-signed yet. The project is applying for free code signing from the
[SignPath Foundation](https://signpath.org/); who may sign, how a release is signed and what the program does with your data are
in the [code signing policy](docs/CODE_SIGNING_POLICY.md). Whatever its signature status, every download can be verified
(checksum and build provenance): see [docs/RELEASES.md](docs/RELEASES.md#verifying-a-download).

## Project status

| Component | State |
|---|---|
| **Core** (`crates/core`) | Complete. The only implementation of the cryptography, the item format and sync, shared by every client through Rust or UniFFI. |
| **Relay** (`apps/relay`) | Implemented, with multi-space support. |
| **Android, Windows, iOS** | Built on the real core. Remaining differences between platforms are tracked in [`docs/FEATURES.md`](docs/FEATURES.md). |
| **CLI** (`crates/cli`) | Windows only, ships with the Windows app (off by default). |
| **Mobile push** | Android: wake-up through UnifiedPush (and Firebase Cloud Messaging in the `play` flavor), see [`docs/push-android.md`](docs/push-android.md). iPhone (APNs): written, not in service yet ([`docs/push-apns.md`](docs/push-apns.md)). Everywhere, clients are notified over WebSocket while the app is running. |

## Build from source

Prerequisites: Rust (via rustup) and [`just`](https://github.com/casey/just). Android builds also need the
Android SDK, NDK and `cargo-ndk`.

```sh
just build          # build the Rust workspace (core, cli, relay)
just dev-relay      # run the relay locally
just test           # run the workspace tests
just test-vectors   # check the specification test vectors (spec/vectors/)
```

See the [`justfile`](justfile) for the Android and Windows commands, and [`docs/DEV.md`](docs/DEV.md) for the
full developer guide.

## Repository layout

```
tomi/
  apps/
    relay/          # Rust: Axum + tokio-tungstenite + rusqlite (SQLite), the blind relay server
    windows/        # Rust + Tauri, Svelte frontend
    android/        # Kotlin + Jetpack Compose
    apple/          # SwiftUI (iOS)
  crates/
    core/           # Rust: crypto, item format, sync, local storage (+ UniFFI bindings)
    cli/            # Rust: the `tomi` command, shipped with the Windows app
  spec/             # Protocol and format specifications + frozen test vectors
  design/           # Visual identity (design tokens and assets)
  infra/            # Deployment (systemd, Caddy, install and update scripts)
  docs/             # Project framework, UX, feature matrix, developer guide
  justfile          # Single entry point for development commands
```

## Documentation

- [`PROJECT.md`](PROJECT.md): project framework, architecture and design decisions.
- [`spec/`](spec/): protocol, format and contract specifications, with frozen test vectors.
- [`docs/DEV.md`](docs/DEV.md): developer guide (setup, builds, releases).
- [`docs/FEATURES.md`](docs/FEATURES.md): feature matrix across platforms.
- [`design/tomi/brand-guidelines.md`](design/tomi/brand-guidelines.md): brand guidelines and assets.
- [`CONTRIBUTING.md`](CONTRIBUTING.md): how to contribute. Please follow the [Code of Conduct](CODE_OF_CONDUCT.md).
- [`docs/threat-model.md`](docs/threat-model.md): what Tomi protects against and what it does not.
- [`SECURITY.md`](SECURITY.md): how to report a vulnerability (privately, not in a public issue).
- [`CHANGELOG.md`](CHANGELOG.md) and [`docs/RELEASES.md`](docs/RELEASES.md): what changed, and how releases are cut.
- [`docs/FORKING.md`](docs/FORKING.md): building and distributing your own version.

## License

Licensed under the Apache License, Version 2.0. See [`LICENSE`](LICENSE).
The name "Tomi" and the logo are not covered by that license, see [`TRADEMARKS.md`](TRADEMARKS.md).
