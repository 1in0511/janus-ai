# Contributing to Janus

Thanks for helping. Bug reports, fixes and focused features are all welcome; for anything large, open an issue first so the approach can be agreed before you spend time on it.

Issues and pull requests may be written in English or Chinese.

## Build and run

Rust 1.85 or newer:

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

| Path | What it holds |
| --- | --- |
| `src/agent/` | The agent loop, the per-call context frame (`context/`), the tool catalog and MCP clients |
| `src/inference/` | Model providers: request encoding, streaming, retries |
| `src/workspace/` | The workspace tools: files, the sandboxed commands, background processes |
| `src/app/` | Application state and how events from the agent update it |
| `src/ui/` | The egui interface: pages, components and the markdown renderer |
| `src/storage/` | The local SQLite store and other files in the data folder |
| `src/domain/` | Chats, messages, settings and other shared types |
| `paper/` | The design of the context architecture |

## Conventions

- Interface text is written in both languages where it is used, Chinese first: `t!("设置", "Settings")`, or `tf!` when it has values in it.
- Keep changes focused: one fix or feature per pull request, with the reason in the description.
- Commit messages start with a type: `feat:`, `fix:`, `docs:`, `test:`, `style:`, `refactor:`.
- Security problems go through [SECURITY.md](SECURITY.md), not a public issue.
- Changing what the database stores: raise `VERSION` in `src/storage/state_store/database.rs`, add a step to `MIGRATIONS` that brings the previous version up to it, and add a test that builds a database of the previous version and opens it (see `src/storage/state_store/tests/migration.rs`). Older versions of Janus then refuse the data instead of misreading it.

By contributing you agree that your work is licensed under the [Apache License 2.0](LICENSE).
