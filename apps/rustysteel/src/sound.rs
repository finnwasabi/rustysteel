//! Turns the sound settings into plans for the engine.
use rustysteel_audio::{
    device::{self, Com},
    engine::{Channel, Engine},
    presets, takeover,
};
use rustysteel_common::{
    config,
    ipc::{self, PresetEntry, Response, Strip, CURVE},
    log,
};
use rustysteel_dsp::{
    chain::{surround_settings, Plan},
    db, eq, head,
    surround::{Filters, Settings},
};
use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Endpoint names and channel numbers, in the order the engine gets them.
const NAMES: [(&str, u32); 4] = [
    ("SteelSeries Sonar - Gaming", presets::GAME),
    ("SteelSeries Sonar - Chat", presets::CHAT),
    ("SteelSeries Sonar - Media", presets::MEDIA),
    ("SteelSeries Sonar - Aux", presets::AUX),
];

pub fn channel(s: &mut config::Sound, number: u32) -> Option<&mut config::Channel> {
    match number {
        presets::GAME => Some(&mut s.game),
        presets::CHAT => Some(&mut s.chat),
        presets::MEDIA => Some(&mut s.media),
        presets::AUX => Some(&mut s.aux),
        _ => None,
    }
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
    let name = NAMES.iter().find(|(_, n)| *n == channel).map(|(name, _)| *name).unwrap_or_default();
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
                self.plan(name, &id, &config.head, &mut used)
            })
            .collect();
        self.filters = used;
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
    fn plan(&self, name: &str, id: &str, head: &str, used: &mut Vec<(Settings, Arc<Filters>)>) -> Plan {
        if id.is_empty() {
            return Plan::default();
        }
        let preset = match presets::load(&self.presets, id) {
            Ok(p) => p,
            Err(e) => {
                log!("{name}: preset {id}: {e}");
                return Plan::default();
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
        Plan::new(&preset, filters, 1.0)
    }

    pub fn stop(&mut self) {
        self.engine = None;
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
        for (i, (name, channel)) in NAMES.iter().enumerate() {
            let Some(d) = all.iter().find(|d| d.is_virtual() && d.name == *name) else {
                continue;
            };
            let (volume, _, muted) = device::volume(&d.id)?;
            strips.push(Strip {
                channel: *channel,
                volume,
                muted,
                peak: peak(i + 1),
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
        };
        Ok(Response::Presets {
            presets: presets::list(&self.presets, channel)?.into_iter().map(entry).collect(),
        })
    }

    pub fn preset(&self, id: &str) -> io::Result<Response> {
        let stored = presets::read(&self.presets, id)?;
        let bands = Plan::new(&serde_json::from_value(stored.data.clone())?, None, 1.0).bands;
        let at = |i: usize| 20.0 * 1000f64.powf(i as f64 / (CURVE - 1) as f64);
        Ok(Response::Preset {
            data: stored.data,
            changed: stored.original.is_some(),
            curve: (0..CURVE).map(|i| eq::response(&bands, at(i), 48_000.0)).collect(),
        })
    }

    pub fn save_preset(&self, id: &str, data: serde_json::Value) -> io::Result<()> {
        presets::save(&self.presets, id, data)
    }

    pub fn reset_preset(&self, id: &str) -> io::Result<()> {
        presets::reset(&self.presets, id)
    }

    pub fn status(&self) -> Option<ipc::Sound> {
        self.engine.as_ref().map(|e| {
            let s = e.stats();
            ipc::Sound {
                output: s.output,
                underruns: s.underruns,
                problem: self.problem.clone(),
            }
        })
    }
}
