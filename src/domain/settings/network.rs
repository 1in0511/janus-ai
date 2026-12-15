use serde::{Deserialize, Serialize};
use std::ffi::OsString;

#[derive(Clone, Copy, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProxyMode {
    #[default]
    Auto,
    Direct,
    Custom,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProxyScope {
    #[default]
    Model,
    Tools,
    Both,
}

#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct NetworkSettings {
    pub mode: ProxyMode,
    pub scope: ProxyScope,
    pub proxy_url: String,
    /// Workspace commands reach only this computer (loopback), not the network.
    pub offline_commands: bool,
    /// On Windows, workspace commands run in Windows PowerShell on this computer instead
    /// of in WSL2: no sandbox, so each one asks first. Ignored elsewhere.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub commands_without_wsl: bool,
    /// A file of root certificates to trust besides the built-in ones, for a company
    /// network that inspects HTTPS or a gateway with its own certificate authority.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ca_certificates: String,
}

/// The most a certificate file is read; bundles of every public root are well under it.
const MAX_CERTIFICATE_BYTES: u64 = 4 << 20;

/// The variables other tools take a file of root certificates from, as a company that
/// inspects HTTPS sets them for Node, Claude Code, curl or Python: Node's first, as it
/// names only what is added, then OpenSSL's.
const CERTIFICATE_VARIABLES: [&str; 2] = ["NODE_EXTRA_CA_CERTS", "SSL_CERT_FILE"];

impl NetworkSettings {
    /// `builder`, also trusting the certificates `ca_certificates` names or, with no file
    /// chosen, the file a variable such as `NODE_EXTRA_CA_CERTS` names.
    pub(crate) fn trust(
        &self,
        builder: reqwest::ClientBuilder,
    ) -> Result<reqwest::ClientBuilder, String> {
        Ok(self
            .trusted()?
            .into_iter()
            .fold(builder, |builder, certificate| {
                builder.add_root_certificate(certificate)
            }))
    }

    /// The certificates trusted besides the built-in ones.
    pub(super) fn trusted(&self) -> Result<Vec<reqwest::Certificate>, String> {
        match self.certificates_from_environment(true) {
            // A file set for other tools is trusted when it can be, and never stops a
            // request when it cannot.
            Some((_, path)) => Ok(Self {
                ca_certificates: path,
                ..Self::default()
            }
            .certificates()
            .unwrap_or_default()),
            None => self.parsed(),
        }
    }

    /// With no file chosen, the variable that names a file of root certificates, and the
    /// file; `wait` waits for the login shell's variables to be read.
    pub(crate) fn certificates_from_environment(
        &self,
        wait: bool,
    ) -> Option<(&'static str, String)> {
        if !self.ca_certificates.trim().is_empty() {
            return None;
        }
        CERTIFICATE_VARIABLES.into_iter().find_map(|name| {
            let path = super::routing::variable(name, wait)?.trim().to_owned();
            std::path::Path::new(&path)
                .is_file()
                .then_some((name, path))
        })
    }

    /// The certificates in the `ca_certificates` file, PEM (one or many) or DER; none
    /// when no file is set.
    pub(crate) fn certificates(&self) -> Result<Vec<reqwest::Certificate>, String> {
        let certificates = self.parsed()?;
        // rustls checks a certificate only when a client takes it.
        let usable = certificates.is_empty()
            || certificates
                .iter()
                .fold(reqwest::Client::builder(), |builder, certificate| {
                    builder.add_root_certificate(certificate.clone())
                })
                .build()
                .is_ok();
        if !usable {
            return Err(self.unusable());
        }
        Ok(certificates)
    }

    fn unusable(&self) -> String {
        tf!(
            "无法读取 CA 证书文件 {}：里面没有可用的证书（需要 PEM 或 DER 格式）",
            "Could not read the CA certificate file {}: it holds no usable certificate (PEM or DER expected)",
            self.ca_certificates.trim()
        )
    }

