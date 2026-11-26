//! A file-only logger for the `log` facade.
//!
//! The TUI owns the terminal, so this logger never writes to stdout or
//! stderr: every record goes to the log file and nowhere else. Write errors
//! are dropped for the same reason.
//!
//! Line format (local time, millisecond precision):
//!
//! ```text
//! 2026-11-26 14:03:12.345 INFO  [wire] SEND TIRO 1 B7
//! ```

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use battleship_core::Role;
use chrono::Local;
use log::{LevelFilter, Log, Metadata, Record, info};

/// The file used when `--log` is not given: `battleship-<role>.log` in the
/// working directory.
pub fn default_path(role: Role) -> PathBuf {
    PathBuf::from(format!("battleship-{role}.log"))
}

/// The `--log` path if given, otherwise [`default_path`].
pub fn resolve_path(role: Role, log_override: Option<&Path>) -> PathBuf {
    log_override.map_or_else(|| default_path(role), Path::to_path_buf)
}

/// Opens (appending to) the log file and installs it as the global logger.
///
/// Call this once, before the TUI takes over the terminal, so that an error
/// opening the file can still be reported to the user on stderr by the caller.
pub fn init(role: Role, log_override: Option<&Path>) -> io::Result<PathBuf> {
    let path = resolve_path(role, log_override);
    let logger = FileLogger::open(&path, LevelFilter::Debug)?;
    log::set_boxed_logger(Box::new(logger)).map_err(io::Error::other)?;
    log::set_max_level(LevelFilter::Debug);
    info!("---- session start: role={role}, log={} ----", path.display());
    Ok(path)
}

/// Writes each record as one line to a file, flushing it immediately so the
/// log is complete even if the process is killed.
pub struct FileLogger {
    file: Mutex<File>,
    level: LevelFilter,
}

impl FileLogger {
    pub fn open(path: &Path, level: LevelFilter) -> io::Result<Self> {
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(Self {
            file: Mutex::new(file),
            level,
        })
    }
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= self.level
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!(
            "{} {:<5} [{}] {}\n",
            Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
            record.level(),
            record.target(),
            record.args()
        );
        // One write per record so lines from different threads never interleave.
        if let Ok(mut file) = self.file.lock() {
            let _ = file.write_all(line.as_bytes());
        }
    }

    fn flush(&self) {
        if let Ok(mut file) = self.file.lock() {
            let _ = file.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use log::Level;

    #[test]
    fn default_path_uses_role() {
        assert_eq!(default_path(Role::Host), PathBuf::from("battleship-host.log"));
        assert_eq!(default_path(Role::Guest), PathBuf::from("battleship-guest.log"));
    }

    #[test]
    fn override_wins() {
        let custom = Path::new("/tmp/x.log");
        assert_eq!(resolve_path(Role::Host, Some(custom)), custom);
        assert_eq!(resolve_path(Role::Guest, None), default_path(Role::Guest));
    }

    #[test]
    fn writes_timestamped_lines_and_appends() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.log");
        std::fs::write(&path, "previous run\n").unwrap();

        let logger = FileLogger::open(&path, LevelFilter::Info).unwrap();
        let emit = |level, target, msg: &str| {
            logger.log(
                &Record::builder()
                    .level(level)
                    .target(target)
                    .args(format_args!("{msg}"))
                    .build(),
            )
        };
        emit(Level::Info, "wire", "SEND TIRO 1 B7");
        emit(Level::Debug, "wire", "filtered out");

        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert_eq!(lines[0], "previous run");

        // "YYYY-MM-DD HH:MM:SS.mmm INFO  [wire] SEND TIRO 1 B7"
        let (stamp, rest) = lines[1].split_at(23);
        assert!(
            chrono::NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d %H:%M:%S%.3f").is_ok(),
            "bad timestamp: {stamp}"
        );
        assert_eq!(rest, " INFO  [wire] SEND TIRO 1 B7");
    }
}
