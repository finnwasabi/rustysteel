//! "Start with Windows" through the current user's Run key, and the way back to sound when this program ends without a goodbye.
use rustysteel_audio::takeover;
use rustysteel_common::{instance, log, single::Single};
use std::{
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, STATUS_CONTROL_C_EXIT},
        System::{
            Recovery::{RegisterApplicationRestart, RESTART_NO_HANG, RESTART_NO_PATCH, RESTART_NO_REBOOT},
            Registry::{
                RegCloseKey, RegDeleteKeyValueW, RegGetValueW, RegOpenKeyExW, RegQueryValueExW, RegSetKeyValueW, HKEY, HKEY_CURRENT_USER,
                KEY_QUERY_VALUE, REG_SZ, REG_VALUE_TYPE, RRF_RT_REG_BINARY,
            },
            Threading::{GetExitCodeProcess, OpenProcess, WaitForSingleObject, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE},
        },
    },
};

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
/// Runs once at the next sign-in. Windows removes the value itself.
const ONCE: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\RunOnce");
/// What the user has switched off in Task Manager
const APPROVED: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
/// Gives the channels back when nobody plays them. Unlike `--quit` it leaves a program alone that runs.
pub const REPAIR: &str = "--repair";

fn name() -> HSTRING {
    HSTRING::from(format!("RustySteelGG{}", instance()))
}

/// Writes a value, or removes it.
fn set(key: PCWSTR, command: Option<String>) -> std::io::Result<()> {
    let name = name();
    // SAFETY: all strings are null terminated and outlive the calls, the size is in bytes.
    let r = unsafe {
        match &command {
            Some(c) => {
                let data: Vec<u16> = c.encode_utf16().chain([0]).collect();
                let size = (data.len() * 2) as u32;
                RegSetKeyValueW(HKEY_CURRENT_USER, key, &name, REG_SZ.0, Some(data.as_ptr().cast()), size)
            }
            None => RegDeleteKeyValueW(HKEY_CURRENT_USER, key, &name),
        }
    };
    if command.is_none() && r == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    Ok(r.ok()?)
}

pub fn apply(on: bool) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    set(RUN, on.then(|| format!("\"{}\"", exe.display())))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StartupEntry {
    Run,
    Approved,
}

impl StartupEntry {
    fn key(self) -> PCWSTR {
        match self {
            Self::Run => RUN,
            Self::Approved => APPROVED,
        }
    }
}

/// Keep the exact type and bytes, including Task Manager's disable record. Do not restore it as a string or reconstruct it.
#[derive(Clone, Debug, Eq, PartialEq)]
struct RegistryValue(REG_VALUE_TYPE, Vec<u8>);

struct RegistryKey(HKEY);
impl Drop for RegistryKey {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and not used again.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn startup_value(entry: StartupEntry) -> std::io::Result<Option<RegistryValue>> {
    let mut key = HKEY::default();
    // SAFETY: the path is static; the output handle is written on success.
    let r = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, entry.key(), None, KEY_QUERY_VALUE, &mut key) };
    if r == ERROR_FILE_NOT_FOUND || r == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    r.ok()?;
    let key = RegistryKey(key);
    // A Run command or StartupApproved record is small. A larger unexpected value must not be truncated or changed.
    let (mut kind, mut data) = (REG_VALUE_TYPE::default(), vec![0; 4096]);
    let mut size = data.len() as u32;
    // SAFETY: the byte buffer and its length belong together; the handle and name live through the call.
    let r = unsafe { RegQueryValueExW(key.0, &name(), None, Some(&mut kind), Some(data.as_mut_ptr()), Some(&mut size)) };
    if r == ERROR_FILE_NOT_FOUND || r == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    r.ok()?;
    data.truncate(size as usize);
    Ok(Some(RegistryValue(kind, data)))
}

fn write_startup_value(entry: StartupEntry, value: Option<&RegistryValue>) -> std::io::Result<()> {
    let name = name();
    // SAFETY: the path and name are null terminated, and the optional data is passed with its length in bytes.
    let r = unsafe {
        match value {
            Some(RegistryValue(kind, data)) => RegSetKeyValueW(
                HKEY_CURRENT_USER,
                entry.key(),
                &name,
                kind.0,
                Some(data.as_ptr().cast()),
                data.len() as u32,
            ),
            None => RegDeleteKeyValueW(HKEY_CURRENT_USER, entry.key(), &name),
        }
    };
    if value.is_none() && (r == ERROR_FILE_NOT_FOUND || r == ERROR_PATH_NOT_FOUND) {
        return Ok(());
    }
    Ok(r.ok()?)
}

