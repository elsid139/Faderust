//! Everything the window needs from Faderust that does not depend on the
//! window toolkit: shared state, devices, programs, Windows sound, USB cable,
//! presets and the self-test. Each front end calls these.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use faderust_engine::apps::{AppRouter, Flow, Role, SystemAudio};
use faderust_engine::backend::cpal::CpalBackend;
use faderust_engine::backend::AudioBackend;
use serde::Serialize;

use crate::audio::Command;
use crate::config::{Config, InputEntry, OutputEntry};
use crate::{audio, cable, log, remote, selftest, Host};

pub struct AppState {
    pub config: Arc<Mutex<Config>>,
    pub path: PathBuf,
    pub audio: Mutex<Sender<Command>>,
    /// The connected Stream Deck plugin, see [`remote`].
    pub streamdeck: Mutex<remote::Link>,
    /// The latest snapshot the audio thread sent to the window, for the self-test.
    pub last_state: Arc<Mutex<Option<audio::UiState>>>,
    /// Secret the Stream Deck plugin proves with, see [`remote`]; empty
    /// when the token file could not be written (remote control stays off).
    pub token: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Device {
    pub id: String,
    pub name: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Devices {
    pub inputs: Vec<Device>,
    pub outputs: Vec<Device>,
}

pub fn devices(
    list: Result<Vec<faderust_engine::backend::DeviceInfo>, impl ToString>,
) -> Result<Vec<Device>, String> {
    Ok(list
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|d| Device {
            id: d.id,
            name: d.name,
        })
        .collect())
}

// Async so it runs on a worker thread: the main thread's COM apartment
// belongs to the webview, WASAPI wants its own.
pub fn get_devices() -> Result<Devices, String> {
    let backend = CpalBackend::new();
    Ok(Devices {
        inputs: devices(backend.input_devices())?,
        outputs: devices(backend.output_devices())?,
    })
}

#[derive(Serialize, Clone, Debug)]
pub struct RenderDevice {
    pub id: String,
    pub name: String,
    pub cable: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct App {
    pub name: String,
    pub exe: String,
    pub pids: Vec<u32>,
    pub device: Option<String>,
    pub volume: f32,
    pub muted: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct Apps {
    pub supported: bool,
    pub devices: Vec<RenderDevice>,
    pub apps: Vec<App>,
}

#[cfg(windows)]
pub fn router() -> Option<Box<dyn AppRouter>> {
    Some(Box::new(faderust_engine::apps::wasapi::WasapiRouter::new()))
}

#[cfg(not(windows))]
pub fn router() -> Option<Box<dyn AppRouter>> {
    None
}

/// Programs playing audio and the playback devices they can be pointed at.
pub fn get_apps() -> Result<Apps, String> {
    let Some(router) = router() else {
        return Ok(Apps {
            supported: false,
            devices: vec![],
            apps: vec![],
        });
    };
    let devices = router.render_devices().map_err(|e| e.to_string())?;
    let apps = router.apps().map_err(|e| e.to_string())?;
    Ok(Apps {
        supported: true,
        devices: devices
            .into_iter()
            .map(|d| RenderDevice {
                cable: d.is_virtual_cable(),
                id: d.id,
                name: d.name,
            })
            .collect(),
        apps: apps
            .into_iter()
            .map(|a| App {
                name: a.name,
                exe: a.exe,
                pids: a.pids,
                device: a.device,
                volume: a.volume,
                muted: a.muted,
            })
            .collect(),
    })
}

/// Points a program at a playback device, `None` for the system default.
pub fn set_app_output(pids: Vec<u32>, device: Option<String>) -> Result<(), String> {
    let router = router().ok_or_else(|| {
        faderust_engine::lang::tr("Nur unter Windows verfügbar", "Only available on Windows")
    })?;
    router
        .set_output(&pids, device.as_deref())
        .map_err(|e| e.to_string())
}

#[derive(Serialize, PartialEq, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Endpoint {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub is_default_communications: bool,
    pub volume: f32,
    pub muted: bool,
}

#[derive(Serialize, PartialEq, Clone, Debug)]
pub struct WindowsAudio {
    pub supported: bool,
    pub playback: Vec<Endpoint>,
    pub recording: Vec<Endpoint>,
}

#[cfg(windows)]
pub fn system_audio() -> Option<Box<dyn SystemAudio>> {
    Some(Box::new(faderust_engine::apps::wasapi::WasapiRouter::new()))
}

#[cfg(not(windows))]
pub fn system_audio() -> Option<Box<dyn SystemAudio>> {
    None
}

/// The Windows default devices and device volumes.
pub fn get_windows_audio() -> Result<WindowsAudio, String> {
    windows_audio()
}

pub fn windows_audio() -> Result<WindowsAudio, String> {
    let Some(sys) = system_audio() else {
        return Ok(WindowsAudio {
            supported: false,
            playback: vec![],
            recording: vec![],
        });
    };
    let mut out = WindowsAudio {
        supported: true,
        playback: vec![],
        recording: vec![],
    };
    for e in sys.endpoints().map_err(|e| e.to_string())? {
        let list = match e.flow {
            Flow::Playback => &mut out.playback,
            Flow::Recording => &mut out.recording,
        };
        list.push(Endpoint {
            id: e.id,
            name: e.name,
            is_default: e.is_default,
            is_default_communications: e.is_default_communications,
            volume: e.volume,
            muted: e.muted,
        });
    }
    Ok(out)
}

/// Makes a device the Windows default, for everything or only for calls.
pub fn set_default_device(id: String, communications: bool) -> Result<(), String> {
    set_default(&id, communications)
}

pub fn set_default(id: &str, communications: bool) -> Result<(), String> {
    let sys = system_audio().ok_or_else(|| {
        faderust_engine::lang::tr("Nur unter Windows verfügbar", "Only available on Windows")
    })?;
    let role = if communications {
        Role::Communications
    } else {
        Role::Default
    };
    sys.set_default(id, role).map_err(|e| e.to_string())
}

/// Sets a device's Windows volume (0…1) and/or mute.
pub fn set_device_volume(
    id: String,
    volume: Option<f32>,
    muted: Option<bool>,
) -> Result<(), String> {
    let sys = system_audio().ok_or_else(|| {
        faderust_engine::lang::tr("Nur unter Windows verfügbar", "Only available on Windows")
    })?;
    sys.set_endpoint_volume(&id, volume.map(|v| v.clamp(0.0, 1.0)), muted)
        .map_err(|e| e.to_string())
}

pub fn get_usb_cable(state: &AppState) -> cable::Status {
    let configured = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .usb_cables;
    cable::status(configured)
}

static USB_CHANGE: Mutex<()> = Mutex::new(());

/// Turns Faderust's USB cable on or off and remembers the choice.
pub fn set_usb_cable(enabled: bool, state: &AppState) -> Result<(), String> {
    let _change = USB_CHANGE.lock().unwrap_or_else(|e| e.into_inner());
    let (before, count) = {
        let config = state.config.lock().unwrap_or_else(|e| e.into_inner());
        (config.usb_cable, cable::clamp_count(config.usb_cables))
    };
    if enabled {
        cable::start(count)?;
    } else {
        cable::stop();
    }
    let saved = update_config(state, |config| {
        config.usb_cable = enabled;
        Ok(())
    });
    if saved.is_err() && before != enabled {
        if before {
            let _ = cable::start(count);
        } else {
            cable::stop();
        }
    }
    saved
}

/// How many USB cables to offer; a running server restarts with the new number.
pub fn set_usb_cable_count(count: u8, state: &AppState) -> Result<(), String> {
    let _change = USB_CHANGE.lock().unwrap_or_else(|e| e.into_inner());
    let count = cable::clamp_count(count);
    let (enabled, before) = {
        let config = state.config.lock().unwrap_or_else(|e| e.into_inner());
        (config.usb_cable, cable::clamp_count(config.usb_cables))
    };
    if enabled && count != before {
        cable::stop();
        if let Err(error) = cable::start(count) {
            let _ = cable::start(before);
            return Err(error);
        }
    }
    let saved = update_config(state, |config| {
        config.usb_cables = count as u8;
        Ok(())
    });
    if saved.is_err() && enabled && count != before {
        cable::stop();
        let _ = cable::start(before);
    }
    saved
}

/// One-time setup of the USB cable: installs usbip-win2 and the attach task.
pub fn setup_usb_cable() -> Result<(), String> {
    cable::setup()
}

/// Called after the cable was set up or repaired and switched on: waits for
/// Windows to attach it, then has the engine open its devices again, since a
/// new cable has new endpoints. Without that the sound stays silent until the
/// app is restarted.
pub fn usb_cable_ready(state: &AppState) {
    cable::wait_attached(std::time::Duration::from_secs(25));
    let _ = send(state, Command::Reconfigure);
}

/// Repairs the USB cable: removes usbip-win2 and installs it again (one
/// administrator prompt), starts the cable and reopens the devices.
pub fn repair_usb_cable(state: &AppState) -> Result<(), String> {
    cable::stop();
    cable::repair()?;
    set_usb_cable(true, state)?;
    usb_cable_ready(state);
    Ok(())
}

/// Removes usbip-win2 and the attach tasks again; turns the cable off first.
pub fn remove_usb_cable(state: &AppState) -> Result<(), String> {
    cable::stop();
    {
        let mut config = state.config.lock().unwrap_or_else(|e| e.into_inner());
        config.usb_cable = false;
        config.save(&state.path).map_err(|e| e.to_string())?;
    }
    cable::remove()
}

/// Name of the plugin file in the app's resources (put there by the release).
pub const PLUGIN_FILE: &str = "com.niklas970.faderust.streamDeckPlugin";
pub const PLUGIN_VERSION_FILE: &str = "streamdeck-plugin.version";

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StreamDeckStatus {
    /// Version of the plugin shipped with this app; `None` in development builds.
    pub bundled: Option<String>,
    /// A plugin is connected right now.
    pub connected: bool,
    /// Its version; `None` for plugins that predate the hello.
    pub installed: Option<String>,
    /// The shipped plugin is newer than the connected one, or one was turned
    /// away (a plugin from before the token).
    pub update: bool,
    /// A plugin tried to connect and was turned away.
    pub refused: bool,
}

pub fn plugin_status(bundled: Option<String>, link: remote::Link) -> StreamDeckStatus {
    let connected = link.clients > 0;
    let refused = link.refused && !connected;
    let update = match (&bundled, &link.version) {
        (Some(_), _) if refused => true,
        (Some(b), Some(v)) if connected => remote::is_newer(b, v),
        _ => false,
    };
    StreamDeckStatus {
        bundled,
        connected,
        installed: link.version,
        update,
        refused,
    }
}

/// Apply an edit on the latest configuration while serializing disk writes.
pub fn edit_device_config(
    state: &AppState,
    edit: impl FnOnce(&mut Config) -> Result<(), String>,
) -> Result<(), String> {
    update_config(state, edit)?;
    send(state, Command::Reconfigure)
}

pub(crate) fn update_config(
    state: &AppState,
    edit: impl FnOnce(&mut Config) -> Result<(), String>,
) -> Result<(), String> {
    let mut current = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let mut next = current.clone();
    edit(&mut next)?;
    let next = next.normalized();
    if *current != next {
        next.save(&state.path).map_err(|e| {
            format!(
                "{}: {e}",
                faderust_engine::lang::tr("Konfiguration nicht gespeichert", "Configuration not saved")
            )
        })?;
        *current = next;
    }
    Ok(())
}

/// Replaces the configuration (after normalising) and tells the engine.
pub fn save_config(config: Config, state: &AppState) -> Result<(), String> {
    edit_device_config(state, |current| {
        *current = config;
        Ok(())
    })
}

/// Edits the presets and writes the file right away.
pub fn edit_presets(state: &AppState, f: impl FnOnce(&mut Config) -> bool) -> Result<bool, String> {
    let mut config = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let changed = f(&mut config);
    // An edit is visible to the user even when its immediate save fails.
    config.save(&state.path).map_err(|e| {
        format!(
            "{}: {e}",
            faderust_engine::lang::tr("Konfiguration nicht gespeichert", "Configuration not saved")
        )
    })?;
    Ok(changed)
}

pub fn save_preset(name: String, state: &AppState) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(faderust_engine::lang::tr(
            "Das Preset braucht einen Namen",
            "The preset needs a name",
        ));
    }
    edit_presets(state, |c| {
        c.save_preset(name);
        true
    })
    .map(drop)
}

