fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("Cargo manifest directory");
    let project = std::path::Path::new(&manifest);
    let target = std::env::var("CARGO_CFG_TARGET_OS");
    if target.as_deref() == Ok("macos") {
        let plist = project.join("packaging/macos/Info.plist");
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
    } else if target.as_deref() == Ok("windows") {
        let icon = project.join("packaging/windows/playport.res");
        println!("cargo:rerun-if-changed={}", icon.display());
        println!("cargo:rustc-link-arg-bin=playport={}", icon.display());
    }
}
