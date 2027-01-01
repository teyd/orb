use std::{env, fs, path::Path};

use rune_update::feed::{CheckCtx, FeedOutcome, StaticJsonFeed};
use rune_update::model::{BuildChannel, InstallKind, TargetArch, TargetOs, TargetPlatform};
use rune_update::transport::{HttpRequest, HttpResponse, Transport, TransportError};
use rune_update::win_install::{
    ProductSpec, SetupMeta, append_overlay, extract_overlay_payload, read_overlay_from_path,
};

struct NoopTransport;

impl Transport for NoopTransport {
    fn get(&self, _req: &HttpRequest) -> Result<HttpResponse, TransportError> {
        Err(TransportError::Network(
            "offline manifest validation".to_string(),
        ))
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if let [cmd, manifest_path, expected_version] = args.as_slice()
        && cmd == "--verify-manifest"
    {
        return verify_manifest(
            Path::new(manifest_path),
            &expected_version.to_string_lossy(),
        );
    }

    let [stub_exe, app_exe, bundle, output, scratch] = args.as_slice() else {
        return Err(
            "usage: orb-pack orb-setup.exe orb.exe archive.tar.zst OrbSetup.exe scratch\n       orb-pack --verify-manifest latest.json <version>"
                .into(),
        );
    };
    let mut image = fs::read(stub_exe)?;
    if !image.windows(16).any(|w| w == b"RNWININSTALL_V1\0") {
        return Err("orb-setup.exe lacks Rune Windows installation support".into());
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
    if fs::read_dir(dir)?.count() != 1 || fs::read(&installed)? != fs::read(app_exe)? {
        return Err("installer content mismatch".into());
    }
    fs::remove_file(installed)?;
    fs::remove_dir(dir)?;
    Ok(())
}

fn verify_manifest(path: &Path, expected_version: &str) -> Result<(), Box<dyn std::error::Error>> {
    let body = fs::read_to_string(path)?;
    verify_manifest_body(&body, expected_version)
}

fn verify_manifest_body(
    body: &str,
    expected_version: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let feed =
        StaticJsonFeed::new("https://github.com/teyd/orb/releases/latest/download/latest.json");
    let transport = NoopTransport;
    let ctx = CheckCtx {
        transport: &transport,
        platform: TargetPlatform {
            os: TargetOs::Windows,
            arch: TargetArch::X86_64,
            install: InstallKind::WindowsBundle,
        },
        current_version: "0.0.1",
        installed_sha256: None,
        build_channel: BuildChannel::Stable,
        feed_channel: "stable",
        rollout_bucket: 0,
        preferred_targets: &[],
        cache: None,
    };
    match feed.parse_body(body, &ctx, false)? {
        FeedOutcome::Available(cand) => {
            if cand.offer.version != expected_version {
                return Err(format!(
                    "manifest version mismatch: expected {expected_version}, got {}",
                    cand.offer.version
                )
                .into());
            }
            if cand.app != "Orb" || cand.artifact != "orb" || cand.channel != "stable" {
                return Err("manifest app/artifact/channel mismatch".into());
            }
            if cand.target_key != "windows-x86_64" {
                return Err(format!("unexpected target key: {}", cand.target_key).into());
            }
            Ok(())
        }
        other => Err(format!("expected Available outcome, got {other:?}").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_valid_schema_v1_manifest_and_rejects_version_mismatch() {
        let sha = "a".repeat(64);
        let body = format!(
            r#"{{
  "schema": 1,
  "app": "Orb",
  "artifact": "orb",
  "channel": "stable",
  "sequence": 9008,
  "release": {{
    "version": "0.9.8",
    "rollout_percent": 100,
    "required": false,
    "targets": {{
      "windows-x86_64": {{
        "url": "https://github.com/teyd/orb/releases/download/v0.9.8/orb-0.9.8-windows-x64.tar.zst",
        "sha256": "{sha}",
        "size": 14168195
      }}
    }}
  }}
}}"#
        );
        verify_manifest_body(&body, "0.9.8").expect("valid manifest should pass");
        assert!(verify_manifest_body(&body, "0.9.9").is_err());
    }
}
