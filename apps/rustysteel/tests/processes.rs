//! Runs the real executables. Build the workspace first, so the capture process is there.
use rustysteel_common::ipc::{connect, Conn, Request, Response, Status};
use std::{
    path::PathBuf,
    process::{Child, Command},
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(10);

struct Run {
    main: Child,
    name: String,
    dir: PathBuf,
}

impl Run {
    fn new(test: &str) -> Self {
        let exe = PathBuf::from(env!("CARGO_BIN_EXE_rustysteel"));
        assert!(
            exe.with_file_name("rustysteel-capture.exe").exists(),
            "run `cargo build --workspace` first"
        );
        let name = format!("{test}-{}", std::process::id());
        let dir = std::env::temp_dir().join(format!("rustysteel-{name}"));
        let main = Self::command(&name, &dir).spawn().unwrap();
        Self { main, name, dir }
    }

    fn command(name: &str, dir: &PathBuf) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_rustysteel"));
        c.env("RUSTYSTEEL_INSTANCE", name).env("RUSTYSTEEL_DATA", dir);
        c
    }

    fn connect(&self) -> Conn {
        connect(&format!(r"\\.\pipe\RustySteelGG-{}", self.name), WAIT).unwrap()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.main.kill();
        let _ = self.main.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn status(c: &mut Conn) -> Status {
    match c.ask(&Request::Status).unwrap() {
        Response::Status { status } => status,
        r => panic!("{r:?}"),
    }
}

fn until(what: &str, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < WAIT, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn capture_pid(c: &mut Conn, not: u32) -> u32 {
    let mut pid = 0;
    until("a new capture process", || {
        pid = status(c).capture_pid.unwrap_or(0);
        pid != 0 && pid != not
    });
    pid
}

fn kill(pid: u32) {
    assert!(Command::new("taskkill")
        .args(["/f", "/pid", &pid.to_string()])
        .output()
        .unwrap()
        .status
        .success());
}

fn alive(pid: u32) -> bool {
    let out = Command::new("tasklist")
        .args(["/fi", &format!("pid eq {pid}"), "/fo", "csv", "/nh"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).contains("rustysteel-capture")
}

#[test]
fn main_survives_a_killed_capture_and_starts_it_again() {
    let mut run = Run::new("crash");
    let mut c = run.connect();
    let first = capture_pid(&mut c, 0);
    kill(first);
    let second = capture_pid(&mut c, first);
    assert!(alive(second));
    assert_eq!(status(&mut c).capture_restarts, 1);
    assert!(run.main.try_wait().unwrap().is_none());
}

#[test]
fn capture_does_not_outlive_a_killed_main() {
    let mut run = Run::new("orphan");
    let pid = capture_pid(&mut run.connect(), 0);
    run.main.kill().unwrap();
    until("capture to end", || !alive(pid));
}

#[test]
fn settings_and_restart_reach_the_capture_process() {
    let run = Run::new("settings");
    let mut c = run.connect();
    let first = capture_pid(&mut c, 0);
    assert_eq!(c.ask(&Request::RestartCapture).unwrap(), Response::Ok);
    let second = capture_pid(&mut c, first);
    let Response::Config { mut config } = c.ask(&Request::GetConfig).unwrap() else {
        panic!()
    };
    config.capture.enabled = false;
    assert_eq!(c.ask(&Request::SetConfig { config: config.clone() }).unwrap(), Response::Ok);
    until("capture to stop", || status(&mut c).capture_pid.is_none());
    assert!(!alive(second));
    assert_eq!(status(&mut c).capture_restarts, 0, "asked stops are not crashes");
    assert_eq!(rustysteel_common::config::Config::load(&run.dir), (config, None));
}

#[test]
fn quit_ends_everything() {
    let mut run = Run::new("quit");
    let pid = capture_pid(&mut run.connect(), 0);
    // A second start with --quit is what the installer uses.
    assert!(Run::command(&run.name, &run.dir).arg("--quit").status().unwrap().success());
    until("main to end", || run.main.try_wait().unwrap().is_some());
    assert!(run.main.wait().unwrap().success());
    assert!(!alive(pid));
}
