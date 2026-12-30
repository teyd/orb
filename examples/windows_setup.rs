use std::{env, fs, path::Path};

use rune_update::win_install::{
    ProductSpec, SetupMeta, append_overlay, extract_overlay_payload, read_overlay_from_path,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [exe, bundle, output, scratch] = args.as_slice() else {
        return Err("usage: windows_setup orb.exe archive.tar.zst Orb-Setup.exe scratch".into());
    };
    let mut image = fs::read(exe)?;
    if !image.windows(16).any(|w| w == b"RNWININSTALL_V1\0") {
        return Err("orb.exe lacks Rune Windows installation support".into());
    }
    let spec = ProductSpec::new("Orb", "teyd.Orb", "orb.exe", env!("CARGO_PKG_VERSION"))
        .with_scheme("teyd-orb")
        .with_publisher("teyd")
        .with_homepage("https://github.com/teyd/orb");
    let mut meta = SetupMeta::from_product(&spec);
    meta.payload_format = Some("tar.zst".into());
    let payload = fs::read(bundle)?;
    append_overlay(&mut image, &payload, &meta)?;
    fs::write(output, &image)?;
    let path = Path::new(output);
    let info = read_overlay_from_path(path)?.ok_or("missing Rune installer overlay")?;
    if info.meta != meta {
        return Err("installer metadata mismatch".into());
    }
    let dir = Path::new(scratch);
    fs::create_dir(dir)?;
    extract_overlay_payload(&mut fs::File::open(path)?, &info, dir)?;
    let installed = dir.join("orb.exe");
    if fs::read_dir(dir)?.count() != 1 || fs::read(&installed)? != fs::read(exe)? {
        return Err("installer content mismatch".into());
    }
    fs::remove_file(installed)?;
    fs::remove_dir(dir)?;
    Ok(())
}
