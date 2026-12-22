//! Tool servers over the Model Context Protocol: local programs that exchange JSON-RPC
//! messages, one per line, on their standard input and output.
//!
//! A server is started the first time a chat needs it, kept for the other chats of that
//! workspace (or of no workspace), and stopped when it leaves the settings or Janus quits.
//! It runs as the user, outside the command sandbox, as in other MCP clients.

use crate::domain::{
    attachment::Attachment,
    settings::{NetworkSettings, mcp::McpServer},
    tool::ToolBehavior,
    transcript::PICTURE_FOLLOWS,
};
use janus::core::Lock;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    sync::{mpsc, oneshot, watch},
};

const PROTOCOL_VERSION: &str = "2025-06-18";
/// A server run through `npx` or `uvx` may download its package first.
const START_TIMEOUT: Duration = Duration::from_secs(90);
const LIST_TIMEOUT: Duration = Duration::from_secs(30);
const CALL_TIMEOUT: Duration = Duration::from_secs(600);
/// How long a request waits for servers still starting; they go on starting, and their
/// tools join the next request.
const REQUEST_WAIT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });
/// How soon a server that never got going is started again, so a broken one does not
/// hold up every request. One that stopped after working starts again at once.
const RETRY_AFTER: Duration = Duration::from_secs(60);
/// What one tool's description may add to every request.
const DESCRIPTION_CHARS: usize = 2000;
/// What a failed server's standard error adds to its reason.
const STDERR_CHARS: usize = 600;
/// The largest message a server may send, pictures included; a server that writes more
/// without ending it is taken to have gone wrong, rather than filling the memory.
pub(super) const MAX_MESSAGE: usize = 64 << 20;

pub(super) fn too_large() -> String {
    tf!(
        "服务器发来的一条消息超过了 {} MiB",
        "The server sent a message larger than {} MiB",
        MAX_MESSAGE >> 20
    )
}
const PREFIX: &str = "mcp__";

type Reply = oneshot::Sender<Result<Value, String>>;

enum Outgoing {
    Request {
        /// Unique across servers, so a cancellation names exactly one request.
        id: u64,
        method: &'static str,
        params: Value,
        reply: Reply,
    },
    Notification {
        method: &'static str,
        params: Value,
    },
}

/// Where a server is, for the settings page.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum State {
    Starting,
    Ready { tools: usize },
    Failed(String),
}

struct Shared {
    /// The server's name in the settings.
    name: String,
    /// Whether the server works for a workspace, offered as its root; a server for chats
    /// without one is told of no root, so it keeps to the folders it was set up with.
    rooted: bool,
    state: watch::Sender<State>,
    /// Whether it has ever been ready.
    worked: AtomicBool,
    /// Whether a request already waited for it in full while it started: the next ones
    /// go without it rather than each stall as long.
    outwaited: AtomicBool,
    /// When it last failed.
    failed_at: Mutex<Option<Instant>>,
    /// Why requests went without it, each said once until it works: kept when it is
    /// started again, so one failing the same way each time is not told of each time.
    told: Mutex<std::collections::HashSet<String>>,
    tools: Mutex<Vec<Value>>,
    /// Set when the server says its tools changed; they are listed again before the next request.
    stale: AtomicBool,
    /// Set when the server leaves the settings, or they change: its connection ends then,
    /// even while a chat still holds it, and it is not started again for that chat.
    closed: watch::Sender<bool>,
}

impl Shared {
    fn fail(&self, reason: String) {
        *self.failed_at.locked() = Some(Instant::now());
        self.state.send_replace(State::Failed(reason));
    }
    fn closed(&self) -> bool {
        *self.closed.borrow()
    }
}

/// One running server, shared by the chats of a workspace.
pub(crate) struct Server {
    config: McpServer,
    /// Its address with `${VAR}` and the like filled in, which sign-ins are kept under.
    address: String,
    outgoing: mpsc::UnboundedSender<Outgoing>,
    shared: Arc<Shared>,
    started: Instant,
}

/// A server's tool as the model sees it.
pub(crate) struct RemoteTool {
    pub definition: Value,
    /// The server, or the one started in its place after it stopped during the request.
    server: Mutex<Arc<Server>>,
    root: PathBuf,
    network: NetworkSettings,
    tool: String,
}

type Key = (PathBuf, McpServer);
static SERVERS: LazyLock<Mutex<HashMap<Key, Arc<Server>>>> = LazyLock::new(Default::default);

/// The programs of servers still running, by process id, with their servers' names:
/// their threads end with Janus, so what is left when it quits is ended here.
static PROGRAMS: LazyLock<Mutex<HashMap<u32, String>>> = LazyLock::new(Default::default);

/// A program in `PROGRAMS` while its server's thread looks after it.
struct Running(Option<u32>);

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            PROGRAMS.locked().remove(&pid);
        }
    }
}
/// The server and tool each name offered stands for, as the interface shows them: the
/// name may have lost characters, as one in Chinese does.
static OFFERED: LazyLock<Mutex<HashMap<String, (String, String)>>> =
    LazyLock::new(Default::default);

/// The tools of the enabled servers, started for this workspace when first needed or
/// again after they stopped. A server that fails is left out; the settings page says why.
pub(crate) async fn connect(
    root: &Path,
    configs: &[McpServer],
    network: &NetworkSettings,
) -> Vec<RemoteTool> {
    let servers: Vec<(&McpServer, Arc<Server>)> = configs
        .iter()
        .filter(|config| !config.disabled)
        .map(|config| (config, server(root, config, network)))
        .collect();
    let mut tools = Vec::new();
    let now = tokio::time::Instant::now();
    let deadline = now + REQUEST_WAIT;
    for (config, server) in servers {
        let wait = !server.shared.outwaited.load(Ordering::Relaxed);
        if let Err(error) = server.ready(deadline, wait).await {
            crate::trace::event(
                || json!({"event":"mcp_unavailable","server":server.config.name,"error":error}),
            );
            if server.shared.told.locked().insert(error.clone()) {
                tell(root, server.config.name.clone(), error);
            }
            continue;
        }
        server.shared.told.locked().clear();
        let listed = server.shared.tools.locked().clone();
        // A tool a server lists twice is offered once.
        let mut names = std::collections::HashSet::new();
        for tool in listed {
            let Some(name) = tool["name"].as_str().filter(|n| !n.is_empty()) else {
                continue;
            };
            if config.disabled_tools.contains(name) || !names.insert(name.to_owned()) {
                continue;
            }
            let Some(exposed) = offered_name(&server.config.name, name, |exposed| {
                tools
                    .iter()
                    .any(|t: &RemoteTool| t.definition["name"] == exposed)
            }) else {
                continue;
            };
            OFFERED.locked().insert(
                exposed.clone(),
                (server.config.name.clone(), name.to_owned()),
            );
            tools.push(RemoteTool {
                definition: definition(&exposed, &server.config.name, &tool),
                server: Mutex::new(server.clone()),
                root: root.to_path_buf(),
                network: network.clone(),
                tool: name.into(),
            });
        }
    }
    tools
}

