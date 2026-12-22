//! What commands are given of the user's own setup: the tools on their PATH, their git
//! identity and the certificates they trust. The home directory itself stays out of reach.

use crate::domain::settings::NetworkSettings;
use std::{
    ffi::OsString,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

/// Folders in the home directory that hold secrets: never read, even from the PATH.
const SECRET: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".docker",
    ".password-store",
    ".gcloud",
];
/// Folders in the home directory that belong to one tool and hold no secrets, read whole
/// when their `bin` or `shims` is on the PATH. Others, such as `~/.cargo` with its
/// registry token, have only that entry read.
const TOOL_FOLDERS: &[&str] = &[
    ".pyenv",
    ".rbenv",
    ".nodenv",
    ".asdf",
    ".volta",
    ".sdkman",
    ".nvm",
    ".bun",
    ".deno",
    ".npm-global",
    ".npm-packages",
    ".yarn",
    ".poetry",
    ".pixi",
    ".juliaup",
    ".elan",
    ".ghcup",
    ".goenv",
    ".jenv",
    ".tfenv",
    ".rvm",
    ".rye",
    "flutter",
    "google-cloud-sdk",
];
const NIX_STORE: &str = "/nix/store";
/// Version managers whose shims find versions through a folder of their own, which the
/// command's private HOME does not have.
pub(in crate::workspace) const MANAGERS: &[(&str, &str)] = &[
    ("PYENV_ROOT", ".pyenv"),
    ("RBENV_ROOT", ".rbenv"),
    ("NODENV_ROOT", ".nodenv"),
    ("VOLTA_HOME", ".volta"),
    ("ASDF_DATA_DIR", ".asdf"),
    ("SDKMAN_DIR", ".sdkman"),
    ("MISE_DATA_DIR", ".local/share/mise"),
];

/// The user's tools as commands see them.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Tools {
    /// PATH entries, in the user's order, of folders commands may read.
    pub path: Vec<PathBuf>,
    /// Folders to let commands read besides `covered`.
    pub read: Vec<PathBuf>,
    /// Variables that point version managers at their folders.
    pub variables: Vec<(OsString, OsString)>,
}

