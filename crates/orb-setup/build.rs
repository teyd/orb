use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../assets/windows/orb.ico");
    println!("cargo:rerun-if-changed=../../assets/windows/app.manifest");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return;
    }

    winresource::WindowsResource::new()
        .set_icon("../../assets/windows/orb.ico")
        .set("ProductName", "Orb")
        .set("FileDescription", "Orb Setup")
        .set("OriginalFilename", "Orb-Setup.exe")
        .compile()
        .expect("Failed to embed Windows icon and version resources for orb-setup");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let manifest_path = manifest_dir
        .join("..")
        .join("..")
        .join("assets")
        .join("windows")
        .join("app.manifest");

    println!("cargo:rustc-link-arg-bin=orb-setup=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bin=orb-setup=/MANIFESTINPUT:{}",
        manifest_path.display()
    );

    let profile = env::var("PROFILE").unwrap_or_default();
    if profile == "release" {
        println!("cargo:rustc-link-arg-bin=orb-setup=/SUBSYSTEM:WINDOWS");
        println!("cargo:rustc-link-arg-bin=orb-setup=/ENTRY:mainCRTStartup");
        println!("cargo:rustc-link-arg-bin=orb-setup=/OPT:REF");
        println!("cargo:rustc-link-arg-bin=orb-setup=/OPT:ICF");
    }
}