impl RemoteTool {
    pub(crate) fn name(&self) -> &str {
        self.definition["name"].as_str().unwrap_or_default()
    }
    /// The tool as its server knows it: its server's name and its own, which stay the
    /// same when the name it is offered under changes, as it does once another tool
    /// that read the same is switched off.
    pub(crate) fn identity(&self) -> String {
        format!("{}\n{}", self.live().config.name, self.tool)
    }
    fn live(&self) -> Arc<Server> {
        self.server.locked().clone()
    }
    /// The server to call: one that stopped since the request began, as a program that
    /// crashed or a connection a proxy closed while idle, is started again rather than
    /// failing every later call of the request. One taken out of the settings is not.
    async fn running(&self) -> Result<Arc<Server>, String> {
        let current = self.live();
        let failed = matches!(*current.shared.state.borrow(), State::Failed(_));
        if !failed {
            return Ok(current);
        }
        // Closed, it was started again by another chat or left the settings, where none
        // is in its place. The one in its place is taken by the usual rules, which start
        // it again too if it failed in turn.
        let key = (self.root.clone(), current.config.running());
        if current.shared.closed() && !SERVERS.locked().contains_key(&key) {
            return Ok(current);
        }
        let fresh = server(&self.root, &current.config, &self.network);
        fresh
            .ready(tokio::time::Instant::now() + START_TIMEOUT, true)
            .await
            .map_err(|error| fresh.told(&error))?;
        *self.server.locked() = fresh.clone();
        Ok(fresh)
    }
    /// The tool's result; with `images`, the first picture it returned, for the model to
    /// look at after the round.
    pub(crate) async fn call(
        &self,
        arguments: Value,
        images: bool,
    ) -> Result<(Value, Option<Attachment>), String> {
        let server = self.running().await?;
        let result = request(
            &server.outgoing,
            "tools/call",
            json!({"name": self.tool, "arguments": arguments}),
            CALL_TIMEOUT,
        )
        .await
        .map_err(|error| server.reason(error))?;
        // The first picture that reads goes along; a failed call sends none.
        let mut picture = None;
        let mut sizes: HashMap<usize, Result<Value, String>> = HashMap::new();
        let failed = result["isError"].as_bool() == Some(true);
        let items = result["content"].as_array().cloned().unwrap_or_default();
        for (index, item) in items.into_iter().enumerate() {
            if !images || failed || picture.is_some() || item["type"] != "image" {
                continue;
            }
            let name = format!("{} {}", server.config.name, self.tool);
            // Decoding and scaling a large screenshot takes a while; the request goes on
            // being answered meanwhile.
            let read = tokio::task::spawn_blocking(move || read_picture(&item, name))
                .await
                .unwrap_or_else(|_| Err(t!("无法读取图片", "Could not read the image").into()));
            sizes.insert(
                index,
                read.map(|(attachment, size)| {
                    picture = Some(attachment);
                    size
                }),
            );
        }
        let output = output(&result, |index| sizes.remove(&index))?;
        Ok((output, picture))
    }

    /// The result as text, as a model that takes no pictures gets it.
    #[cfg(test)]
    pub(crate) async fn run(&self, arguments: Value) -> Result<Value, String> {
        self.call(arguments, false).await.map(|(output, _)| output)
    }
}

/// A picture in a tool's result, as the model is sent it, with its size.
fn read_picture(item: &Value, name: String) -> Result<(Attachment, Value), String> {
    let data = item["data"].as_str().unwrap_or_default();
    // Base64 takes four characters for three bytes.
    if data.len() > MAX_PICTURE / 3 * 4 + 1024 {
        return Err(t!("图片超过 20 MiB", "The image exceeds 20 MiB").into());
    }
    let bytes = base64_bytes(data).ok_or(t!("图片数据无效", "The image data is not valid"))?;
    crate::workspace::tools::image::picture(bytes, name)
}

/// The largest picture a tool may return.
const MAX_PICTURE: usize = 20 << 20;

/// Base64 as servers send it: padded or not, wrapped in lines, URL-safe, or as a data URL.
fn base64_bytes(data: &str) -> Option<Vec<u8>> {
    use base64::{
        Engine as _, alphabet,
        engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
    };
    let data = data.trim();
    let data = data
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(','))
        .map_or(data, |(_, data)| data);
    let compact: String = data.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let config =
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent);
    [alphabet::STANDARD, alphabet::URL_SAFE]
        .iter()
        .find_map(|alphabet| GeneralPurpose::new(alphabet, config).decode(&compact).ok())
}

/// Stops the servers that are no longer configured, or whose configuration changed.
/// Turning one of a server's tools off or on leaves it running.
pub(crate) fn retain(configs: &[McpServer]) {
    // Tests running alongside have servers of their own, theirs to stop.
    if cfg!(test) {
        return;
    }
    stop(|_, config| !wanted(configs, config));
}

fn wanted(configs: &[McpServer], running: &McpServer) -> bool {
    !running.disabled && configs.iter().any(|config| config.running() == *running)
}

/// Stops the servers at `url`, so the next request connects again, after signing in or out.
pub(crate) fn reconnect(url: &str) {
    let configs: Vec<McpServer> = SERVERS
        .locked()
        .values()
        .filter(|server| server.address == url || server.config.url == url)
        .map(|server| server.config.clone())
        .collect();
    stop(|_, config| configs.contains(config));
}

/// The address a remote server was reached at, which its sign-in is kept under: with
/// `${VAR}` and the like filled in as it started, or as written until it has.
pub(crate) fn address(config: &McpServer) -> String {
    if !config.url.contains("${") {
        return config.url.clone();
    }
    let servers = SERVERS.locked();
    servers
        .values()
        .filter(|server| server.config.name == config.name && server.config.url == config.url)
        .max_by_key(|server| server.started)
        .map(|server| server.address.clone())
        .filter(|address| !address.is_empty())
        .unwrap_or_else(|| config.url.clone())
}

/// Stops the servers started for `root`, once no chat works there: each holds its
/// program, and what that started, until Janus quits otherwise.
pub(crate) fn stop_root(root: &Path) {
    // Tests running alongside share the servers kept for no folder.
    if cfg!(test) && root.as_os_str().is_empty() {
        return;
    }
    stop(|running, _| running == root);
}

/// Whether a server is kept for `root`.
#[cfg(test)]
pub(crate) fn serves(root: &Path) -> bool {
    SERVERS.locked().keys().any(|(running, _)| running == root)
}

/// Stops every server, when Janus quits. Their threads end with Janus, so a program
/// that has not ended on its own a moment after its input closes is ended here, with
/// what it started.
pub(crate) fn shutdown() {
    stop(|_, _| true);
    end_programs(|_| true, Duration::from_secs(1));
}

/// Waits up to `grace` for the programs of the servers `named` to end, then ends those
/// still running.
fn end_programs(named: impl Fn(&str) -> bool, grace: Duration) {
    let left = || -> Vec<u32> {
        PROGRAMS
            .locked()
            .iter()
            .filter(|(_, name)| named(name))
            .map(|(pid, _)| *pid)
            .collect()
    };
    let deadline = Instant::now() + grace;
    while !left().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    for pid in left() {
        end_tree(pid);
    }
}