    /// The certificates the file holds as read, without asking rustls about them.
    fn parsed(&self) -> Result<Vec<reqwest::Certificate>, String> {
        let path = self.ca_certificates.trim();
        if path.is_empty() {
            return Ok(Vec::new());
        }
        let unreadable = |error: &dyn std::fmt::Display| {
            tf!(
                "无法读取 CA 证书文件 {path}：{error}",
                "Could not read the CA certificate file {path}: {error}"
            )
        };
        let metadata = std::fs::metadata(path).map_err(|error| unreadable(&error))?;
        // A pipe or device would hold the read open, and with it the settings page and
        // every request that trusts the file.
        if !metadata.is_file() {
            return Err(unreadable(&t!(
                "这不是普通文件",
                "it is not a regular file"
            )));
        }
        let size = metadata.len();
        if size > MAX_CERTIFICATE_BYTES {
            return Err(unreadable(&t!("文件过大", "the file is too large")));
        }
        let bytes = std::fs::read(path).map_err(|error| unreadable(&error))?;
        let pem = bytes.windows(11).any(|window| window == b"-----BEGIN ");
        let certificates = if pem {
            reqwest::Certificate::from_pem_bundle(&bytes).unwrap_or_default()
        } else {
            reqwest::Certificate::from_der(&bytes)
                .map(|certificate| vec![certificate])
                .unwrap_or_default()
        };
        if certificates.is_empty() {
            return Err(self.unusable());
        }
        Ok(certificates)
    }

    /// Whether workspace commands run unsandboxed in Windows PowerShell: only on Windows,
    /// and only when chosen.
    pub(crate) fn native_commands(&self) -> bool {
        cfg!(windows) && self.commands_without_wsl
    }
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.mode != ProxyMode::Custom {
            return Ok(());
        }
        let url = reqwest::Url::parse(self.proxy_url.trim()).map_err(|_| {
            t!(
                "请输入完整的 HTTP(S) 代理地址",
                "Enter a full HTTP(S) proxy address"
            )
        })?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || url.query().is_some()
            || url.fragment().is_some()
            || !matches!(url.path(), "" | "/")
        {
            return Err(t!(
                "代理地址需为 HTTP(S) 地址，不包含路径、查询参数或片段",
                "The proxy address must be an HTTP(S) address without a path, query, or fragment"
            )
            .into());
        }
        Ok(())
    }
    pub(crate) fn for_model(&self) -> ProxyMode {
        if self.scope == ProxyScope::Tools {
            ProxyMode::Auto
        } else {
            self.mode
        }
    }
    /// The mode for what tools reach: commands and MCP servers.
    pub(crate) fn for_tools(&self) -> ProxyMode {
        if self.scope == ProxyScope::Model {
            ProxyMode::Auto
        } else {
            self.mode
        }
    }
    pub(crate) fn tool_environment(&self) -> Result<Vec<(OsString, OsString)>, String> {
        match self.for_tools() {
            ProxyMode::Direct => Ok(vec![
                ("NO_PROXY".into(), "*".into()),
                ("no_proxy".into(), "*".into()),
            ]),
            ProxyMode::Custom => {
                self.validate()?;
                let url: OsString = self.proxy_url.trim().into();
                let bypass: OsString = "localhost,127.0.0.1,::1,[::1]".into();
                Ok(vec![
                    ("HTTP_PROXY".into(), url.clone()),
                    ("http_proxy".into(), url.clone()),
                    ("HTTPS_PROXY".into(), url.clone()),
                    ("https_proxy".into(), url),
                    ("NO_PROXY".into(), bypass.clone()),
                    ("no_proxy".into(), bypass),
                ])
            }
            ProxyMode::Auto => Ok(auto_variables_from(
                &|key| std::env::var(key).ok(),
                &|key| crate::platform::login::environment().get(key).cloned(),
                system_proxy,
            )),
        }
    }

    /// The proxies Auto finds, as for commands (Janus's environment, else the login
    /// shell's, else the system's), for an HTTP client; `None` leaves it to the client's
    /// own reading of the system's. Read for every client: an app opened from the Finder
    /// lacks a proxy exported in a shell profile, which model requests need as much as
    /// commands do.
    pub(crate) fn auto_proxies() -> Option<Vec<reqwest::Proxy>> {
        client_proxies(&auto_variables_from(
            &|key| std::env::var(key).ok(),
            &|key| crate::platform::login::environment().get(key).cloned(),
            system_proxy,
        ))
    }
}

