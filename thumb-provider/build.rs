fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let def_path = std::path::Path::new(&manifest_dir).join("hitam_thumb.def");
    println!("cargo:rerun-if-changed=hitam_thumb.def");
    println!("cargo:rustc-cdylib-link-arg=/DEF:{}", def_path.display());
}