/// Ends a server's program and what it started: its process group on Unix, as it was
/// started in one of its own, and its process tree on Windows, where `npx.cmd` or
/// `uvx.exe` is only the launcher of the program that serves.
fn end_tree(pid: u32) {
    #[cfg(unix)]
    if let Ok(group) = i32::try_from(pid) {
        // SAFETY: the program was started in a group of its own, whose id is its pid;
        // a negative pid signals that group.
        unsafe {
            libc::kill(-group, libc::SIGKILL);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(0x0800_0000)
            .status();
    }
}

fn stop(matches: impl Fn(&Path, &McpServer) -> bool) {
    // Its connection ends now, though a chat may still hold the server until its next
    // request; its thread then ends, and the program is killed.
    SERVERS.locked().retain(|(root, config), server| {
        let stopping = matches(root, config);
        if stopping {
            server.shared.closed.send_replace(true);
        }
        !stopping
    });
}

/// The servers requests in a folder went without, by name and why, until the app takes
/// them to say so: the model is only offered the tools it has, and would otherwise just
/// say it has none for the task.
static WENT_WITHOUT: LazyLock<Mutex<HashMap<PathBuf, Vec<Reason>>>> =
    LazyLock::new(Default::default);
/// A server's name, and why a request went without it.
type Reason = (String, String);
const MAX_TOLD: usize = 8;

/// The servers requests in `root` went without since last asked, by name and why; an
/// empty name stands for all of them.
pub(crate) fn went_without(root: &Path) -> Vec<Reason> {
    WENT_WITHOUT.locked().remove(root).unwrap_or_default()
}

/// Has a request in `root` say it went without every MCP tool, and why: the model took
/// none.
pub(crate) fn went_without_tools(root: &Path, why: String) {
    tell(root, String::new(), why);
}

fn tell(root: &Path, server: String, why: String) {
    let mut without = WENT_WITHOUT.locked();
    let told = without.entry(root.to_path_buf()).or_default();
    if told.len() < MAX_TOLD {
        told.push((server, why));
    }
}

/// The servers a request in `root` waits for, by name: those still starting that have
/// not yet kept a request waiting for its whole time, after which none waits for them.
pub(crate) fn starting(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = SERVERS
        .locked()
        .iter()
        .filter(|((at, _), server)| {
            at == root
                && !server.shared.outwaited.load(Ordering::Relaxed)
                && matches!(*server.shared.state.borrow(), State::Starting)
        })
        .map(|((_, config), _)| config.name.clone())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// The latest state of each server by name, across workspaces.
pub(crate) fn states() -> HashMap<String, State> {
    let servers = SERVERS.locked();
    let mut latest: HashMap<String, &Arc<Server>> = HashMap::new();
    for server in servers.values() {
        let entry = latest.entry(server.config.name.clone()).or_insert(server);
        if server.started > entry.started {
            *entry = server;
        }
    }
    latest
        .into_iter()
        .map(|(name, server)| (name, server.shared.state.borrow().clone()))
        .collect()
}

/// The tools the server named `name` listed when it last started, by name and description,
/// for the settings page; empty until it has started.
pub(crate) fn tools(name: &str) -> Vec<(String, String)> {
    let servers = SERVERS.locked();
    let Some(server) = servers
        .values()
        .filter(|server| server.config.name == name)
        .max_by_key(|server| server.started)
    else {
        return Vec::new();
    };
    let listed = server.shared.tools.locked();
    listed
        .iter()
        .filter_map(|tool| {
            let name = tool["name"].as_str().filter(|n| !n.is_empty())?;
            let description = tool["description"].as_str().unwrap_or_default();
            Some((name.to_owned(), description.trim().to_owned()))
        })
        .collect()
}

/// How the interface shows a call to a server's tool.
pub(crate) fn behavior(name: &str) -> Option<ToolBehavior> {
    let (server, tool) = name.strip_prefix(PREFIX)?.split_once("__")?;
    let label = match OFFERED.locked().get(name) {
        Some((server, tool)) => format!("{server} · {tool}"),
        None => format!("{server} · {tool}"),
    };
    Some(ToolBehavior {
        label,
        icon: crate::domain::tool::ToolIcon::Sparkle,
        ..Default::default()
    })
}

pub(crate) fn is_remote(name: &str) -> bool {
    name.starts_with(PREFIX)
}

fn server(root: &Path, config: &McpServer, network: &NetworkSettings) -> Arc<Server> {
    let config = &config.running();
    let key = (root.to_path_buf(), config.clone());
    let running = |servers: &HashMap<(PathBuf, McpServer), Arc<Server>>| {
        let server = servers.get(&key)?;
        let failed = matches!(*server.shared.state.borrow(), State::Failed(_));
        let worked = server.shared.worked.load(Ordering::Relaxed);
        // Counted from the failure: a server that took long to fail is not tried again at
        // once, to hold up the next request as long.
        let recently =
            (*server.shared.failed_at.locked()).is_some_and(|at| at.elapsed() < RETRY_AFTER);
        (!failed || (!worked && recently)).then(|| server.clone())
    };
    if let Some(server) = running(&SERVERS.locked()) {
        return server;
    }
    // `${VAR}` and the like are filled in as the server starts, so a secret can stay in
    // the environment rather than the settings; one that cannot be is why it failed.
    // Both may wait for the login shell or the system's proxy settings, so the servers
    // stay unlocked meanwhile: the settings page reads their states every frame.
    let filled = resolved(config, root);
    let proxy = match &filled {
        Ok(filled) if filled.url.is_empty() => network.tool_environment().unwrap_or_default(),
        _ => Vec::new(),
    };
    let mut servers = SERVERS.locked();
    if let Some(server) = running(&servers) {
        return server;
    }
    let rooted = !root.as_os_str().is_empty();
    let launched = config.clone();
    let root = root.to_path_buf();
    let config = match filled {
        Ok(config) => config,
        Err(error) => {
            let server = launch(
                launched,
                String::new(),
                rooted,
                Box::new(|_, _, _| Box::pin(async { error })),
            );
            replace(&mut servers, key, &server);
            return server;
        }
    };
    let config_address = config.url.clone();
    let serve: Serve = if config.url.is_empty() {
        Box::new(move |receiver, sender, shared| {
            let directory = root.clone();
            let connect = move || {
                let mut child = command(&config, &directory, &proxy)
                    .spawn()
                    .map_err(|error| {
                        let folder = working_directory(&config, &directory);
                        if folder.is_dir() {
                            spawn_error(&config.command, &error)
                        } else {
                            tf!(
                                "“{}”的工作目录 {} 不存在",
                                "The working folder {1} of \"{0}\" does not exist",
                                config.name,
                                folder.display()
                            )
                        }
                    })?;
                let stdin = child.stdin.take().ok_or("stdin")?;
                let stdout = child.stdout.take().ok_or("stdout")?;
                let stderr = child.stderr.take().ok_or("stderr")?;
                Ok(Connection {
                    reader: Box::new(stdout),
                    writer: Box::new(stdin),
                    stderr: Some(Box::new(stderr)),
                    child: Some(child),
                })
            };
            Box::pin(async move { serve(connect, root, receiver, sender, &shared).await })
        })
    } else if config.sse {
        let network = network.clone();
        Box::new(move |receiver, sender, shared| {
            let connect = move || sse::connect(&config, &network);
            Box::pin(async move { serve(connect, root, receiver, sender, &shared).await })
        })
    } else {
        let network = network.clone();
        Box::new(move |receiver, sender, shared| {
            Box::pin(async move {
                match http::serve(&config, &network, &root, receiver, sender, shared.clone()).await
                {
                    http::Served::Ended(reason) => reason,
                    http::Served::Older(receiver, sender, first) => {
                        let connect = move || sse::connect(&config, &network);
                        let reason = serve(connect, root, receiver, sender, &shared).await;
                        // A server that never worked this way either may well speak the
                        // newer one after all: what it answered there is said too.
                        match shared.worked.load(Ordering::Relaxed) {
                            true => reason,
                            false => tf!(
                                "{first}；改用旧的 SSE 方式也没有连上：{reason}",
                                "{first}; the older SSE transport did not work either: {reason}"
                            ),
                        }
                    }
                }
            })
        })
    };
    let server = launch(launched, config_address, rooted, serve);
    replace(&mut servers, key, &server);
    server
}

/// Puts `server` in the place of a server that failed, which is closed: a chat that still
/// holds that one takes this one instead of starting yet another, and takes none once
/// the server is out of the settings.
fn replace(servers: &mut HashMap<Key, Arc<Server>>, key: Key, server: &Arc<Server>) {
    if let Some(old) = servers.insert(key, server.clone()) {
        // One that never got going, started again, is not waited for again either.
        if !old.shared.worked.load(Ordering::Relaxed)
            && old.shared.outwaited.load(Ordering::Relaxed)
        {
            server.shared.outwaited.store(true, Ordering::Relaxed);
        }
        let told = std::mem::take(&mut *old.shared.told.locked());
        *server.shared.told.locked() = told;
        old.shared.closed.send_replace(true);
    }
}

/// The configuration with its placeholders filled in, as other clients write them:
/// `${VAR}` or `${env:VAR}` from the environment (the login shell's, too, for an app
/// opened from the Finder), `${VAR:-default}`, and `${workspaceFolder}`.
fn resolved(config: &McpServer, root: &Path) -> Result<McpServer, String> {
    let fill = |text: &str| expand(text, root, &config.name);
    let mut config = config.clone();
    config.command = fill(&config.command)?;
    config.cwd = fill(&config.cwd)?;
    config.url = fill(&config.url)?;
    for arg in &mut config.args {
        *arg = fill(arg)?;
    }
    for value in config.env.values_mut().chain(config.headers.values_mut()) {
        *value = fill(value)?;
    }
    Ok(config)
}

fn expand(text: &str, root: &Path, server: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        let Some(length) = rest[start + 2..].find('}') else {
            break;
        };
        out.push_str(&rest[..start]);
        let inner = &rest[start + 2..start + 2 + length];
        rest = &rest[start + 3 + length..];
        let (name, default) = match inner.split_once(":-") {
            Some((name, default)) => (name, Some(default)),
            None => (inner, None),
        };
        if name == "workspaceFolder" {
            let folder = match root.as_os_str().is_empty() {
                true => unrooted_directory(),
                false => plain(root),
            };
            out.push_str(&folder.to_string_lossy());
            continue;
        }
        if name.starts_with("input:") {
            return Err(tf!(
                "“{server}”里的 ${{{inner}}} 需要换成实际的值，例如访问令牌",
                "Replace ${{{inner}}} in \"{server}\" with the actual value, such as an access token"
            ));
        }
        let name = name.strip_prefix("env:").unwrap_or(name);
        // PATH as the server is started with it, the login shell's: an app opened from
        // the Finder or a launcher has a shorter one of its own.
        let value = (name == "PATH")
            .then(|| crate::platform::login::search_path().into_string().ok())
            .flatten()
            .or_else(|| std::env::var(name).ok())
            .or_else(|| crate::platform::login::environment().get(name).cloned())
            .filter(|value| !value.is_empty());
        match (value, default) {
            (Some(value), _) => out.push_str(&value),
            (None, Some(default)) => out.push_str(default),
            (None, None) => {
                return Err(tf!(
                    "“{server}”用到的环境变量 {name} 没有设置",
                    "The environment variable {name} that \"{server}\" uses is not set"
                ));
            }
        }
    }
    out.push_str(rest);
    Ok(out)
}

fn spawn_error(command: &str, error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        tf!(
            "找不到命令 {command}，请确认已安装，或填写完整路径",
            "Command {command} not found; make sure it is installed, or give its full path"
        )
    } else {
        tf!(
            "无法启动 {command}：{error}",
            "Could not start {command}: {error}"
        )
    }
}

