//! Runs the real executables. Build the workspace first, so the capture process is there.
use rustysteel_audio::{
    device::{self, Com},
    routing::Router,
};
use rustysteel_common::ipc::{connect, pipe_name, Conn, Request, Response, Status};
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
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
        c.env("RUSTYSTEEL_INSTANCE", name)
            .env("RUSTYSTEEL_DATA", dir)
            .env("RUSTYSTEEL_UNSEEN", "1")
            // One that is left behind must not keep a pipe behind the tests open.
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        c
    }

    fn connect(&self) -> Conn {
        connect(&pipe_name().replace("RustySteelGG", &format!("RustySteelGG-{}", self.name)), WAIT).unwrap()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        // Asked first, because one that is killed while it starts the capture process leaves that one suspended for good.
        let pipe = pipe_name().replace("RustySteelGG", &format!("RustySteelGG-{}", self.name));
        let asked = connect(&pipe, Duration::from_millis(300)).and_then(|mut c| c.ask(&Request::Quit));
        let end = Instant::now() + Duration::from_secs(10);
        while asked.is_ok() && matches!(self.main.try_wait(), Ok(None)) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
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
fn an_automatic_clip_gets_its_reason_as_title() {
    let run = Run::new("auto");
    let mut c = run.connect();
    let Response::Config { mut config, .. } = c.ask(&Request::GetConfig).unwrap() else {
        panic!()
    };
    config.capture.notify = false; // a test must not be heard
    c.ask(&Request::SetConfig { config, revision: None }).unwrap();
    let clip = run.dir.join("x.mp4").display().to_string();
    let saved = |title: Option<&str>| Request::ClipSaved {
        result: Ok(clip.clone()),
        title: title.map(String::from),
        auto_file: None,
        marks: vec![],
    };
    c.ask(&saved(None)).unwrap();
    assert!(rustysteel_common::clips::notes(&run.dir).is_empty());
    c.ask(&saved(Some("Ace"))).unwrap();
    let notes = rustysteel_common::clips::notes(&run.dir);
    assert!(notes[&clip].auto && notes[&clip].title == "Ace");
    assert_eq!(status(&mut c).last_clip, Some(Ok(clip)));
}

#[test]
fn clips_of_a_match_are_shown_once_the_game_is_gone() {
    let run = Run::new("review");
    let mut c = run.connect();
    let Response::Config { mut config, .. } = c.ask(&Request::GetConfig).unwrap() else {
        panic!()
    };
    config.capture.notify = false; // a test must not be heard
    c.ask(&Request::SetConfig { config, revision: None }).unwrap();
    let clip = run.dir.join("x.mp4");
    std::fs::write(&clip, "x").unwrap();
    let clip = clip.display().to_string();
    let saved = Request::ClipSaved {
        result: Ok(clip.clone()),
        title: None,
        auto_file: None,
        marks: vec![],
    };
    let mut game = Command::new("ping")
        .args(["-n", "60", "127.0.0.1"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    c.ask(&saved).unwrap();
    c.ask(&Request::GameOver { pid: game.id() }).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(status(&mut c).review.is_empty(), "the game still runs");
    game.kill().unwrap();
    game.wait().unwrap();
    until("the clips of the match", || status(&mut c).review == [clip.clone()]);
    c.ask(&Request::Reviewed).unwrap();
    assert!(status(&mut c).review.is_empty());
    c.ask(&Request::GameOver { pid: u32::MAX }).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(status(&mut c).review.is_empty(), "nothing new since then");
}

#[test]
fn capture_does_not_outlive_a_killed_main() {
    let mut run = Run::new("orphan");
    let pid = capture_pid(&mut run.connect(), 0);
    run.main.kill().unwrap();
    until("capture to end", || !alive(pid));
}

#[test]
fn old_settings_do_not_undo_newer_ones() {
    let run = Run::new("revisions");
    let mut c = run.connect();
    let Response::Config { config, revision } = c.ask(&Request::GetConfig).unwrap() else {
        panic!()
    };
    let with = |mic_boost| {
        let mut config = config.clone();
        config.sound.mic_boost = mic_boost;
        Request::SetConfig {
            config,
            revision: Some(revision),
        }
    };
    assert_eq!(c.ask(&with(3.0)).unwrap(), Response::Ok);
    assert_eq!(c.ask(&with(9.0)).unwrap(), Response::Old);
    let Response::Config {
        config: now,
        revision: newer,
    } = c.ask(&Request::GetConfig).unwrap()
    else {
        panic!()
    };
    assert_eq!((now.sound.mic_boost, newer > revision), (3.0, true));
    // Without a revision they count, as before.
    assert_eq!(c.ask(&Request::SetConfig { config, revision: None }).unwrap(), Response::Ok);
}

#[test]
fn settings_and_restart_reach_the_capture_process() {
    let run = Run::new("settings");
    let mut c = run.connect();
    let first = capture_pid(&mut c, 0);
    assert_eq!(c.ask(&Request::RestartCapture).unwrap(), Response::Ok);
    let second = capture_pid(&mut c, first);
    let Response::Config { mut config, .. } = c.ask(&Request::GetConfig).unwrap() else {
        panic!()
    };
    config.capture.enabled = false;
    assert_eq!(
        c.ask(&Request::SetConfig {
            config: config.clone(),
            revision: None
        })
        .unwrap(),
        Response::Ok
    );
    until("capture to stop", || status(&mut c).capture_pid.is_none());
    assert!(!alive(second));
    assert_eq!(status(&mut c).capture_restarts, 0, "asked stops are not crashes");
    assert_eq!(rustysteel_common::config::Config::load(&run.dir), (config, None));
}

/// Each recording runs in a process of its own, and the microphone must not come back with the next one.
#[test]
fn the_microphone_stays_off_until_the_program_ends() {
    let run = Run::new("mic");
    let mut c = run.connect();
    let mut say = |off| c.ask(&Request::Microphone { off }).unwrap();
    assert_eq!(say(None), Response::Microphone { off: false });
    assert_eq!(say(Some(true)), Response::Microphone { off: true });
    let mut other = run.connect();
    assert_eq!(other.ask(&Request::Microphone { off: None }).unwrap(), Response::Microphone { off: true });
    assert_eq!(say(Some(false)), Response::Microphone { off: false });
}

#[test]
fn the_preset_follows_the_game() {
    let run = Run::new("profiles");
    let mut c = run.connect();
    let Response::Config { mut config, .. } = c.ask(&Request::GetConfig).unwrap() else {
        panic!()
    };
    let exe = run.dir.join("My Game.exe");
    let system = std::env::var("SystemRoot").unwrap();
    std::fs::copy(format!(r"{system}\System32\PING.EXE"), &exe).unwrap();
    config.capture.enabled = false;
    config.sound.game.preset = "mine".into();
    config.sound.profiles.games = vec![rustysteel_common::games::Game {
        name: "My Game".into(),
        // As SteelSeries GG writes it
        exe: rustysteel_common::games::plain(&exe.display().to_string()).replace('\\', "/"),
        preset: "loud-steps".into(),
        ..Default::default()
    }];
    assert_eq!(c.ask(&Request::SetConfig { config, revision: None }).unwrap(), Response::Ok);
    let mut preset = || match c.ask(&Request::GetConfig).unwrap() {
        Response::Config { config, .. } => config.sound.game.preset,
        r => panic!("{r:?}"),
    };
    let mut game = Command::new(&exe).args(["-n", "60", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();
    until("the preset of the game", || preset() == "loud-steps");
    game.kill().unwrap();
    game.wait().unwrap();
    until("the preset from before", || preset() == "mine");
}

/// The sound is off in a test, so the volumes that everybody hears must stay where they are. No channel has this number, so
/// this would fail if anybody looked for it.
#[test]
fn a_test_does_not_touch_the_volumes_of_this_pc() {
    let run = Run::new("volumes");
    let mut c = run.connect();
    let (channel, volume) = (99, 0.3);
    assert_eq!(c.ask(&Request::SetVolume { channel, volume }).unwrap(), Response::Ok);
    assert_eq!(c.ask(&Request::SetMute { channel, muted: true }).unwrap(), Response::Ok);
}

/// Nothing is taken in the folder of this test, so all that the guard has to do is to go.
#[test]
fn the_guard_lives_as_long_as_the_app() {
    let mut app = Command::new("ping")
        .args(["-n", "60", "127.0.0.1"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let name = format!("guard-{}", std::process::id());
    let dir = std::env::temp_dir().join(format!("rustysteel-{name}"));
    let mut guard = Run::command(&name, &dir).args(["--guard", &app.id().to_string()]).spawn().unwrap();
    std::thread::sleep(Duration::from_secs(1));
    assert!(guard.try_wait().unwrap().is_none());
    app.kill().unwrap();
    app.wait().unwrap();
    until("the guard to end", || guard.try_wait().unwrap().is_some());
    assert!(!dir.exists(), "it has nothing to write");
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

/// Reads the real Sonar database of this machine and runs its presets for a moment, turned down so far that nothing is heard.
#[test]
#[ignore = "needs Sonar on this machine"]
fn sound_path_with_the_presets_of_this_machine() {
    let run = Run::new("sound");
    let mut c = run.connect();
    match c.ask(&Request::ImportSonar).unwrap() {
        Response::Imported { presets, skipped, .. } => assert!(presets > 0 && skipped.is_empty(), "{presets} {skipped:?}"),
        r => panic!("{r:?}"),
    }
    let Response::Config { mut config, .. } = c.ask(&Request::GetConfig).unwrap() else {
        panic!()
    };
    assert!(!config.sound.enabled, "importing must not turn the sound on");
    assert!(!config.sound.game.preset.is_empty() && !config.sound.outputs.is_empty());
    for id in [&config.sound.game.preset, &config.sound.media.preset] {
        let path = run.dir.join("presets").join(format!("{id}.json"));
        let mut p: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        p["data"]["generalGain"] = (-200.0).into();
        std::fs::write(path, p.to_string()).unwrap();
    }
    config.sound.take_over = false; // leave the sound of this machine alone
    config.sound.enabled = true;
    assert_eq!(
        c.ask(&Request::SetConfig {
            config: config.clone(),
            revision: None
        })
        .unwrap(),
        Response::Ok
    );
    until("the sound path to run", || status(&mut c).sound.is_some_and(|s| s.output.is_some()));
    std::thread::sleep(Duration::from_secs(3));
    let s = status(&mut c).sound.unwrap();
    assert_eq!((s.output.as_ref(), s.underruns), (config.sound.outputs.first(), 0));
    // Everything the window asks for
    let Response::Mixer { strips } = c.ask(&Request::Mixer).unwrap() else {
        panic!()
    };
    assert!(strips[0].channel == 0 && strips.len() >= 2);
    let Response::Presets { presets } = c.ask(&Request::Presets { channel: 1 }).unwrap() else {
        panic!()
    };
    assert!(presets.iter().any(|p| p.id == config.sound.game.preset));
    let id = config.sound.media.preset.clone();
    let Response::Preset {
        mut data, changed, curve, ..
    } = c.ask(&Request::GetPreset { id: id.clone() }).unwrap()
    else {
        panic!()
    };
    assert!(!changed && curve.len() == rustysteel_common::ipc::CURVE);
    data["parametricEQ"]["filter1"]["gain"] = 12.0.into();
    let r = c.ask(&Request::SavePreset { id: id.clone(), data }).unwrap();
    assert!(matches!(&r, Response::Preset { changed: true, curve: new, .. } if *new != curve));
    let r = c.ask(&Request::ResetPreset { id }).unwrap();
    assert!(matches!(&r, Response::Preset { changed: false, curve: new, .. } if *new == curve));
    assert_eq!(c.ask(&Request::SetVolume { channel: 0, volume: 0.5 }).unwrap(), Response::Ok);
    config.sound.master = 0.5;
    config.sound.enabled = false;
    assert_eq!(c.ask(&Request::SetConfig { config, revision: None }).unwrap(), Response::Ok);
    assert!(status(&mut c).sound.is_none());
}

/// The mixer asks for this list even when no program is playing.
#[test]
#[ignore = "needs Windows Audio and the audio policy service"]
fn the_mixer_can_request_programs() {
    let run = Run::new("mixer");
    let mut c = run.connect();
    let response = c.ask(&Request::Apps).unwrap();
    assert!(matches!(response, Response::Apps { .. }), "{response:?}");
}

/// Moves this test program from channel to channel, and takes its setting back whatever happens.
#[test]
#[ignore = "needs Sonar on this machine"]
fn a_program_is_moved_and_kept_on_its_channel() {
    struct Back(Router);
    impl Drop for Back {
        fn drop(&mut self) {
            self.0.set(std::process::id(), None).unwrap();
        }
    }
    let _com = Com::new().unwrap();
    let all = device::list().unwrap();
    let id = |name: &str| all.iter().find(|d| d.is_virtual() && d.name.ends_with(name)).unwrap().id.clone();
    let (chat, media) = (id("Chat"), id("Media"));
    device::sessions(&chat).unwrap(); // makes Windows know this program as one with sound
    let windows = Back(Router::new().unwrap());
    let now = || windows.0.device(std::process::id()).unwrap();
    assert_eq!(now(), None);

    let path = std::env::current_exe().unwrap();
    let exe = path.file_name().unwrap().to_string_lossy().into_owned();
    let run = Run::new("routes");
    let mut c = run.connect();
    let routes = |c: &mut Conn| match c.ask(&Request::GetConfig).unwrap() {
        Response::Config { config, .. } => config,
        r => panic!("{r:?}"),
    };
    let mut to = |channel| {
        let exe = exe.to_uppercase();
        assert_eq!(c.ask(&Request::RouteApp { exe, channel }).unwrap(), Response::Ok);
        routes(&mut c).sound.routes
    };
    assert_eq!(to(3), [(exe.to_lowercase(), 3)].into());
    assert_eq!(now(), Some(chat));
    assert!(to(0).is_empty());
    assert_eq!(now(), None);

    // Remembered by its name only, as after an update of the program
    let mut config = routes(&mut c);
    config.sound.routes.insert(exe.to_lowercase(), 4);
    assert_eq!(c.ask(&Request::SetConfig { config, revision: None }).unwrap(), Response::Ok);
    until("the program to be on its channel", || now() == Some(media.clone()));
}

/// Two channels on two devices at once, with the master at zero so that nothing is heard.
#[test]
#[ignore = "needs Sonar and two sound devices on this machine"]
fn channels_play_on_devices_of_their_own() {
    let run = Run::new("devices");
    let mut c = run.connect();
    let Response::Outputs { outputs, .. } = c.ask(&Request::Outputs).unwrap() else {
        panic!()
    };
    let (a, b) = (outputs[0].0.clone(), outputs[1].0.clone());
    let Response::Config { mut config, .. } = c.ask(&Request::GetConfig).unwrap() else {
        panic!()
    };
    config.sound.take_over = false; // leave the sound of this machine alone
    config.sound.enabled = true;
    config.sound.master = 0.0;
    config.sound.outputs = vec![a.clone(), b.clone()];
    config.sound.chat.output = b.clone();
    let mut plays = |change: &dyn Fn(&mut rustysteel_common::config::Sound), want: [&String; 3]| {
        change(&mut config.sound);
        assert_eq!(
            c.ask(&Request::SetConfig {
                config: config.clone(),
                revision: None
            })
            .unwrap(),
            Response::Ok
        );
        let want: Vec<_> = [1, 3, 4].into_iter().zip(want.map(String::clone)).collect();
        until("the channels to be on their devices", || {
            let mut now = status(&mut c).sound.unwrap().outputs;
            now.sort();
            now == want
        });
    };
    plays(&|_| {}, [&a, &b, &a]);
    plays(&|s| s.excluded = vec![b.clone()], [&a, &a, &a]);
    plays(&|s| s.excluded = vec![a.clone()], [&b, &b, &b]);
    plays(&|s| s.excluded.clear(), [&a, &b, &a]);
    // The device of its own is not there, but another may stand in.
    plays(&|s| s.chat.output = "gone".into(), [&a, &a, &a]);
    std::thread::sleep(Duration::from_secs(3));
    let s = status(&mut c).sound.unwrap();
    assert_eq!((s.output, s.underruns), (Some(a), 0));
}
