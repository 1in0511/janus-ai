# Changelog

All notable changes to Janus. Versions follow [Semantic Versioning](https://semver.org/).

## 1.1.0

*Not released yet: the latest release is 1.0.2. Delete this line when releasing.*

Janus 1.0 was in Chinese only. This version also speaks English, reads most kinds of documents and the web, uses MCP servers, and lets you approve, check and take back what the model does in your files. It chooses in a new way what the model sees of a long chat, so long work costs less and what it needs stays in view. Your data is kept more safely, commands behave more like those in your own terminal, and more model services work.

### Highlights

- **English and dark**: the interface is in English or Simplified Chinese, light or dark. Both follow your system; Settings → General fixes either.
- **Long work costs less**: in a chat with a workspace, older steps go to the model as one line each once that is cheaper, and it can read them back at any time. On recorded runs, with a model window of 200K tokens, the input for five tasks in one chat cost about half of sending everything with every call. [How it works](https://github.com/1in0511/janus-ai/blob/main/docs/context.md)
- **Undo and approvals**: what a reply changed in your files can be undone, and so can what its commands changed in text files when Git is installed. Janus can ask before commands, MCP tools and file changes, and workspace chats can be made read-only.
- **MCP servers**, on your computer or remote, work in every chat. Common ones can be added with a click.
- **Documents**: Word, Excel, PowerPoint, OpenDocument, EPUB, RTF, e-mails, archives and notebooks are read as text, and PDFs work with every model.
- **The web**: in workspace chats the model searches the web and reads pages; in other chats, a button adds a search to your message. No key is needed.
- **Easier setup**: seven more model services, API keys taken from the usual environment variables, and one click for Ollama, LM Studio, llama.cpp, vLLM or SGLang running on your computer.
- **Chats you can find and keep**: search, pins, a list by folder, branches, chats saved as Markdown or as a web page, and imports from ChatGPT and Claude.
- **Tokens and cost** of each reply, each chat and each month, and a panel that shows what the last model call held.
- **Safer history**: a copy is kept each day, Janus asks before it deletes, and a deleted chat can be brought back for a few seconds.

### When you update

- The first start brings your data to a new format that older versions cannot open. The file as 1.0 left it stays in the data folder as `backups/before-upgrade-v6.sqlite3`; 1.0 opens it again in place of `state.sqlite3`.
- When it starts, Janus asks GitHub for the latest release and points out a newer one. Settings → About turns this off.
- In a chat without a workspace, the first few web pages a message links to are read and sent with it. Settings → Workspace and tools turns this off.
- Pictures from the web in a reply load only when you click them. Links open only when they lead to a web or mail address.
- On Linux, commands see the workspace at its real path instead of `/workspace`, so a virtual environment made there works in and out of Janus. One that commands of 1.0 made has to be made again.
- Stopping a reply, sending while one is written, or pressing Escape no longer ends the development servers that earlier replies started.
- Your home folder can no longer be a workspace: commands could change anything in it, such as `.ssh` and your shell's startup files.

### The agent and its context

- In a workspace chat, a follow-up still sees the results the last answer was built on; before, it saw only the text of earlier requests and replies.
- A step folds into one line when keeping it costs more than it is worth at your service's prices. The line says what came of it: a command's exit code and telling lines, the files a search found, how much an edit changed. No model writes summaries, and nothing is deleted.
- After a pause, when the service no longer has the chat in its cache, the steps most likely to be needed again are sent in full.
- The model reads back anything in the chat with its `recall` tool, by reference or by searching for words, a phrase or a regular expression.
- The meter beside the message field opens a panel: what the last call was made of, how much came from the service's cache and what it cost. "See what was sent" lists its messages word for word.
- A chat without a workspace goes on past the model's window: the first exchange and the newest ones are sent, and the model is told how many messages were left out. Before, the request was refused.
- When a service finds a request too long, Janus goes by the window the service names and sends the request again, laid out to fit.
- Files attached to earlier requests stay within the model's reach in workspace chats.
- Calls that only read run side by side. Stop is heard while files are searched or read.
- Text in workspace chats shows while it is written, and stays when the request fails.
- Each step's line ends with what came of it: lines added and removed, matches, why it failed, how long it took. The steps of earlier replies are one line until you open them.
- A reply longer than the model's output limit goes on by itself, and shows as one text. One stopped at the limit of model calls, or because Janus closed, can be continued.
- Slips of smaller models are mended where the meaning is plain: altered tool names, argument names of other agents, numbers written as text, broken JSON, patches in another format. Otherwise the model is told what to do instead.
- A folder's `AGENTS.md` comes with the first file read there, and `CLAUDE.md` counts where there is no `AGENTS.md`. Rules that are too long are cut with a notice; before, they stopped every request.
- The model is told today's date.

### Tools and files

- Attachments and workspace files are read in many more formats: Word with footnotes and comments, Excel, PowerPoint with speaker notes, the older `.doc`, `.xls` and `.ppt`, OpenDocument, EPUB, RTF, e-mails (`.eml`, `.msg`) with their attachments, ZIP, tar and gzip archives, and Jupyter notebooks without the data of their pictures.
- Where a service cannot read PDFs, Janus sends their text. A scanned or locked PDF says why it cannot be read.
- Text in GBK, Big5, Shift-JIS, EUC-JP, EUC-KR, UTF-16 and Windows-1252 is read in its own encoding.
- Text files up to 10 MB can be attached, up from 1 MB. One that would fill the model's window goes as its start and end.
- Pictures up to 50 MB and 100 megapixels can be attached and are made smaller. BMP and TIFF work too, and HEIC on macOS.
- A click on an attachment shows it, or the text the model gets from it. Files copied in the file manager can be pasted, and a long pasted text becomes a file. A folder dropped on the window becomes the chat's workspace.
- Workspace chats search the web with DuckDuckGo, or Bing, and read pages, PDFs and Office files in parts. In other chats, the globe button searches the web for your message.
- The model can look at pictures in the workspace. Pictures a model draws show in its reply, are saved, and go back with your next message.
- Searches take regular expressions, follow `.gitignore`, give totals, come in pages and say what they left out.
- Text files up to 50 MiB are read and searched; before, 1 MiB was the limit. Long files can be written in parts, and missing folders are made.
- Edits no longer fail over spaces at the ends of lines. When the text is not found, the model is told how the lines really read.
- HTML and SVG blocks also open in the browser, and Mermaid diagrams are drawn there.

### Commands, safety and approvals

- By default, commands run in the sandbox without asking, and MCP tools run without asking too. With "Ask before running" under Settings → Workspace and tools they wait for your approval, and file changes too if you want. You allow a call once, for the request, or its tool for the chat.
- The eye button makes workspace chats read-only: the model reads and searches, and describes the changes it would make.
- Undo on a reply puts back the files it wrote, edited, moved or deleted. Files changed since are left alone, and files a command created stay. Janus says beforehand what cannot be put back.
- Writing a reply again, or editing its question, asks whether to restore the files it changed.
- Pictures, documents and other files undo cannot restore are copied before the file tools delete them, and kept for 7 days (Settings → Data).
- Commands may use the network, as before; Settings → Workspace and tools can now keep them off it.
- Commands find the programs on your login shell's `PATH` and use your git name and e-mail, package mirrors, proxy and extra root certificates.
- Each workspace keeps a home and a cache for its commands, so installed tools and downloads are there for the next one. Before, both were deleted after every command.
- Long output keeps its start as well as its end. Progress bars and colour codes no longer fill it.
- Reading a page on this computer or the local network follows the rules for commands: it asks when they ask, and is refused when they are off.

### Models and services

- New presets: Tencent TokenHub, Baidu Qianfan, StepFun, Fireworks AI, NVIDIA NIM, Hugging Face and ModelScope. A link beside the key field opens the provider's key page.
- An API key left empty is read from the provider's usual environment variable, such as `OPENAI_API_KEY`, and sent only to the provider's own address.
- Kimi, Qwen, MiniMax, SiliconFlow, StepFun, Zhipu and Doubao give separate keys for each of their regions; testing the connection finds the one a key belongs to. Full endpoint addresses, and keys pasted with `Bearer` or quotes, are put right.
- Ollama, LM Studio and llama.cpp are asked what their models can do, so tools, pictures, thinking and the context are set to match.
- Each service can have its own request parameters, request headers and names of models it does not list, for gateways and Azure OpenAI.
- A chat stays with the service that answered it, so the service's cache is used; before, several services for one model took turns with every message. Another service takes over when a key is refused, the credit is used up or a service is overloaded.
- A chat keeps its own model when you open it again, and a reply can be written again with another model.
- With no output limit set, Janus asks for the model's own, within a quarter of its window and 64,000 tokens (32,000 for Claude). Before, Claude stopped at 8,192 and others at their service's default.
- OpenAI's models, for verified organizations, and newer Claude models show a summary of their thinking. Thinking written between `<think>` tags no longer shows as part of the reply.
- Each reply shows its tokens and about what they cost. Settings → Data adds them up by month and model.
- Extra root certificates can be trusted, for networks that inspect HTTPS. The proxy of your shell profile or system is used, and services on the local network are reached directly. SOCKS proxies still do not work; the error says so.
- Errors name the cause, such as a refused connection, a wrong address, an untrusted certificate or a model that cannot call tools, and say what to do.

### MCP and skills

- Under Settings → Workspace and tools, paste an `mcpServers` configuration or VS Code's `mcp.json`, or pick Playwright, Context7, Memory, GitHub, Notion, Linear or Sentry from the list.
- Local programs and remote servers work, over Streamable HTTP or the older SSE, with sign-in in the browser. `${VAR}` is filled in from your environment, so tokens can stay out of the configuration.
- Local servers run as you, outside the sandbox: add only ones you trust. They start in an empty folder unless you name one.
- Pictures a tool returns reach models that take images. Tools can be switched off one by one.
- A request says when it waits for a server, or goes without one and why. A server that stopped is started again.
- The model is told what each skill is for and can use one it has just made. The settings list the chat's skills and what keeps others from being used.

### Interface

- The start page offers model services until one is set up, then the folders of recent chats and a few things to ask for.
- Cmd+F finds text in the chat, Cmd+K searches all chats (Ctrl on Windows and Linux). Settings → About lists every shortcut.
- While a reply is written, Tab or the clock button holds your next message until it is done.
- In the message field, `@` names a workspace file, `/` a saved prompt, and the up arrow edits your last message. A chat can have its own instructions.
- File names in replies, such as `src/main.rs:42`, and changed files open in VS Code, Cursor, Windsurf, Zed or Sublime Text.
- Copied replies keep their formatting in documents and mail. Code blocks have a Save… button, and a reply's text can be edited in place.
- The Dock icon or the taskbar tells you when a reply is done or needs you, and dots in the sidebar show which chat it is.
- The model menu has a search field and lists the models used last first.
- Scrolling and typing no longer stutter in long chats. The interface size set with Cmd or Ctrl and + or − is kept.
- Screen readers read links by their words and attached files by their names.

### Chats, storage and backup

- Chats can be pinned, listed by folder and deleted several at a time, and get a short title from the model.
- Any reply can be continued in a new chat. In a chat without a workspace, writing the last reply again keeps the earlier ones, up to ten.
- Janus asks before it deletes a chat, removes a service, or drops later messages because an earlier one is edited or answered again. A deleted chat can be brought back for eight seconds.
- Once a day the history is copied to `backups/` in the data folder, and the newest three copies are kept. Attachments are not part of them. When the history cannot be read, Janus offers to put the newest copy back.
- Chats can be saved as Markdown or as a web page, and exports from ChatGPT and Claude can be imported.
- Settings can be moved to another computer in a file. It holds your API keys, so keep it safe.
- Closing the window asks first while a reply is being written.
- After a crash, a report is saved on your computer and pointed out at the next start. Nothing is sent.

### Windows, Linux and macOS

- Windows: without WSL, commands can run in PowerShell. There is no sandbox then, so each one asks first. When WSL 2 or Bubblewrap is missing, the message gives the commands that install it.
- macOS: on Apple silicon, commands can use the GPU through Metal, PyTorch included.
- `janus ~/project` in a terminal opens a chat in that folder, in the Janus already running if there is one.

### Installing and updating

- One command installs the latest release for your user, without root or an administrator, and checks the download:
  - macOS, and Linux on x86-64: `curl -fsSL https://raw.githubusercontent.com/1in0511/janus-ai/main/script/install.sh | sh`
  - Windows: `irm https://raw.githubusercontent.com/1in0511/janus-ai/main/script/install.ps1 | iex`
- Releases also have a `.zip` for Windows that runs without installing, a `.tar.gz` for Linux distributions without dpkg, and SHA-256 checksums.
- Settings → About shows what a new version brings and downloads the file for your computer. A version can be skipped.
- The program is about a quarter smaller, and logos are built in instead of fetched from the web.
- Building from source needs Rust 1.88.

### Fixed

What went wrong in 1.0.2, and how it is now.

- **Lost chats**: a last save that failed as Janus closed was lost without a word; Janus now asks, or writes the chats to a file. When the history file could not be read, nothing was saved for the whole session. When it was missing, Janus began a new one and deleted the attachments of all earlier chats at the next start. When it was moved or replaced while Janus ran, only the chats that changed after that were saved. Every save failed on a drive that refuses file permissions, as FAT drives can, and with a workspace folder whose name is not UTF-8. On macOS, a power cut could undo a save.
- **Overwritten files**: the file tools replaced a PDF, Office or other binary file with plain text when the model wrote to it; they now refuse. When one file of a patch could not be written, the others stayed changed; now all are changed or none.
- **Safety**: pictures from the web in a reply loaded without a click, so their address could carry text of the chat to a server. Commands and file tools could change the settings and hooks in `.git`, which your own git would then run; these are out of reach now, and ones planted in other repositories of the workspace are turned off. An imported chat worked in whatever folder its file named; it now starts without one. A link swapped in at the right moment could have Janus read a file outside the workspace as rules. Two libraries with known flaws are updated.
- **Safety on macOS**: commands could use the clipboard, control other apps and read the data of Homebrew's services, and an HTML preview could leave its page.
- **Crashes**: very deep nesting in a reply, a definition list inside a quote, or a picture too large for the graphics card closed Janus, again each time the chat was opened. Chats with many photos filled the memory.
- **Chats that could not go on**: a missing attachment, a picture too large for the service, or a model that reads no pictures made every later request fail.
- **Commands on macOS**: `kill`, Python's `multiprocessing`, Unix sockets and local databases work, times are in your time zone, programs that detach themselves end with the command, and a stopped command has two seconds to finish.
- **Commands on Linux and in WSL**: they work with older Bubblewrap versions, know your user name, and find certificates on Arch and openSUSE and Java's configuration. In WSL they find your installed tools and a proxy on `127.0.0.1`.
- **Edits and searches**: files with Windows line endings can be edited, and a byte order mark is kept. `*.{ts,tsx}` and folders such as `[id]` match. A name can change only its case on macOS and Windows. One unreadable folder no longer stops a search.
- **Model services**: o3 and the GPT-5 models failed for OpenAI accounts whose organization is not verified. Claude failed when it called a tool without parameters, and the newest Claude models in a long task once older steps were folded. Qwen3 Coder failed on Ollama. A local model was cut off after a minute while it loaded, and a model that thought for minutes was asked again from the start.
- **Replies**: formulas written as `\[…\]` are drawn, and prices such as `$50-$100` are not taken for one. `--release` and straight quotes stay as written, line breaks are kept, and a reply that opens with `---` keeps its beginning. Bold Chinese text with punctuation at its edge is bold, and a web address ends where the Chinese after it starts. Table columns are as wide as their text, notes and warnings show their title, code marked `rust`, `python` or `bash` is coloured, and selected text is easy to see. A copied selection includes the code and formulas in it.
- **Attachments**: one file that could not be added kept out all the others dropped with it, and files dropped while others loaded were left out without a word. Photos taken sideways stand upright. A picture is pasted also when Cmd or Ctrl is let go before V.
- **Input methods on Windows**: Enter that confirms a word no longer sends the message, and Escape that cancels one no longer stops the reply.
- **Moving chats**: an export with many or missing attachments no longer fails as a whole, and importing a file twice adds no copies.
- **Windows and fonts**: Janus starts on a PC without the Visual C++ runtime, and Korean text shows on Windows and macOS.
- **Sidebar and editing**: chats are grouped by calendar day, and a chat named before its first message keeps its name. An edit begun in one chat stays when you send or edit a message in another.

## 1.0.2

See the [release page](https://github.com/1in0511/janus-ai/releases/tag/v1.0.2).