struct Connection {
    pub reader: Box<dyn AsyncRead + Send + Unpin>,
    pub writer: Box<dyn AsyncWrite + Send + Unpin>,
    pub stderr: Option<Box<dyn AsyncRead + Send + Unpin>>,
    pub child: Option<tokio::process::Child>,
}

/// Runs a server's connection on its thread, given the channel the chats send on, a sender
/// for the handshake, and the state it reports to; returns why the connection ended.
type Serve = Box<
    dyn FnOnce(
            mpsc::UnboundedReceiver<Outgoing>,
            mpsc::UnboundedSender<Outgoing>,
            Arc<Shared>,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = String>>>
        + Send,
>;

/// Starts a server on a thread of its own, which outlives the requests that use it.
fn launch(config: McpServer, address: String, rooted: bool, serve: Serve) -> Arc<Server> {
    let (outgoing, receiver) = mpsc::unbounded_channel();
    let shared = Arc::new(Shared {
        name: config.name.clone(),
        rooted,
        state: watch::channel(State::Starting).0,
        worked: AtomicBool::new(false),
        outwaited: AtomicBool::new(false),
        failed_at: Mutex::default(),
        told: Mutex::default(),
        tools: Mutex::default(),
        stale: AtomicBool::new(false),
        closed: watch::channel(false).0,
    });
    let server = Arc::new(Server {
        config: config.clone(),
        address,
        outgoing: outgoing.clone(),
        shared: shared.clone(),
        started: Instant::now(),
    });
    let thread = std::thread::Builder::new()
        .name(format!("mcp-{}", config.name))
        .spawn({
            let shared = shared.clone();
            move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                let reason = match runtime {
                    Ok(runtime) => runtime.block_on(serve(receiver, outgoing, shared.clone())),
                    Err(error) => error.to_string(),
                };
                crate::trace::event(
                    || json!({"event":"mcp_stopped","server":config.name,"reason":reason}),
                );
                shared.fail(reason);
            }
        });
    if let Err(error) = thread {
        shared.fail(error.to_string());
    }
    server
}

/// Runs one server until its program ends or no chat holds it; returns why it stopped.
async fn serve(
    connect: impl FnOnce() -> Result<Connection, String>,
    root: PathBuf,
    receiver: mpsc::UnboundedReceiver<Outgoing>,
    handshake: mpsc::UnboundedSender<Outgoing>,
    shared: &Shared,
) -> String {
    let connection = match connect() {
        Ok(connection) => connection,
        Err(error) => return error,
    };
    let mut child = connection.child;
    let _running = Running(child.as_ref().and_then(|child| child.id()).inspect(|&pid| {
        PROGRAMS.locked().insert(pid, shared.name.clone());
    }));
    let stderr = Arc::new(Mutex::new(String::new()));
    if let Some(mut source) = connection.stderr {
        let stderr = stderr.clone();
        tokio::spawn(async move {
            let mut buffer = [0; 4096];
            while let Ok(count) = source.read(&mut buffer).await {
                if count == 0 {
                    break;
                }
                let mut text = stderr.locked();
                text.push_str(&String::from_utf8_lossy(&buffer[..count]));
                if text.len() > 16 * STDERR_CHARS {
                    let cut = text.len() - 8 * STDERR_CHARS;
                    let cut = (cut..text.len())
                        .find(|&i| text.is_char_boundary(i))
                        .unwrap_or(text.len());
                    text.drain(..cut);
                }
            }
        });
    }
    let pump = pump(
        connection.reader,
        connection.writer,
        receiver,
        &root,
        shared,
        child.is_none(),
    );
    let reason = connected(handshake, pump, shared).await;
    if let Some(child) = &mut child {
        let pid = child.id();
        // Its input is closed by now: a server that ends then has a moment to finish.
        if tokio::time::timeout(Duration::from_secs(2), child.wait())
            .await
            .is_err()
        {
            // With what it started: on Windows, killing `npx.cmd` alone leaves the
            // server it ran.
            #[cfg(windows)]
            if let Some(pid) = pid {
                end_tree(pid);
            }
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        }
        // What it started in its group ends too, such as the server npx or uvx ran, or
        // the browser that server opened.
        #[cfg(unix)]
        if let Some(pid) = pid {
            end_tree(pid);
        }
    }
    // Give the reader a moment to take in what the program said on its way out.
    tokio::time::sleep(Duration::from_millis(20)).await;
    let detail = stderr.locked().trim().to_owned();
    if detail.is_empty() {
        reason
    } else if child.is_none() {
        // Not a program: what the connection said is the whole story.
        detail
    } else {
        let tail: String = detail
            .chars()
            .rev()
            .take(STDERR_CHARS)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("{reason}\n{tail}")
    }
}

