//! Embeds the app icon into chrust.exe on Windows, so Explorer and the
//! taskbar show it.

fn main() {
    let ico = "../../assets/icon/chrust.ico";
    println!("cargo:rerun-if-changed={ico}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico);
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the app icon: {e}");
        }
    }
}
