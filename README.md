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
  <img src="https://img.shields.io/badge/rust-1.88%2B%20%C2%B7%20edition%202024-orange?style=flat-square&logo=rust" alt="Rust 1.88+, edition 2024">
  <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey?style=flat-square" alt="Platform: macOS | Windows | Linux">
  <img src="https://img.shields.io/badge/GUI-egui%20%2F%20eframe%200.31-5c6bc0?style=flat-square" alt="GUI: egui / eframe 0.31">
  <a href="https://github.com/1in0511/janus-ai/releases/latest"><img src="https://img.shields.io/github/v/release/1in0511/janus-ai?style=flat-square&color=green&label=version" alt="Latest release"></a>
  <a href="https://linux.do"><img src="https://img.shields.io/badge/LINUX-DO-FFB003?style=flat-square&logo=data:image/svg%2bxml;base64,DQo8c3ZnIHhtbG5zPSJodHRwOi8vd3d3LnczLm9yZy8yMDAwL3N2ZyIgd2lkdGg9IjEwMCIgaGVpZ2h0PSIxMDAiPjxwYXRoIGQ9Ik00Ni44Mi0uMDU1aDYuMjVxMjMuOTY5IDIuMDYyIDM4IDIxLjQyNmM1LjI1OCA3LjY3NiA4LjIxNSAxNi4xNTYgOC44NzUgMjUuNDV2Ni4yNXEtMi4wNjQgMjMuOTY4LTIxLjQzIDM4LTExLjUxMiA3Ljg4NS0yNS40NDUgOC44NzRoLTYuMjVxLTIzLjk3LTIuMDY0LTM4LjAwNC0yMS40M1EuOTcxIDY3LjA1Ni0uMDU0IDUzLjE4di02LjQ3M0MxLjM2MiAzMC43ODEgOC41MDMgMTguMTQ4IDIxLjM3IDguODE3IDI5LjA0NyAzLjU2MiAzNy41MjcuNjA0IDQ2LjgyMS0uMDU2IiBzdHlsZT0ic3Ryb2tlOm5vbmU7ZmlsbC1ydWxlOmV2ZW5vZGQ7ZmlsbDojZWNlY2VjO2ZpbGwtb3BhY2l0eToxIi8+PHBhdGggZD0iTTQ3LjI2NiAyLjk1N3EyMi41My0uNjUgMzcuNzc3IDE1LjczOGE0OS43IDQ5LjcgMCAwIDEgNi44NjcgMTAuMTU3cS00MS45NjQuMjIyLTgzLjkzIDAgOS43NS0xOC42MTYgMzAuMDI0LTI0LjM4N2E2MSA2MSAwIDAgMSA5LjI2Mi0xLjUwOCIgc3R5bGU9InN0cm9rZTpub25lO2ZpbGwtcnVsZTpldmVub2RkO2ZpbGw6IzE5MTkxOTtmaWxsLW9wYWNpdHk6MSIvPjxwYXRoIGQ9Ik03Ljk4IDcwLjkyNmMyNy45NzctLjAzNSA1NS45NTQgMCA4My45My4xMTNRODMuNDI2IDg3LjQ3MyA2Ni4xMyA5NC4wODZxLTE4LjgxIDYuNTQ0LTM2LjgzMi0xLjg5OC0xNC4yMDMtNy4wOS0yMS4zMTctMjEuMjYyIiBzdHlsZT0ic3Ryb2tlOm5vbmU7ZmlsbC1ydWxlOmV2ZW5vZGQ7ZmlsbDojZjlhZjAwO2ZpbGwtb3BhY2l0eToxIi8+PC9zdmc+" alt="LINUX DO"></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/en-dark.png">
    <img src="assets/screenshots/en-light.png" alt="Janus fixing a bug in a workspace: the request, its tool calls, the changed file and the reply" width="880">
  </picture>
</p>

## Highlights

