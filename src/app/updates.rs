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
    /// The check running was started by Janus, not from the About page: a failure
    /// stays quiet, and a new version is pointed out with a bar.
    automatic: bool,
    /// A newer version the bar points out, until it is answered.
    pub notice: Option<String>,
    skipped: [u64; 3],
}

impl State {
    /// Checks once when Janus starts, unless that is turned off. Versions the user
    /// chose to skip are not pointed out.
    pub(super) fn check_on_start(
        &mut self,
        context: &egui::Context,
        settings: NetworkSettings,
        skipped: [u64; 3],
    ) {
        if self.pending.is_some() {
            return;
        }
        self.check(context, settings);
        self.automatic = true;
        self.skipped = skipped;
    }

    pub(super) fn check(&mut self, context: &egui::Context, settings: NetworkSettings) {
        if self.pending.is_some() {
            // A check Janus started is already under way: show its result here.
            self.automatic = false;
            return;
        }
        self.automatic = false;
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
                    .map_err(|_| {
                        t!(
                            "无法启动更新检查，请重试",
                            "Could not start the update check. Try again."
                        )
                        .to_string()
                    })?;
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
            Err(mpsc::TryRecvError::Disconnected) => Err(t!(
                "更新检查中断，请重试",
                "The update check was interrupted. Try again."
            )
            .into()),
        };
        self.pending = None;
        let automatic = std::mem::take(&mut self.automatic);
        self.status = match result {
            Err(_) if automatic => UpdateStatus::Idle,
            result => result.unwrap_or_else(UpdateStatus::Failed),
        };
        if let UpdateStatus::Available { version, .. } = &self.status
            && automatic
            && numbers(version) != Some(self.skipped)
        {
            self.notice = Some(version.clone());
        }
    }
}

/// A version's major, minor and patch numbers, as a skipped version is kept.
pub(super) fn numbers(version: &str) -> Option<[u64; 3]> {
    Version::parse(version)
        .ok()
        .map(|version| [version.major, version.minor, version.patch])
}

fn client(settings: &NetworkSettings) -> Result<Client, String> {
    let mut builder = Client::builder()
        .user_agent(concat!("Janus/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none());
    builder = match settings.mode {
        ProxyMode::Auto => match NetworkSettings::auto_proxies() {
            Some(proxies) => proxies
                .into_iter()
                .fold(builder.no_proxy(), |builder, proxy| builder.proxy(proxy)),
            None => builder,
        },
        ProxyMode::Direct => builder.no_proxy(),
        ProxyMode::Custom => {
            settings.validate()?;
            builder.no_proxy().proxy(
                reqwest::Proxy::all(settings.proxy_url.trim())
                    .map_err(|_| t!("代理地址无效", "The proxy address is invalid"))?,
            )
        }
    };
    builder = settings.trust(builder)?;
    builder.build().map_err(|_| {
        t!(
            "无法初始化更新检查连接",
            "Could not set up the update check connection"
        )
        .into()
    })
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    /// The release notes, in Markdown; GitHub sends null for a release without any.
    #[serde(default)]
    body: Option<String>,
    /// The files attached to it, the installers among them.
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// The name of the installer for this computer in the release of `version`, as
/// `script/package_desktop.py` names it: the kind Janus was installed from, where that
/// can be told.
pub(super) fn installer(version: &str) -> Option<String> {
    let program = std::env::current_exe().ok();
    installer_for(
        version,
        std::env::consts::OS,
        std::env::consts::ARCH,
        program.as_deref().is_some_and(installed_by_package),
    )
}

/// `packaged`: Janus runs from where its Windows installer or Debian package put it,
/// rather than from a zip or tarball unpacked wherever.
fn installer_for(version: &str, system: &str, arch: &str, packaged: bool) -> Option<String> {
    let arch = match arch {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        _ => return None,
    };
    let (system, kind) = match system {
        "macos" => ("macos", "dmg"),
        "windows" if packaged => ("windows", "msi"),
        "windows" => ("windows", "zip"),
        "linux" if packaged => ("linux", "deb"),
        "linux" => ("linux", "tar.gz"),
        _ => return None,
    };
    Some(format!("Janus-{version}-{system}-{arch}.{kind}"))
}

/// Whether `program` is where the Windows installer put Janus, in the folder it records
/// (any folder can be chosen) or in Program Files, or a file the Debian package
/// installed, as dpkg lists them: an install to `/usr` from the tarball is not one.
fn installed_by_package(program: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        [
            windows_installer_folder(),
            std::env::var_os("ProgramFiles").map(std::path::PathBuf::from),
        ]
        .into_iter()
        .flatten()
        .any(|folder| within_folder(program, &folder))
    }
    #[cfg(target_os = "linux")]
    {
        ["janus.list", "janus:amd64.list", "janus:arm64.list"]
            .iter()
            .filter_map(|name| std::fs::read_to_string(format!("/var/lib/dpkg/info/{name}")).ok())
            .any(|list| listed_by_dpkg(program, &list))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = program;
        false
    }
}

/// Whether `program` is inside `folder`, letters compared in either case, as Windows
/// paths are.
#[cfg_attr(not(windows), allow(dead_code))]
fn within_folder(program: &std::path::Path, folder: &std::path::Path) -> bool {
    let lower =
        |path: &std::path::Path| std::path::PathBuf::from(path.to_string_lossy().to_lowercase());
    !folder.as_os_str().is_empty() && lower(program).starts_with(lower(folder))
}

/// Whether dpkg's list of a package's files holds `program`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn listed_by_dpkg(program: &std::path::Path, list: &str) -> bool {
    list.lines()
        .any(|line| std::path::Path::new(line.trim_end()) == program)
}

/// The folder the Windows installer put Janus in, as it records it in the registry.
#[cfg(windows)]
fn windows_installer_folder() -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, name) = (wide("Software\\Janus"), wide("InstallFolder"));
    let mut buffer = vec![0u16; 2048];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: both names end in NUL, and `size` is the buffer's length in bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != 0 {
        return None;
    }
    let written = (size as usize / 2).min(buffer.len());
    let end = buffer[..written]
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(written);
    (end > 0).then(|| std::ffi::OsString::from_wide(&buffer[..end]).into())
}

