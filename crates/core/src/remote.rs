//! Local control interface for the Stream Deck plugin (`streamdeck/`):
//! a WebSocket on 127.0.0.1 that speaks JSON, one thread per client.
//!
//! The server pushes `state` (labels, faders, presets) and `devices`
//! (Windows playback and recording devices) whenever they change; clients
//! send the requests in [`Request`].

use std::fs;
use std::io;
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::audio::OsdFor;
use tungstenite::handshake::server::{ErrorResponse, Request as Handshake, Response};
use tungstenite::http::StatusCode;
use tungstenite::{Message, WebSocket};

use crate::audio::Command;
use crate::config::{Config, Gain};
use crate::AppState;

/// Fixed so the plugin finds Faderust without setup.
pub const PORT: u16 = 47811;
pub const SOUNDLANE_PORT: u16 = 47813;
const PROTOCOL: u32 = 4;
/// Where the plugin's token file is read from, inside the config folder.
pub const TOKEN_FILE: &str = "remote.token";
/// A client must say hello within this long, or it is turned away.
const HELLO_WITHIN: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(50);
const DEVICES_EVERY: Duration = Duration::from_secs(2);
/// How often to look for icons of programs that have none yet.
const ICONS_EVERY: Duration = Duration::from_secs(5);

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Binding {
    slot: usize,
    device_id: String,
}

#[derive(Deserialize, Debug, PartialEq)]
struct Route {
    input: usize,
    output: usize,
    gain: Gain,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Request {
    SetGain {
        input: usize,
        output: usize,
        db: f32,
    },
    /// Moves a fader by `delta` dB.
    AddGain {
        input: usize,
        output: usize,
        delta: f32,
    },
    SetMuted {
        input: usize,
        output: usize,
        muted: bool,
    },
    ToggleMuted {
        input: usize,
        output: usize,
    },
    /// Moves an input's desk strip: every output it plays on, together.
    AddStripGain {
        input: usize,
        delta: f32,
    },
    /// Mutes an input everywhere; its routing (A1, A2 …) stays.
    SetInputMuted {
        input: usize,
        muted: bool,
    },
    SetMasterGain {
        output: usize,
        db: f32,
    },
    AddMasterGain {
        output: usize,
        delta: f32,
    },
    SetMasterMuted {
        output: usize,
        muted: bool,
    },
    LoadPreset {
        name: String,
    },
    SetDefaultDevice {
        id: String,
        #[serde(default)]
        communications: bool,
    },
    GetMixerDevices,
    SetVirtualCables {
        #[serde(rename = "requestId")]
        request_id: String,
        count: usize,
        #[serde(default)]
        repair: bool,
    },
    SetVirtualSpeaker {
        #[serde(rename = "requestId")]
        request_id: String,
        number: usize,
        enabled: bool,
    },
    StopVirtualCablesAndUninstallDriver {
        #[serde(rename = "requestId")]
        request_id: String,
    },
    PrepareTranslationCables {
        #[serde(rename = "requestId")]
        request_id: String,
    },
    SetRoutes {
        #[serde(rename = "requestId")]
        request_id: String,
        routes: Vec<Route>,
    },
    SetDeviceBindings {
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(default)]
        inputs: Vec<Binding>,
        #[serde(default)]
        outputs: Vec<Binding>,
    },
    /// First message of every client: plugin version and the token from
    /// `remote.token`, which only programs of this Windows user can read.
    Hello {
        plugin: String,
        #[serde(default)]
        token: String,
    },
}

/// Who is connected, for the plugin update in the settings.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Link {
    /// Clients that said hello with the right token.
    pub clients: usize,
    /// Version from the latest `hello`.
    pub version: Option<String>,
    /// A client was turned away since the last one got in: a plugin from
    /// before the token, or a wrong one.
    pub refused: bool,
}

/// Counts a signed-in client for as long as it lives.
struct Connected<'a>(&'a AppState);

impl<'a> Connected<'a> {
    fn new(state: &'a AppState, version: String) -> Self {
        let mut link = state.streamdeck.lock().unwrap_or_else(|e| e.into_inner());
        link.clients += 1;
        link.version = Some(version);
        link.refused = false;
        drop(link);
        Self(state)
    }
}

