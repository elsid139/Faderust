//! Runs the engine on its own thread and publishes its state to the UI.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::Host;
use faderust_engine::backend::cpal::CpalBackend;
use faderust_engine::lang::tr;
use faderust_engine::meter::to_db;
use faderust_engine::{
    Direction, Engine, EngineConfig, EngineEvent, InputConfig, LostReason, OutputConfig, SlotState,
};
use serde::Serialize;

use crate::config::{Config, Fx};
use crate::log;

const EMIT_EVERY: Duration = Duration::from_millis(50);

/// How often released outputs are checked for returning signal.
const WAKE_EVERY: Duration = Duration::from_millis(10);
/// A pause this long between two rounds of the engine thread means the
/// computer slept. Devices and recordings often stay "open" but dead after
/// waking, so the engine is built anew. Wall clock: a monotonic clock may
/// not count the time asleep.
const RESUME_GAP: Duration = Duration::from_secs(30);
/// A `maintain` round that takes longer than this is logged.
const SLOW_MAINTAIN: Duration = Duration::from_millis(500);
const MAINTAIN_EVERY: Duration = Duration::from_secs(1);
/// How often to check whether anyone sees the window.
const VISIBLE_EVERY: Duration = Duration::from_millis(250);
/// Fader moves are saved at most this often.
const SAVE_EVERY: Duration = Duration::from_secs(2);

/// What the on-screen note shows after a remote request (the request
/// itself came first, so the state is already the new one).
pub enum OsdFor {
    /// One input on one output: level or mute.
    Cell(usize, usize),
    /// A desk strip: its loudest output, or mute.
    Strip(usize),
    /// The master of an output.
    Master(usize),
    /// Mute of a whole input.
    InputMute(usize),
    MasterMute(usize),
    Text(String, String),
}

pub enum Command {
    SetGain(usize, usize, f32),
    SetMuted(usize, usize, bool),
    /// Moves a fader by a dB step (Stream Deck dials and keys).
    AddGain(usize, usize, f32),
    ToggleMuted(usize, usize),
    /// Master fader of an output.
    SetMasterGain(usize, f32),
    /// Moves a master fader by a dB step.
    AddMasterGain(usize, f32),
    /// Moves an input's desk strip (all outputs it plays on) by a dB step.
    AddStripGain(usize, f32),
    SetMasterMuted(usize, bool),
    /// Mute of a whole input.
    SetInputMuted(usize, bool),
    SetFx(usize, Fx),
    /// Ducking of an input.
    SetDuck(usize, crate::config::Duck),
    /// The gains in the config changed as a whole (preset loaded).
    ApplyGains,
    Reconfigure,
    ReconfigureReport(Sender<UiState>),
    PhysicalConnections(Sender<(bool, bool)>),
    /// Releases an output by hand, or opens it again if it was released.
    ToggleRelease(usize),
    /// Shows the on-screen note for what a remote request just changed.
    Osd(OsdFor),
}

/// A message for the user, sent as the `notice` event.
#[derive(Serialize, Clone)]
pub struct Notice {
    /// "info", "warn" or "error".
    pub level: &'static str,
    pub text: String,
}

/// Snapshot sent to the UI as the `state` event.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UiState {
    pub inputs: Vec<UiDevice>,
    pub outputs: Vec<UiDevice>,
    pub gains: Vec<Vec<crate::config::Gain>>,
    pub lanes: Vec<Vec<UiLane>>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UiDevice {
    pub label: String,
    pub device: String,
    pub connected: bool,
    pub device_name: Option<String>,
    pub level_db: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buffer_ms: Option<u32>,
    /// Outputs only: closed while nothing plays for them.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub released: bool,
    /// Inputs only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fx: Option<Fx>,
    /// Inputs only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duck: Option<crate::config::Duck>,
    /// Outputs only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub master: Option<crate::config::Gain>,
    /// Inputs only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
}

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct UiLane {
    pub fill_ms: f32,
    pub underruns: u64,
    /// Input frames lost because the output did not take them in time.
    pub dropped_frames: u64,
    /// Silenced because the output feeds back into the input.
    pub looped: bool,
}

/// Starts the audio thread. `config` is shared with the UI commands; the
/// thread rebuilds the engine on [`Command::Reconfigure`].
pub fn spawn(
    host: Arc<dyn Host>,
    config: Arc<Mutex<Config>>,
    path: PathBuf,
    last_state: Arc<Mutex<Option<UiState>>>,
    managed: bool,
) -> Sender<Command> {
    let (tx, rx) = mpsc::channel();
    // A program recording that took Faderust down last time stays off until
    // the next start, so the app comes up again.
    #[cfg(windows)]
    let skip = faderust_engine::apps::capture::crashed_last_time();
    #[cfg(not(windows))]
    let skip: Option<String> = None;
    if let Some(exe) = &skip {
        log::write(&format!(
            "Programm-Aufnahme {exe} beim letzten Start abgestürzt, übersprungen"
        ));
    }
    thread::Builder::new()
        .name("faderust-engine".into())
        .spawn(move || run(host, config, path, rx, skip, last_state, managed))
        .expect("spawn engine thread");
    tx
}

/// Whether `device` is the program input that crashed Faderust last time
/// (`skip`, an exe name) and must stay off for this run.
fn skipped(device: &str, skip: Option<&str>) -> bool {
    skip.is_some_and(|exe| {
        device
            .strip_prefix("app:")
            .is_some_and(|d| d.eq_ignore_ascii_case(exe))
    })
}

fn build(config: &Config, skip: Option<&str>, managed: bool) -> Option<Engine<CpalBackend>> {
    let engine_config = EngineConfig {
        inputs: config
            .inputs
            .iter()
            .map(|i| InputConfig {
                device: if skipped(&i.device, skip) {
                    format!("{}#aus", i.device)
                } else {
                    i.device.clone()
                },
            })
            .collect(),
        outputs: config
            .outputs
            .iter()
            .map(|o| OutputConfig {
                device: o.device.clone(),
                buffer_ms: o.buffer_ms,
                release_after: (o.release_secs > 0)
                    .then(|| Duration::from_secs(o.release_secs.into())),
            })
            .collect(),
    };
    // Needs at least one input and one output; the UI then offers setup.
    let engine = Engine::new(crate::state::audio_backend(managed), engine_config).ok()?;
    apply_gains(&engine, config);
    for (i, input) in config.inputs.iter().enumerate() {
        engine.input_fx(i).set(input.fx.into());
        engine.input_duck(i).set(input.duck.into());
    }
    Some(engine)
}

fn apply_gains(engine: &Engine<CpalBackend>, config: &Config) {
    for (i, row) in config.gains.iter().enumerate() {
        for (o, g) in row.iter().enumerate() {
            engine.matrix.set_gain_db(i, o, g.db);
            engine.matrix.set_muted(i, o, g.muted);
            let channel = match g.channel {
                Some(crate::config::Channel::Left) => faderust_engine::RouteChannel::Left,
                Some(crate::config::Channel::Right) => faderust_engine::RouteChannel::Right,
                None => faderust_engine::RouteChannel::Stereo,
            };
            engine.matrix.set_route_channel(i, o, channel);
        }
    }
    for (i, input) in config.inputs.iter().enumerate() {
        engine.matrix.set_input_muted(i, input.muted);
    }
    for (o, out) in config.outputs.iter().enumerate() {
        engine.matrix.set_master_db(o, out.master.db);
        engine.matrix.set_master_muted(o, out.master.muted);
    }
}