/// Which of the user's PATH `entries` commands may use, given that they already read the
/// folders `covered`. An entry in the home directory is read, and the folder around a
/// `bin` or `shims` entry with it when that folder is the tool's own (`~/.bun`,
/// `~/.pyenv`, `~/miniconda3`, `~/.nvm/versions/node/v22`), so the tool finds its
/// libraries. The home directory, its secrets and folders many programs share are never
/// read whole. An entry in a folder commands may write, `writable`, is kept on PATH as
/// it is but makes nothing readable: a command could make it a link to anywhere.
pub(super) fn tools(
    home: Option<&Path>,
    entries: &[PathBuf],
    covered: &[PathBuf],
    writable: &[PathBuf],
) -> Tools {
    let home = home.and_then(|home| home.canonicalize().ok());
    let writable: Vec<PathBuf> = writable
        .iter()
        .filter_map(|folder| folder.canonicalize().ok())
        .collect();
    let mut tools = Tools::default();
    for entry in entries {
        if !entry.is_absolute() {
            continue;
        }
        let commands_write = entry.ancestors().any(|folder| {
            folder
                .canonicalize()
                .is_ok_and(|folder| writable.iter().any(|root| folder.starts_with(root)))
        });
        if commands_write {
            if !tools.path.contains(entry) {
                tools.path.push(entry.clone());
            }
            continue;
        }
        let Ok(real) = entry.canonicalize() else {
            continue;
        };
        if !real.is_dir() || real.parent().is_none() || tools.path.contains(&real) {
            continue;
        }
        let named = |name: &str| real.file_name().is_some_and(|n| n == name);
        let parent = real
            .parent()
            .filter(|_| named("bin") || named("shims"))
            .map(Path::to_path_buf);
        let mut readable = real.clone();
        match &home {
            Some(home) if real.starts_with(home) => {
                let Some(first) = real.strip_prefix(home).unwrap().components().next() else {
                    continue;
                };
                let first = first.as_os_str().to_string_lossy();
                if SECRET.contains(&&*first) {
                    continue;
                }
                if let Some(parent) = parent.filter(|parent| parent != home) {
                    let direct = parent.parent() == Some(home.as_path());
                    let own = TOOL_FOLDERS.contains(&&*first);
                    // Conda, Miniforge and Mamba installs, whatever their folder's name.
                    let python = parent.join("conda-meta").is_dir();
                    if !direct || own || python {
                        readable = parent;
                    }
                }
            }
            Some(home) if home.starts_with(&real) => continue,
            _ => {
                if ["/proc", "/dev", "/sys"]
                    .iter()
                    .any(|system| real.starts_with(system))
                {
                    continue;
                }
                // A Nix profile's programs link from one store path into others, and
                // anyone on the computer may read the store. Elsewhere, without a home to
                // keep out, or around one (`/Volumes/Data/bin`), or beside it
                // (`/Users/Shared/bin`), only the entry is read.
                if real.starts_with(NIX_STORE) {
                    readable = PathBuf::from(NIX_STORE);
                } else if let (Some(home), Some(parent)) = (&home, parent)
                    && parent.components().count() > 2
                    && !home.starts_with(&parent)
                    && parent.parent() != home.parent()
                {
                    readable = parent;
                }
            }
        }
        tools.path.push(real);
        if !covered
            .iter()
            .chain(&tools.read)
            .any(|folder| readable.starts_with(folder))
        {
            tools.read.retain(|folder| !folder.starts_with(&readable));
            tools.read.push(readable);
        }
    }
    if let Some(home) = &home {
        let login = crate::platform::login::environment();
        for (variable, default) in MANAGERS {
            let folder = login
                .get(*variable)
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(default));
            if let Ok(folder) = folder.canonicalize()
                && covered
                    .iter()
                    .chain(&tools.read)
                    .any(|read| folder.starts_with(read))
            {
                tools.variables.push((variable.into(), folder.into()));
            }
        }
    }
    tools
}

/// Gives a command's private `home` the parts of the user's setup that commands need and
/// that hold no secrets: their git name and email, so commits are theirs and not made up
/// from the computer's name, and their global `.tool-versions`. A home kept between
/// commands keeps what is already in it.
pub(super) fn furnish(home: &Path, user: Option<&Path>) {
    let Some(user) = user else {
        return;
    };
    // Commands write in the home, so what is there is read and replaced without
    // following a link or waiting on a pipe they may have put in a file's place.
    let config = home.join(".gitconfig");
    let current = match fs::symlink_metadata(&config) {
        Ok(entry) if entry.is_file() => read(&config, false),
        // Absent, or a link or pipe in its place, which the file then replaces.
        _ => Some(String::new()),
    };
    if let Some(current) = current.filter(|current| {
        !current
            .lines()
            .any(|line| line.trim().eq_ignore_ascii_case("[user]"))
    }) {
        let mut name = None;
        let mut email = None;
        // Git reads the XDG file first, so `~/.gitconfig` wins.
        for file in [user.join(".config/git/config"), user.join(".gitconfig")] {
            let (found_name, found_email) = identity(&small(&file).unwrap_or_default());
            name = found_name.or(name);
            email = found_email.or(email);
        }
        let mut section = String::new();
        for (key, value) in [("name", name), ("email", email)] {
            if let Some(value) = value.filter(|v| !v.is_empty() && !v.contains(['\n', '\r'])) {
                let value = value.replace('\\', "\\\\").replace('"', "\\\"");
                section.push_str(&format!("\t{key} = \"{value}\"\n"));
            }
        }
        if !section.is_empty() {
            let separator = if current.is_empty() || current.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            replace(&config, &format!("{current}{separator}[user]\n{section}"));
        }
    }
    let versions = home.join(".tool-versions");
    if fs::symlink_metadata(&versions).is_err()
        && let Some(text) = small(&user.join(".tool-versions"))
    {
        replace(&versions, &text);
    }
}

