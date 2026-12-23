//! Turns the sound settings into plans for the engine.
use crate::{programs, switcher};
use rustysteel_audio::{
    device::{self, Com},
    engine::{Channel, Engine},
    mic::{self, Mic, Test},
    presets, takeover,
};
use rustysteel_common::{
    config,
    games::Game,
    ipc::{self, AppEntry, MicAction, PresetEntry, Response, Strip, CURVE, SMALL_CURVE},
    log,
};
use rustysteel_dsp::{
    chain::{surround_settings, Plan},
    db, eq, head,
    preset::Preset,
    surround::{Filters, Settings},
    voice,
};
use serde::Deserialize;
use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Endpoint names and channel numbers, in the order the engine gets them. The microphone goes its own way.
const NAMES: [(&str, u32); 4] = [
    ("SteelSeries Sonar - Gaming", presets::GAME),
    ("SteelSeries Sonar - Chat", presets::CHAT),
    ("SteelSeries Sonar - Media", presets::MEDIA),
    ("SteelSeries Sonar - Aux", presets::AUX),
];

pub fn channel(s: &mut config::Sound, number: u32) -> Option<&mut config::Channel> {
    match number {
        presets::GAME => Some(&mut s.game),
        presets::MIC => Some(&mut s.mic),
        presets::CHAT => Some(&mut s.chat),
        presets::MEDIA => Some(&mut s.media),
        presets::AUX => Some(&mut s.aux),
        _ => None,
    }
}

/// Leaves out what no preset is here for.
pub fn quickset(dir: &Path) -> io::Result<(Vec<Game>, String)> {
    let (mut games, desktop, _) = presets::quickset(&presets::quickset_database())?;
    let dir = dir.join("presets");
    let there = |id: &str| presets::read(&dir, id).is_ok();
    games.retain(|g| there(&g.preset));
    Ok((games, desktop.filter(|d| there(d)).unwrap_or_default()))
}

/// Installed games that GG found, then programs with a window
pub fn games() -> Response {
    let mut games = presets::quickset(&presets::quickset_database()).map(|q| q.2).unwrap_or_default();
    for g in switcher::candidates() {
        if !games.iter().any(|k| k.owns(&g.exe)) {
            games.push(g);
        }
    }
    Response::Games { games }
}

pub fn import(dir: &Path) -> std::io::Result<presets::Imported> {
    presets::import(&presets::sonar_database(), &dir.join("presets"))
}

/// Linear gain of the master slider. Windows sliders follow this curve closely: 0.45 is 12.1 dB down.
fn master(s: &config::Sound) -> f32 {
    if s.master_muted {
        return 0.0;
    }
    s.master.clamp(0.0, 1.0).powf(1.745) * db(s.boost.clamp(-20.0, 20.0)) as f32
}

/// Gain in dB of the whole equaliser, at `points` frequencies from 20 Hz to 20 kHz
fn curve(data: &serde_json::Value, points: usize) -> io::Result<Vec<f64>> {
    let bands = Plan::new(&Preset::deserialize(data)?, None, 1.0).bands;
    let at = |i: usize| 20.0 * 1000f64.powf(i as f64 / (points - 1) as f64);
    Ok((0..points).map(|i| eq::response(&bands, at(i), 48_000.0)).collect())
}

/// Linear gain of a channel: moving the slider to one side turns the other one down.
fn chat_mix(mix: f32, channel: u32) -> f64 {
    let away = match channel {
        presets::GAME => mix,
        presets::CHAT => -mix,
        _ => 0.0,
    };
    (1.0 - away.clamp(0.0, 1.0) as f64).powf(1.745)
}

