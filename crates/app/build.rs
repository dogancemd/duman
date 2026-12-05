//! Embeds the app icon (assets/terminal.ico) in terminal.exe on Windows.
//! Regenerate the icon from the logo with `scripts\make-icon.ps1`.

fn main() {
    println!("cargo:rerun-if-changed=assets/terminal.rc");
    println!("cargo:rerun-if-changed=assets/terminal.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/terminal.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("cannot compile the Windows icon resource");
    }
}