/// The longest release notes shown, in characters.
const MAX_NOTES: usize = 20_000;

async fn fetch(client: &Client, endpoint: &str) -> Result<UpdateStatus, String> {
    let response = client
        .get(endpoint)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .map_err(|error| {
            if error.is_timeout() {
                t!(
                    "检查更新超时，请重试或检查网络设置",
                    "The update check timed out. Try again or check your network settings."
                )
                .to_string()
            } else {
                t!(
                    "无法连接 GitHub，请检查网络设置后重试",
                    "Could not connect to GitHub. Check your network settings and try again."
                )
                .to_string()
            }
        })?;
    match response.status() {
        StatusCode::NOT_FOUND => return Ok(UpdateStatus::Unpublished),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => {
            return Err(t!(
                "GitHub 暂时拒绝请求或已达到访问频率限制，请稍后重试",
                "GitHub refused the request or the rate limit was reached. Try again later."
            )
            .into());
        }
        status if !status.is_success() => {
            return Err(tf!(
                "检查更新失败（HTTP {}），请稍后重试",
                "The update check failed (HTTP {}). Try again later.",
                status.as_u16()
            ));
        }
        _ => {}
    }
    let release: Release = response.json().await.map_err(|_| {
        t!(
            "无法读取 GitHub 版本信息，请稍后重试",
            "Could not read the version info from GitHub. Try again later."
        )
        .to_string()
    })?;
    if release.draft || release.prerelease {
        return Ok(UpdateStatus::Unpublished);
    }
    let tag = release.tag_name.trim();
    let latest = Version::parse(tag.strip_prefix('v').unwrap_or(tag)).map_err(|_| {
        t!(
            "无法识别发布版本号，请前往 GitHub 查看",
            "Could not recognize the release version. Check GitHub."
        )
        .to_string()
    })?;
    // A release candidate published without GitHub's pre-release mark is one too: as a
    // skipped version keeps only its numbers, skipping it would hide the release itself.
    if !latest.pre.is_empty() {
        return Ok(UpdateStatus::Unpublished);
    }
    let current = Version::parse(env!("CARGO_PKG_VERSION"))
        .expect("Cargo package version must be valid SemVer");
    if latest.cmp_precedence(&current).is_gt() {
        let notes = release.body.unwrap_or_default();
        let notes = notes.trim();
        let notes = match notes.char_indices().nth(MAX_NOTES) {
            Some((end, _)) => format!("{}…", &notes[..end]),
            None => notes.to_owned(),
        };
        let version = latest.to_string();
        // Only a file of this release on GitHub is offered, never an address elsewhere.
        let download = installer(&version).and_then(|name| {
            release
                .assets
                .into_iter()
                .find(|asset| asset.name == name)
                .map(|asset| asset.browser_download_url)
                .filter(|url| {
                    url.starts_with(concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/download/"))
                })
        });
        Ok(UpdateStatus::Available {
            version,
            notes,
            download,
        })
    } else {
        Ok(UpdateStatus::UpToDate)
    }
}

#[cfg(test)]
mod tests;