/// Programs that are connected to each virtual channel
pub fn apps() -> io::Result<Response> {
    let _com = Com::new()?;
    let all = device::list()?;
    let mut apps: Vec<AppEntry> = vec![];
    let mut add = |channel, pid, active| {
        let Some(name) = programs::name(pid) else { return };
        // A program often has several sessions. It is one entry, heard when any of them is.
        match apps.iter_mut().find(|a| a.channel == channel && a.name == name) {
            Some(a) => a.active |= active,
            None => apps.push(AppEntry { channel, name, active }),
        }
    };
    for (name, channel) in NAMES {
        let Some(d) = all.iter().find(|d| d.is_virtual() && d.name == name) else {
            continue;
        };
        for (pid, active) in device::sessions(&d.id)? {
            add(channel, pid, active);
        }
    }
    // Apps record from the other end of the virtual microphone.
    if let Some(d) = device::inputs()?.iter().find(|d| d.is_virtual() && d.name == mic::NAME) {
        for (pid, active) in device::sessions(&d.id)? {
            add(presets::MIC, pid, active);
        }
    }
    Ok(Response::Apps { apps })
}

pub fn inputs() -> io::Result<Response> {
    let _com = Com::new()?;
    let real = device::inputs()?.into_iter().filter(|d| !d.is_virtual());
    Ok(Response::Inputs {
        inputs: real.map(|d| (d.id, format!("{} ({})", d.name, d.adapter))).collect(),
    })
}

pub fn outputs() -> io::Result<Response> {
    let _com = Com::new()?;
    let real = device::list()?.into_iter().filter(|d| !d.is_virtual());
    Ok(Response::Outputs {
        outputs: real.map(|d| (d.id, format!("{} ({})", d.name, d.adapter))).collect(),
        heads: head::names(),
    })
}

/// Endpoint id of a channel. COM must be ready on this thread.
fn endpoint(channel: u32) -> io::Result<String> {
    // For the microphone this is the end that we play into, so its volume works like that of the others.
    let mut all = NAMES.iter().chain([&(mic::NAME, presets::MIC)]);
    let name = all.find(|(_, n)| *n == channel).map(|(name, _)| *name).unwrap_or_default();
    let found = device::list()?.into_iter().find(|d| d.is_virtual() && d.name == name);
    found
        .map(|d| d.id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("channel {channel} is not there")))
}

pub struct Sound {
    dir: PathBuf,
    problem: Option<String>,
    presets: PathBuf,
    engine: Option<Engine>,
    mic: Option<Mic>,
    /// Filters in use. The same settings give the same filters, so an equaliser change does not touch surround.
    filters: Vec<(Settings, Arc<Filters>)>,
}