/// WASAPI's "device in use" (AUDCLNT_E_DEVICE_IN_USE), as cpal prints it.
const DEVICE_IN_USE: &str = "-2004287478";
/// WASAPI's "device invalidated" (AUDCLNT_E_DEVICE_INVALIDATED).
const DEVICE_INVALIDATED: &str = "-2004287484";

/// The cause of a failed connection in words a user can act on. `cable`:
/// the device is a virtual cable, where the Bluetooth hint does not apply.
/// The capture of a program failed because the program left or is not
/// playing: expected when it is closed, nothing to tell the user.
fn program_gone(error: &str) -> bool {
    [
        "läuft nicht mehr",
        "is no longer running",
        "spielt gerade keinen Ton ab",
        "is not playing sound right now",
    ]
    .iter()
    .any(|m| error.contains(m))
}

fn explain(error: &str, cable: bool) -> String {
    if error.contains(DEVICE_IN_USE) && cable {
        tr(
            "Das virtuelle Kabel ist belegt. Meist hängt nach dem Ruhemodus der Windows-Audiodienst oder ein zweiter Faderust-Prozess hält es: im Task-Manager nach einer weiteren faderust.exe sehen, sonst den Dienst „Windows-Audio“ neu starten. Faderust verbindet von selbst, sobald es frei ist.",
            "The virtual cable is in use. After sleep the Windows Audio service often hangs, or a second Faderust process holds it: look for another faderust.exe in Task Manager, otherwise restart the “Windows Audio” service. Faderust reconnects by itself as soon as it is free.",
        )
    } else if error.contains(DEVICE_IN_USE) {
        tr(
            "Das Gerät ist belegt. Bei Bluetooth-Kopfhörern nutzt meist ein Programm (z. B. Discord) ihr Headset-Mikro und schaltet sie in den Freisprechmodus: dort ein anderes Mikro wählen. Sonst hält ein Programm das Gerät exklusiv fest, etwa Voicemeeter, eine DAW oder ein ASIO-Treiber. Faderust verbindet von selbst, sobald es frei ist.",
            "The device is in use. With Bluetooth headphones, a program (e.g. Discord) usually uses their headset microphone and switches them to hands-free mode: pick another microphone there. Otherwise a program holds the device exclusively, such as Voicemeeter, a DAW or an ASIO driver. Faderust reconnects by itself as soon as it is free.",
        )
    } else if error.contains(DEVICE_INVALIDATED) {
        tr(
            "Das Gerät wurde gerade umgestellt oder entfernt. Faderust versucht es weiter.",
            "The device was just changed or removed. Faderust keeps trying.",
        )
    } else {
        format!(
            "{error}. {}",
            tr(
                "Nutzt ein anderes Programm das Gerät im Exklusivmodus?",
                "Is another program using the device in exclusive mode?"
            )
        )
    }
}

/// Turns engine events into messages, without repeating the same failure
/// every second while a device stays unavailable.
#[derive(Default)]
struct Notices {
    /// Last failure text per (is_output, slot).
    failing: std::collections::HashMap<(bool, usize), String>,
    /// Outputs released after silence: coming back is routine, not news.
    released: std::collections::HashSet<usize>,
}

impl Notices {
    /// `quiet` skips "connected" messages, for the start-up connections.
    fn notice(&mut self, config: &Config, event: &EngineEvent, quiet: bool) -> Option<Notice> {
        let label = |dir: &Direction, slot: usize| {
            let label = match dir {
                Direction::Input => config.inputs.get(slot).map(|e| &e.label),
                Direction::Output => config.outputs.get(slot).map(|e| &e.label),
            };
            label.cloned().unwrap_or_default()
        };
        let key = |dir: &Direction, slot: usize| (*dir == Direction::Output, slot);
        match event {
            EngineEvent::Connected {
                dir, slot, device, ..
            } => {
                let was_failing = self.failing.remove(&key(dir, *slot)).is_some();
                let resumed = *dir == Direction::Output && self.released.remove(slot);
                ((!quiet && !resumed) || was_failing).then(|| Notice {
                    level: "info",
                    text: format!(
                        "{}: {}",
                        tr("„{}“ verbunden", "“{}” connected").replace("{}", &label(dir, *slot)),
                        device.name
                    ),
                })
            }
            EngineEvent::Lost { dir, slot, reason } => Some(Notice {
                level: "warn",
                text: match reason {
                    LostReason::Removed => tr(
                        "„{}“ getrennt. Faderust verbindet neu, sobald das Gerät wieder da ist.",
                        "“{}” disconnected. Faderust reconnects as soon as the device is back.",
                    )
                    .replace("{}", &label(dir, *slot)),
                    LostReason::Stalled => tr(
                        "„{}“ nimmt keinen Ton mehr an (oft nach dem Ruhemodus) und wird neu verbunden.",
                        "“{}” no longer takes audio (often after sleep) and is being reconnected.",
                    )
                    .replace("{}", &label(dir, *slot)),
                    LostReason::StreamError => tr(
                        "„{}“ meldet einen Fehler und wird neu verbunden.",
                        "“{}” reports an error and is being reconnected.",
                    )
                    .replace("{}", &label(dir, *slot)),
                },
            }),
            EngineEvent::Released { slot } => {
                self.released.insert(*slot);
                None
            }
            EngineEvent::ConnectFailed { dir, slot, error } => {
                let previous = self.failing.insert(key(dir, *slot), error.clone());
                let pattern = match dir {
                    Direction::Input => config.inputs.get(*slot).map(|e| &e.device),
                    Direction::Output => config.outputs.get(*slot).map(|e| &e.device),
                };
                let cable = pattern.is_some_and(|d| faderust_engine::apps::is_virtual_cable(d));
                // A program that was closed (or is silent) is not a fault.
                let program = pattern.is_some_and(|d| d.starts_with("app:"));
                (previous.as_ref() != Some(error) && !(program && program_gone(error))).then(|| Notice {
                    level: "error",
                    text: format!(
                        "{} {}",
                        tr("„{}“ lässt sich nicht öffnen:", "“{}” cannot be opened:")
                            .replace("{}", &label(dir, *slot)),
                        explain(error, cable)
                    ),
                })
            }
        }
    }
}

