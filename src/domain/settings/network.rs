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
}
impl NetworkSettings {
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
