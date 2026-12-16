//! Faderust's own virtual cable: a USB sound card served over USB/IP by
//! [`faderust_usbcable`], so no audio driver of ours is needed. Windows
//! attaches it through usbip-win2 (BSD-2, signed by Microsoft), which a
//! one-time setup installs (without an entry of its own in Windows' app list)
//! together with scheduled tasks that attach the cables without asking for
//! administrator rights again. Faderust can remove it all again.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use faderust_usbcable::device::{CableBrand, MAX_CABLES};
use faderust_usbcable::server::{Server, Stopper, DEFAULT_PORT};
use serde::Serialize;

use crate::log;

pub const MAX_SOUNDLANE_CABLES: usize = 2;

/// Name of the scheduled task that attaches cable `cable` (counted from 0).
#[cfg_attr(not(windows), allow(dead_code))]
fn task_name(cable: usize, brand: CableBrand) -> String {
    if brand == CableBrand::Soundlane {
        return format!("Soundlane Virtual {}", cable + 1);
    }
    match cable {
        0 => "Faderust Cable".to_string(),
        n => format!("Faderust Cable {}", n + 1),
    }
}

/// How long a look at the scheduled tasks stays valid.
const INSTALLED_FOR: Duration = Duration::from_secs(30);
/// How often the watcher attaches a cable that is not attached.
const REATTACH_EVERY: Duration = Duration::from_secs(10);

/// The server's stopper and the number of cables it offers.
static RUNNING: Mutex<Option<(Stopper, CableBrand)>> = Mutex::new(None);
/// Last answer of [`installed`]: when, for how many cables, and the result.
static INSTALLED: Mutex<Option<(Instant, usize, CableBrand, bool)>> = Mutex::new(None);
/// Number of the server run that is current; a watcher of an older one ends.
static GENERATION: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// Only Windows can attach the cable.
    pub supported: bool,
    /// usbip-win2 and the attach task are installed.
    pub installed: bool,
    /// The cable's server is running.
    pub running: bool,
    /// Number of cables on offer (while running, else the configured one).
    pub count: usize,
    /// For each cable: a host is attached to it.
    pub attached: Vec<bool>,
}

/// Number of cables from the configuration, kept within the limits.
pub fn clamp_count(count: u8) -> usize {
    (count as usize).clamp(1, MAX_CABLES)
}

pub fn status(configured: u8) -> Status {
    status_for(clamp_count(configured), CableBrand::Faderust)
}

pub fn managed_status() -> Status {
    status_for(0, CableBrand::Soundlane)
}

fn status_for(configured: usize, brand: CableBrand) -> Status {
    let running = RUNNING.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let count = running.as_ref().map_or(configured, |(s, _)| s.count());
    Status {
        supported: cfg!(windows),
        installed: count != 0 && installed(count, brand),
        running: running.is_some(),
        count,
        attached: (0..count)
            .map(|i| running.as_ref().is_some_and(|(s, _)| s.attached(i)))
            .collect(),
    }
}

