//! Embeds the app icon in `mao-term.exe` (Windows only; see assets/icon/).

fn main() {
    println!("cargo:rerun-if-changed=assets/icon/mao.rc");
    println!("cargo:rerun-if-changed=assets/icon/mao.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/icon/mao.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("invariant: the icon resource compiles (needs rc.exe / llvm-rc)");
    }
}
