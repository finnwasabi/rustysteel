//! The programs that run now. Windows lists their numbers quickly, but their names only together with everything about every
//! thread, so a name is looked up once and kept for as long as its number is there.
use std::{
    collections::{hash_map::Entry, HashMap, HashSet},
    sync::{Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant},
};
use windows::{
    core::PWSTR,
    Win32::{
        Foundation::CloseHandle,
        System::{
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS},
            ProcessStatus::K32EnumProcesses,
            Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    },
};

/// Windows gives the number of a program that has ended to a new one, so all names are looked up again after this time.
const TRUST: Duration = Duration::from_secs(15);

/// File name and parent of every process, as a snapshot has them. Expensive.
type Snapshot = HashMap<u32, (String, u32)>;

#[derive(Default)]
struct Table {
    /// File name by number. It is empty when nobody knows it.
    names: HashMap<u32, String>,
    parents: HashMap<u32, u32>,
    since: Option<Instant>,
}

impl Table {
    /// `path` finds the file of one new process. Some refuse that, and then `snapshot` is asked. For all of them at once it is
    /// also the cheaper way.
    fn update(&mut self, now: Instant, pids: &[u32], path: impl Fn(u32) -> Option<String>, snapshot: impl Fn() -> Snapshot) {
        if self.since.is_none_or(|t| now - t >= TRUST) {
            self.since = Some(now);
            self.names.clear();
            self.parents.clear();
            for (pid, (name, parent)) in snapshot() {
                self.names.insert(pid, name);
                self.parents.insert(pid, parent);
            }
        }
        let here: HashSet<u32> = pids.iter().copied().filter(|p| *p != 0).collect();
        self.names.retain(|p, _| here.contains(p));
        self.parents.retain(|p, _| here.contains(p));
        let mut refused = vec![];
        for pid in here {
            if let Entry::Vacant(e) = self.names.entry(pid) {
                match path(pid) {
                    Some(p) => _ = e.insert(file(&p).to_string()),
                    None => refused.push(pid),
                }
            }
        }
        if !refused.is_empty() {
            let mut all = snapshot();
            for pid in refused {
                let (name, parent) = all.remove(&pid).unwrap_or_default();
                self.names.insert(pid, name);
                self.parents.insert(pid, parent);
            }
        }
    }

    /// The oldest ancestor that still has one of the names. Of several the one whose name comes first.
    fn root(&mut self, names: &[String], snapshot: impl FnOnce() -> Snapshot) -> Option<u32> {
        let rank = |name: &str| names.iter().position(|n| n.eq_ignore_ascii_case(name));
        let mut found: Vec<(usize, u32)> = self.names.iter().filter_map(|(pid, name)| Some((rank(name)?, *pid))).collect();
        found.sort_unstable();
        if let [] | [_] = found[..] {
            return found.first().map(|f| f.1);
        }
        if found.iter().any(|(_, pid)| !self.parents.contains_key(pid)) {
            let all = snapshot();
            for (_, pid) in &found {
                self.parents.insert(*pid, all.get(pid).map_or(0, |p| p.1));
            }
        }
        let inside = |pid: &u32| found.iter().any(|f| f.1 == self.parents[pid]);
        found.iter().find(|(_, pid)| !inside(pid)).map(|f| f.1)
    }
}

fn file(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or_default()
}

fn table() -> MutexGuard<'static, Table> {
    static TABLE: OnceLock<Mutex<Table>> = OnceLock::new();
    let mut table = TABLE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    match pids() {
        Some(pids) => table.update(Instant::now(), &pids, path, snapshot),
        None => {
            // The slow way knows them too.
            let all = snapshot();
            let pids: Vec<u32> = all.keys().copied().collect();
            table.update(Instant::now(), &pids, path, || all.clone());
        }
    }
    table
}

/// Tells the file name and number of every process, until `each` answers false. `each` must not ask this module anything.
pub fn each(mut each: impl FnMut(&str, u32) -> bool) {
    for (pid, name) in &table().names {
        if !each(name, *pid) {
            break;
        }
    }
}

/// The oldest ancestor that still has one of the names, because apps like Discord run many processes.
pub fn root(names: &[String]) -> Option<u32> {
    let found = table().root(names, snapshot)?;
    let still = |p: String| names.iter().any(|n| n.eq_ignore_ascii_case(file(&p)));
    if path(found).is_none_or(still) {
        return Some(found);
    }
    // The number belongs to another program by now.
    doubt();
    table().root(names, snapshot)
}

pub fn exists(pid: u32) -> bool {
    match pids() {
        Some(all) => all.contains(&pid),
        None => snapshot().contains_key(&pid),
    }
}

/// Makes the next question look up every name again, for when a number that changed hands would do harm.
pub fn doubt() {
    table().since = None;
}

/// The file of a running program. Protected ones refuse to tell.
pub fn path(pid: u32) -> Option<String> {
    let mut b = [0u16; 1024];
    let mut n = b.len() as u32;
    // SAFETY: the buffer and its length belong together, and the handle is closed here.
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let r = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        r.ok()?;
    }
    Some(String::from_utf16_lossy(&b[..n as usize]))
}