impl Drop for Connected<'_> {
    fn drop(&mut self) {
        let mut link = self.0.streamdeck.lock().unwrap_or_else(|e| e.into_inner());
        link.clients = link.clients.saturating_sub(1);
        if link.clients == 0 {
            link.version = None;
        }
    }
}

/// The token file's content: 32 random bytes as hex, created on first start.
/// The config folder belongs to the Windows user, so other users on the same
/// PC (who share `127.0.0.1`) cannot read it.
pub fn load_or_create_token(path: &Path) -> io::Result<String> {
    let valid = |t: &str| t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit());
    match fs::read_to_string(path) {
        Ok(text) if valid(text.trim()) => return Ok(text.trim().to_string()),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, &token)?;
    Ok(token)
}

/// Compares without stopping at the first difference. An empty token never
/// matches (no token file, no remote control).
pub fn token_matches(expected: &str, given: &str) -> bool {
    !expected.is_empty()
        && expected.len() == given.len()
        && expected
            .bytes()
            .zip(given.bytes())
            .fold(0, |diff, (a, b)| diff | (a ^ b))
            == 0
}

/// The plugin version of a valid hello, `None` for anything else.
fn authenticate(expected: &str, request: &Request) -> Option<String> {
    match request {
        Request::Hello { plugin, token } if token_matches(expected, token) => Some(plugin.clone()),
        _ => None,
    }
}

/// Whether `bundled` is a newer dotted version than `installed`
/// ("0.3.0.0" equals "0.3.0"). Anything unparsable counts as not newer.
pub fn is_newer(bundled: &str, installed: &str) -> bool {
    fn parts(v: &str) -> Option<Vec<u64>> {
        let mut parts = v
            .trim()
            .split('.')
            .map(|p| p.parse().ok())
            .collect::<Option<Vec<u64>>>()?;
        while parts.last() == Some(&0) {
            parts.pop();
        }
        Some(parts)
    }
    match (parts(bundled), parts(installed)) {
        (Some(b), Some(i)) => b > i,
        _ => false,
    }
}

#[derive(Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct State {
    protocol: u32,
    inputs: Vec<String>,
    /// The program (executable name, e.g. `spotify.exe`) of each input that
    /// takes one, `null` for devices.
    input_apps: Vec<Option<String>>,
    outputs: Vec<String>,
    input_devices: Vec<String>,
    output_devices: Vec<String>,
    /// `gains[input][output]`.
    gains: Vec<Vec<Gain>>,
    /// Mute of each whole input.
    input_muted: Vec<bool>,
    /// Master fader of each output.
    masters: Vec<Gain>,
    presets: Vec<String>,
    /// The preset the faders match right now.
    active_preset: Option<String>,
}

impl State {
    /// Whether `of(config)` would equal `self`, compared in place: no copy of
    /// the labels, presets or gain matrix on the 50 ms poll.
    fn matches(&self, config: &Config) -> bool {
        self.inputs
            .iter()
            .eq(config.inputs.iter().map(|i| &i.label))
            && self
                .input_apps
                .iter()
                .map(Option::as_deref)
                .eq(config.inputs.iter().map(|i| program_of(&i.device)))
            && self
                .outputs
                .iter()
                .eq(config.outputs.iter().map(|o| &o.label))
            && self.input_devices.iter().eq(config.inputs.iter().map(|i| &i.device))
            && self.output_devices.iter().eq(config.outputs.iter().map(|o| &o.device))
            && self.gains == config.gains
            && self
                .input_muted
                .iter()
                .eq(config.inputs.iter().map(|i| &i.muted))
            && self
                .masters
                .iter()
                .eq(config.outputs.iter().map(|o| &o.master))
            && self
                .presets
                .iter()
                .eq(config.presets.iter().map(|p| &p.name))
            && self.active_preset.as_deref()
                == config
                    .presets
                    .iter()
                    .find(|p| p.gains == config.gains)
                    .map(|p| p.name.as_str())
    }