pub fn load_preset(name: String, state: &AppState) -> Result<(), String> {
    apply_preset(state, &name)
}

pub fn apply_preset(state: &AppState, name: &str) -> Result<(), String> {
    if !edit_presets(state, |c| c.load_preset(name))? {
        return Err(format!(
            "{} {name}",
            faderust_engine::lang::tr("Preset gibt es nicht:", "Preset does not exist:")
        ));
    }
    send(state, Command::ApplyGains)
}

/// The preset as JSON text for a file, or an error if there is none.
pub fn export_preset(name: &str, state: &AppState) -> Result<String, String> {
    let config = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let preset = config
        .presets
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(|| {
            format!(
                "{} {name}",
                faderust_engine::lang::tr("Preset gibt es nicht:", "Preset does not exist:")
            )
        })?;
    serde_json::to_string_pretty(preset).map_err(|e| e.to_string())
}

/// Adds a preset from JSON text (a file made by [`export_preset`]) and
/// returns its name. An existing preset of that name is replaced.
pub fn import_preset(text: &str, state: &AppState) -> Result<String, String> {
    let invalid = || {
        faderust_engine::lang::tr(
            "Das ist keine Preset-Datei von Faderust",
            "This is not a Faderust preset file",
        )
    };
    let mut preset: crate::config::Preset = serde_json::from_str(text).map_err(|_| invalid())?;
    preset.name = preset.name.trim().to_string();
    if preset.name.is_empty() || preset.gains.is_empty() {
        return Err(invalid());
    }
    let name = preset.name.clone();
    edit_presets(state, |c| {
        c.put_preset(preset);
        true
    })?;
    Ok(name)
}