/// Apply the startup entries before saving the config. On a synchronous failure, put back exactly the entries that
/// were tried, without overwriting an observed change from elsewhere. The ordinary config save replaces the file only
/// on success. No rollback is needed after it succeeds. This is not a crash-atomic transaction across the two stores.
fn save_with_startup(
    changes: &[(StartupEntry, Option<RegistryValue>)],
    mut read: impl FnMut(StartupEntry) -> std::io::Result<Option<RegistryValue>>,
    mut write: impl FnMut(StartupEntry, Option<&RegistryValue>) -> std::io::Result<()>,
    save: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    // Read all entries first so an inaccessible property never lets an earlier one change.
    let before = changes.iter().map(|(entry, _)| read(*entry)).collect::<std::io::Result<Vec<_>>>()?;
    let mut tried = vec![];
    let result = (|| {
        for (i, (entry, wanted)) in changes.iter().enumerate() {
            if read(*entry)? != before[i] {
                return Err(std::io::Error::other(format!("Windows startup {entry:?} changed elsewhere; try again")));
            }
            if wanted == &before[i] {
                continue;
            }
            tried.push(i); // even a failed call is checked, before deciding whether to restore
            write(*entry, wanted.as_ref())?;
        }
        save()
    })();
    if let Err(error) = result {
        let mut failed = vec![];
        for i in tried.into_iter().rev() {
            let (entry, wanted) = &changes[i];
            let restored = match read(*entry) {
                Ok(actual) if actual == before[i] => Ok(()),
                Ok(actual) if &actual == wanted => write(*entry, before[i].as_ref()).and_then(|()| {
                    if read(*entry)? == before[i] {
                        Ok(())
                    } else {
                        Err(std::io::Error::other("restored value changed again"))
                    }
                }),
                Ok(_) => Err(std::io::Error::other("changed elsewhere; left alone")),
                Err(e) => Err(e),
            };
            if let Err(e) = restored {
                failed.push(format!("{entry:?}: {e}"));
            }
        }
        if !failed.is_empty() {
            return Err(std::io::Error::other(format!(
                "{error}; settings were not saved, and Windows startup could not be fully restored ({}). Check Startup apps in Windows.",
                failed.join("; ")
            )));
        }
        return Err(error);
    }
    Ok(())
}

/// Save unrelated preferences directly. Only an explicit startup choice touches these registry values.
pub fn save_config(previous: bool, wanted: bool, save: impl FnOnce() -> std::io::Result<()>) -> std::io::Result<()> {
    if previous == wanted {
        return save();
    }
    let run = if wanted {
        let exe = std::env::current_exe()?;
        let bytes = format!("\"{}\"", exe.display())
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        Some(RegistryValue(REG_SZ, bytes))
    } else {
        None
    };
    let mut changes = vec![(StartupEntry::Run, run)];
    // Task Manager's switch would win over an explicit new choice to start with Windows.
    if wanted {
        changes.push((StartupEntry::Approved, None));
    }
    save_with_startup(&changes, startup_value, write_startup_value, save)
}

/// Whether Windows skips the program at sign-in, because of Task Manager
fn refused() -> bool {
    let mut data = [0u8; 12];
    let mut size = data.len() as u32;
    // SAFETY: the buffer and its size belong together, and the name lives through the call.
    let r = unsafe {
        let to = Some(data.as_mut_ptr().cast());
        RegGetValueW(HKEY_CURRENT_USER, APPROVED, &name(), RRF_RT_REG_BINARY, None, to, Some(&mut size))
    };
    r.is_ok() && switched_off(&data[..size as usize])
}

/// Windows does not document this value. The first byte is odd when the program is off, and a date follows.
pub fn switched_off(data: &[u8]) -> bool {
    data.first().is_some_and(|b| b % 2 == 1)
}

/// Whether Windows has to give the channels back at the next sign-in, should this program not get to it.
fn needed(taken: bool, starts: bool, refused: impl FnOnce() -> bool) -> bool {
    taken && (!starts || refused())
}

/// Without this program the channels are silent. After a power cut nobody would play them, unless it starts with Windows. After
/// a crash or the end from Task Manager, `guard` does what is needed.
#[derive(Default)]
pub struct Rescue {
    /// What was last written
    now: Option<bool>,
    /// The channels were ours at the last look.
    taken: bool,
    guard: Option<Child>,
}