    fn of(config: &Config) -> Self {
        Self {
            protocol: PROTOCOL,
            inputs: config.inputs.iter().map(|i| i.label.clone()).collect(),
            input_apps: config
                .inputs
                .iter()
                .map(|i| program_of(&i.device).map(str::to_string))
                .collect(),
            outputs: config.outputs.iter().map(|o| o.label.clone()).collect(),
            input_devices: config.inputs.iter().map(|i| i.device.clone()).collect(),
            output_devices: config.outputs.iter().map(|o| o.device.clone()).collect(),
            gains: config.gains.clone(),
            input_muted: config.inputs.iter().map(|i| i.muted).collect(),
            masters: config.outputs.iter().map(|o| o.master).collect(),
            presets: config.presets.iter().map(|p| p.name.clone()).collect(),
            active_preset: config
                .presets
                .iter()
                .find(|p| p.gains == config.gains)
                .map(|p| p.name.clone()),
        }
    }
}

/// The executable name behind a program input (`app:spotify.exe`).
fn program_of(device: &str) -> Option<&str> {
    device.strip_prefix("app:").filter(|exe| !exe.is_empty())
}

/// Icons of the programs the inputs take, as base64 PNGs by executable name.
/// Only found while the program runs; a found icon is kept.
type Icons = std::collections::BTreeMap<String, String>;

#[cfg(windows)]
fn find_icons(exes: &[String], icons: &mut Icons) {
    use base64::Engine as _;
    let Some(router) = crate::router() else {
        return;
    };
    let Ok(apps) = router.apps() else {
        return;
    };
    for exe in exes {
        if icons.contains_key(exe) {
            continue;
        }
        let png = apps
            .iter()
            .find(|a| a.exe.eq_ignore_ascii_case(exe))
            .and_then(|a| {
                a.pids
                    .iter()
                    .find_map(|&pid| faderust_engine::apps::icon::process_icon_png(pid))
            });
        if let Some(png) = png {
            icons.insert(
                exe.clone(),
                base64::engine::general_purpose::STANDARD.encode(png),
            );
        }
    }
}

#[cfg(not(windows))]
fn find_icons(_exes: &[String], _icons: &mut Icons) {}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Push<'a> {
    State(&'a State),
    Icons { icons: &'a Icons },
    Devices(&'a crate::WindowsAudio),
    MixerDevices(&'a crate::Devices),
    VirtualCables(&'a crate::cable::Status),
    PhysicalConnections { microphone: bool, speaker: bool },
    RoutesResult {
        #[serde(rename = "requestId")]
        request_id: &'a str,
        applied: bool,
        error: Option<String>,
    },
    DeviceBindingsResult {
        #[serde(rename = "requestId")]
        request_id: &'a str,
        applied: bool,
        error: Option<String>,
    },
    Error { message: String },
}

/// Starts listening; without the port (taken by something else) Faderust
/// runs on without remote control.
pub fn spawn(state: Arc<AppState>, managed: bool) {
    let port = if managed { SOUNDLANE_PORT } else { PORT };
    let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("remote control: port {port}: {e}");
            return;
        }
    };
    thread::Builder::new()
        .name("faderust-remote".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let state = Arc::clone(&state);
                let _ = thread::Builder::new()
                    .name("faderust-remote-client".into())
                    .spawn(move || {
                        if let Err(e) = serve(&state, stream, managed) {
                            eprintln!("remote control: {e}");
                        }
                    });
            }
        })
        .expect("spawn remote control thread");
}

/// Browsers always send an `Origin`; the Stream Deck plugin (Node.js) does
/// not. Refusing it keeps web pages from moving faders.
#[allow(clippy::result_large_err)] // signature set by tungstenite
fn check_origin(req: &Handshake, res: Response) -> Result<Response, ErrorResponse> {
    if req.headers().contains_key("origin") {
        let mut err = ErrorResponse::new(Some("browsers are not allowed".into()));
        *err.status_mut() = StatusCode::FORBIDDEN;
        return Err(err);
    }
    Ok(res)
}