pub fn delete_preset(name: String, state: &AppState) -> Result<(), String> {
    edit_presets(state, |c| {
        c.delete_preset(&name);
        true
    })
    .map(drop)
}

pub fn send(state: &AppState, cmd: Command) -> Result<(), String> {
    state.audio.lock().unwrap().send(cmd).map_err(|_| {
        faderust_engine::lang::tr(
            "Audio-Engine läuft nicht",
            "The audio engine is not running",
        )
    })
}

/// First start: the system default devices, one mix.
pub fn initial_config() -> Config {
    let backend = CpalBackend::new();
    Config {
        inputs: backend
            .default_input()
            .map(|d| InputEntry {
                label: "Mikrofon".into(),
                device: d.name,
                fx: Default::default(),
                duck: Default::default(),
                muted: false,
            })
            .into_iter()
            .collect(),
        outputs: backend
            .default_output()
            .map(|d| OutputEntry {
                label: "Ausgang".into(),
                device: d.name,
                buffer_ms: 40,
                master: Default::default(),
                release_secs: 30,
            })
            .into_iter()
            .collect(),
        gains: vec![],
        presets: vec![],
        usb_cable: false,
        usb_cables: 1,
        soundlane_cable_mask: None,
        sounds: Vec::new(),
    }
    .normalized()
}