/// Writes `text` to a new file beside `path` and renames it over `path`, which replaces
/// a link there instead of writing where it leads.
fn replace(path: &Path, text: &str) {
    use std::io::Write;
    let Some(name) = path.file_name() else {
        return;
    };
    let staged = path.with_file_name(format!(".{}.janus", name.to_string_lossy()));
    let create = || {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)
    };
    let file = create().or_else(|_| {
        let _ = fs::remove_file(&staged);
        create()
    });
    let written = file.and_then(|mut file| file.write_all(text.as_bytes()));
    if written.is_err() || fs::rename(&staged, path).is_err() {
        let _ = fs::remove_file(&staged);
    }
}

/// The `[user]` name and email a git config file sets, the last of each winning.
fn identity(text: &str) -> (Option<String>, Option<String>) {
    let (mut name, mut email) = (None, None);
    let mut section = String::new();
    for line in text.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[') {
            section = header
                .split(']')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            continue;
        }
        if section != "user" {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let value = match value.strip_prefix('"') {
            Some(quoted) => {
                let mut text = String::new();
                let mut characters = quoted.chars();
                while let Some(character) = characters.next() {
                    match character {
                        '"' => break,
                        '\\' => text.extend(characters.next()),
                        other => text.push(other),
                    }
                }
                text
            }
            None => value
                .split(['#', ';'])
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned(),
        };
        match key.trim().to_ascii_lowercase().as_str() {
            "name" => name = Some(value),
            "email" => email = Some(value),
            _ => {}
        }
    }
    (name, email)
}

/// A small text file, or `None`.
fn small(path: &Path) -> Option<String> {
    read(path, true)
}

/// A regular file of at most 64 KiB as text, opened without waiting on a pipe or
/// device; with `follow` false, not through a link either.
fn read(path: &Path, follow: bool) -> Option<String> {
    use std::os::unix::fs::OpenOptionsExt;
    const LIMIT: u64 = 64 * 1024;
    let flags = libc::O_NONBLOCK | if follow { 0 } else { libc::O_NOFOLLOW };
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        return None;
    }
    let mut text = String::new();
    file.take(LIMIT).read_to_string(&mut text).ok()?;
    Some(text)
}

/// Where the system keeps its root certificates.
const SYSTEM_CERTIFICATES: &[&str] = &[
    "/etc/ssl/cert.pem",
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
];

/// Writes the system's root certificates and the ones `network` adds into `folder`, for
/// a company network that inspects HTTPS, and returns the file, or `None` when nothing is
/// added.
pub(super) fn certificates(network: &NetworkSettings, folder: &Path) -> Option<PathBuf> {
    let added = network.ca_certificates.trim();
    if added.is_empty() {
        return None;
    }
    let mut added_text = Vec::new();
    fs::File::open(added)
        .ok()?
        .take(4 << 20)
        .read_to_end(&mut added_text)
        .ok()?;
    let mut bundle = SYSTEM_CERTIFICATES
        .iter()
        .find_map(|path| fs::read(path).ok())
        .unwrap_or_default();
    if !bundle.is_empty() && !bundle.ends_with(b"\n") {
        bundle.push(b'\n');
    }
    bundle.extend(added_text);
    let file = folder.join("certificates.pem");
    fs::write(&file, bundle).ok()?;
    Some(file)
}

/// The variables that point command-line tools at `file` of root certificates.
pub(super) fn certificate_variables(file: &Path) -> Vec<(OsString, OsString)> {
    [
        "SSL_CERT_FILE",
        "REQUESTS_CA_BUNDLE",
        "CURL_CA_BUNDLE",
        "GIT_SSL_CAINFO",
        "PIP_CERT",
        "CARGO_HTTP_CAINFO",
        "NODE_EXTRA_CA_CERTS",
        "DENO_CERT",
    ]
    .into_iter()
    .map(|variable| (variable.into(), file.as_os_str().to_owned()))
    .collect()
}