fn serve(state: &AppState, stream: TcpStream, managed: bool) -> Result<(), Box<dyn std::error::Error>> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut ws = tungstenite::accept_hdr(stream, check_origin)?;
    ws.get_ref().set_read_timeout(Some(POLL))?;
    let started = Instant::now();
    // Set once the client has said hello with the right token; nothing is
    // sent to or taken from it before.
    let mut connected: Option<Connected> = None;

    let mut sent_state: Option<State> = None;
    let mut sent_devices = None;
    let mut devices_at: Option<Instant> = None;
    let mut icons = Icons::new();
    let mut sent_icons = Icons::new();
    let mut icons_at: Option<Instant> = None;
    loop {
        match ws.read() {
            Ok(Message::Text(text)) => {
                let request = serde_json::from_str::<Request>(&text);
                if connected.is_none() {
                    match request.ok().and_then(|r| authenticate(&state.token, &r)) {
                        Some(version) => connected = Some(Connected::new(state, version)),
                        None => return refuse(&mut ws, state),
                    }
                    continue;
                }
                let request = match request {
                    Ok(Request::GetMixerDevices) => {
                        match crate::get_devices() {
                            Ok(devices) => {
                                if managed {
                                    send(&mut ws, &Push::VirtualCables(&crate::cable::managed_status()))?;
                                    let (tx, rx) = std::sync::mpsc::channel();
                                    if crate::send(state, Command::PhysicalConnections(tx)).is_ok() {
                                        if let Ok((microphone, speaker)) = rx.recv_timeout(Duration::from_millis(350)) {
                                            send(&mut ws, &Push::PhysicalConnections { microphone, speaker })?;
                                        }
                                    }
                                }
                                send(&mut ws, &Push::MixerDevices(&devices))?;
                            }
                            Err(message) => send(&mut ws, &Push::Error { message })?,
                        }
                        continue;
                    }
                    Ok(Request::SetVirtualCables { request_id, count, repair }) if managed => {
                        let result = crate::configure_soundlane_cables(state, count, repair, false);
                        send(&mut ws, &Push::RoutesResult {
                            request_id: &request_id,
                            applied: result.is_ok(),
                            error: result.err(),
                        })?;
                        continue;
                    }
                    Ok(Request::StopVirtualCablesAndUninstallDriver { request_id }) if managed => {
                        let result = crate::configure_soundlane_cables(state, 0, false, true);
                        send(&mut ws, &Push::RoutesResult {
                            request_id: &request_id,
                            applied: result.is_ok(),
                            error: result.err(),
                        })?;
                        continue;
                    }
                    Ok(Request::SetVirtualSpeaker { request_id, number, enabled }) if managed => {
                        let result = crate::state::configure_soundlane_speaker(state, number, enabled);
                        send(&mut ws, &Push::RoutesResult {
                            request_id: &request_id,
                            applied: result.is_ok(),
                            error: result.err(),
                        })?;
                        continue;
                    }
                    Ok(Request::PrepareTranslationCables { request_id }) if !managed => {
                        let result = prepare_translation_cables(state);
                        send(&mut ws, &Push::RoutesResult {
                            request_id: &request_id,
                            applied: result.is_ok(),
                            error: result.err(),
                        })?;
                        continue;
                    }
                    Ok(Request::SetRoutes { request_id, routes }) => {
                        let result = set_routes(state, routes);
                        send(&mut ws, &Push::RoutesResult {
                            request_id: &request_id,
                            applied: result.is_ok(),
                            error: result.err(),
                        })?;
                        continue;
                    }
                    Ok(Request::SetDeviceBindings { request_id, inputs, outputs }) => {
                        let result = set_bindings(state, &inputs, &outputs);
                        send(&mut ws, &Push::DeviceBindingsResult {
                            request_id: &request_id,
                            applied: result.is_ok(),
                            error: result.err(),
                        })?;
                        continue;
                    }
                    other => other,
                };
                let result = request
                    .map_err(|e| format!("Unbekannte Anfrage: {e}"))
                    .and_then(|req| handle(state, req));
                match result {
                    // A new default device should show at once.
                    Ok(true) => devices_at = None,
                    Ok(false) => {}
                    Err(message) => send(&mut ws, &Push::Error { message })?,
                }
            }
            Ok(Message::Close(_)) => return Ok(()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                return Ok(())
            }
            Err(e) => return Err(e.into()),
        }

        if connected.is_none() {
            if started.elapsed() >= HELLO_WITHIN {
                return refuse(&mut ws, state);
            }
            continue;
        }

        let changed = {
            let config = state.config.lock().unwrap_or_else(|e| e.into_inner());
            if sent_state.as_ref().is_some_and(|s| s.matches(&config)) {
                None
            } else {
                Some(State::of(&config))
            }
        };
        if let Some(now) = changed {
            send(&mut ws, &Push::State(&now))?;
            sent_state = Some(now);
        }

        if icons_at.is_none_or(|t| t.elapsed() >= ICONS_EVERY) {
            icons_at = Some(Instant::now());
            let wanted: Vec<String> = sent_state
                .as_ref()
                .map(|s| s.input_apps.iter().flatten().cloned().collect())
                .unwrap_or_default();
            if wanted.iter().any(|exe| !icons.contains_key(exe)) {
                find_icons(&wanted, &mut icons);
            }
            if icons != sent_icons {
                send(&mut ws, &Push::Icons { icons: &icons })?;
                sent_icons = icons.clone();
            }
        }

        if devices_at.is_none_or(|t| t.elapsed() >= DEVICES_EVERY) {
            devices_at = Some(Instant::now());
            match crate::windows_audio() {
                Ok(devices) if sent_devices.as_ref() != Some(&devices) => {
                    send(&mut ws, &Push::Devices(&devices))?;
                    sent_devices = Some(devices);
                }
                Ok(_) => {}
                Err(e) => eprintln!("remote control: devices: {e}"),
            }
        }
    }
}