/// Waits next to the app, with its process id behind this.
pub const GUARD: &str = "--guard";
/// Time for whoever starts the program again by himself, and Windows does that after some crashes
const OTHERS: Duration = Duration::from_secs(3);
/// A program that crashes again within this time is not started again.
const CALM: Duration = Duration::from_secs(10 * 60);
/// Its date is when the program was last started after a crash.
const STARTED: &str = "restarted";

/// How the end of the app has to be answered
pub enum Duty {
    Nothing,
    Repair,
    Restart,
}

/// Waits for the app to end, and says what to do then. Almost always it has given the channels back itself.
pub fn guard(pid: u32, name: &str, dir: &Path) -> Duty {
    let code = wait(pid);
    let since = Instant::now();
    while takeover::taken(dir) {
        if let Ok(None) = Single::acquire(name) {
            break; // somebody runs, and sees to it
        }
        if since.elapsed() < OTHERS {
            std::thread::sleep(Duration::from_millis(100));
        } else if code.is_some_and(crashed) && calm(dir) {
            return Duty::Restart;
        } else {
            return Duty::Repair;
        }
    }
    Duty::Nothing
}

/// The exit code of a process, once it has ended
fn wait(pid: u32) -> Option<u32> {
    // SAFETY: the handle is ours, and closed once.
    unsafe {
        let p = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut code = 0;
        WaitForSingleObject(p, INFINITE);
        let r = GetExitCodeProcess(p, &mut code);
        let _ = CloseHandle(p);
        r.ok().map(|()| code)
    }
}

/// A panic of Rust, or an exception. Task Manager leaves a 1.
fn crashed(code: u32) -> bool {
    code == 101 || code >= 0xC000_0000 && code != STATUS_CONTROL_C_EXIT.0 as u32
}

/// The last start after a crash was long ago. Notes that there is one now.
fn calm(dir: &Path) -> bool {
    let file = dir.join(STARTED);
    let last = std::fs::metadata(&file).and_then(|m| m.modified());
    // A date in the future comes from a clock that was wrong.
    if last.is_ok_and(|t| t.elapsed().is_ok_and(|e| e < CALM)) {
        return false;
    }
    std::fs::write(&file, "").is_ok()
}

/// Starts the app the way that Windows does after a crash.
pub fn start_again() -> std::io::Result<()> {
    launch(&["--again"]).map(drop)
}

