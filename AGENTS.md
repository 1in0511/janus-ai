# Working on Janus

Janus is a desktop AI agent: one native Rust program (egui, edition 2024, Rust 1.88 or newer) for macOS, Windows and Linux.
[CONTRIBUTING.md](CONTRIBUTING.md) has the rules for people; this file says what agents tend to get wrong.

## Check your work

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --all-targets
```

- One test: `cargo test --locked --bin janus NAME`. Almost all tests are in the `janus` binary, not in a library.
- Do not run the tests as root: root passes every permission check, and tests about them fail.
- CI uses the newest stable Rust. A lint your clippy does not know can still fail there.
- Give a development build its own data: `JANUS_DATA_DIR=/tmp/janus-dev cargo run --locked --bin janus`. Never touch a real data folder.

## Where things are

[docs/architecture.md](docs/architecture.md) follows a message through all of these.

| Path | What it holds |
| --- | --- |
| `src/app/` | `JanusApp`: the state of the window, and what each event from an agent does to it |
| `src/ui/` | What is drawn: `atoms`, `components`, `content` (Markdown, code, diffs), `layout`, `pages`, `theme` |
| `src/agent/` | A request from the first model call to the reply: `runtime/agent_loop.rs`, the tools (`tools/`), MCP |
| `src/agent/runtime/timeline/`, `crates/context/` | What each model call holds. Read [docs/context.md](docs/context.md) before you change either |
| `src/inference/` | Services and their protocols: requests, streams, errors, retries |
| `src/workspace/` | File tools, commands and their sandboxes, snapshots for undo, the rules in `AGENTS.md` files |
| `src/storage/` | The SQLite store, attachments, import and export |
| `src/domain/` | Types everything shares: chats, messages, steps, settings |
| `src/office/`, `src/pdf/` | Readers for documents: Office files, PDFs, e-books, archives, emails |

## Rules that are easy to miss

- **Two languages.** Whatever the user reads is written in both, Chinese first: `t!("设置", "Settings")`, or `tf!` when it holds values. What the
  model reads is English only.
- **Locks.** `use janus::core::Lock;` and `.locked()`, never `.lock().unwrap()`: a request that panics must not take the window with it.
- **The window never waits.** Files, processes and the network belong on another thread. A frame that has nothing new must not ask for another.
- **Saved data stays readable.** A new field needs a serde default. A change of the database needs a higher `VERSION`, a step in `MIGRATIONS` and
  a test that opens a database of the version before (`src/storage/state_store/`).
- **Paths come from a model.** Open workspace files through `Workspace` (`dir()`, `resolve`, `inside`), which keeps links and `..` from leading
  out. Do not use `std::fs` with a path the model gave.
- **What a call changes can be undone.** A tool that writes, moves or deletes records its change as the others do.
- **Three systems.** `cfg` code for a system you cannot build is changed with care. Windows returns resolved paths as `\\?\C:\…`:
  show them through `janus::paths::plain`, and close a folder before you remove it.
- **Comments say why**, in short plain sentences. Error texts say what to do next.
- **A test comes with each fix and feature** and fails without it. Interface code is tested by driving an `egui::Context` (`src/app/tests/`).
  Never delete or weaken a test to get past it.
- **No new dependency** without a reason in the description of the change.

`rattle/` builds `src/office`, `src/pdf`, `src/platform/encoding.rs`, `src/domain/date.rs`, `src/core/lock.rs` and the HTML part of
`src/workspace/tools/web.rs` with a second compiler that takes a smaller language. Change these files only when you must, and read
[rattle/README.md](rattle/README.md) first.

## Commits

`feat:`, `fix:`, `docs:`, `test:`, `style:` or `refactor:`, one line in plain words, then why. One fix or feature in each.