/// Tells a client without a valid hello why it is dropped, and notes it for
/// the settings ("plugin needs an update").
fn refuse(
    ws: &mut WebSocket<TcpStream>,
    state: &AppState,
) -> Result<(), Box<dyn std::error::Error>> {
    state
        .streamdeck
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .refused = true;
    let _ = send(
        ws,
        &Push::Error {
            message: faderust_engine::lang::tr(
                "Nicht angemeldet. Das Plugin in Faderust unter „Geräte“ aktualisieren.",
                "Not signed in. Update the plugin in Faderust under “Devices”.",
            ),
        },
    );
    let _ = ws.close(None);
    Ok(())
}

/// Carries out one request; `true` when the Windows devices changed.
fn handle(state: &AppState, req: Request) -> Result<bool, String> {
    // The on-screen note for requests that set a value (dials and steps
    // show theirs in the audio thread).
    let note = match &req {
        Request::SetGain { input, output, .. } | Request::SetMuted { input, output, .. } => {
            Some(OsdFor::Cell(*input, *output))
        }
        Request::SetInputMuted { input, .. } => Some(OsdFor::InputMute(*input)),
        Request::SetMasterGain { output, .. } => Some(OsdFor::Master(*output)),
        Request::SetMasterMuted { output, .. } => Some(OsdFor::MasterMute(*output)),
        _ => None,
    };
    let cmd = match req {
        Request::SetGain { input, output, db } => Command::SetGain(input, output, db),
        Request::AddGain {
            input,
            output,
            delta,
        } => Command::AddGain(input, output, delta),
        Request::SetMuted {
            input,
            output,
            muted,
        } => Command::SetMuted(input, output, muted),
        Request::ToggleMuted { input, output } => Command::ToggleMuted(input, output),
        Request::AddStripGain { input, delta } => Command::AddStripGain(input, delta),
        Request::SetInputMuted { input, muted } => Command::SetInputMuted(input, muted),
        Request::SetMasterGain { output, db } => Command::SetMasterGain(output, db),
        Request::AddMasterGain { output, delta } => Command::AddMasterGain(output, delta),
        Request::SetMasterMuted { output, muted } => Command::SetMasterMuted(output, muted),
        Request::LoadPreset { name } => {
            crate::apply_preset(state, &name)?;
            let _ = crate::send(
                state,
                Command::Osd(OsdFor::Text(
                    faderust_engine::lang::tr("Preset", "Preset"),
                    name,
                )),
            );
            return Ok(false);
        }
        Request::SetDefaultDevice { id, communications } => {
            crate::set_default(&id, communications)?;
            let _ = crate::send(
                state,
                Command::Osd(OsdFor::Text(
                    faderust_engine::lang::tr("Standardgerät", "Default device"),
                    faderust_engine::lang::tr("umgestellt", "changed"),
                )),
            );
            return Ok(true);
        }
        Request::GetMixerDevices | Request::SetVirtualCables { .. } | Request::SetVirtualSpeaker { .. } | Request::StopVirtualCablesAndUninstallDriver { .. } | Request::PrepareTranslationCables { .. } | Request::SetDeviceBindings { .. } | Request::SetRoutes { .. } => {
            return Err("Unexpected mixer request".into());
        }
        Request::Hello { plugin, .. } => {
            state
                .streamdeck
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .version = Some(plugin);
            return Ok(false);
        }
    };
    crate::send(state, cmd)?;
    if let Some(note) = note {
        let _ = crate::send(state, Command::Osd(note));
    }
    Ok(false)
}