fn pids() -> Option<Vec<u32>> {
    let mut all = vec![0u32; 1024];
    loop {
        let (size, mut used) = (size_of_val(&all[..]) as u32, 0);
        // SAFETY: the buffer is as large as said.
        unsafe { K32EnumProcesses(all.as_mut_ptr(), size, &mut used).ok().ok()? };
        if used < size {
            all.truncate(used as usize / size_of::<u32>());
            return Some(all).filter(|a| !a.is_empty());
        }
        // Full, so there may be more.
        all.resize(all.len() * 2, 0);
    }
}

fn snapshot() -> Snapshot {
    read_snapshot().unwrap_or_default()
}

/// A fresh list for decisions where a reused process number or an incomplete list is unsafe.
pub fn snapshot_matches(matches: impl Fn(&str) -> bool) -> Option<bool> {
    Some(read_snapshot()?.values().any(|(name, _)| matches(name)))
}

fn read_snapshot() -> Option<Snapshot> {
    let mut found = Snapshot::new();
    // SAFETY: the entry has its size set, and the snapshot is closed here.
    unsafe {
        let Ok(all) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return None;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(all, &mut e);
        while more.is_ok() {
            let end = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            found.insert(e.th32ProcessID, (String::from_utf16_lossy(&e.szExeFile[..end]), e.th32ParentProcessID));
            more = Process32NextW(all, &mut e);
        }
        let complete = more.is_err_and(|e| e.code() == windows::Win32::Foundation::ERROR_NO_MORE_FILES.to_hresult());
        let _ = CloseHandle(all);
        (complete && !found.is_empty()).then_some(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn none() -> Snapshot {
        panic!("no snapshot is needed")
    }

    fn list(all: &[(u32, &str, u32)]) -> Snapshot {
        all.iter().map(|(pid, name, parent)| (*pid, (name.to_string(), *parent))).collect()
    }

    #[test]
    fn a_name_is_looked_up_once_and_forgotten_with_its_process() {
        let (mut t, start) = (Table::default(), Instant::now());
        let (asked, taken) = (Cell::new(0), Cell::new(0));
        let path = |pid| {
            asked.set(asked.get() + 1);
            Some(format!(r"C:\{pid}.exe"))
        };
        let all = || {
            taken.set(taken.get() + 1);
            list(&[(0, "", 0), (4, "4.exe", 0), (8, "other.exe", 4)])
        };
        t.update(start, &[0, 4, 8], path, all);
        t.update(start, &[0, 4, 8], path, all);
        assert_eq!((asked.get(), taken.get(), t.names.len()), (0, 1, 2));
        t.update(start, &[4, 12], path, all);
        assert_eq!((asked.get(), t.names.len(), t.names[&12].as_str()), (1, 2, "12.exe"));
        // Gone and back is another process.
        t.update(start, &[4, 8, 12], path, all);
        assert_eq!((asked.get(), t.names[&8].as_str()), (2, "8.exe"));
        // A number can change hands between two looks.
        t.update(start + TRUST, &[4, 8], path, all);
        assert_eq!((asked.get(), taken.get(), t.names[&8].as_str()), (2, 2, "other.exe"));
    }

    #[test]
    fn a_process_that_refuses_costs_one_snapshot() {
        let (mut t, start, taken) = (Table::default(), Instant::now(), Cell::new(0));
        t.update(start, &[], |_| None, Snapshot::new);
        let path = |pid| (pid != 4 && pid != 9).then(|| r"C:\a.exe".to_string());
        let snapshot = || {
            taken.set(taken.get() + 1);
            list(&[(4, "System", 0), (8, "a.exe", 4)])
        };
        for _ in 0..3 {
            t.update(start, &[4, 8, 9], path, snapshot);
        }
        assert_eq!(taken.get(), 1);
        // The last one has ended in between.
        assert_eq!((t.names[&4].as_str(), t.names[&9].as_str()), ("System", ""));
    }

    #[test]
    fn the_first_of_many_processes_is_the_root() {
        let mut t = Table::default();
        let names = ["Discord.exe".to_string(), "Other.exe".to_string()];
        let path = |pid| Some(if pid < 10 { r"C:\discord.exe" } else { r"C:\other.exe" }.to_string());
        let now = Instant::now();
        t.update(now, &[], path, Snapshot::new);
        assert_eq!(t.root(&names, none), None);
        t.update(now, &[7], path, none);
        assert_eq!(t.root(&names, none), Some(7)); // nothing to compare
        t.update(now, &[2, 7, 8, 20], path, none);
        let all = || list(&[(2, "discord.exe", 7), (7, "discord.exe", 1), (8, "discord.exe", 7), (20, "other.exe", 1)]);
        assert_eq!(t.root(&names, all), Some(7));
        assert_eq!(t.root(&names, none), Some(7)); // the parents are known now
        t.update(now, &[20], path, none);
        assert_eq!(t.root(&names, none), Some(20));
    }

    #[test]
    fn knows_the_processes_of_this_pc() {
        let me = std::process::id();
        let exe = std::env::current_exe().unwrap();
        let mut mine = None;
        each(|name, pid| {
            if pid == me {
                mine = Some(name.to_string());
            }
            mine.is_none()
        });
        let mine = mine.unwrap();
        assert_eq!(mine, exe.file_name().unwrap().to_string_lossy());
        assert_eq!(root(&[mine]), Some(me));
        assert!(exists(me) && !exists(u32::MAX));
        // The table and a snapshot agree, but for what came and went in between.
        let (known, all) = (table().names.len() as i64, snapshot().len() as i64);
        assert!((known - all).abs() < 20, "{known} and {all}");
    }
}
