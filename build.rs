//! Puts the icon, the version number and the "run as administrator" request into the .exe.

use std::{env, fs, path::Path};

fn main() {
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let root = env::var("CARGO_MANIFEST_DIR").unwrap().replace('\\', "/");
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let mut numbers: Vec<&str> = version.split(['.', '-']).take(3).collect();
    numbers.push("0");
    let numbers = numbers.join(",");
    // 24 is the number Windows gives manifests, and 0x40004 means "a 64-bit Windows program".
    let script = format!(
        r#"#pragma code_page(65001)
1 ICON "{root}/assets/app.ico"
1 24 "{root}/assets/app.manifest"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 0x1
{{
  BLOCK "StringFileInfo"
  {{
    BLOCK "040904B0"
    {{
      VALUE "CompanyName", "Nicholas Bly"
      VALUE "FileDescription", "Latency Optimizer"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "LatencyOptimizer"
      VALUE "LegalCopyright", "MIT License"
      VALUE "OriginalFilename", "LatencyOptimizer.exe"
      VALUE "ProductName", "Windows 11 Latency Optimizer"
      VALUE "ProductVersion", "{version}"
    }}
  }}
  BLOCK "VarFileInfo"
  {{
    VALUE "Translation", 0x409, 1200
  }}
}}
"#
    );
    let file = Path::new(&env::var("OUT_DIR").unwrap()).join("app.rc");
    fs::write(&file, script).unwrap();
    // Only the app itself, so tests don't ask for administrator rights.
    embed_resource::compile_for(&file, ["LatencyOptimizer"], embed_resource::NONE).manifest_required().unwrap();
}