fn prepare_translation_cables(state: &AppState) -> Result<(), String> {
    use crate::config::{InputEntry, OutputEntry};

    if !crate::cable::status(4).installed {
        return Err("Set up the four Faderust virtual cables in Devices first".into());
    }
    crate::set_usb_cable_count(4, state)?;
    crate::set_usb_cable(true, state)?;
    let started = Instant::now();
    let (inputs, outputs) = loop {
        let devices = crate::get_devices()?;
        let inputs = [1, 3].map(|number| cable_device(&devices.inputs, number).cloned());
        let outputs = [2, 4].map(|number| cable_device(&devices.outputs, number).cloned());
        if let ([Some(first), Some(third)], [Some(second), Some(fourth)]) = (inputs, outputs) {
            break ([first, third], [second, fourth]);
        }
        if started.elapsed() >= Duration::from_secs(24) {
            return Err("Windows did not attach all four Faderust cables".into());
        }
        thread::sleep(Duration::from_millis(400));
    };
    crate::edit_device_config(state, |config| {
        let muted = Gain { muted: true, ..Gain::default() };
        for device in inputs {
            if config.inputs.iter().any(|input| input.device == device.id || input.device == device.name) {
                continue;
            }
            config.inputs.push(InputEntry {
                device: device.id, label: device.name, fx: Default::default(), duck: Default::default(), muted: false,
            });
            config.gains.push(vec![muted; config.outputs.len()]);
            for preset in &mut config.presets {
                preset.gains.push(vec![muted; config.outputs.len()]);
            }
        }
        for device in outputs {
            if config.outputs.iter().any(|output| output.device == device.id || output.device == device.name) {
                continue;
            }
            config.outputs.push(OutputEntry {
                device: device.id, label: device.name, buffer_ms: 40, master: Default::default(), release_secs: 0,
            });
            for row in config.gains.iter_mut().chain(config.presets.iter_mut().flat_map(|preset| &mut preset.gains)) {
                row.push(muted);
            }
        }
        Ok(())
    })
}

fn cable_device(devices: &[crate::Device], number: u8) -> Option<&crate::Device> {
    let numbered = format!("faderust cable {number}");
    devices.iter().find(|device| {
        crate::names::own_cable(&device.name)
            .is_some_and(|tag| tag == numbered || (number == 1 && tag == "faderust cable"))
    })
}

fn set_routes(state: &AppState, routes: Vec<Route>) -> Result<(), String> {
    crate::state::update_config(state, |config| {
        let mut seen = std::collections::BTreeSet::new();
        for route in routes {
            if !seen.insert((route.input, route.output)) || !route.gain.db.is_finite() {
                return Err("Duplicate or invalid mixer route".into());
            }
            let gain = config.gains.get_mut(route.input)
                .and_then(|row| row.get_mut(route.output))
                .ok_or_else(|| "Mixer route does not exist".to_string())?;
            *gain = route.gain;
        }
        Ok(())
    })?;
    crate::send(state, Command::ApplyGains)
}

fn set_bindings(state: &AppState, inputs: &[Binding], outputs: &[Binding]) -> Result<(), String> {
    if inputs.is_empty() && outputs.is_empty() {
        return Err("No mixer bindings requested".into());
    }
    let devices = crate::get_devices()?;
    crate::state::update_config(state, |config| {
        bind_slots(inputs, &devices.inputs, config.inputs.iter_mut().map(|i| &mut i.device))?;
        bind_slots(outputs, &devices.outputs, config.outputs.iter_mut().map(|o| &mut o.device))
    })?;
    let (send, receive) = std::sync::mpsc::channel();
    crate::send(state, Command::ReconfigureReport(send))?;
    let snapshot = receive.recv_timeout(Duration::from_secs(10))
        .map_err(|_| "The audio engine did not confirm the new devices".to_string())?;
    for (role, bindings, slots) in [("microphone", inputs, &snapshot.inputs), ("speaker", outputs, &snapshot.outputs)] {
        for binding in bindings {
            let open = slots.get(binding.slot).is_some_and(|slot| {
                slot.device == binding.device_id && (slot.connected || binding.device_id.is_empty())
            });
            if !open {
                return Err(format!("Could not open {role} at mixer slot {}", binding.slot + 1));
            }
        }
    }
    Ok(())
}