/// Nothing of ours is handed on, because it would stay open for as long as the other one runs.
fn launch(args: &[&str]) -> std::io::Result<Child> {
    let mut c = Command::new(std::env::current_exe()?);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

impl Rescue {
    /// Cheap to call again and again. `starts` is the setting. Copies for tests leave the registry alone.
    pub fn keep(&mut self, taken: bool, starts: bool) {
        if taken != self.taken {
            self.dismiss();
            self.taken = taken;
            if taken {
                // Not in the job of our other processes, which ends together with us.
                let guard = launch(&[GUARD, &std::process::id().to_string()]);
                self.guard = guard.map_err(|e| log!("nobody gives the channels back after a crash: {e}")).ok();
            }
        }
        self.write(taken, starts);
    }

    /// Ends the guard.
    pub fn dismiss(&mut self) {
        if let Some(mut g) = self.guard.take() {
            let _ = g.kill();
            let _ = g.wait();
        }
    }

    /// The part of `keep` that is for the next start of Windows
    pub fn write(&mut self, taken: bool, starts: bool) {
        if !instance().is_empty() {
            return;
        }
        let on = needed(taken, starts, refused);
        if self.now == Some(on) {
            return;
        }
        self.now = Some(on);
        let done = std::env::current_exe().and_then(|exe| set(ONCE, on.then(|| format!("\"{}\" {REPAIR}", exe.display()))));
        if let Err(e) = done {
            log!("way back after a power cut: {e}");
        }
    }
}

/// Asks Windows to start the program again after a crash. It does so only after a minute of running, and may ask the user.
/// An ordinary end does not count, and neither does an update or a restart of the PC: those have their own ways.
pub fn after_a_crash() {
    if !instance().is_empty() {
        return;
    }
    // SAFETY: the string is static.
    if let Err(e) = unsafe { RegisterApplicationRestart(w!("--again"), RESTART_NO_HANG | RESTART_NO_PATCH | RESTART_NO_REBOOT) } {
        log!("no new start after a crash: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustysteel_common::config::{self, Config};
    use std::{
        cell::RefCell,
        io,
        sync::atomic::{AtomicUsize, Ordering},
    };
    use windows::Win32::System::Registry::REG_BINARY;

    fn raw(kind: REG_VALUE_TYPE, bytes: &[u8]) -> Option<RegistryValue> {
        Some(RegistryValue(kind, bytes.to_vec()))
    }

    fn choice() -> [(StartupEntry, Option<RegistryValue>); 2] {
        [(StartupEntry::Run, raw(REG_SZ, &[82, 0, 0, 0])), (StartupEntry::Approved, None)]
    }

    #[derive(Debug)]
    struct FakeStartup {
        values: [Option<RegistryValue>; 2],
        writes: Vec<StartupEntry>,
        fail_writes: Vec<usize>,
        fail_after: Vec<usize>,
        fail_read: Option<StartupEntry>,
    }

    impl FakeStartup {
        fn new() -> RefCell<Self> {
            // Preserve the exact old Run bytes and a Task Manager disable record.
            RefCell::new(Self {
                values: [raw(REG_SZ, &[79, 0, 0, 0]), raw(REG_BINARY, &[3, 0, 0, 0, 1, 2, 3, 4])],
                writes: vec![],
                fail_writes: vec![],
                fail_after: vec![],
                fail_read: None,
            })
        }

        fn index(entry: StartupEntry) -> usize {
            usize::from(entry == StartupEntry::Approved)
        }

        fn read(&self, entry: StartupEntry) -> io::Result<Option<RegistryValue>> {
            if self.fail_read == Some(entry) {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
            Ok(self.values[Self::index(entry)].clone())
        }

        fn write(&mut self, entry: StartupEntry, value: Option<&RegistryValue>) -> io::Result<()> {
            self.writes.push(entry);
            if self.fail_writes.contains(&self.writes.len()) {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
            self.values[Self::index(entry)] = value.cloned();
            if self.fail_after.contains(&self.writes.len()) {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
            Ok(())
        }
    }

    fn fake_commit(
        registry: &RefCell<FakeStartup>,
        changes: &[(StartupEntry, Option<RegistryValue>)],
        save: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        save_with_startup(changes, |e| registry.borrow().read(e), |e, v| registry.borrow_mut().write(e, v), save)
    }

    #[test]
    fn startup_snapshot_failure_leaves_registry_and_config_alone() {
        let reg = FakeStartup::new();
        let before = reg.borrow().values.clone();
        reg.borrow_mut().fail_read = Some(StartupEntry::Approved);
        assert!(fake_commit(&reg, &choice(), || panic!("must not save after failed snapshot")).is_err());
        assert_eq!(reg.borrow().values, before);
        assert!(reg.borrow().writes.is_empty());
    }

    #[test]
    fn failed_startup_apply_or_allow_restores_old_entries_without_saving() {
        for at in [1, 2] {
            let reg = FakeStartup::new();
            let before = reg.borrow().values.clone();
            reg.borrow_mut().fail_writes = vec![at];
            let err = fake_commit(&reg, &choice(), || panic!("must not save after registry failure")).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
            assert_eq!(reg.borrow().values, before);
        }
    }

    #[test]
    fn failed_call_that_already_changed_an_entry_is_also_restored() {
        for at in [1, 2] {
            let reg = FakeStartup::new();
            let before = reg.borrow().values.clone();
            reg.borrow_mut().fail_after = vec![at];
            assert!(fake_commit(&reg, &choice(), || panic!("must not save after registry failure")).is_err());
            assert_eq!(reg.borrow().values, before);
        }
    }

    #[test]
    fn failed_config_save_removes_a_new_run_value_when_it_was_absent() {
        let reg = FakeStartup::new();
        reg.borrow_mut().values = [None, None];
        assert!(fake_commit(&reg, &choice(), || Err(io::Error::other("disk failure"))).is_err());
        assert_eq!(reg.borrow().values, [None, None]);
        assert_eq!(reg.borrow().writes, [StartupEntry::Run, StartupEntry::Run]);
    }

    #[test]
    fn failed_config_save_restores_run_and_task_manager_bytes_in_reverse() {
        let reg = FakeStartup::new();
        let before = reg.borrow().values.clone();
        let err = fake_commit(&reg, &choice(), || Err(io::Error::other("settings disk write failed"))).unwrap_err();
        assert_eq!(err.to_string(), "settings disk write failed");
        assert_eq!(reg.borrow().values, before);
        assert_eq!(
            reg.borrow().writes,
            [StartupEntry::Run, StartupEntry::Approved, StartupEntry::Approved, StartupEntry::Run]
        );
    }

    #[test]
    fn rollback_failure_reports_inconsistent_startup_and_does_not_claim_saved() {
        let reg = FakeStartup::new();
        let before = reg.borrow().values.clone();
        reg.borrow_mut().fail_writes = vec![2, 3]; // Allow fails, and restoring the already changed Run fails.
        let err = fake_commit(&reg, &choice(), || panic!("must not save after registry failure"))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("settings were not saved") && err.contains("could not be fully restored") && err.contains("Run:"),
            "{err}"
        );
        assert_eq!(reg.borrow().values[0], choice()[0].1);
        assert_eq!(reg.borrow().values[1], before[1]);
    }

    #[test]
    fn rollback_does_not_overwrite_a_detected_external_startup_change() {
        let reg = FakeStartup::new();
        let before = reg.borrow().values.clone();
        let external = raw(REG_SZ, &[88, 0, 0, 0]);
        let err = fake_commit(&reg, &choice(), || {
            reg.borrow_mut().values[0] = external.clone();
            Err(io::Error::other("disk failure"))
        })
        .unwrap_err()
        .to_string();
        assert!(err.contains("Run: changed elsewhere; left alone"), "{err}");
        assert_eq!(reg.borrow().values, [external, before[1].clone()]);
    }

    #[test]
    fn disabling_startup_leaves_task_manager_record_untouched() {
        let reg = FakeStartup::new();
        let approved = reg.borrow().values[1].clone();
        fake_commit(&reg, &[(StartupEntry::Run, None)], || Ok(())).unwrap();
        assert_eq!(reg.borrow().values, [None, approved]);
        assert_eq!(reg.borrow().writes, [StartupEntry::Run]);
    }

    // Tests use an isolated temp config file and a fake registry, never live startup entries.
    fn config_dir() -> std::path::PathBuf {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rustysteel-startup-transaction-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn real_atomic_config_failure_cannot_commit_unrelated_changes_or_startup() {
        let dir = config_dir();
        let old = Config::default();
        old.save(&dir).unwrap();
        let path = dir.join(config::FILE);
        let saved = std::fs::read(&path).unwrap();
        // Config::save writes the .part file first. A directory there causes a real failure before replacing config.toml.
        let part = path.with_extension("part");
        std::fs::create_dir(&part).unwrap();
        let mut next = old.clone();
        next.general.start_with_windows = true;
        next.general.theme = "dark".into();
        let reg = FakeStartup::new();
        let before = reg.borrow().values.clone();
        assert!(fake_commit(&reg, &choice(), || next.save(&dir)).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        assert_eq!(reg.borrow().values, before);
        std::fs::remove_dir(&part).unwrap();
        // The identical change can now be saved once startup succeeds.
        fake_commit(&reg, &choice(), || next.save(&dir)).unwrap();
        assert_eq!(Config::load(&dir), (next, None));
        assert_eq!(reg.borrow().values, [choice()[0].1.clone(), None]);
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn unrelated_preferences_save_without_touching_live_registry() {
        let dir = config_dir();
        let mut next = Config::default();
        next.general.theme = "light".into();
        save_config(false, false, || next.save(&dir)).unwrap();
        assert_eq!(Config::load(&dir), (next, None));
        std::fs::remove_file(dir.join(config::FILE)).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn windows_repairs_only_what_nobody_else_would() {
        assert!(needed(true, false, || false));
        assert!(!needed(true, true, || false), "the program starts and does it");
        assert!(needed(true, true, || true), "Task Manager keeps it from starting");
        assert!(!needed(false, false, || true), "nothing is taken");
    }

    #[test]
    fn only_a_crash_is_followed_by_a_start() {
        assert!(crashed(101) && crashed(0xC000_0005) && crashed(0xC000_0409));
        assert!(!crashed(0) && !crashed(1), "Task Manager");
        let dir = std::env::temp_dir().join(format!("rustysteel-calm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(calm(&dir));
        assert!(!calm(&dir), "only once in a while");
        let f = std::fs::File::options().write(true).open(dir.join(STARTED)).unwrap();
        f.set_modified(std::time::SystemTime::now() - CALM).unwrap();
        assert!(calm(&dir));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_guard_sees_how_a_process_ends() {
        let mut c = Command::new("cmd").args(["/c", "ping -n 2 127.0.0.1 >nul & exit 7"]).spawn().unwrap();
        assert_eq!(wait(c.id()), Some(7));
        c.wait().unwrap();
        assert_eq!(wait(u32::MAX), None);
    }

    #[test]
    fn task_manager_switch() {
        assert!(switched_off(&[3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]));
        assert!(!switched_off(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(!switched_off(&[6]) && switched_off(&[7]) && !switched_off(&[]));
    }
}
