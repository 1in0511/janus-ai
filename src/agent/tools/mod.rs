mod calls;
pub(crate) mod catalog;
mod room;

/// The key a call's arguments are kept under when they could not be read as JSON even
/// when asked for again: such a call does not run, and says why.
const UNREADABLE: &str = "janus_unreadable_arguments";

/// The key that marks arguments the model's output limit cut off.
const CUT: &str = "cut_at_output_limit";

/// Arguments that are not JSON, kept as JSON that marks them, with their start, and
/// whether the reply's output limit cut them off.
pub(crate) fn unreadable(source: &str, cut: bool) -> String {
    let start: String = source.chars().take(2000).collect();
    if cut {
        json!({ UNREADABLE: start, CUT: true }).to_string()
    } else {
        json!({ UNREADABLE: start }).to_string()
    }
}

/// A tool call's arguments that are not JSON as JSON, where what was meant is plain (see
/// `workspace::tools::arguments`), and a patch given as text to `apply_patch` as its
/// argument; none where they cannot be mended.
pub(crate) fn mended_arguments(name: &str, source: &str) -> Option<String> {
    match crate::workspace::tools::arguments(source) {
        Ok(args) => Some(args.to_string()),
        Err(_)
            if catalog::key(catalog::bare(name)) == "applypatch" && patch::looks_like(source) =>
        {
            Some(json!({ "patch": source }).to_string())
        }
        Err(_) => None,
    }
}

use super::{Emit, Event};
use crate::{
    domain::{
        question::Question,
        question::{QuestionPrompt, QuestionReply},
        settings::{Approval, mcp::McpServer},
    },
    workspace::{Stop, TerminalManager, ToolResult, Workspace, git_guard, tools::patch},
};
use janus::core::Lock;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use tokio::sync::{oneshot, watch};

#[derive(Clone)]
pub(crate) struct Interaction {
    pub chat: u64,
    pub request: u64,
    pub emit: Emit,
}

struct Inner {
    id: u64,
    /// For a chat without a workspace: only the MCP servers' tools are offered, and the
    /// servers get no workspace for a root.
    connectors_only: bool,
    workspace: Workspace,
    terminals: TerminalManager,
    /// Whether commands can start, found by the first one: in the sandbox, and in
    /// Windows PowerShell where the user chose it.
    shell_health: [tokio::sync::Mutex<Option<ShellHealth>>; 2],
    network: Mutex<crate::domain::settings::NetworkSettings>,
    disabled: Mutex<std::collections::BTreeSet<String>>,
    knowledge: Mutex<crate::workspace::knowledge::Knowledge>,
    /// The MCP servers to use, from the settings, and the tools they offered at `prepare`.
    mcp: Mutex<Vec<McpServer>>,
    remote: Mutex<Vec<Arc<super::mcp::RemoteTool>>>,
    approval: Mutex<Approval>,
    /// Whether the model takes pictures, which MCP tools' results then pass on.
    images: std::sync::atomic::AtomicBool,
    /// The tokens of each request that the tools may take.
    room: std::sync::atomic::AtomicUsize,
    /// The request whose calls the user allowed all at once.
    trusted_request: Mutex<Option<u64>>,
    /// Held while a call waits for the user's go-ahead.
    asking: tokio::sync::Mutex<()>,
    /// Held while a tool changes files, and what tells the one at it that its request was
    /// stopped.
    changing: tokio::sync::Mutex<()>,
    change: Mutex<Stop>,
    /// The tools the user allowed for the rest of the chat, by name.
    trusted_tools: Mutex<std::collections::HashSet<String>>,
    /// Whether a process was started in Windows PowerShell, outside any sandbox; input
    /// to the session's processes then asks even once commands run in WSL again.
    native_process: std::sync::atomic::AtomicBool,
    closed: watch::Sender<bool>,
    /// Git settings and hooks that run programs, as they were before the first command.
    git_baseline: std::sync::OnceLock<git_guard::Baseline>,
    /// Whether background processes are being watched for Git settings they add.
    watching: std::sync::atomic::AtomicBool,
    /// Commands running in the foreground, which are watched like background processes:
    /// one may add a setting and then wait, as for a build, while an editor runs git.
    commands: std::sync::atomic::AtomicUsize,
    /// What sweeps between tool calls disabled, told with the next command's result.
    swept_meanwhile: Mutex<Vec<String>>,
    /// What was read differently in this round's calls when they were given their tools'
    /// names, by the name and arguments each is recorded and run with: told with its
    /// result.
    read_as: Mutex<std::collections::HashMap<(String, String), Vec<String>>>,
    /// How the chat's last request showed it to the model, for the next one to go on from.
    frame: Mutex<Option<super::runtime::Frame>>,
    /// The messages of the last model call, for the user to look at.
    sent: Mutex<Option<Arc<Vec<crate::domain::Message>>>>,
}

/// What the first command found: commands start, or why not and when that was seen.
type ShellHealth = Result<(), (String, std::time::Instant)>;

/// A sandbox that could not start, as WSL starting slowly the first time, is tried again
/// after this long rather than leaving the chat without commands.
const SHELL_RETRY: std::time::Duration = std::time::Duration::from_secs(30);

/// While commands or background processes run, the Git settings they add are swept this
/// often.
const WATCH_EVERY: std::time::Duration =
    std::time::Duration::from_millis(if cfg!(test) { 200 } else { 5_000 });

/// What `run_command` is described as where commands run in Windows PowerShell.
const NATIVE_RUN_COMMAND: &str = "Run a non-interactive Windows PowerShell 5.1 script on the user's Windows computer, without a sandbox; the user approves each one first. Each call starts anew in the workspace, or in working_directory, a path within it. Write PowerShell: ';' or 'if ($?) { ... }' instead of '&&', $env:NAME for environment variables, and Windows paths; cmd.exe built-ins need 'cmd /c'. timeout_ms is 120000 by default; raise it, up to 600000, for long installs, builds or tests. Everything a script started ends with it: use start_process for servers, never Start-Process or Start-Job. Long output comes back as its start and end. exit_code is that of the last command; never say that tests passed unless it is 0.";
/// What `start_process` is described as where commands run in Windows PowerShell.
const NATIVE_START_PROCESS: &str = "Start a Windows PowerShell 5.1 script that goes on in the background of this conversation, without a sandbox, such as a development server or a program that reads lines from stdin; the user approves it first. It runs until it ends, stop_process stops it or Janus quits, up to 8 at a time; read_process_output reads what it prints. Bind servers to 127.0.0.1. It has pipes, not a console: read input with [Console]::In.ReadLine(), as Read-Host fails. Leave it in the foreground of its script: no Start-Process or Start-Job.";

