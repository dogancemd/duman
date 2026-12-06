//! Embeds the app icon (assets/duman.ico) in duman.exe on Windows.
//! Regenerate the icon from the logo with `scripts\make-icon.ps1`.

fn main() {
    println!("cargo:rerun-if-changed=assets/duman.rc");
    println!("cargo:rerun-if-changed=assets/duman.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/duman.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("cannot compile the Windows icon resource");
    }
}
