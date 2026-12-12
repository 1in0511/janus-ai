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
                let mut vars: Vec<_> = [
                    "HTTP_PROXY",
                    "http_proxy",
                    "HTTPS_PROXY",
                    "https_proxy",
                    "ALL_PROXY",
                    "all_proxy",
                ]
                .into_iter()
                .filter_map(|key| std::env::var_os(key).map(|value| (key.into(), value)))
                .collect();
                if vars.is_empty() {
                    return Ok(vars);
                }
                let bypass = std::env::var("NO_PROXY")
                    .or_else(|_| std::env::var("no_proxy"))
                    .unwrap_or_default();
                let bypass: OsString = format!("{bypass},localhost,127.0.0.1,::1,[::1]").into();
                vars.extend([
                    ("NO_PROXY".into(), bypass.clone()),
                    ("no_proxy".into(), bypass),
                ]);
                Ok(vars)
            }
        }
    }
}