fn run(
    host: Arc<dyn Host>,
    config: Arc<Mutex<Config>>,
    path: PathBuf,
    rx: Receiver<Command>,
    skip: Option<String>,
    last_state: Arc<Mutex<Option<UiState>>>,
    managed: bool,
) {
    let watch = Watch::new();
    watch.spawn_watchdog();
    // Opening devices is slow: build from a copy, not under the lock.
    let snapshot_config = || config.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut engine = build(&snapshot_config(), skip.as_deref(), managed);
    // Told once the window had time to listen.
    let mut skip_notice = skip
        .as_ref()
        .map(|exe| (Instant::now() + Duration::from_secs(3), exe.clone()));
    let mut last_maintain: Option<Instant> = None;
    let mut last_emit = Instant::now();
    let mut last_round = SystemTime::now();
    let mut level_delay = LevelDelay::default();
    let mut last_visible_check = Instant::now();
    let mut visible = true;
    let mut dirty_since: Option<Instant> = None;
    let mut notices = Notices::default();
    // The first connections after a (re)build are expected, not news.
    let mut quiet = true;
    // What commands did to the engine, reported with the next round of events.
    let mut by_hand: Vec<EngineEvent> = Vec::new();

    loop {
        // While an output is released, look for returning sound often: what
        // plays before it reopens is lost.
        let waiting = engine
            .as_ref()
            .is_some_and(|e| (0..e.outputs().len()).any(|o| e.is_released(o)));
        watch.enter(IDLE);
        match rx.recv_timeout(if waiting { WAKE_EVERY } else { EMIT_EVERY }) {
            Ok(cmd) => {
                let mut pending = vec![cmd];
                pending.extend(rx.try_iter());
                for cmd in pending {
                    match cmd {
                        cmd @ (Command::Reconfigure | Command::ReconfigureReport(_)) => {
                            // Drop the old engine first so devices are free.
                            watch.enter(DROPPING);
                            drop(engine.take());
                            watch.enter(BUILDING);
                            let current = snapshot_config();
                            engine = build(&current, skip.as_deref(), managed);
                            if let Command::ReconfigureReport(reply) = cmd {
                                if let Some(engine) = &mut engine {
                                    by_hand.extend(engine.maintain());
                                }
                                let _ = reply.send(snapshot(&current, engine.as_ref()));
                            }
                            last_maintain = None;
                            notices = Notices::default();
                            quiet = true;
                        }
                        Command::PhysicalConnections(reply) => {
                            let input = engine.as_ref().and_then(|e| e.inputs().first()).is_some_and(|slot| slot.device.is_some());
                            let output = engine.as_ref().and_then(|e| e.outputs().first()).is_some_and(|slot| slot.device.is_some());
                            let _ = reply.send((input, output));
                        }
                        Command::ToggleRelease(o) => {
                            if let Some(e) = &mut engine {
                                by_hand.extend(if e.is_released(o) {
                                    e.reopen_now(o)
                                } else {
                                    e.release_now(o)
                                });
                            }
                        }
                        Command::ApplyGains => {
                            if let Some(e) = &engine {
                                apply_gains(e, &config.lock().unwrap_or_else(|e| e.into_inner()));
                            }
                        }
                        Command::SetFx(i, fx) => {
                            let mut c = config.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(input) = c.inputs.get_mut(i) {
                                let settings = faderust_engine::FxSettings::from(fx).sanitized();
                                input.fx = settings.into();
                                if let Some(e) = &engine {
                                    e.input_fx(i).set(settings);
                                }
                                dirty_since.get_or_insert_with(Instant::now);
                            }
                        }
                        Command::SetDuck(i, duck) => {
                            let mut c = config.lock().unwrap_or_else(|e| e.into_inner());
                            let n = c.inputs.len();
                            if let Some(input) = c.inputs.get_mut(i) {
                                let settings =
                                    faderust_engine::DuckSettings::from(duck).sanitized();
                                input.duck = settings.into();
                                input.duck.trigger =
                                    input.duck.trigger.filter(|t| *t < n && *t != i);
                                if let Some(e) = &engine {
                                    e.input_duck(i).set(input.duck.into());
                                }
                                dirty_since.get_or_insert_with(Instant::now);
                            }
                        }
                        Command::SetGain(i, o, db) => {
                            if let Some(g) = gain_mut(&config, i, o, |g| g.db = clamp_db(db)) {
                                if let Some(e) = &engine {
                                    e.matrix.set_gain_db(i, o, g.db);
                                }
                                dirty_since.get_or_insert_with(Instant::now);
                            }
                        }
                        Command::SetMuted(i, o, muted) => {
                            if gain_mut(&config, i, o, |g| g.muted = muted).is_some() {
                                if let Some(e) = &engine {
                                    e.matrix.set_muted(i, o, muted);
                                }
                                dirty_since.get_or_insert_with(Instant::now);
                            }
                        }
                        Command::AddGain(i, o, delta) => {
                            let step =
                                |g: &mut crate::config::Gain| g.db = clamp_db(step_db(g.db, delta));
                            if let Some(g) = gain_mut(&config, i, o, step) {
                                if let Some(e) = &engine {
                                    e.matrix.set_gain_db(i, o, g.db);
                                }
                                host.osd(
                                    &names(&config, Some(i), Some(o)),
                                    &osd_level(g.db),
                                    Some(g.db),
                                );
                                dirty_since.get_or_insert_with(Instant::now);
                            }
                        }
                        Command::SetMasterGain(o, db) => {
                            let mut c = config.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(out) = c.outputs.get_mut(o) {
                                out.master.db = clamp_db(db);
                                if let Some(e) = &engine {
                                    e.matrix.set_master_db(o, out.master.db);
                                }
                                dirty_since.get_or_insert_with(Instant::now);
                            }
                        }
                        Command::AddMasterGain(o, delta) => {
                            let mut c = config.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(out) = c.outputs.get_mut(o) {
                                out.master.db = clamp_db(step_db(out.master.db, delta));
                                if let Some(e) = &engine {
                                    e.matrix.set_master_db(o, out.master.db);
                                }
                                host.osd(
                                    &out.label,
                                    &osd_level(out.master.db),
                                    Some(out.master.db),
                                );
                                dirty_since.get_or_insert_with(Instant::now);
                            }
                        }
                        Command::AddStripGain(i, delta) => {
                            let mut c = config.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(row) = c.gains.get_mut(i) {
                                strip_step(row, delta);
                                if let Some(e) = &engine {
                                    for (o, g) in row.iter().enumerate() {
                                        e.matrix.set_gain_db(i, o, g.db);
                                    }
                                }
                                let loudest = row
                                    .iter()
                                    .filter(|g| !g.muted)
                                    .map(|g| g.db)
                                    .fold(-120.0, f32::max);
                                let label = c.inputs.get(i).map(|x| x.label.clone());
                                host.osd(
                                    &label.unwrap_or_default(),
                                    &osd_level(loudest),
                                    Some(loudest),
                                );
                                dirty_since.get_or_insert_with(Instant::now);
                            }
                        }
                        Command::SetMasterMuted(o, muted) => {
                            let mut c = config.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(out) = c.outputs.get_mut(o) {
                                out.master.muted = muted;
                                if let Some(e) = &engine {
                                    e.matrix.set_master_muted(o, muted);
                                }
                                dirty_since.get_or_insert_with(Instant::now);
                            }
                        }
                        Command::SetInputMuted(i, muted) => {
                            let mut c = config.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(input) = c.inputs.get_mut(i) {
                                input.muted = muted;
                                if let Some(e) = &engine {
                                    e.matrix.set_input_muted(i, muted);
                                }
                                dirty_since.get_or_insert_with(Instant::now);
                            }
                        }
                        Command::Osd(what) => show_osd(host.as_ref(), &config, what),
                        Command::ToggleMuted(i, o) => {
                            if let Some(g) = gain_mut(&config, i, o, |g| g.muted = !g.muted) {
                                if let Some(e) = &engine {
                                    e.matrix.set_muted(i, o, g.muted);
                                }
                                host.osd(
                                    &names(&config, Some(i), Some(o)),
                                    &osd_mute(g.muted),
                                    None,
                                );
                                dirty_since.get_or_insert_with(Instant::now);
                            }
                        }
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }

        let slept = last_round.elapsed().is_ok_and(|gap| gap >= RESUME_GAP);
        last_round = SystemTime::now();
        if slept && engine.is_some() {
            log::write("resumed from sleep, rebuilding the engine");
            // The old streams are dead and closing one can hang for good:
            // let another thread try while a new engine starts.
            watch.enter(DROPPING);
            retire(engine.take());
            watch.enter(BUILDING);
            engine = build(
                &config.lock().unwrap_or_else(|e| e.into_inner()),
                skip.as_deref(),
                managed,
            );
            last_maintain = None;
            notices = Notices::default();
            quiet = true;
        }

        if let Some(e) = &mut engine {
            watch.enter(WAKING);
            let woke_at = Instant::now();
            let mut events = std::mem::take(&mut by_hand);
            events.extend(e.wake());
            if !events.is_empty() && log::debug() {
                log::write(&format!("wake took {} ms", woke_at.elapsed().as_millis()));
            }
            let maintained = last_maintain.is_none_or(|t| t.elapsed() >= MAINTAIN_EVERY);
            if maintained {
                watch.enter(MAINTAINING);
                let started = Instant::now();
                events.extend(e.maintain());
                last_maintain = Some(Instant::now());
                // Opening a device that wakes up slowly holds this thread.
                if log::debug() && started.elapsed() >= SLOW_MAINTAIN {
                    log::write(&format!(
                        "maintain took {} ms",
                        started.elapsed().as_millis()
                    ));
                }
            }
            if !events.is_empty() {
                // Only compute under the lock; log and notify after it is
                // released, so file writes never block the window.
                let out: Vec<_> = {
                    let c = config.lock().unwrap_or_else(|e| e.into_inner());
                    events
                        .iter()
                        .map(|event| (event, notices.notice(&c, event, quiet)))
                        .collect()
                };
                for (event, notice) in out {
                    // A failure repeats every second; log it once.
                    let repeat =
                        matches!(event, EngineEvent::ConnectFailed { .. }) && notice.is_none();
                    if !repeat {
                        log::write(&event.to_string());
                    }
                    if let Some(n) = notice {
                        host.notice(n);
                    }
                }
            }
            if maintained {
                quiet = false;
            }
        }

        if let Some((at, exe)) = &skip_notice {
            if Instant::now() >= *at {
                host.notice(Notice {
                        level: "error",
                        text: tr(
                            "Die Aufnahme von {exe} hat Faderust beim letzten Mal zum Absturz gebracht. Sie bleibt bis zum nächsten Start aus. Details stehen in faderust.log.",
                            "Recording {exe} crashed Faderust last time. It stays off until the next start. Details are in faderust.log.",
                        )
                        .replace("{exe}", exe),
                    });
                skip_notice = None;
            }
        }

        if last_visible_check.elapsed() >= VISIBLE_EVERY {
            visible = host.visible();
            last_visible_check = Instant::now();
        }
        // Meters for a hidden window are wasted work, in Faderust and in
        // the web view drawing them.
        if visible && last_emit.elapsed() >= EMIT_EVERY {
            watch.enter(EMITTING);
            let mut state = snapshot(
                &config.lock().unwrap_or_else(|e| e.into_inner()),
                engine.as_ref(),
            );
            level_delay.apply(&mut state);
            *last_state.lock().unwrap_or_else(|e| e.into_inner()) = Some(state.clone());
            host.state(state);
            last_emit = Instant::now();
        }

        if dirty_since.is_some_and(|t| t.elapsed() >= SAVE_EVERY) {
            let current = config.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(e) = current.save(&path) {
                log::write(&format!("saving {}: {e}", path.display()));
            }
            dirty_since = None;
        }
    }
}

/// What the engine thread is doing, for the watchdog.
const PHASES: [&str; 6] = [
    "waiting",
    "dropping the engine",
    "building the engine",
    "waking outputs",
    "maintaining devices",
    "sending state",
];
const IDLE: usize = 0;
const DROPPING: usize = 1;
const BUILDING: usize = 2;
const WAKING: usize = 3;
const MAINTAINING: usize = 4;
const EMITTING: usize = 5;
/// The engine thread counts as stuck after this long without a heartbeat.
const STUCK_AFTER: Duration = Duration::from_secs(15);

/// Heartbeat of the engine thread. Windows can hold a call forever (a dead
/// stream, a device that wakes up badly); the watchdog then writes what the
/// thread was doing into the log.
struct Watch {
    start: Instant,
    beat_ms: AtomicU64,
    phase: AtomicUsize,
}

impl Watch {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            start: Instant::now(),
            beat_ms: AtomicU64::new(0),
            phase: AtomicUsize::new(IDLE),
        })
    }

    /// The thread is alive and starts `phase`.
    fn enter(&self, phase: usize) {
        self.beat_ms
            .store(self.start.elapsed().as_millis() as u64, Relaxed);
        self.phase.store(phase, Relaxed);
    }

    fn silent_for(&self) -> Duration {
        self.start
            .elapsed()
            .saturating_sub(Duration::from_millis(self.beat_ms.load(Relaxed)))
    }

    fn phase(&self) -> &'static str {
        PHASES[self.phase.load(Relaxed).min(PHASES.len() - 1)]
    }

    fn spawn_watchdog(self: &Arc<Self>) {
        let watch = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("faderust-watchdog".into())
            .spawn(move || {
                let mut reported = false;
                let mut last = SystemTime::now();
                loop {
                    thread::sleep(Duration::from_secs(5));
                    // This thread sleeps with the computer: no verdict then.
                    let slept = last.elapsed().is_ok_and(|gap| gap >= STUCK_AFTER);
                    last = SystemTime::now();
                    if slept {
                        reported = false;
                        continue;
                    }
                    let silent = watch.silent_for();
                    if silent >= STUCK_AFTER && !reported {
                        log::write(&format!(
                            "engine thread stuck for {} s while {}",
                            silent.as_secs(),
                            watch.phase()
                        ));
                        reported = true;
                    } else if silent < STUCK_AFTER && reported {
                        log::write("engine thread running again");
                        reported = false;
                    }
                }
            });
    }
}