fn bind_slots<'a>(
    bindings: &[Binding],
    devices: &[crate::Device],
    slots: impl Iterator<Item = &'a mut String>,
) -> Result<(), String> {
    let mut slots: Vec<_> = slots.collect();
    let mut seen = std::collections::BTreeSet::new();
    for binding in bindings {
        if !seen.insert(binding.slot) {
            return Err(format!("Mixer slot {} was specified twice", binding.slot + 1));
        }
        if !binding.device_id.is_empty() && !devices.iter().any(|device| device.id == binding.device_id) {
            return Err("The requested audio device is unavailable".into());
        }
        let slot = slots.get_mut(binding.slot)
            .ok_or_else(|| format!("Mixer slot {} does not exist", binding.slot + 1))?;
        **slot = binding.device_id.clone();
    }
    Ok(())
}

fn send(ws: &mut WebSocket<TcpStream>, push: &Push) -> Result<(), Box<dyn std::error::Error>> {
    ws.send(Message::text(serde_json::to_string(push)?))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixer_binding_uses_exact_ids_and_bounds_checks_slots() {
        let devices = vec![crate::Device { id: "wasapi:id".into(), name: "Headset".into() }];
        let mut slots = vec!["Default".to_owned()];
        let binding = |slot, id: &str| Binding { slot, device_id: id.into() };
        assert!(bind_slots(&[binding(1, "wasapi:id")], &devices, slots.iter_mut()).is_err());
        assert!(bind_slots(&[binding(0, "Headset")], &devices, slots.iter_mut()).is_err());
        assert_eq!(slots[0], "Default");
        assert!(bind_slots(&[binding(0, "wasapi:id")], &devices, slots.iter_mut()).is_ok());
        assert_eq!(slots[0], "wasapi:id");
    }

    #[test]
    fn state_matches_tracks_the_config() {
        let mut config = Config::default();
        let state = State::of(&config);
        assert!(state.matches(&config));
        config.presets.push(crate::config::Preset {
            name: "A".into(),
            gains: config.gains.clone(),
        });
        assert!(!state.matches(&config));
        let state = State::of(&config);
        assert!(state.matches(&config));
        assert_eq!(state.active_preset.as_deref(), Some("A"));
    }

    #[test]
    fn parses_requests() {
        let parse = |s| serde_json::from_str::<Request>(s).unwrap();
        assert_eq!(
            parse(r#"{"type":"addGain","input":1,"output":0,"delta":-2}"#),
            Request::AddGain {
                input: 1,
                output: 0,
                delta: -2.0
            }
        );
        assert_eq!(
            parse(r#"{"type":"setDefaultDevice","id":"{0.0.0}"}"#),
            Request::SetDefaultDevice {
                id: "{0.0.0}".into(),
                communications: false
            }
        );
        assert_eq!(
            parse(r#"{"type":"addStripGain","input":2,"delta":1}"#),
            Request::AddStripGain {
                input: 2,
                delta: 1.0
            }
        );
        assert_eq!(
            parse(r#"{"type":"setMasterMuted","output":0,"muted":true}"#),
            Request::SetMasterMuted {
                output: 0,
                muted: true
            }
        );
        assert!(serde_json::from_str::<Request>(r#"{"type":"format"}"#).is_err());
    }

    #[test]
    fn compares_plugin_versions() {
        assert!(is_newer("0.4.6", "0.4.5"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("0.3.1.0", "0.3.0.0"));
        assert!(!is_newer("0.3.0", "0.3.0.0"));
        assert!(!is_newer("0.3.0", "0.3.1"));
        assert!(!is_newer("", "0.3.0"));
        assert!(!is_newer("0.3.0", "dev"));
    }

    #[test]
    fn parses_hello() {
        let hello =
            serde_json::from_str::<Request>(r#"{"type":"hello","plugin":"0.3.1.0","token":"ab"}"#);
        assert_eq!(
            hello.unwrap(),
            Request::Hello {
                plugin: "0.3.1.0".into(),
                token: "ab".into()
            }
        );
        // A hello without a token parses, and is turned away later.
        let old = serde_json::from_str::<Request>(r#"{"type":"hello","plugin":"0.3.0.0"}"#);
        assert!(matches!(old.unwrap(), Request::Hello { token, .. } if token.is_empty()));
    }

    #[test]
    fn token_must_match_exactly() {
        assert!(token_matches("abc123", "abc123"));
        assert!(!token_matches("abc123", "abc124"));
        assert!(!token_matches("abc123", "abc12"));
        assert!(!token_matches("abc123", ""));
        // No token file, no remote control.
        assert!(!token_matches("", ""));
    }

    #[test]
    fn only_a_hello_with_the_token_signs_in() {
        let hello = |token: &str| Request::Hello {
            plugin: "0.3.1.0".into(),
            token: token.into(),
        };
        assert_eq!(
            authenticate("secret", &hello("secret")).as_deref(),
            Some("0.3.1.0")
        );
        assert_eq!(authenticate("secret", &hello("wrong")), None);
        assert_eq!(authenticate("secret", &hello("")), None);
        let gain = Request::SetGain {
            input: 0,
            output: 0,
            db: 0.0,
        };
        assert_eq!(authenticate("secret", &gain), None);
    }

    #[test]
    fn token_file_is_created_once_and_kept() {
        let dir = std::env::temp_dir().join(format!("faderust-token-{}", std::process::id()));
        let path = dir.join(TOKEN_FILE);
        let _ = fs::remove_dir_all(&dir);

        let first = load_or_create_token(&path).unwrap();
        assert_eq!(first.len(), 64);
        assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(load_or_create_token(&path).unwrap(), first);

        // Garbage is replaced by a fresh token.
        fs::write(&path, "not a token").unwrap();
        let second = load_or_create_token(&path).unwrap();
        assert_ne!(second, first);
        assert_eq!(fs::read_to_string(&path).unwrap(), second);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_browsers() {
        use tungstenite::client::IntoClientRequest;

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            (0..2)
                .map(|_| {
                    let (stream, _) = listener.accept().unwrap();
                    tungstenite::accept_hdr(stream, check_origin).is_ok()
                })
                .collect::<Vec<_>>()
        });
        let connect = |origin: Option<&str>| {
            let mut req = format!("ws://{addr}").into_client_request().unwrap();
            if let Some(o) = origin {
                req.headers_mut().insert("origin", o.parse().unwrap());
            }
            tungstenite::client(req, TcpStream::connect(addr).unwrap()).is_ok()
        };
        assert!(connect(None));
        assert!(!connect(Some("https://example.com")));
        assert_eq!(server.join().unwrap(), [true, false]);
    }

    #[test]
    fn program_inputs_name_their_executable() {
        assert_eq!(program_of("app:spotify.exe"), Some("spotify.exe"));
        assert_eq!(program_of("USB Mikro"), None);
        assert_eq!(program_of("app:"), None);
    }

    #[test]
    fn state_lists_labels_and_presets() {
        let config = Config {
            inputs: vec![crate::config::InputEntry {
                label: "Mikro".into(),
                device: "USB".into(),
                fx: Default::default(),
                duck: Default::default(),
                muted: false,
            }],
            outputs: vec![crate::config::OutputEntry {
                label: "PS5".into(),
                device: "PS5".into(),
                buffer_ms: 60,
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
        .normalized();
        let json = serde_json::to_value(Push::State(&State::of(&config))).unwrap();
        assert_eq!(json["type"], "state");
        assert_eq!(json["inputs"][0], "Mikro");
        assert_eq!(json["inputApps"][0], serde_json::Value::Null);
        assert_eq!(json["gains"][0][0]["db"], 0.0);
        assert_eq!(json["inputMuted"][0], false);
        assert_eq!(json["masters"][0]["db"], 0.0);
        assert_eq!(json["activePreset"], serde_json::Value::Null);

        let mut config = config;
        config.save_preset("Spielen");
        let json = serde_json::to_value(Push::State(&State::of(&config))).unwrap();
        assert_eq!(json["presets"][0], "Spielen");
        assert_eq!(json["activePreset"], "Spielen");
    }
}
