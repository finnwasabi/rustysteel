//! Looks for a newer version on GitHub, downloads it while nobody plays, and installs it when the user says so.
//!
//! A release has the installer and a signature beside it, made with a key that only the release build has. Whatever does not fit
//! the key in here is thrown away, wherever it came from.
use crate::{gg, web};
use minisign_verify::{PublicKey, Signature};
use rustysteel_common::{ipc::Update, log};
use serde::Deserialize;
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

const FEED: &str = "https://api.github.com/repos/finnwasabi/rustysteel/releases/latest";
const KEY: &str = include_str!("../../../assets/update.pub");
const FOLDER: &str = "update";
/// Says that this update was started by us, and whether the window was open.
const NOTE: &str = "started.json";
/// No installer comes close.
const LARGEST: u64 = 200 << 20;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// A newer version, downloaded and checked
#[derive(Debug, Clone, PartialEq)]
pub struct Ready {
    pub version: String,
    pub notes: String,
    pub file: PathBuf,
    signature: String,
}

/// Keeps the previously verified installer available when checking yields no newer version
/// or fails. This is also the status sent to the window, not only the cached file.
pub fn ready_status(ready: Option<&Ready>, problem: Option<String>, looked: bool) -> Update {
    Update {
        version: ready.map_or_else(String::new, |r| r.version.clone()),
        done: if ready.is_some() { 1.0 } else { 0.0 },
        ready: ready.is_some(),
        looked,
        problem,
        ..Default::default()
    }
}

fn number(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.').map(|p| p.parse().ok());
    let v = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(v)
}

fn newer(version: &str, than: &str) -> bool {
    matches!((number(version), number(than)), (Some(a), Some(b)) if a > b)
}

fn setup(version: &str) -> String {
    format!("RustySteel-{version}-setup.exe")
}

/// Whether the installer is the one of this version. The name is signed too, so an old one cannot come under a new number.
fn genuine(data: &[u8], signature: &str, version: &str, key: &str) -> io::Result<()> {
    let bad = |e: &dyn std::fmt::Display| io::Error::new(io::ErrorKind::InvalidData, format!("the update is not genuine: {e}"));
    let key = PublicKey::decode(key.trim()).map_err(|e| bad(&e))?;
    let signature = Signature::decode(signature.trim()).map_err(|e| bad(&e))?;
    key.verify(data, &signature, false).map_err(|e| bad(&e))?;
    if signature.trusted_comment() != setup(version) {
        return Err(bad(&"it was signed as something else"));
    }
    Ok(())
}

/// Where to ask. Tests ask themselves, and only an app that runs beside the installed one can be told to.
fn feed() -> String {
    let own = std::env::var("RUSTYSTEEL_FEED")
        .ok()
        .filter(|_| !rustysteel_common::instance().is_empty());
    own.unwrap_or_else(|| FEED.into())
}

fn key() -> String {
    let own = std::env::var("RUSTYSTEEL_KEY").ok().filter(|_| !rustysteel_common::instance().is_empty());
    own.unwrap_or_else(|| KEY.into())
}

/// Gets a newer version when there is one. `go_on` is asked all the time, and ends the download with false.
pub fn look(dir: &Path, now: &str, prepared: Option<&str>, go_on: impl Fn() -> bool, progress: impl Fn(Update)) -> io::Result<Option<Ready>> {
    look_at(&feed(), &key(), dir, now, prepared, go_on, progress)
}

