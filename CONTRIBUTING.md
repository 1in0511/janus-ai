# Contributing to Janus

Thanks for helping. Bug reports, fixes and focused features are all welcome; for anything large, open an issue first so the approach can be agreed before you spend time on it.

Issues and pull requests may be written in English or Chinese. Everyone taking part follows the [code of conduct](CODE_OF_CONDUCT.md).

## Build and run

Rust 1.88 or newer:

```sh
cargo run --locked --bin janus
```

On Linux, install the GTK and WebKit development packages first, plus `bubblewrap` for the command sandbox. The exact list is in the "Install Linux build dependencies" step of [`.github/workflows/ci.yml`](.github/workflows/ci.yml).

To keep a development build away from your real conversations and keys, give it its own data folder:

```sh
JANUS_DATA_DIR=/tmp/janus-dev cargo run --bin janus
```

## Before opening a pull request

CI runs these on Linux (24.04 and 22.04), Windows and macOS; run them locally first:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
```

Add a test with each fix or feature. Interface code is tested too: the tests drive an `egui::Context` without a window and check what it draws and how it reacts to input (see `src/app/tests/`).

## Where things are

[docs/architecture.md](docs/architecture.md) follows a message through the program and says where a change of each kind goes;
[docs/context.md](docs/context.md) explains what the model sees at each call. In short:

| Path | What it holds |
| --- | --- |
| `src/agent/` | The agent loop, the per-call context frame (`context/`), the tool catalog and MCP clients |
| `src/inference/` | Model providers: request encoding, streaming, retries |
| `src/workspace/` | The workspace tools: files, the sandboxed commands, background processes |
| `src/app/` | Application state and how events from the agent update it |
| `src/ui/` | The egui interface: pages, components and the markdown renderer |
| `src/storage/` | The local SQLite store and other files in the data folder |
| `src/domain/` | Chats, messages, settings and other shared types |

## Conventions

- Interface text is written in both languages where it is used, Chinese first: `t!("设置", "Settings")`, or `tf!` when it has values in it.
- Keep changes focused: one fix or feature per pull request, with the reason in the description.
- Take a `std::sync::Mutex` with `.locked()` (`use janus::core::Lock;`) rather than `.lock().unwrap()`: a request that panics is caught, and a lock it held must not make everything after it panic too.
- Commit messages start with a type: `feat:`, `fix:`, `docs:`, `test:`, `style:`, `refactor:`.
- Security problems go through [SECURITY.md](SECURITY.md), not a public issue.
- Changing what the database stores: raise `VERSION` in `src/storage/state_store/database.rs`, add a step to `MIGRATIONS` that brings the previous version up to it, and add a test that builds a database of the previous version and opens it (see `src/storage/state_store/tests/migration.rs`). Older versions of Janus then refuse the data instead of misreading it.

## Releasing

1. Raise `version` in `Cargo.toml`, run `cargo build` so `Cargo.lock` follows, and move the notes under Unreleased in `CHANGELOG.md` to a heading for the new version, such as `## 1.2.0`. To check the installers first, run the Release workflow by hand (Actions → Release → Run workflow): it builds them on every system and keeps them as the run's artifacts, without a release.
2. Push a tag for it, such as `v1.2.0`. The Release workflow builds the installers on macOS (Apple silicon and Intel), Windows and Linux and attaches them, with `SHA256SUMS`, to a draft release whose notes are that CHANGELOG section. Check the draft, then publish it.

Signing is optional. Without it the macOS app is signed ad hoc and the Windows installer is unsigned, so macOS and SmartScreen ask before the first start, as the README explains. To sign, add these repository secrets under Settings → Secrets and variables → Actions:

| Secret | What it holds |
| --- | --- |
| `MACOS_CERTIFICATE` | A Developer ID Application certificate with its private key, exported from Keychain Access as a .p12 file, in base64: `base64 -i certificate.p12 \| pbcopy` |
| `MACOS_CERTIFICATE_PASSWORD` | The password set when exporting it |
| `APPLE_ID`, `APPLE_TEAM_ID`, `APPLE_APP_PASSWORD` | For notarization, which needs the certificate above: the developer account's Apple ID, its team ID, and an app-specific password made at account.apple.com |
| `WINDOWS_CERTIFICATE` | An Authenticode code-signing certificate as a .pfx file, in base64 |
| `WINDOWS_CERTIFICATE_PASSWORD` | Its password |

Since June 2023 certificate authorities issue new code-signing certificates on hardware tokens or cloud services, so a .pfx is only possible for a certificate whose key can be exported. For a cloud service, add its signing step to `.github/workflows/release.yml` instead; open-source projects can get one free from SignPath Foundation.

To sign a local build on macOS with a certificate in your keychain, set `MACOS_SIGNING_IDENTITY` to its name, such as `Developer ID Application: Your Name (TEAMID)`, before running `python script/package_desktop.py`.

By contributing you agree that your work is licensed under the [Apache License 2.0](LICENSE).
