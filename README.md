# rustvnc

Rust 製の VNC viewer。左にデバイス一覧、右にリモート画面を表示する。

| フォルダ | 内容 |
|---|---|
| `core/` | OS 共通: VNC 接続、画面バッファ、デバイス一覧の保存 |
| `macos/` | macOS アプリ: GUI、入力変換、キーチェーン |

Windows 版は `windows/` に追加し、`core/` を共用する。

## 使い方

```bash
cargo run --release
cargo test --workspace
```

- 接続先が Mac: 画面共有を有効にし、ユーザー名と Mac のログインパスワードを設定する。
- それ以外: ユーザー名を空にし、VNC パスワードを設定する。
- キー入力は、リモート画面をクリックして枠が付いている間だけ送る。

デバイス一覧は `~/Library/Application Support/rustvnc/devices.json`、パスワードはキーチェーン（サービス名 `rustvnc`）に保存する。

## 制約

- VNC の通信は暗号化されない。信頼できないネットワークでは SSH トンネルか VPN を使う。
- リモート解像度は約 829 万画素（3840x2160）まで。5K 画面には接続できない（`vnc-rs` の上限）。
- 英数 / かなキーとクリップボード共有は未対応。