/// Runs the handshake while the transport carries it, then the transport alone; returns
/// why the connection ended.
async fn connected(
    handshake: mpsc::UnboundedSender<Outgoing>,
    transport: impl std::future::Future<Output = String>,
    shared: &Shared,
) -> String {
    tokio::pin!(transport);
    let mut closed = shared.closed.subscribe();
    let running = async {
        tokio::select! {
            result = start(handshake, shared) => match result {
                Ok(()) => transport.await,
                Err(error) => error,
            },
            reason = &mut transport => reason,
        }
    };
    tokio::select! {
        reason = running => reason,
        _ = closed.wait_for(|closed| *closed) => stopped(),
    }
}

/// Introduces Janus to the server and lists its tools. The handshake's sender goes with it,
/// so the channel closes once no chat holds the server.
async fn start(handshake: mpsc::UnboundedSender<Outgoing>, shared: &Shared) -> Result<(), String> {
    let info = request(
        &handshake,
        "initialize",
        json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": if shared.rooted {
                json!({"roots": {"listChanged": false}})
            } else {
                json!({})
            },
            "clientInfo": {"name": "Janus", "version": env!("CARGO_PKG_VERSION")},
        }),
        START_TIMEOUT,
    )
    .await?;
    handshake
        .send(Outgoing::Notification {
            method: "notifications/initialized",
            params: json!({}),
        })
        .map_err(|_| stopped())?;
    // A server of prompts or resources alone has no tools to list, and may refuse to.
    let tools = match list_tools(&handshake).await {
        Err(_) if info["capabilities"].get("tools").is_none() => {
            crate::trace::event(
                || json!({"event":"mcp_without_tools","server":info["serverInfo"]}),
            );
            Vec::new()
        }
        tools => tools?,
    };
    let count = tools.len();
    *shared.tools.locked() = tools;
    shared.worked.store(true, Ordering::Relaxed);
    shared.state.send_replace(State::Ready { tools: count });
    Ok(())
}

/// Moves messages between the chats and the program; returns why the connection ended.
async fn pump(
    reader: impl AsyncRead + Unpin,
    mut writer: impl AsyncWrite + Unpin,
    mut receiver: mpsc::UnboundedReceiver<Outgoing>,
    root: &Path,
    shared: &Shared,
    remote: bool,
) -> String {
    let mut reader = BufReader::new(reader);
    // A line is gathered here across reads; one that is not UTF-8, such as a log line in
    // the system's code page on Windows, is read as well as it can be rather than ending
    // the connection.
    let mut line: Vec<u8> = Vec::new();
    let mut pending: HashMap<u64, Reply> = HashMap::new();
    // Written in turn, apart from reading: a program that stops reading its input while
    // its own output is not read, as Node does with a full pipe, would otherwise hold
    // both ends for good.
    let (lines, mut queue) = mpsc::unbounded_channel::<Value>();
    let write = async {
        while let Some(message) = queue.recv().await {
            if let Err(error) = send(&mut writer, &message).await {
                return error;
            }
        }
        std::future::pending().await
    };
    let read = async {
        loop {
            let message = tokio::select! {
                outgoing = receiver.recv() => {
                    let Some(outgoing) = outgoing else {
                        break t!("服务器已停止", "The server was stopped").to_owned();
                    };
                    let message = match outgoing {
                        Outgoing::Request { id, method, params, reply } => {
                            pending.insert(id, reply);
                            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
                        }
                        Outgoing::Notification { method, params } => {
                            if method == CANCELLED {
                                // Nobody waits for that answer any more.
                                params["requestId"].as_u64().map(|id| pending.remove(&id));
                            }
                            json!({"jsonrpc": "2.0", "method": method, "params": params})
                        }
                    };
                    let _ = lines.send(message);
                    continue;
                }
                read = read_message(&mut reader, &mut line) => match read {
                    _ if line.len() >= MAX_MESSAGE && !line.ends_with(b"\n") => break too_large(),
                    Ok(0) if remote => break t!("与服务器的连接已断开", "The connection to the server was closed").to_owned(),
                    Ok(0) => break t!("服务器程序已退出", "The server program exited").to_owned(),
                    Ok(_) => {
                        let text = String::from_utf8_lossy(&line).into_owned();
                        line.clear();
                        text
                    }
                    Err(error) => break error.to_string(),
                },
            };
            // Programs sometimes print logs to standard output; only JSON-RPC is read.
            let Ok(message) = serde_json::from_str::<Value>(&message) else {
                continue;
            };
            if let Some(method) = message["method"].as_str() {
                if let Some(id) = message.get("id") {
                    let _ = lines.send(answer(id, method, root));
                } else if method == "notifications/tools/list_changed" {
                    shared.stale.store(true, Ordering::Relaxed);
                }
                continue;
            }
            // A log line in JSON may hold an `id` and an `error` of its own: an id that
            // came back as text is taken only from a JSON-RPC message.
            if !answers(&message) || !message["id"].is_number() && message["jsonrpc"] != "2.0" {
                continue;
            }
            let Some(reply) = request_number(&message["id"]).and_then(|id| pending.remove(&id))
            else {
                continue;
            };
            let _ = reply.send(outcome(&message));
        }
    };
    let reason = tokio::select! {
        reason = read => reason,
        error = write => error,
    };
    // Marked before the waiting calls hear of it, so the next request starts it again.
    shared.fail(reason.clone());
    for (_, reply) in pending {
        let _ = reply.send(Err(reason.clone()));
    }
    reason
}

/// Reads up to the end of a line onto `line`, no further than `MAX_MESSAGE`. What it has
/// read stays in `line` when it is dropped part way.
async fn read_message(
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
    line: &mut Vec<u8>,
) -> std::io::Result<usize> {
    let room = MAX_MESSAGE.saturating_sub(line.len()) as u64;
    reader.take(room).read_until(b'\n', line).await
}