/// Variables that point package managers and downloaders at a mirror, as many users in
/// mainland China set in their shell profile.
pub(in crate::workspace) const MIRROR_VARIABLES: &[&str] = &[
    "GOPROXY",
    "GOSUMDB",
    "GOPRIVATE",
    "GONOPROXY",
    "GONOSUMDB",
    "PIP_INDEX_URL",
    "PIP_EXTRA_INDEX_URL",
    "PIP_TRUSTED_HOST",
    "UV_INDEX_URL",
    "UV_DEFAULT_INDEX",
    "UV_EXTRA_INDEX_URL",
    "UV_PYTHON_INSTALL_MIRROR",
    "PYTHON_BUILD_MIRROR_URL",
    "RUSTUP_DIST_SERVER",
    "RUSTUP_UPDATE_ROOT",
    "HF_ENDPOINT",
    "NPM_CONFIG_REGISTRY",
    "npm_config_registry",
    "YARN_NPM_REGISTRY_SERVER",
    "BUN_CONFIG_REGISTRY",
    "NVM_NODEJS_ORG_MIRROR",
    "ELECTRON_MIRROR",
    "SASS_BINARY_SITE",
    "PUPPETEER_DOWNLOAD_BASE_URL",
    "PLAYWRIGHT_DOWNLOAD_HOST",
];

/// A variable as the login shell sets it, else as Janus was started with it.
pub(super) fn login_variable(name: &str) -> Option<String> {
    crate::platform::login::environment()
        .get(name)
        .cloned()
        .or_else(|| std::env::var(name).ok())
}

/// Whether `value` holds an address with a user name or password in it.
fn has_credentials(value: &str) -> bool {
    value.split([' ', ',', '|', '\n']).any(|part| {
        part.split_once("://")
            .is_some_and(|(_, rest)| rest.split('/').next().unwrap_or_default().contains('@'))
    })
}

/// The package mirrors the user set, as variables for commands: those of
/// `MIRROR_VARIABLES` in `environment`, then pip's index from its configuration file
/// and npm's registry from `~/.npmrc` under `home`. Nothing with a password in it.
pub(super) fn mirrors(
    environment: &dyn Fn(&str) -> Option<String>,
    home: Option<&Path>,
) -> Vec<(OsString, OsString)> {
    let mut found: Vec<(String, String)> = MIRROR_VARIABLES
        .iter()
        .filter_map(|name| Some((name.to_string(), environment(name)?)))
        .filter(|(_, value)| !value.is_empty() && !has_credentials(value))
        .collect();
    let mut add = |name: &str, value: &str| {
        let value = value.trim().trim_matches(['"', '\'']);
        if !value.is_empty()
            && !has_credentials(value)
            && !found.iter().any(|(set, _)| set.eq_ignore_ascii_case(name))
        {
            found.push((name.to_owned(), value.to_owned()));
        }
    };
    if let Some(home) = home {
        for file in [
            "Library/Application Support/pip/pip.conf",
            ".config/pip/pip.conf",
            ".pip/pip.conf",
        ] {
            let Some(text) = small(&home.join(file)) else {
                continue;
            };
            let mut global = false;
            for line in text.lines().map(str::trim) {
                if line.starts_with('[') {
                    global = line.eq_ignore_ascii_case("[global]")
                        || line.eq_ignore_ascii_case("[install]");
                    continue;
                }
                let Some((key, value)) = line.split_once('=') else {
                    continue;
                };
                // Continuation lines of a list are not read; the first entry is enough.
                match (global, key.trim()) {
                    (true, "index-url") => add("PIP_INDEX_URL", value),
                    (true, "extra-index-url") => add("PIP_EXTRA_INDEX_URL", value),
                    (true, "trusted-host") => add("PIP_TRUSTED_HOST", value),
                    _ => {}
                }
            }
            break;
        }
        if let Some(text) = small(&home.join(".npmrc")) {
            for line in text.lines().map(str::trim) {
                if let Some((key, value)) = line.split_once('=')
                    && key.trim() == "registry"
                {
                    add("npm_config_registry", value);
                }
            }
        }
    }
    found
        .into_iter()
        .map(|(name, value)| (name.into(), value.into()))
        .collect()
}

