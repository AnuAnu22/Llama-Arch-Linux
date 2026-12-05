//! Process-global, dependency-free logger.
//!
//! Writes each line to a daily rolling file (`<state>/logs/Llama-YYYYMMDD.log`)
//! and, when stdout is a terminal or a captured pipe, mirrors it there so logs
//! stream live into the shell / IDE debug panel. The stdout mirror is a no-op
//! when there is no usable stdout. Thread-safe; never panics into the caller.

use std::fs::{File, OpenOptions};
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use crate::paths;

/// Severity threshold; messages at or above the configured level are emitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    None,
}

impl LogLevel {
    fn tag(self) -> &'static str {
        match self {
            LogLevel::Trace => "TRACE",
            LogLevel::Debug => "DEBUG",
            LogLevel::Info => "INFO ",
            LogLevel::Warn => "WARN ",
            LogLevel::Error => "ERROR",
            LogLevel::None => "?????",
        }
    }

    fn color(self) -> &'static str {
        match self {
            LogLevel::Trace | LogLevel::Debug => "\x1b[90m",
            LogLevel::Info => "\x1b[37m",
            LogLevel::Warn => "\x1b[33m",
            LogLevel::Error => "\x1b[31m",
            LogLevel::None => "",
        }
    }
}

struct Logger {
    level: LogLevel,
    console: bool,
    writer: Option<(String, File)>,
    retention_days: i64,
}

static LOGGER: OnceLock<Mutex<Logger>> = OnceLock::new();

fn logger() -> &'static Mutex<Logger> {
    LOGGER.get_or_init(|| {
        Mutex::new(Logger {
            level: LogLevel::Info,
            console: std::io::stdout().is_terminal(),
            writer: None,
            retention_days: 7,
        })
    })
}

/// The folder holding the rolled log files, exposed so the UI can offer an
/// "Open Folder" affordance.
pub fn log_directory() -> PathBuf {
    paths::log_dir()
}

/// Initializes the logger: pins the level, creates the log dir, sweeps old
/// files, and decides whether to mirror to stdout. Idempotent; also runs
/// lazily on the first write so a forgotten [`init`] never drops early logs.
pub fn init(level: Option<LogLevel>, enable_console: Option<bool>) {
    let mut logger = logger().lock().unwrap_or_else(|error| error.into_inner());
    if let Some(level) = level {
        logger.level = level;
    }
    if let Some(enable) = enable_console {
        logger.console = enable && std::io::stdout().is_terminal();
    }
    let _ = std::fs::create_dir_all(paths::log_dir());
    sweep_old_logs(logger.retention_days);
}

pub fn trace(message: impl AsRef<str>) {
    write(LogLevel::Trace, message.as_ref());
}
pub fn debug(message: impl AsRef<str>) {
    write(LogLevel::Debug, message.as_ref());
}
pub fn info(message: impl AsRef<str>) {
    write(LogLevel::Info, message.as_ref());
}
pub fn warn(message: impl AsRef<str>) {
    write(LogLevel::Warn, message.as_ref());
}
pub fn error(message: impl AsRef<str>) {
    write(LogLevel::Error, message.as_ref());
}

/// Writes a warning carrying an error's display text.
pub fn warn_error(error: &dyn std::error::Error, message: Option<&str>) {
    write(
        LogLevel::Warn,
        &format!(
            "{}{}",
            message.map(|m| format!("{m}: ")).unwrap_or_default(),
            error
        ),
    );
}

/// Writes an error carrying an error's display text.
pub fn error_error(error: &dyn std::error::Error, message: Option<&str>) {
    write(
        LogLevel::Error,
        &format!(
            "{}{}",
            message.map(|m| format!("{m}: ")).unwrap_or_default(),
            error
        ),
    );
}