/// With no proxy Auto finds that the HTTP client can use, a SOCKS one it found, as
/// `all_proxy=socks5://127.0.0.1:7890`: why a connection that went direct may have
/// failed.
pub(crate) fn unusable_proxy() -> Option<String> {
    // Tests never read the real environment, which may hold the developer's proxy.
    if cfg!(test) {
        return None;
    }
    socks_only(&auto_variables_from(
        &|key| std::env::var(key).ok(),
        &|key| crate::platform::login::environment().get(key).cloned(),
        system_proxy,
    ))
}

/// Named without its user name and password: the note is shown and kept with the
/// failed reply.
pub(super) fn socks_only(variables: &[(OsString, OsString)]) -> Option<String> {
    if client_proxies(variables).is_some() {
        return None;
    }
    variables.iter().find_map(|(name, value)| {
        let (name, value) = (name.to_string_lossy(), value.to_string_lossy());
        let value = value.trim();
        (name.ends_with("_proxy") && value.to_ascii_lowercase().starts_with("socks")).then(|| {
            let shown = url::Url::parse(value)
                .ok()
                .and_then(|url| {
                    let host = url.host_str()?;
                    Some(match url.port() {
                        Some(port) => format!("{}://{host}:{port}", url.scheme()),
                        None => format!("{}://{host}", url.scheme()),
                    })
                })
                .unwrap_or_else(|| {
                    let scheme = value.split("://").next().unwrap_or("socks");
                    let host = value.rsplit('@').next().unwrap_or_default();
                    let host = host.split("://").last().unwrap_or_default();
                    format!("{scheme}://{host}")
                });
            format!("{name}={shown}")
        })
    })
}

/// Auto's proxy variables: those of Janus's own environment (`own`), else those the
/// login shell exports, else the system's proxy settings, with what goes direct.
pub(super) fn auto_variables_from(
    own: &dyn Fn(&str) -> Option<String>,
    login: &dyn Fn(&str) -> Option<String>,
    system: impl FnOnce() -> Proxies,
) -> Vec<(OsString, OsString)> {
    let mut found = proxies_in(own);
    if found.0.is_empty() {
        found = proxies_in(login);
    }
    if found.0.is_empty() {
        found = system();
    }
    let (proxies, bypass) = found;
    let mut vars: Vec<(OsString, OsString)> = proxies
        .into_iter()
        .map(|(key, value)| (key.into(), value.into()))
        .collect();
    if vars.is_empty() {
        return vars;
    }
    let bypass: OsString = format!("{bypass},localhost,127.0.0.1,::1,[::1]")
        .trim_start_matches(',')
        .into();
    vars.extend([
        ("NO_PROXY".into(), bypass.clone()),
        ("no_proxy".into(), bypass),
    ]);
    vars
}

/// The HTTP client's proxies for proxy `variables`, or `None` when they name none it
/// can use. An address without a scheme, as `127.0.0.1:7890`, is an HTTP proxy, as
/// curl takes it.
pub(super) fn client_proxies(variables: &[(OsString, OsString)]) -> Option<Vec<reqwest::Proxy>> {
    let get = |name: &str| {
        variables
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.to_string_lossy().trim().to_owned())
            .filter(|value| !value.is_empty())
            .map(|value| match value.contains("://") {
                true => value,
                false => format!("http://{value}"),
            })
            .filter(|value| value.starts_with("http://") || value.starts_with("https://"))
    };
    let bypass = variables
        .iter()
        .find(|(key, _)| key == "NO_PROXY")
        .and_then(|(_, list)| reqwest::NoProxy::from_string(&list.to_string_lossy()));
    let proxies: Vec<_> = [
        get("http_proxy").and_then(|url| reqwest::Proxy::http(url).ok()),
        get("https_proxy").and_then(|url| reqwest::Proxy::https(url).ok()),
        get("all_proxy").and_then(|url| reqwest::Proxy::all(url).ok()),
    ]
    .into_iter()
    .flatten()
    .map(|proxy| proxy.no_proxy(bypass.clone()))
    .collect();
    (!proxies.is_empty()).then_some(proxies)
}

