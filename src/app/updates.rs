use crate::{
    domain::settings::{NetworkSettings, ProxyMode},
    ui::pages::settings::UpdateStatus,
};
use eframe::egui;
use reqwest::{Client, StatusCode};
use semver::Version;
use serde::Deserialize;
use std::{sync::mpsc, time::Duration};

const LATEST_RELEASE: &str = "https://api.github.com/repos/1in0511/janus-ai/releases/latest";

#[derive(Default)]
pub(super) struct State {
    pub status: UpdateStatus,
    pending: Option<mpsc::Receiver<Result<UpdateStatus, String>>>,
}

impl State {
    pub(super) fn check(&mut self, context: &egui::Context, settings: NetworkSettings) {
        if self.pending.is_some() {
            return;
        }
        let (send, receive) = mpsc::channel();
        self.pending = Some(receive);
        self.status = UpdateStatus::Checking;
        context.request_repaint();
        let context = context.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| "无法启动更新检查，请重试".to_string())?;
                runtime.block_on(async { fetch(&client(&settings)?, LATEST_RELEASE).await })
            })();
            let _ = send.send(result);
            context.request_repaint();
        });
    }

    pub(super) fn poll(&mut self) {
        let Some(receiver) = &self.pending else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("更新检查中断，请重试".into()),
        };
        self.pending = None;
        self.status = result.unwrap_or_else(UpdateStatus::Failed);
    }
}

fn client(settings: &NetworkSettings) -> Result<Client, String> {
    let mut builder = Client::builder()
        .user_agent(concat!("Janus/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none());
    builder = match settings.mode {
        ProxyMode::Auto => builder,
        ProxyMode::Direct => builder.no_proxy(),
        ProxyMode::Custom => {
            settings.validate()?;
            builder
                .no_proxy()
                .proxy(reqwest::Proxy::all(settings.proxy_url.trim()).map_err(|_| "代理地址无效")?)
        }
    };
    builder.build().map_err(|_| "无法初始化更新检查连接".into())
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

async fn fetch(client: &Client, endpoint: &str) -> Result<UpdateStatus, String> {
    let response = client
        .get(endpoint)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .map_err(|error| {
            if error.is_timeout() {
                "检查更新超时，请重试或检查网络设置".to_string()
            } else {
                "无法连接 GitHub，请检查网络设置后重试".to_string()
            }
        })?;
    match response.status() {
        StatusCode::NOT_FOUND => return Ok(UpdateStatus::Unpublished),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => {
            return Err("GitHub 暂时拒绝请求或已达到访问频率限制，请稍后重试".into());
        }
        status if !status.is_success() => {
            return Err(format!(
                "检查更新失败（HTTP {}），请稍后重试",
                status.as_u16()
            ));
        }
        _ => {}
    }
    let release: Release = response
        .json()
        .await
        .map_err(|_| "无法读取 GitHub 版本信息，请稍后重试".to_string())?;
    if release.draft || release.prerelease {
        return Ok(UpdateStatus::Unpublished);
    }
    let tag = release.tag_name.trim();
    let latest = Version::parse(tag.strip_prefix('v').unwrap_or(tag))
        .map_err(|_| "无法识别发布版本号，请前往 GitHub 查看".to_string())?;
    let current = Version::parse(env!("CARGO_PKG_VERSION"))
        .expect("Cargo package version must be valid SemVer");
    if latest.cmp_precedence(&current).is_gt() {
        Ok(UpdateStatus::Available(latest.to_string()))
    } else {
        Ok(UpdateStatus::UpToDate)
    }
}

#[cfg(test)]
mod tests;
