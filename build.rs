fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("Cargo manifest directory");
        let plist = std::path::Path::new(&manifest).join("packaging/macos/Info.plist");
        println!("cargo:rerun-if-changed={}", plist.display());
        for argument in [
            "-Xlinker",
            "-sectcreate",
            "-Xlinker",
            "__TEXT",
            "-Xlinker",
            "__info_plist",
            "-Xlinker",
        ] {
            println!("cargo:rustc-link-arg-bin=playport={argument}");
        }
        println!("cargo:rustc-link-arg-bin=playport={}", plist.display());
    }
}
