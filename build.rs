fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/icons/app.ico");
        println!("cargo:rerun-if-changed=assets/icons/app.rc");
        println!("cargo:rerun-if-changed=assets/icons/app.manifest");
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rustc-link-arg-bin=janus=/MANIFEST:NO");
        }
        embed_resource::compile_for("assets/icons/app.rc", ["janus"], embed_resource::NONE)
            .manifest_required()
            .expect("embed the Janus Windows icon and application manifest");
    } else {
        println!("cargo:rerun-if-changed=build.rs");
    }
}