/// Queries devices off the main thread (see [`get_devices`]).
pub fn first_start() -> Config {
    std::thread::spawn(initial_config)
        .join()
        .unwrap_or_default()
}

/// Looks at devices, buffers, remote control and plugin, see [`selftest`].
/// `bundled_plugin` is the version of the Stream Deck plugin shipped with
/// the app, if any. Lists devices, so call it off the UI thread.
pub fn run_selftest(
    state: &AppState,
    bundled_plugin: Option<String>,
) -> Result<Vec<selftest::Check>, String> {
    use selftest::{ConfigFile, Facts, LaneFacts, Slot};

    let backend = CpalBackend::new();
    let names = |list: Result<Vec<faderust_engine::backend::DeviceInfo>, _>| {
        list.ok()
            .map(|l: Vec<faderust_engine::backend::DeviceInfo>| l)
    };
    let (inputs_list, outputs_list) = (
        names(backend.input_devices()),
        names(backend.output_devices()),
    );
    let present = |list: &Option<Vec<faderust_engine::backend::DeviceInfo>>, device: &str| {
        list.as_ref()
            .map(|l| faderust_engine::engine::find_device(l, device).is_some())
    };

    let config = match Config::load(&state.path) {
        Ok(Some(_)) => ConfigFile::Fine,
        Ok(None) => ConfigFile::Missing,
        Err(e) => ConfigFile::Broken(e.to_string()),
    };
    let snapshot = state
        .last_state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let slots = |devices: Option<&Vec<audio::UiDevice>>, list: &Option<Vec<_>>| -> Vec<Slot> {
        devices
            .into_iter()
            .flatten()
            .map(|d| Slot {
                label: d.label.clone(),
                device: d.device.clone(),
                connected: d.connected,
                released: d.released,
                present: present(list, &d.device),
                buffer_ms: d.buffer_ms,
            })
            .collect()
    };
    let facts = Facts {
        config,
        inputs: slots(snapshot.as_ref().map(|s| &s.inputs), &inputs_list),
        outputs: slots(snapshot.as_ref().map(|s| &s.outputs), &outputs_list),
        lanes: snapshot
            .iter()
            .flat_map(|s| s.lanes.iter())
            .map(|row| {
                row.iter()
                    .map(|l| LaneFacts {
                        underruns: l.underruns,
                        dropped_frames: l.dropped_frames,
                        looped: l.looped,
                    })
                    .collect()
            })
            .collect(),
        token: !state.token.is_empty(),
        link: state
            .streamdeck
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone(),
        bundled_plugin,
    };
    Ok(selftest::evaluate(&facts))
}

