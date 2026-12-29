//! Local diagnostics. Only fixed messages from the Spot service are admitted.
use std::io::Write;
use std::sync::Mutex;
use tracing_appender::non_blocking::{NonBlocking, NonBlockingBuilder, WorkerGuard};
use tracing_appender::rolling::{RollingFileAppender, Rotation};

static OUTPUT: Mutex<Option<(NonBlocking, WorkerGuard)>> = Mutex::new(None);

pub struct LogGuard;

impl Drop for LogGuard {
    fn drop(&mut self) {
        configure(false);
    }
}

pub fn install() -> LogGuard {
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_env_filter("off,spot::riot=debug,spot::diagnostics=info")
        .with_writer(|| -> Box<dyn Write> {
            match OUTPUT.lock().unwrap().as_ref() {
                Some((writer, _)) => Box::new(writer.clone()),
                None => Box::new(std::io::sink()),
            }
        })
        .init();
    LogGuard
}

fn open(dir: &std::path::Path) -> Option<(NonBlocking, WorkerGuard)> {
    let file = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("spot")
        .filename_suffix("log")
        .max_log_files(7)
        .build(dir)
        .ok()?;
    Some(
        NonBlockingBuilder::default()
            .buffered_lines_limit(1024)
            .lossy(true)
            .finish(file),
    )
}

pub fn configure(enabled: bool) -> bool {
    let mut output = OUTPUT.lock().unwrap();
    if !enabled {
        let previous = output.take();
        drop(output);
        drop(previous);
        return true;
    }
    if output.is_some() {
        return true;
    }
    let Some(base) = std::env::var_os("LOCALAPPDATA") else {
        return false;
    };
    *output = open(&std::path::PathBuf::from(base).join("Spot/logs"));
    let ok = output.is_some();
    drop(output);
    if ok {
        tracing::info!("diagnostics enabled, Spot {}", env!("CARGO_PKG_VERSION"));
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_flush_on_shutdown_and_settings_override_build_defaults() {
        let mut settings: crate::models::AppSettings = toml::from_str("").unwrap();
        assert_eq!(settings.logging_enabled(), cfg!(debug_assertions));
        settings.diagnostic_logging = Some(!cfg!(debug_assertions));
        let saved = toml::to_string(&settings).unwrap();
        let restored: crate::models::AppSettings = toml::from_str(&saved).unwrap();
        assert_eq!(restored.logging_enabled(), !cfg!(debug_assertions));
        let dir = std::env::temp_dir().join(format!("spot-log-{}", std::process::id()));
        let (mut writer, guard) = open(&dir).unwrap();
        writeln!(writer, "session ended").unwrap();
        drop(writer);
        drop(guard);
        let file = std::fs::read_dir(&dir)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap().trim(),
            "session ended"
        );
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
