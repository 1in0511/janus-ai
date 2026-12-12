# Changelog

All notable changes to Janus. Versions follow [Semantic Versioning](https://semver.org/).

## Unreleased

### Added

- Custom models for a service, under its Advanced connection: models it does not list, such as Azure OpenAI deployment names or a gateway's aliases, are offered after the listed ones, and still when the service lists none, with no error in the model menu; the connection test then tries the first of them. Choosing another provider clears them.
- Request headers for a service, under its Advanced connection: a JSON object sent with every request to it, model listing included, for gateways that ask for their own, such as Cloudflare AI Gateway, Portkey or Helicone. A header of the same name replaces the one Janus would send, the API key's included. Their values are hidden from error messages, as the API key is, and choosing another provider clears them.
- English interface, following the system language, alongside Simplified Chinese.
- Dark appearance that follows the system, or can be fixed to light or dark.
- MCP tools in workspace chats, from local servers or remote ones over Streamable HTTP, set up with the usual `mcpServers` JSON.
- MCP tools in chats without a workspace too: their servers start in an empty folder of Janus's own, so a relative path such as `.` reaches none of your files, and are given no workspace as a root; the history and attachments go out as in any such chat.
- Remote MCP servers on the older HTTP+SSE transport, picked by an address ending in `/sse` or by `"type": "sse"`.
- Pictures MCP tools return, such as browser screenshots, reach a model that takes images after the round, in chats with or without a workspace, scaled down as `view_image` does; only the latest few are sent again.
- Common MCP servers a click away under Settings → Workspace and tools: Playwright, Context7, Memory, GitHub, Notion, Linear and Sentry, each saying what it needs.
- Switch off an MCP server's tools one by one: once it connects, Settings → Workspace and tools lists them with checkboxes, saved as `"disabledTools"` in its configuration; the server keeps running, and the model is no longer offered them, which saves room in every request.
- Sign in to remote MCP servers that ask for it (OAuth with PKCE and client registration, as Notion, Linear or Sentry use): a Sign in button under Settings → Workspace and tools opens the server's page in the browser; tokens are kept in `mcp-auth.json` in the data folder, readable only by you, and refreshed when they expire.
- Read-only workspace chats: the eye button beside the message field leaves requests only the tools that read, search and look things up, with no file changes, commands or MCP tools, and the model is told to describe the changes it would make instead.
- Extra trusted root certificates, under the network proxy settings of a service: a PEM or DER file, such as a company network that inspects HTTPS or a gateway with its own certificate authority needs. Model requests, web tools, MCP servers and update checks trust them besides the built-in roots; the field says how many certificates it read, or why it could not.
- The workspace button lists the folders other chats used lately, newest first, with the full path on hover, so starting another chat in the same project needs no folder dialog; "Choose another folder…" opens it as before.
- A reply cut off because the app closed or crashed says so when Janus starts again, with Continue to pick the task up and Retry to redo it.
- Closing the window while replies are being written asks first, since it stops them; what they have written is kept either way. Cmd+Q on macOS goes through the system menu and quits without asking.
- Send after the reply: while a reply is being written, the clock button beside the send button, or Tab, holds the message in the field and sends it when the reply finishes, without interrupting it; it stays in the field if the reply fails or is stopped, and Enter still interrupts and sends at once. While a reply is written the Stop button now stays in its place even with a message in the field, with the interrupt-and-send and clock buttons beside it.
- `fetch_url` tool: workspace chats can read a web page as text.
- `web_search` tool: workspace chats can search the web through DuckDuckGo, or Bing where DuckDuckGo cannot be reached, with no key to set up, and get titles, addresses and snippets to read further with `fetch_url`.
- `view_image` tool: with a model the catalog lists as taking images, workspace chats can look at a PNG, JPEG or WebP picture in the workspace; large pictures are scaled down, and only the latest few stay in the request.
- In chats without a workspace, the pages a message links to are read when it is sent and attached as text, so any model can use them; links in code and to local addresses are left alone, and it can be turned off under Settings → Workspace and tools.
- Web search for chats without a workspace: with the globe button beside the message field on, Janus searches the web for the message, reads the top three pages and sends them with the results, dated, as one text attachment; a follow-up is first turned into a search query by the model, using the conversation.
- Models are told today's date on your computer's clock, so questions about the latest version or how long until a day come out right.
- A bar points out a newer release when Janus starts, with a download link and a way to skip that version; the check can be turned off under Settings → About.
- Request parameters per service: a JSON object, such as `{"temperature": 0.7}`, merged into every request body it gets; objects merge level by level and null removes a field.
- Settings transfer: Settings → Data exports the model services with their API keys and request headers, MCP servers, saved prompts and other settings to a file readable only by you, and imports such a file on another computer, replacing its settings after asking; chats are left alone. Before any service is set up, the empty chat offers it too.
- Import from ChatGPT and Claude: Settings → Data takes their data export (the .zip file or its conversations.json) and adds each conversation as a chat, as last shown, keeping its dates, its text and Claude's extracted attachments.
- Text in GBK (GB18030) or UTF-16, as Excel and Notepad on Windows often save it, is decoded instead of refused: attachments are kept as UTF-8, and `read_file` says which encoding a file was in.
- Word, Excel and PowerPoint attachments (.docx, .xlsx, .pptx): kept as their text, with headings, lists and tables from Word, each sheet as comma-separated rows numbered as in Excel, and each slide's text, so any model reads them; `read_file` reads them in workspace chats. Files in the old .doc, .xls and .ppt formats say to save them in a newer one.
- Pictures a model draws show in its reply: Gemini's drawing models, and the ones OpenRouter serves (asked for pictures when the model's name says it draws), have each picture saved under `images/` in the data folder and shown where the model put it; right-click a picture to save a copy. With a model that takes images, the next message carries the pictures of the latest reply that has any, so asking for a change to a picture works. A stream event may now be up to 48 MiB and a whole response up to 64 MiB, room for a large picture.
- PDFs work with every model: where a service cannot read PDFs itself (DeepSeek, Ollama and other Chat Completions services), Janus takes out the text, page by page, and sends that instead; a scanned or encrypted PDF says why it cannot be read. In workspace chats, `read_file` reads a PDF as its text, page by page, with any model.
- Writing the last reply again in a chat without a workspace keeps the earlier replies; arrows beside the reply switch between them (up to ten), and the next message follows the one shown. The data format moves to version 10.
- Windows without WSL: commands can run in Windows PowerShell instead, chosen under Settings → Workspace and tools; there is no sandbox then, so every command asks first, and the model is told to write PowerShell.
- Optional approval before commands, MCP tools or file changes run; MCP tools their server marks read-only (`readOnlyHint`) run without asking.
- Undo for the file changes a reply made with the file tools, and, when Git is installed, for the text files its shell commands changed or deleted; a command's step shows the files it changed, and lists the files it created, which undo keeps.
- Find in the open chat with Cmd+F (Ctrl+F), with matches marked in replies, code and your own messages; chat search from the sidebar with Cmd+K (Ctrl+K), opening the chat on the match; it also finds chats by the name of their workspace folder.
- Drop a folder on the window to make it the chat's workspace; a folder dropped with files is not attached, and says how.
- HTML and SVG code blocks open in the browser with one click, where a page can load the chart or style libraries it uses from the network; the preview inside Janus stays offline.
- Copy or export a chat as Markdown from the sidebar.
- Pin chats to the top of the sidebar from their right-click menu.
- In a workspace chat, `@` and part of a file name in the message field lists the workspace's files that match; Enter, Tab or a click writes the file's path into the message.
- Continue from any reply in a new chat, keeping the original conversation as it was; editing an earlier message offers the same.
- Copy a sent message from beside its edit button; the up arrow in an empty message field edits the last one.
- Edit a reply's text in place, without asking the model again; later messages stay as they are and the next request sees the edited text.
- Sidebar dots for chats that are replying, waiting for an answer or have a new reply; hovering a chat shows the workspace folder it works in.
- The Dock icon bounces or the taskbar flashes when a reply finishes, or needs you, while Janus is in the background.
- Option to keep workspace commands off the network.
- Crash reports saved locally, with a way to open them or report the problem on the next start.
- The window opens at the size it was left.
- Cmd+1 … Cmd+9 (Ctrl on Windows and Linux) open the chats in the order the sidebar lists them; `Cmd+\` (`Ctrl+\`) shows or hides the sidebar.
- Instructions for a single chat, such as a role to play or a standing request, set from the sparkle button beside the workspace and sent after the default instructions; a branch keeps them.
- Saved prompts under Settings → General: type `/` in the message field to pick one, and it is sent around what you type (`{{input}}` marks where).
- Keyboard shortcuts listed under Settings → About.
- A first start without a model service points to adding one, and offers a one-click setup when Ollama or LM Studio is running on the computer.
- A new chat without a workspace says what choosing one adds.
- A button over the conversation takes you back to the newest message after scrolling up.
- Each reply names the model that wrote it, beside its copy and regenerate buttons; picking another model there writes the reply again with it.
- A reply cut off at the model's output limit offers Continue beside Retry, going on from where it stopped; this includes the Responses API's `max_output_tokens` stop. A task stopped at the limit of model rounds for one request offers Continue too, instead of only a Retry that would start it over.
- After a chat's first reply, the model that wrote it suggests a short title for the sidebar, asked once with as little thinking as the model allows; a chat you renamed keeps your title, and editing the first message asks again.
- The model menu has a search field once it lists more than eight models; Enter picks the first match.
- Each reply shows how many tokens its model calls used and, when models.dev lists the model's price, about what they cost (or, for OpenRouter and similar gateways, at the prices they list); hovering shows input, cached input and output. The context figure in the message box also gives the whole chat's total.
- Settings → Data shows usage month by month: calls, tokens and estimated cost across all chats, broken down by model; a branch's copied calls count once, and earlier versions of a reply count too.
- A "Get an API key" link beside the key field opens the chosen provider's key page, while the address is still the provider's own.

### Changed

- A command that fails because the sandbox refused a path tells the model so, with what commands may write, so it does not spend rounds on `sudo`, `chmod` or the same command again.
- The sidebar groups chats older than a month by month this year and by year before that, and draws only the chats in view, so a long or imported history stays quick.
- Workspace replies stream as they arrive and are kept when a request fails.
- Plain chats keep within the model's window: the first exchange and the newest ones are sent, and the model is told how many messages were left out.
- Earlier requests stay in the index from both ends, so rules given at the start remain in force.
- Overloaded services (529 and overload errors inside a stream) are retried, and Claude's reply keeps room beside its thinking.
- Messages about an unreachable service say whether the connection was refused, the host was not found or its certificate was rejected.
- Regenerating or editing an earlier message, deleting a chat and removing a service ask for confirmation first.
- `edit_file` and `apply_patch` no longer fail over spaces at the ends of lines or line numbers copied from `read_file`; when the text is in the file with other indentation, or only its first line is, the error shows how those lines really read, so the model can try again without reading the file.
- On Windows, the message about a missing WSL2 or Bubblewrap gives the commands that install them.
- `write_file` creates the folders a new file goes in, instead of failing until `create_directory` is called.
- `search_files` and `glob_files` skip what the workspace's `.gitignore` lists (build output, dependencies, logs) and say how many entries that was, and a very long matching line, such as minified code, comes back as the part around the match instead of ending the search; `read_file` cuts a line over 48 KiB short, so a file of such lines can still be read.
- `search_files` can return the lines around each match (`context_lines`, up to 10), so the model often needs no `read_file` call to see where a match sits.
- Pages and searches a model asks for together in one round (`fetch_url`, `web_search`) are read at the same time, so five pages take about as long as the slowest.
- A command's long output keeps its first 16 KiB beside its end, with a note of how much was left out between them, so the first error of a long build is not lost.

### Fixed

- `fetch_url` and pages read for a message: inline scripts and styles no longer hide the rest of the page (a script's `i<n` or `'it\'s'` used to swallow it), a tag left open no longer makes reading take minutes, the longest `<article>` is taken as the content with ones nested inside it kept, and a link around a block in preformatted text no longer stops the request.
- A page whose connection drops or times out part way is read as far as it came, with a note saying so, instead of failing; text a server sends with no type of its own (`application/octet-stream`), such as source files and logs, is read too.
- Pages in GBK, GB2312, Big5, Shift_JIS, EUC-JP, EUC-KR, Windows-125x and other charsets they or their server name are read in that charset, through the system's converter, instead of as garbled text.
- A page on the internet that `fetch_url` reads can no longer redirect it to this computer or the local network, and addresses that only looked public are recognized: `localhost.`, IPv4 written as IPv6 (`[::ffff:127.0.0.1]`), shared CGNAT addresses (`100.64.0.0/10`, as Tailscale uses) and `0.0.0.0/8`.
- In the Auto proxy mode, the web tools use the same proxy as commands, the login shell's included; a certificate the site's chain does not reach is reported as such, pointing at the extra root certificates setting.
- Git settings and hooks a command plants are found in more of the places the user's git or editor would run them: repositories up to three folders deep and bare ones, ones reached through a `.git` link, linked worktrees, `commondir` and `core.hooksPath` folders (Husky's included) and files a config includes. A `.git`, `commondir` or config that newly leads outside the workspace, or a config made a link, is set aside. Configs are read as git reads them (a byte-order mark, a backslash inside a comment, escapes), checked against git's own reading, and put back as they were when the two disagree; aliases that set options with `-c`, `gpg.ssh.defaultKeyCommand`, `submodule.*.update = !…`, `tar.*.command`, `sendemail.*cmd`, `trailer.*.command` and `guitool.*.cmd` count as running programs.
- The check that disables those settings no longer writes through a link a command swapped in, which could have changed a file outside the workspace.
- Undoing a reply no longer deletes a file it moved when the file's old place has been taken since; the moved file is kept and the undo says why.
- Undo brings back the text files of a folder the model deleted whole (up to 500 files, 8 MiB), where it used to bring back nothing.
- The undo question says what undo leaves: changes it could not record (new, binary or large files, including ones the file tools moved, copied or overwrote, moved folders, or every change of a command run where the workspace could not be snapshotted), and that a command's changes include whatever you or other programs changed while it ran. A command's step says when its changes could not be recorded.
- Undo waits while another chat is writing a reply in the same workspace, whose changes would be tangled with the files it puts back.
- Git hooks and settings that a background process adds after its tool call returned are disabled within seconds while it runs, not only at the next command or request, since you may run git in between; the next command's result tells the model about them.
- OpenAI reasoning models that think for minutes before writing anything, such as GPT-5 at high effort, are no longer taken for a stalled stream after the idle limit and asked again from the start; until they begin, only the overall limit applies.
- A Responses stream that fails part way with a server error or rate limit is tried again, as the same error over HTTP is.
- Qwen3 Coder and Qwen3 Instruct models on Ollama no longer fail every request: they do not think, and Ollama refused the thinking switch Janus sent them.
- When neither Chat Completions nor Responses is found at an address, the first refusal is shown, such as a model that does not exist, instead of the second protocol's plain not found.
- A model run on this computer, or by Ollama, has the overall time limit to start answering rather than the response timeout, so a large model loading for its first request is not cut off and restarted.
- OpenAI reasoning models (o-series, GPT-5 and later) get their output limit as `max_completion_tokens` at any address, such as Azure OpenAI, which refuses `max_tokens` for them.
- After failing over to another service in the middle of a tool round, Claude with a thinking budget answers that round without thinking instead of being refused for the thinking the round lost, and Gemini 3 gets Google's stand-in signature for calls written elsewhere. Mistral and Groq no longer get thinking that another service wrote, which they refuse.
- Snapshots of workspaces not used for two days are removed when Janus starts, instead of staying in the cache folder for good; and the daily fresh start of a workspace's snapshots waits while another command there still needs its own, whose changes were otherwise lost.
- A command can no longer swap the home or cache folder kept for its workspace, or the workspace folder itself, for a link and so give the next command whatever the link leads to: on macOS they cannot be removed or moved from inside, and a link found in their place is replaced, not followed.
- The git name and email and `.tool-versions` given to a command's home no longer write through a link, or wait on a pipe, that an earlier command left there.
- A folder on the login shell's `PATH` that lies in the workspace, or in another folder commands write, no longer makes readable where it leads, since a command could make it a link to anywhere; outside the home folder, a `bin` folder beside or around it is read alone, and Conda installs are recognized by their `conda-meta` folder rather than their name.
- Commands can run programs from a Nix profile, whose links lead across the store, and from SDKs kept in the home folder such as Flutter, the Google Cloud SDK, rvm, goenv, jenv, tfenv and rye, which need more of their folder than `bin`.
- The login shell's environment is read even when the profile leaves an agent running, given 10 seconds instead of 5, and tried again a minute after it could not be read instead of never; what the profile starts ends with it.
- The system proxy is taken from the top-level settings only, not a single network service's, `169.254/16` and other short networks are written out in full, and `scutil` is given two seconds and asked at most every five.
- The settings page no longer waits while an MCP server's placeholders and proxy are filled in.
- On macOS, programs a command or terminal detaches with `setsid` or a double fork, as daemons and Node's `detached` children do, now end with it, as they already did on Linux, instead of running on unseen; ones in other commands are left alone.
- Input a terminal stops reading part way says how many of its bytes were sent, so sending it again does not repeat them; terminals are listed, and the oldest finished one dropped, in the order they started (`term-10` after `term-9`).
- A terminal's output keeps its first 8 KiB, where a development server prints its address, beside the newest output once it passes 64 KiB, with a note of how much was left out between them.
- Closing the window saves first, and if the latest changes cannot be saved it asks before quitting instead of losing them without a word.
- Workspace commands find the programs on your login shell's `PATH`, such as those of Homebrew, nvm, pyenv, Bun, Conda or `~/.local/bin`, not only the system's and Cargo's; the folders those programs live in become readable to commands, never the home folder itself or folders of secrets such as `.ssh`. What a command installs with `cargo install` or `pipx` is found by the next one.
- Commits that commands make carry the name and email from your git config instead of a name git made up from the computer's.
- In the Auto proxy mode, commands use the proxy your login shell exports or, on macOS, the one set in System Settings, with its exceptions, when Janus itself was opened without one; each proxy is passed in both cases, as curl reads only `http_proxy`. Extra trusted root certificates from the network settings reach commands too.
- Stopping a reply, or sending while it is written, no longer stops the development servers that earlier replies started; only the processes the stopped reply started end.
- A command that leaves a background process holding its output returns as soon as it ends, with what was printed so far and a note, instead of waiting until the timeout.
- A command ended by a signal says which one.
- A workspace that is slow to snapshot is no longer snapshotted before and after every command for an hour, so commands there stop waiting up to 40 seconds each.
- Going back to an earlier reply in the middle of a chat, then going on or editing a later question, no longer saves the wrong tool steps: the newest reply's steps and model could be lost after a restart, and the middle reply showed the steps of the version left. Traces moved in the list are now saved again in their new places.
- A workspace folder whose name is not UTF-8, as folders unpacked from archives made on Chinese Windows can be on Linux, is refused when chosen; one already saved no longer makes every save fail.
- Saving keeps going on a drive that takes no permissions (FAT, exFAT) and leaves a folder named by `JANUS_DATA_DIR` that Janus did not make with its own permissions; the database file is still kept to you where the drive allows it.
- Saves on macOS flush the drive's cache (`fullfsync`), so a power cut no longer loses a save that said it was done.
- History saved by a newer Janus is no longer offered to be set aside and started afresh, which would only hide it until the upgrade; the notice says to upgrade, and the data folder can still be opened.
- While saving keeps failing, it is tried after 2, 4, 8 … up to 64 seconds rather than every second, each try no longer stalling the window by copying every chat again.
- `glob_files` and the `glob` of `search_files` take `{a,b}` alternatives, such as `**/*.{ts,tsx}`, a leading `./`, and folder names in brackets, such as Next.js's `app/[id]/`; before, these matched nothing and said nothing, so a rename could miss its other uses.
- Searches leave out hidden files as well as folders, as before, but now say how many when nothing is found, and look in them when the glob names them, as `**/.eslintrc*` or `.github/**` do; `.git` is never searched.
- `move_path` can change only the case of a name, as `button.tsx` to `Button.tsx`, on macOS and Windows, where the new name used to count as an existing file.
- `apply_patch` no longer places an edit by `read_file` line numbers that an earlier edit in the same batch has moved; it asks for more context instead. If a file cannot be written, the files already written are put back, so a batch is all or nothing. One file named in two spellings of its case is edited once.
- `read_file` stops a page of long lines at 64 KiB and goes on from there, instead of refusing it; it says `line_endings: "crlf"` for files with Windows line endings, and `write_file` takes `line_endings: "lf"` to change them, where it used to keep CRLF whatever was written.
- A remote MCP server that forgets its session, after a restart or a redeploy or when it ends idle sessions, gets a new one and the call is sent again, whether it answers with 404, as the protocol says, or with 400, as servers built on the official SDKs do; before, every call failed until Janus restarted. Notifications are sent in order, so a server no longer refuses the tool list for arriving before Janus said it was ready.
- An MCP server that stops during a request, such as a program that crashed or a connection a proxy closed while idle, is started again by its next call instead of failing the rest of the request.
- Turning an MCP server off, removing it or changing its configuration stops its program at once, even while another chat still holds its tools; before, a browser server could keep running beside its replacement.
- An MCP server program that prints a log line in another code page than UTF-8, as Python does on Chinese Windows, no longer loses its connection.
- An MCP server that offers prompts or resources but no tools is ready with none, rather than failing and being retried every minute.
- MCP configurations pasted from other clients keep `"cwd"`, where a local program starts, and fill in `${VAR}`, `${env:VAR}`, `${VAR:-default}` and `${workspaceFolder}` as the server starts, from the environment the login shell sets up too, so a token can stay out of the settings; a VS Code `${input:…}` placeholder says to put in the actual value.
- Claude calling a tool that takes no parameters, such as `list_processes` or many MCP tools, no longer fails the turn as an incomplete tool call: Claude streams no arguments for it, which now count as `{}`.
- Claude models that think adaptively (Opus 4.6 and later, Sonnet 5, Haiku 5.5) get up to 32,000 output tokens when no limit is set, as thinking counts toward it; a long think no longer cuts off the reply and its tool calls at 8,192.
- A round that only called tools, replayed to Claude or Gemini without their own blocks, as after switching models or services, no longer sends an empty text block, which they refuse.
- Parallel Gemini calls to the same function each get their own answer; the second no longer answers to the first call's id.
- Tool calls Gemini or Ollama give no id get one no other round has, so a conversation later replayed to Claude does not repeat ids.
- xAI's Grok reasoning models are asked for their reasoning as encrypted content, as with OpenAI, so it goes back with the tool rounds that follow it.
- A refusal sent beside empty content, as some Chat Completions services do, shows instead of an empty reply.
- A Responses stream's `error` event in its documented form shows its message, and an overloaded server is retried, instead of "the connection ended early".
- Pictures attached to a message that a service would refuse as they are, over 3 MiB or 8,000 pixels a side, are kept scaled down; others stay as they were.
- In workspace chats, a picture or PDF on the request no longer counts as the text of its data when the frame is sized, which folded every earlier round of the request at once; pictures the model viewed count the same in folding as in the size check.
- In workspace chats, a saved prompt sent with nothing typed beside it keeps its place in later requests, with its reply and tool results.
- On small windows, when the request, the recent exchanges and the index take more than half the frame, folding leaves the rounds half of the room left instead of folding all of them at once.
- Pictures in chats no longer stay in memory for the rest of the run: one not drawn for 30 seconds is released and loads again, in the room it had, when it comes back into view. egui keeps every decoded picture at full size, even behind a small attachment thumbnail, so going through chats with photos or screenshots could take gigabytes.
- An API address that answers with a web page, such as a website, a sign-in page or a gateway's start page, is now reported as such, with the page's title and a hint to check the address, instead of looking like a dropped connection and being retried; listing models and testing the connection say the same.
- A 404 from an address with no version in its path, as when `/v1` was left off an OpenAI-compatible base URL, says that it usually ends in `/v1`.
- Thinking a model writes at the start of its reply between `<think>` and `</think>`, as MiniMax does and as Qwen, DeepSeek-R1 or GLM do when served without a reasoning parser, shows as thinking instead of as part of the reply; within a task it goes back with the reply to the same model, as these services ask, and to no other. A reply that only closes the tag, because the chat template opened it (Qwen3's thinking models, QwQ, DeepSeek-R1 served without a reasoning parser), is split the same way when it ends, when the tag starts or ends a line, even if nothing follows it; a closing tag in a sentence or code, or after thinking the service sent apart, stays in the reply.
- A certificate the system does not trust, as behind a company proxy that inspects HTTPS, now points to the setting for extra trusted root certificates.
- A request with pictures that the service refuses, sent to a model not known to take images, says the model may not take image input and suggests another model or removing the pictures; the services' own messages seldom say so, and OpenRouter answers with a 404. When the model catalog says the chosen model does not take images, the field says so under the attached pictures before sending.
- A code block over about 100 KB in a reply shows without highlighting, instead of holding up the window for seconds when it is first drawn (a 2 MB block took about 5 s).
- A long code block streaming into a reply is highlighted in parts, so the parts already complete are not highlighted again with every piece of text: streaming a 100 KB block now takes about 3 s of drawing in all instead of 17 s, and no frame more than about 30 ms instead of 140 ms. The finished reply is highlighted whole.
- A reply nested thousands of levels deep (quotes, lists or emphasis) no longer overflows the stack and aborts Janus, again each time the chat holding it is opened; past 32 levels its text is shown as plain lines.
- MCP tools in chats without a workspace: a model that refuses tools is answered without them, and Janus remembers this for that model; the system message no longer tells the model that no tools are connected when they are; when a request outgrows the context window, older history goes first, then older tool results, and the newest result is shortened rather than left out; empty replies between tool rounds are no longer sent again.
- Pictures from MCP tools: a failed call no longer promises a picture; base64 with line breaks, a `data:` prefix, missing padding or the URL-safe alphabet is read; a picture over 20 MiB is refused before it is decoded, and decoding no longer holds up other requests; a picture already sent is described as such when the chat continues.
- An MCP server's tool switches wait while its JSON has unapplied edits, which a switch used to throw away.
- A picture a model drew that is over 10 MB, or is not the type the service called it, is still shown but no longer goes back with later messages, where it stopped the chat from sending; pictures are named for what their bytes are, and an archive of exactly 65,535 files imports.
- Reading a PDF, Word, Excel or PowerPoint file stops a little past its text limit, so a small crafted file can no longer fill memory or run for minutes: shared strings repeated in every cell, long runs of `&`, font width and ToUnicode tables, forms that draw themselves, and pages sharing one large stream are all bounded; forms and fonts are read once per document.
- An object saved again in a later part of a PDF replaces the earlier copy; letters with accents named in a font's encoding (`eacute`, `Udieresis`) come out; Word text boxes are read once, not twice.
- Restoring a backup with Word, Excel or PowerPoint attachments works again; Claude exports keep the text of attached PDFs and Word files as text files, and text too long for a file stays in the message; ChatGPT voice chats keep what was said; an export's ZIP file imports however large it is, ZIP64 included, since only its conversations.json is read, and a conversations.json over 256 MB says so.
- Text in Windows-1252, as Western European versions of Windows save it, is read as such instead of as GBK; text starting like a picture format ("P2P", "BMW") is still text.
- A PDF's text sent to services that cannot read PDFs no longer changes when another PDF is added to the chat, and a PDF further back that cannot be read goes as a note instead of stopping the chat; encrypted PDFs say how to make a readable copy.
- `read_file` reads a long PDF or Office file in parts without taking its text out again for each part.
- Pictures `view_image` sends are made small enough for providers' size limits: opaque ones go as 8-bit JPEG, and large ones are scaled down further until they fit.
- With more pictures viewed than a request carries, the newest ones are sent, and the model is told how many earlier ones were left out.
- Pages read for a message or a web search no longer follow redirects to this computer or the local network, and search results pointing there are skipped.
- A search query written from a follow-up knows today's date.
- Checking for updates from Settings → About while the check on start is still running shows its result there.
- A single line break in a reply starts a new line, so poems and addresses keep their shape and two lines of Chinese no longer run together with a space.
- `AGENTS.md` and skill files that link with an absolute path to a file in their own folder load again.
- Command snapshots start over by themselves when Git's index can no longer be updated (a stopped Git, a file that became a folder, an unreadable file), instead of stopping for a day; they keep to Janus's own Git settings and are readable only by the user.
- A chat titled from a multi-line first message no longer carries its line breaks or runs of spaces.
- Remote images in replies load only when clicked; links open only for web and mail addresses.
- Commands and file tools can no longer change `.git` configuration or hooks, and git settings planted by commands are disabled.
- `AGENTS.md` files and skill files are read through their own folder, so a link swapped in after the check cannot lead outside it.
- An unreadable database can be set aside from the notice bar instead of silently stopping saves.
- Escape stops only a running request, not an idle chat's background processes.
- CRLF files can be edited; GBK and UTF-16 files are reported instead of failing.
- Code fenced as `rust`, `python`, `javascript`, `bash` and other common names is highlighted.
- Commands run with older Bubblewrap versions on Linux.
- MCP servers are told when a tool call is stopped or times out.
- The window size is remembered on Wayland, under keyboard zoom and after minimizing.
- Two crashes in the same millisecond keep both reports.

### Release

- Releases ship the licenses of every bundled crate and SHA-256 checksums.
- Windows releases add a `.zip` beside the `.msi` that runs without installing; it keeps its data in `%LOCALAPPDATA%\Janus`, as the installed app does.
- Linux releases add a portable `.tar.gz` beside the `.deb`, for distributions without dpkg: its `install.sh` installs Janus for the current user under `~/.local`, with its icon and app menu entry, and `--uninstall` removes it.
- Saved data moves to version 9 (pinned chats, suggested titles and chat instructions) on first start. Earlier versions of Janus then refuse to open it and leave it unchanged.

## 1.0.2

See the [release page](https://github.com/1in0511/janus-ai/releases/tag/v1.0.2).
