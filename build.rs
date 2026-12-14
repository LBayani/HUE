// Встраивает значок в hue.exe (нужен rc.exe из Windows SDK; если его нет — сборка продолжится без значка).
fn main() {
    #[cfg(windows)]
    {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/icon.ico");
        if let Err(e) = r.compile() { println!("cargo:warning=значок exe не встроен: {e}"); }
    }
}
