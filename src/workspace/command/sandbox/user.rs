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
];
/// Version managers whose shims find versions through a folder of their own, which the
/// command's private HOME does not have.
const MANAGERS: &[(&str, &str)] = &[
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
/// read whole.
pub(super) fn tools(home: Option<&Path>, entries: &[PathBuf], covered: &[PathBuf]) -> Tools {
    let home = home.and_then(|home| home.canonicalize().ok());
    let mut tools = Tools::default();
    for entry in entries {
        if !entry.is_absolute() {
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
                    let python = ["conda", "forge", "mamba"]
                        .iter()
                        .any(|name| first.contains(name));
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
                if let Some(parent) = parent.filter(|parent| parent.components().count() > 2) {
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
    let config = home.join(".gitconfig");
    let current = fs::read_to_string(&config).unwrap_or_default();
    if !current
        .lines()
        .any(|line| line.trim().eq_ignore_ascii_case("[user]"))
    {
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
            let _ = fs::write(&config, format!("{current}{separator}[user]\n{section}"));
        }
    }
    let versions = home.join(".tool-versions");
    if !versions.exists()
        && let Some(text) = small(&user.join(".tool-versions"))
    {
        let _ = fs::write(versions, text);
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
    let mut text = String::new();
    fs::File::open(path)
        .ok()?
        .take(64 * 1024)
        .read_to_string(&mut text)
        .ok()?;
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
        let tools = tools(Some(&home), &entries, &[home.join(".nvm/versions")]);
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