/// Drops `engine` on a thread of its own, so a stream that never closes
/// holds up only that thread.
fn retire(engine: Option<Engine<CpalBackend>>) {
    let Some(engine) = engine else { return };
    let done = Arc::new(AtomicBool::new(false));
    let finished = Arc::clone(&done);
    // Says when closing takes long: the streams that hang then are the busy
    // leftovers the CPU log names.
    let _ = thread::Builder::new()
        .name("faderust-retire-watch".into())
        .spawn(move || {
            thread::sleep(Duration::from_secs(10));
            if !done.load(Relaxed) {
                log::write("old engine still not closed after 10 s");
            }
        });
    let _ = thread::Builder::new()
        .name("faderust-retire".into())
        .spawn(move || {
            let started = Instant::now();
            engine.shutdown(&|line| log::write(line));
            finished.store(true, Relaxed);
            // Says whether the old streams ever closed: a thread of theirs
            // that keeps running after this line is a leftover.
            log::write(&format!(
                "old engine closed after {} ms",
                started.elapsed().as_millis()
            ));
        });
}

/// Holds back the input meters by the time the sound needs to reach the
/// outputs, so an input and the output playing it light up together
/// instead of the input leading. The delay is measured, not set by hand:
/// the input levels are compared with the level of each output over the
/// last few seconds, and the shift that fits best is the delay. Until the
/// music is lively enough to tell, it is estimated from the lane queue and
/// the output buffer. The user's fine adjustment is added on top. It is
/// not rounded to whole snapshots; the level between two snapshots is
/// interpolated.
#[derive(Default)]
struct LevelDelay {
    /// Raw input levels in dB, newest last.
    history: Vec<VecDeque<f32>>,
    /// Output levels in dB, newest last.
    out_history: Vec<VecDeque<f32>>,
    /// Measured delay per input and output, in snapshots. Every input has
    /// its own: a program reaches the output by another path than a device.
    /// The second value is how well the output followed the input (0 to 1).
    lag: Vec<Vec<Option<(f32, f32)>>>,
}