/// A foreground command counted while it runs, however its call ends.
struct Running<'a>(&'a std::sync::atomic::AtomicUsize);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Tools through which sandboxed commands run, now or in the background.
const COMMAND_TOOLS: [&str; 6] = [
    "run_command",
    "start_process",
    "read_process_output",
    "send_process_input",
    "stop_process",
    "list_processes",
];

/// File tools that can lay out a repository by hand, its `HEAD`, folders, `config` and
/// hooks included, outside `.git`, where they may not write: what such a repository
/// adds that runs programs is disabled after them too, as after a command.
const FILE_WRITES: [&str; 6] = [
    "write_file",
    "edit_file",
    "apply_patch",
    "move_path",
    "copy_file",
    "create_directory",
];

#[derive(Clone)]
pub(crate) struct SessionTools(Arc<Inner>);

impl SessionTools {
    pub(crate) fn new(workspace: Workspace) -> Self {
        Self::with(workspace, false)
    }
    /// The tools of a chat without a workspace: those of the MCP servers alone.
    pub(crate) fn connectors() -> Result<Self, String> {
        // Never used for files or commands; a session needs some folder all the same.
        Ok(Self::with(Workspace::open(&std::env::temp_dir())?, true))
    }
    pub(crate) fn connectors_only(&self) -> bool {
        self.0.connectors_only
    }
    /// The folder its MCP servers are kept for: none for a chat without a workspace.
    pub(crate) fn mcp_root(&self) -> std::path::PathBuf {
        match self.0.connectors_only {
            true => std::path::PathBuf::new(),
            false => self.0.workspace.root.clone(),
        }
    }
    fn with(workspace: Workspace, connectors_only: bool) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(Arc::new(Inner {
            id: NEXT.fetch_add(1, Ordering::Relaxed) + 1,
            connectors_only,
            terminals: TerminalManager::new(workspace.clone()),
            shell_health: Default::default(),
            network: Mutex::new(workspace.network.clone()),
            disabled: Default::default(),
            knowledge: Mutex::default(),
            mcp: Mutex::default(),
            remote: Mutex::default(),
            approval: Mutex::default(),
            images: Default::default(),
            room: usize::MAX.into(),
            trusted_request: Mutex::default(),
            asking: tokio::sync::Mutex::default(),
            changing: tokio::sync::Mutex::default(),
            change: Mutex::default(),
            trusted_tools: Mutex::default(),
            native_process: Default::default(),
            closed: watch::channel(false).0,
            git_baseline: std::sync::OnceLock::new(),
            watching: Default::default(),
            commands: Default::default(),
            swept_meanwhile: Mutex::default(),
            read_as: Mutex::default(),
            frame: Mutex::default(),
            sent: Mutex::default(),
            workspace,
        }))
    }
    pub(crate) fn id(&self) -> u64 {
        self.0.id
    }
    pub(crate) fn workspace(&self) -> &Workspace {
        &self.0.workspace
    }
    pub(crate) fn terminals(&self) -> &TerminalManager {
        &self.0.terminals
    }
    pub(crate) fn shutdown(&self) {
        self.0.closed.send_replace(true);
        self.0.terminals.shutdown();
        self.sweep_git(false);
    }
    pub(crate) fn set_network(&self, network: &crate::domain::settings::NetworkSettings) {
        let cut_off = {
            let mut current = self.0.network.locked();
            let cut_off = network.offline_commands && !current.offline_commands;
            *current = network.clone();
            cut_off
        };
        self.terminals().set_network(network);
        if cut_off {
            self.stop_processes();
        }
    }
    pub(crate) fn set_disabled(&self, disabled: &std::collections::BTreeSet<String>) {
        let (cut_off, narrowed) = {
            let mut current = self.0.disabled.locked();
            let cut_off = disabled.contains("terminal") && !current.contains("terminal");
            let narrowed = !disabled.is_subset(&current);
            *current = disabled.clone();
            (cut_off, narrowed)
        };
        // Tools turned off, as read-only mode does, are asked about again once they are
        // back: what was allowed before was allowed for the chat, or the request, as it
        // was then.
        if narrowed {
            self.0.trusted_tools.locked().clear();
            *self.0.trusted_request.locked() = None;
        }
        if cut_off {
            self.stop_processes();
        }
    }
    /// Stops the processes still running once commands are turned off, or their network
    /// is: one keeps what it started with, and the model could go on typing into it.
    fn stop_processes(&self) {
        self.terminals().stop_since(&Default::default());
    }
    pub(crate) fn set_mcp(&self, servers: &[McpServer]) {
        *self.0.mcp.locked() = servers.to_vec();
    }
    /// The MCP servers this session's request waits for while they start, by name.
    pub(crate) fn mcp_starting(&self) -> Vec<String> {
        if !self.group_allowed("mcp") {
            return Vec::new();
        }
        let servers = self.0.mcp.locked().clone();
        super::mcp::starting(&self.mcp_root())
            .into_iter()
            .filter(|name| {
                servers
                    .iter()
                    .any(|server| !server.disabled && server.name == *name)
            })
            .collect()
    }
    pub(crate) fn set_approval(&self, approval: Approval) {
        *self.0.approval.locked() = approval;
    }
    pub(crate) fn set_images(&self, images: bool) {
        self.0.images.store(images, Ordering::Relaxed);
    }
    pub(crate) fn set_room(&self, tokens: usize) {
        self.0.room.store(tokens, Ordering::Relaxed);
    }
    /// How the last request of this chat showed it to the model. Taken, so that two
    /// requests never go on from the same one.
    pub(super) fn last_frame(&self) -> Option<super::runtime::Frame> {
        self.0.frame.locked().take()
    }
    pub(super) fn remember_frame(&self, frame: super::runtime::Frame) {
        *self.0.frame.locked() = Some(frame);
    }
    pub(super) fn remember_sent(&self, messages: Vec<crate::domain::Message>) {
        *self.0.sent.locked() = Some(Arc::new(messages));
    }
    /// What the last model call of this chat was sent, since the chat was opened.
    pub(crate) fn last_sent(&self) -> Option<Arc<Vec<crate::domain::Message>>> {
        self.0.sent.locked().clone()
    }
    /// Whether commands run in Windows PowerShell, outside any sandbox.
    fn native_commands(&self) -> bool {
        self.0.network.locked().native_commands()
    }
    /// Whether this call runs or feeds a command outside any sandbox; such a call asks
    /// every time, even in a request the user allowed everything for.
    fn unsandboxed(&self, name: &str) -> bool {
        match name {
            "run_command" | "start_process" => self.native_commands(),
            "send_process_input" => {
                self.native_commands() || self.0.native_process.load(Ordering::Relaxed)
            }
            _ => false,
        }
    }
    fn shell_health(&self) -> &tokio::sync::Mutex<Option<ShellHealth>> {
        &self.0.shell_health[usize::from(self.native_commands())]
    }
    /// Whether commands were found not to start, lately enough not to try again yet.
    fn shell_failed(&self) -> bool {
        self.shell_health().try_lock().is_ok_and(
            |health| matches!(&*health, Some(Err((_, at))) if at.elapsed() < SHELL_RETRY),
        )
    }
    /// Checks that commands start, once they did for good, and again a while after
    /// they did not.
    async fn check_shell(&self, workspace: &Workspace) -> Result<(), String> {
        let mut health = self.shell_health().lock().await;
        match &*health {
            Some(Ok(())) => return Ok(()),
            Some(Err((reason, at))) if at.elapsed() < SHELL_RETRY => return Err(reason.clone()),
            _ => {}
        }
        let result = probe_shell(workspace).await;
        *health = Some(
            result
                .clone()
                .map_err(|reason| (reason, std::time::Instant::now())),
        );
        result
    }
    /// Whether this call waits for the user's go-ahead before it runs.
    pub(crate) fn needs_approval(&self, name: &str, request: Option<u64>) -> bool {
        // Every MCP tool: what a server says of its own tools, such as that one changes
        // nothing, is its word, which it can change at any time.
        let command = matches!(name, "run_command" | "start_process" | "send_process_input")
            || super::mcp::is_remote(name);
        if self.unsandboxed(name) {
            return true;
        }
        let needed = match *self.0.approval.locked() {
            Approval::Never => false,
            Approval::Commands => command,
            Approval::Changes => {
                command
                    || matches!(
                        catalog::group(name),
                        Some("file-editor" | "file-organizer" | "file-delete" | "authoring")
                    )
            }
        };
        needed && !self.trusted(name, request)
    }
    /// Whether the user allowed everything for this request, or this tool for the chat.
    fn trusted(&self, name: &str, request: Option<u64>) -> bool {
        if self.trusted_request(request) {
            return true;
        }
        let key = self.trust_key(name);
        self.0.trusted_tools.locked().contains(&key)
    }
    /// The tools a call stands in for beside its own: a patch may delete and move files.
    /// An error where the chat does not offer one of them.
    fn stands_for(&self, name: &str, args: &Value) -> Result<Vec<&'static str>, String> {
        let mut also = Vec::new();
        if name != "apply_patch" {
            return Ok(also);
        }
        let outline = patch::outline(args)?;
        for (tool, file) in [
            ("delete_file", outline.deleted.first()),
            ("move_path", outline.moved.first()),
        ] {
            let Some(file) = file else {
                continue;
            };
            if !self.offered(tool) {
                return Err(tf!(
                    "补丁要对 {file} 做的事等于 {tool}，而这个对话关闭了它，所以什么都没有改；请从补丁里去掉这一项",
                    "What the patch does to {file} is what {tool} does, which is turned off in this chat, so nothing was changed; leave it out of the patch"
                ));
            }
            also.push(tool);
        }
        Ok(also)
    }
    /// What a tool allowed for the chat is kept under: its name, or for an MCP tool its
    /// server's name and its own, so another server's tool offered under the same name
    /// later is asked about.
    fn trust_key(&self, name: &str) -> String {
        self.0
            .remote
            .locked()
            .iter()
            .find(|tool| tool.name() == name)
            .map_or_else(
                || name.to_owned(),
                |tool| format!("mcp\n{}", tool.identity()),
            )
    }
    fn trusted_request(&self, request: Option<u64>) -> bool {
        request.is_some() && *self.0.trusted_request.locked() == request
    }
    /// Whether this call waits for the user's go-ahead, by what it would do as well: a
    /// page on this computer or the local network asks as a command does.
    pub(crate) fn asks(&self, name: &str, arguments: &str, request: Option<u64>) -> bool {
        let args = crate::workspace::tools::arguments(arguments).unwrap_or_default();
        let also = self.stands_for(name, &args).unwrap_or_default();
        self.asks_for(name, &also, local_page(name, &args), request)
    }
    /// `also`: the tools it stands in for as well. `local`: whether the call reads a page
    /// on this computer or the local network.
    fn asks_for(&self, name: &str, also: &[&str], local: bool, request: Option<u64>) -> bool {
        if local {
            // Each such page is its own: one allowed says nothing of the next.
            return *self.0.approval.locked() != Approval::Never && !self.trusted_request(request);
        }
        let allowed = |other: &str| {
            let trusted = self.0.trusted_tools.locked();
            trusted.contains(&trust_as(name, other))
        };
        self.needs_approval(name, request)
            || also
                .iter()
                .any(|other| self.needs_approval(other, request) && !allowed(other))
    }
    /// Asks the user whether a call may run, with what it would do.
    async fn approve(
        &self,
        name: &str,
        args: &Value,
        also: &[&str],
        local: bool,
        interaction: Option<&Interaction>,
    ) -> Result<(), String> {
        let request = interaction.map(|i| i.request);
        if !self.asks_for(name, also, local, request) {
            return Ok(());
        }
        // One question at a time: pages read side by side may each ask, and a chat shows
        // one question. One allowed for the request meanwhile lets the next go on.
        let _asking = self.0.asking.lock().await;
        if !self.asks_for(name, also, local, request) {
            return Ok(());
        }
        let i = interaction.ok_or(t!(
            "这次调用需要你的确认，但当前没有可交互的界面",
            "This call needs your approval, but there is no interface to ask in"
        ))?;
        let display = catalog::behavior(name)
            .unwrap_or_default()
            .display(name, &args.to_string());
        let label = if display.chip.is_empty() {
            display.label
        } else {
            format!("{} · {}", display.label, display.chip)
        };
        let detail = approval_detail(args);
        let allow = t!("允许", "Allow");
        let for_request = t!("本次请求中都允许", "Allow for this request");
        let for_chat = t!("本对话中都允许此工具", "Allow this tool for this chat");
        let decline = t!("拒绝", "Decline");
        // A call outside any sandbox cannot be allowed beyond itself; a page on this
        // computer or the local network, not for the chat, where the next page the
        // model reads could name any other.
        let options: Vec<&str> = if self.unsandboxed(name) {
            vec![allow, decline]
        } else if local {
            vec![allow, for_request, decline]
        } else {
            vec![allow, for_request, for_chat, decline]
        };
        let prompt = QuestionPrompt {
            questions: vec![Question {
                id: "approval".into(),
                question: format!("{label}\n\n{detail}"),
                options: options.iter().map(|option| option.to_string()).collect(),
                multiple: false,
            }],
            approval: true,
        };
        let (reply, receiver) = oneshot::channel();
        (i.emit)(Event::Question {
            chat: i.chat,
            request: i.request,
            session: self.id(),
            prompt,
            reply,
        });
        let mut closed = self.0.closed.subscribe();
        let answer = tokio::select! {
            biased;
            _ = closed.changed() => return Err(t!("工具会话已关闭", "The tool session is closed").into()),
            answer = receiver => answer.map_err(|_| t!("确认已取消", "The confirmation was cancelled"))?,
        };
        let choice = answer
            .answers
            .first()
            .and_then(|answer| answer.selected.first())
            .filter(|_| !answer.skipped);
        match choice.map(String::as_str) {
            Some(choice) if choice == allow => Ok(()),
            Some(choice) if choice == for_request && options.contains(&for_request) => {
                *self.0.trusted_request.locked() = Some(i.request);
                Ok(())
            }
            Some(choice) if choice == for_chat && options.contains(&for_chat) => {
                let key = self.trust_key(name);
                let mut trusted = self.0.trusted_tools.locked();
                trusted.insert(key);
                trusted.extend(also.iter().map(|other| trust_as(name, other)));
                Ok(())
            }
            _ => Err(t!("用户拒绝了这次调用", "The user declined this call").into()),
        }
    }
    fn allowed(&self, name: &str) -> bool {
        if matches!(name, "start_process" | "run_command") && self.shell_failed() {
            return false;
        }
        self.offered(name)
    }
    /// Whether this session offers the tool at all, whether or not commands start.
    fn offered(&self, name: &str) -> bool {
        if self.0.connectors_only && !super::mcp::is_remote(name) {
            return false;
        }
        catalog::group(name).is_some_and(|group| !self.0.disabled.locked().contains(group))
    }
    /// The names of the tools this session offers, built-in, skill and MCP.
    fn offered_names(&self) -> Vec<String> {
        let mut names: Vec<String> = catalog::TOOLS.iter().map(|t| t.name.clone()).collect();
        names.extend(
            self.0
                .knowledge
                .locked()
                .definitions()
                .iter()
                .filter_map(|d| d["name"].as_str().map(str::to_owned)),
        );
        names.extend(self.0.remote.locked().iter().map(|t| t.name().to_owned()));
        names.retain(|name| self.offered(name));
        names
    }
    /// Gives each call the offered tool its model meant, and the arguments as that tool
    /// takes them, where a server passed a namespace or a format's markers on with the
    /// name, or the model changed its case or called another agent's tool: such a call
    /// runs as meant, and is shown and replayed as it ran.
    pub(crate) fn resolve_names(&self, calls: &mut [crate::inference::ToolCall]) {
        let mut names = None;
        let mut read_as = std::collections::HashMap::new();
        for call in calls {
            let written = call.name.clone();
            if !self.offered(&call.name) {
                let names = names.get_or_insert_with(|| self.offered_names());
                let wanted = catalog::key(catalog::bare(&call.name));
                let mut meant = names.iter().filter(|name| catalog::key(name) == wanted);
                if let (Some(meant), None) = (meant.next(), meant.next()) {
                    call.name = meant.clone();
                }
            }
            let args = crate::workspace::tools::arguments(&call.arguments).unwrap_or_default();
            if let Some(meant) = self.meant(&call.name, &args) {
                call.name = meant.tool.to_owned();
                call.arguments = meant.args.to_string();
                if !meant.notes.is_empty() {
                    read_as.insert((call.name.clone(), call.arguments.clone()), meant.notes);
                }
            }
            if call.name != written {
                crate::trace::event(
                    || json!({"event":"tool_name_resolved","written":written,"meant":call.name}),
                );
            }
        }
        *self.0.read_as.locked() = read_as;
    }
    /// The call of an offered built-in tool that a call as written means, where it is
    /// another.
    fn meant(&self, name: &str, args: &Value) -> Option<calls::Meant> {
        // Commands run in a POSIX shell everywhere but in PowerShell on Windows.
        let posix = !(cfg!(windows) && self.native_commands());
        calls::meant(name, args, posix).filter(|meant| self.offered(meant.tool))
    }
    /// What a call to a tool this session does not offer is told: the tool it may have
    /// meant, and the tools there are.
    fn not_offered(&self, name: &str) -> String {
        let names = self.offered_names();
        let mut message = tf!(
            "这个对话没有名为 {name} 的工具。",
            "This chat has no tool named {name}."
        );
        if let Some(meant) = calls::counterpart(name).filter(|m| names.iter().any(|n| n == m)) {
            message += &tf!("请改用 {meant}。", " Use {meant} instead.");
        }
        const SHOWN: usize = 40;
        let mut listed = names
            .iter()
            .take(SHOWN)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if names.len() > SHOWN {
            listed += &tf!("（另有 {} 个）", " and {} more", names.len() - SHOWN);
        }
        message += &match names.is_empty() {
            true => t!("这个对话不提供工具。", " This chat offers no tools.").to_owned(),
            false => tf!("可用的工具：{listed}", " Tools available: {listed}"),
        };
        message
    }
    /// Disable git settings and hooks that commands added since the first one; a
    /// background process may have written them after its tool call returned. What is
    /// disabled is kept to be told with the next command's result, and, with `take`,
    /// everything kept so far is returned. Sweeps run one at a time, under the lock on
    /// what they keep, so the background watch and a command's own sweep never both
    /// disable, and report, the same setting.
    fn sweep_git(&self, take: bool) -> Vec<String> {
        let mut swept = self.0.swept_meanwhile.locked();
        if let Some(baseline) = self.0.git_baseline.get() {
            // In WSL the workspace is a Windows folder, which may take `.git/CONFIG` or a
            // short 8.3 name for `.git/config`: the sandbox keeps only the names as written
            // read-only, so there the repository's own config and hooks are swept too.
            let sandboxed = !cfg!(windows) && !self.0.network.locked().native_commands();
            let disabled = git_guard::sweep(&self.0.workspace.root, baseline, sandboxed);
            if !disabled.is_empty() {
                crate::trace::event(|| json!({"event":"git_guard","disabled":disabled}));
            }
            swept.extend(disabled);
        }
        match take {
            true => std::mem::take(&mut *swept),
            false => Vec::new(),
        }
    }
    /// Sweeps once a request is stopped, whatever its command was doing; what is
    /// disabled is reported with the next command's result.
    pub(crate) fn sweep_after_stop(&self) {
        self.sweep_git(false);
    }
    /// Waits for a change to files that has begun, once its request is stopped: it is
    /// finished, so that what it did is known and can be undone. One still getting ready,
    /// as a folder whose files are copied before it is deleted, ends there.
    pub(crate) async fn finish_change(&self) {
        self.0.change.locked().set();
        let _at_rest = self.0.changing.lock().await;
    }
    /// Sweeps every few seconds while the session's background processes run: one can
    /// add a hook after its tool call returned, and the user may run git before the next
    /// command or request would sweep. The watch ends with the last process, or the
    /// session.
    fn watch_processes(&self) {
        if self.0.watching.swap(true, Ordering::AcqRel) {
            return;
        }
        let session = Arc::downgrade(&self.0);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(WATCH_EVERY);
                let Some(inner) = session.upgrade() else {
                    return;
                };
                let tools = SessionTools(inner);
                let running = || {
                    !*tools.0.closed.borrow()
                        && (tools.0.commands.load(Ordering::Acquire) > 0
                            || tools
                                .0
                                .terminals
                                .snapshots()
                                .iter()
                                .any(|process| process.status.active()))
                };
                let still = running();
                tools.sweep_git(false);
                if !still {
                    tools.0.watching.store(false, Ordering::Release);
                    // A process started meanwhile found the watch still on.
                    if !running() || tools.0.watching.swap(true, Ordering::AcqRel) {
                        return;
                    }
                }
            }
        });
    }
    pub(crate) async fn prepare(&self) -> Result<(), String> {
        self.sweep_git(false);
        let servers = self.0.mcp.locked().clone();
        let remote = if servers.is_empty() || !self.group_allowed("mcp") {
            Vec::new()
        } else {
            let network = self.0.network.locked().clone();
            super::mcp::connect(&self.mcp_root(), &servers, &network).await
        };
        *self.0.remote.locked() = remote.into_iter().map(Arc::new).collect();
        let workspace = self.0.workspace.clone();
        if !self.allowed("read_file") {
            *self.0.knowledge.locked() = Default::default();
            return Ok(());
        }
        let knowledge = tokio::task::spawn_blocking(move || {
            crate::workspace::knowledge::Knowledge::discover(&workspace)
        })
        .await
        .map_err(|_| t!("技能发现任务中断", "Skill discovery was interrupted"))?;
        *self.0.knowledge.locked() = knowledge;
        Ok(())
    }
    fn group_allowed(&self, group: &str) -> bool {
        !self.0.disabled.locked().contains(group)
    }
    fn remote(&self, name: &str) -> Option<Arc<super::mcp::RemoteTool>> {
        self.0
            .remote
            .locked()
            .iter()
            .find(|tool| tool.name() == name)
            .cloned()
    }
    pub(crate) fn definitions(&self) -> Vec<Value> {
        let mut definitions = catalog::definitions();
        definitions.extend(self.0.knowledge.locked().definitions());
        definitions.extend(
            self.0
                .remote
                .locked()
                .iter()
                .map(|tool| tool.definition.clone()),
        );
        definitions.retain(|d| d["name"].as_str().is_some_and(|n| self.allowed(n)));
        if self.0.network.locked().native_commands() {
            for definition in &mut definitions {
                let native = match definition["name"].as_str() {
                    Some("run_command") => NATIVE_RUN_COMMAND,
                    Some("start_process") => NATIVE_START_PROCESS,
                    _ => continue,
                };
                definition["description"] = native.into();
            }
        }
        room::fit(&mut definitions, self.0.room.load(Ordering::Relaxed));
        definitions
    }
    /// Before each of a request's rounds: what the last one brought has been read when the
    /// model makes its next calls. Whether the tools it is offered have changed since, as
    /// `load_skill` does with a skill that was made.
    pub(crate) fn next_round(&self) -> bool {
        self.0.knowledge.locked().next_round() && self.offered("load_skill")
    }
    /// What the user is told of the skills and rules this chat's requests came upon.
    pub(crate) fn knowledge_warnings(&self) -> Vec<String> {
        self.0.knowledge.locked().warnings.clone()
    }
    pub(crate) fn waits_for_input(&self, name: &str) -> bool {
        catalog::behavior(name).is_some_and(|behavior| behavior.waiting_for_user)
    }

    pub(crate) async fn execute(
        &self,
        name: &str,
        source: &str,
        interaction: Option<&Interaction>,
        progress: impl FnMut(&str),
    ) -> ToolResult {
        // A stop that came while the last tool ran is heard before another starts.
        tokio::task::yield_now().await;
        let mut notes = self
            .0
            .read_as
            .locked()
            .remove(&(name.to_owned(), source.to_owned()))
            .unwrap_or_default();
        // Another agent's tool, where `resolve_names` has not seen the call.
        let meant = (!self.offered(name))
            .then(|| crate::workspace::tools::arguments(source).unwrap_or_default())
            .and_then(|args| self.meant(name, &args));
        let (name, source) = match meant {
            Some(meant) => {
                notes.extend(meant.notes);
                (meant.tool, std::borrow::Cow::Owned(meant.args.to_string()))
            }
            None => (name, source.into()),
        };
        let mut result = self
            .run(name, &source, interaction, progress, &mut notes)
            .await;
        if !notes.is_empty() {
            result.add_note(&notes.join(" "));
        }
        result
    }

    /// Runs a call by its tool's own name. What is changed about its arguments goes to
    /// `notes`.
    async fn run(
        &self,
        name: &str,
        source: &str,
        interaction: Option<&Interaction>,
        progress: impl FnMut(&str),
        notes: &mut Vec<String>,
    ) -> ToolResult {
        let mut closed = self.0.closed.subscribe();
        if *closed.borrow() {
            return ToolResult::new(
                Err(t!(
                    "工具会话已关闭，请重新开始任务",
                    "The tool session is closed. Start the task again"
                )
                .into()),
                Vec::new(),
            );
        }
        // A call to a tool not offered, as one a model saw earlier in the chat, does
        // nothing: in a chat without a workspace a command tool would otherwise start
        // guarding the Git repositories of the temporary folder it runs in.
        let unavailable = || {
            ToolResult::new(
                Err(tf!(
                    "工作区工具不可用：{name}",
                    "Workspace tool unavailable: {name}"
                )),
                Vec::new(),
            )
        };
        if !self.offered(name) {
            return ToolResult::new(Err(self.not_offered(name)), Vec::new());
        }
        let marked = serde_json::from_str::<Value>(source)
            .ok()
            .filter(|args| args.get(UNREADABLE).is_some());
        if marked.as_ref().is_some_and(|args| args[CUT] == true) {
            return ToolResult::new(
                Err(t!(
                    "模型的回复在写这次调用的参数时达到了输出上限，调用被截断，没有执行。请把长内容分几次写：先用 write_file 写入前几百行，之后每一部分都用 write_file 并把 append 设为 true；大的修改请拆成几次较小的 edit_file",
                    "The model's reply reached its output limit while writing this call's arguments, so the call was cut off and did not run. Write long content in parts: write_file with the first few hundred lines, then write_file with append set to true for each further part; split a large change into several smaller edit_file calls"
                )
                .into()),
                Vec::new(),
            );
        }
        if marked.is_some() {
            return ToolResult::new(
                Err(t!(
                    "这次调用的参数不是有效的 JSON，即使重新请求一次也是如此，所以没有执行。请把参数重新写成一个 JSON 对象，注意转义字符串中的引号和换行；很长的文件请分几次用 write_file 写入，之后的部分把 append 设为 true",
                    "This call's arguments were not valid JSON, even when asked for again, so it did not run. Write them again as one JSON object, with the quotes and newlines in strings escaped; write a long file in parts with write_file, with append set to true for each part after the first"
                )
                .into()),
                Vec::new(),
            );
        }
        // Taken before the session's first tool of any kind, so a repository the file
        // tools lay out is not taken for one that was there before. A chat without a
        // workspace has neither files nor commands.
        if !self.0.connectors_only {
            self.0
                .git_baseline
                .get_or_init(|| git_guard::baseline(&self.0.workspace.root));
        }
        if matches!(name, "start_process" | "run_command")
            && !self.0.disabled.locked().contains("terminal")
        {
            // Probed as commands now run, which the settings of this request decide.
            let mut workspace = self.0.workspace.clone();
            workspace.network = self.0.network.locked().clone();
            if let Err(reason) = self.check_shell(&workspace).await {
                return ToolResult::new(Err(reason), Vec::new());
            }
        }
        if !self.allowed(name) {
            return unavailable();
        }
        let mut args = match crate::workspace::tools::arguments(source) {
            Ok(args) => args,
            // A patch given as the whole arguments, with no JSON around it.
            Err(_) if name == "apply_patch" && patch::looks_like(source) => {
                json!({ "patch": source })
            }
            Err(error) => return ToolResult::new(Err(error), Vec::new()),
        };
        // Read as meant and checked before it is shown for approval, so that what is
        // approved is what runs, and nobody is asked about a call that cannot run.
        let mut name = name;
        if let Some(meant) = self.meant(name, &args) {
            name = meant.tool;
            args = meant.args;
            notes.extend(meant.notes);
        }
        if let Some(tool) = catalog::get(name) {
            if let Err(error) = calls::check(tool, &mut args, notes) {
                return ToolResult::new(Err(error), Vec::new());
            }
        } else if let Some(tool) = self.remote(name) {
            catalog::fit(&tool.definition["parameters"], &mut args);
        }
        // A name may look like one on the internet and lead here all the same.
        let local = local_page(name, &args)
            || name == "fetch_url"
                && crate::workspace::tools::leads_inside(args["url"].as_str().unwrap_or_default())
                    .await;
        if local && self.0.disabled.locked().contains("terminal") {
            return ToolResult::new(
                Err(t!(
                    "这个对话里命令已关闭；本机或局域网上的地址按命令对待，同样不能访问",
                    "Commands are off in this chat, and an address on this computer or the local network counts as one"
                )
                .into()),
                Vec::new(),
            );
        }
        let also = match self.stands_for(name, &args) {
            Ok(also) => also,
            Err(error) => return ToolResult::new(Err(error), Vec::new()),
        };
        // The rules of a folder that the model had not read when it made this call: one
        // that only reads brings them along, and any other waits for them, before anyone
        // is asked.
        let mut rules = None;
        if catalog::get(name).is_some() {
            match self.new_rules(name, &args) {
                Ok(new) => rules = new,
                Err(error) => return ToolResult::new(Err(error), Vec::new()),
            }
        }
        let rules = match rules {
            Some(rules) if !catalog::reads_only(name) => {
                let mut paused = json!({
                    "status": "instructions_loaded",
                    "action_performed": false,
                    "next_action": "Nothing was done yet: read the rules of its folder, then repeat the call, changed where they ask for it.",
                });
                match rules.is_empty() {
                    true => paused["note"] = "They came with another call of this round.".into(),
                    false => paused["folder_rules"] = rules.into(),
                }
                return ToolResult::new(Ok(paused), Vec::new());
            }
            rules => rules.unwrap_or_default(),
        };
        // Nor is anyone asked about a patch that does not fit the files as they are.
        if name == "apply_patch"
            && self.asks_for(name, &also, local, interaction.map(|i| i.request))
            && let Err(error) = self.0.workspace.patched(&args)
        {
            return ToolResult::new(Err(error), Vec::new());
        }
        if let Err(error) = self.approve(name, &args, &also, local, interaction).await {
            return ToolResult::new(Err(error), Vec::new());
        }
        if name == "start_process" && self.native_commands() {
            self.0.native_process.store(true, Ordering::Relaxed);
        }
        if let Some(result) = self
            .0
            .knowledge
            .locked()
            .execute(&self.0.workspace, name, &args)
        {
            return ToolResult::new(result, Vec::new());
        }
        if super::mcp::is_remote(name) {
            let images = self.0.images.load(Ordering::Relaxed);
            let result = match self.remote(name) {
                Some(tool) => tokio::select! {
                    biased;
                    _ = closed.changed() => Err(t!("工具会话已关闭", "The tool session is closed").into()),
                    result = tool.call(args, images) => result,
                },
                None => Err(tf!(
                    "MCP 工具不可用：{name}",
                    "MCP tool unavailable: {name}"
                )),
            };
            let (result, image) = match result {
                Ok((output, image)) => (Ok(output), image),
                Err(error) => (Err(error), None),
            };
            let mut result = ToolResult::new(result, Vec::new());
            result.image = image;
            return result;
        }
        if name == "fetch_url" {
            args[crate::workspace::tools::INSIDE] = local.into();
        }
        let foreground = (name == "run_command").then(|| {
            self.0.commands.fetch_add(1, Ordering::AcqRel);
            self.watch_processes();
            Running(&self.0.commands)
        });
        let stop = Stop::default();
        let changes = matches!(
            catalog::group(name),
            Some("file-editor" | "file-organizer" | "file-delete" | "authoring")
        );
        let (mut result, put_back) = if changes {
            // Neither a stop, see `finish_change`, nor the end of the session leaves it
            // untold what a change did. Named first, a stop finds it while it waits for
            // one of an earlier request.
            *self.0.change.locked() = stop.clone();
            let _changing = self.0.changing.lock().await;
            // A file tool writes from Janus, outside the sandbox that keeps the
            // repository's own config and hooks read-only; what changes there while it
            // writes is undone.
            let own = git_guard::own(&self.0.workspace.root);
            let result = self
                .execute_host(name, &args, interaction, stop, progress)
                .await;
            let put_back = git_guard::put_back_own(&self.0.workspace.root, &own);
            (result, put_back)
        } else {
            let work = self.execute_host(name, &args, interaction, stop, progress);
            let result = tokio::select! {
                biased;
                _ = closed.changed() => ToolResult::new(
                    Err(t!("工具会话已关闭", "The tool session is closed").into()),
                    Vec::new(),
                ),
                result = work => result,
            };
            (result, Vec::new())
        };
        drop(foreground);
        if COMMAND_TOOLS.contains(&name) || FILE_WRITES.contains(&name) || !put_back.is_empty() {
            if name == "start_process" {
                self.watch_processes();
            }
            let mut disabled = put_back;
            disabled.extend(self.sweep_git(true));
            if !disabled.is_empty() {
                result.add(
                    "git_settings_disabled",
                    json!({
                        "items": disabled,
                        "reason": "Git would run these whenever the user or an editor runs git here, outside Janus and without asking, so Janus commented them out or renamed them. Tell the user if the task needed them; they can re-enable them by hand.",
                    }),
                );
            }
        }
        if !rules.is_empty() {
            result.add("folder_rules", rules.into());
        }
        result
    }

    fn new_rules(&self, name: &str, args: &Value) -> Result<Option<Vec<Value>>, String> {
        let scoped;
        let args = if name == "create_skill" {
            let name = args["name"]
                .as_str()
                .ok_or(t!("缺少技能名称", "Missing skill name"))?;
            crate::workspace::knowledge::Skill::validate_metadata(
                name,
                args["description"].as_str().unwrap_or(""),
            )?;
            scoped = json!({"path":format!(".janus/skills/{name}/SKILL.md")});
            &scoped
        } else if name == "apply_patch" {
            let paths = patch::outline(args)?.paths.into_iter();
            let named: Vec<Value> = paths.map(|path| json!({ "path": path })).collect();
            scoped = json!({ "edits": named });
            &scoped
        } else {
            args
        };
        let mut knowledge = self.0.knowledge.locked();
        knowledge.new_rules(&self.0.workspace, args)
    }

    async fn execute_host(
        &self,
        name: &str,
        args: &Value,
        interaction: Option<&Interaction>,
        stop: Stop,
        progress: impl FnMut(&str),
    ) -> ToolResult {
        if *self.0.closed.borrow() {
            return ToolResult::new(
                Err(t!(
                    "工具会话已关闭，请重新开始任务",
                    "The tool session is closed. Start the task again"
                )
                .into()),
                Vec::new(),
            );
        }
        if !matches!(
            name,
            "start_process"
                | "read_process_output"
                | "send_process_input"
                | "stop_process"
                | "list_processes"
                | "ask_user"
        ) {
            let mut workspace = self.0.workspace.clone();
            workspace.network = self.0.network.locked().clone();
            let result = workspace
                .execute_until(name, &args.to_string(), stop, progress)
                .await;
            if name == "create_skill" && result.change.is_some() {
                self.0
                    .knowledge
                    .locked()
                    .refresh_authored_skills(&workspace);
            }
            return result;
        }
        ToolResult::new(
            self.control(name, args.clone(), interaction).await,
            Vec::new(),
        )
    }
    async fn control(
        &self,
        name: &str,
        args: Value,
        interaction: Option<&Interaction>,
    ) -> Result<Value, String> {
        match name {
            "ask_user" => {
                let prompt: QuestionPrompt = serde_json::from_value(args)
                    .map_err(|e| tf!("问题参数无效：{e}", "Invalid question arguments: {e}"))?;
                prompt.validate()?;
                let i = interaction.ok_or(t!(
                    "当前调用没有可交互的用户界面",
                    "This call has no interactive interface"
                ))?;
                let (reply, receiver) = oneshot::channel();
                (i.emit)(Event::Question {
                    chat: i.chat,
                    request: i.request,
                    session: self.id(),
                    prompt: prompt.clone(),
                    reply,
                });
                let answer: QuestionReply = receiver
                    .await
                    .map_err(|_| t!("用户提问已取消", "The question was cancelled"))?;
                prompt.validate_reply(&answer)?;
                // What was asked stands in the call.
                Ok(json!({"answers":answer.answers,"skipped":answer.skipped}))
            }
            _ => {
                let notify = if let Some(i) = interaction {
                    let emit = i.emit.clone();
                    Arc::new(move || emit(Event::TerminalChanged)) as Arc<dyn Fn() + Send + Sync>
                } else {
                    Arc::new(|| {})
                };
                self.terminals().execute(name, &args, notify).await
            }
        }
    }
}