/// Each proxy variable in both cases: curl reads only `http_proxy`, other tools only
/// `HTTP_PROXY`.
const PROXY_VARIABLES: [[&str; 2]; 3] = [
    ["http_proxy", "HTTP_PROXY"],
    ["https_proxy", "HTTPS_PROXY"],
    ["all_proxy", "ALL_PROXY"],
];

/// Proxy variables and the bypass list that goes with them.
type Proxies = (Vec<(String, String)>, String);

fn proxies_in(lookup: &dyn Fn(&str) -> Option<String>) -> Proxies {
    let proxies = PROXY_VARIABLES
        .into_iter()
        .filter_map(|names| {
            let value = names
                .iter()
                .filter_map(|name| lookup(name))
                .find(|value| !value.trim().is_empty())?;
            Some(names.map(|name| (name.to_owned(), value.clone())))
        })
        .flatten()
        .collect();
    let bypass = lookup("NO_PROXY")
        .or_else(|| lookup("no_proxy"))
        .unwrap_or_default();
    (proxies, bypass)
}

/// The HTTP and HTTPS proxies set in the system's network settings, as variables.
fn system_proxy() -> Proxies {
    let found = system_proxy_from(&scutil_proxy());
    if !found.0.is_empty() {
        return found;
    }
    let found = windows_proxy();
    if !found.0.is_empty() {
        return found;
    }
    gnome_proxy()
}

/// The proxy set in GNOME's settings, which its Settings app and many Linux desktops write.
#[cfg(target_os = "linux")]
fn gnome_proxy() -> Proxies {
    static LAST: std::sync::Mutex<Option<(std::time::Instant, String)>> =
        std::sync::Mutex::new(None);
    gnome_proxy_from(&quick_output(
        &LAST,
        "gsettings",
        &["list-recursively", "org.gnome.system.proxy"],
    ))
}

#[cfg(not(target_os = "linux"))]
fn gnome_proxy() -> Proxies {
    (Vec::new(), String::new())
}

/// The variables `gsettings list-recursively org.gnome.system.proxy` describes, when its
/// mode is manual. SOCKS is left out, as on macOS.
#[cfg(any(target_os = "linux", test))]
pub(super) fn gnome_proxy_from(text: &str) -> Proxies {
    let mut values = std::collections::HashMap::new();
    for line in text.lines() {
        let mut parts = line.splitn(3, ' ');
        if let (Some(schema), Some(key), Some(value)) = (parts.next(), parts.next(), parts.next()) {
            values.insert((schema, key), value.trim());
        }
    }
    let unquote = |value: &str| value.trim().trim_matches('\'').to_owned();
    let schema = "org.gnome.system.proxy";
    if values
        .get(&(schema, "mode"))
        .map(|mode| unquote(mode))
        .as_deref()
        != Some("manual")
    {
        return (Vec::new(), String::new());
    }
    let address = |kind: &str| {
        let schema = format!("{schema}.{kind}");
        let host = unquote(values.get(&(schema.as_str(), "host"))?);
        let port = values.get(&(schema.as_str(), "port"))?.trim();
        let host = match host.contains(':') && !host.starts_with('[') {
            true => format!("[{host}]"),
            false => host,
        };
        (!host.is_empty() && port != "0").then(|| format!("http://{host}:{port}"))
    };
    let http = address("http");
    let same = values
        .get(&(schema, "use-same-proxy"))
        .is_some_and(|value| value.trim() == "true");
    let https = address("https").or_else(|| http.clone().filter(|_| same));
    let mut proxies = Vec::new();
    for (url, names) in [
        (http, ["HTTP_PROXY", "http_proxy"]),
        (https, ["HTTPS_PROXY", "https_proxy"]),
    ] {
        if let Some(url) = url {
            proxies.extend(names.map(|name| (name.to_owned(), url.clone())));
        }
    }
    // A list written as GVariant text: ['localhost', '127.0.0.0/8', '::1'].
    let bypass = values
        .get(&(schema, "ignore-hosts"))
        .map(|list| {
            list.trim()
                .trim_start_matches('@')
                .trim_start_matches("as ")
                .trim_matches(['[', ']'])
                .split(',')
                .map(unquote)
                .filter_map(|entry| bypass_entry(&entry))
                .collect::<Vec<_>>()
                .join(",")
        })
        .unwrap_or_default();
    (proxies, bypass)
}

