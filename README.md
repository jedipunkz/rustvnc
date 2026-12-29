# rustvnc

<img src="macos/assets/icon.png" alt="rustvnc icon" width="128">

A VNC viewer written in Rust. The device list is on the left and the remote screen is on the right.

| Folder | Contents |
|---|---|
| `core/` | OS-independent: VNC connection, framebuffer, device list storage |
| `app/` | GUI and input conversion for macOS and Windows. OS-specific code is in `app/src/platform/` |
| `macos/`, `windows/` | Files for packaging |

## Install

### macOS

Download the DMG from [Releases](https://github.com/jedipunkz/rustvnc/releases) and copy `rustvnc.app` to `Applications`. It is a universal binary for Apple Silicon and Intel, built for macOS 11 or later.

The app is not notarized, so macOS blocks the first launch. Allow it with "Open Anyway" in System Settings > Privacy & Security.

### Windows

Download `rustvnc-<version>-windows-x64.exe` from [Releases](https://github.com/jedipunkz/rustvnc/releases) and run it. No installation is needed. It is built for 64-bit x86.

The app is not signed, so SmartScreen may block the first launch. Allow it with "More info" > "Run anyway".

## Usage

```bash
cargo run --release
cargo test --workspace
```

- Connecting to a Mac: enable Screen Sharing on it, then set the user name and the Mac login password.
- Connecting to wayvnc or another server that offers VeNCrypt `X509Plain`: set the user name and password configured on the server. On the first connection, compare the displayed fingerprint with `openssl x509 -in <certificate> -noout -fingerprint -sha256` on the server.
- Connecting to anything else: leave the user name empty and set the VNC password.
- Key input is sent only while the remote screen is focused. Click it to focus; a border appears.

| | macOS | Windows |
|---|---|---|
| Device list | `~/Library/Application Support/rustvnc/devices.json` | `%APPDATA%\rustvnc\devices.json` |
| Passwords | Keychain, service name `rustvnc` | Credential Manager, `<id>.rustvnc` |

## Limitations

- VNC traffic is encrypted only with VeNCrypt `X509Plain`. Otherwise, use an SSH tunnel or a VPN on untrusted networks.
- The remote resolution is limited to about 8.29 million pixels (3840x2160). 5K screens cannot be connected (a `vnc-rs` limit).
- The Eisu / Kana keys and clipboard sharing are not supported.
- On Windows, Ctrl+Insert is sent as Ctrl+C, and characters typed with AltGr are not supported.
- Keys that the OS handles itself, such as Alt+Tab and the Windows key, are not sent reliably.

## Release

1. Open Actions > release > Run workflow, with `main` selected.
2. Choose `patch`, `minor` or `major`, and run it.

The workflow raises the version and builds the DMG and the exe. If the build succeeds, it pushes the version commit and the tag `v<version>` to `main` and publishes the release. Do not change `version` in `Cargo.toml` by hand.

- If only the "Publish release" step fails, run the workflow again with the tag selected instead of `main`. The version is not raised in that case.
- A manual run on any other branch keeps the DMG and the exe as Actions artifacts and does not publish it.