/// Whether a message without a method answers a request: it holds a result or an error.
/// A log line in JSON a program prints, which may have an `id` of its own, does not.
/// The number of the request a message answers: as Janus sent it, or as a server wrote
/// it back, as text or with a decimal point.
fn request_number(id: &Value) -> Option<u64> {
    match id {
        Value::Number(number) => number.as_u64().or_else(|| {
            number
                .as_f64()
                .filter(|n| n.fract() == 0. && (0.0..9.0e15).contains(n))
                .map(|n| n as u64)
        }),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn answers(message: &Value) -> bool {
    message.get("result").is_some() || message.get("error").is_some()
}

/// A response's result, or its error's message.
fn outcome(message: &Value) -> Result<Value, String> {
    // Some JSON-RPC libraries write `"error": null` beside a result.
    match message.get("error").filter(|error| !error.is_null()) {
        Some(error) => Err(error["message"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| error.to_string())),
        None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
    }
}

/// Answers what a server asks of the client: it may check that Janus is alive and ask
/// which directory it works in; sampling and elicitation are not offered.
fn answer(id: &Value, method: &str, root: &Path) -> Value {
    match method {
        "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
        "roots/list" if root.as_os_str().is_empty() => {
            json!({"jsonrpc": "2.0", "id": id, "result": {"roots": []}})
        }
        "roots/list" => json!({"jsonrpc": "2.0", "id": id, "result": {"roots": [{
            "uri": file_uri(root),
            "name": root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        }]}}),
        _ => {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}})
        }
    }
}

/// Windows spells a canonical path `\\?\C:\…`, which cmd.exe, and so `npx.cmd`, cannot
/// start in, and which servers do not expect in a root.
use janus::paths::plain;

fn file_uri(path: &Path) -> String {
    let text = plain(path).to_string_lossy().replace('\\', "/");
    let mut uri = String::from("file://");
    if !text.starts_with('/') {
        uri.push('/');
    }
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~:".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

async fn send(writer: &mut (impl AsyncWrite + Unpin), message: &Value) -> Result<(), String> {
    let mut line = message.to_string();
    line.push('\n');
    writer
        .write_all(line.as_bytes())
        .await
        .and(writer.flush().await)
        .map_err(|error| {
            tf!(
                "无法写入服务器：{error}",
                "Could not write to the server: {error}"
            )
        })
}

const CANCELLED: &str = "notifications/cancelled";

/// Tells the server a request is no longer wanted when the wait for it ends without an
/// answer: the call was stopped, or timed out.
struct Cancel<'a> {
    outgoing: &'a mpsc::UnboundedSender<Outgoing>,
    id: u64,
    armed: bool,
}

impl Drop for Cancel<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.outgoing.send(Outgoing::Notification {
                method: CANCELLED,
                params: json!({"requestId": self.id, "reason": "The user stopped the request"}),
            });
        }
    }
}

async fn request(
    outgoing: &mpsc::UnboundedSender<Outgoing>,
    method: &'static str,
    params: Value,
    timeout: Duration,
) -> Result<Value, String> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (reply, receiver) = oneshot::channel();
    outgoing
        .send(Outgoing::Request {
            id,
            method,
            params,
            reply,
        })
        .map_err(|_| stopped())?;
    // The handshake itself is never cancelled; the protocol forbids it.
    let mut cancel = Cancel {
        outgoing,
        id,
        armed: method != "initialize",
    };
    let answer = tokio::time::timeout(timeout, receiver).await;
    cancel.armed &= answer.is_err();
    match answer {
        Err(_) => Err(tf!(
            "服务器 {} 秒内没有响应 {method}",
            "The server did not answer {method} within {} s",
            timeout.as_secs()
        )),
        Ok(Err(_)) => Err(stopped()),
        Ok(Ok(result)) => result,
    }
}

fn stopped() -> String {
    t!("服务器已停止", "The server stopped").into()
}

async fn list_tools(outgoing: &mpsc::UnboundedSender<Outgoing>) -> Result<Vec<Value>, String> {
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    // A server that keeps handing out cursors is stopped at a hundred pages.
    for _ in 0..100 {
        let params = match &cursor {
            Some(cursor) => json!({"cursor": cursor}),
            None => json!({}),
        };
        let page = request(outgoing, "tools/list", params, LIST_TIMEOUT).await?;
        tools.extend(page["tools"].as_array().into_iter().flatten().cloned());
        cursor = page["nextCursor"]
            .as_str()
            .filter(|c| !c.is_empty())
            .map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    Ok(tools)
}

impl Server {
    /// Waits until `deadline` for the server to be ready, or only while `wait` for it to
    /// start, and lists its tools again if they changed.
    async fn ready(&self, deadline: tokio::time::Instant, wait: bool) -> Result<(), String> {
        let mut state = self.shared.state.subscribe();
        let started_by = if wait {
            deadline
        } else {
            tokio::time::Instant::now()
        };
        let waited = tokio::time::timeout_at(
            started_by,
            state.wait_for(|state| !matches!(state, State::Starting)),
        )
        .await;
        match waited {
            Err(_) => {
                self.shared.outwaited.store(true, Ordering::Relaxed);
                return Err(t!("服务器仍在启动", "The server is still starting").into());
            }
            Ok(Err(_)) => return Err(stopped()),
            Ok(Ok(state)) => {
                if let State::Failed(error) = &*state {
                    return Err(error.clone());
                }
            }
        }
        if self.shared.stale.swap(false, Ordering::Relaxed) {
            match tokio::time::timeout_at(deadline, list_tools(&self.outgoing)).await {
                Ok(Ok(tools)) => {
                    let count = tools.len();
                    *self.shared.tools.locked() = tools;
                    self.shared
                        .state
                        .send_replace(State::Ready { tools: count });
                }
                // The tools listed before are offered meanwhile, and the change is not
                // forgotten: they are listed again next time.
                _ => self.shared.stale.store(true, Ordering::Relaxed),
            }
        }
        Ok(())
    }
    /// A failure, with the server's own reason when it has stopped.
    fn reason(&self, error: String) -> String {
        match &*self.shared.state.borrow() {
            State::Failed(reason) if error == stopped() => self.told(reason),
            _ => error,
        }
    }
    /// What the model is told of why the server failed. A program's reason ends with
    /// what it printed on its way out, which can hold a token or its settings; that
    /// stays on the settings page, which the model is pointed to.
    fn told(&self, reason: &str) -> String {
        match reason.split_once('\n') {
            Some((first, _)) if self.config.url.is_empty() => tf!(
                "{first}（它输出的内容见“设置 → 工作区与工具 → MCP 服务器”）",
                "{first} (what it printed is under Settings → Workspace and tools → MCP servers)"
            ),
            _ => reason.to_owned(),
        }
    }
}

/// `mcp__server__tool`, in the characters and length tool names may use everywhere.
fn exposed_name(server: &str, tool: &str) -> String {
    let name: String = format!("{PREFIX}{server}__{tool}")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    name.chars().take(64).collect()
}

/// The name a server's tool is offered under: `exposed_name`, marked with a few
/// characters of its own where that lost letters, as a name in Chinese does, or was cut
/// short, or where a tool already offered reads the same. The mark does not depend on
/// which other tools there are, so switching one off renames none; `None` only if even
/// the marked name is taken, as by the same tool listed twice.
fn offered_name(server: &str, tool: &str, taken: impl Fn(&str) -> bool) -> Option<String> {
    use sha2::{Digest, Sha256};
    let plain = exposed_name(server, tool);
    let full = format!("{PREFIX}{server}__{tool}");
    let lossy = !full.is_ascii() || full.len() > plain.len();
    if !lossy && !taken(&plain) {
        return Some(plain);
    }
    let digest = Sha256::digest(format!("{server}\n{tool}").as_bytes());
    let mark: String = digest[..4]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let marked = format!("{}_{mark}", plain.chars().take(64 - 9).collect::<String>());
    (!taken(&marked)).then_some(marked)
}

fn definition(name: &str, server: &str, tool: &Value) -> Value {
    let own = tool["name"].as_str().unwrap_or_default();
    let mut description: String = tool["description"]
        .as_str()
        .or(tool["title"].as_str())
        .unwrap_or_default()
        .chars()
        .take(DESCRIPTION_CHARS)
        .collect();
    if !description.is_empty() {
        description.push_str("\n\n");
    }
    // A name that lost characters is told in full, as a user asking for that tool names
    // it.
    if name.strip_prefix(PREFIX) == Some(format!("{server}__{own}").as_str()) {
        description.push_str(&format!("(Tool of the MCP server `{server}`.)"));
    } else {
        description.push_str(&format!("(Tool `{own}` of the MCP server `{server}`.)"));
    }
    json!({"name": name, "description": description, "parameters": parameters(&tool["inputSchema"])})
}

/// The input schema, as an object schema without what some providers refuse: one tool
/// they refuse fails every request that offers it.
fn parameters(schema: &Value) -> Value {
    let mut way = Way {
        followed: Vec::new(),
        left: 1024,
    };
    let mut schema = Value::Object(flattened(schema, schema, &mut way, 0));
    with_items(&mut schema);
    schema
}

/// A schema as one object schema. Claude takes no choice of shapes at the top, as a
/// union written with zod makes: the fields of every shape are offered together, and
/// those every shape needs are required. `root` is the whole schema, where a `$ref`
/// points.
fn flattened(schema: &Value, root: &Value, way: &mut Way, depth: usize) -> Map<String, Value> {
    // However deep the shapes go, the stack holds.
    if way.left == 0 || depth > 32 {
        return Map::new();
    }
    way.left -= 1;
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        let target = looked_up(schema, root);
        if target != *schema {
            // A shape that leads back to one it is within adds nothing.
            if way.followed.iter().any(|seen| seen == reference) {
                return Map::new();
            }
            way.followed.push(reference.to_owned());
            let flat = flattened(&target, root, way, depth + 1);
            way.followed.pop();
            return flat;
        }
    }
    let mut schema = match schema {
        Value::Object(map) => map.clone(),
        _ => Map::new(),
    };
    schema.remove("$schema");
    schema.remove("$id");
    for key in ["anyOf", "oneOf", "allOf"] {
        let Some(Value::Array(shapes)) = schema.remove(key) else {
            continue;
        };
        let all = key == "allOf";
        // Every definition a field is given, as shapes of a union each say what their
        // own tag may be.
        let mut fields: BTreeMap<String, Vec<Value>> = match schema.remove("properties") {
            Some(Value::Object(properties)) => properties
                .into_iter()
                .map(|(name, field)| (name, vec![field]))
                .collect(),
            _ => BTreeMap::new(),
        };
        let mut required: Vec<Value> = match schema.remove("required") {
            Some(Value::Array(required)) => required,
            _ => Vec::new(),
        };
        let mut everywhere: Option<Vec<Value>> = None;
        for shape in &shapes {
            let shape = flattened(shape, root, way, depth + 1);
            for (name, field) in shape
                .get("properties")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                let given = fields.entry(name.clone()).or_default();
                // Shapes that all apply keep the first word on a field.
                if given.is_empty() || !all && !given.iter().any(|other| bare(other) == bare(field))
                {
                    given.push(field.clone());
                }
            }
            let needs = match shape.get("required") {
                Some(Value::Array(needs)) => needs.clone(),
                _ => Vec::new(),
            };
            everywhere = Some(match (all, everywhere) {
                (true, _) | (false, None) => needs,
                (false, Some(before)) => before
                    .into_iter()
                    .filter(|name| needs.contains(name))
                    .collect(),
            });
            if all {
                for name in everywhere.take().into_iter().flatten() {
                    if !required.contains(&name) {
                        required.push(name);
                    }
                }
            }
        }
        for name in everywhere.into_iter().flatten() {
            if !required.contains(&name) {
                required.push(name);
            }
        }
        let properties = fields
            .into_iter()
            .map(|(name, given)| (name, either(given)))
            .collect();
        schema.insert("properties".into(), Value::Object(properties));
        if !required.is_empty() {
            schema.insert("required".into(), Value::Array(required));
        }
    }
    schema.insert("type".into(), json!("object"));
    schema
        .entry("properties")
        .or_insert_with(|| Value::Object(Map::new()));
    schema
}

