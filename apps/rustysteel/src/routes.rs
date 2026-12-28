//! Which channel each program plays on, and keeping it there.
use crate::{programs, sound};
use rustysteel_audio::{
    device::{self, Com, Watch},
    mic, presets,
    routing::Router,
};
use rustysteel_common::{
    ipc::{AppEntry, Response},
    log, processes,
};
use std::{
    collections::{BTreeMap, HashMap},
    io,
};

/// Instead of a channel: on the device that the Game channel plays on, past the mixer. As loud as the Game slider says.
pub const DIRECT: u32 = 9;

/// Parts of Windows, SteelSeries GG and this app, which nobody wants to move
const LEFT_OUT: [&str; 17] = [
    "audiodg.exe",
    "electron.exe",
    "rundll32.exe",
    "rustysteel.exe",
    "rustysteel-capture.exe",
    "rustysteel-ui.exe",
    "searchapp.exe",
    "steelseriescapturesvc.exe",
    "steelseriescvgamesense.exe",
    "steelseriesengine.exe",
    "steelseriesgg.exe",
    "steelseriesggclient.exe",
    "steelseriesprism.exe",
    "steelseriessonar.exe",
    "svchost.exe",
    "systemsettings.exe",
    "steelseriesggez.exe",
];
/// Programs with a device setting of their own, which can win over the one of Windows
const STUBBORN: [&str; 5] = ["discord.exe", "itunes.exe", "ms-teams.exe", "msteams.exe", "teams.exe"];

/// `chrome.exe` for its whole path, the name that settings remember. Updates often change the folder.
fn file(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or_default().to_lowercase()
}

/// Where a program is: what it plays on now, else what Windows was told, else where everything goes.
fn place(playing: &[u32], told: Option<u32>, default: u32) -> u32 {
    match told {
        Some(c) if playing.is_empty() || playing.contains(&c) => c,
        _ => playing.first().copied().unwrap_or(default),
    }
}

/// Every program that is connected to a device, once, with its channel. 0 stands for all real devices.
pub fn apps(routes: &BTreeMap<String, u32>) -> io::Result<Response> {
    #[derive(Default)]
    struct Found {
        name: String,
        playing: Vec<u32>,
        told: Option<u32>,
    }
    let _com = Com::new()?;
    let router = Router::new()?;
    let all = device::list()?;
    let number = |id: &str| all.iter().find(|d| d.id == id).map_or(0, sound::number);
    let mut found: BTreeMap<String, Found> = BTreeMap::new();
    for d in &all {
        // A device that has just been unplugged is no reason to show nothing.
        for (pid, active) in device::sessions(&d.id).unwrap_or_default() {
            let Some(exe) = programs::path(pid).map(|p| file(&p)) else { continue };
            if LEFT_OUT.contains(&exe.as_str()) {
                continue;
            }
            let f = found.entry(exe).or_default();
            if f.name.is_empty() {
                f.name = programs::name(pid).unwrap_or_default();
            }
            f.told = f.told.or_else(|| router.device(pid).ok().flatten().map(|id| number(&id)));
            if active {
                f.playing.push(sound::number(d));
            }
        }
    }
    let default = device::default().map_or(0, |id| number(&id));
    let entry = |(exe, f): (String, Found)| AppEntry {
        channel: match place(&f.playing, f.told, default) {
            0 if routes.get(&exe) == Some(&DIRECT) => DIRECT,
            c => c,
        },
        name: f.name,
        active: !f.playing.is_empty(),
        stubborn: STUBBORN.contains(&exe.as_str()),
        exe,
    };
    let mut apps: Vec<_> = found.into_iter().map(entry).collect();
    // Programs record from the other end of the virtual microphone.
    let recording = device::inputs()?.into_iter().find(|d| d.is_virtual() && d.name == mic::name());
    let first = apps.len();
    for (pid, active) in recording.and_then(|d| device::sessions(&d.id).ok()).unwrap_or_default() {
        let Some(exe) = programs::path(pid).map(|p| file(&p)) else { continue };
        if LEFT_OUT.contains(&exe.as_str()) {
            continue;
        }
        // A program often has several sessions. It is one entry, heard when any of them is.
        match apps[first..].iter_mut().find(|a| a.exe == exe) {
            Some(a) => a.active |= active,
            None => apps.push(AppEntry {
                channel: presets::MIC,
                name: programs::name(pid).unwrap_or_default(),
                active,
                stubborn: false,
                exe,
            }),
        }
    }
    Ok(Response::Apps { apps })
}

/// Moves a program that runs, and answers how many of its processes followed. COM must be ready on this thread.
fn send(router: &Router, exe: &str, device: Option<&str>) -> usize {
    let mut pids = vec![];
    processes::each(|name, pid| {
        if name.eq_ignore_ascii_case(exe) {
            pids.push(pid);
        }
        true
    });
    // Windows refuses processes that have not used sound.
    pids.retain(|pid| router.set(*pid, device).is_ok());
    pids.len()
}