/// The longest delay held back, in snapshots (one second).
const MAX_DELAY_TICKS: f32 = 20.0;
/// Snapshots compared when measuring (four seconds), and kept in history.
const WINDOW: usize = 80;
const HISTORY: usize = WINDOW + MAX_DELAY_TICKS as usize + 10;

fn linear(db: f32) -> f32 {
    if db <= -100.0 {
        0.0
    } else {
        10.0_f32.powf(db / 20.0)
    }
}

/// The delay in snapshots by which `y` follows `x`: the shift with the best
/// match over the last `WINDOW` snapshots, or `None` while the signal is too
/// flat or too unlike to tell.
fn measure_lag(x: &[f32], y: &[f32]) -> Option<(f32, f32)> {
    let max = MAX_DELAY_TICKS as usize;
    if x.len() != y.len() || x.len() < WINDOW + max {
        return None;
    }
    let n = x.len();
    let ys = &y[n - WINDOW..];
    let mean_y = ys.iter().sum::<f32>() / WINDOW as f32;
    let var_y = ys.iter().map(|v| (v - mean_y).powi(2)).sum::<f32>();
    // Quiet or steady: nothing to line up.
    if mean_y < 1e-4 || (var_y / WINDOW as f32).sqrt() < 0.15 * mean_y {
        return None;
    }
    let corr: Vec<f32> = (0..=max)
        .map(|k| {
            let xs = &x[n - WINDOW - k..n - k];
            let mean_x = xs.iter().sum::<f32>() / WINDOW as f32;
            let var_x = xs.iter().map(|v| (v - mean_x).powi(2)).sum::<f32>();
            if var_x <= 0.0 {
                return 0.0;
            }
            let cov: f32 = xs
                .iter()
                .zip(ys)
                .map(|(a, b)| (a - mean_x) * (b - mean_y))
                .sum();
            cov / (var_x * var_y).sqrt()
        })
        .collect();
    // The smallest shift wins a tie.
    let (mut best, mut top) = (0, corr[0]);
    for (k, &c) in corr.iter().enumerate() {
        if c > top + 1e-4 {
            (best, top) = (k, c);
        }
    }
    if top < 0.6 {
        return None;
    }
    // A parabola through the best shift and its neighbours gives the part
    // of a snapshot in between.
    let shift = if best > 0 && best < max {
        let (c0, c2) = (corr[best - 1], corr[best + 1]);
        let denom = c0 - 2.0 * top + c2;
        if denom < -1e-6 {
            (0.5 * (c0 - c2) / denom).clamp(-0.5, 0.5)
        } else {
            0.0
        }
    } else {
        0.0
    };
    Some(((best as f32 + shift).max(0.0), top))
}

fn push_capped(hist: &mut VecDeque<f32>, value: f32) {
    hist.push_back(value);
    while hist.len() > HISTORY {
        hist.pop_front();
    }
}

impl LevelDelay {
    /// Updates the measured delay of every input on every connected output
    /// it plays on.
    fn measure(&mut self, state: &UiState) {
        // Linearised once per output / per input, not once per pair.
        let ys: Vec<Vec<f32>> = self
            .out_history
            .iter()
            .map(|h| h.iter().map(|&db| linear(db)).collect())
            .collect();
        for (i, hist) in self.history.iter().enumerate() {
            let mut x: Option<Vec<f32>> = None;
            for (o, out) in state.outputs.iter().enumerate() {
                let plays = state
                    .gains
                    .get(i)
                    .and_then(|r| r.get(o))
                    .is_some_and(|g| !g.muted && g.db > -100.0);
                let y = &ys[o];
                if !out.connected || !plays || hist.len() != y.len() {
                    self.lag[i][o] = None;
                    continue;
                }
                let x = x.get_or_insert_with(|| hist.iter().map(|&db| linear(db)).collect());
                if let Some((lag, fit)) = measure_lag(x, y) {
                    self.lag[i][o] = Some(match self.lag[i][o] {
                        Some((old, _)) => (old + (lag - old) * 0.15, fit),
                        None => (lag, fit),
                    });
                }
            }
        }
    }

