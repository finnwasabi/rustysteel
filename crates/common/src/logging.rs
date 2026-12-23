//! One log file per process in `<data>\logs`. The previous file is kept when a file grows past 1 MiB.
use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use windows::Win32::System::SystemInformation::GetLocalTime;

const LIMIT: u64 = 1 << 20;

struct Log {
    path: PathBuf,
    file: File,
    size: u64,
}

static LOG: OnceLock<Mutex<Log>> = OnceLock::new();

/// Opens the log and records panics in it, because these processes have no console.
pub fn init(dir: &Path, name: &str) -> std::io::Result<()> {
    let dir = dir.join("logs");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{name}.log"));
    let file = OpenOptions::new().create(true).append(true).open(&path)?;
    let size = file.metadata()?.len();
    let _ = LOG.set(Mutex::new(Log { path, file, size }));
    std::panic::set_hook(Box::new(|p| write(format_args!("PANIC {p}"))));
    Ok(())
}

pub fn write(msg: fmt::Arguments) {
    // SAFETY: GetLocalTime has no preconditions.
    let t = unsafe { GetLocalTime() };
    let line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {msg}\n",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    );
    let Some(log) = LOG.get() else { return };
    let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
    if log.size > LIMIT {
        let old = log.path.with_extension("old.log");
        // Rust opens files with delete sharing, so the open file can be renamed.
        if fs::rename(&log.path, old).is_ok() {
            if let Ok(f) = OpenOptions::new().create(true).append(true).open(&log.path) {
                log.file = f;
            }
        }
        log.size = 0;
    }
    if log.file.write_all(line.as_bytes()).is_ok() {
        log.size += line.len() as u64;
    }
}

#[macro_export]
macro_rules! log {
    ($($a:tt)*) => { $crate::logging::write(format_args!($($a)*)) };
}
