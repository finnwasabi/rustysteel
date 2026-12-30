//! Asks League of Legends itself what happened, through the Live Client Data API that Riot offers to programs on the same PC.
//! It answers on port 2999 while a match runs. Its certificate is signed by Riot, not by anybody Windows knows.
use crate::{
    clock,
    events::{Event, Kind},
};
use rustysteel_common::log;
use serde_json::Value;
use std::{
    ffi::c_void,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::Sender,
    },
    time::Duration,
};
use windows::{
    core::{w, Result, HSTRING, PCWSTR},
    Win32::Networking::WinHttp::*,
};

/// Below this part of the health a kill was close.
const LOW: f64 = 0.15;

struct Handle(*mut c_void);

impl Handle {
    fn new(h: *mut c_void) -> Result<Self> {
        if h.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        Ok(Self(h))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and open.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

struct Api {
    connection: Handle,
    _session: Handle,
}

impl Api {
    fn new() -> Result<Self> {
        // SAFETY: the strings are static, and the session outlives the connection by the order of the fields.
        unsafe {
            let session = Handle::new(WinHttpOpen(w!("RustySteel"), WINHTTP_ACCESS_TYPE_NO_PROXY, None, None, 0))?;
            WinHttpSetTimeouts(session.0, 500, 500, 500, 1000)?;
            let connection = Handle::new(WinHttpConnect(session.0, w!("127.0.0.1"), 2999, 0))?;
            Ok(Self {
                connection,
                _session: session,
            })
        }
    }

    fn get(&self, what: &str) -> Result<Value> {
        // SAFETY: every buffer lives through its call and has the length that is passed with it.
        unsafe {
            let path = HSTRING::from(format!("/liveclientdata/{what}"));
            let r = Handle::new(WinHttpOpenRequest(
                self.connection.0,
                w!("GET"),
                &path,
                None,
                None,
                std::ptr::null::<PCWSTR>(),
                WINHTTP_FLAG_SECURE,
            ))?;
            // This only ever goes to this PC, so there is nobody in between who could pretend to be the game.
            let trust = SECURITY_FLAG_IGNORE_UNKNOWN_CA | SECURITY_FLAG_IGNORE_CERT_CN_INVALID | SECURITY_FLAG_IGNORE_CERT_DATE_INVALID;
            WinHttpSetOption(Some(r.0), WINHTTP_OPTION_SECURITY_FLAGS, Some(&trust.to_ne_bytes()))?;
            WinHttpSendRequest(r.0, None, None, 0, 0, 0)?;
            WinHttpReceiveResponse(r.0, std::ptr::null_mut())?;
            let mut all = vec![];
            loop {
                let mut part = [0u8; 8192];
                let mut n = 0;
                WinHttpReadData(r.0, part.as_mut_ptr().cast(), part.len() as u32, &mut n)?;
                if n == 0 || all.len() > 1 << 20 {
                    break;
                }
                all.extend_from_slice(&part[..n as usize]);
            }
            Ok(serde_json::from_slice(&all).unwrap_or(Value::Null))
        }
    }
}

/// `Name#TAG` and `Name` are the same player. Events leave the tag out.
fn plain(name: &str) -> &str {
    name.split('#').next().unwrap_or_default().trim()
}

/// What the player did in one event of the API
fn kind(e: &Value, me: &str) -> Option<Kind> {
    let text = |k: &str| e[k].as_str().unwrap_or_default();
    let mine = !me.is_empty() && plain(text("KillerName")) == plain(me);
    let stolen = e["Stolen"].as_bool().unwrap_or(text("Stolen").eq_ignore_ascii_case("true"));
    match text("EventName") {
        "ChampionKill" if mine => Some(Kind::Kill),
        "ChampionKill" if !me.is_empty() && plain(text("VictimName")) == plain(me) => Some(Kind::Death),
        "Multikill" if mine => Some(Kind::Kills(e["KillStreak"].as_u64()?.clamp(2, 5) as u8)),
        "DragonKill" if mine && stolen => Some(Kind::Steal("Dragon")),
        "BaronKill" if mine && stolen => Some(Kind::Steal("Baron")),
        "HeraldKill" if mine && stolen => Some(Kind::Steal("Herald")),
        "GameEnd" if text("Result") == "Win" => Some(Kind::Victory),
        _ => None,
    }
}

/// Events that are new since `seen`, the number of the last one
fn fresh<'a>(all: &'a Value, seen: &mut i64) -> Vec<&'a Value> {
    let list = all["Events"].as_array().map_or(&[][..], |v| v);
    let new: Vec<_> = list.iter().filter(|e| e["EventID"].as_i64().is_some_and(|n| n > *seen)).collect();
    if let Some(n) = new.iter().filter_map(|e| e["EventID"].as_i64()).max() {
        *seen = n;
    }
    new
}