/// The proxy set in Windows' settings, as tools such as Clash set it with "system proxy".
#[cfg(windows)]
fn windows_proxy() -> Proxies {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
    };
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");
    let string = |name: &str| {
        let name = wide(name);
        let mut buffer = vec![0u16; 4096];
        let mut size = (buffer.len() * 2) as u32;
        // SAFETY: both names end in NUL, and `size` is the buffer's length in bytes.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != 0 {
            return String::new();
        }
        let written = (size as usize / 2).min(buffer.len());
        let end = buffer[..written]
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(written);
        std::ffi::OsString::from_wide(&buffer[..end])
            .to_string_lossy()
            .into_owned()
    };
    let name = wide("ProxyEnable");
    let mut enabled = 0u32;
    let mut size = 4u32;
    // SAFETY: both names end in NUL, and `size` is the DWORD's size in bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut enabled as *mut u32).cast(),
            &mut size,
        )
    };
    internet_settings_proxy(
        status == 0 && enabled != 0,
        &string("ProxyServer"),
        &string("ProxyOverride"),
    )
}

#[cfg(not(windows))]
fn windows_proxy() -> Proxies {
    (Vec::new(), String::new())
}

/// The variables Windows' proxy settings describe: `ProxyServer` is one `host:port` for
/// every protocol or a list such as `http=host:port;https=host:port`, and
/// `ProxyOverride` a list such as `localhost;127.*;<local>`. SOCKS is left out, as on
/// macOS.
#[cfg(any(windows, test))]
pub(super) fn internet_settings_proxy(enabled: bool, server: &str, overrides: &str) -> Proxies {
    if !enabled {
        return (Vec::new(), String::new());
    }
    let address = |value: &str| {
        let value = value.trim();
        match value {
            "" => None,
            _ if value.contains("://") => Some(value.to_owned()),
            _ => Some(format!("http://{value}")),
        }
    };
    let (mut http, mut https) = (None, None);
    if server.contains('=') {
        for part in server.split(';') {
            match part.split_once('=') {
                Some((kind, value)) if kind.trim().eq_ignore_ascii_case("http") => {
                    http = address(value);
                }
                Some((kind, value)) if kind.trim().eq_ignore_ascii_case("https") => {
                    https = address(value);
                }
                _ => {}
            }
        }
    } else {
        http = address(server);
        https = http.clone();
    }
    let mut proxies = Vec::new();
    for (url, names) in [
        (http, ["HTTP_PROXY", "http_proxy"]),
        (https, ["HTTPS_PROXY", "https_proxy"]),
    ] {
        if let Some(url) = url {
            proxies.extend(names.map(|name| (name.to_owned(), url.clone())));
        }
    }
    let bypass = overrides
        .split(';')
        .filter(|entry| !entry.trim().eq_ignore_ascii_case("<local>"))
        .filter_map(bypass_entry)
        .collect::<Vec<_>>()
        .join(",");
    (proxies, bypass)
}

/// What `scutil --proxy` prints.
#[cfg(target_os = "macos")]
fn scutil_proxy() -> String {
    static LAST: std::sync::Mutex<Option<(std::time::Instant, String)>> =
        std::sync::Mutex::new(None);
    quick_output(&LAST, "/usr/sbin/scutil", &["--proxy"])
}

