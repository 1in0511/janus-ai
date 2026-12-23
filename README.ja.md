<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icons/sign-dark.svg">
    <img src="assets/icons/sign.svg" alt="Janus" width="160">
  </picture>
</p>

<h1 align="center">Janus</h1>

<p align="center">再構築フレーム型コンテキストアーキテクチャを採用したデスクトップ Agent：コンテキストは有界、履歴は無損失、圧縮は不要。</p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <b>日本語</b></p>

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
    <img src="assets/screenshots/en-light.png" alt="ワークスペースでバグを修正する Janus：依頼、ツール呼び出し、変更されたファイル、返答" width="880">
  </picture>
</p>

## 特長

- **追記ではなく毎回再構築**：ワークスペースのある会話では、モデルが見るのは伸び続ける会話記録ではなく、呼び出しのたびに組み立て直される有界のフレームです。現在のリクエスト、直近 2 回のやり取り、過去のリクエストの索引、そしてこのリクエストのツールラウンドで構成されます。
- **圧縮せず、捨てない**：過去のリクエスト、応答、ツール結果はすべて原文のままローカルに保存されます。フレームに収まらないときは、最も古いラウンドを 1 行のラベルに畳むだけで、要約が原文に取って代わることはありません。
- **`recall` ひとつですべてを取得**：参照（`tool:N`、`request:N`、`request:N/tool:M`）で原文を取り出すか、履歴全体を行単位で検索して、長いビルドログのエラーのような一致箇所から続きを読めます。
- **一度伝えたルールは有効なまま**：過去のリクエストはほぼ原文のまま索引に残ります。索引がいっぱいになっても、ルールが伝えられることの多い最初のリクエストは最新のものと一緒に残ります。
- **キャッシュに優しい**：1 つのリクエストの中では折り畳み位置が前にしか進まず、プレフィックスが安定します。会話ごとのキャッシュキーと合わせて、連続するラウンドでプロンプトキャッシュが効きます。
- **進行がその場で見える**：モデルの発言は生成されるそばから、それに続くツールステップの間に表示され、リクエストが失敗しても消えません。入力欄には、直前の呼び出しがモデルのコンテキストをどれだけ使ったかが表示されます。
- **通常の会話でも**：ワークスペースがないときは収まる限り履歴全体を送ります。コンテキストを超えたら最初のやり取りと最新のやり取りを送り、間のメッセージをいくつ省いたかをモデルに伝えます。
- **返信によるファイル変更の取り消し**：返信が書き込み・編集・移動・削除したファイルは、その返信から元に戻せます。Git がインストールされていれば、シェルコマンドが変更したテキストファイルも対象です（[詳細](#日常の使い方)）。変更されたファイルやチャットのフォルダは、右クリックメニューから VS Code、Cursor、Windsurf、Zed、Sublime Text で開けます。返信が挙げたファイル（`src/main.rs:42` など）はクリックでその行を開きます。
- **返信ごとのトークン量と費用**：各返信のモデル名の横に、使ったトークン数と、models.dev の価格に基づく概算費用を表示します。キャッシュ読み取りは別料金で計算します。書かれた時刻も表示し、ポインターを合わせるとかかった時間がわかります。Settings → Data では、月ごと・モデルごとの累計も見られます。
- **どのモデルサービスでも**：OpenAI、Anthropic、Gemini、DeepSeek、Qwen、Kimi、GLM（Zhipu と Z.ai）、MiniMax、Doubao、Tencent TokenHub（Hunyuan）、Baidu Qianfan（ERNIE）、StepFun、xAI、Mistral、Groq、Together、Fireworks、NVIDIA NIM、OpenRouter、Hugging Face、SiliconFlow、ModelScope のプリセットがあり、ローカルモデルは Ollama、LM Studio、llama.cpp、vLLM、SGLang で使えます（[方法](#ローカルモデル)）。いずれかのプロトコルを話すゲートウェイ（Azure OpenAI を含む）も使えます。サービスごとに独自のリクエストヘッダーや一覧にないモデルを設定でき、複数のサービスを並べて保存できます。
- **小さなモデルやローカルモデルにも寛容**：小さなモデルや自前のサーバーが誤ったツール呼び出しは、意図が明らかな範囲で意図どおりに実行します。名前空間付きのツール名や他のコーディングエージェントのツール名（`functions.read_file`、`Bash`）、他のエージェントの引数名（`file_path`、`old_string`）、文字列で書かれた数値、エスケープされていない改行や余分なカンマを含む JSON、テキストで書かれたパッチなどです。意図が明らかでない誤りには、同じ名前のファイルの場所など、どうすればよいかを返します。Ollama と LM Studio からは、どのモデルがツールや画像を扱えるかを、LM Studio からはどのコンテキスト長で読み込まれたかを、Ollama からは学習時のコンテキスト長を、llama.cpp のサーバーからは起動時のコンテキスト長を取得します。Ollama と LM Studio 0.4.8 以降からはどのモデルが思考するか、どう設定できるかも取得し、各モデルが受け付ける思考の設定だけを表示します。
- **MCP ツール**：会話では、ワークスペースの有無にかかわらず、ローカルまたはリモートの MCP サーバーが提供するツールを使えます。設定は他のクライアントのドキュメントと同じ `mcpServers` JSON で、よく使われるサーバーの一覧からワンクリックで追加することもできます。使わないツールは 1 つずつオフにでき、リクエストのコンテキストを使わなくなります。ツールが返した画像（ブラウザのスクリーンショットなど）は、画像を扱えるモデルに渡されます。
- **画像を見る**：画像入力に対応したモデルなら、ワークスペースのある会話でワークスペース内の画像（スクリプトが描いたグラフやスクリーンショットなど）を見られます。モデルに必要な大きさに縮小して送ります。
- **Web を検索して読む**：ワークスペースのある会話では Web を検索し（DuckDuckGo または Bing、キー不要）、ページや PDF、Office ファイルをテキストとして読めます。ほかの会話ではメッセージ内の最初の 3 つのリンク先が一緒に送られ、地球アイコンで Web 検索も加わります。

## インストールとビルド

macOS・Windows・Linux 向けのインストーラーは [Releases](https://github.com/1in0511/janus-ai/releases/latest) にあります。Windows の `.zip` はインストール不要で、展開して `janus.exe` を起動するだけです。Fedora や Arch など dpkg のない Linux ディストリビューションでは、`.tar.gz` を展開して `./install.sh` を実行すると、現在のユーザー向けに `~/.local` へインストールされ（`./install.sh --uninstall` で削除）、足りないライブラリがあれば表示されます。Janus には GTK 3 と WebKitGTK 4.1（Fedora では `gtk3` と `webkit2gtk4.1`、Arch では `gtk3` と `webkit2gtk-4.1`）、メッセージボックスには `zenity` が必要です。Janus は起動時に GitHub へ最新リリースを一度だけ問い合わせ、新しい版があれば知らせます。それ以外は何も送らず、Settings → About でオフにできます。

インストーラーはまだ有料の開発者証明書で署名していないため、初回起動時にシステムが確認を求めます。macOS で開けない場合は、システム設定 → プライバシーとセキュリティ の「セキュリティ」欄で「このまま開く」をクリックしてください（または `xattr -dr com.apple.quarantine /Applications/Janus.app` を一度実行）。Windows で SmartScreen に「PC を保護しました」と表示された場合は、「詳細情報」→「実行」をクリックしてください。

1.0.2 より後のリリースでは、各ファイルの SHA-256 チェックサムを `SHA256SUMS` に載せています。ダウンロードしたファイルを確かめるには、macOS では `shasum -a 256 <ファイル>`、Linux では `sha256sum <ファイル>`、Windows では `certutil -hashfile <ファイル> SHA256` の出力と比べてください。

ソースから実行（Rust 1.88 以上。Linux では先に [CONTRIBUTING.md](CONTRIBUTING.md) にある GTK と WebKit の開発パッケージが必要）：

```sh
cargo run --locked --bin janus
```

インストーラーの作成（macOS `.dmg`、Windows `.msi`、Linux `.deb`。あわせて Windows 用のインストール不要な `.zip` と Linux 用のポータブルな `.tar.gz`）：

```sh
cargo build --locked --release --bins -p janus
python3 script/package_desktop.py
```

パッケージの作成には Python 3 が必要です。Windows では WiX Toolset 3 も必要で（`candle.exe` と `light.exe` が `PATH` にあること。`choco install wixtoolset --version 3.14.1` で入ります。`python3` が見つからない場合は `py` でスクリプトを実行）、Linux では `dpkg-dev` が必要です。

開発中は `JANUS_DATA_DIR` で別のデータディレクトリを指定し、普段使いのデータに触れないようにしてください：

```sh
JANUS_DATA_DIR=/tmp/janus-dev cargo run --locked --bin janus
```

## 使い方

### クイックスタート

1. スタートページでプロバイダーを選び（ほかのものは「All services…」にあります）、API キーを貼り付けます（「Get an API key」でプロバイダーのページが開きます）。「Test connection」で使えるかどうかを確かめられ、あとからは「Settings → Model services」で変更できます。キーがプロバイダーの通常の環境変数（`OPENAI_API_KEY`、`ANTHROPIC_API_KEY`、`DEEPSEEK_API_KEY` など）にすでにあれば、キー欄を空のままにすると使われます。送られるのはプロバイダー自身のアドレスだけで、スタートページからワンクリックで使えます。このコンピューターで Ollama か LM Studio が動いていれば、スタートページの「Use local Ollama」（または LM Studio）でワンクリックで接続できます。
2. 入力欄でモデルを選んでメッセージを送れば、通常のチャットになります。
3. プロジェクトの作業には、入力欄の横のワークスペースボタン（「Select workspace」）を押してフォルダーを選びます。モデルはそのファイルを読み、検索し、編集し、コマンドを実行します。詳しくは下の[ワークスペースのコマンド](#ワークスペースのコマンド)を参照してください。

**API キーをまだ持っていない場合**：いくつかのサービスは無料で始められます（レート制限があり、内容はときどき変わります）。Google AI Studio の Gemini、Groq、Mistral の Experiment プラン、OpenRouter の `:free` モデル、NVIDIA NIM、ModelScope の毎日の無料呼び出し、SiliconFlow の無料モデルです。Ollama や LM Studio でこのコンピューター上でモデルを動かすこともできます。ワークスペースでファイルを扱うにはツールを呼び出せるモデルが必要です。呼び出せないモデルは通常のチャットと同じように答えます。

### ローカルモデル

自分のコンピューターやローカルネットワークで動かすモデルも、ほかのモデルサービスと同じように使えます。ワークスペースのチャットには、ツールを呼び出せるモデル、そのツール呼び出しをツール呼び出しとして返すサーバー設定、16K トークン以上のコンテキストが必要です。32K あれば余裕があり、それより小さいウィンドウでは Janus はツールの説明を最初の一文だけ送ります。サービスが未設定の間は、動いているローカルサーバーをスタートページが提案します。あとから追加するには、Ollama のプリセットか、OpenAI のプリセットにサーバーのアドレスを入れます（LM Studio は `http://localhost:1234/v1`、llama.cpp は `http://localhost:8080/v1`）。モデルがまだないサーバーは接続テストでそう伝えます。先に `ollama pull qwen3` などで取得するか、LM Studio でダウンロードして読み込んでください。

- **Ollama**：スタートページの「Use local Ollama」、または Ollama プリセットを選びます。ツールを呼び出せるモデルが先に並び、Ollama が思考すると示すモデルにだけ思考の設定が表示されます。Janus は各モデルを 32K トークンのコンテキストで動かすよう Ollama に指定します（学習時のコンテキストがそれより短ければそちら）。サービスの「Advanced connection」の「Fallback window tokens」で変更でき、大きいほどメモリを使います。
- **LM Studio**：スタートページの「Use local LM Studio」を押します。モデルは 16K 以上のコンテキスト長で読み込んでください。Janus はその長さを読み取ります。LM Studio 0.4.8 以降は各モデルの思考の設定方法も示します。
- **llama.cpp**：スタートページの「Use local llama.cpp」がポート 8080 の `llama-server` を見つけます。たとえば `llama-server -m model.gguf -c 32768 --jinja` で起動します。Janus は起動時のコンテキスト長を読み取ります。
- **vLLM と SGLang**：このコンピューターの標準ポートで動いていれば、スタートページの「Use local vLLM」または「Use local SGLang」で設定できます。別のコンピューターの場合は OpenAI プリセットを選び、アドレスを `http://<ホスト>:8000/v1`（vLLM）または `http://<ホスト>:30000/v1`（SGLang）にします。モデルに合ったツール呼び出しパーサーを付けて起動してください。たとえば `vllm serve Qwen/Qwen3-8B --enable-auto-tool-choice --tool-call-parser hermes --reasoning-parser qwen3`、または `python -m sglang.launch_server --model-path Qwen/Qwen3-8B --tool-call-parser qwen25` です（Qwen3-Coder はどちらでも `qwen3_coder`）。Janus はサーバーのコンテキスト長を読み取り、Qwen3 の思考をチャットテンプレート経由で切り替えます。

### 日常の使い方

- **言語と外観**：インターフェースは英語と簡体字中国語に対応し、システムの言語に従います（それ以外の言語では英語）。「Settings → General」で切り替えられます。ライト／ダークの配色もシステムに従い、同じ場所で固定できます。Cmd と + または −（Windows と Linux では Ctrl）で画面全体を拡大・縮小でき、Cmd 0 で元に戻ります。次回の起動でもその大きさのままです。
- **チャット**：Cmd+K（Ctrl+K）で全チャットを検索し、Ctrl+Tab と Ctrl+Shift+Tab でサイドバーの順に次・前のチャットへ移り、Cmd+F（Ctrl+F）で開いているチャット内の文字を探して、それを含むメッセージへ順に移動できます。チャットを右クリックすると、上部に固定したり、Markdown としてコピー・保存したり、ブラウザで読む、印刷する、人に送るための Web ページとして保存したりできます。Cmd（Ctrl）または Shift を押しながらクリックすると、複数のチャットを選んでまとめて削除できます。一覧は日付ごと、またはチャットが作業するフォルダごとに分けられ（見出しを右クリックするか、設定 → 一般で切り替え）、フォルダの見出しからそのフォルダで新しいチャットを始められます。新しいチャットには、最初の返信のあとでモデルが短いタイトルを付けます。
- **分岐と別のモデル**：返信の下の分岐ボタンを押すと、その時点から新しいチャットで続けられるため、別の方向を試しても元の会話は消えません。その横のモデル名から、別のモデルで返信を生成し直せます。ワークスペースのないチャットでは、最後のメッセージへの以前の返信も残り、返信の横の矢印で切り替えられます（最大 10 件）。
- **指示とプロンプト**：ワークスペースの横にある星のボタンで、そのチャットだけの指示（演じる役割など）を設定できます。他のチャットの指示をそのまま使うこともできます。「Settings → General」に保存したプロンプトは、入力欄で / を打つと選べます。ワークスペースでは、リポジトリの最上位フォルダーから下の各階層の `AGENTS.md` をプロジェクトのルールとして読みます。`AGENTS.md` がないフォルダーでは `CLAUDE.md` を読みます。
- **ワークスペースのチャット**：ワークスペースのボタンは他のチャットで最近使ったフォルダーを一覧し、ダイアログを開かずに選べます。サイドバーでワークスペースのチャットを右クリックするか、そのチャットで Cmd+Shift+N（Ctrl+Shift+N）を押すと、同じフォルダーで新しいチャットを始められます。ターミナルで `janus ~/project` を実行すると、そのフォルダーでワークスペースのチャットを開きます。Janus がすでに動いていれば、そのウィンドウで開きます（macOS ではプログラムは `/Applications/Janus.app/Contents/MacOS/Janus`、Windows ではインストール先フォルダーの `janus.exe` です）。ワークスペースのある会話では、@ とファイル名の一部を打つと、ワークスペースのファイルのパスをメッセージに書き込めます。入力欄の横にある目のボタンでワークスペースのチャットを読み取り専用にでき、モデルはファイルの読み取り・検索・調べものだけを行い、ファイルの変更、コマンドの実行、MCP ツールの使用はせず、代わりに行う変更を説明します。
- **取り消し**：返信が書き込み・編集・移動・削除したファイルは、その返信から新しい変更順に元に戻せます。ファイルツールの変更に加え、Git がインストールされていれば、シェルコマンドが変更したテキストファイルも記録されます。Janus はワークスペースの外で各コマンドの前後にスナップショットを取り、コマンドのステップにもその変更が表示されます。その後に変更されたファイルはそのまま残し、以降のリクエストにも伝えます。ファイルツールが削除したバイナリファイルと 1 MiB を超えるファイルは、先に Janus 専用のフォルダーへコピーされ（1 つ 256 MiB まで。`node_modules` や `target` など依存関係・ビルド・キャッシュのフォルダー内のものはコピーしません）、7 日間、合計 2 GiB まで保管されます（Settings → Data → Open deleted files）。コマンドが削除・変更した 1 MiB 以下のバイナリファイルも、コマンド前のスナップショットからそこへコピーされます。それより大きいファイルは記録されません。コマンドが新しく作ったファイルは一覧に出しますが、取り消しでは残します。スナップショットからは、もともと見えない場所にあったファイルと区別できないためです。コマンドの変更は実行前後の差分なので、実行中にあなたが行った編集も一緒に戻ります。取り消しの確認ではそのことと戻せない変更を伝え、同じワークスペースで別のチャットが動いている間は待ちます。
- **Web**：ワークスペースのある会話では、DuckDuckGo（つながらない場合は Bing）で Web を検索でき、Web ページを読みやすいテキストとして（PDF や Office ファイルはその文字として）取得できます。見出し・リスト・コード・リンクは残し、メニューやスクリプトは除きます。長いページは分割して読みます。ワークスペースのない会話では、メッセージ内の最初の 3 つのリンク先（コードの外にある、インターネット上のもの）が送信時に読み込まれ、テキストとして一緒に送られるので、どのモデルでも内容を使えます。地球アイコンの「Web 検索」をオンにすると、メッセージで Web を検索し、結果と上位のページも一緒に送ります。続けての質問では、モデルが会話をふまえて検索語に書き直してから検索します。待ちたくないときは Esc か、読み込み中の表示の横にある「Stop」で待つのをやめ、メッセージはページなしで送られます。
- **返信中の送信**：返信の生成中に Enter を押すと返信を止めてすぐ送信し、隣の時計ボタン（または Tab）なら返信が終わるのを待ってから自動で送信します。
- **モデルサービス**：初回起動時にこのコンピューターで Ollama、LM Studio、llama.cpp のサーバー、vLLM、SGLang のいずれかが動いていれば、ワンクリックで接続できます。サービスの「Advanced connection」でリクエストパラメーター（`{"temperature": 0.7}` のような JSON オブジェクト）を設定すると、そのサービスへのすべてのリクエストに加わります。同じ場所でリクエストヘッダーも設定でき、Cloudflare AI Gateway、Portkey、Helicone など独自のヘッダーを求めるゲートウェイに使えます。サービスが一覧に出さないモデル（Azure OpenAI のデプロイ名やゲートウェイの別名など）は、同じ場所の「Custom models」に書けます。Azure OpenAI は OpenAI のプリセットで、リソースのキー、アドレス `https://<リソース名>.openai.azure.com/openai/v1`、デプロイ名を「Custom models」に設定すれば使えます。
- **モデルが描いた画像**：Gemini など絵を描くモデルが描いた画像は返信の中に表示され、データフォルダーの `images/` に保存されます。画像を右クリックすると別の場所に保存できます。次のメッセージにはその画像が添えられるので、続けて手直しを頼めます。
- **添付ファイル**：メッセージには画像、PDF、テキストファイル、Word・Excel・PowerPoint ファイル（旧形式の `.doc`・`.xls`・`.ppt` を含む）、LibreOffice の OpenDocument ファイル、EPUB 電子書籍、RTF ファイル、メール（`.eml` と Outlook の `.msg`。添付ファイルの文字も含む）、ZIP・tar・gzip アーカイブ（ファイル一覧と、読めるファイルの文字）、Jupyter ノートブック（画像データを除く）を添付できます（これらは文字に変換して保存するので、どのモデルでも読めます。ワークスペースのチャットでは `read_file` でも読めます）。PDF を直接読めないサービス（DeepSeek、Ollama、LM Studio などの Chat Completions サービス）や、長すぎる PDF（100 ページ超、またはページ分でモデルのコンテキストウィンドウの 4 分の 3 を超えるもの）では、Janus が PDF の文字をページごとに取り出して送ります。コピーや印刷だけを制限した暗号化 PDF も読めます。入力欄に長い文字（ログなど）を貼り付けると、テキストファイルとして添付され、入力欄が重くなりません。添付ファイルをクリックすると、その中身やモデルが受け取る文字を確認できます。Shift-JIS、EUC-KR、Big5、GBK のテキストファイル（日本語版 Excel が保存する CSV など）は、それぞれのエンコーディングで読み込みます。
- **返信の表示**：返信は Markdown の表、脚注、タスクリストに対応し、`$…$`、`$$…$$`、`\(…\)`、`\[…\]` で書かれた数式は数式として組まれます。コードはハイライトされ、HTML と SVG はその場でプレビューするか、ブラウザで開けます。Mermaid の図はブラウザで描けます。コピーした返信は、文書、メール、チャットアプリには書式付きで、エディタやターミナルのようなプレーンテキストの場所には Markdown のまま貼り付けられます。

## ワークスペースのコマンド

モデルが実行するコマンドはサンドボックス内で動きます。システムと一般的なツールチェーンを読めますが、書き込めるのはワークスペースと、コマンド専用のホーム・キャッシュだけです。コマンドが終わると、それが起動したプログラムも、デーモンとして切り離されたものを含めて一緒に終わります。サーバーや監視プログラムはモデルが起動するターミナルで動かし、停止されるか Janus が終了するまで動き続けます。コマンドはログインシェルの `PATH` にあるプログラム（Homebrew、nvm、pyenv、Cargo など）を使え、それらのフォルダーは読めますが、ホームフォルダーそのものや `.ssh` のような秘密を置くフォルダーは読めません。コミットには git 設定の名前とメールアドレスが使われます。シェルのプロファイルで設定したパッケージミラー（`GOPROXY`、`PIP_INDEX_URL`、`HF_ENDPOINT` など）、`pip.conf`、`.npmrc`、Cargo の `[source]` テーブルも、パスワードを含まない限り使われます。コマンドはログインシェルまたはシステム設定のプロキシ（ネットワーク設定で別のものを指定した場合はそれ）を使い、そこで追加したルート証明書も信頼します。ホームとキャッシュはワークスペースごとにユーザーのキャッシュディレクトリに保存されるので、インストールしたツールやダウンロードした依存関係は次のコマンドでも使えます。`.git/config` と `.git/hooks` は読み取り専用です。macOS では、コマンドはクリップボードを使えず、ほかのアプリを起動したり操作したりできません。Homebrew のサービスが `var` フォルダーに置くデータベースやログも読めません。ワークスペース内のほかのリポジトリ（入れ子、リンク、ベア）に追加された、git にプログラムを実行させる設定やフック（`core.fsmonitor`、`pre-commit` フック、フックマネージャー（Husky、pre-commit、lefthook）が実行するファイルなど）は、各コマンドの後と、コマンドやバックグラウンドのプロセスが動いている間は数秒ごとにコメントアウトまたは名前変更され、どれだったかがモデルに伝えられます。`git checkout` などが動くように、`AGENTS.md` やスキルのフォルダーを含むワークスペースのほかのファイルは書き込めます。これらは以降のリクエストで指示として読まれます。コマンドによる変更は、ほかのファイルと同じくそのステップに一覧表示されます。コマンドは既定でネットワークを使えます。「Settings → Workspace and tools → Commands can use the network」をオフにすると、このコンピューター（localhost）にしか接続できなくなり、モデルにもそう伝えます。macOS ではこのコンピューターで動いているプロキシにも接続できるため、コマンドがそれを通じて外部に出る可能性は残ります。Linux と WSL のコマンドは専用のループバックを持ちます。Web 検索・Web ページを読むツールと MCP サーバーには影響しません。実行前に確認したい場合は、「Settings → Workspace and tools → Ask before running」で、コマンドと MCP ツール、またはファイルの変更も含めて、あなたの承認を待つように設定できます（MCP ツールは、サーバーがどう示していてもすべて確認します）。1 回だけ許可、このリクエストの間は許可、この会話ではこのツールを常に許可（Janus を終了するか、会話のフォルダーを変えるか、読み取り専用モードなどでツールをオフにするまで）、拒否のいずれかを選べ、拒否された呼び出しは何も実行しません。サンドボックス外のコマンド（Windows の PowerShell）は 1 回ずつしか許可できず、このコンピューターやローカルネットワーク上のページは会話全体では許可できません。実行中のプロセスへの入力と、このコンピューターやローカルネットワーク上のページの読み込み（通常のリクエストでも何かが変わることがあります）は、コマンドと同じように確認します。コマンドがオフのとき（読み取り専用モードなど）は、そうしたページは読めません。コマンドやそのネットワークをオフにすると、動いているプロセスは停止します。

- macOS：標準の `sandbox-exec` を使うため、追加のインストールは不要です。Apple シリコン搭載の Mac では、PyTorch の MPS バックエンドなどから Metal 経由で GPU を使えます。MPSGraph がシステム管理のユーザ用一時フォルダに専用のサブフォルダを作ることを許可します。ファイルの読み書きの権限は追加しません。
- Windows：WSL2 と、既定のディストリビューションへの Bubblewrap のインストールが必要です（管理者の PowerShell で `wsl --install` を実行して再起動し、WSL のターミナルで `sudo apt install bubblewrap` を実行）。コマンドからはワークスペースが `/workspace` に見えます。Windows の `127.0.0.1` で動くプロキシには、WSL が Windows のネットワークをミラーしていない限り Windows ホストのアドレスで接続するため、プロキシ側でローカルネットワークからの接続を許可する必要があります。WSL がない場合は、「Settings → Workspace and tools → Run commands in PowerShell, without WSL」で、コマンドを Windows PowerShell で実行するよう切り替えられます。その場合はサンドボックスがないため、コマンドごとに実行前に確認します。
- Linux：Bubblewrap が必要です（`sudo apt install bubblewrap`）。コマンドからはワークスペースが元の場所に見えるので、その中で作った仮想環境は Janus の中でも外でも使えます。Ubuntu 23.10 以降は AppArmor で非特権ユーザー名前空間が制限されており、Bubblewrap はこれを必要とします。`bwrap` だけに許可するには：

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

## MCP サーバー

「Settings → Workspace and tools → MCP servers」に `mcpServers` の設定を貼り付けます。例：

```json
{"mcpServers": {"filesystem": {"command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem", "${workspaceFolder}"]}}}
```

その下の「Add a common server」からワンクリックで追加することもできます：Playwright（ブラウザ操作）、Context7（ライブラリのドキュメント）、Memory、GitHub（トークンが必要）、Notion、Linear、Sentry。ローカルのプログラムには `command`、`args`、`env`、`cwd`（起動するフォルダー、ワークスペースからの相対パス）を、リモートサーバーには `url`（Streamable HTTP、通常は `/mcp` で終わる）と `headers`（例：`{"Authorization": "Bearer …"}`）を指定します。どちらも `"disabled": true` で無効にできます。その中の `${VAR}`（`${env:VAR}`、`${VAR:-既定値}` も）はサーバーの起動時に環境変数（ログインシェルで設定したものを含む）で置き換えられるので、トークンを設定に書かずに済みます。`${workspaceFolder}` はワークスペースです。サーバーはワークスペースのある会話が最初にリクエストを送るときに起動します。`cwd` がなければワークスペースではなく Janus 専用の空のフォルダで起動するので、モデルがワークスペースに書いたパッケージや `.npmrc` が代わりに動くことはありません。ワークスペースはルートとして渡されます。サーバーは同じワークスペースの他の会話でも共有され、設定から外すか Janus を終了すると停止します。ワークスペースのない会話は別のインスタンスを共有します。これはワークスペースをルートとして渡されないため、サーバーは設定に書かれたフォルダだけを扱い、`.` のような相対パスはあなたのファイルに届きません。設定画面には接続できたかどうかと、提供されているツールの数が表示されます。接続後はそこでツールを 1 つずつオフにでき、`"disabledTools"` として保存されます。サーバーは再起動しません。モデルに渡すツールはどれもリクエストごとにコンテキストを使い、大きなサーバーは数十個のツールを持つことがあります。ツールは `mcp__<サーバー>__<ツール>` という名前でモデルに渡され、他のツールグループと同じようにオフにできます。ツールが返した画像（ブラウザのスクリーンショットなど）は、画像を扱えるモデルにはそのラウンドの後に `view_image` と同じように縮小して送られ、それ以外のモデルには表示されなかったことが伝えられます。プログラムはログインシェルの `PATH` から探します。ローカルサーバーはコマンドのサンドボックスの外であなたの権限で動作し、リモートサーバーにはモデルが送った内容が届きます。信頼できるサーバーだけを追加してください。サインインが必要なリモートサーバー（Notion、Linear、Sentry などの OAuth）には設定画面に「Sign in」ボタンが表示されます。Janus がサーバーに自分を登録し、ブラウザでサインインページを開き、トークンをデータフォルダの `mcp-auth.json`（あなただけが読める）に保存して、期限が切れる前に更新します。旧来の HTTP+SSE トランスポートにも対応しています。アドレスが `/sse` で終わるか、`"type": "sse"` を指定すると、その方式で接続します。それ以外のアドレスでも、新しいトランスポートを受け付けないサーバーには旧来の方式で接続を試みます。

## データの保存場所

会話、設定、API キーはローカルの `state.sqlite3` に保存されます（キーは平文）。添付ファイルは同じディレクトリの `attachments/` にあります：

- macOS：`~/Library/Application Support/Janus`
- Windows：`%LOCALAPPDATA%\Janus`
- Linux：`$XDG_DATA_HOME/janus`

その日最初の起動時に、Janus は同じディレクトリの `backups/` に `state.sqlite3` のコピーを保存し（API キーを含み、本人だけが読めます）、新しい 3 つを残します。添付ファイルは含まれません。戻すときは Janus を終了し、そのコピーで `state.sqlite3` を置き換えてください。新しいバージョンがデータ形式を変える前には、以前のバージョンが残したファイルも `before-upgrade-v6.sqlite3` などの名前でここに保存され、そのバージョンに戻すときに使えます。

「Settings → Data」では、すべての会話を 1 つのファイルに書き出し、あとで読み込めます（既存の記録は上書きせず追加します）。ChatGPT や Claude のデータエクスポート（.zip ファイル、またはその中の conversations.json）も読み込めます。各会話は最後に表示されていた分岐のまま、ワークスペースのないチャットとして、テキストと Claude が抽出した添付ファイルとともに取り込まれます。同じ画面の「Export settings」は、モデルサービス（API キーとリクエストヘッダーを含む）、MCP サーバー、保存したプロンプトなどの設定を、本人だけが読めるファイルに書き出します。別のコンピューターで「Import settings」から読み込むと、確認のあとそこの設定を置き換えます。会話はそのままです。

コマンドのホームとキャッシュは別に、`~/Library/Caches/Janus`、`%LOCALAPPDATA%\Janus` または `$XDG_CACHE_HOME/janus` の `sandbox/` に保存され、いつでも削除できます。

Janus が内部エラーで止まった場合、データフォルダの `crash-reports/` にレポート（バージョン、システム、停止箇所）を保存し、次回起動時にお知らせします。どこにも送信されません。必要なら、個人的な内容がないか確認してから issue に添付してください。

## ネットワークアクセス

Janus は、メッセージと添付ファイル、ワークスペースのチャットではツールの結果を、設定したモデルサービスに送ります。それ以外の接続先は次のものだけです。

- **models.dev**：モデルのコンテキストウィンドウと価格の取得（`https://models.dev/api.json`）。モデル一覧を読み込むときに、起動中は多くても 1 日 1 回。
- **GitHub**：起動時に 1 回、最新リリースを確認します。「Settings → About」でオフにできます。
- **DuckDuckGo または Bing**：検索語を送ります。ワークスペースのチャットでモデルがウェブを検索するとき、またはワークスペースのないチャットでウェブ検索（地球のボタン）をオンにしたときだけです。モデルが `fetch_url` で読むページと、ワークスペースのないチャットでメッセージがリンクしているページは、それぞれのサイトから取得します。「Settings → Workspace and tools」でオフにできます（Workspace tools の「Fetch web pages」と「Read the pages a message links to when sending it」）。
- 追加した **MCP サーバー**と、そのサインインで開くページ。
- 返信に含まれるウェブ上の**画像**。クリックして読み込んだときだけ取得します。
- **jsDelivr、unpkg または npmmirror**。Mermaid の図をブラウザで開いたときだけ、そのページが Mermaid ライブラリ（固定バージョン、ハッシュで検証）を読み込みます。

モデルが実行するコマンドもネットワークに接続できます。「Settings → Workspace and tools → Commands can use the network」をオフにすると接続しません。返信に表示される HTML プレビューはネットワークから何も読み込みません。ブラウザーで開いた HTML は、参照するスクリプトやスタイルを読み込みます。

## トラブルシューティング

- **「Test connection」が HTTP 401 または 403 を返す**：キーが間違っているか期限切れ、または別のアカウントや地域のものです。Kimi、Qwen、MiniMax、SiliconFlow、StepFun、Zhipu と Z.ai、Doubao は中国本土とそれ以外でキーが別です。エラーにはもう一方のアドレスが示され、「Test connection」もそちらを試します。`Bearer ` や引用符付きで貼り付けたキーは、保存時に取り除かれます。
- **モデルが一覧にない**：そのサービスの「Advanced connection → Custom models」に名前を入れます。Azure OpenAI のデプロイ名やゲートウェイの別名も同じです。
- **返信が途中で止まり `finish_reason=length` と出る**：モデルの出力上限に達しました。「Continue」で続きを書きます。「Advanced connection」の「Output token limit」で上限を上げられ、0 のときはサービスか Models.dev が知っているモデル自身の上限を使います。
- **コンテキストウィンドウを超える**：Janus は各モデルのウィンドウをサービスか Models.dev から読み取ります。プロキシやゲートウェイの上限がそれより小さいときは、「Advanced connection → Context window → Set manually」で設定します。LM Studio と llama.cpp はモデルを読み込んだときのコンテキスト長で動き、Janus はその長さを読み取ります。多くは 4096 トークンでワークスペースのチャットには足りないため、より長いコンテキスト長で読み込み（`llama-server` なら `-c 32768`）、モデル一覧を取得し直してください。
- **プロキシ環境で接続できない**：Janus は `HTTPS_PROXY` などの一般的なプロキシ環境変数を読み取ります。Finder やランチャーから開いたときもシェルのプロファイルでエクスポートされたものを読み、その次にシステムのプロキシ設定を使います。どれもない場合は「Settings → Model services → Network proxy」で設定します。使えるのは HTTP プロキシだけです。`all_proxy=socks5://…` のような SOCKS プロキシしかない場合は、同じツールの HTTP アドレスを指定してください（Clash の mixed ポートは両方を受け付けます）。
- **証明書が受け入れられない**：HTTPS を検査する社内ネットワークやプロキシ、独自の認証局を使うゲートウェイでは、そのルート証明書ファイル（PEM または DER）を「Settings → Model services → Network proxy → Extra trusted root certificates」で選びます。モデルへのリクエスト、Web ツール、ワークスペースのコマンド、MCP サーバー、更新の確認がそれを信頼するようになります。そこが空のときは、Node・curl・Python 向けに設定された `NODE_EXTRA_CA_CERTS` または `SSL_CERT_FILE` が指すファイルを、ワークスペースのコマンド以外が信頼します。
- **自分で動かすモデルがツール呼び出しを文字として書く**：サーバーがツール呼び出しに変換していません。モデルに合ったツール呼び出しの解析を有効にして起動してください。vLLM の Qwen なら `--enable-auto-tool-choice --tool-call-parser hermes`、SGLang は `--tool-call-parser`、llama.cpp は `--jinja` です。Janus のエラーには見つかった形式が書かれます。
- **Windows や Linux でコマンドが失敗する**：Bubblewrap が必要で、Windows では WSL2 の中に入れます（[ワークスペースのコマンド](#ワークスペースのコマンド)を参照）。Windows では「Settings → Workspace and tools」で、サンドボックスなしの PowerShell 実行に切り替えることもできます。
- **履歴が壊れた、会話が見当たらない**：履歴を読み込めないときは、ウィンドウ下部のお知らせから最新の日次コピーに置き換えられます。さらに前の日に戻すには、Janus を終了し、[データの保存場所](#データの保存場所)の `backups/` にあるその日のコピーで `state.sqlite3` を置き換えてください。
- **Janus が突然終了した**：[データの保存場所](#データの保存場所)の `crash-reports/` にレポートがあります。個人的な内容がないか確認してから issue に添付してください。

## コントリビュート

ビルドやテストの方法、コードの構成は [CONTRIBUTING.md](CONTRIBUTING.md) を参照してください。セキュリティ上の問題は [SECURITY.md](SECURITY.md) の手順で非公開で報告してください。

## ライセンス

[Apache License 2.0](LICENSE)。サードパーティのライセンス表記は [`NOTICE`](NOTICE) を参照してください。