/// Asks once a second until the match is over. Between matches and while loading nobody answers.
pub fn watch(stop: &AtomicBool, tell: &Sender<Event>) {
    watch_selected(stop, tell, None);
}

pub fn watch_selected(stop: &AtomicBool, tell: &Sender<Event>, selected: Option<&std::sync::atomic::AtomicU32>) {
    let api = match Api::new() {
        Ok(a) => a,
        Err(e) => return log!("League of Legends cannot be asked: {e}"),
    };
    let mut seen = None;
    let mut me = String::new();
    let mut kills: Vec<i64> = vec![];
    let mut prior = 0;
    while !stop.load(Relaxed) {
        std::thread::sleep(Duration::from_secs(1));
        let pid = selected.map_or(1, |p| p.load(Relaxed));
        if pid != prior {
            seen = None;
            me.clear();
            kills.clear();
            prior = pid;
        }
        if pid == 0 || stop.load(Relaxed) {
            continue;
        }
        let Ok(all) = api.get("eventdata") else { continue };
        if !all["Events"].is_array() {
            continue;
        }
        if me.is_empty() {
            me = api
                .get("activeplayername")
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
        }
        let Some(seen) = &mut seen else {
            // What happened before we looked is not in the recording.
            let mut last = -1;
            fresh(&all, &mut last);
            seen = Some(last);
            log!("following the events of League of Legends");
            continue;
        };
        let now = clock::now();
        for e in fresh(&all, seen) {
            let Some(kind) = kind(e, &me) else { continue };
            let start = match kind {
                Kind::Kill => {
                    kills.push(now);
                    now
                }
                // It is announced with its last kill, and began with the first of them.
                Kind::Kills(n) => kills.iter().rev().nth(n as usize - 1).copied().unwrap_or(now),
                _ => now,
            };
            if selected.is_some_and(|p| p.load(Relaxed) != pid) {
                break;
            }
            let _ = tell.send(Event::since(kind, start, now));
            if kind == Kind::Kill {
                let health = api.get("activeplayer").unwrap_or_default();
                let of = |k: &str| health["championStats"][k].as_f64().unwrap_or_default();
                let (left, most) = (of("currentHealth"), of("maxHealth"));
                if left > 0.0 && left < most * LOW && selected.is_none_or(|p| p.load(Relaxed) == pid) {
                    let _ = tell.send(Event::new(Kind::LowHealth, now));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_the_player_did() {
        // In the form of Riot's documentation
        let all: Value = serde_json::from_str(
            r#"{"Events":[
            {"EventID":0,"EventName":"GameStart","EventTime":0.05},
            {"EventID":1,"EventName":"ChampionKill","EventTime":90.1,"VictimName":"B","KillerName":"Me","Assisters":[]},
            {"EventID":2,"EventName":"ChampionKill","EventTime":91.0,"VictimName":"Me","KillerName":"B","Assisters":[]},
            {"EventID":3,"EventName":"Multikill","EventTime":95.5,"KillerName":"Me","KillStreak":3},
            {"EventID":4,"EventName":"DragonKill","EventTime":99.0,"DragonType":"Earth","Stolen":"False","KillerName":"Me"},
            {"EventID":5,"EventName":"BaronKill","EventTime":1300.0,"Stolen":"True","KillerName":"Me","Assisters":[]},
            {"EventID":6,"EventName":"GameEnd","EventTime":1500.0,"Result":"Win"}]}"#,
        )
        .unwrap();
        let mut seen = 0;
        let kinds: Vec<_> = fresh(&all, &mut seen).into_iter().filter_map(|e| kind(e, "Me#EUW")).collect();
        assert_eq!(kinds, [Kind::Kill, Kind::Death, Kind::Kills(3), Kind::Steal("Baron"), Kind::Victory]);
        assert_eq!(seen, 6);
        assert!(fresh(&all, &mut seen).is_empty());
        assert!(fresh(&Value::Null, &mut seen).is_empty());
        // Without a name nobody is the player.
        assert_eq!(kind(&all["Events"][1], ""), None);
        assert_eq!(kind(&all["Events"][2], ""), None);
    }

    /// Needs a stand-in for the game on port 2999 that adds an event later. Prints what it was told.
    #[test]
    #[ignore]
    fn asks_the_game() {
        let (tell, told) = std::sync::mpsc::channel();
        static STOP: AtomicBool = AtomicBool::new(false);
        std::thread::spawn(move || watch(&STOP, &tell));
        std::thread::sleep(Duration::from_secs(8));
        STOP.store(true, Relaxed);
        let kinds: Vec<_> = told.try_iter().map(|e| e.kind).collect();
        assert_eq!(kinds, [Kind::Kill, Kind::LowHealth, Kind::Kills(2)]);
    }
}
