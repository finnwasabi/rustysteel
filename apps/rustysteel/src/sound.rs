//! Turns the sound settings into plans for the engine.
use rustysteel_audio::{
    engine::{Channel, Engine},
    presets,
};
use rustysteel_common::{config, ipc, log};
use rustysteel_dsp::{
    chain::{surround_settings, Plan},
    surround::{Filters, Settings},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// Endpoint names, in the order of `ipc::Sound::peaks`.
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

pub struct Sound {
    presets: PathBuf,
    engine: Option<Engine>,
    /// Filters in use. The same settings give the same filters, so an equaliser change does not touch surround.
    filters: Vec<(Settings, Arc<Filters>)>,
}

impl Sound {
    pub fn new(dir: &Path) -> Self {
        Self {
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
                e.set_outputs(config.outputs);
                e.set(plans);
            }
            None => {
                let channels = NAMES.iter().zip(plans).map(|((name, _), plan)| Channel {
                    name: name.to_string(),
                    plan,
                });
                self.engine = Some(Engine::start(channels.collect(), config.outputs));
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
    }

    pub fn status(&self) -> Option<ipc::Sound> {
        self.engine.as_ref().map(|e| {
            let s = e.stats();
            ipc::Sound {
                output: s.output,
                underruns: s.underruns,
                peaks: s.peaks,
            }
        })
    }
}
