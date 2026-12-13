fn main() {
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/hitam.ico");
        let mut res = winresource::WindowsResource::new();
        if std::path::Path::new("assets/hitam.ico").exists() {
            res.set_icon("assets/hitam.ico");
        }
        res.set("ProductName", "Hitam");
        res.set(
            "FileDescription",
            "Hitam - Multi-Format Video Player & Lossless Trimmer",
        );
        res.set("CompanyName", "Kibo4aa");
        res.set("LegalCopyright", "Copyright (c) 2026 Adys (Kibo4aa)");
        if let Err(e) = res.compile() {
            println!("cargo:warning=winresource compile skipped: {}", e);
        }
    }
}
