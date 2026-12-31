//! Shared by the three RustySteel processes: settings, logging and the named pipe protocol.
pub mod board;
pub mod clips;
pub mod config;
pub mod games;
pub mod hotkey;
pub mod ipc;
pub mod locale;
pub mod logging;
pub mod processes;
pub mod single;

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

/// Starts a thread. Names show up in debuggers and in Process Explorer.
pub fn named<T: Send + 'static>(name: &str, f: impl FnOnce() -> T + Send + 'static) -> std::thread::JoinHandle<T> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .expect("Windows has no thread left")
}

/// Suffix that keeps a test run apart from the installed app (pipe, mutex, autostart entry).
pub fn instance() -> String {
    std::env::var("RUSTYSTEEL_INSTANCE").map(|v| format!("-{v}")).unwrap_or_default()
}

/// Writes a small file so that neither a crash nor a power cut can leave half of it: another file first, all the way to the
/// disk, then the name. A virus scanner may hold the old file for a moment, so this is tried a few times.
pub fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    let part = path.with_extension("part");
    let mut f = fs::File::create(&part)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    patiently(|| fs::rename(&part, path))
}

/// Does it again for a while when it fails for a reason that may pass. A missing file stays missing.
pub fn patiently<T>(mut what: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 0..8 {
        match what() {
            Err(e) if e.kind() != io::ErrorKind::NotFound => std::thread::sleep(Duration::from_millis(50)),
            r => return r,
        }
    }
    what()
}

/// Gives a file that cannot be used another name, so that nothing overwrites it. Says what it is called now.
pub fn set_aside(path: &Path) -> io::Result<PathBuf> {
    let end = path.extension().unwrap_or_default().to_string_lossy().into_owned();
    let kept = (1..).map(|n| path.with_extension(format!("broken-{n}.{end}"))).find(|p| !p.exists());
    let kept = kept.expect("there is always another number");
    patiently(|| fs::rename(path, &kept))?;
    Ok(kept)
}

/// Keeps a copy of a file that cannot be used, and leaves the file itself in its place. Says what the copy is called. The same
/// content is kept only once.
pub fn keep_copy(path: &Path, data: &[u8]) -> io::Result<PathBuf> {
    let end = path.extension().unwrap_or_default().to_string_lossy().into_owned();
    let mut n = 1;
    loop {
        let kept = path.with_extension(format!("broken-{n}.{end}"));
        match fs::File::options().write(true).create_new(true).open(&kept) {
            Ok(mut f) => {
                let done = f.write_all(data).and_then(|()| f.sync_all());
                drop(f);
                if done.is_err() {
                    let _ = fs::remove_file(&kept); // half a copy is none
                }
                return done.map(|()| kept);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if fs::read(&kept).is_ok_and(|d| d == data) {
                    return Ok(kept);
                }
                n += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Our folder inside another one. The first versions had a longer name, and what they left there stays in use.
pub fn home(inside: &Path) -> PathBuf {
    let old = inside.join("RustySteelGG");
    if old.is_dir() {
        old
    } else {
        inside.join("RustySteel")
    }
}

/// `%APPDATA%\RustySteel`, or `RUSTYSTEEL_DATA` when set.
pub fn data_dir() -> PathBuf {
    std::env::var_os("RUSTYSTEEL_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home(Path::new(&std::env::var_os("APPDATA").unwrap_or_default())))
}
