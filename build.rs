// Embeds the icon, version info, and manifest (always elevated as Administrator).
use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let assets = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../assets");
    let name = env::var("CARGO_PKG_NAME").unwrap();
    let title = if name == "setup" { "Reclaim Setup" } else { "Reclaim" };
    let dev = env::var("CARGO_FEATURE_DEV").is_ok();
    let level = if dev { "asInvoker" } else { "requireAdministrator" };
    fs::write(out.join("app.manifest"), format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
<trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges><requestedExecutionLevel level="{level}" uiAccess="false"/></requestedPrivileges></security></trustInfo>
<dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/></dependentAssembly></dependency>
<compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application><supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/></application></compatibility>
<application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings><dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness><longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware></windowsSettings></application>
</assembly>"#)).unwrap();
    fs::copy(assets.join("icon.ico"), out.join("icon.ico")).unwrap();
    fs::write(out.join("res.rc"), format!(r#"1 ICON "icon.ico"
1 24 "app.manifest"
1 VERSIONINFO
FILEVERSION 1,0,0,0
PRODUCTVERSION 1,0,0,0
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904b0"
  BEGIN
   VALUE "FileDescription", "{title}"
   VALUE "ProductName", "Reclaim"
   VALUE "FileVersion", "1.0.0"
   VALUE "ProductVersion", "1.0.0"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x409, 1200
 END
END
"#)).unwrap();
    let ok = Command::new("windres").current_dir(&out).args(["res.rc", "-O", "coff", "-o", "res.o"]).status().expect("windres missing");
    assert!(ok.success());
    // Otherwise gcc attaches its own non-admin default manifest; an empty object overrides it.
    fs::write(out.join("empty.c"), "").unwrap();
    let ok = Command::new("gcc").current_dir(&out).args(["-c", "empty.c", "-o", "default-manifest.o"]).status().expect("gcc missing");
    assert!(ok.success());
    println!("cargo:rustc-link-arg-bins=-B{}", out.display());
    println!("cargo:rustc-link-arg-bins={}", out.join("res.o").display());
    println!("cargo:rerun-if-changed=../build.rs");
    println!("cargo:rerun-if-changed=../assets/icon.ico");
}