impl Sound {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.into(),
            problem: None,
            presets: dir.join("presets"),
            engine: None,
            mic: None,
            filters: vec![],
        }
    }

    pub fn apply(&mut self, config: &config::Sound) {
        if !config.enabled {
            return self.stop();
        }
        let mut config = config.clone();
        let mut used = vec![];
        let plans: Vec<Plan> = NAMES
            .iter()
            .map(|(name, number)| {
                let id = channel(&mut config, *number).map(|c| c.preset.clone()).unwrap_or_default();
                self.plan(name, &id, &config.head, chat_mix(config.chat_mix, *number), &mut used)
            })
            .collect();
        self.filters = used;
        let voice = self.voice(&config.mic.preset);
        match &self.mic {
            Some(m) => {
                m.set_devices(config.inputs.clone(), config.outputs.clone());
                m.set(voice);
            }
            None => self.mic = Some(Mic::start(voice, config.inputs.clone(), config.outputs.clone())),
        }
        match &self.engine {
            Some(e) => {
                e.set_outputs(config.outputs.clone());
                e.set(plans);
                e.set_master(master(&config));
            }
            None => {
                self.problem = if config.take_over {
                    self.take_over().err().map(|e| e.to_string())
                } else {
                    None
                };
                if let Some(e) = &self.problem {
                    log!("Sonar's effect is still on: {e}");
                }
                let channels = NAMES.iter().zip(plans).map(|((name, _), plan)| Channel {
                    name: name.to_string(),
                    plan,
                });
                self.engine = Some(Engine::start(channels.collect(), config.outputs.clone(), master(&config)));
            }
        }
    }

    /// A preset that cannot be read leaves the sound as it is: better plain than silent.
    fn plan(&self, name: &str, id: &str, head: &str, gain: f64, used: &mut Vec<(Settings, Arc<Filters>)>) -> Plan {
        let plain = Plan { gain, ..Plan::default() };
        if id.is_empty() {
            return plain;
        }
        let preset = match presets::load(&self.presets, id) {
            Ok(p) => p,
            Err(e) => {
                log!("{name}: preset {id}: {e}");
                return plain;
            }
        };
        let base = Settings {
            head: head.into(),
            ..Settings::default()
        };
        let filters = surround_settings(&preset, &base).and_then(|s| {
            let known = used.iter().chain(&self.filters).find(|(k, _)| *k == s).map(|(_, f)| f.clone());
            let f = known.or_else(|| Filters::new(&s).map(Arc::new));
            match &f {
                Some(f) => used.push((s, f.clone())),
                None => log!("{name}: no head called {head}"),
            }
            f
        });
        Plan::new(&preset, filters, gain)
    }

    /// What to do with the microphone. As with the other channels, plain is better than silent.
    fn voice(&self, id: &str) -> voice::Plan {
        let plain = voice::Plan {
            settings: voice::Settings::OFF,
            bands: Plan::default().bands,
            gain: 1.0,
            echo: false,
        };
        if id.is_empty() {
            return plain;
        }
        presets::load(&self.presets, id).map_or_else(
            |e| {
                log!("{}: preset {id}: {e}", mic::NAME);
                plain
            },
            |p| voice::Plan::new(&p, 1.0),
        )
    }

    pub fn mic(&self, action: MicAction) -> io::Result<()> {
        let m = self
            .mic
            .as_ref()
            .ok_or_else(|| io::Error::other("the sound does not go through RustySteel"))?;
        match action {
            MicAction::Record => m.test(Test::Recording),
            MicAction::Play => m.test(Test::Playing),
            MicAction::Stop => m.test(Test::Idle),
            MicAction::Listen => m.listen(true),
            MicAction::Deafen => m.listen(false),
        }
        Ok(())
    }

    pub fn stop(&mut self) {
        self.engine = None;
        self.mic = None;
        self.filters.clear();
        self.problem = None;
        if takeover::taken(&self.dir) {
            match Com::new().map_err(io::Error::from).and_then(|_com| takeover::give_back(&self.dir)) {
                Ok(n) => log!("Sonar's effect is back on {n} channels"),
                Err(e) => log!("Sonar's effect did not come back: {e}"),
            }
        }
    }

    fn take_over(&self) -> io::Result<()> {
        let _com = Com::new()?;
        let n = takeover::take(&self.dir)?;
        log!("took Sonar's effect off {n} channels");
        Ok(())
    }

    pub fn set_master(&self, config: &config::Sound) {
        if let Some(e) = &self.engine {
            e.set_master(master(config));
        }
    }

    pub fn set_volume(&self, channel: u32, volume: f32) -> io::Result<()> {
        let _com = Com::new()?;
        Ok(device::set_volume(&endpoint(channel)?, volume)?)
    }

    /// Volume and mute of a channel, as on its slider
    pub fn volume(&self, channel: u32) -> io::Result<(f32, bool)> {
        let _com = Com::new()?;
        let (volume, _, muted) = device::volume(&endpoint(channel)?)?;
        Ok((volume, muted))
    }

    pub fn set_mute(&self, channel: u32, muted: bool) -> io::Result<()> {
        let _com = Com::new()?;
        Ok(device::set_mute(&endpoint(channel)?, muted)?)
    }

    pub fn mixer(&self, config: &config::Sound) -> io::Result<Response> {
        let _com = Com::new()?;
        let peaks = self.engine.as_ref().map(Engine::peaks).unwrap_or_default();
        let peak = |i: usize| peaks.get(i).copied().unwrap_or_default();
        let all = device::list()?;
        let mut strips = vec![Strip {
            channel: 0,
            volume: config.master,
            muted: config.master_muted,
            peak: peak(0),
        }];
        for (i, (name, channel)) in NAMES.iter().chain([&(mic::NAME, presets::MIC)]).enumerate() {
            let Some(d) = all.iter().find(|d| d.is_virtual() && d.name == *name) else {
                continue;
            };
            let (volume, _, muted) = device::volume(&d.id)?;
            strips.push(Strip {
                channel: *channel,
                volume,
                muted,
                // While Sonar does the work, Windows' own meter still shows what comes in.
                peak: if let Some(m) = self.mic.as_ref().filter(|_| *channel == presets::MIC) {
                    m.peak()
                } else if self.engine.is_some() {
                    peak(i + 1)
                } else {
                    device::peak(&d.id).unwrap_or_default()
                },
            });
        }
        Ok(Response::Mixer { strips })
    }

    pub fn presets(&self, channel: u32) -> io::Result<Response> {
        let entry = |(id, s): (String, presets::Stored)| PresetEntry {
            id,
            name: s.name,
            favourite: s.favourite,
            built_in: s.built_in,
            changed: s.original.is_some(),
            // Tenths of a dB are plenty for a small picture.
            curve: curve(&s.data, SMALL_CURVE)
                .unwrap_or_default()
                .iter()
                .map(|g| (g * 10.0).round() as f32 / 10.0)
                .collect(),
        };
        Ok(Response::Presets {
            presets: presets::list(&self.presets, channel)?.into_iter().map(entry).collect(),
        })
    }

    pub fn preset(&self, id: &str) -> io::Result<Response> {
        let stored = presets::read(&self.presets, id)?;
        Ok(Response::Preset {
            curve: curve(&stored.data, CURVE)?,
            changed: stored.original.is_some(),
            data: stored.data,
        })
    }

    pub fn name(&self, id: &str) -> String {
        presets::read(&self.presets, id).map(|s| s.name).unwrap_or_default()
    }

    pub fn save_preset(&self, id: &str, data: serde_json::Value) -> io::Result<()> {
        presets::save(&self.presets, id, data)
    }

    pub fn edit(&self, id: &str, name: Option<String>, favourite: Option<bool>) -> io::Result<()> {
        presets::edit(&self.presets, id, name, favourite)
    }

    pub fn copy(&self, id: &str, name: &str) -> io::Result<Response> {
        Ok(Response::Copied {
            id: presets::copy(&self.presets, id, name)?,
        })
    }

    pub fn delete(&self, id: &str) -> io::Result<()> {
        presets::delete(&self.presets, id)
    }

    pub fn reset_preset(&self, id: &str) -> io::Result<()> {
        presets::reset(&self.presets, id)
    }

    pub fn status(&self) -> Option<ipc::Sound> {
        self.engine.as_ref().map(|e| {
            let s = e.stats();
            let mic = self.mic.as_ref().map(|m| {
                let s = m.stats();
                ipc::Mic {
                    input: s.input,
                    problem: s.problem,
                    recording: s.test == Test::Recording,
                    playing: s.test == Test::Playing,
                    listening: m.listening(),
                    recorded: s.recorded,
                }
            });
            ipc::Sound {
                mic: mic.unwrap_or_default(),
                output: s.output,
                underruns: s.underruns,
                problem: self.problem.clone(),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_mix_only_turns_down() {
        let both = |m| (chat_mix(m, presets::GAME), chat_mix(m, presets::CHAT), chat_mix(m, presets::MEDIA));
        assert_eq!(both(0.0), (1.0, 1.0, 1.0));
        assert_eq!(both(1.0), (0.0, 1.0, 1.0));
        assert_eq!(both(-1.0), (1.0, 0.0, 1.0));
        assert!((0.2..0.4).contains(&both(0.5).0));
    }
}
