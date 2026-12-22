//! User configuration, stored as TOML in the app's config directory.

use std::fs;
use std::io;
use std::path::Path;

use faderust_engine::{DuckSettings, FxSettings};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputEntry {
    pub label: String,
    /// Device id or part of its name.
    pub device: String,
    #[serde(default)]
    pub fx: Fx,
    /// Lowers this input while another one is loud.
    #[serde(default)]
    pub duck: Duck,
    /// Silences the input everywhere without touching its routing.
    #[serde(default)]
    pub muted: bool,
}

/// Input effects, see [`faderust_engine::FxSettings`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Fx {
    /// RNNoise noise suppression (48 kHz devices only).
    pub denoise: bool,
    /// Share of the noise suppression, 0…1 (1 = fully).
    pub denoise_amount: f32,
    /// High-pass corner in Hz, 0 = off.
    pub low_cut_hz: f32,
    pub low_db: f32,
    pub mid_db: f32,
    pub high_db: f32,
    pub gate: bool,
    pub gate_db: f32,
    pub echo: bool,
    pub echo_ms: f32,
    pub echo_feedback: f32,
    pub echo_mix: f32,
}

impl Default for Fx {
    fn default() -> Self {
        FxSettings::default().into()
    }
}

impl From<FxSettings> for Fx {
    fn from(s: FxSettings) -> Self {
        Self {
            denoise: s.denoise,
            denoise_amount: s.denoise_amount,
            low_cut_hz: s.low_cut_hz,
            low_db: s.low_db,
            mid_db: s.mid_db,
            high_db: s.high_db,
            gate: s.gate,
            gate_db: s.gate_db,
            echo: s.echo,
            echo_ms: s.echo_ms,
            echo_feedback: s.echo_feedback,
            echo_mix: s.echo_mix,
        }
    }
}

impl From<Fx> for FxSettings {
    fn from(f: Fx) -> Self {
        Self {
            denoise: f.denoise,
            denoise_amount: f.denoise_amount,
            low_cut_hz: f.low_cut_hz,
            low_db: f.low_db,
            mid_db: f.mid_db,
            high_db: f.high_db,
            gate: f.gate,
            gate_db: f.gate_db,
            echo: f.echo,
            echo_ms: f.echo_ms,
            echo_feedback: f.echo_feedback,
            echo_mix: f.echo_mix,
        }
    }
}

/// Ducking, see [`faderust_engine::DuckSettings`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Duck {
    /// Index of the input that lowers this one; none = off.
    pub trigger: Option<usize>,
    pub threshold_db: f32,
    pub amount_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
}

impl Default for Duck {
    fn default() -> Self {
        DuckSettings::default().into()
    }
}

impl From<DuckSettings> for Duck {
    fn from(s: DuckSettings) -> Self {
        Self {
            trigger: s.trigger,
            threshold_db: s.threshold_db,
            amount_db: s.amount_db,
            attack_ms: s.attack_ms,
            release_ms: s.release_ms,
        }
    }
}

impl From<Duck> for DuckSettings {
    fn from(d: Duck) -> Self {
        Self {
            trigger: d.trigger,
            threshold_db: d.threshold_db,
            amount_db: d.amount_db,
            attack_ms: d.attack_ms,
            release_ms: d.release_ms,
        }
    }
}