/// Hands the shipped plugin to the Stream Deck software, which asks the user
/// to install it (a plugin of the same name is replaced). `source` is the
/// plugin file in the app's resources, `cache_dir` where a copy is made.
pub fn install_streamdeck(source: Option<PathBuf>, cache_dir: &Path) -> Result<(), String> {
    let source = source.ok_or_else(|| {
        faderust_engine::lang::tr(
            "Dieses Faderust enthält kein Stream-Deck-Plugin.",
            "This Faderust does not include the Stream Deck plugin.",
        )
    })?;
    std::fs::create_dir_all(cache_dir).map_err(|e| e.to_string())?;
    let target = cache_dir.join(PLUGIN_FILE);
    std::fs::copy(&source, &target).map_err(|e| {
        format!(
            "{}: {e}",
            faderust_engine::lang::tr("Plugin nicht kopiert", "Plugin not copied")
        )
    })?;
    if cfg!(windows) {
        std::process::Command::new("explorer")
            .arg(&target)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    } else {
        Err(format!(
            "{} {}",
            faderust_engine::lang::tr("Bitte öffnen:", "Please open:"),
            target.display()
        ))
    }
}

/// Shows the folder with `faderust.log` in the file manager.
pub fn open_log_folder() -> Result<(), String> {
    let dir = log::path()
        .and_then(|p| p.parent())
        .ok_or_else(|| "Kein Protokoll vorhanden / No log yet".to_owned())?;
    if cfg!(windows) {
        std::process::Command::new("explorer")
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    } else {
        Err(dir.display().to_string())
    }
}

/// The stream deck plugin's state for a link, with the bundled version read
/// from `version_file` (the shipped `streamdeck-plugin.version`).
pub fn streamdeck_status(state: &AppState, version_file: Option<PathBuf>) -> StreamDeckStatus {
    let bundled = version_file
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let link = state
        .streamdeck
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    plugin_status(bundled, link)
}

/// Starts everything that runs without a window: log, configuration, USB
/// cable, audio thread and Stream Deck remote. `dir` is the app's config
/// folder (it is created).
pub fn start(host: Arc<dyn Host>, dir: &Path) -> Arc<AppState> {
    start_inner(host, dir, false)
}

pub fn start_soundlane(host: Arc<dyn Host>, dir: &Path) -> Arc<AppState> {
    start_inner(host, dir, true)
}

