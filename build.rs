use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/windows/app.manifest");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let manifest_path = manifest_dir.join("assets").join("windows").join("app.manifest");

    // 8 MiB main thread stack (Windows defaults to 1 MiB; Rune layout recursion expects 8 MiB).
    println!("cargo:rustc-link-arg-bin=spot=/STACK:8388608");

    // Embed SegmentHeap + PerMonitorV2 manifest directly into the PE image.
    println!("cargo:rustc-link-arg-bin=spot=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bin=spot=/MANIFESTINPUT:{}",
        manifest_path.display()
    );

    // Delay-load system DLLs not required before CPU-first frame 1.
    let delay_loaded_dlls = [
        "comctl32.dll",
        "uiautomationcore.dll",
        "wintrust.dll",
        "crypt32.dll",
        "setupapi.dll",
        "ws2_32.dll",
        "winmm.dll",
        "oleaut32.dll",
        "ole32.dll",
        "shell32.dll",
        "dwrite.dll",
        "dxgi.dll",
        "psapi.dll",
        "iphlpapi.dll",
        "powrprof.dll",
        "dbghelp.dll",
        "userenv.dll",
    ];
    println!("cargo:rustc-link-lib=delayimp");
    for dll in delay_loaded_dlls {
        println!("cargo:rustc-link-arg-bin=spot=/DELAYLOAD:{dll}");
    }

    // Release builds suppress the Windows console host (~17 ms faster launch).
    let profile = env::var("PROFILE").unwrap_or_default();
    if profile == "release" {
        println!("cargo:rustc-link-arg-bin=spot=/SUBSYSTEM:WINDOWS");
        println!("cargo:rustc-link-arg-bin=spot=/ENTRY:mainCRTStartup");
    }
}