    fn apply(&mut self, state: &mut UiState) {
        let tick = EMIT_EVERY.as_millis() as f32;
        self.history.resize_with(state.inputs.len(), VecDeque::new);
        self.out_history
            .resize_with(state.outputs.len(), VecDeque::new);
        self.lag.resize_with(state.inputs.len(), Vec::new);
        for row in &mut self.lag {
            row.resize(state.outputs.len(), None);
        }
        for (hist, input) in self.history.iter_mut().zip(&state.inputs) {
            push_capped(hist, input.level_db);
        }
        for (hist, out) in self.out_history.iter_mut().zip(&state.outputs) {
            push_capped(hist, out.level_db);
        }
        self.measure(state);
        // What no input of its own can tell: the mean of all measurements.
        let all: Vec<f32> = self
            .lag
            .iter()
            .flatten()
            .flatten()
            .map(|&(lag, _)| lag)
            .collect();
        for (i, (input, hist)) in state.inputs.iter_mut().zip(&self.history).enumerate() {
            // The output that follows this input best is the one whose delay
            // counts: another output mixes in other sources, and an average
            // over outputs with different delays would fit none of them.
            let best = self.lag[i]
                .iter()
                .enumerate()
                .filter_map(|(o, l)| l.map(|l| (o, l)))
                .max_by(|a, b| a.1 .1.total_cmp(&b.1 .1));
            let own = best.map(|(_, (lag, _))| lag);
            let ms = if let Some(lag) = own {
                lag * tick
            } else if !all.is_empty() {
                all.iter().sum::<f32>() / all.len() as f32 * tick
            } else {
                // Not measurable yet: the queue of the lanes plus the buffers.
                let (mut sum, mut n) = (0.0_f32, 0.0_f32);
                for (o, out) in state
                    .outputs
                    .iter()
                    .enumerate()
                    .filter(|(_, o)| o.connected)
                {
                    let queued = state
                        .lanes
                        .get(i)
                        .and_then(|row| row.get(o))
                        .map_or(0.0, |l| l.fill_ms);
                    sum += queued + out.buffer_ms.unwrap_or(0) as f32;
                    n += 1.0;
                }
                if n > 0.0 {
                    sum / n
                } else {
                    0.0
                }
            };
            let delay = (ms.max(0.0) / tick).min(MAX_DELAY_TICKS);
            // The newest entry is "now"; look `delay` snapshots back.
            let at = ((hist.len() - 1) as f32 - delay).max(0.0);
            let (lo, frac) = (at.floor() as usize, at.fract());
            let a = hist[lo];
            let b = hist.get(lo + 1).copied().unwrap_or(a);
            // After the strip fader, like the output: the gain of the output
            // that carries it counts (the loudest one while none is measured).
            let gain = state.gains.get(i).map_or(0.0, |row| {
                let cell = best.and_then(|(o, _)| row.get(o)).filter(|g| !g.muted);
                match cell {
                    Some(g) => g.db,
                    None => row
                        .iter()
                        .filter(|g| !g.muted)
                        .map(|g| g.db)
                        .fold(-120.0, f32::max),
                }
            });
            let level = a + (b - a) * frac;
            input.level_db = if level <= -100.0 || state.gains.get(i).is_none() {
                level
            } else {
                clamp_db(level + gain.max(-120.0))
            };
        }
    }
}

/// One dial click or key press on a fader, within the UI's range: below
/// -60 dB is off, and off comes back at -60 dB.
fn step_db(db: f32, delta: f32) -> f32 {
    let next = db.max(-60.0) + delta;
    if next < -60.0 {
        -120.0
    } else {
        next.min(12.0)
    }
}

/// Moves a desk strip like its fader in the UI (`stripChanges` in
/// crates/gui/src/scale.rs): the loudest output it plays on moves by `delta`,
/// the others follow by the same amount.
fn strip_step(row: &mut [crate::config::Gain], delta: f32) {
    let on = row.iter().filter(|g| !g.muted);
    let base = if row.iter().any(|g| !g.muted) {
        on.map(|g| g.db).fold(-120.0, f32::max)
    } else {
        row.iter().map(|g| g.db).fold(-120.0, f32::max)
    };
    let next = step_db(base, delta);
    for g in row.iter_mut().filter(|g| !g.muted) {
        g.db = if next <= -120.0 {
            -120.0
        } else if g.db <= -120.0 || base <= -120.0 {
            next
        } else {
            let db = g.db + next - base;
            if db <= -60.0 {
                -120.0
            } else {
                ((db * 2.0).round() / 2.0).min(24.0)
            }
        };
    }
}

/// Applies `f` to one gain entry if it exists and returns the new value.
fn gain_mut(
    config: &Mutex<Config>,
    i: usize,
    o: usize,
    f: impl FnOnce(&mut crate::config::Gain),
) -> Option<crate::config::Gain> {
    let mut c = config.lock().unwrap_or_else(|e| e.into_inner());
    let g = c.gains.get_mut(i)?.get_mut(o)?;
    f(g);
    Some(*g)
}

/// The on-screen note for a remote request that just changed something.
fn show_osd(host: &dyn Host, config: &Mutex<Config>, what: OsdFor) {
    let (label, text, level) = {
        let c = config.lock().unwrap_or_else(|e| e.into_inner());
        let shown = |label: String, muted: bool, db: f32| {
            if muted {
                (label, osd_mute(true), None)
            } else {
                (label, osd_level(db), Some(db))
            }
        };
        match what {
            OsdFor::Cell(i, o) => {
                let Some(g) = c.gains.get(i).and_then(|r| r.get(o)) else {
                    return;
                };
                let (i, o) = (c.inputs.get(i), c.outputs.get(o));
                let label = match (i, o) {
                    (Some(i), Some(o)) => format!("{} → {}", i.label, o.label),
                    _ => String::new(),
                };
                shown(label, g.muted, g.db)
            }
            OsdFor::Strip(i) => {
                let (Some(input), Some(row)) = (c.inputs.get(i), c.gains.get(i)) else {
                    return;
                };
                let loudest = row
                    .iter()
                    .filter(|g| !g.muted)
                    .map(|g| g.db)
                    .fold(-120.0, f32::max);
                shown(input.label.clone(), input.muted, loudest)
            }
            OsdFor::Master(o) => {
                let Some(out) = c.outputs.get(o) else { return };
                shown(out.label.clone(), out.master.muted, out.master.db)
            }
            OsdFor::InputMute(i) => {
                let Some(input) = c.inputs.get(i) else { return };
                (input.label.clone(), osd_mute(input.muted), None)
            }
            OsdFor::MasterMute(o) => {
                let Some(out) = c.outputs.get(o) else { return };
                (out.label.clone(), osd_mute(out.master.muted), None)
            }
            OsdFor::Text(label, text) => (label, text, None),
        }
    };
    host.osd(&label, &text, level);
}

/// "Input → Output" for the on-screen note.
fn names(config: &Mutex<Config>, input: Option<usize>, output: Option<usize>) -> String {
    let c = config.lock().unwrap_or_else(|e| e.into_inner());
    let i = input
        .and_then(|i| c.inputs.get(i))
        .map(|x| x.label.as_str());
    let o = output
        .and_then(|o| c.outputs.get(o))
        .map(|x| x.label.as_str());
    match (i, o) {
        (Some(i), Some(o)) => format!("{i} → {o}"),
        (Some(n), None) | (None, Some(n)) => n.to_string(),
        (None, None) => String::new(),
    }
}

/// The level as the on-screen note shows it.
fn osd_level(db: f32) -> String {
    if db <= -100.0 {
        if crate::lang::is_english() {
            "Off"
        } else {
            "Aus"
        }
        .to_string()
    } else {
        format!("{db:+.1} dB")
    }
}

fn osd_mute(muted: bool) -> String {
    match (muted, crate::lang::is_english()) {
        (true, true) => "Muted",
        (true, false) => "Stumm",
        (false, true) => "Unmuted",
        (false, false) => "Stumm aus",
    }
    .to_string()
}

fn clamp_db(db: f32) -> f32 {
    if db.is_finite() {
        db.clamp(-120.0, 24.0)
    } else {
        -120.0
    }
}