/// Where flattening has gone: the `$ref`s it is within, and how many more shapes it may
/// read, so a schema whose shapes share and nest others many times over is done with
/// soon.
struct Way {
    followed: Vec<String>,
    left: usize,
}

/// A shape that points elsewhere in the schema with `$ref`, as what it points to, with
/// what the shape says beside the `$ref`.
fn looked_up(shape: &Value, root: &Value) -> Value {
    let Some(target) = shape["$ref"]
        .as_str()
        .and_then(|reference| reference.strip_prefix('#'))
        .and_then(|pointer| root.pointer(pointer))
    else {
        return shape.clone();
    };
    let mut whole = target.clone();
    if let (Value::Object(whole), Value::Object(own)) = (&mut whole, shape) {
        for (key, value) in own {
            if key != "$ref" {
                whole.insert(key.clone(), value.clone());
            }
        }
    }
    whole
}

/// A field's definition without the words about it, to tell whether two say the same.
fn bare(field: &Value) -> Value {
    let mut field = field.clone();
    if let Value::Object(map) = &mut field {
        map.remove("description");
        map.remove("title");
    }
    field
}

/// A field the shapes of a union define differently, as one taking what any of them
/// takes: the tags each shape names are joined into one list.
fn either(mut given: Vec<Value>) -> Value {
    if given.len() == 1 {
        return given.remove(0);
    }
    let mut values: Vec<Value> = Vec::new();
    for field in &given {
        let Some(map) = field.as_object() else {
            return json!({"anyOf": given});
        };
        let named = match (map.get("const"), map.get("enum")) {
            (Some(value), None) => vec![value.clone()],
            (None, Some(Value::Array(listed))) => listed.clone(),
            _ => return json!({"anyOf": given}),
        };
        let plain = map.keys().all(|key| {
            matches!(
                key.as_str(),
                "const" | "enum" | "type" | "description" | "title"
            )
        });
        if !plain {
            return json!({"anyOf": given});
        }
        for value in named {
            if !values.contains(&value) {
                values.push(value);
            }
        }
    }
    let mut joined = Map::new();
    if let Some(kind) = given[0]
        .get("type")
        .filter(|kind| given.iter().all(|field| field.get("type") == Some(*kind)))
    {
        joined.insert("type".into(), kind.clone());
    }
    if let Some(description) = given.iter().find_map(|field| field.get("description")) {
        joined.insert("description".into(), description.clone());
    }
    joined.insert("enum".into(), Value::Array(values));
    Value::Object(joined)
}

/// Gives every list in a schema the `items` OpenAI requires: any value, where none was
/// said.
fn with_items(schema: &mut Value) {
    each_schema(schema, &mut |map| {
        let list = match map.get("type") {
            Some(Value::String(kind)) => kind == "array",
            Some(Value::Array(kinds)) => kinds.iter().any(|kind| kind == "array"),
            _ => false,
        };
        if list && !map.contains_key("items") {
            map.insert("items".into(), json!({}));
        }
    });
}