#[cfg(test)]
mod tests;

/// What it is kept under that a tool was allowed for the chat to do what another does
/// too: that says nothing of the other tool itself.
fn trust_as(name: &str, other: &str) -> String {
    format!("{name}\n{other}")
}

/// Whether a call fetches a page on this computer or the local network, such as a
/// development server's or a router's: a plain GET there can change something, and what
/// comes back can be sent on anywhere, so it is asked for, and turned off, as a command.
fn local_page(name: &str, args: &Value) -> bool {
    name == "fetch_url"
        && args["url"]
            .as_str()
            .and_then(|url| reqwest::Url::parse(url.trim()).ok())
            .filter(|url| matches!(url.scheme(), "http" | "https"))
            .is_some_and(|url| !crate::workspace::tools::public(&url))
}

/// What an approval shows of a call: each argument, its text as it reads rather than
/// escaped, so a command's lines show as lines. A very long call keeps its start and its
/// end, where a harmful part could otherwise hide past a cut.
fn approval_detail(args: &Value) -> String {
    const SHOWN: usize = 24_000;
    let detail = match args.as_object() {
        Some(fields) => fields
            .iter()
            .map(|(key, value)| match value {
                Value::String(text) if text.contains('\n') => format!("{key}:\n{text}"),
                Value::String(text) => format!("{key}: {text}"),
                other => format!("{key}: {other}"),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        None => serde_json::to_string_pretty(args).unwrap_or_default(),
    };
    let Some((head, tail)) = janus_context::byte_ends(&detail, SHOWN * 3 / 4, SHOWN / 4) else {
        return detail;
    };
    tf!(
        "{}\n\n[… 中间省略 {} 字节 …]\n\n{}",
        "{}\n\n[… {} bytes left out here …]\n\n{}",
        head,
        detail.len() - head.len() - tail.len(),
        tail
    )
}

async fn probe_shell(workspace: &Workspace) -> Result<(), String> {
    let native = workspace.network.native_commands();
    let backend = match std::env::consts::OS {
        "windows" if native => "Windows PowerShell",
        "windows" => "WSL2/Bubblewrap",
        "linux" => "Bubblewrap",
        "macos" => "sandbox-exec",
        other => other,
    };
    // Exercise the actual launch, isolation and output path before giving it user input.
    // It changes no files, so it needs no snapshots around it.
    let mut workspace = workspace.clone();
    workspace.snapshots = None;
    workspace.outputs = None;
    // Windows PowerShell has no printf. It, and WSL, whose virtual machine may have to
    // start first, can take a while the first time: a probe given up on too soon leaves
    // the chat without commands until the next is tried.
    let probe = if native {
        r#"{"command":"[Console]::Out.Write('janus-shell-ready')","timeout_ms":60000}"#
    } else if cfg!(windows) {
        r#"{"command":"printf janus-shell-ready","timeout_ms":60000}"#
    } else {
        r#"{"command":"printf janus-shell-ready","timeout_ms":10000}"#
    };
    let result = workspace.execute_async("run_command", probe, |_| {}).await;
    let response: Value = serde_json::from_str(&result.output)
        .map_err(|_| t!("沙箱探测结果无效", "Invalid sandbox probe result"))?;
    let ready = response["exit_code"] == 0
        && response["stdout"] == "janus-shell-ready"
        && response.get("error").is_none();
    crate::trace::event(
        || json!({"event":"environment_probe","backend":backend,"ready":ready,"exit_code":response["exit_code"],"timed_out":response["timed_out"]}),
    );
    if ready {
        return Ok(());
    }
    let detail = ["stderr", "stdout", "error"]
        .into_iter()
        .filter_map(|key| response[key].as_str())
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or(t!("缺少启动确认", "Missing startup confirmation"));
    let detail = detail.chars().take(350).collect::<String>();
    if native {
        return Err(tf!(
            "Windows PowerShell 无法运行命令：{detail}。修复后半分钟内会再试。",
            "Windows PowerShell cannot run commands: {detail}. Fix it; commands are tried again in half a minute."
        ));
    }
    Err(unavailable(backend, &detail, cfg!(windows)))
}

/// Why the sandbox cannot run commands; on Windows, where WSL is often not installed,
/// also the setting that runs them without it, which the user may not know of.
fn unavailable(backend: &str, detail: &str, windows: bool) -> String {
    let mut reason = tf!(
        "{backend} 沙箱不可用：{detail}。修复后半分钟内会再试。",
        "The {backend} sandbox is unavailable: {detail}. Fix it; commands are tried again in half a minute."
    );
    // The reason for a missing WSL names the setting already.
    if windows && !detail.contains(t!("工作区与工具", "Workspace and tools")) {
        reason.push_str(t!(
            "没有 WSL 时，可以在“设置 → 工作区与工具”中勾选“不使用 WSL，直接在 PowerShell 中运行命令”：命令不经沙箱运行，每条都会先询问。请告诉用户这一点。",
            " Without WSL, Settings → Workspace and tools → “Run commands in PowerShell, without WSL” runs them with no sandbox, each asking first; tell the user so."
        ));
    }
    reason
}