/// The `[source.…]` tables of the user's Cargo configuration, which replace crates.io
/// with a mirror, for the private home's own when it has none. Credentials are kept in
/// another file, and `[http]` and `[registries]` tables are left out.
pub(super) fn furnish_cargo(home: &Path, user: Option<&Path>) {
    let Some(user) = user else {
        return;
    };
    let config = home.join(".cargo/config.toml");
    if fs::symlink_metadata(&config).is_ok()
        || fs::symlink_metadata(home.join(".cargo/config")).is_ok()
    {
        return;
    }
    let Some(text) = [".cargo/config.toml", ".cargo/config"]
        .iter()
        .find_map(|file| small(&user.join(file)))
    else {
        return;
    };
    let mut sources = String::new();
    let mut keep = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            keep = trimmed.starts_with("[source.") || trimmed.starts_with("[source]");
        }
        if keep && !has_credentials(trimmed) {
            sources.push_str(line);
            sources.push('\n');
        }
    }
    if !sources.is_empty() && fs::create_dir_all(home.join(".cargo")).is_ok() {
        replace(&config, &sources);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> PathBuf {
        tempfile::Builder::new()
            .prefix("janus-user-tools-")
            .tempdir()
            .unwrap()
            .keep()
            .canonicalize()
            .unwrap()
    }

    #[test]
    fn package_mirrors_reach_commands_without_passwords() {
        let user = folder();
        fs::create_dir_all(user.join(".config/pip")).unwrap();
        fs::write(
            user.join(".config/pip/pip.conf"),
            "[global]\nindex-url = https://mirrors.aliyun.com/pypi/simple/\ntrusted-host = mirrors.aliyun.com\n[freeze]\nindex-url = https://ignored.example/\n",
        )
        .unwrap();
        fs::write(
            user.join(".npmrc"),
            "registry=https://registry.npmmirror.com\n//registry.npmmirror.com/:_authToken=secret\n",
        )
        .unwrap();
        let environment = |name: &str| match name {
            "GOPROXY" => Some("https://goproxy.cn,direct".to_owned()),
            "HF_ENDPOINT" => Some("https://user:token@hf-mirror.com".to_owned()),
            "OPENAI_API_KEY" => Some("secret".to_owned()),
            _ => None,
        };
        let found: Vec<(String, String)> = mirrors(&environment, Some(&user))
            .into_iter()
            .map(|(name, value)| {
                (
                    name.to_string_lossy().into_owned(),
                    value.to_string_lossy().into_owned(),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("GOPROXY", "https://goproxy.cn,direct"),
                ("PIP_INDEX_URL", "https://mirrors.aliyun.com/pypi/simple/"),
                ("PIP_TRUSTED_HOST", "mirrors.aliyun.com"),
                ("npm_config_registry", "https://registry.npmmirror.com"),
            ]
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
        );
        // Cargo's mirror, without its other tables, into a home that has none yet.
        fs::create_dir_all(user.join(".cargo")).unwrap();
        fs::write(
            user.join(".cargo/config.toml"),
            "[http]\nproxy = \"http://u:p@proxy:1\"\n[source.crates-io]\nreplace-with = 'rsproxy'\n[source.rsproxy]\nregistry = \"sparse+https://rsproxy.cn/index/\"\n[net]\ngit-fetch-with-cli = true\n",
        )
        .unwrap();
        let home = folder();
        furnish_cargo(&home, Some(&user));
        assert_eq!(
            fs::read_to_string(home.join(".cargo/config.toml")).unwrap(),
            "[source.crates-io]\nreplace-with = 'rsproxy'\n[source.rsproxy]\nregistry = \"sparse+https://rsproxy.cn/index/\"\n"
        );
        fs::write(home.join(".cargo/config.toml"), "# the command's own\n").unwrap();
        furnish_cargo(&home, Some(&user));
        assert_eq!(
            fs::read_to_string(home.join(".cargo/config.toml")).unwrap(),
            "# the command's own\n"
        );
        fs::remove_dir_all(user).unwrap();
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn path_entries_in_home_are_read_with_their_tool_but_never_with_home_or_secrets() {
        let root = folder();
        let home = root.join("home");
        let elsewhere = root.join("opt/conda");
        for path in [
            ".bun/bin",
            ".pyenv/shims",
            ".pyenv/versions",
            ".cargo/bin",
            ".pulumi/bin",
            ".local/bin",
            ".ssh/bin",
            "bin",
            "go/bin",
            "miniconda3/bin",
            "miniconda3/conda-meta",
            "Documents/tools/bin",
            ".nvm/versions/node/v22/bin",
        ] {
            fs::create_dir_all(home.join(path)).unwrap();
        }
        fs::create_dir_all(elsewhere.join("bin")).unwrap();
        let entries: Vec<PathBuf> = [
            ".bun/bin",
            ".pyenv/shims",
            ".cargo/bin",
            ".pulumi/bin",
            ".local/bin",
            ".ssh/bin",
            "bin",
            "go/bin",
            "miniconda3/bin",
            "Documents/tools/bin",
            ".nvm/versions/node/v22/bin",
            "missing/bin",
        ]
        .iter()
        .map(|path| home.join(path))
        .chain([
            home.clone(),
            root.clone(),
            PathBuf::from("relative/bin"),
            elsewhere.join("bin"),
            home.join(".bun/bin"),
        ])
        .collect();
        let tools = tools(Some(&home), &entries, &[home.join(".nvm/versions")], &[]);
        let expected_path: Vec<PathBuf> = [
            ".bun/bin",
            ".pyenv/shims",
            ".cargo/bin",
            ".pulumi/bin",
            ".local/bin",
            "bin",
            "go/bin",
            "miniconda3/bin",
            "Documents/tools/bin",
            ".nvm/versions/node/v22/bin",
        ]
        .iter()
        .map(|path| home.join(path))
        .chain([elsewhere.join("bin")])
        .collect();
        assert_eq!(tools.path, expected_path);
        let expected_read: Vec<PathBuf> = [
            ".bun",
            ".pyenv",
            ".cargo/bin",
            ".pulumi/bin",
            ".local/bin",
            "bin",
            "go/bin",
            "miniconda3",
            "Documents/tools",
        ]
        .iter()
        .map(|path| home.join(path))
        .chain([elsewhere])
        .collect();
        assert_eq!(tools.read, expected_read);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn path_entries_commands_could_relink_or_that_share_a_folder_read_nothing_more() {
        let root = folder();
        let home = root.join("home");
        let work = home.join("work");
        for path in [".config/gh", "forgejo/bin", "work"] {
            fs::create_dir_all(home.join(path)).unwrap();
        }
        fs::create_dir_all(root.join("Shared/bin")).unwrap();
        // A workspace on PATH whose folder a command swapped for a link to secrets.
        std::os::unix::fs::symlink(home.join(".config"), work.join("scripts")).unwrap();
        let entries = vec![
            work.join("scripts"),
            work.join("scripts/gh"),
            home.join("forgejo/bin"),
            root.join("Shared/bin"),
        ];
        let tools = tools(Some(&home), &entries, &[], std::slice::from_ref(&work));
        assert_eq!(
            tools.path,
            [
                work.join("scripts"),
                work.join("scripts/gh"),
                home.join("forgejo/bin"),
                root.join("Shared/bin"),
            ]
        );
        assert_eq!(
            tools.read,
            [home.join("forgejo/bin"), root.join("Shared/bin")]
        );
        // Without a home to keep out, a `bin` entry is read alone.
        let alone = super::tools(None, &[home.join("forgejo/bin")], &[], &[]);
        assert_eq!(alone.read, [home.join("forgejo/bin")]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_user_s_git_identity_and_tool_versions_reach_the_private_home() {
        let root = folder();
        let (user, home) = (root.join("user"), root.join("home"));
        fs::create_dir_all(user.join(".config/git")).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(
            user.join(".config/git/config"),
            "[user]\n\tname = Old Name\n\temail = xdg@example.com\n",
        )
        .unwrap();
        fs::write(
            user.join(".gitconfig"),
            "[core]\n\teditor = vim\n[User]\n\tname = \"Ada \\\"A\\\" Lovelace\" ; note\n[alias]\n\temail = no\n",
        )
        .unwrap();
        fs::write(user.join(".tool-versions"), "nodejs 22.1.0\n").unwrap();
        furnish(&home, Some(&user));
        let config = fs::read_to_string(home.join(".gitconfig")).unwrap();
        assert_eq!(
            config,
            "[user]\n\tname = \"Ada \\\"A\\\" Lovelace\"\n\temail = \"xdg@example.com\"\n"
        );
        assert_eq!(
            identity(&config),
            (
                Some("Ada \"A\" Lovelace".into()),
                Some("xdg@example.com".into())
            )
        );
        assert_eq!(
            fs::read_to_string(home.join(".tool-versions")).unwrap(),
            "nodejs 22.1.0\n"
        );
        // A home kept between commands keeps an identity set there.
        fs::write(home.join(".gitconfig"), "[user]\n\tname = Agent\n").unwrap();
        furnish(&home, Some(&user));
        assert_eq!(
            fs::read_to_string(home.join(".gitconfig")).unwrap(),
            "[user]\n\tname = Agent\n"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn links_and_pipes_a_command_leaves_in_the_home_are_replaced_not_followed() {
        let root = folder();
        let (user, home, outside) = (root.join("user"), root.join("home"), root.join("outside"));
        for folder in [&user, &home, &outside] {
            fs::create_dir_all(folder).unwrap();
        }
        fs::write(user.join(".gitconfig"), "[user]\n\tname = Ada\n").unwrap();
        fs::write(user.join(".tool-versions"), "nodejs 22.1.0\n").unwrap();
        fs::write(outside.join("chat.db"), [0xff, 0xfe, 0]).unwrap();
        std::os::unix::fs::symlink(outside.join("chat.db"), home.join(".gitconfig")).unwrap();
        std::os::unix::fs::symlink(outside.join("new"), home.join(".tool-versions")).unwrap();
        furnish(&home, Some(&user));
        assert_eq!(fs::read(outside.join("chat.db")).unwrap(), [0xff, 0xfe, 0]);
        assert!(!outside.join("new").exists());
        let config = home.join(".gitconfig");
        assert!(fs::symlink_metadata(&config).unwrap().is_file());
        assert_eq!(
            fs::read_to_string(&config).unwrap(),
            "[user]\n\tname = \"Ada\"\n"
        );
        // A pipe there neither holds the command up nor stays.
        fs::remove_file(&config).unwrap();
        let fifo = std::ffi::CString::new(config.to_str().unwrap()).unwrap();
        // SAFETY: the path is NUL-terminated.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        furnish(&home, Some(&user));
        assert!(fs::symlink_metadata(&config).unwrap().is_file());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn added_certificates_are_trusted_beside_the_system_s() {
        let root = folder();
        let added = root.join("company.pem");
        fs::write(&added, "-----BEGIN CERTIFICATE-----\nCOMPANY\n").unwrap();
        let mut network = NetworkSettings::default();
        assert_eq!(certificates(&network, &root), None);
        network.ca_certificates = added.to_string_lossy().into_owned();
        let file = certificates(&network, &root).unwrap();
        let bundle = fs::read_to_string(&file).unwrap();
        assert!(bundle.ends_with("COMPANY\n"));
        if SYSTEM_CERTIFICATES
            .iter()
            .any(|path| Path::new(path).is_file())
        {
            assert!(bundle.matches("BEGIN CERTIFICATE").count() > 10);
        }
        assert!(
            certificate_variables(&file)
                .iter()
                .any(|(name, value)| name == "SSL_CERT_FILE" && Path::new(value) == file)
        );
        fs::remove_dir_all(root).unwrap();
    }
}