/// Calls `change` on a schema and on every schema in it.
pub(super) fn each_schema(value: &mut Value, change: &mut impl FnMut(&mut Map<String, Value>)) {
    match value {
        Value::Object(map) => {
            change(map);
            for (key, inner) in map.iter_mut() {
                match key.as_str() {
                    // Values, not schemas: a default that looks like a list schema is
                    // still the value given.
                    "default" | "const" | "enum" | "examples" | "example" => {}
                    // Schemas by name, where a field may be called `default` too.
                    "properties" | "patternProperties" | "$defs" | "definitions"
                    | "dependentSchemas" => {
                        if let Value::Object(named) = inner {
                            for schema in named.values_mut() {
                                each_schema(schema, change);
                            }
                        }
                    }
                    _ => each_schema(inner, change),
                }
            }
        }
        Value::Array(values) => {
            for value in values {
                each_schema(value, change);
            }
        }
        _ => {}
    }
}

/// A tool result as text the model reads; a result the server marks as an error fails.
/// A result's content as text. `picture` takes an image the model is sent after the
/// round, giving its size, or why it cannot be; `None` leaves it out.
pub(crate) fn output(
    result: &Value,
    mut picture: impl FnMut(usize) -> Option<Result<Value, String>>,
) -> Result<Value, String> {
    let mut parts: Vec<String> = Vec::new();
    for (index, item) in result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let kind = item["type"].as_str().unwrap_or_default();
        match kind {
            "text" => parts.push(item["text"].as_str().unwrap_or_default().into()),
            "resource" => {
                let resource = &item["resource"];
                match resource["text"].as_str() {
                    Some(text) => parts.push(text.into()),
                    None => parts.push(format!(
                        "[resource {}]",
                        resource["uri"].as_str().unwrap_or_default()
                    )),
                }
            }
            "resource_link" => parts.push(format!(
                "[resource {} {}]",
                item["name"].as_str().unwrap_or_default(),
                item["uri"].as_str().unwrap_or_default()
            )),
            "image" => {
                let mime = item["mimeType"].as_str().unwrap_or("content");
                parts.push(match picture(index) {
                    Some(Ok(size)) => {
                        let shown = size["shown_at"]
                            .as_str()
                            .map(|at| format!(", shown at {at}"))
                            .unwrap_or_default();
                        format!(
                            "[image {mime}, {}x{}{shown}{PICTURE_FOLLOWS}",
                            size["width"], size["height"]
                        )
                    }
                    Some(Err(error)) => format!("[image {mime}: not shown, {error}]"),
                    None => format!("[image {mime}: not shown]"),
                })
            }
            _ => parts.push(format!(
                "[{kind} {}: not shown]",
                item["mimeType"].as_str().unwrap_or("content")
            )),
        }
    }
    let text = clip(parts.join("\n"));
    if result["isError"].as_bool() == Some(true) {
        return Err(if text.is_empty() {
            t!("工具报告失败", "The tool reported a failure").into()
        } else {
            text
        });
    }
    let mut output = json!({ "result": text });
    if let Some(structured) = result.get("structuredContent").filter(|_| text.is_empty()) {
        let written = structured.to_string();
        output["result"] = match written.len() > MAX_RESULT {
            true => json!(clip(written)),
            false => structured.clone(),
        };
    }
    Ok(output)
}

/// The most of a tool's result kept: the model sees less still, but the whole result
/// is saved with the chat, and a page snapshot or a table dumped whole on every call
/// would make it hundreds of megabytes.
const MAX_RESULT: usize = 1 << 20;

/// `text` cut to `MAX_RESULT`, keeping its start and end with a note of what is left
/// out between them.
fn clip(text: String) -> String {
    let Some((head, tail)) = janus_context::byte_ends(&text, MAX_RESULT * 7 / 8, MAX_RESULT / 8)
    else {
        return text;
    };
    format!(
        "{}\n[… {} bytes of the result left out …]\n{}",
        head,
        text.len() - head.len() - tail.len(),
        tail
    )
}

/// Programs are found in the login shell's PATH: an app opened from the Finder or a
/// desktop launcher gets a shorter one, without Homebrew, nvm or Cargo.
fn command(
    config: &McpServer,
    root: &Path,
    proxy: &[(std::ffi::OsString, std::ffi::OsString)],
) -> tokio::process::Command {
    let path = crate::platform::login::search_path();
    let mut command = tokio::process::Command::new(program(&config.command, &path));
    // A server given a proxy of its own gets none of the proxy settings for tools, whose
    // `NO_PROXY=*` would otherwise turn its own off; one given only `NO_PROXY` keeps them
    // with its own list. Each of these it sets is set in both cases: programs differ in
    // which they read, and one inherited in the other case would win in some.
    let mut own_proxy = false;
    let mut both_cases = Vec::new();
    for (key, value) in &config.env {
        let lower = key.to_ascii_lowercase();
        if !matches!(
            lower.as_str(),
            "http_proxy" | "https_proxy" | "all_proxy" | "no_proxy"
        ) {
            continue;
        }
        own_proxy |= lower != "no_proxy";
        for variant in [lower.to_ascii_uppercase(), lower] {
            if !config.env.contains_key(&variant) {
                both_cases.push((variant, value.clone()));
            }
        }
    }
    let proxy = proxy.iter().filter(|_| !own_proxy).cloned();
    // What a profile exports, as JAVA_HOME or a token, reaches the server as it does
    // when Janus is opened from a terminal, then the proxy for tools; the server's own
    // settings come last.
    command
        .args(&config.args)
        .current_dir(working_directory(config, root))
        .envs(crate::platform::login::missing_variables())
        .env("PATH", &path)
        .envs(proxy)
        .envs(both_cases)
        .envs(&config.env)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    // A group of its own, so the server a launcher such as npx or uvx starts, and what
    // that server starts, as a browser, end with it.
    #[cfg(unix)]
    command.process_group(0);
    command
}

/// The folder a server's program starts in: its `cwd`, from the workspace.
/// Where a local server starts: the folder its `cwd` names, relative to the workspace,
/// or else an empty folder of Janus's own. Not the workspace itself, where the model
/// writes: npx, `python -m` and uvx take a package, an `.npmrc` or a project file in the
/// folder they start in over the server named, and the server runs outside the sandbox.
/// `${workspaceFolder}` and the server's roots tell it the workspace.
fn working_directory(config: &McpServer, root: &Path) -> PathBuf {
    match (config.cwd.trim(), root.as_os_str().is_empty()) {
        ("", _) => unrooted_directory(),
        (cwd, true) => unrooted_directory().join(cwd),
        (cwd, false) => plain(root).join(cwd),
    }
}

/// Where a server for chats without a workspace starts: an empty folder of Janus's own,
/// so a relative path in its arguments, such as the usual ".", reaches nothing of yours.
pub(crate) fn unrooted_directory() -> PathBuf {
    let directory = janus::paths::cache_directory().join("mcp-no-workspace");
    match std::fs::create_dir_all(&directory) {
        Ok(()) => directory,
        Err(_) => std::env::temp_dir(),
    }
}

/// On Windows `npx` is `npx.cmd`, which a bare name does not reach.
fn program(command: &str, path: &OsString) -> PathBuf {
    let candidate = PathBuf::from(command);
    if !cfg!(windows) || candidate.extension().is_some() || candidate.components().count() > 1 {
        return candidate;
    }
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    for directory in std::env::split_paths(path) {
        for extension in extensions.split(';').filter(|e| !e.is_empty()) {
            let file = directory.join(format!("{command}{extension}"));
            if file.is_file() {
                return file;
            }
        }
    }
    candidate
}

mod http;
pub(crate) mod oauth;
mod sse;
#[cfg(test)]
pub(crate) mod tests;
