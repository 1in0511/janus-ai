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

impl NetworkSettings {
    /// `builder`, also trusting the certificates `ca_certificates` names.
    pub(crate) fn trust(
        &self,
        builder: reqwest::ClientBuilder,
    ) -> Result<reqwest::ClientBuilder, String> {
        Ok(self
            .parsed()?
            .into_iter()
            .fold(builder, |builder, certificate| {
                builder.add_root_certificate(certificate)
            }))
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
        let size = std::fs::metadata(path)
            .map_err(|error| unreadable(&error))?
            .len();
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
            ProxyMode::Auto => {
                // Janus's own environment, else the one the login shell exports (an app
                // opened from the Finder has none), else the system's proxy settings.
                let mut found = proxies_in(&|key| std::env::var(key).ok());
                if found.0.is_empty() {
                    found =
                        proxies_in(&|key| crate::platform::login::environment().get(key).cloned());
                }
                if found.0.is_empty() {
                    found = system_proxy();
                }
                let (proxies, bypass) = found;
                let mut vars: Vec<(OsString, OsString)> = proxies
                    .into_iter()
                    .map(|(key, value)| (key.into(), value.into()))
                    .collect();
                if vars.is_empty() {
                    return Ok(vars);
                }
                let bypass: OsString = format!("{bypass},localhost,127.0.0.1,::1,[::1]")
                    .trim_start_matches(',')
                    .into();
                vars.extend([
                    ("NO_PROXY".into(), bypass.clone()),
                    ("no_proxy".into(), bypass),
                ]);
                Ok(vars)
            }
        }
    }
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
#[cfg(target_os = "macos")]
fn system_proxy() -> Proxies {
    let Ok(output) = std::process::Command::new("/usr/sbin/scutil")
        .arg("--proxy")
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
    else {
        return Default::default();
    };
    system_proxy_from(&String::from_utf8_lossy(&output.stdout))
}

#[cfg(not(target_os = "macos"))]
fn system_proxy() -> Proxies {
    Default::default()
}

/// The variables `scutil --proxy` describes. SOCKS proxies are left out: Python's pip
/// fails outright on a SOCKS proxy without an extra package.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn system_proxy_from(text: &str) -> Proxies {
    let mut values = std::collections::HashMap::new();
    let mut exceptions = Vec::new();
    for line in text.lines().map(str::trim) {
        let Some((key, value)) = line.split_once(" : ") else {
            continue;
        };
        if key.parse::<usize>().is_ok() {
            exceptions.push(value.trim().to_owned());
        } else {
            values.insert(key.trim().to_owned(), value.trim().to_owned());
        }
    }
    let proxy = |kind: &str| {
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
    };
    let mut proxies = Vec::new();
    for (kind, names) in [
        ("HTTP", ["HTTP_PROXY", "http_proxy"]),
        ("HTTPS", ["HTTPS_PROXY", "https_proxy"]),
    ] {
        if let Some(url) = proxy(kind) {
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
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn bypass_entry(exception: &str) -> Option<String> {
    let name = exception.trim().trim_start_matches('*');
    if name.is_empty() {
        return None;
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
