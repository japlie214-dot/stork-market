//! Gives the Windows program its icon and name, with the Windows SDK's
//! resource compiler; without one the program is built all the same.

use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let Some(rc) = compiler() else {
        println!("cargo:warning=no rc.exe found: the program is built without its icon");
        return;
    };
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let icon = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../assets/icon.ico");
    let icon = icon.display().to_string().replace('\\', "/");
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let text = format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "FileDescription", "Stork Market"
      VALUE "ProductName", "Stork Market"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let (script, resource) = (out.join("app.rc"), out.join("app.res"));
    fs::write(&script, text).unwrap();
    match Command::new(rc).arg("/nologo").arg("/fo").arg(&resource).arg(&script).status() {
        Ok(status) if status.success() => println!("cargo:rustc-link-arg-bins={}", resource.display()),
        failed => println!("cargo:warning=rc.exe failed ({failed:?}): the program is built without its icon"),
    }
}

/// The newest Windows SDK's rc.exe.
fn compiler() -> Option<PathBuf> {
    let kits = PathBuf::from(env::var("ProgramFiles(x86)").ok()?).join("Windows Kits/10/bin");
    let mut found: Vec<PathBuf> =
        fs::read_dir(kits).ok()?.flatten().map(|e| e.path().join("x64/rc.exe")).filter(|p| p.exists()).collect();
    found.sort();
    found.pop()
}
