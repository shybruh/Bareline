//! The mixer as the UI saves it, and the flat copy the audio thread uses.

use crate::dsp::eq::{Band, BandKind, MAX_BANDS};
use crate::dsp::Fx;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const CHANNELS: usize = 4;
pub const MIC: usize = 3;
/// Built-in effects.
pub const FX: usize = 11;
/// Plugins per channel.
pub const VSTS: usize = 8;
pub const EFFECTS: usize = FX + VSTS;
pub const PARAMS: usize = 7;

pub const DEFAULT_DEVICE: &str = "default";
pub const TO_MAIN: &str = "main";
pub const NONE: &str = "none";

/// Order matches `Fx as usize`.
const FX_IDS: [&str; FX] =
    ["denoise", "gate", "eq", "comp", "deess", "level", "limiter", "saturation", "reverb", "pitch", "preamp"];
const VST: &str = "vst";

const PARAM_IDS: [&[&str]; FX] = [
    &["amount"],
    &["threshold", "range", "attack", "hold", "release"],
    &[],
    &["threshold", "ratio", "knee", "attack", "release", "makeup", "lows"],
    &["freq", "threshold", "range"],
    &["target", "boost", "speed"],
    &["ceiling", "release"],
    &["drive", "tone", "mix"],
    &["size", "decay", "mix"],
    &["pitch", "formant"],
    &["drive", "gain"],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChannelId {
    Game,
    Chat,
    Media,
    Mic,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plugin {
    #[serde(rename = "type")]
    pub kind: String,
    pub on: bool,
    pub values: HashMap<String, f32>,
    /// Only for plugins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vst: Option<Vst>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vst {
    /// Made up by the UI. The plugin's own settings are saved under it.
    pub key: String,
    pub path: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UiBand {
    pub id: u32,
    #[serde(rename = "type")]
    pub kind: BandKind,
    pub freq: f32,
    pub gain: f32,
    pub q: f32,
    pub on: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Channel {
    pub id: ChannelId,
    pub name: String,
    pub volume: f32,
    pub muted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    pub output: String,
    pub chain: Vec<Plugin>,
    pub preset: String,
    pub bands: Vec<UiBand>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Main {
    pub volume: f32,
    pub muted: bool,
    pub output: String,
}

/// An app the user has put on a channel.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Assigned {
    /// File name of the program, lower case.
    pub id: String,
    pub name: String,
    pub channel: ChannelId,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct State {
    pub channels: Vec<Channel>,
    pub main: Main,
    #[serde(default)]
    pub solo: Option<ChannelId>,
    #[serde(default)]
    pub listening: bool,
    #[serde(default)]
    pub apps: Vec<Assigned>,
    /// Apps that have been sorted once. Where they are now is up to the user.
    #[serde(default)]
    pub sorted: Vec<String>,
}

/// Effects to run on one channel. `Copy`, so sending it never allocates.
#[derive(Clone, Copy)]
pub struct Chain {
    /// Built-in effects by number, then places in `vst`.
    pub order: [u8; EFFECTS],
    pub len: usize,
    pub on: [bool; EFFECTS],
    /// Slots from `vst::plug_in`, or 0.
    pub vst: [u8; VSTS],
    pub params: [[f32; PARAMS]; FX],
    pub bands: [Band; MAX_BANDS],
}

#[derive(Clone, Copy)]
pub struct Strip {
    pub gain: f32,
    pub to_main: bool,
    /// Windows plays these apps itself; we only listen in.
    pub direct: bool,
    pub chain: Chain,
}

#[derive(Clone, Copy)]
pub struct Settings {
    pub strips: [Strip; CHANNELS],
    pub main_gain: f32,
}

/// Fader position (0 to 100) to gain. Squared, so halfway sounds like about half.
pub fn fader(volume: f32) -> f32 {
    let v = finite(volume, 0.0).clamp(0.0, 100.0) / 100.0;
    v * v
}

fn finite(v: f32, or: f32) -> f32 {
    if v.is_finite() { v } else { or }
}

impl Default for Chain {
    fn default() -> Self {
        Self {
            order: [0; EFFECTS],
            len: 0,
            on: [false; EFFECTS],
            vst: [0; VSTS],
            params: [[0.0; PARAMS]; FX],
            bands: [Band::OFF; MAX_BANDS],
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self { strips: [Strip { gain: 0.0, to_main: false, direct: false, chain: Chain::default() }; CHANNELS], main_gain: 0.0 }
    }
}

impl Chain {
    /// `slot` says where a plugin is, given its key.
    pub fn new(plugins: &[Plugin], bands: &[UiBand], slot: impl Fn(&str) -> u8) -> Self {
        let mut c = Chain::default();
        let mut vsts = 0;
        for p in plugins {
            if let Some(v) = p.vst.as_ref().filter(|_| p.kind == VST) {
                if vsts < VSTS {
                    c.order[c.len] = (FX + vsts) as u8;
                    c.len += 1;
                    c.on[FX + vsts] = p.on;
                    c.vst[vsts] = slot(&v.key);
                    vsts += 1;
                }
                continue;
            }
            let Some(fx) = FX_IDS.iter().position(|id| *id == p.kind) else { continue };
            // Each effect exists once per channel.
            if c.order[..c.len].contains(&(fx as u8)) {
                continue;
            }
            c.order[c.len] = fx as u8;
            c.len += 1;
            c.on[fx] = p.on;
            for (slot, id) in c.params[fx].iter_mut().zip(PARAM_IDS[fx]) {
                *slot = finite(p.values.get(*id).copied().unwrap_or(0.0), 0.0);
            }
        }
        for (slot, b) in c.bands.iter_mut().zip(bands) {
            *slot = Band {
                kind: b.kind,
                freq: finite(b.freq, 1000.0).clamp(20.0, 20_000.0),
                gain: finite(b.gain, 0.0).clamp(-24.0, 24.0),
                q: finite(b.q, 0.71).clamp(0.1, 18.0),
                on: b.on,
            };
        }
        c
    }
}

impl Chain {
    /// Is there a plugin in here that is loaded and switched on?
    pub fn uses_vst(&self) -> bool {
        (0..VSTS).any(|i| self.vst[i] != 0 && self.on[FX + i])
    }

    /// Does this change the sound at all? A flat EQ doesn't.
    pub fn changes_sound(&self) -> bool {
        let built_in = self.order[..self.len].iter().any(|&fx| {
            let fx = fx as usize;
            fx < FX && self.on[fx] && (fx != Fx::Eq as usize || self.bands.iter().any(Band::changes_sound))
        });
        built_in || self.uses_vst()
    }
}

impl State {
    pub fn channel(&self, id: ChannelId) -> Option<&Channel> {
        self.channels.iter().find(|c| c.id == id)
    }

    pub fn settings(&self, slot: impl Fn(&str) -> u8) -> Settings {
        let mut s = Settings { main_gain: if self.main.muted { 0.0 } else { fader(self.main.volume) }, ..Default::default() };
        for c in &self.channels {
            let mic = c.id == ChannelId::Mic;
            let soloed_out = !mic && self.solo.is_some_and(|id| id != c.id);
            s.strips[c.id as usize] = Strip {
                gain: if c.muted || soloed_out { 0.0 } else { fader(c.volume) },
                to_main: if mic { self.listening } else { c.output == TO_MAIN },
                direct: false,
                chain: Chain::new(&c.chain, &c.bands, &slot),
            };
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_eq_changes_nothing() {
        let plugin = |kind: &str, on| Plugin { kind: kind.into(), on, values: HashMap::new(), vst: None };
        let band = |kind, gain, on| UiBand { id: 1, kind, freq: 1000.0, gain, q: 1.0, on };
        let changes = |p: Plugin, b: UiBand| Chain::new(&[p], &[b], |_| 0).changes_sound();
        let flat = || band(BandKind::Peak, 0.0, true);
        assert!(!changes(plugin("eq", true), flat()));
        assert!(changes(plugin("eq", true), band(BandKind::Lowshelf, 3.0, true)));
        assert!(changes(plugin("eq", true), band(BandKind::Lowcut, 0.0, true)));
        assert!(!changes(plugin("eq", true), band(BandKind::Lowcut, 0.0, false)));
        assert!(!changes(plugin("eq", false), band(BandKind::Peak, 3.0, true)));
        assert!(changes(plugin("comp", true), flat()));
        assert!(!changes(plugin("comp", false), flat()));
    }
}
