fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/icons/app.ico");
        println!("cargo:rerun-if-changed=assets/icons/app.manifest");
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rustc-link-arg-bin=janus=/MANIFEST:NO");
        }
        embed_resource::compile_for(resource_script(), ["janus"], embed_resource::NONE)
            .manifest_required()
            .expect("embed the Janus Windows icon, application manifest and version");
    } else {
        println!("cargo:rerun-if-changed=build.rs");
    }
}

/// The icon, manifest and version information Windows shows for janus.exe: its name in
/// Task Manager, and the version in the file's Properties, from Cargo.toml.
fn resource_script() -> std::path::PathBuf {
    let env = |name: &str| std::env::var(name).unwrap_or_default();
    // Forward slashes, which the resource compiler takes and which need no escaping.
    let assets = format!(
        "{}/assets/icons",
        env("CARGO_MANIFEST_DIR").replace('\\', "/")
    );
    let version = env("CARGO_PKG_VERSION");
    let numbers = format!(
        "{},{},{},0",
        env("CARGO_PKG_VERSION_MAJOR"),
        env("CARGO_PKG_VERSION_MINOR"),
        env("CARGO_PKG_VERSION_PATCH")
    );
    let script = format!(
        r#"1 ICON "{assets}/app.ico"
1 24 "{assets}/app.manifest"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEFLAGSMASK 0x3f
FILEFLAGS 0x0
FILEOS 0x40004
FILETYPE 0x1
FILESUBTYPE 0x0
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "Janus"
            VALUE "FileDescription", "Janus"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "janus"
            VALUE "LegalCopyright", "Apache License 2.0"
            VALUE "OriginalFilename", "janus.exe"
            VALUE "ProductName", "Janus"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#
    );
    let path = std::path::Path::new(&env("OUT_DIR")).join("janus.rc");
    std::fs::write(&path, script).expect("write the Windows resource script");
    path
}