/// What `program` prints, asked again at most every few seconds and given up on when it
/// takes too long, since every command and page read asks.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn quick_output(
    last: &std::sync::Mutex<Option<(std::time::Instant, String)>>,
    program: &str,
    args: &[&str],
) -> String {
    use std::time::{Duration, Instant};
    let mut last = last.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((at, text)) = &*last
        && at.elapsed() < Duration::from_secs(5)
    {
        return text.clone();
    }
    let text = (|| {
        let mut command = std::process::Command::new(program);
        // gsettings needs the session's D-Bus address; scutil needs nothing.
        if cfg!(target_os = "macos") {
            command.env_clear();
        }
        let mut child = command
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        let started = Instant::now();
        while child.try_wait().ok()?.is_none() {
            if started.elapsed() > Duration::from_secs(2) {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut text = String::new();
        std::io::Read::read_to_string(&mut child.stdout.take()?, &mut text).ok()?;
        Some(text)
    })()
    .unwrap_or_default();
    *last = Some((Instant::now(), text.clone()));
    text
}

#[cfg(not(target_os = "macos"))]
fn scutil_proxy() -> String {
    String::new()
}

/// The top-level settings `scutil --proxy` prints, and its exceptions list. Settings of
/// single network services, nested deeper, are left out.
fn scutil_values(text: &str) -> (std::collections::HashMap<String, String>, Vec<String>) {
    let mut values = std::collections::HashMap::new();
    let mut exceptions = Vec::new();
    let mut within: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim) {
        if line == "}" {
            within.pop();
            continue;
        }
        let (key, value) = match line.split_once(" : ") {
            Some((key, value)) => (key.trim(), value.trim()),
            None => ("", line),
        };
        if value.ends_with('{') {
            within.push(key.to_owned());
            continue;
        }
        match within.as_slice() {
            [_] => {
                values.insert(key.to_owned(), value.to_owned());
            }
            [_, list] if list == "ExceptionsList" && key.parse::<usize>().is_ok() => {
                exceptions.push(value.to_owned());
            }
            _ => {}
        }
    }
    (values, exceptions)
}

/// The address of the `kind` proxy (`HTTP` or `HTTPS`) when it is turned on.
fn enabled_proxy(values: &std::collections::HashMap<String, String>, kind: &str) -> Option<String> {
    let enabled = values
        .get(&format!("{kind}Enable"))
        .is_some_and(|v| v == "1");
    let host = values.get(&format!("{kind}Proxy"))?;
    let port = values.get(&format!("{kind}Port"))?;
    let host = match host.contains(':') && !host.starts_with('[') {
        true => format!("[{host}]"),
        false => host.clone(),
    };
    (enabled && !host.is_empty()).then(|| format!("http://{host}:{port}"))
}

/// The variables `scutil --proxy` describes. SOCKS proxies are left out: Python's pip
/// fails outright on a SOCKS proxy without an extra package.
pub(super) fn system_proxy_from(text: &str) -> Proxies {
    let (values, exceptions) = scutil_values(text);
    let mut proxies = Vec::new();
    for (kind, names) in [
        ("HTTP", ["HTTP_PROXY", "http_proxy"]),
        ("HTTPS", ["HTTPS_PROXY", "https_proxy"]),
    ] {
        if let Some(url) = enabled_proxy(&values, kind) {
            proxies.extend(names.map(|name| (name.to_owned(), url.clone())));
        }
    }
    let bypass = exceptions
        .iter()
        .filter_map(|exception| bypass_entry(exception))
        .collect::<Vec<_>>()
        .join(",");
    (proxies, bypass)
}

/// A macOS proxy exception as a `NO_PROXY` entry: `*.local` and `*example.com` name a
/// domain, `10.*` and `192.168.*` a network; other wildcards cannot be written there.
fn bypass_entry(exception: &str) -> Option<String> {
    let name = exception.trim().trim_start_matches('*');
    if name.is_empty() {
        return None;
    }
    // `169.254/16`, as macOS lists by default, written out as other programs read it.
    if let Some((address, bits)) = name.split_once('/')
        && bits.parse::<u8>().is_ok_and(|bits| bits <= 32)
    {
        let mut parts: Vec<_> = address.split('.').collect();
        if parts.len() < 4 && parts.iter().all(|part| part.parse::<u8>().is_ok()) {
            parts.resize(4, "0");
            return Some(format!("{}/{bits}", parts.join(".")));
        }
    }
    if !name.contains('*') {
        return Some(name.to_owned());
    }
    let octets = name.strip_suffix(".*")?;
    let parts: Vec<_> = octets.split('.').collect();
    let valid = parts.len() < 4 && parts.iter().all(|part| part.parse::<u8>().is_ok());
    valid.then(|| {
        let bits = parts.len() * 8;
        let mut address = parts.clone();
        address.resize(4, "0");
        format!("{}/{bits}", address.join("."))
    })
}