fn soundlane_config(previous: Config) -> Config {
    use crate::config::Gain;
    let input = |name: &str, device: &str| InputEntry {
        label: name.into(), device: device.into(), fx: Default::default(), duck: Default::default(), muted: false,
    };
    let output = |name: &str, device: &str| OutputEntry {
        label: name.into(), device: device.into(), buffer_ms: 40, master: Default::default(), release_secs: 0,
    };
    // Match the fixed USB product names so hot-plugging only opens/closes that stream.
    let mut gains = vec![vec![Gain { muted: true, ..Gain::default() }; 2]; 4];
    gains[0][1] = Gain::default();
    for speaker in &mut gains[1..] {
        speaker[0] = Gain::default();
    }
    let mask = if previous.usb_cable {
        previous.soundlane_cable_mask.map_or_else(
            || faderust_usbcable::server::first_cables(cable::clamp_count(previous.usb_cables).min(2)),
            usize::from,
        ) & cable::SOUNDLANE_ALL_MASK
    } else { 0 };
    Config {
        inputs: vec![input("Microphone", ""), input("Soundlane Virtual 1", "Soundlane Virtual 1"),
            input("Soundlane Virtual 3", "Soundlane Virtual 3"), input("Soundlane Virtual 4", "Soundlane Virtual 4")],
        outputs: vec![output("Speaker", ""), output("Soundlane Virtual 2", "Soundlane Virtual 2")],
        gains,
        usb_cable: mask != 0,
        usb_cables: mask.count_ones() as u8,
        soundlane_cable_mask: Some(mask as u8),
        ..Config::default()
    }
}

pub fn configure_soundlane_cables(
    state: &AppState,
    count: usize,
    repair: bool,
    uninstall_driver: bool,
) -> Result<(), String> {
    let _change = USB_CHANGE.lock().unwrap_or_else(|e| e.into_inner());
    if count > 2 {
        return Err("Choose up to two virtual cables".into());
    }
    let base = faderust_usbcable::server::first_cables(count);
    let mask = if base == cable::SOUNDLANE_BASE_MASK {
        base | cable::managed_status().enabled_mask.unwrap_or_default()
    } else { base };
    configure_soundlane_mask(state, mask, if repair { base } else { 0 }, uninstall_driver, base)
}

pub fn configure_soundlane_speaker(state: &AppState, number: usize, enabled: bool) -> Result<(), String> {
    if !matches!(number, 3 | 4) {
        return Err("Choose virtual speaker 2 or 3".into());
    }
    let _change = USB_CHANGE.lock().unwrap_or_else(|e| e.into_inner());
    let current = cable::managed_status();
    let mask = current.enabled_mask.unwrap_or_default();
    if mask & cable::SOUNDLANE_BASE_MASK != cable::SOUNDLANE_BASE_MASK {
        return Err("Start the primary virtual audio devices first".into());
    }
    let bit = 1 << (number - 1);
    let desired = if enabled { mask | bit } else { mask & !bit };
    let repair = enabled && mask & bit != 0 && !current.attached[number - 1];
    if desired == mask && !repair {
        return Ok(());
    }
    configure_soundlane_mask(state, desired, if repair { bit } else { 0 }, false, if enabled { bit } else { 0 })
}

