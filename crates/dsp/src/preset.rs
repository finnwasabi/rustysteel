//! Sonar's preset format, read as it is, so existing presets and exported files keep working. Unknown fields are ignored.
use crate::eq::{Band, BANDS};
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Amount {
    pub enabled: bool,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Equalizer {
    pub enabled: bool,
    filter1: Band,
    filter2: Band,
    filter3: Band,
    filter4: Band,
    filter5: Band,
    filter6: Band,
    filter7: Band,
    filter8: Band,
    filter9: Band,
    filter10: Band,
}

impl Equalizer {
    pub fn bands(&self) -> [Band; BANDS] {
        [
            self.filter1,
            self.filter2,
            self.filter3,
            self.filter4,
            self.filter5,
            self.filter6,
            self.filter7,
            self.filter8,
            self.filter9,
            self.filter10,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartVolume {
    pub enabled: bool,
    pub volume_level: f64,
    pub loudness: String,
}

/// Position in degrees, positive to the left. Gain in dB.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Speaker {
    pub position: f64,
    pub gain: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Speakers {
    pub front_left: Speaker,
    pub front_right: Speaker,
    pub center: Speaker,
    pub sub_woofer: Speaker,
    pub rear_left: Speaker,
    pub rear_right: Speaker,
    pub side_left: Speaker,
    pub side_right: Speaker,
}

/// Game, Chat, Media and Aux channels.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listening {
    pub bass_boost_state: Amount,
    pub treble_boost_state: Amount,
    pub voice_clarity_state: Amount,
    pub smart_volume: SmartVolume,
    pub general_gain: f64,
    #[serde(rename = "parametricEQ")]
    pub equalizer: Equalizer,
    pub virtual_surround_state: bool,
    pub virtual_surround_channels: Speakers,
    #[serde(rename = "reverbGainDB")]
    pub reverb_gain: f64,
    pub form_factor: String,
    pub global_enable_state: bool,
}

/// Microphone, and what Sonar does to incoming chat.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Voice {
    pub noise_reduction_state: Amount,
    pub impact_noise_reduction_state: Amount,
    pub noise_canceling_state: Amount,
    pub noise_gate_state: Amount,
    pub automatic_noise_gate_state: Amount,
    pub volume_stabilizer_state: Amount,
    pub acoustic_echo_canceling_state: bool,
    #[serde(rename = "parametricEQ")]
    pub equalizer: Equalizer,
    pub global_enable_state: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Preset {
    Listening(Box<Listening>),
    Voice(Box<Voice>),
}

impl Preset {
    pub fn equalizer(&self) -> &Equalizer {
        match self {
            Self::Listening(p) => &p.equalizer,
            Self::Voice(p) => &p.equalizer,
        }
    }
}