fn device(
    label: &str,
    pattern: &str,
    slot: Option<&SlotState>,
    buffer_ms: Option<u32>,
) -> UiDevice {
    let connected = slot.and_then(|s| s.device.as_ref());
    let level_db = slot
        .filter(|_| connected.is_some())
        .map(|s| {
            let [l, r] = s.meter.take();
            to_db(l.max(r))
        })
        .unwrap_or(-120.0);
    UiDevice {
        label: label.to_string(),
        device: pattern.to_string(),
        connected: connected.is_some(),
        device_name: connected.map(|(d, _)| d.name.clone()),
        level_db,
        buffer_ms,
        released: false,
        fx: None,
        duck: None,
        master: None,
        muted: None,
    }
}

fn snapshot(config: &Config, engine: Option<&Engine<CpalBackend>>) -> UiState {
    let inputs = config
        .inputs
        .iter()
        .enumerate()
        .map(|(i, c)| UiDevice {
            fx: Some(c.fx),
            duck: Some(c.duck),
            muted: Some(c.muted),
            ..device(
                &c.label,
                &c.device,
                engine.and_then(|e| e.inputs().get(i)),
                None,
            )
        })
        .collect();
    let outputs = config
        .outputs
        .iter()
        .enumerate()
        .map(|(o, c)| UiDevice {
            released: engine.is_some_and(|e| e.is_released(o)),
            master: Some(c.master),
            ..device(
                &c.label,
                &c.device,
                engine.and_then(|e| e.outputs().get(o)),
                Some(c.buffer_ms),
            )
        })
        .collect();
    let lanes = (0..config.inputs.len())
        .map(|i| {
            (0..config.outputs.len())
                .map(|o| {
                    let Some(e) = engine else {
                        return UiLane::default();
                    };
                    if i >= e.inputs().len() || o >= e.outputs().len() {
                        return UiLane::default();
                    }
                    let rate = e.inputs()[i]
                        .device
                        .as_ref()
                        .map_or(48_000, |(_, f)| f.sample_rate);
                    let s = e.lane_stats(i, o);
                    UiLane {
                        fill_ms: s.fill_frames.load(Relaxed) as f32 * 1000.0 / rate as f32,
                        underruns: s.underruns.load(Relaxed),
                        dropped_frames: s.dropped_frames.load(Relaxed),
                        looped: e.is_loop(i, o),
                    }
                })
                .collect()
        })
        .collect();
    UiState {
        inputs,
        outputs,
        gains: config.gains.clone(),
        lanes,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        explain, osd_level, program_gone, skipped, step_db, strip_step, LevelDelay, UiDevice,
        UiState,
    };
    use crate::config::Gain;

    fn ui_device(connected: bool, level_db: f32, buffer_ms: Option<u32>) -> UiDevice {
        UiDevice {
            label: String::new(),
            device: String::new(),
            connected,
            device_name: None,
            level_db,
            buffer_ms,
            released: false,
            fx: None,
            duck: None,
            master: None,
            muted: None,
        }
    }

    #[test]
    fn input_levels_are_held_back_by_the_output_buffer() {
        let mut delay = LevelDelay::default();
        let mut seen = Vec::new();
        for level in [-10.0, -20.0, -30.0, -40.0] {
            let mut state = UiState {
                inputs: vec![ui_device(true, level, None)],
                outputs: vec![ui_device(true, -120.0, Some(100))],
                gains: Vec::new(),
                lanes: Vec::new(),
            };
            delay.apply(&mut state);
            seen.push(state.inputs[0].level_db);
        }
        // 100 ms buffer = two 50 ms ticks of delay.
        assert_eq!(seen, [-10.0, -10.0, -10.0, -20.0]);
    }

    #[test]
    fn input_delay_includes_the_lane_queue_and_is_not_rounded() {
        use super::UiLane;
        let mut delay = LevelDelay::default();
        let mut seen = Vec::new();
        for level in [-10.0, -20.0, -30.0, -40.0] {
            let mut state = UiState {
                inputs: vec![ui_device(true, level, None)],
                outputs: vec![ui_device(true, -120.0, Some(50))],
                gains: Vec::new(),
                // 25 ms in the lane + 50 ms buffer = 75 ms = 1.5 snapshots.
                lanes: vec![vec![UiLane {
                    fill_ms: 25.0,
                    ..UiLane::default()
                }]],
            };
            delay.apply(&mut state);
            seen.push(state.inputs[0].level_db);
        }
        // Halfway between the last two levels once the history is deep enough.
        assert_eq!(seen, [-10.0, -10.0, -15.0, -25.0]);
    }

    #[test]
    fn input_delay_is_measured_from_the_output_levels() {
        use super::UiLane;
        // The output repeats the input 3 snapshots (150 ms) later, while the
        // queue and buffer say 0: the measurement must win.
        let raw = |t: usize| -> f32 {
            let v = ((t * 37 + 11) % 17) as f32 / 17.0;
            -50.0 + 40.0 * v
        };
        let mut delay = LevelDelay::default();
        let (mut shown, mut played) = (Vec::new(), Vec::new());
        for t in 0..160 {
            let out = if t >= 3 { raw(t - 3) } else { -120.0 };
            let mut state = UiState {
                inputs: vec![ui_device(true, raw(t), None)],
                outputs: vec![ui_device(true, out, Some(0))],
                gains: vec![vec![Gain {
                    db: 0.0,
                    muted: false,
                    channel: None,
                }]],
                lanes: vec![vec![UiLane::default()]],
            };
            delay.apply(&mut state);
            shown.push(state.inputs[0].level_db);
            played.push(state.outputs[0].level_db);
        }
        // Once measured, the shown input lines up with the output.
        for t in 140..160 {
            assert!(
                (shown[t] - played[t]).abs() < 1.5,
                "t={t} shown={} played={}",
                shown[t],
                played[t]
            );
        }
    }

    #[test]
    fn every_input_gets_its_own_delay() {
        use super::UiLane;
        // A device reaches the output 2 snapshots later, a program 6: each
        // meter must line up with the output on its own.
        let raw = |t: usize, seed: usize| -> f32 {
            let v = ((t * 37 + seed * 7 + 11) % 17) as f32 / 17.0;
            -50.0 + 40.0 * v
        };
        let mut delay = LevelDelay::default();
        let (mut dev, mut prog, mut out_dev, mut out_prog) = (vec![], vec![], vec![], vec![]);
        for t in 0..200 {
            // Two outputs: the device plays on the first, the program on the
            // second.
            let o0 = if t >= 2 { raw(t - 2, 0) } else { -120.0 };
            let o1 = if t >= 6 { raw(t - 6, 1) } else { -120.0 };
            let g = |on: bool| Gain {
                db: if on { 0.0 } else { -120.0 },
                muted: !on,
                channel: None,
            };
            let mut state = UiState {
                inputs: vec![
                    ui_device(true, raw(t, 0), None),
                    ui_device(true, raw(t, 1), None),
                ],
                outputs: vec![ui_device(true, o0, Some(0)), ui_device(true, o1, Some(0))],
                gains: vec![vec![g(true), g(false)], vec![g(false), g(true)]],
                lanes: vec![vec![UiLane::default(); 2]; 2],
            };
            delay.apply(&mut state);
            dev.push(state.inputs[0].level_db);
            prog.push(state.inputs[1].level_db);
            out_dev.push(o0);
            out_prog.push(o1);
        }
        for t in 180..200 {
            assert!((dev[t] - out_dev[t]).abs() < 1.5, "device t={t}");
            assert!((prog[t] - out_prog[t]).abs() < 1.5, "program t={t}");
        }
    }

    #[test]
    fn remote_note_shows_the_new_state() {
        use super::{show_osd, OsdFor};
        use crate::config::{Config, InputEntry, OutputEntry};
        use crate::Host;
        use std::sync::Mutex;
        #[derive(Default)]
        struct Rec(Mutex<Vec<(String, String, Option<f32>)>>);
        impl Host for Rec {
            fn state(&self, _: UiState) {}
            fn notice(&self, _: super::Notice) {}
            fn visible(&self) -> bool {
                true
            }
            fn osd(&self, label: &str, text: &str, level: Option<f32>) {
                self.0
                    .lock()
                    .unwrap()
                    .push((label.into(), text.into(), level));
            }
        }
        let mut config = Config::default();
        config.inputs.push(InputEntry {
            label: "Mikro".into(),
            device: String::new(),
            fx: Default::default(),
            duck: Default::default(),
            muted: false,
        });
        config.outputs.push(OutputEntry {
            label: "Box".into(),
            device: String::new(),
            buffer_ms: 30,
            master: Default::default(),
            release_secs: 30,
        });
        config.gains = vec![vec![Gain {
            db: -6.0,
            muted: false,
            channel: None,
        }]];
        let config = Mutex::new(config);
        let host = Rec::default();
        show_osd(&host, &config, OsdFor::Cell(0, 0));
        config.lock().unwrap().gains[0][0].muted = true;
        show_osd(&host, &config, OsdFor::Cell(0, 0));
        config.lock().unwrap().inputs[0].muted = true;
        show_osd(&host, &config, OsdFor::InputMute(0));
        // Unknown strips show nothing.
        show_osd(&host, &config, OsdFor::Master(7));
        let seen = host.0.lock().unwrap().clone();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0].0, "Mikro → Box");
        assert_eq!(seen[0].2, Some(-6.0));
        assert_eq!(seen[1].2, None);
        assert_eq!(seen[2].0, "Mikro");
        assert_eq!(seen[2].2, None);
    }

    #[test]
    fn osd_level_text() {
        assert!(osd_level(-6.0).ends_with("-6.0 dB"));
        assert!(osd_level(3.0).starts_with('+'));
        assert!(osd_level(-120.0).len() <= 4);
    }

    #[test]
    fn the_best_following_output_decides_the_delay() {
        use super::UiLane;
        // One input plays on two outputs: the first repeats it 4 snapshots
        // later, the second 9 snapshots later but mixed with other sound.
        let raw = |t: usize, seed: usize| -> f32 {
            let v = ((t * 37 + seed * 7 + 11) % 17) as f32 / 17.0;
            -50.0 + 40.0 * v
        };
        let mut delay = LevelDelay::default();
        let (mut shown, mut clean) = (vec![], vec![]);
        for t in 0..220 {
            let o0 = if t >= 4 { raw(t - 4, 0) } else { -120.0 };
            let o1 = if t >= 9 {
                0.5 * raw(t - 9, 0) + 0.5 * raw(t, 5)
            } else {
                -120.0
            };
            let g = Gain {
                db: 0.0,
                muted: false,
                channel: None,
            };
            let mut state = UiState {
                inputs: vec![ui_device(true, raw(t, 0), None)],
                outputs: vec![ui_device(true, o0, Some(0)), ui_device(true, o1, Some(0))],
                gains: vec![vec![g, g]],
                lanes: vec![vec![UiLane::default(); 2]],
            };
            delay.apply(&mut state);
            shown.push(state.inputs[0].level_db);
            clean.push(o0);
        }
        for t in 200..220 {
            assert!((shown[t] - clean[t]).abs() < 1.5, "t={t}");
        }
    }

    #[test]
    fn input_meter_shows_the_level_after_the_strip_fader() {
        use super::UiLane;
        let g = |db| Gain { db, muted: false, channel: None };
        let mut delay = LevelDelay::default();
        let mut state = UiState {
            inputs: vec![ui_device(true, -10.0, None)],
            outputs: vec![
                ui_device(true, -120.0, Some(0)),
                ui_device(true, -120.0, Some(0)),
            ],
            gains: vec![vec![g(-6.0), g(0.0)]],
            lanes: vec![vec![UiLane::default(); 2]],
        };
        delay.apply(&mut state);
        // Nothing measured yet: the loudest output counts.
        assert_eq!(state.inputs[0].level_db, -10.0);
        state.gains = vec![vec![g(-6.0), g(-3.0)]];
        state.inputs[0].level_db = -10.0;
        delay.apply(&mut state);
        assert_eq!(state.inputs[0].level_db, -13.0);
    }

    #[test]
    fn strip_step_moves_the_outputs_it_plays_on_together() {
        let g = |db, muted| Gain { db, muted, channel: None };
        let mut row = [g(0.0, false), g(-6.0, false), g(-3.0, true)];
        strip_step(&mut row, -2.0);
        assert_eq!(row.map(|g| g.db), [-2.0, -8.0, -3.0]);
        // Off: the first step up starts where a fader from -inf does.
        let mut row = [g(-120.0, false), g(-120.0, false)];
        strip_step(&mut row, 1.0);
        assert_eq!(row.map(|g| g.db), [-59.0, -59.0]);
        let mut row = [g(-58.0, false), g(-70.0, false)];
        strip_step(&mut row, -3.0);
        assert_eq!(row.map(|g| g.db), [-120.0, -120.0]);
    }

    #[test]
    fn explains_a_device_held_by_another_program() {
        let error = "Failed to initialize audio client: OS Error -2004287478 (FormatMessageW() returned error 317) (os error -2004287478)";
        assert!(explain(error, false).contains("Headset-Mikro"));
        assert!(explain(error, true).contains("Windows-Audio"));
        assert!(explain("something else", false).starts_with("something else."));
    }

    #[test]
    fn a_closed_program_is_not_reported() {
        assert!(program_gone("celltosingularity.exe läuft nicht mehr"));
        assert!(program_gone("celltosingularity.exe is no longer running"));
        assert!(program_gone("brave.exe spielt gerade keinen Ton ab"));
        assert!(!program_gone(
            "Aufnahme von brave.exe ist eben fehlgeschlagen"
        ));
    }

    #[test]
    fn skips_only_the_crashed_program() {
        assert!(skipped("app:spotify.exe", Some("Spotify.exe")));
        assert!(!skipped("app:discord.exe", Some("spotify.exe")));
        assert!(!skipped("spotify.exe", Some("spotify.exe")));
        assert!(!skipped("app:spotify.exe", None));
    }

    #[test]
    fn steps_stay_in_fader_range() {
        assert_eq!(step_db(0.0, 1.0), 1.0);
        assert_eq!(step_db(11.5, 1.0), 12.0);
        assert_eq!(step_db(-59.0, -2.0), -120.0);
        assert_eq!(step_db(-120.0, 1.0), -59.0);
        assert_eq!(step_db(-120.0, -1.0), -120.0);
    }
}
