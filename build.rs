//! Embeds the icons, version information and application manifest in the
//! Windows executable.

use std::{env, fs, path::PathBuf};

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("Cargo manifest directory"));
    let out = PathBuf::from(env::var("OUT_DIR").expect("Cargo output directory"));
    let icon = root.join("packaging/windows/playport.ico");
    let classic = root.join("packaging/windows/playport-classic.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-changed={}", classic.display());

    let version = env::var("CARGO_PKG_VERSION").expect("package version");
    let part = |name: &str| env::var(name).expect("package version part");
    let numeric = format!(
        "{},{},{},0",
        part("CARGO_PKG_VERSION_MAJOR"),
        part("CARGO_PKG_VERSION_MINOR"),
        part("CARGO_PKG_VERSION_PATCH")
    );
    let dotted = numeric.replace(',', ".");

    let manifest = out.join("playport.manifest");
    fs::write(&manifest, MANIFEST.replace("{version}", &dotted)).expect("write manifest");

    let rc = out.join("playport.rc");
    let script = RESOURCES
        .replace("{icon}", &rc_path(&icon))
        .replace("{classic}", &rc_path(&classic))
        .replace("{manifest}", &rc_path(&manifest))
        .replace("{numeric}", &numeric)
        .replace("{version}", &version);
    fs::write(&rc, script).expect("write resource script");
    embed_resource::compile_for(&rc, ["playport"], embed_resource::NONE)
        .manifest_required()
        .expect("compile Windows resources");
}

/// A path as a resource script string literal.
fn rc_path(path: &std::path::Path) -> String {
    format!("\"{}\"", path.display().to_string().replace('\\', "\\\\"))
}

const RESOURCES: &str = r#"#pragma code_page(65001)
1 ICON {icon}
2 ICON {classic}
1 24 {manifest}

1 VERSIONINFO
FILEVERSION {numeric}
PRODUCTVERSION {numeric}
FILEFLAGSMASK 0x3f
FILEFLAGS 0x0
FILEOS 0x40004
FILETYPE 0x1
FILESUBTYPE 0x0
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "PlayPort"
            VALUE "FileDescription", "PlayPort"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "playport"
            VALUE "OriginalFilename", "playport.exe"
            VALUE "ProductName", "PlayPort"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#;

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="PlayPort" version="{version}" processorArchitecture="amd64"/>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
        processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <!-- Windows 10 and 11 -->
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
    </windowsSettings>
  </application>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>
"#;