fn look_at(
    feed: &str,
    key: &str,
    dir: &Path,
    now: &str,
    prepared: Option<&str>,
    go_on: impl Fn() -> bool,
    progress: impl Fn(Update),
) -> io::Result<Option<Ready>> {
    let release: Release = serde_json::from_slice(&web::get(feed, 4 << 20)?)?;
    let version = release.tag_name.trim_start_matches('v').to_string();
    if release.draft || release.prerelease || !newer(&version, now) || prepared.is_some_and(|v| newer(v, &version)) {
        return Ok(None);
    }
    let name = setup(&version);
    let find = |name: &str| {
        let a = release.assets.iter().find(|a| a.name == name);
        a.map(|a| a.browser_download_url.clone())
            .ok_or_else(|| io::Error::other(format!("{name} is missing in the release")))
    };
    let (setup, signature) = (find(&name)?, find(&format!("{name}.minisig"))?);
    let signature = String::from_utf8_lossy(&web::get(&signature, 1 << 14)?).into_owned();
    let folder = dir.join(FOLDER);
    let file = folder.join(&name);
    let ready = Ready {
        version: version.clone(),
        notes: release.body.unwrap_or_default(),
        file: file.clone(),
        signature: signature.clone(),
    };
    if fs::read(&file).is_ok_and(|d| genuine(&d, &signature, &version, key).is_ok()) {
        return Ok(Some(ready));
    }
    fs::create_dir_all(&folder)?;
    let part = folder.join("part");
    web::save(&setup, &part, LARGEST, |done, all| {
        progress(Update {
            version: version.clone(),
            done: if all > 0 { done as f32 / all as f32 } else { 0.0 },
            ..Default::default()
        });
        go_on()
    })?;
    let checked = fs::read(&part).and_then(|d| genuine(&d, &signature, &version, key));
    if let Err(e) = checked {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    // Publish the new verified file first. Never discard the currently ready
    // version if a write, rename or verification fails. A same-version cache
    // is replaced by rename itself, never unlinked first.
    if let Err(e) = fs::rename(&part, &file) {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    // Cleanup is best effort, and must not turn a successful publication into a failure.
    if let Ok(files) = fs::read_dir(&folder) {
        for f in files.flatten().filter(|f| f.path() != file && f.file_name() != NOTE) {
            let _ = fs::remove_file(f.path());
        }
    }
    Ok(Some(ready))
}

#[derive(serde::Serialize, Deserialize)]
struct Started {
    version: String,
    window: bool,
}

/// Reopen the window only for an update initiated there. A tracked UI child
/// can be stale or absent, and its presence does not describe the tray action.
#[derive(Clone, Copy)]
pub enum Origin {
    Window,
    Tray,
}

/// Only one launch owns the restart note. A failed or cancelled installer can
/// be retried once its process ends; nothing polls it in the background.
#[derive(Default)]
pub struct Installer {
    child: Option<std::process::Child>,
}

impl Installer {
    pub fn start(&mut self, dir: &Path, ready: &Ready, origin: Origin) -> io::Result<()> {
        start_once(
            &mut self.child,
            |c| Ok(c.try_wait()?.is_none()),
            || {
                install_with(dir, ready, origin, &key(), |file, args| {
                    std::process::Command::new(file).args(args).spawn()
                })
            },
        )
    }
}

fn start_once<T>(slot: &mut Option<T>, running: impl FnOnce(&mut T) -> io::Result<bool>, launch: impl FnOnce() -> io::Result<T>) -> io::Result<()> {
    if let Some(child) = slot.as_mut() {
        if running(child)? {
            return Err(io::Error::other("An update is already being installed"));
        }
    }
    *slot = None;
    *slot = Some(launch()?);
    Ok(())
}

/// Starts the installer, which asks this program to quit and starts the new one.
fn install_with<T>(dir: &Path, ready: &Ready, origin: Origin, key: &str, start: impl FnOnce(&Path, &[&str]) -> io::Result<T>) -> io::Result<T> {
    // It may have been there for days. Held open, it stays what was looked at.
    let mut held = gg::hold(&ready.file)?;
    let mut data = vec![];
    held.read_to_end(&mut data)?;
    genuine(&data, &ready.signature, &ready.version, key)?;
    let note = Started {
        version: ready.version.clone(),
        window: matches!(origin, Origin::Window),
    };
    let path = dir.join(FOLDER).join(NOTE);
    fs::write(&path, serde_json::to_vec(&note)?)?;
    log!("installing {}", ready.version);
    let args = ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"];
    match start(&ready.file, &args) {
        Ok(child) => Ok(child),
        Err(e) => {
            // Nothing was launched. Do not report that a later installation was ours.
            if let Err(cleanup) = fs::remove_file(path) {
                if cleanup.kind() != io::ErrorKind::NotFound {
                    log!("cannot clear unstarted update: {cleanup}");
                }
            }
            Err(e)
        }
    }
}

/// At the start: whether this version has just been installed by `install`, and then whether the window was open. Clears away what
/// is not needed any more.
pub fn done(dir: &Path, now: &str) -> Option<bool> {
    let folder = dir.join(FOLDER);
    let note = fs::read(folder.join(NOTE)).ok()?;
    let _ = fs::remove_file(folder.join(NOTE));
    let started: Started = serde_json::from_slice(&note).ok()?;
    if started.version != now {
        log!("the update to {} was not installed", started.version);
        return None;
    }
    let _ = fs::remove_dir_all(folder); // the installer may still run, and then the next update clears it away
    Some(started.window)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::tests::serve;

    // Made for this test only, with `rsign`: "hello" signed as RustySteel-9.9.9-setup.exe
    const TEST_KEY: &str = include_str!("../tests/update/test.pub");
    const SIGNATURE: &str = include_str!("../tests/update/hello.minisig");

    #[test]
    fn versions_are_numbers() {
        assert!(newer("0.10.0", "0.9.9") && newer("1.0.0", "0.99.0"));
        assert!(!newer("0.9.9", "0.9.9") && !newer("0.9.8", "0.9.9"));
        for odd in ["", "1", "1.2", "1.2.3.4", "1.2.x", "1.2.3-beta"] {
            assert!(!newer(odd, "0.0.1"), "{odd}");
        }
    }

    #[test]
    fn only_what_was_signed_counts() {
        assert!(PublicKey::decode(KEY.trim()).is_ok());
        assert!(genuine(b"hello", SIGNATURE, "9.9.9", TEST_KEY).is_ok());
        assert!(genuine(b"hallo", SIGNATURE, "9.9.9", TEST_KEY).is_err());
        assert!(genuine(b"hello", SIGNATURE, "9.9.10", TEST_KEY).is_err(), "an old one under a new number");
        assert!(genuine(b"hello", SIGNATURE, "9.9.9", KEY).is_err(), "another key");
        assert!(genuine(b"hello", "", "9.9.9", TEST_KEY).is_err());
    }

    #[test]
    fn a_running_installer_owns_the_restart_note_until_it_exits() {
        let mut slot = None;
        start_once(&mut slot, |_| unreachable!(), || Ok(true)).unwrap();
        assert!(start_once(&mut slot, |running| Ok(*running), || panic!("second launch overwrites the first")).is_err());
        assert_eq!(slot, Some(true));
        assert!(start_once(&mut slot, |_| Err(io::Error::other("cannot check installer")), || panic!("unknown state")).is_err());
        assert_eq!(slot, Some(true));
        slot = Some(false);
        assert!(start_once(&mut slot, |running| Ok(*running), || Err(io::Error::other("retry failed"))).is_err());
        assert_eq!(slot, None);
        start_once(&mut slot, |_| unreachable!(), || Ok(true)).unwrap();
        assert_eq!(slot, Some(true));
    }

    #[test]
    fn install_origin_survives_restart_only_after_a_successful_launch() {
        let dir = std::env::temp_dir().join(format!("rustysteel-update-origin-{}", std::process::id()));
        let folder = dir.join(FOLDER);
        let ready = Ready {
            version: "9.9.9".into(),
            notes: String::new(),
            file: folder.join(setup("9.9.9")),
            signature: SIGNATURE.into(),
        };
        for (origin, window) in [(Origin::Window, true), (Origin::Tray, false)] {
            fs::create_dir_all(&folder).unwrap();
            fs::write(&ready.file, b"hello").unwrap();
            install_with(&dir, &ready, origin, TEST_KEY, |file, args| {
                assert_eq!(file, ready.file);
                assert_eq!(args, ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"]);
                let note: Started = serde_json::from_slice(&fs::read(folder.join(NOTE)).unwrap()).unwrap();
                assert_eq!((note.version.as_str(), note.window), ("9.9.9", window));
                Ok(())
            })
            .unwrap();
            assert_eq!(done(&dir, "9.9.9"), Some(window));
            assert_eq!(done(&dir, "9.9.9"), None);
        }
        fs::create_dir_all(&folder).unwrap();
        fs::write(&ready.file, b"hello").unwrap();
        let e = install_with::<()>(&dir, &ready, Origin::Window, TEST_KEY, |_, _| Err(io::Error::other("cannot launch"))).unwrap_err();
        assert_eq!(e.to_string(), "cannot launch");
        assert_eq!(done(&dir, "9.9.9"), None);
        assert!(ready.file.exists());
        fs::write(&ready.file, b"tampered").unwrap();
        assert!(install_with::<()>(&dir, &ready, Origin::Tray, TEST_KEY, |_, _| panic!("not genuine")).is_err());
        assert!(!folder.join(NOTE).exists());
        fs::remove_file(&ready.file).unwrap();
        fs::remove_dir(&folder).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn a_new_version_is_fetched_and_a_false_one_is_not() {
        let dir = std::env::temp_dir().join(format!("rustysteel-update-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let files = |data: &[u8]| serve(vec![("/setup", data.to_vec()), ("/sig", SIGNATURE.as_bytes().to_vec())], 2);
        let feed = |at: &str, tag: &str| {
            let asset = |name: &str, path: &str| serde_json::json!({ "name": name, "browser_download_url": format!("{at}{path}") });
            let assets = [
                asset("RustySteel-9.9.9-setup.exe", "/setup"),
                asset("RustySteel-9.9.9-setup.exe.minisig", "/sig"),
            ];
            let r = serde_json::json!({ "tag_name": tag, "body": "New things", "assets": assets });
            serve(vec![("/latest", r.to_string().into_bytes())], 1) + "/latest"
        };
        let look = |feed: &str, now: &str| look_at(feed, TEST_KEY, &dir, now, None, || true, |_| {});

        // A prepared A must remain usable if fetching C fails. The old bytes are
        // a sentinel; the C fixture is a genuine signature from the test key.
        let folder = dir.join(FOLDER);
        fs::create_dir_all(&folder).unwrap();
        let old = Ready {
            version: "9.9.7".into(),
            notes: String::new(),
            file: folder.join(setup("9.9.7")),
            signature: String::new(),
        };
        fs::write(&old.file, b"prepared A").unwrap();
        let bad_feed = feed(&files(b"virus"), "v9.9.9");
        assert!(look_at(&bad_feed, TEST_KEY, &dir, "0.7.0", Some(&old.version), || true, |_| {}).is_err());
        assert_eq!(fs::read(&old.file).unwrap(), b"prepared A");
        assert!(!folder.join(NOTE).exists(), "checking never starts the installer");
        let state = ready_status(Some(&old), Some("bad signature".into()), false);
        assert!(state.ready && !state.looking && state.done == 1.0);
        assert_eq!(state.version, old.version);
        assert_eq!(state.problem.as_deref(), Some("bad signature"));
        let no_new = feed("x", "v9.9.6");
        assert!(look_at(&no_new, TEST_KEY, &dir, "0.7.0", Some(&old.version), || true, |_| {})
            .unwrap()
            .is_none());
        assert_eq!(ready_status(Some(&old), None, true).version, old.version);
        assert!(look_at(
            &feed("http://127.0.0.1:0", "v9.9.9"),
            TEST_KEY,
            &dir,
            "0.7.0",
            Some(&old.version),
            || true,
            |_| {}
        )
        .is_err());
        assert_eq!(fs::read(&old.file).unwrap(), b"prepared A");

        // Even a valid signed C cannot displace A until the final rename succeeds.
        let blocked = folder.join(setup("9.9.9"));
        fs::create_dir(&blocked).unwrap();
        assert!(look_at(
            &feed(&files(b"hello"), "v9.9.9"),
            TEST_KEY,
            &dir,
            "0.7.0",
            Some(&old.version),
            || true,
            |_| {}
        )
        .is_err());
        assert_eq!(fs::read(&old.file).unwrap(), b"prepared A");
        fs::remove_dir(&blocked).unwrap();
        assert!(!folder.join("part").exists());
        assert!(!folder.join(NOTE).exists());

        assert_eq!(look(&feed("x", "v9.9.9"), "9.9.9").unwrap(), None);
        assert!(look(&feed(&files(b"virus"), "v9.9.9"), "0.7.0")
            .unwrap_err()
            .to_string()
            .contains("not genuine"));
        assert_eq!(fs::read_dir(dir.join(FOLDER)).unwrap().count(), 1);
        let r = look_at(
            &feed(&files(b"hello"), "v9.9.9"),
            TEST_KEY,
            &dir,
            "0.7.0",
            Some(&old.version),
            || true,
            |_| {},
        )
        .unwrap()
        .unwrap();
        assert_eq!((r.version.as_str(), r.notes.as_str()), ("9.9.9", "New things"));
        assert_eq!(fs::read(&r.file).unwrap(), b"hello");
        assert!(!old.file.exists(), "A is deleted only after C is verified and published");
        assert!(!folder.join(NOTE).exists(), "C is prepared, not installed");
        let state = ready_status(Some(&r), None, true);
        assert_eq!(state.version, "9.9.9");
        assert!(state.ready && state.looked);

        let note = |v: &str| fs::write(dir.join(FOLDER).join(NOTE), format!(r#"{{"version":"{v}","window":true}}"#)).unwrap();
        note("9.9.9");
        assert_eq!(done(&dir, "0.7.0"), None);
        assert!(r.file.exists());
        note("9.9.9");
        assert_eq!(done(&dir, "9.9.9"), Some(true));
        assert!(!r.file.exists());
        assert_eq!(done(&dir, "9.9.9"), None);
        fs::remove_dir_all(dir).unwrap();
    }
}
