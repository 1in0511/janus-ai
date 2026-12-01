<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icons/sign-dark.svg">
    <img src="assets/icons/sign.svg" alt="Janus" width="160">
  </picture>
</p>

<h1 align="center">Janus</h1>

<p align="center">Desktop agent built on a rebuilt-frame context architecture: bounded context, lossless history, no compaction.</p>

<p align="center"><b>English</b> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.ja.md">日本語</a></p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue?style=flat-square" alt="License: Apache-2.0"></a>
  <img src="https://img.shields.io/badge/rust-1.85%2B%20%C2%B7%20edition%202024-orange?style=flat-square&logo=rust" alt="Rust 1.85+, edition 2024">
  <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey?style=flat-square" alt="Platform: macOS | Windows | Linux">
  <img src="https://img.shields.io/badge/GUI-egui%20%2F%20eframe%200.31-5c6bc0?style=flat-square" alt="GUI: egui / eframe 0.31">
  <img src="https://img.shields.io/badge/version-1.0.0-green?style=flat-square" alt="Version 1.0.0">
</p>

## Highlights

- **Rebuilt, not appended**: the model never sees an ever-growing transcript. Before every call it gets a freshly assembled, bounded frame: the current request, the last two exchanges, an index of earlier requests, and this request's tool rounds.
- **No compaction, nothing dropped**: earlier requests, replies and tool results are kept verbatim on your machine. When the frame would overflow, only the oldest rounds fold into one-line labels; no summary ever replaces the original.
- **One `recall` reaches everything**: fetch the original by reference (`tool:N`, `request:N`, `request:N/tool:M`), or search the whole history line by line.
- **Rules stated once stay in force**: earlier requests remain in the index nearly verbatim, so rules and preferences are not truncated or forgotten.
- **Cache-friendly**: within a request the fold point only moves forward, keeping the prefix stable; with a per-conversation cache key, consecutive rounds hit the provider's prompt cache.

## Install and build

Installers for macOS, Windows and Linux are on the [Releases](https://github.com/1in0511/janus-ai/releases/latest) page.

Run from source (Rust 1.85+):

```sh
cargo run --locked --bin janus
```

Build an installer (macOS `.dmg`, Windows `.msi`, Linux `.deb`):

```sh
cargo build --locked --release --bins -p janus
python3 script/package_desktop.py
```

During development, point `JANUS_DATA_DIR` at a separate directory so your everyday data stays untouched:

```sh
JANUS_DATA_DIR=/tmp/janus-dev cargo run --locked --bin janus
```

## Data location

Conversations, settings and API keys are stored locally in `state.sqlite3` (keys in plain text); attachments live in `attachments/` next to it:

- macOS: `~/Library/Application Support/Janus`
- Windows: `%LOCALAPPDATA%\Janus`
- Linux: `$XDG_DATA_HOME/janus`

## License

[Apache License 2.0](LICENSE). Third-party notices are in [`NOTICE`](NOTICE).