fn configure_soundlane_mask(state: &AppState, mask: usize, repair_mask: usize, uninstall_driver: bool, wait_mask: usize) -> Result<(), String> {
    use std::time::{Duration, Instant};
    cable::configure_managed(mask, repair_mask, uninstall_driver)?;
    update_config(state, |config| {
        config.usb_cable = mask != 0;
        config.usb_cables = mask.count_ones() as u8;
        config.soundlane_cable_mask = Some(mask as u8);
        Ok(())
    })?;
    if wait_mask == 0 {
        return Ok(());
    }
    let started = Instant::now();
    loop {
        let devices = get_devices()?;
        let status = cable::managed_status();
        let ready = faderust_usbcable::server::selected_cables(wait_mask).all(|i| {
            let tag = format!("soundlane virtual {}", i + 1);
            status.attached[i] && [&devices.inputs, &devices.outputs].into_iter().all(|devices| {
                devices.iter().any(|device| crate::names::own_cable(&device.name).as_deref() == Some(tag.as_str()))
            })
        });
        if ready {
            return Ok(());
        }
        if started.elapsed() >= Duration::from_secs(15) {
            return Err("Windows did not make all requested audio endpoints available".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn start_inner(host: Arc<dyn Host>, dir: &Path, managed: bool) -> Arc<AppState> {
    let _ = std::fs::create_dir_all(dir);
    log::init(dir.join("faderust.log"));
    #[cfg(windows)]
    faderust_engine::apps::capture::set_crash_marker(dir.join("capture-starting"));
    let path = dir.join("config.toml");
    let initial = || if managed { Config::default() } else { first_start() };
    let config = match Config::load(&path) {
        Ok(Some(c)) => c,
        Ok(None) => initial(),
        Err(e) => {
            // Keep the broken file for the user, start fresh.
            log::write(&format!("{}: {e}", path.display()));
            let _ = std::fs::rename(&path, path.with_extension("toml.broken"));
            initial()
        }
    };
    let config = if managed { soundlane_config(config) } else { config };
    if config.usb_cable {
        let result = if managed {
            cable::start_managed(usize::from(config.soundlane_cable_mask.unwrap_or_default()))
        } else {
            cable::start(cable::clamp_count(config.usb_cables))
        };
        if let Err(e) = result {
            log::write(&format!("USB-Kabel: {e}"));
        }
    }
    let config = Arc::new(Mutex::new(config));
    let last_state = Arc::default();
    let audio = audio::spawn(
        host,
        Arc::clone(&config),
        path.clone(),
        Arc::clone(&last_state),
    );
    let token = remote::load_or_create_token(&dir.join(remote::TOKEN_FILE)).unwrap_or_else(|e| {
        log::write(&format!("Fernsteuerung aus: Token nicht angelegt: {e}"));
        String::new()
    });
    let state = Arc::new(AppState {
        config,
        path,
        audio: Mutex::new(audio),
        streamdeck: Mutex::default(),
        last_state,
        token,
    });
    remote::spawn(Arc::clone(&state), managed);
    state
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Gain;
    use std::sync::mpsc::{channel, Receiver};

    fn config() -> Config {
        let input = |label: &str| InputEntry {
            label: label.into(),
            device: label.into(),
            fx: Default::default(),
            duck: Default::default(),
            muted: false,
        };
        Config {
            inputs: vec![input("Mikro"), input("PC")],
            outputs: vec![OutputEntry {
                label: "PS5".into(),
                device: "PS5".into(),
                buffer_ms: 40,
                master: Default::default(),
                release_secs: 30,
            }],
            gains: vec![],
            presets: vec![],
            usb_cable: false,
            usb_cables: 1,
            soundlane_cable_mask: None,
            sounds: Vec::new(),
        }
        .normalized()
    }

    /// App state with a throwaway config file; the receiver sees what the
    /// audio engine would be sent.
    fn app(name: &str) -> (AppState, Receiver<Command>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("faderust-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");
        let (tx, rx) = channel();
        let state = AppState {
            config: Arc::new(Mutex::new(config())),
            path: path.clone(),
            audio: Mutex::new(tx),
            streamdeck: Mutex::default(),
            last_state: Default::default(),
            token: "secret".into(),
        };
        (state, rx, path)
    }

    fn set_db(state: &AppState, input: usize, db: f32) {
        state.config.lock().unwrap().gains[input][0] = Gain { db, muted: false, channel: None };
    }

    #[test]
    fn device_edit_keeps_new_cable_settings_and_matrix() {
        let (state, rx, path) = app("device-draft");
        // The Devices window is already open when its cable worker and the
        // matrix produce newer values.
        update_config(&state, |config| {
            config.usb_cable = true;
            config.usb_cables = 2;
            config.gains[0][0].db = -8.0;
            Ok(())
        }).unwrap();
        edit_device_config(&state, |config| {
            config.inputs[0].label = "New label".into();
            Ok(())
        }).unwrap();
        assert!(matches!(rx.try_recv(), Ok(Command::Reconfigure)));
        let restored = Config::load(&path).unwrap().unwrap();
        assert!(restored.usb_cable);
        assert_eq!(restored.usb_cables, 2);
        assert_eq!(restored.gains[0][0].db, -8.0);
        assert_eq!(restored.inputs[0].label, "New label");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn loading_a_preset_restores_the_faders_and_tells_the_engine() {
        let (state, rx, path) = app("preset-load");
        set_db(&state, 0, -6.0);
        edit_presets(&state, |c| {
            c.save_preset("Spielen");
            true
        })
        .unwrap();
        set_db(&state, 0, 0.0);

        apply_preset(&state, "Spielen").unwrap();
        assert_eq!(state.config.lock().unwrap().gains[0][0].db, -6.0);
        assert!(matches!(rx.try_recv(), Ok(Command::ApplyGains)));
        // Written to disk right away, presets included.
        let saved = Config::load(&path).unwrap().unwrap();
        assert_eq!(saved.presets.len(), 1);
        assert_eq!(saved.gains[0][0].db, -6.0);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn preset_exports_and_imports_again() {
        let (state, _rx, path) = app("preset-export");
        set_db(&state, 0, -6.0);
        save_preset("Spielen".into(), &state).unwrap();
        let text = export_preset("Spielen", &state).unwrap();

        // Into a second setup, under the same name, replacing an old one.
        let (other, _rx2, path2) = app("preset-import");
        assert_eq!(import_preset(&text, &other).unwrap(), "Spielen");
        assert_eq!(import_preset(&text, &other).unwrap(), "Spielen");
        let c = other.config.lock().unwrap();
        assert_eq!(c.presets.len(), 1);
        assert_eq!(c.presets[0].gains[0][0].db, -6.0);
        drop(c);

        assert!(import_preset("kein json", &other).is_err());
        assert!(import_preset("{\"name\":\" \",\"gains\":[[]]}", &other).is_err());
        assert!(export_preset("Gibt es nicht", &state).is_err());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let _ = std::fs::remove_dir_all(path2.parent().unwrap());
    }

    #[test]
    fn unknown_preset_changes_nothing() {
        let (state, rx, path) = app("preset-unknown");
        set_db(&state, 1, -3.0);

        let err = apply_preset(&state, "Gibt es nicht").unwrap_err();
        assert!(err.contains("Gibt es nicht"), "{err}");
        assert_eq!(state.config.lock().unwrap().gains[1][0].db, -3.0);
        assert!(rx.try_recv().is_err(), "the engine must not hear of it");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn failed_save_is_reported_and_the_change_stays_in_memory() {
        let (mut state, _rx, path) = app("save-fails");
        // A file where the folder should be: the save cannot succeed.
        let dir = path.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        std::fs::write(&dir, "in the way").unwrap();
        state.path = path;

        let err = edit_presets(&state, |c| {
            c.save_preset("Chat");
            true
        })
        .unwrap_err();
        assert!(err.starts_with("Konfiguration nicht gespeichert"), "{err}");
        assert_eq!(state.config.lock().unwrap().presets.len(), 1);
        let _ = std::fs::remove_file(&dir);
    }

    #[test]
    fn commands_fail_clearly_without_an_engine() {
        let (state, rx, path) = app("no-engine");
        assert!(send(&state, Command::Reconfigure).is_ok());
        assert!(matches!(rx.try_recv(), Ok(Command::Reconfigure)));

        drop(rx);
        assert_eq!(
            send(&state, Command::Reconfigure).unwrap_err(),
            "Audio-Engine läuft nicht"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    fn link(clients: usize, version: Option<&str>, refused: bool) -> remote::Link {
        remote::Link {
            clients,
            version: version.map(Into::into),
            refused,
        }
    }

    #[test]
    fn plugin_update_is_offered_only_when_it_helps() {
        let status = |bundled: Option<&str>, link| plugin_status(bundled.map(Into::into), link);

        // Older plugin connected: update.
        let s = status(Some("0.3.1"), link(1, Some("0.3.0.0"), false));
        assert!(s.connected && s.update && !s.refused);
        // Same version (the plugin writes four numbers): nothing to do.
        let s = status(Some("0.3.1.0"), link(1, Some("0.3.1"), false));
        assert!(s.connected && !s.update);
        // Newer than shipped (plugin installed from a later release).
        assert!(!status(Some("0.3.1"), link(1, Some("0.4.0.0"), false)).update);
        // Not connected: no verdict, the button offers to install.
        let s = status(Some("0.3.1"), link(0, None, false));
        assert!(!s.connected && !s.update);
        // Development build without a shipped plugin: never an update.
        assert!(!status(None, link(1, Some("0.1.0"), false)).update);
    }

    #[test]
    fn a_turned_away_plugin_must_be_updated() {
        let s = plugin_status(Some("0.3.1".into()), link(0, None, true));
        assert!(!s.connected && s.refused && s.update);
        // As soon as one signs in, the refusal no longer counts.
        let s = plugin_status(Some("0.3.1".into()), link(1, Some("0.3.1.0"), true));
        assert!(s.connected && !s.refused && !s.update);
    }
}