- **Rebuilt, not appended**: in a workspace chat the model never sees an ever-growing transcript. Before every call it gets a freshly assembled, bounded frame: the current request, the last two exchanges, an index of earlier requests, and this request's tool rounds.
- **No compaction, nothing dropped**: earlier requests, replies and tool results are kept verbatim on your machine. When the frame would overflow, only the oldest rounds fold into one-line labels; no summary ever replaces the original.
- **One `recall` reaches everything**: fetch the original by reference (`tool:N`, `request:N`, `request:N/tool:M`), or search the whole history line by line and read on from any match, such as the error in a long build log.
- **Rules stated once stay in force**: earlier requests remain in the index nearly verbatim, and when it fills up the first requests, where rules are usually given, are kept alongside the newest.
- **Cache-friendly**: within a request the fold point only moves forward, keeping the prefix stable; with a per-conversation cache key, consecutive rounds hit the provider's prompt cache.
- **Live progress**: what the model says streams as it arrives, between the tool steps it leads to, and stays if a request fails. The input box shows how much of the model's window the last call used.
- **Plain chats too**: without a workspace the whole history is sent while it fits; once it outgrows the window, the first exchange and the newest ones are sent and the model is told how many messages were left out.
- **Undo a reply's file changes**: whatever a reply wrote, edited, moved or deleted can be put back from the reply, the text files its shell commands changed included when Git is installed ([how](#everyday-use)). A changed file, or the chat's folder, opens in VS Code, Cursor, Windsurf, Zed or Sublime Text from its right-click menu, and a file a reply names, as `src/main.rs:42`, opens at that line with a click.
- **Token use and cost per reply**: beside the model's name each reply shows the tokens it used and, priced from models.dev, about what it cost, cache reads included, and when it was written; pointing at the time shows how long it took. Settings → Data adds it up by month and model.
- **Any model service**: presets for OpenAI, Anthropic, Gemini, DeepSeek, Qwen, Kimi, GLM (Zhipu and Z.ai), MiniMax, Doubao, Tencent TokenHub (Hunyuan), Baidu Qianfan (ERNIE), StepFun, xAI, Mistral, Groq, Together, Fireworks, NVIDIA NIM, OpenRouter, Hugging Face, SiliconFlow and ModelScope, local models through Ollama, LM Studio, llama.cpp, vLLM or SGLang ([how](#local-models)), and any gateway that speaks one of their protocols, Azure OpenAI included. Each service can take its own request headers and models it does not list, and several can be saved side by side.
- **Forgiving with small and local models**: tool calls that smaller models and self-hosted servers get wrong are taken as meant where that is plain: a tool name with a namespace or another coding agent's name (`functions.read_file`, `Bash`), arguments under other agents' names (`file_path`, `old_string`), numbers written as text, JSON with raw line breaks or trailing commas, a patch written as text. A mistake that is not plain is answered with what to do, such as where a file of that name is. Ollama and LM Studio tell Janus which of their models take tools and images, LM Studio how long a context each was loaded with, Ollama how long each was trained for, and llama.cpp's server the context it was started with; Ollama and LM Studio 0.4.8+ also say which think and how, so each gets just the thinking settings it takes.
- **MCP tools**: chats, with or without a workspace, can use the tools of local or remote MCP servers, set up with the same `mcpServers` JSON other clients document or added from a list of common ones. Tools you don't need can be switched off one by one, so they take no room in requests, and pictures a tool returns, such as a browser screenshot, reach models that take images.
- **Looks at images**: with a model that takes images, workspace chats can view a picture in the workspace, such as a chart a script drew or a screenshot, scaled down to what the model needs.
- **Searches and reads the web**: workspace chats search the web (DuckDuckGo, or Bing; no key needed) and read pages, PDFs and Office files as text; in other chats the first three pages a message links to go along with it, and the globe button adds a web search.

## Install and build

Installers for macOS, Windows and Linux are on the [Releases](https://github.com/1in0511/janus-ai/releases/latest) page. On Windows, the `.zip` runs without installing: unpack it and start `janus.exe`. On a Linux distribution without dpkg, such as Fedora or Arch, unpack the `.tar.gz` and run `./install.sh`, which installs Janus for your user under `~/.local` (`./install.sh --uninstall` removes it) and names any library still missing: Janus needs GTK 3 and WebKitGTK 4.1 (`gtk3` and `webkit2gtk4.1` on Fedora, `gtk3` and `webkit2gtk-4.1` on Arch), and `zenity` for its message boxes. On start, Janus asks GitHub once for the latest release and points out a newer one; nothing else is sent, and it can be turned off under Settings → About.

The installers are not signed with a paid developer certificate yet, so the system asks before the first start. On macOS, if Janus will not open, go to System Settings → Privacy & Security, scroll to Security and click Open Anyway (or run `xattr -dr com.apple.quarantine /Applications/Janus.app` once). On Windows, SmartScreen may say it protected your PC: click More info, then Run anyway.

Releases after 1.0.2 list the SHA-256 checksum of each file in `SHA256SUMS`; to check a download, compare it with the output of `shasum -a 256 <file>` on macOS, `sha256sum <file>` on Linux or `certutil -hashfile <file> SHA256` on Windows.

Run from source (Rust 1.88+; on Linux, first the GTK and WebKit development packages listed in [CONTRIBUTING.md](CONTRIBUTING.md)):

```sh
cargo run --locked --bin janus
```

Build an installer (macOS `.dmg`, Windows `.msi`, Linux `.deb`, with a portable `.zip` on Windows and `.tar.gz` on Linux beside them):

```sh
cargo build --locked --release --bins -p janus
python3 script/package_desktop.py
```

Packaging needs Python 3, and on Windows the WiX Toolset 3 (`candle.exe` and `light.exe` on `PATH`, as `choco install wixtoolset --version 3.14.1` puts them; run the script with `py` where `python3` is not found), on Linux `dpkg-dev`.

During development, point `JANUS_DATA_DIR` at a separate directory so your everyday data stays untouched:

```sh
JANUS_DATA_DIR=/tmp/janus-dev cargo run --locked --bin janus
```

## Using Janus

### Quick start

1. Pick your provider on the start page, or All services… for the others, and paste its API key (Get an API key opens the provider's page). Test connection tells whether it works; Settings → Model services changes it later. A key already in the provider's usual environment variable, such as `OPENAI_API_KEY`, `ANTHROPIC_API_KEY` or `DEEPSEEK_API_KEY`, is used while the field is empty, and only at the provider's own address; the start page offers it in one click. With Ollama or LM Studio running on the computer, Use local Ollama (or LM Studio) on the start page sets it up in one click.
2. Pick a model in the message field and send a message: that is a plain chat.
3. To work on a project, click the workspace button beside the message field (Select workspace) and choose its folder. The model then reads, searches and edits its files and runs commands, as [Workspace commands](#workspace-commands) describes.

**No API key yet?** Several services let you start free, within rate limits that change from time to time: Gemini through Google AI Studio, Groq, Mistral's Experiment plan, the `:free` models on OpenRouter, NVIDIA NIM, ModelScope's daily free calls and SiliconFlow's free models. Models can also run on the computer itself with Ollama or LM Studio. Working on files in a workspace takes a model that can call tools; one that cannot answers as in a plain chat.

### Local models

Models on your own computer or network work like any other service. A workspace chat needs one that calls tools, served so that its tool calls come back as tool calls, and a context of 16K tokens or more; 32K leaves room to work, and on a smaller window Janus sends the tools in short. The start page offers a server it finds running while no service is set up; to add one later, use the Ollama preset, or the OpenAI preset with the server's address: `http://localhost:1234/v1` for LM Studio, `http://localhost:8080/v1` for llama.cpp. A server with no model yet says so when tested: pull one first, as `ollama pull qwen3`, or download and load one in LM Studio.

- **Ollama**: Use local Ollama on the start page, or the Ollama preset. Models that call tools are listed first, and only those Ollama says think get a thinking setting. Janus has Ollama run each model with 32K tokens of context, or what it was trained on if less; Fallback window tokens under the service's Advanced connection changes that, and more takes more memory.
- **LM Studio**: Use local LM Studio on the start page. Load the model with a context length of 16K or more, which Janus reads; LM Studio 0.4.8 and later also say how each model can think.
- **llama.cpp**: Use local llama.cpp on the start page finds `llama-server` at port 8080, started for example as `llama-server -m model.gguf -c 32768 --jinja`; Janus reads the context it was started with.
- **vLLM and SGLang**: Use local vLLM or SGLang on the start page finds them at their usual ports on this computer; for another computer, use the OpenAI preset with the address `http://<host>:8000/v1` (vLLM) or `http://<host>:30000/v1` (SGLang), started with the tool-call parser for the model, such as `vllm serve Qwen/Qwen3-8B --enable-auto-tool-choice --tool-call-parser hermes --reasoning-parser qwen3` or `python -m sglang.launch_server --model-path Qwen/Qwen3-8B --tool-call-parser qwen25` (`qwen3_coder` for Qwen3-Coder on either). Janus reads the context they serve and turns Qwen3's thinking on or off through the chat template.

### Everyday use

- **Language and look**: The interface is in English or Simplified Chinese, following the system language; change it under Settings → General. Light and dark colors follow the system too, or can be fixed there. Cmd and + or − (Ctrl on Windows and Linux) make everything larger or smaller, Cmd 0 brings it back, and the next start keeps the size.
- **Chats**: Cmd+K (Ctrl+K) searches all chats, and Ctrl+Tab and Ctrl+Shift+Tab step through them in the sidebar's order; Cmd+F (Ctrl+F) finds text in the open one and steps through the messages that hold it. Right-click a chat to pin it to the top, or to copy or save it as Markdown or as a web page to read in a browser, print or send; Cmd-click (Ctrl-click) or Shift-click picks several to delete together. The list goes by date, or by the folder each chat works in (right-click a heading, or Settings → General), where a folder's heading starts a new chat there. A new chat takes a short title from the model after its first reply.
- **Branches and other models**: The branch button under a reply continues from there in a new chat, so trying another direction never deletes the old one. The model name beside it writes the reply again with another model; in a chat without a workspace, the earlier replies to its last message are kept, and the arrows beside the reply go back to them (up to ten).
- **Instructions and prompts**: The sparkle button beside the workspace gives one chat its own instructions, such as a role to play, or the instructions of another chat to start from, and prompts saved under Settings → General are a `/` away in the message field. In a workspace, the `AGENTS.md` files from the repository's top folder down are read as the project's rules, or `CLAUDE.md` in a folder that has no `AGENTS.md`.
- **Workspace chats**: The workspace button lists the folders other chats used lately, so picking one needs no folder dialog. Right-click a workspace chat in the sidebar, or press Cmd+Shift+N (Ctrl+Shift+N) in it, for a new chat in the same folder. From a terminal, `janus ~/project` opens a workspace chat in that folder, in the Janus already running if there is one (the program is `/Applications/Janus.app/Contents/MacOS/Janus` on macOS and `janus.exe` in the install folder on Windows). In a workspace chat, `@` and part of a file name write a workspace file's path into the message. The eye button beside the message field makes workspace chats read-only: the model reads, searches and looks things up, but changes no files, runs no commands and uses no MCP tools, and describes the changes it would make instead.
- **Undo**: Whatever a reply wrote, edited, moved or deleted can be put back from the reply, newest change first. That covers the file tools and, when Git is installed, the text files its shell commands changed, found by snapshots Janus keeps outside the workspace; each command's step shows those changes. Files changed since are left alone, and later requests are told. Binary files and files over 1 MiB that the file tools delete are copied first (up to 256 MiB each, and none from dependency, build or cache folders such as `node_modules` or `target`) to a folder of Janus's own and kept for 7 days, 2 GiB at most in all (Settings → Data → Open deleted files); binary files up to 1 MiB that commands delete or change are copied there too from the snapshot before the command, larger ones are not tracked, and files a command created are listed but kept on undo, since the snapshots cannot tell them from files that were already there out of their sight. A command's changes are whatever differs after it, so edits you make while it runs go back with them; the undo question says so, names what it cannot put back, and waits while another chat works in the same workspace.
- **The web**: Workspace chats search the web with DuckDuckGo, or Bing where it cannot be reached, and fetch a page as readable text, with headings, lists, code and links kept and menus and scripts left out, or a PDF or Office file as its text; long pages are read in parts. In chats without a workspace, the first three pages a message links to (outside code, on the internet) are read when it is sent and go along with it, so any model can use them; with the globe button on, Janus also searches the web for the message and sends the results and the top pages with it; for a follow-up, the model first turns it into a search query using the conversation; Escape, or Stop beside the reading note, stops waiting, and the message then goes without them.
- **Sending during a reply**: While a reply is being written, Enter stops it and sends your new message at once; the clock button beside it, or Tab, holds the message until the reply finishes and then sends it.
- **Model services**: On a first start with Ollama, LM Studio, llama.cpp's server, vLLM or SGLang running on the computer, one click sets it up. Request parameters under a service's Advanced connection, a JSON object such as `{"temperature": 0.7}`, go into every request to that service, and request headers there, such as a gateway's own key for Cloudflare AI Gateway, Portkey or Helicone, go with each one. Models a service does not list, such as Azure OpenAI deployment names or a gateway's aliases, can be named there too, under custom models; Azure OpenAI works with the OpenAI preset, its resource key, the address `https://<resource>.openai.azure.com/openai/v1` and its deployment names.
- **Pictures from drawing models**: Pictures a drawing model makes, such as Gemini's, show in its reply and are saved under `images/` in the data folder; right-click one to save a copy. The next message carries them back to the model, so asking for a change to a picture works.
- **Attachments**: Messages can carry images, PDFs, text files, Word, Excel and PowerPoint files (old `.doc`, `.xls` and `.ppt` ones included), their OpenDocument counterparts from LibreOffice, EPUB books, RTF files and emails (`.eml`, and Outlook `.msg`, with the text of their attached files), ZIP, tar and gzip archives (their file list and the text of the files Janus reads) and Jupyter notebooks (without the data of their pictures) (kept as their text, so any model reads them; workspace chats read them with `read_file` too); where a service cannot read PDFs itself (DeepSeek, Ollama, LM Studio and other Chat Completions services), or a PDF is too long for it (over 100 pages, or more than its pages would take of three quarters of the model's context window), Janus takes out the text and sends that, page by page, from PDFs locked only against copying or printing too. A long text pasted into the message field, such as a log, goes along as a text file, so the field stays quick; a click on an attachment shows it, or the text the model gets from it. Text files in GBK, Big5, Shift-JIS or EUC-KR, as Excel saves CSV files in Chinese, Japanese and Korean, are read in their own encoding.
- **How replies show**: Replies show Markdown with tables, footnotes and task lists; formulas written as `$…$`, `$$…$$`, `\(…\)` or `\[…\]` are drawn as math, and code is highlighted, with HTML and SVG previewable in place or in the browser, and Mermaid diagrams drawn in the browser. A copied reply pastes formatted into documents, mail and chat apps, and as its Markdown into plain-text places such as editors and terminals.

## Workspace commands

Commands the model runs are sandboxed. They read the system and common toolchains, and write only to the workspace and to a home and cache of their own. Whatever a command starts ends with it, programs that detach themselves as daemons included; servers and watchers go in a terminal the model starts, which runs until it is stopped or Janus quits. They find the programs on your login shell's `PATH` (Homebrew, nvm, pyenv, Cargo and the like), whose folders become readable, but never your home folder itself or folders of secrets such as `.ssh`; for the same reason the home folder, or a folder that holds it, cannot be a workspace. Commits carry the name and email from your git config; package mirrors set in your shell profile (`GOPROXY`, `PIP_INDEX_URL`, `HF_ENDPOINT` and the like), `pip.conf`, `.npmrc` or Cargo's `[source]` tables are used too, unless they hold a password; and commands use the proxy your login shell or system settings set (unless the network settings name another) and trust any extra root certificates added there. Each workspace keeps that home and cache in the user cache directory, so installed tools and downloaded packages are still there for the next command. `.git/config` and `.git/hooks` stay read-only. On macOS, commands cannot use the clipboard or start or control other apps, and the databases and logs Homebrew's services keep in its `var` folder are not readable. Settings and hooks that make git run a program, such as `core.fsmonitor`, a `pre-commit` hook or the files a hook manager (Husky, pre-commit, lefthook) runs, added to any other repository in the workspace (nested, linked or bare) are commented out or renamed after each command, and every few seconds while a command or background process runs, and the model is told which. On Windows the workspace repository's own config and hooks are checked the same way, since commands in WSL can reach them under another case or short name. Other workspace files stay writable, `AGENTS.md` and skill folders included, so that `git checkout` and the like keep working; later requests read them as instructions, and a command's changes to them are listed in its step like those to any other file. Commands can use the network unless Settings → Workspace and tools → Commands can use the network is turned off; then they reach only this computer (localhost), and the model is told so. On macOS that includes a proxy running on this computer, which a command could still go out through; on Linux and in WSL a command has a loopback of its own. The web search and web page tools and MCP servers are not affected. To review calls before they run, choose under Settings → Workspace and tools → Ask before running whether commands and MCP tools, or also file changes, wait for your go-ahead, every MCP tool included, whatever its server says of it; each can be allowed once, allowed for the rest of the request, allowed for that tool in the chat until Janus quits, the chat moves to another folder or tools are turned off (read-only mode included), or declined, and a declined call runs nothing. Commands outside any sandbox, in PowerShell on Windows, are only ever allowed one at a time, and a page on this computer or the local network is never allowed for the whole chat. Input sent to a running process asks as a command does, and so does reading a page on this computer or the local network, where a plain request can change something; with commands off, in read-only mode for instance, such a page cannot be read at all. Turning commands, or their network, off stops the processes still running.

- macOS: works out of the box (`sandbox-exec`). On Apple silicon, commands can use the GPU through Metal, including PyTorch with MPS. MPSGraph can create its temporary directories in the system-managed user temp folder. This grants no file reads or writes there.
- Windows: needs WSL2 with Bubblewrap installed in the default distribution (`wsl --install` in an administrator PowerShell, restart, then `sudo apt install bubblewrap` in the WSL terminal); commands see the workspace at `/workspace`, and a proxy on `127.0.0.1` at the Windows host's address unless WSL mirrors Windows' network, so the proxy has to allow connections from the local network. Without WSL, Settings → Workspace and tools can run commands in Windows PowerShell instead: there is no sandbox then, so each command asks before it runs.
- Linux: needs Bubblewrap (`sudo apt install bubblewrap`); commands see the workspace where it is, so a virtual environment made in it works in and out of Janus. Ubuntu 23.10 and later restrict unprivileged user namespaces through AppArmor, which Bubblewrap needs; allow them for `bwrap` alone:

```sh
sudo tee /etc/apparmor.d/bwrap >/dev/null <<'EOF'
abi <abi/4.0>,
include <tunables/global>

profile bwrap /usr/bin/bwrap flags=(unconfined) {
  userns,
}
EOF
sudo apparmor_parser -r /etc/apparmor.d/bwrap
```

## MCP servers

Under Settings → Workspace and tools → MCP servers, paste an `mcpServers` configuration, for example:

```json
{"mcpServers": {"filesystem": {"command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem", "${workspaceFolder}"]}}}
```

Or open Add a common server below it for one-click entries: Playwright (drives a browser), Context7 (library docs), Memory, GitHub (with your token), Notion, Linear and Sentry. A local program takes `command`, `args`, `env` and `cwd`, a folder to start in (relative to the workspace); a remote server takes `url` (Streamable HTTP, usually ending in `/mcp`) and `headers`, such as `{"Authorization": "Bearer …"}`; either can be turned off with `"disabled": true`. `${VAR}` (or `${env:VAR}`, `${VAR:-default}`) anywhere in them is filled in from the environment as the server starts, your login shell's included, so a token can stay out of the settings; `${workspaceFolder}` is the workspace. A server starts the first time a workspace chat sends a request, in an empty folder of Janus's own unless `cwd` says otherwise, not in the workspace, where a package or `.npmrc` the model wrote could run in its place; it is given the workspace as its root, stays running for the other chats of that workspace, and stops when it leaves the settings or Janus quits; chats without a workspace share one more instance, given no workspace as its root, so a server keeps to the folders its configuration names, and a relative path such as `.` reaches nothing of yours; the settings page shows whether it connected and how many tools it offers. Once connected, its tools are listed there to switch off one by one, saved as `"disabledTools"`, which leaves the server running: each tool offered takes room in every request, and a large server can offer dozens. Its tools reach the model as `mcp__<server>__<tool>`, and can be turned off with the other tool groups. A picture a tool returns, such as a browser screenshot, is sent to a model that takes images after the round, scaled down as `view_image` does; other models are told it was not shown. Programs are found in your login shell's `PATH`. Local servers run as you, outside the command sandbox, and remote ones receive what the model sends them: add only servers you trust. A remote server that asks you to sign in (OAuth, as Notion, Linear or Sentry do) gets a Sign in button there: Janus registers itself with the server, opens its sign-in page in your browser, and keeps the tokens in `mcp-auth.json` in the data folder, readable only by you, refreshing them as they expire. Servers on the older HTTP+SSE transport work too: an address ending in `/sse`, or `"type": "sse"`, connects that way, and a server at any other address that turns away the newer transport is tried on the older one.

## Data location

Conversations, settings and API keys are stored locally in `state.sqlite3` (keys in plain text); attachments live in `attachments/` next to it:

- macOS: `~/Library/Application Support/Janus`
- Windows: `%LOCALAPPDATA%\Janus`
- Linux: `$XDG_DATA_HOME/janus`

On the first start each day, Janus keeps a copy of `state.sqlite3`, API keys included, in `backups/` beside it, readable only by you, and keeps the newest three; attachments are not copied. To go back to one, quit Janus and put it in place of `state.sqlite3`. Before a new version changes the file's format, the file as the earlier version left it is kept there too, as `before-upgrade-v6.sqlite3` or the like, for going back to that version.

Settings → Data exports all chats to one file and imports them again, adding to what is there. It also imports a data export from ChatGPT or Claude (the .zip file, or the conversations.json in it): each conversation comes in as a chat without a workspace, as last shown, with its text and Claude's extracted attachments. Export settings there writes the model services with their API keys and request headers, MCP servers, saved prompts and other settings to a file, readable only by you, to set up Janus on another computer with Import settings, which replaces the settings there after asking and leaves its chats alone.

Command homes and caches are kept apart, in `sandbox/` under `~/Library/Caches/Janus`, `%LOCALAPPDATA%\Janus` or `$XDG_CACHE_HOME/janus`, and can be deleted at any time.

If Janus stops because of an internal error, it saves a report (version, system and where it stopped) in `crash-reports/` in the data folder and points it out on the next start. Nothing is sent anywhere; attach the report to an issue if you like, after checking it for anything private.

## Network access

Janus sends your messages, their attachments and, in workspace chats, the tool results to the model service you set up. Besides that it connects only to:

- **models.dev**, for the models' context windows and prices (`https://models.dev/api.json`), when a model list is loaded and at most once a day while Janus runs.
- **GitHub**, once at startup, for the latest release. Turn it off under Settings → About.
- **DuckDuckGo or Bing**, with the search query, when the model searches the web in a workspace chat or you turn on web search, the globe button, in a chat without a workspace. The pages the model reads with `fetch_url`, and those a message links to in a chat without a workspace, are fetched from their own sites. Settings → Workspace and tools turns these off: Fetch web pages under Workspace tools, and Read the pages a message links to when sending it.
- **MCP servers** you add, and the pages they send you to for signing in.
- **Pictures** in a reply that come from the web, only once you click to load them.
- **jsDelivr, unpkg or npmmirror**, for the Mermaid library (a pinned version, checked against its hash), only in the browser page of a Mermaid diagram you open.

Commands the model runs reach the network too, unless Commands can use the network is off under Settings → Workspace and tools. HTML previews shown in a reply load nothing from the network; HTML opened in the browser loads the scripts and styles it names.

## Troubleshooting

- **Test connection says HTTP 401 or 403**: the key is wrong, expired, or from another account or region. Kimi, Qwen, MiniMax, SiliconFlow, StepFun, Zhipu and Z.ai, and Doubao keep separate keys for mainland China and elsewhere; the error names the other address, and Test connection tries it. A key pasted with `Bearer ` or quotes around it is cleaned when saved.
- **A model is not in the list**: name it under the service's Advanced connection → Custom models, as for Azure OpenAI deployments or a gateway's aliases.
- **A reply stops partway with `finish_reason=length`**: it reached the model's output limit. Continue picks it up; Output token limit under Advanced connection raises the limit, and 0 asks for the model's own where the service or models.dev knows it.
- **The context window is exceeded**: Janus takes each model's window from the service or models.dev. Where a proxy or gateway allows less, set it under Advanced connection → Context window → Set manually. LM Studio and llama.cpp use the context length the model was loaded with, which Janus reads from them; it is often 4096 tokens, too little for a workspace chat, so load the model with a longer one (`-c 32768` for `llama-server`) and list the models again.
- **No connection behind a proxy**: Janus reads the usual proxy environment variables, such as `HTTPS_PROXY`, also from your shell profile when it is opened from the Finder or a launcher, and then the system's proxy settings; otherwise set one under Settings → Model services → Network proxy. Only HTTP proxies can be used: for a SOCKS one, such as `all_proxy=socks5://…`, give the HTTP address of the same tool (Clash's mixed port takes both).
- **The certificate was not accepted**: a company network or proxy that inspects HTTPS, or a gateway with its own certificate authority, signs with a root certificate your system trusts but Janus does not yet; choose its file (PEM or DER) under Settings → Model services → Network proxy → Extra trusted root certificates. Model requests, web tools, workspace commands, MCP servers and the update check all trust it then. With nothing chosen there, the file `NODE_EXTRA_CA_CERTS` or `SSL_CERT_FILE` names, as set for Node, curl or Python, is trusted by all but workspace commands.
- **A model you host yourself writes its tool calls out as text**: the server is not turning them into tool calls. Start it with the tool-call parser that matches the model, such as `--enable-auto-tool-choice --tool-call-parser hermes` for Qwen on vLLM, `--tool-call-parser` on SGLang, or `--jinja` on llama.cpp; the error Janus shows names the format it saw.
- **Commands fail on Windows or Linux**: they need Bubblewrap, in WSL2 on Windows, as [Workspace commands](#workspace-commands) describes; on Windows, Settings → Workspace and tools can run them in PowerShell instead, without a sandbox.
- **The history is damaged or chats are missing**: when the history cannot be read, the notice at the bottom of the window offers to put the newest daily copy in its place. To go back further, quit Janus and put the copy from an earlier day in `backups/` in the [data folder](#data-location) in place of `state.sqlite3`.
- **Janus closed unexpectedly**: a report is in `crash-reports/` in the [data folder](#data-location); attach it to an issue after checking it for anything private.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for building, testing and where things are. Report security problems privately, as [SECURITY.md](SECURITY.md) describes.

## License

[Apache License 2.0](LICENSE). Third-party notices are in [`NOTICE`](NOTICE).