/// Puts a program on a channel, or with 0 on the default device of Windows.
/// `output` is where `DIRECT` leads.
pub fn route(exe: &str, channel: u32, output: Option<&str>) -> io::Result<()> {
    if channel == presets::MIC {
        // Its sound would go out through the microphone.
        return Err(io::Error::other("programs cannot play on the microphone"));
    }
    let _com = Com::new()?;
    let device = match channel {
        0 => None,
        DIRECT => Some(output.ok_or_else(|| io::Error::other("there is no output device"))?.to_string()),
        _ => Some(sound::endpoint(channel)?),
    };
    let moved = send(&Router::new()?, exe, device.as_deref());
    log!("{exe}: channel {channel}, {moved} processes");
    if moved == 0 && channel == 0 {
        // Windows would keep sending it to the old channel, so do not say that it is done.
        return Err(io::Error::other("start the program first, then try again"));
    }
    Ok(())
}

/// Notes the channel of a program, unless there is a note about it already.
pub fn adopt(routes: &mut BTreeMap<String, u32>, path: &str, channel: &str) {
    let exe = file(path);
    if let Some(n) = sound::named(channel).filter(|_| !LEFT_OUT.contains(&exe.as_str())) {
        routes.entry(exe).or_insert(n);
    }
}

/// Windows remembers a choice for the file of a program. This one remembers its name, so that it still holds after an update
/// has put the program in another folder.
#[derive(Default)]
pub struct Keeper {
    /// Files that are where they belong, and the device of their channel. What the user changes in Windows later is left alone.
    done: HashMap<String, String>,
    watch: Option<Watch>,
    /// Device id of each channel. A new driver brings new ones.
    ends: HashMap<u32, String>,
}

impl Keeper {
    /// Device to give to a program, or nothing when it has that already or the channel is not there.
    fn due(&self, path: &str, channel: u32) -> Option<&String> {
        self.ends.get(&channel).filter(|end| self.done.get(path) != Some(*end))
    }

    fn find(&mut self) -> io::Result<()> {
        let watch = match &mut self.watch {
            Some(w) => w,
            None => self.watch.insert(Watch::new()?),
        };
        if watch.changed() {
            match device::list() {
                Ok(all) => self.ends = all.into_iter().map(|d| (sound::number(&d), d.id)).filter(|e| e.0 != 0).collect(),
                Err(e) => {
                    watch.doubt();
                    return Err(e.into());
                }
            }
        }
        Ok(())
    }

    /// COM must be ready on this thread.
    pub fn look(&mut self, routes: &BTreeMap<String, u32>, output: Option<String>) {
        if routes.is_empty() {
            return;
        }
        let mut here = vec![];
        processes::each(|name, pid| {
            if let Some(channel) = routes.get(&name.to_lowercase()).filter(|c| **c != presets::MIC) {
                here.push((pid, *channel));
            }
            true
        });
        // Without the devices of now, the next look tries again.
        if here.is_empty() || self.find().is_err() {
            return;
        }
        match output {
            Some(o) => _ = self.ends.insert(DIRECT, o),
            None => _ = self.ends.remove(&DIRECT),
        }
        for (pid, channel) in here {
            let Some(path) = programs::path(pid) else { continue };
            // The number may belong to another program by now.
            if routes.get(&file(&path)) != Some(&channel) {
                continue;
            }
            let Some(device) = self.due(&path, channel).cloned() else { continue };
            let moved = Router::new().and_then(|r| {
                if r.device(pid)?.as_ref() != Some(&device) {
                    r.set(pid, Some(&device))?;
                    log!("{path}: channel {channel}");
                }
                Ok(())
            });
            // Most often it has not used sound yet. Then the next look tries again.
            if moved.is_ok() {
                self.done.insert(path, device);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_in_one_place() {
        // Connected everywhere but quiet: where Windows was told, or the default
        assert_eq!(place(&[], Some(4), 1), 4);
        assert_eq!(place(&[], None, 1), 1);
        assert_eq!(place(&[4, 1], None, 1), 4);
        assert_eq!(place(&[1, 4], Some(4), 1), 4);
        // It does not listen to Windows
        assert_eq!(place(&[0], Some(3), 1), 0);
    }

    #[test]
    fn a_new_driver_moves_programs_again() {
        let mut k = Keeper::default();
        assert_eq!(k.due("discord.exe", 3), None); // no such channel
        k.ends.insert(3, "old".into());
        assert_eq!(k.due("discord.exe", 3).unwrap(), "old");
        k.done.insert("discord.exe".into(), "old".into());
        assert_eq!(k.due("discord.exe", 3), None);
        k.ends.insert(3, "new".into());
        assert_eq!(k.due("discord.exe", 3).unwrap(), "new");
    }

    #[test]
    fn names() {
        assert_eq!(file(r"C:\Program Files\Google\Chrome.exe"), "chrome.exe");
        assert!(LEFT_OUT.iter().chain(&STUBBORN).all(|n| *n == n.to_lowercase()));
    }
}
