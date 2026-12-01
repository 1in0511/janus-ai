//! On Linux, put a launcher for the installed app on the desktop once. macOS apps live in
//! /Applications and the app drawer, and the Windows installer makes its own shortcuts.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub(crate) fn on_installed_launch() {
    let Some(target) = installed_target() else {
        return;
    };
    std::thread::spawn(move || {
        let Some(desktop) = dirs::desktop_dir() else {
            return;
        };
        if !desktop.is_dir() || dirs::home_dir().as_ref() == Some(&desktop) {
            return;
        }
        if let Err(err) = install_once(&target, &desktop, &janus::paths::data_directory()) {
            eprintln!("Janus desktop shortcut: {err}");
        }
    });
}

#[cfg(target_os = "linux")]
fn installed_target() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let entry =
        PathBuf::from("/usr/share/applications").join(format!("{}.desktop", janus::DESKTOP_APP_ID));
    (exe == Path::new("/usr/bin/janus") && entry.is_file()).then_some(entry)
}

fn install_once(target: &Path, desktop: &Path, data: &Path) -> io::Result<()> {
    let marker = data.join("desktop-shortcut-created");
    if marker.try_exists()? {
        return Ok(());
    }
    fs::create_dir_all(data)?;
    let name = target.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    match create_shortcut(target, &desktop.join(name)) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err),
    }
    fs::write(marker, [])
}

#[cfg(target_os = "linux")]
fn create_shortcut(target: &Path, shortcut: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mut temp = tempfile::NamedTempFile::new_in(shortcut.parent().unwrap())?;
    io::copy(&mut fs::File::open(target)?, &mut temp)?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o755))?;
    temp.persist_noclobber(shortcut)?;
    // GNOME records launcher trust in the logged-in user's GVfs metadata.
    let _ = std::process::Command::new("gio")
        .arg("set")
        .arg(shortcut)
        .args(["metadata::trusted", "true"])
        .output();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_once_and_respects_an_existing_desktop_item() {
        let dir = tempfile::tempdir().unwrap();
        let desktop = dir.path().join("Desktop");
        let data = dir.path().join("data");
        fs::create_dir(&desktop).unwrap();
        let target = dir.path().join("Janus.desktop");
        let shortcut = desktop.join("Janus.desktop");
        fs::write(&target, "launcher").unwrap();
        install_once(&target, &desktop, &data).unwrap();
        assert_eq!(fs::read(&shortcut).unwrap(), b"launcher");
        fs::remove_file(&shortcut).unwrap();
        install_once(&target, &desktop, &data).unwrap();
        assert!(!shortcut.exists());
        fs::write(&shortcut, "user file").unwrap();
        install_once(&target, &desktop, &dir.path().join("fresh")).unwrap();
        assert_eq!(fs::read(&shortcut).unwrap(), b"user file");
    }
}