/// Binds the server's port; a server that was stopped a moment ago may
/// still hold it.
fn bind(count: usize, brand: CableBrand) -> Result<Server, String> {
    let mut last = None;
    for _ in 0..10 {
        match Server::bind_with_brand(DEFAULT_PORT, count, brand) {
            Ok(server) => return Ok(server),
            Err(e) => last = Some(e),
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(format!(
        "{} {DEFAULT_PORT}: {}",
        faderust_engine::lang::tr("Port belegt:", "Port in use:"),
        last.map(|e| e.to_string()).unwrap_or_default()
    ))
}

/// How often the cables' gaps are looked at.
const GAP_REPORT_EVERY: Duration = Duration::from_secs(30);

/// A 24-bit peak in dBFS, "-" when silent.
fn peak_db(peak: u32) -> String {
    if peak == 0 {
        return "-".to_string();
    }
    format!("{:.1} dB", 20.0 * (peak as f32 / (1 << 23) as f32).log10())
}

/// Writes a line for every cable that carried sound (or gaps) since the last
/// look: the loudest sample going in and coming out, gaps in the sound (the
/// wire ran dry) and dropped audio (it overflowed), until the server is
/// replaced. Gaps and drops are what a call hears as crackling, a peak near
/// 0 dB as distortion. Only while the debug mode is on.
fn report_gaps(generation: u64, rings: &[std::sync::Arc<faderust_usbcable::ring::Ring>]) {
    let mut seen = vec![(0u64, 0u64, 0u64); rings.len()];
    while GENERATION.load(Ordering::SeqCst) == generation {
        std::thread::sleep(GAP_REPORT_EVERY);
        for (cable, (ring, last)) in rings.iter().zip(&mut seen).enumerate() {
            let now = (
                ring.written.load(Ordering::Relaxed),
                ring.underruns.load(Ordering::Relaxed),
                ring.dropped.load(Ordering::Relaxed),
            );
            let (peak_in, peak_out) = ring.take_peaks();
            // Without sound written there is nothing to run dry.
            let flowing = now.0 != last.0;
            let broken = now.1 != last.1 || now.2 != last.2;
            // Silence on both sides is not worth a line.
            if log::debug() && flowing && (broken || peak_in > 0 || peak_out > 0) {
                log::write(&format!(
                    "USB-Kabel {}: Spitze ein {}, aus {}, {} Lücken, {} Bytes verworfen (letzte {} s)",
                    cable + 1,
                    peak_db(peak_in),
                    peak_db(peak_out),
                    now.1 - last.1,
                    now.2 - last.2,
                    GAP_REPORT_EVERY.as_secs()
                ));
            }
            *last = now;
        }
    }
}

/// Starts the server for `count` cables (and its attach watcher) unless it
/// runs.
pub fn start(count: usize) -> Result<(), String> {
    start_for(count, CableBrand::Faderust)
}

pub fn start_managed(count: usize) -> Result<(), String> {
    start_for(count.min(MAX_SOUNDLANE_CABLES), CableBrand::Soundlane)
}

fn start_for(count: usize, brand: CableBrand) -> Result<(), String> {
    let count = count.clamp(1, MAX_CABLES);
    let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((server, existing_brand)) = running.as_ref() {
        if *existing_brand != brand {
            return Err("The virtual audio service is already in use".into());
        }
        server.resize(count);
        return Ok(());
    }
    let server = bind(count, brand)?;
    let stopper = server.stopper();
    let rings: Vec<_> = (0..MAX_CABLES).map(|cable| server.ring(cable)).collect();
    log::write(&format!("USB-Kabel gestartet ({count})"));
    std::thread::Builder::new()
        .name("faderust-usbcable".into())
        .spawn(move || {
            if let Err(e) = server.run() {
                log::write(&format!("USB-Kabel beendet: {e}"));
            }
        })
        .map_err(|e| e.to_string())?;
    *running = Some((stopper.clone(), brand));
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::Builder::new()
        .name("faderust-usbcable-stats".into())
        .spawn(move || report_gaps(generation, &rings))
        .map_err(|e| e.to_string())?;
    std::thread::Builder::new()
        .name("faderust-usbcable-attach".into())
        .spawn(move || {
            // Attaches now, and again whenever the host dropped a cable
            // (sleep, a restart of the audio service).
            while GENERATION.load(Ordering::SeqCst) == generation {
                attach_missing(&stopper, brand);

                std::thread::sleep(REATTACH_EVERY);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn stop() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
    let stopper = RUNNING.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some((stopper, _)) = stopper {
        stopper.stop();
        log::write("USB-Kabel gestoppt");
    }
}

#[cfg(windows)]
mod sys {
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::Command;

    use super::{task_name, CableBrand, MAX_CABLES};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub fn usbip() -> PathBuf {
        PathBuf::from(
            std::env::var_os("ProgramFiles").unwrap_or_else(|| "C:\\Program Files".into()),
        )
        .join("USBip")
        .join("usbip.exe")
    }

    fn hidden(program: &str) -> Command {
        let mut c = Command::new(program);
        c.creation_flags(CREATE_NO_WINDOW);
        c
    }

    /// usbip-win2's entry in Windows' app list is still shown, i.e. it was
    /// installed before Faderust started hiding it. Running the setup again
    /// marks it as a system component.
    fn entry_visible() -> bool {
        const ROOTS: [&str; 2] = [
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            r"HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ];
        ROOTS.iter().any(|root| {
            let Ok(found) = hidden("reg")
                .args(["query", root, "/s", "/f", "USBip", "/d"])
                .output()
            else {
                return false;
            };
            let found = String::from_utf8_lossy(&found.stdout);
            let mut keys: Vec<&str> = found
                .lines()
                .map(str::trim)
                .filter(|l| l.starts_with("HKEY_"))
                .collect();
            keys.dedup();
            keys.into_iter().any(|key| {
                !hidden("reg")
                    .args(["query", key, "/v", "SystemComponent"])
                    .output()
                    .is_ok_and(|o| o.status.success())
            })
        })
    }

    /// usbip-win2 is installed and the tasks of the first `count` cables exist.
    pub fn installed(count: usize, brand: CableBrand) -> bool {
        usbip().exists()
            && (brand == CableBrand::Soundlane || !entry_visible())
            && (0..count.min(MAX_CABLES)).all(|i| {
                hidden("schtasks")
                    .args(["/query", "/tn", &task_name(i, brand)])
                    .output()
                    .is_ok_and(|o| o.status.success())
            })
    }

    pub fn attach(cable: usize, brand: CableBrand) {
        let _ = hidden("schtasks")
            .args(["/run", "/tn", &task_name(cable, brand)])
            .output();
    }

    /// Powershell file that installs usbip-win2 and registers the task.
    /// Runs elevated; writes what went wrong to `result.txt` next to it.
    const SCRIPT: &str = include_str!("cable-setup.ps1");

    const MANAGED_SCRIPT: &str = include_str!("soundlane-cable.ps1");

    pub fn run_script(action: &str) -> Result<(), String> {
        launch_script("faderust-cable-setup", SCRIPT, action, MAX_CABLES, None)
    }

    pub fn run_managed_script(action: &str, count: usize) -> Result<(), String> {
        launch_script("soundlane-cable-setup", MANAGED_SCRIPT, action, count, Some(std::process::id()))
    }

    fn launch_script(name: &str, source: &str, action: &str, count: usize, engine_pid: Option<u32>) -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let script = dir.join("setup.ps1");
        // Windows PowerShell 5 reads a file without byte order mark as ANSI.
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(source.as_bytes());
        std::fs::write(&script, bytes).map_err(|e| e.to_string())?;
        let user = format!(
            "{}\\{}",
            std::env::var("USERDOMAIN").unwrap_or_default(),
            std::env::var("USERNAME").unwrap_or_default()
        );
        let quote = |s: &str| s.replace('\'', "''");
        let engine_argument = engine_pid.map_or_else(String::new, |pid| format!(",'{pid}'"));
        let command = format!(
            "$p = Start-Process powershell -Verb RunAs -Wait -PassThru -WindowStyle Hidden \
             -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','\"{}\"','\"{}\"','{}','{}'{engine_argument}; \
             exit $p.ExitCode",
            quote(&script.to_string_lossy()),
            quote(&user),
            count,
            quote(action)
        );
        let output = hidden("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &command])
            .output()
            .map_err(|e| e.to_string())?;
        let why = std::fs::read_to_string(dir.join("result.txt")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        if output.status.success() {
            return Ok(());
        }
        Err(if why.trim().is_empty() {
            // Declining the administrator prompt ends up here.
            let stderr = String::from_utf8_lossy(&output.stderr);
            stderr.trim().to_string()
        } else {
            why.trim().to_string()
        })
    }
}

#[cfg(not(windows))]
mod sys {
    use super::CableBrand;

    pub fn installed(_count: usize, _brand: CableBrand) -> bool {
        false
    }
    pub fn attach(_cable: usize, _brand: CableBrand) {}

    pub fn run_managed_script(_action: &str, _count: usize) -> Result<(), String> {
        Err("Virtual audio cables are only available on Windows".into())
    }
    pub fn run_script(_action: &str) -> Result<(), String> {
        Err(faderust_engine::lang::tr(
            "Das USB-Kabel gibt es nur unter Windows.",
            "The USB cable is only available on Windows.",
        ))
    }
}

/// Whether the cables can be attached: usbip-win2 and the tasks are there.
/// Looked at every 30 s at most, since it starts a process per cable.
fn installed(count: usize, brand: CableBrand) -> bool {
    let mut last = INSTALLED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, n, current_brand, answer)) = *last {
        if n == count && current_brand == brand && at.elapsed() < INSTALLED_FOR {
            return answer;
        }
    }
    let answer = sys::installed(count, brand);
    *last = Some((Instant::now(), count, brand, answer));
    answer
}

fn attach_missing(stopper: &Stopper, brand: CableBrand) {
    if installed(stopper.count(), brand) {
        for cable in 0..stopper.count() {
            if !stopper.attached(cable) {
                sys::attach(cable, brand);
            }
        }
    }
}

pub fn configure_managed(count: usize, repair: bool, uninstall_driver: bool) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("Virtual audio cables are only available on Windows".into());
    }
    if count > MAX_SOUNDLANE_CABLES {
        return Err("Choose up to two virtual cables".into());
    }
    if uninstall_driver {
        if count != 0 || repair {
            return Err("The USB/IP driver can only be uninstalled when stopping all cables".into());
        }
        // Keep serving the cables until Windows has accepted the uninstall. A
        // shared driver refusal must leave the current USB/IP sessions intact.
        sys::run_managed_script("uninstall", 0)?;
        stop();
        *INSTALLED.lock().unwrap_or_else(|e| e.into_inner()) = None;
        return Ok(());
    }
    if repair || count == 0 {
        stop();
    } else if let Some((server, _)) = RUNNING.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if count < server.count() {
            server.resize(count);
        }
    }
    let action = if repair { "repair" } else { "configure" };
    let result = sys::run_managed_script(action, count);
    *INSTALLED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    result?;
    if count == 0 {
        return Ok(());
    }
    start_managed(count)?;
    if let Some((server, brand)) = RUNNING.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        attach_missing(&server, brand);
    }
    if !wait_attached(Duration::from_secs(25)) {
        return Err("Windows did not connect all requested virtual cables".into());
    }
    Ok(())
}

/// Installs usbip-win2 and the attach task (one administrator prompt).
/// Blocks until the setup is done.
pub fn setup() -> Result<(), String> {
    log::write("USB-Kabel: Einrichtung gestartet");
    let result = sys::run_script("install");
    // The tasks are new: look again at once.
    *INSTALLED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    match &result {
        Ok(()) => log::write("USB-Kabel: Einrichtung fertig"),
        Err(e) => log::write(&format!("USB-Kabel: Einrichtung fehlgeschlagen: {e}")),
    }
    result
}

/// Removes usbip-win2 and installs it again with the attach tasks, all with
/// one administrator prompt. For a cable Windows stopped using (after an
/// update, say).
pub fn repair() -> Result<(), String> {
    log::write("USB-Kabel: Reparatur gestartet");
    let result = sys::run_script("repair");
    *INSTALLED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    match &result {
        Ok(()) => log::write("USB-Kabel: Reparatur fertig"),
        Err(e) => log::write(&format!("USB-Kabel: Reparatur fehlgeschlagen: {e}")),
    }
    result
}

/// Waits until every cable of the running server is attached, at most
/// `timeout`.
pub fn wait_attached(timeout: Duration) -> bool {
    let started = Instant::now();
    loop {
        let all = {
            let running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
            running
                .as_ref()
                .is_some_and(|(s, _)| (0..s.count()).all(|i| s.attached(i)))
        };
        if all {
            return true;
        }
        if started.elapsed() >= timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Removes usbip-win2 and the attach tasks (one administrator prompt).
pub fn remove() -> Result<(), String> {
    log::write("USB-Kabel: Entfernen gestartet");
    let result = sys::run_script("remove");
    *INSTALLED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    match &result {
        Ok(()) => log::write("USB-Kabel: entfernt"),
        Err(e) => log::write(&format!("USB-Kabel: Entfernen fehlgeschlagen: {e}")),
    }
    result
}
