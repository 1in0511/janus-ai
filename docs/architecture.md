# How Janus is built

Janus is one native program: a window drawn with [egui](https://github.com/emilk/egui), an agent, and the clients for the model
services, all in Rust and in one process. There is no server of its own, no browser engine and no JavaScript runtime. What other
programs do is done in child processes: the commands the model runs, and MCP servers.

This page is a map for people who want to change something. [context.md](context.md) explains the part that is peculiar to Janus:
what the model sees at each call.

## From a message to a reply

```mermaid
flowchart TD
    window["Window<br/>src/app, src/ui"] -- "settings, messages, tools" --> request["Request thread<br/>src/agent/jobs.rs"]
    request --> loop["Tool loop<br/>src/agent/runtime"]
    loop -- "builds a frame" --> timeline["Timeline<br/>src/agent/runtime/timeline"]
    timeline --> loop
    loop -- "frame" --> inference["Model service<br/>src/inference"]
    inference -- "text, thinking, calls" --> loop
    loop -- "calls" --> tools["Tools<br/>src/agent/tools"]
    tools --> workspace["Files and commands<br/>src/workspace"]
    tools --> mcp["MCP servers<br/>src/agent/mcp.rs"]
    loop -- "events" --> window
    window --> store["SQLite<br/>src/storage"]
```

1. **The window** owns all state (`JanusApp` in `src/app/mod.rs`). Every frame it takes in the events that arrived, draws, and saves
   what changed. It never waits: files, processes and the network belong on other threads, which report back with an `Event`
   (`src/agent/events.rs`) and ask for a new frame.
2. **A request** gets a thread and a Tokio runtime of its own (`spawn_request` in `src/agent/jobs.rs`). Stopping it is a message on a
   channel. If it panics, the chat gets an error and the window goes on.
3. **`Session::run`** (`src/agent/runtime/mod.rs`) picks how to answer: the tool loop for a chat with a workspace, a shorter loop for a
   chat that only has MCP servers, a single call for a plain one.
4. **The tool loop** (`agent_loop.rs`) asks the timeline for a frame, sends it, runs the calls that come back, several at a time where
   they only read, and hands the results to the timeline. It ends when the model answers without a call. A reply that was cut off at the
   model's output limit is asked for the rest (`parts.rs`).
5. **The reporter** (`src/agent/reporter.rs`) turns what happens into the steps the window shows. Steps are saved with the chat, and later
   requests rebuild their record of the work from them.

## The parts

### Model services: `src/inference/`

One request passes through four layers. `codec.rs` writes the body in the service's protocol and learns from refusals: a field a service
does not know is left out the next time. `transport.rs` sends it and finds proxies and certificates. `turn.rs` reads the stream and repeats what can be
repeated; `recovery.rs` decides what that is, how long to wait, and whether another service should be tried. `watch.rs` notices a stream
that has gone quiet.

The protocols (OpenAI's Responses and Chat Completions, Anthropic's Messages) live in `native/`, and so does what is known about single
services: their addresses, thinking levels, prompt caches and prices. A rule for one service belongs there, not in the loop.

### Tools: `src/agent/tools/`

`catalog.json` holds the definitions the model reads. `SessionTools` has the calls of a chat, for built-in tools and MCP servers alike:
`resolve_names` takes the names other agents use for the same tool, and `execute` checks the arguments, asks the user where the settings say so, and runs
the call. Results are JSON, bounded in size, and say what to do next when something fails.

### Files and commands: `src/workspace/`

- **Paths** come from a model, so files are opened through a directory handle that links and `..` cannot lead out of (`paths.rs`).
- **Commands** run in the sandbox of the system: Bubblewrap on Linux and in WSL, `sandbox-exec` on macOS (`command/sandbox/`). A guard process ends
  whatever a command started, even if Janus itself is killed (`command/guard.rs`).
- **Undo**: the file tools record what they change, and snapshots in a Git repository outside the workspace find what commands changed
  (`snapshots.rs`, `tools/undo.rs`).
- **Git settings and hooks** that would run a program later are watched while commands run (`git_guard.rs`).

### The window: `src/app/` and `src/ui/`

`src/app/` holds the state, what each event does to it, and what each action of the user does. `src/ui/` knows nothing of the app: it draws what it is given and
returns what the user did as an `Action`. Inside it, `theme` has colours and fonts, `atoms` single controls, `components` the larger pieces, `content` Markdown,
code and diffs, `pages` the start page, the chat and the settings.

Text is written twice where it is used, `t!("设置", "Settings")`, so there are no language files to keep in step.

### Data: `src/domain/` and `src/storage/`

`src/domain/` has the types that everything else shares and knows nothing of the window or the network. `src/storage/` keeps them in one
SQLite file, with attachments beside it. A chat is written again only if its revision has changed. A new version of the format comes with a migration,
and a copy of the file is kept before it runs.

### Documents: `src/office/`, `src/pdf/`

Readers for Office files, PDFs, e-books, archives and emails, written for Janus: they give the text a model needs and nothing else. The same sources are built by a
second compiler, [Rattle](../rattle/README.md), which limits what may be used in them.

## Where a change goes

| To… | start in |
| --- | --- |
| add a model service | `src/domain/settings/provider.rs`, and `src/inference/native/` for what is particular to it |
| add a tool | `src/agent/tools/catalog.json`, then `src/workspace/tools/` for what it does and `src/agent/runtime/timeline/label.rs` for its line in the frame |
| change what the model sees | `src/agent/runtime/timeline/`, after reading [context.md](context.md) |
| change what is drawn | `src/ui/`, with a test that drives an `egui::Context` |
| read another kind of file | `src/office/`, after reading [rattle/README.md](../rattle/README.md) |

## Tests

Nearly all tests sit beside the code and run in the `janus` binary. Model services are played by local servers that answer from a script
(`src/inference/tests/support.rs`); commands really run in the sandbox; the window is tested by driving an `egui::Context` and looking at what it drew
(`src/app/tests/`). [CONTRIBUTING.md](../CONTRIBUTING.md) says how to run them.

To see what goes on in a running window, start it with `JANUS_TRACE=1`: it prints one line per event, with sizes and counts but no contents.
