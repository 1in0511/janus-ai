<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icons/sign-dark.svg">
    <img src="assets/icons/sign.svg" alt="Janus" width="160">
  </picture>
</p>

<h1 align="center">Janus</h1>

<p align="center">采用重建帧上下文架构的桌面 Agent：上下文有界，历史无损，无需压缩。</p>

<p align="center"><a href="README.md">English</a> · <b>简体中文</b> · <a href="README.ja.md">日本語</a></p>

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
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/zh-dark.png">
    <img src="assets/screenshots/zh-light.png" alt="Janus 在工作区里修复一个 bug：请求、工具调用、改动的文件和回复" width="880">
  </picture>
</p>

## 特点

- **每次重建，而非不断追加**：在工作区对话中，模型看到的不是越来越长的对话记录，而是每次调用前重新组装的有界帧：当前请求、最近两轮往来、早期请求索引和本次的工具轮次。
- **不压缩，不丢弃**：早期的请求、回复和工具结果都原文保存在本地。帧装不下时，只把最早的轮次折叠成一行标签，不用摘要替代原文。
- **一个 `recall` 取回一切**：按引用（`tool:N`、`request:N`、`request:N/tool:M`）取回原文，或对全部历史逐行搜索，并从任一匹配处接着往下读，比如长构建日志里的那条错误。
- **只说一次的规则一直有效**：早期请求以接近原文的形式留在索引里；索引装满时，通常交代规则的最初几条请求和最新的请求一起保留。
- **缓存友好**：一次请求内折叠点只进不退，前缀保持稳定，配合按对话区分的缓存键连续命中。
- **进度实时可见**：模型说的话边生成边显示，穿插在它引出的工具步骤之间，请求失败也不会丢失。输入框会显示上一次调用用掉了模型上下文的多少。
- **普通对话同样可用**：没有工作区时，装得下就发送完整历史；超出模型上下文后，发送第一轮和最新的几轮，并告诉模型中间省略了多少条消息。
- **撤销回复的文件改动**：一条回复写入、编辑、移动或删除的文件，可以在这条回复上一键恢复；装有 Git 时，shell 命令改动的文本文件也包括在内（[说明](#日常使用)）。右键改动过的文件或对话的文件夹，可以在 VS Code、Cursor、Windsurf、Zed 或 Sublime Text 中打开；回复里提到的文件（如 `src/main.rs:42`）点一下就会在编辑器中打开并跳到那一行。
- **每条回复的用量和费用**：回复下方的模型名旁边显示这条回复用了多少 tokens，并按 models.dev 公布的价格估算费用，缓存命中单独计价；还显示回复时间，指向它可以看到用时。设置 → 数据里可以按月、按模型查看累计用量。
- **各家模型服务都能用**：内置 OpenAI、Anthropic、Gemini、DeepSeek、通义千问、Kimi、智谱 GLM（含 Z.ai）、MiniMax、豆包、腾讯云 TokenHub（混元）、百度千帆（文心）、阶跃星辰、xAI、Mistral、Groq、Together、Fireworks、NVIDIA NIM、OpenRouter、Hugging Face、硅基流动、魔搭 ModelScope 的预设，本地模型可通过 Ollama、LM Studio、llama.cpp、vLLM 或 SGLang 接入（[做法](#本地模型)）；任何兼容其中一种协议的网关也都可以用，包括 Azure OpenAI。每个服务都可以加自己的请求头和模型列表里没有的模型，多个服务可以同时保存。
- **对小模型和本地模型更宽容**：小模型或自建服务器写错的工具调用，只要意思明确，就按本意执行：工具名带了命名空间或用了其他编程 agent 的名字（`functions.read_file`、`Bash`），参数用了其他 agent 的名字（`file_path`、`old_string`），数字写成了文本，JSON 里有未转义的换行或多余的逗号，补丁写成了文本。意思不明确的错误会告诉模型该怎么做，例如同名文件在哪里。Ollama 和 LM Studio 会告诉 Janus 哪些模型能调用工具、能看图片，LM Studio 还会告诉加载时的上下文长度，Ollama 则告诉训练时的上下文长度，llama.cpp 的服务器也会告诉 Janus 它启动时设定的上下文长度；Ollama 和 LM Studio 0.4.8+ 还会说明哪些模型会思考、能怎样设置，每个模型只提供它能用的思考设置。
- **MCP 工具**：对话（有没有工作区都可以）可以使用本地或远程 MCP 服务器提供的工具，配置格式与其他客户端文档里的 `mcpServers` JSON 相同，也可以从常用服务器列表中一键添加。用不到的工具可以逐个关闭，不再占用请求的上下文；工具返回的图片（例如浏览器截图）会交给能看图片的模型。
- **查看图片**：模型支持图片输入时，工作区对话可以查看工作区里的图片，比如脚本画出的图表或截图，并按模型需要缩小后发送。
- **搜索和读取网页**：工作区对话可以搜索网页（DuckDuckGo 或 Bing，无需密钥），把网页、PDF 和 Office 文件读成文本；其他对话会随消息发送其中链接的前三个网页，打开地球图标还会联网搜索。

## 安装与构建

macOS、Windows、Linux 安装包见 [Releases](https://github.com/1in0511/janus-ai/releases/latest)。Windows 上的 `.zip` 是免安装版，解压后直接运行 `janus.exe`。Fedora、Arch 等没有 dpkg 的 Linux 发行版，解压 `.tar.gz` 后运行 `./install.sh`，会为当前用户安装到 `~/.local`（`./install.sh --uninstall` 卸载），并列出还缺的库：Janus 需要 GTK 3 和 WebKitGTK 4.1（Fedora 上是 `gtk3` 和 `webkit2gtk4.1`，Arch 上是 `gtk3` 和 `webkit2gtk-4.1`），提示框需要 `zenity`。Janus 启动时会向 GitHub 查询一次最新发行版，有新版本时提示；除此之外不发送任何内容，可在 设置 → 关于 中关闭。

安装包暂未使用付费开发者证书签名，所以第一次启动时系统会拦一下。macOS 上如果打不开，到 系统设置 → 隐私与安全性，在“安全性”一栏点“仍要打开”（或运行一次 `xattr -dr com.apple.quarantine /Applications/Janus.app`）。Windows 上如果 SmartScreen 提示“已保护你的电脑”，点“更多信息”，再点“仍要运行”。

1.0.2 之后的版本在 `SHA256SUMS` 中列出每个文件的 SHA-256 校验值；要核对下载的文件，把它与 macOS 上 `shasum -a 256 <文件>`、Linux 上 `sha256sum <文件>` 或 Windows 上 `certutil -hashfile <文件> SHA256` 的输出比较即可。

从源码运行（需要 Rust 1.88+；Linux 上先安装 [CONTRIBUTING.md](CONTRIBUTING.md) 列出的 GTK 和 WebKit 开发包）：

```sh
cargo run --locked --bin janus
```

打包安装包（macOS `.dmg`、Windows `.msi`、Linux `.deb`，另附 Windows 免安装的 `.zip` 和 Linux 便携的 `.tar.gz`）：

```sh
cargo build --locked --release --bins -p janus
python3 script/package_desktop.py
```

打包需要 Python 3；Windows 上还需要 WiX Toolset 3（`candle.exe` 和 `light.exe` 在 `PATH` 上，`choco install wixtoolset --version 3.14.1` 会装好；找不到 `python3` 时用 `py` 运行脚本），Linux 上需要 `dpkg-dev`。

开发时请用 `JANUS_DATA_DIR` 指定单独的数据目录，避免改动正在使用的数据：

```sh
JANUS_DATA_DIR=/tmp/janus-dev cargo run --locked --bin janus
```

## 使用

### 快速上手

1. 在开始页点选服务商（其余的在“全部服务…”里），粘贴它的 API Key（“获取 API Key”会打开服务商的页面）。“测试连接”会告诉你能不能用；以后在“设置 → 模型服务”里修改。Key 已经放在服务商常用的环境变量里（如 `OPENAI_API_KEY`、`ANTHROPIC_API_KEY`、`DEEPSEEK_API_KEY`）时，Key 栏留空即可使用，且只发往服务商自己的地址；开始页会提供一键使用。本机正在运行 Ollama 或 LM Studio 时，开始页上的“使用本机 Ollama”（或 LM Studio）点一下就能接入。
2. 在输入框里选择模型，发送消息，这就是普通对话。
3. 要处理某个项目，点输入框旁的工作区按钮（“选择工作区”），选择项目文件夹。模型随后会读取、搜索和修改其中的文件并运行命令，详见下文的[工作区命令](#工作区命令)。

**还没有 API Key？** 不少服务可以免费开始用，只是有调用频率限制，额度也时常调整：Google AI Studio 的 Gemini、Groq、Mistral 的 Experiment 计划、OpenRouter 上带 `:free` 的模型、NVIDIA NIM、魔搭 ModelScope 每天的免费调用，以及硅基流动的免费模型。也可以用 Ollama 或 LM Studio 在本机运行模型。在工作区里读写文件需要能调用工具的模型；不能调用工具的模型会像普通对话一样直接回答。

### 本地模型

在自己电脑或局域网上运行的模型，和其他模型服务一样使用。工作区对话需要能调用工具的模型，服务端要把它的工具调用解析成工具调用，上下文至少 16K token；32K 更从容，窗口更小时 Janus 会只发送工具说明的第一句。还没有配置服务时，开始页会提示正在运行的本地服务；之后再添加，用 Ollama 预设，或用 OpenAI 预设填上服务地址：LM Studio 是 `http://localhost:1234/v1`，llama.cpp 是 `http://localhost:8080/v1`。服务里还没有模型时，测试连接会直接说明：先下载一个，比如 `ollama pull qwen3`，或在 LM Studio 里下载并加载。

- **Ollama**：在开始页点“使用本机 Ollama”，或选择 Ollama 预设。能调用工具的模型排在前面，只有 Ollama 说会思考的模型才有思考设置。Janus 让 Ollama 以 32K token 的上下文运行模型（模型训练时的上下文更短则用它）；服务“高级连接”里的“备用窗口 token”可以修改，越大越占内存。
- **LM Studio**：在开始页点“使用本机 LM Studio”。加载模型时把上下文长度设为 16K 以上，Janus 会读取这个长度；LM Studio 0.4.8 及以上还会说明每个模型能怎样设置思考。
- **llama.cpp**：开始页的“使用本机 llama.cpp”会找到 8080 端口上的 `llama-server`，例如用 `llama-server -m model.gguf -c 32768 --jinja` 启动；Janus 会读取它启动时设定的上下文长度。
- **vLLM 和 SGLang**：在本机默认端口运行时，开始页会提供“使用本机 vLLM”或“使用本机 SGLang”；在其他电脑上时，选择 OpenAI 预设，地址填 `http://<主机>:8000/v1`（vLLM）或 `http://<主机>:30000/v1`（SGLang），启动时带上与模型相符的工具调用解析器，例如 `vllm serve Qwen/Qwen3-8B --enable-auto-tool-choice --tool-call-parser hermes --reasoning-parser qwen3`，或 `python -m sglang.launch_server --model-path Qwen/Qwen3-8B --tool-call-parser qwen25`（Qwen3-Coder 在两者上都用 `qwen3_coder`）。Janus 会读取它们提供的上下文长度，并通过聊天模板开关 Qwen3 的思考。

### 日常使用

- **语言和外观**：界面支持简体中文和英文，默认跟随系统语言，可在“设置 → 通用”中切换。浅色和深色外观同样默认跟随系统，也可以在那里固定。Cmd 加 + 或 −（Windows 和 Linux 上是 Ctrl）放大或缩小整个界面，Cmd 0 恢复，下次启动保持这个大小。
- **对话**：Cmd+K（Ctrl+K）搜索全部对话，Ctrl+Tab 和 Ctrl+Shift+Tab 按侧栏顺序切换到下一个或上一个对话；Cmd+F（Ctrl+F）在当前对话中查找文字，并逐条跳到包含它的消息。右键对话可以置顶，也可以复制或导出为 Markdown，或导出为网页，在浏览器里看、打印或发给别人；按住 Cmd（Ctrl）或 Shift 点击可以选中多个对话一起删除。对话列表可以按时间分组，也可以按各自的文件夹分组（右键分组标题，或在“设置 → 通用”中切换），右键文件夹标题可以在该文件夹新建对话。新对话在第一条回复后由模型起一个简短的标题。
- **分支和换模型**：回复下方的分支按钮会从那里开一个新对话继续，换个方向尝试不必删掉原来的内容。旁边的模型名可以换一个模型重新生成这条回复；没有工作区的对话里，对最后一条消息之前写过的回复会保留下来，用回复旁的箭头切换（最多十个）。
- **指令和快捷指令**：工作区旁的星形按钮可以给单个对话设定专属指令，比如扮演某个角色，也可以直接沿用其他对话的指令。在“设置 → 通用”里保存的快捷指令，在输入框里输入 / 就能选用。工作区对话会把仓库顶层文件夹往下各层的 `AGENTS.md` 作为项目规则读入；某个文件夹没有 `AGENTS.md` 时，读它的 `CLAUDE.md`。
- **工作区对话**：点工作区按钮会列出其他对话最近用过的文件夹，不用再打开选择窗口。在侧栏右键一个工作区对话，或在其中按 Cmd+Shift+N（Ctrl+Shift+N），可以在同一文件夹新建对话。在终端运行 `janus ~/project`，会以该文件夹开一个工作区对话；Janus 已经在运行时，就在运行中的窗口里打开（macOS 上程序是 `/Applications/Janus.app/Contents/MacOS/Janus`，Windows 上是安装文件夹里的 `janus.exe`）。工作区对话里输入 @ 和文件名的一部分，可以把工作区文件的路径写进消息。输入框旁的眼睛按钮可以把工作区对话设为只读：模型只读取、搜索和查资料，不修改文件、不运行命令、不使用 MCP 工具，改为说明它会怎么改。
- **撤销**：一条回复写入、编辑、移动或删除的文件，可以在这条回复上一键恢复，从最新的改动开始撤销。除了文件工具的改动，装有 Git 时，shell 命令改动的文本文件也会记录下来：Janus 在工作区之外为每条命令前后各拍一次快照，命令的步骤里也能看到这些改动。之后又被修改过的文件保留原样，后续请求会被告知。文件工具删除的二进制文件和超过 1 MiB 的文件会先复制到 Janus 自己的文件夹（每个最多 256 MiB，`node_modules`、`target` 这类依赖、构建或缓存文件夹里的不复制），保留 7 天，总共最多 2 GiB（设置 → 数据 → 打开已删除的文件）；命令删除或改动的二进制文件，不超过 1 MiB 的也会从命令前的快照复制到那里，更大的不在记录之内；命令新建的文件会列出来，但撤销时保留，因为快照分不清它们是不是原本就在快照看不到的地方。命令的改动是它前后的差别，所以命令运行期间你对这些文件的修改也会一起还原；撤销前的确认会说明这一点和哪些改动无法还原，同一工作区里还有对话在运行时会等它结束。
- **网页**：工作区对话用 DuckDuckGo 搜索网页，连不上时自动改用 Bing；读取网页时转成文本，保留标题、列表、代码和链接，去掉菜单和脚本，PDF 和 Office 文件则读出其中的文字；长页面分段读取。没有工作区的对话里，消息中的前三个链接（代码之外、指向互联网的）会在发送时读取，网页内容随消息一起发给模型，任何模型都能用；打开地球图标的“联网搜索”后，还会先按消息搜索网页，把搜索结果和排名靠前的网页一起发送；追问时，模型会先结合上文把它改写成搜索词。不想等时，按 Esc 或点读取提示旁的“停止”，消息就不带这些网页发送。
- **回复中发送**：回复进行中按 Enter 会打断回复、立即发送新消息；点旁边的时钟按钮（或按 Tab）则等这次回复结束后再自动发送。
- **模型服务**：首次启动时如果本机正在运行 Ollama、LM Studio、llama.cpp 的服务器、vLLM 或 SGLang，点一下就能接入。服务的“高级连接”里可以填写请求参数（JSON 对象，如 `{"temperature": 0.7}`），会加进发往这个服务的每个请求；也可以填写请求头，随每个请求发送，供 Cloudflare AI Gateway、Portkey、Helicone 等需要自己请求头的网关使用。服务没有列出的模型（如 Azure OpenAI 的部署名、网关的别名）可以写在同一处的“自定义模型”里；Azure OpenAI 选 OpenAI 预设，填资源的密钥、地址 `https://<资源名>.openai.azure.com/openai/v1`，再把部署名写进自定义模型即可。
- **模型画的图**：能画图的模型（如 Gemini）画出的图片会显示在回复里，并保存在数据目录的 `images/` 下；右键图片可以另存一份。下一条消息会把这些图片带回给模型，所以可以接着让它改图。
- **附件**：消息可以附带图片、PDF、文本文件，Word、Excel、PowerPoint 文件（包括旧版 `.doc`、`.xls`、`.ppt`），LibreOffice 的 OpenDocument 文件、EPUB 电子书、RTF 文件以及邮件（`.eml` 和 Outlook 的 `.msg`，连同附件里的文字）、ZIP、tar、gzip 压缩包（文件列表以及其中能读取的文件的文字）和 Jupyter 笔记本（不含图片数据）（转成文字保存，任何模型都能读；工作区对话也能用 `read_file` 读取）；服务不能直接读取 PDF 时（如 DeepSeek、Ollama、LM Studio 等 Chat Completions 服务），或 PDF 太长（超过 100 页，或按页计算会占去模型上下文窗口的四分之三以上），Janus 会按页取出 PDF 里的文字代为发送，只限制了复制或打印的加密 PDF 也可以。在输入框里粘贴很长的文字（比如日志）时，会作为文本文件附带，输入框不会因此变卡；点击附件可以查看它，或查看模型收到的文字。GBK、Big5、Shift-JIS、EUC-KR 编码的文本文件（如中日韩版 Excel 保存的 CSV）会按各自的编码读取。
- **回复显示**：回复支持 Markdown 表格、脚注和任务列表；用 `$…$`、`$$…$$`、`\(…\)` 或 `\[…\]` 写的公式会排版成数学公式；代码有语法高亮，HTML 和 SVG 可以就地预览或在浏览器中打开，Mermaid 图可以在浏览器中画出来。复制的回复粘贴到文档、邮件和聊天软件里时保留格式，粘贴到编辑器、终端这类只收纯文字的地方时是它的 Markdown 原文。

## 工作区命令

模型运行的命令在沙箱里执行：可以读取系统和常用工具链，只能写工作区和命令自己的主目录、缓存目录。命令结束时，它启动的程序也一起结束，自行脱离成守护进程的也不例外；服务器和监视程序放在模型启动的终端里，一直运行到被停止或 Janus 退出。命令能找到登录 shell 的 `PATH` 上的程序（Homebrew、nvm、pyenv、Cargo 等），这些程序所在的文件夹可读，但你的主目录本身和 `.ssh` 这类存放密钥的文件夹始终不可读。提交使用你 git 配置里的姓名和邮箱；shell 配置文件里设置的软件包镜像（`GOPROXY`、`PIP_INDEX_URL`、`HF_ENDPOINT` 等）、`pip.conf`、`.npmrc` 或 Cargo 的 `[source]` 表也会沿用，含密码的除外；命令使用登录 shell 或系统设置里的代理（网络设置里另行指定的除外），并信任那里额外添加的根证书。每个工作区的主目录和缓存保存在用户缓存目录中，装好的工具和下载过的依赖下一条命令还能用。`.git/config` 和 `.git/hooks` 只读。在 macOS 上，命令不能使用剪贴板，也不能启动或控制其他应用，Homebrew 服务放在其 `var` 目录里的数据库和日志也读不到。工作区里其他仓库（嵌套、链接或裸仓库）中新加的、会让 git 运行程序的设置和钩子，比如 `core.fsmonitor`、`pre-commit` 钩子，或钩子管理器（Husky、pre-commit、lefthook）运行的文件，会在每条命令之后、以及命令或后台进程运行期间每隔几秒被注释掉或改名，并告诉模型是哪些。在 Windows 上，WSL 里的命令可以用别的大小写或短文件名写到工作区仓库自己的 config 和 hooks，所以它们也会这样检查。工作区里的其他文件都可写，包括 `AGENTS.md` 和技能目录，这样 `git checkout` 之类的命令才能正常运行；之后的请求会把它们当作指令读取，命令对它们的改动和对其他文件的改动一样，会列在该步骤里。命令默认可以联网；在 设置 → 工作区与工具 中关闭“命令可以联网”后，命令只能访问本机（localhost），模型也会被告知。在 macOS 上，本机运行的代理也在可访问范围内，命令仍可能经由它连到外网；Linux 和 WSL 上的命令有自己独立的回环地址。搜索网页、读取网页工具和 MCP 服务器不受影响。如果想在执行前把关，可以在 设置 → 工作区与工具 → 执行前确认 中选择让命令和 MCP 工具、或者连同文件改动，都先等你确认（所有 MCP 工具都会询问，不论服务器怎么标注）；每次可以允许一次、在本次请求中都允许、在本对话中都允许这个工具（直到退出 Janus、对话换了文件夹或关闭了工具，包括开启只读模式），或者拒绝，被拒绝的调用不会执行。沙箱之外的命令（Windows 上的 PowerShell）只能逐条允许，本机或局域网上的网页也不能在整个对话中都允许。向运行中的进程发送输入，以及读取本机或局域网上的网页（普通请求也可能改动那里的东西），会像命令一样询问；命令关闭时（例如只读模式），这类网页不能读取。关闭命令或命令的网络时，仍在运行的进程会被停止。

- macOS：系统自带（`sandbox-exec`），无需安装。在搭载 Apple 芯片的 Mac 上，命令可通过 Metal 使用 GPU，包括 PyTorch 的 MPS 后端。沙盒允许 MPSGraph 在系统管理的用户临时目录中创建专用子目录，不额外授予文件读写权限。
- Windows：需要 WSL2，并在默认发行版中安装 Bubblewrap（在管理员 PowerShell 中运行 `wsl --install`，重启后在 WSL 终端里运行 `sudo apt install bubblewrap`）；命令里工作区位于 `/workspace`，Windows 上监听 `127.0.0.1` 的代理要通过 Windows 主机的地址访问（WSL 镜像 Windows 网络时除外），所以代理需要允许来自局域网的连接（例如 Clash 的“允许局域网”）。没有 WSL 时，可以在“设置 → 工作区与工具”中改为在 Windows PowerShell 中运行命令：此时没有沙箱，每条命令运行前都会先询问。
- Linux：需要 Bubblewrap（`sudo apt install bubblewrap`）；命令看到的工作区就在它原来的位置，所以在工作区里建的虚拟环境在 Janus 内外都能用。Ubuntu 23.10 起系统用 AppArmor 限制非特权用户命名空间，而 Bubblewrap 需要它；可以只为 `bwrap` 放开：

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

## MCP 服务器

在 设置 → 工作区与工具 → MCP 服务器 中粘贴 `mcpServers` 配置，例如：

```json
{"mcpServers": {"filesystem": {"command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem", "${workspaceFolder}"]}}}
```

也可以展开下方的“添加常用服务器”一键添加：Playwright（操作浏览器）、Context7（库文档）、Memory、GitHub（填入你的令牌）、Notion、Linear 和 Sentry。本地程序填写 `command`、`args`、`env`，`cwd` 是启动目录（相对于工作区）；远程服务器填写 `url`（Streamable HTTP，通常以 `/mcp` 结尾）和 `headers`，例如 `{"Authorization": "Bearer …"}`；都可以用 `"disabled": true` 停用。其中的 `${VAR}`（以及 `${env:VAR}`、`${VAR:-默认值}`）会在服务器启动时用环境变量填上，登录 shell 里设置的也算，令牌因此可以不写进设置；`${workspaceFolder}` 是工作区目录。工作区对话第一次发送请求时，服务器启动；没有写 `cwd` 时，它在 Janus 自己的一个空目录中启动，而不是工作区，以免模型写进工作区的包或 `.npmrc` 顶替它运行；工作区会作为根目录告诉服务器。启动后供该工作区的其他对话共用；从设置中移除或退出 Janus 时停止；没有工作区的对话共用另一个实例，不会把任何工作区作为根目录告诉服务器，服务器只访问配置里写明的目录，`.` 这样的相对路径碰不到你的文件。设置页会显示是否已连接、提供了多少个工具；连接后可以在那里逐个关闭工具，保存为 `"disabledTools"`，服务器不用重启。每个提供给模型的工具都会占用每次请求的上下文，大型服务器可能有几十个工具。它的工具以 `mcp__<服务器>__<工具>` 的名字交给模型，可以和其他工具组一样关闭。工具返回的图片（例如浏览器截图）会在这一轮之后发给能看图片的模型，并像 `view_image` 一样缩小；其他模型会被告知图片没有显示。程序按登录 shell 的 `PATH` 查找。本地服务器以你的身份在命令沙箱之外运行，远程服务器会收到模型发给它的内容，只添加你信任的服务器。需要登录的远程服务器（OAuth，例如 Notion、Linear、Sentry）会在设置页显示“登录”按钮：Janus 向服务器注册自己，在浏览器中打开登录页，把令牌保存在数据目录的 `mcp-auth.json`（只有你能读），过期前自动刷新。也支持旧的 HTTP+SSE 传输：地址以 `/sse` 结尾，或写明 `"type": "sse"`，就按这种方式连接；其他地址的服务器如果不接受新的传输方式，也会改用旧的方式再试。

## 数据位置

对话、设置和 API 密钥保存在本机的 `state.sqlite3`（密钥为明文），附件在同目录的 `attachments/` 下：

- macOS：`~/Library/Application Support/Janus`
- Windows：`%LOCALAPPDATA%\Janus`
- Linux：`$XDG_DATA_HOME/janus`

每天第一次启动时，Janus 会在同目录的 `backups/` 里保存一份 `state.sqlite3` 的副本（含 API 密钥，只有你能读），保留最近三份；附件不在其中。要恢复到某一天，先退出 Janus，再用那份副本替换 `state.sqlite3`。新版本改动数据格式之前，也会把旧版本留下的文件保存在这里（如 `before-upgrade-v6.sqlite3`），用于退回旧版本。

“设置 → 数据”可以把全部对话导出成一个文件，再导入回来（新增，不覆盖现有记录）。也可以导入 ChatGPT 或 Claude 导出的数据（.zip 文件或其中的 conversations.json）：每段对话按最后显示的分支导入为没有工作区的对话，保留文字以及 Claude 已提取文字的附件。这里的“导出设置”会把模型服务（含 API 密钥和请求头）、MCP 服务器、常用提示词和其他设置写进一个只有你能读的文件；在另一台电脑上用“导入设置”读入，确认后替换那里的设置，对话不受影响。

命令的主目录和缓存单独保存在 `~/Library/Caches/Janus`、`%LOCALAPPDATA%\Janus` 或 `$XDG_CACHE_HOME/janus` 下的 `sandbox/` 中，可以随时删除。

如果 Janus 因内部错误退出，会在数据目录的 `crash-reports/` 中保存一份报告（版本、系统和出错位置），并在下次启动时提示。报告不会被自动发送；愿意的话可以在检查过隐私内容后附到 issue 里。

## 网络访问

Janus 会把你的消息、附件，以及工作区对话里的工具结果发给你设置的模型服务。除此之外，它只连接：

- **models.dev**：获取模型的上下文窗口和价格（`https://models.dev/api.json`），在加载模型列表时进行，运行期间最多每天一次。
- **GitHub**：启动时查询一次最新版本。可在 设置 → 关于 中关闭。
- **DuckDuckGo 或 Bing**：发送搜索词，仅在工作区对话里模型搜索网页，或你在无工作区的对话里打开网页搜索（地球按钮）时。模型用 `fetch_url` 读取的网页，以及无工作区对话里消息所链接的网页，从各自的网站获取。在 设置 → 工作区与工具 中可以关闭：工作区工具下的“读取网页”，以及“发送带链接的消息时读取网页”。
- 你添加的 **MCP 服务器**，以及它们登录时跳转的页面。
- 回复里来自网络的**图片**，只在你点击加载后才获取。
- **jsDelivr、unpkg 或 npmmirror**：只在你于浏览器中打开 Mermaid 图时，由那个页面加载 Mermaid 库（固定版本，并按哈希校验）。

模型运行的命令也能联网，除非在 设置 → 工作区与工具 中关闭“命令可以联网”。回复里显示的 HTML 预览不会从网络加载任何内容；在浏览器中打开的 HTML 会加载它引用的脚本和样式。

## 常见问题

- **测试连接返回 HTTP 401 或 403**：Key 不对、已过期，或属于另一个账号或区域。Kimi、通义千问、MiniMax、硅基流动、阶跃星辰、智谱与 Z.ai、豆包的中国大陆和海外 Key 不通用；错误信息会给出另一个区域的地址，“测试连接”也会去试。粘贴时带上的 `Bearer ` 或引号会在保存时去掉。
- **模型列表里没有某个模型**：在该服务的“高级连接 → 自定义模型”里填上它的名字，Azure OpenAI 的部署名、网关的别名也这样填。
- **回复写到一半停下，提示 `finish_reason=length`**：已经到了模型的输出上限。点“继续”接着写；“高级连接”里的“输出 token 上限”可以调高，填 0 时，服务或 Models.dev 知道模型自身上限的就按它来。
- **超出上下文窗口**：Janus 从服务或 Models.dev 读取每个模型的窗口。代理或网关允许的更小时，在“高级连接 → 上下文窗口 → 手动设置”里填写。LM Studio 和 llama.cpp 按加载模型时的上下文长度处理请求，Janus 会从它们那里读取这个长度；它常是 4096 token，不够工作区对话用，请用更长的上下文长度加载模型（`llama-server` 用 `-c 32768`），再重新获取模型列表。
- **在代理后面连不上**：Janus 会读取常用的代理环境变量（如 `HTTPS_PROXY`），从访达或启动器打开时也会读取 shell 配置文件里导出的，再其次是系统的代理设置；都没有时，在“设置 → 模型服务 → 网络代理”里设置。只能使用 HTTP 代理：只设了 SOCKS 代理（如 `all_proxy=socks5://…`）时，请填写同一工具的 HTTP 地址（Clash 的混合端口两者都接受）。
- **证书未通过验证**：公司网络或代理会解密 HTTPS 流量，或自建网关用自己的证书机构时，在“设置 → 模型服务 → 网络代理 → 额外信任的根证书”里选择它的根证书文件（PEM 或 DER）。之后模型请求、网页工具、工作区命令、MCP 服务器和更新检查都会信任它。那里留空时，为 Node、curl 或 Python 设置的环境变量 `NODE_EXTRA_CA_CERTS` 或 `SSL_CERT_FILE` 所指的文件，除工作区命令外都会信任。
- **自己部署的模型把工具调用写成了文本**：模型服务没有把它们转为工具调用。启动服务时打开与模型相符的工具调用解析，如 vLLM 上的 Qwen 用 `--enable-auto-tool-choice --tool-call-parser hermes`，SGLang 用 `--tool-call-parser`，llama.cpp 用 `--jinja`；Janus 的错误提示会写明它看到的格式。
- **Windows 或 Linux 上命令运行失败**：需要 Bubblewrap，Windows 上装在 WSL2 里，见[工作区命令](#工作区命令)；Windows 上也可以在“设置 → 工作区与工具”里改用 PowerShell 运行，但没有沙箱。
- **历史记录损坏或对话不见了**：历史记录读不出来时，窗口底部的提示可以一键换上最近的每日副本。要退回更早的某天，退出 Janus，用[数据目录](#数据位置) `backups/` 里那天的副本替换 `state.sqlite3`。
- **Janus 意外退出**：[数据目录](#数据位置)的 `crash-reports/` 里有一份报告；检查过没有隐私内容后，可以附在 issue 里。

## 参与贡献

构建、测试方法和代码结构见 [CONTRIBUTING.md](CONTRIBUTING.md)。安全问题请按 [SECURITY.md](SECURITY.md) 私下报告。

## 许可

[Apache License 2.0](LICENSE)。第三方组件的许可说明见 [`NOTICE`](NOTICE)。