/// A named set of fader positions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preset {
    pub name: String,
    /// `gains[input][output]`, like [`Config::gains`].
    pub gains: Vec<Vec<Gain>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputEntry {
    pub label: String,
    /// Device id or part of its name.
    pub device: String,
    #[serde(default = "default_buffer_ms")]
    pub buffer_ms: u32,
    /// Master fader of the whole output.
    #[serde(default)]
    pub master: Gain,
    /// Seconds of silence before a Bluetooth output is released for
    /// multipoint; 0 keeps it open.
    #[serde(default = "default_release_secs", alias = "releaseAfterS")]
    pub release_secs: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Channel {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Gain {
    pub db: f32,
    pub muted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<Channel>,
}

impl Default for Gain {
    fn default() -> Self {
        Self {
            db: 0.0,
            muted: false,
            channel: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    #[serde(default)]
    pub inputs: Vec<InputEntry>,
    #[serde(default)]
    pub outputs: Vec<OutputEntry>,
    /// `gains[input][output]`.
    #[serde(default)]
    pub gains: Vec<Vec<Gain>>,
    #[serde(default)]
    pub presets: Vec<Preset>,
    /// Runs Faderust's own USB cable, see [`crate::cable`].
    #[serde(default)]
    pub usb_cable: bool,
    /// How many USB cables it offers (1 to 4; 0 counts as 1).
    #[serde(default)]
    pub usb_cables: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soundlane_cable_mask: Option<u8>,
    /// Sounds of the soundboard, see [`faderust_engine::soundboard`].
    #[serde(default)]
    pub sounds: Vec<Sound>,
}

/// One button of the soundboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sound {
    pub name: String,
    /// Path of the WAV or MP3 file.
    pub path: String,
}

/// Resizes `gains` to `inputs` × `outputs` (new pairs at 0 dB) and clamps.
fn fit_gains(gains: &mut Vec<Vec<Gain>>, inputs: usize, outputs: usize) {
    gains.resize_with(inputs, Vec::new);
    for row in gains {
        row.resize_with(outputs, Gain::default);
        for g in row {
            if !g.db.is_finite() {
                g.db = -120.0;
            }
            g.db = g.db.clamp(-120.0, 24.0);
        }
    }
}

fn default_buffer_ms() -> u32 {
    60
}

fn default_release_secs() -> u32 {
    30
}

/// Buffers below this underrun constantly; above it latency gets silly.
pub const BUFFER_RANGE: std::ops::RangeInclusive<u32> = 10..=500;

impl Config {
    /// Sizes the gain matrices to the device lists and clamps values.
    pub fn normalized(mut self) -> Self {
        let (inputs, outputs) = (self.inputs.len(), self.outputs.len());
        fit_gains(&mut self.gains, inputs, outputs);
        for p in &mut self.presets {
            fit_gains(&mut p.gains, inputs, outputs);
        }
        let n = self.inputs.len();
        for (index, i) in self.inputs.iter_mut().enumerate() {
            i.fx = FxSettings::from(i.fx).sanitized().into();
            i.duck = DuckSettings::from(i.duck).sanitized().into();
            // A trigger that no longer exists, or the input itself, is off.
            i.duck.trigger = i.duck.trigger.filter(|t| *t < n && *t != index);
        }
        for o in &mut self.outputs {
            o.buffer_ms = o
                .buffer_ms
                .clamp(*BUFFER_RANGE.start(), *BUFFER_RANGE.end());
            o.release_secs = o.release_secs.min(3600);
        }
        self
    }

    /// Fixes the ducking triggers after input `removed` was taken out.
    pub fn duck_after_remove(&mut self, removed: usize) {
        for i in &mut self.inputs {
            i.duck.trigger = match i.duck.trigger {
                Some(t) if t == removed => None,
                Some(t) if t > removed => Some(t - 1),
                t => t,
            };
        }
    }

    /// Fixes the ducking triggers after inputs `a` and `b` swapped places.
    pub fn duck_after_swap(&mut self, a: usize, b: usize) {
        for i in &mut self.inputs {
            i.duck.trigger = match i.duck.trigger {
                Some(t) if t == a => Some(b),
                Some(t) if t == b => Some(a),
                t => t,
            };
        }
    }

    /// Stores the current faders as preset `name`, replacing one of that name.
    pub fn save_preset(&mut self, name: &str) {
        let preset = Preset {
            name: name.to_string(),
            gains: self.gains.clone(),
        };
        match self.presets.iter_mut().find(|p| p.name == name) {
            Some(p) => *p = preset,
            None => self.presets.push(preset),
        }
    }

    /// Sets the faders from preset `name`. False if there is none.
    pub fn load_preset(&mut self, name: &str) -> bool {
        let Some(p) = self.presets.iter().find(|p| p.name == name) else {
            return false;
        };
        self.gains = p.gains.clone();
        fit_gains(&mut self.gains, self.inputs.len(), self.outputs.len());
        true
    }

    /// Adds a finished preset (from an import), replacing one of that name.
    pub fn put_preset(&mut self, preset: Preset) {
        match self.presets.iter_mut().find(|p| p.name == preset.name) {
            Some(p) => *p = preset,
            None => self.presets.push(preset),
        }
    }

    pub fn delete_preset(&mut self, name: &str) {
        self.presets.retain(|p| p.name != name);
    }

    pub fn load(path: &Path) -> io::Result<Option<Self>> {
        match fs::read_to_string(path) {
            Ok(text) => toml::from_str::<Config>(&text)
                .map(|c| Some(c.normalized()))
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Writes atomically, so a crash never leaves half a file.
    /// Vor dem Überschreiben wird die vorhandene Config neben der Originaldatei
    /// als `config.toml.bak` gesichert (Issue #91), damit ein Konfigurations-
    /// Bruch rückgängig gemacht werden kann.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(io::Error::other)?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, text)?;
        // Bestehende Config vor dem Überschreiben sichern.
        if path.exists() {
            let bak = path.with_extension("toml.bak");
            fs::copy(path, &bak)?;
        }
        fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Config {
        Config {
            inputs: vec![InputEntry {
                label: "Mikro".into(),
                device: "USB".into(),
                fx: Fx::default(),
                duck: Duck::default(),
                muted: false,
            }],
            outputs: vec![
                OutputEntry {
                    label: "PS5".into(),
                    device: "USB Sound".into(),
                    buffer_ms: 30,
                    master: Default::default(),
                    release_secs: 30,
                },
                OutputEntry {
                    label: "Kopfhörer".into(),
                    device: "Buds".into(),
                    buffer_ms: 80,
                    master: Default::default(),
                    release_secs: 30,
                },
            ],
            gains: vec![],
            presets: vec![],
            usb_cable: false,
            usb_cables: 1,
            soundlane_cable_mask: None,
            sounds: Vec::new(),
        }
        .normalized()
    }

    #[test]
    fn normalizes_gain_matrix() {
        let mut c = sample();
        assert_eq!(c.gains, vec![vec![Gain::default(); 2]]);
        c.gains[0][1].db = f32::NAN;
        c.outputs[0].buffer_ms = 1;
        c.inputs.push(c.inputs[0].clone());
        let c = c.normalized();
        assert_eq!(c.gains.len(), 2);
        assert_eq!(c.gains[0][1].db, -120.0);
        assert_eq!(c.outputs[0].buffer_ms, 10);
    }

    #[test]
    fn round_trips_through_toml() {
        let dir = std::env::temp_dir().join(format!("faderust-test-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut c = sample();
        c.gains[0][0] = Gain {
            db: -6.5,
            muted: true,
            channel: None,
        };
        c.inputs[0].fx.gate = true;
        c.inputs[0].fx.low_cut_hz = 80.0;
        c.save_preset("Abend");
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), Some(c));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn save_creates_backup_of_previous_config() {
        let dir = std::env::temp_dir().join(format!("faderust-test-bak-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut c = sample();
        c.save(&path).unwrap();
        // Erste Speicherung: noch nichts zu sichern, also kein Backup.
        assert!(!path.with_extension("toml.bak").exists());

        c.gains[0][0] = Gain {
            db: -6.5,
            muted: true,
            channel: None,
        };
        c.save(&path).unwrap();
        // Zweite Speicherung: altes config.toml muss als .bak daneben liegen.
        let bak = path.with_extension("toml.bak");
        assert!(bak.exists());
        let back: Config = Config::load(&bak).unwrap().unwrap();
        assert_eq!(back.gains[0][0], Gain::default());
        // Aktuelle Datei hat den neuen Wert.
        let current = Config::load(&path).unwrap().unwrap();
        assert_eq!(current.gains[0][0].db, -6.5);
        assert!(current.gains[0][0].muted);

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_program_keeps_its_fader_routing_and_effects_while_closed() {
        // A program is an input like any other: its strip lives in the file,
        // so a restarted Discord comes back with what it had.
        let dir = std::env::temp_dir().join(format!("faderust-test3-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut c = sample();
        c.inputs.push(InputEntry {
            label: "Discord".into(),
            device: "app:discord.exe".into(),
            fx: Fx {
                denoise: true,
                ..Fx::default()
            },
            duck: Duck::default(),
            muted: true,
        });
        let c = c.normalized();
        let row = c.inputs.len() - 1;
        let mut c = c;
        c.gains[row][0] = Gain {
            db: -9.0,
            muted: false,
            channel: None,
        };
        c.gains[row][1] = Gain {
            db: 0.0,
            muted: true,
            channel: None,
        };
        c.save(&path).unwrap();

        let back = Config::load(&path).unwrap().unwrap();
        assert_eq!(back.inputs[row].device, "app:discord.exe");
        assert!(back.inputs[row].muted && back.inputs[row].fx.denoise);
        assert_eq!(back.gains[row][0].db, -9.0);
        assert!(back.gains[row][1].muted);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_file_is_none_and_garbage_is_error() {
        let dir = std::env::temp_dir().join(format!("faderust-test2-{}", std::process::id()));
        let path = dir.join("config.toml");
        assert_eq!(Config::load(&path).unwrap(), None);
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, "inputs = 5").unwrap();
        assert!(Config::load(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn presets_save_load_and_follow_device_lists() {
        let mut c = sample();
        c.gains[0][1].db = -10.0;
        c.save_preset("Zocken");
        c.gains[0][1].db = 0.0;
        c.save_preset("Zocken");
        assert_eq!(c.presets.len(), 1);
        c.gains[0][1].db = 3.0;
        assert!(c.load_preset("Zocken"));
        assert_eq!(c.gains[0][1].db, 0.0);
        assert!(!c.load_preset("Nix"));

        // A new output gets 0 dB in the preset too.
        c.outputs.push(c.outputs[0].clone());
        let mut c = c.normalized();
        assert_eq!(c.presets[0].gains[0].len(), 3);
        c.delete_preset("Zocken");
        assert!(c.presets.is_empty());
    }

    #[test]
    fn fills_defaults() {
        let c: Config = toml::from_str("[[outputs]]\nlabel = \"A\"\ndevice = \"x\"\n").unwrap();
        assert_eq!(c.outputs[0].buffer_ms, 60);
        assert_eq!(c.outputs[0].release_secs, 30);
        assert_eq!(c.outputs[0].master, Gain::default());
        assert!(c.inputs.is_empty());
        let c: Config =
            toml::from_str("[[inputs]]\nlabel = \"A\"\ndevice = \"x\"\n[inputs.fx]\ngate = true\n")
                .unwrap();
        assert!(c.inputs[0].fx.gate);
        assert_eq!(c.inputs[0].fx.gate_db, -45.0);
        // Files from before the noise suppression have none.
        assert!(!c.inputs[0].fx.denoise);
        // 0.3.8 had a per-output setting; old files still load.
        let c: Config =
            toml::from_str("[[outputs]]\nlabel = \"A\"\ndevice = \"x\"\nreleaseAfterS = 45\n")
                .unwrap();
        assert_eq!(c.outputs[0].device, "x");
        assert_eq!(c.outputs[0].release_secs, 45);
    }

    #[test]
    fn duck_survives_save_and_drops_dead_triggers() {
        let mut c = sample();
        c.inputs.push(c.inputs[0].clone());
        c.inputs.push(c.inputs[0].clone());
        c.inputs[0].duck.trigger = Some(1);
        c.inputs[1].duck.trigger = Some(1); // itself
        c.inputs[2].duck.trigger = Some(7); // gone
        let c = c.normalized();
        assert_eq!(c.inputs[0].duck.trigger, Some(1));
        assert_eq!(c.inputs[1].duck.trigger, None);
        assert_eq!(c.inputs[2].duck.trigger, None);
        let text = toml::to_string_pretty(&c).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.inputs[0].duck, c.inputs[0].duck);
    }

    #[test]
    fn duck_follows_removed_and_swapped_inputs() {
        let mut c = sample();
        for _ in 0..2 {
            c.inputs.push(c.inputs[0].clone());
        }
        c.inputs[0].duck.trigger = Some(2);
        c.inputs[1].duck.trigger = Some(1);
        c.duck_after_swap(1, 2);
        assert_eq!(c.inputs[0].duck.trigger, Some(1));
        assert_eq!(c.inputs[1].duck.trigger, Some(2));
        c.duck_after_remove(1);
        assert_eq!(c.inputs[0].duck.trigger, None);
        assert_eq!(c.inputs[1].duck.trigger, Some(1));
    }
}