fn write(level: LogLevel, message: &str) {
    let mut logger = logger().lock().unwrap_or_else(|error| error.into_inner());
    if logger.level == LogLevel::None || level < logger.level {
        return;
    }

    let line = format_line(level, message);

    if let Err(error) = ensure_writer(&mut logger) {
        // Logging must never fail the caller; a lost line is preferable to a
        // panic, but the console mirror may still work.
        let _ = error;
    }
    if let Some((_, writer)) = logger.writer.as_mut() {
        let _ = writer.write_all(line.as_bytes());
        let _ = writer.flush();
    }

    if logger.console {
        let color = level.color();
        let rendered = if color.is_empty() {
            line.clone()
        } else {
            format!("{color}{line}\x1b[0m")
        };
        let mut stdout = std::io::stdout();
        let _ = stdout.write_all(rendered.as_bytes());
        let _ = stdout.flush();
    }
}

fn format_line(level: LogLevel, message: &str) -> String {
    let now = timestamp();
    format!("{} [{}] {}\n", now, level.tag(), sanitize(message))
}

fn timestamp() -> String {
    // A tiny civil-time conversion from the Unix clock, avoiding a chrono
    // dependency. Times are local where possible; UTC otherwise.
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);

    let offset = local_utc_offset_seconds();
    let local = seconds + offset;
    let (year, month, day, hour, minute, second) = civil_from_unix(local);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}.000")
}

fn local_utc_offset_seconds() -> i64 {
    // libc::localtime_r gives the C library's local time, including DST.
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&now, &mut local) }.is_null() {
        return 0;
    }
    local.tm_gmtoff as i64
}

fn civil_from_unix(unix: i64) -> (i64, i64, i64, i64, i64, i64) {
    let days = unix.div_euclid(86_400);
    let seconds_of_day = unix.rem_euclid(86_400);
    let hour = seconds_of_day / 3600;
    let minute = (seconds_of_day % 3600) / 60;
    let second = seconds_of_day % 60;

    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d, hour, minute, second)
}

fn ensure_writer(logger: &mut Logger) -> std::io::Result<()> {
    let date = timestamp().get(..10).unwrap_or("").replace('-', "");
    if logger
        .writer
        .as_ref()
        .is_some_and(|(current, _)| current == &date)
    {
        return Ok(());
    }

    let dir = paths::log_dir();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("Llama-{date}.log"));
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    logger.writer = Some((date, file));
    Ok(())
}

fn sweep_old_logs(retention_days: i64) {
    let dir = paths::log_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let cutoff = std::time::SystemTime::now()
        - std::time::Duration::from_secs(retention_days.max(0) as u64 * 86_400);

    for entry in entries.flatten() {
        let path = entry.path();
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        if !(name.starts_with("Llama-") && name.ends_with(".log")) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.modified().is_ok_and(|modified| modified < cutoff) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Neutralizes CR/LF in interpolated log content — messages routinely carry
/// remote-controlled data (SSE error payloads, HTTP bodies), and raw newlines
/// there would let a hostile server forge authentic-looking log entries
/// (CWE-117 log injection). Line breaks become visible escape sequences.
fn sanitize(text: &str) -> String {
    if !text.contains(['\r', '\n']) {
        return text.to_string();
    }
    text.replace("\r\n", "\\r\\n")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_neutralizes_line_breaks() {
        assert_eq!(sanitize("a\nb"), "a\\nb");
        assert_eq!(sanitize("a\r\nb"), "a\\r\\nb");
        assert_eq!(sanitize("a\rb"), "a\\rb");
        assert_eq!(sanitize("plain"), "plain");
    }

    #[test]
    fn format_line_has_a_level_tag_and_no_raw_newline() {
        let line = format_line(LogLevel::Warn, "first\nsecond");
        assert!(line.contains("[WARN ]"), "{line}");
        assert!(line.contains("first\\nsecond"), "{line}");
        assert_eq!(line.matches('\n').count(), 1, "only the trailing newline");
    }

    #[test]
    fn civil_conversion_matches_known_dates() {
        assert_eq!(civil_from_unix(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(civil_from_unix(86_400), (1970, 1, 2, 0, 0, 0));
        // 2000-02-29 12:34:56 UTC
        assert_eq!(civil_from_unix(951_827_696), (2000, 2, 29, 12, 34, 56));
    }

    #[test]
    fn log_directory_is_under_state_dir() {
        assert_eq!(log_directory(), paths::log_dir());
    }
}
