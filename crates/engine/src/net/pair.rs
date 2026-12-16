//! Pairing the network input with senders on other computers.
//!
//! A control socket on [`CONTROL_PORT`] (UDP) answers these requests, all
//! plain text:
//!
//! * `FDR1 HELLO`: who is there? Answered with `FDR1 HERE <computer name>`, so
//!   a sender finds the computer without an address.
//! * `FDR1 PAKE1 <hex> <sender name>`: the sender starts a SPAKE2 key exchange
//!   with the six digit code shown by Faderust for two minutes. Answered with
//!   `FDR1 PAKE2 <hex>`. Both sides now share a secret; a listener who does not
//!   know the code learns nothing it can check offline.
//! * `FDR1 CONF <hex>`: the sender proves it has the same secret. Answered with
//!   `FDR1 OK <hex>` (the token, sealed under the secret) or `FDR1 NO`.
//!
//! The token is the stream name of the sender's packets. Sound is only played
//! for paired tokens, and only when it is sealed with the pairing's audio key
//! (see [`super::secure`]).

use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use spake2::{Ed25519Group, Identity, Password, Spake2};

use super::secure;

/// UDP port of the control socket (the audio uses [`super::PORT`]).
pub const CONTROL_PORT: u16 = 6981;
/// How long a pairing code works.
pub const CODE_SECS: u64 = 120;
/// Wrong codes tried before the code is withdrawn.
const MAX_TRIES: u32 = 5;
/// The start of every control message.
pub const MAGIC: &str = "FDR1";

/// A paired sender.
#[derive(Clone)]
struct Entry {
    token: String,
    name: String,
    key: [u8; 32],
}

/// A key exchange that has answered and waits for the confirmation.
struct Exchange {
    sender: String,
    shared: Vec<u8>,
}

struct State {
    paired: Vec<Entry>,
    code: Option<(String, Instant)>,
    tries: u32,
    computer: String,
    error: Option<String>,
    exchange: Option<Exchange>,
}

static STATE: Mutex<State> = Mutex::new(State {
    paired: Vec::new(),
    code: None,
    tries: 0,
    computer: String::new(),
    error: None,
    exchange: None,
});
/// Counts changes of the paired list, so a window knows when to save it.
static VERSION: AtomicU64 = AtomicU64::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A name as both sides of a pairing see it: no control characters, at most
/// 40 characters, no outer spaces.
pub fn clean(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect::<String>()
        .trim()
        .to_string()
}

/// The name senders see for this computer.
pub fn set_computer(name: &str) {
    state().computer = clean(name);
}

/// Restores the paired senders saved earlier: (token, name, audio key in hex).
/// Entries without a valid key are dropped; they need pairing again.
pub fn load(list: Vec<(String, String, String)>) {
    let paired = list
        .into_iter()
        .filter_map(|(token, name, key)| {
            let key: [u8; 32] = secure::from_hex(&key)?.try_into().ok()?;
            Some(Entry { token, name, key })
        })
        .collect();
    state().paired = paired;
}

/// The paired senders for saving: (token, name, audio key in hex).
pub fn export() -> Vec<(String, String, String)> {
    state()
        .paired
        .iter()
        .map(|e| (e.token.clone(), e.name.clone(), secure::to_hex(&e.key)))
        .collect()
}

/// The paired senders as (token, name).
pub fn paired() -> Vec<(String, String)> {
    state()
        .paired
        .iter()
        .map(|e| (e.token.clone(), e.name.clone()))
        .collect()
}

pub fn unpair(token: &str) {
    state().paired.retain(|e| e.token != token);
    VERSION.fetch_add(1, SeqCst);
}

/// Changes whenever a sender is paired or removed.
pub fn version() -> u64 {
    VERSION.load(SeqCst)
}

/// The audio key of a paired stream; `None` for strangers.
pub fn key(stream: &str) -> Option<[u8; 32]> {
    state()
        .paired
        .iter()
        .find(|e| e.token == stream)
        .map(|e| e.key)
}

/// Why the control socket could not be opened, if it could not.
pub fn error() -> Option<String> {
    state().error.clone()
}

/// The code and the seconds it still works; `None` without a running pairing.
pub fn pairing() -> Option<(String, u64)> {
    let s = state();
    let (code, since) = s.code.as_ref()?;
    let left = CODE_SECS.checked_sub(since.elapsed().as_secs())?;
    (left > 0).then(|| (code.clone(), left))
}

/// Starts pairing: opens the control socket if needed and returns the new code.
pub fn start_pairing() -> Result<String, String> {
    ensure_control()?;
    let code = random_code();
    let mut s = state();
    s.code = Some((code.clone(), Instant::now()));
    s.tries = 0;
    s.exchange = None;
    Ok(code)
}

pub fn stop_pairing() {
    let mut s = state();
    s.code = None;
    s.exchange = None;
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    // Without a random source a fixed value would be guessable: refuse to pair.
    if getrandom::fill(&mut b).is_err() {
        b = [0; N];
    }
    b
}

fn random_code() -> String {
    format!("{:06}", u32::from_le_bytes(random_bytes()) % 1_000_000)
}

fn random_token() -> Option<String> {
    let b: [u8; 6] = random_bytes();
    (b != [0; 6]).then(|| secure::to_hex(&b))
}

/// The request a sender broadcasts to find computers running Faderust.
pub fn hello() -> String {
    format!("{MAGIC} HELLO")
}

/// The computer's name from a `HERE` answer.
pub fn parse_here(msg: &str) -> Option<String> {
    msg.strip_prefix(MAGIC)?
        .trim_start()
        .strip_prefix("HERE ")
        .map(|n| n.trim().to_string())
}

/// The answer to one request, if there is one.
fn answer(s: &mut State, msg: &str) -> Option<String> {
    let rest = msg.trim().strip_prefix(MAGIC)?.trim_start();
    if rest == "HELLO" {
        return Some(format!("{MAGIC} HERE {}", s.computer));
    }
    let live = s
        .code
        .as_ref()
        .filter(|(_, at)| at.elapsed().as_secs() < CODE_SECS)
        .map(|(c, _)| c.clone());
    let Some(code) = live else {
        s.exchange = None;
        return Some(format!("{MAGIC} NO"));
    };
    if let Some(r) = rest.strip_prefix("PAKE1 ") {
        let (hex, sender) = r.split_once(' ').unwrap_or((r, ""));
        let Some(msg_a) = secure::from_hex(hex) else {
            return Some(format!("{MAGIC} NO"));
        };
        let sender = clean(sender);
        let sender = if sender.is_empty() {
            "?".to_string()
        } else {
            sender
        };
        let (wait, msg_b) = Spake2::<Ed25519Group>::start_b(
            &Password::new(code.as_bytes()),
            &Identity::new(sender.as_bytes()),
            &Identity::new(s.computer.as_bytes()),
        );
        let Ok(shared) = wait.finish(&msg_a) else {
            return Some(format!("{MAGIC} NO"));
        };
        s.exchange = Some(Exchange { sender, shared });
        return Some(format!("{MAGIC} PAKE2 {}", secure::to_hex(&msg_b)));
    }
    if let Some(hex) = rest.strip_prefix("CONF ") {
        let Some(ex) = s.exchange.take() else {
            return Some(format!("{MAGIC} NO"));
        };
        let keys = secure::keys(&ex.shared);
        let proof = secure::from_hex(hex);
        let proven = proof
            .as_deref()
            .and_then(|p| secure::open(&keys.confirm, b"confirm", p))
            .is_some();
        if !proven {
            s.tries += 1;
            if s.tries >= MAX_TRIES {
                s.code = None;
            }
            return Some(format!("{MAGIC} NO"));
        }
        let token = random_token()?;
        let name = if ex.sender.is_empty() {
            "?".into()
        } else {
            ex.sender
        };
        let sealed = secure::seal(
            &keys.token,
            b"token",
            format!("{token} {}", s.computer).as_bytes(),
        )?;
        s.paired.push(Entry {
            token,
            name,
            key: keys.audio,
        });
        s.code = None;
        VERSION.fetch_add(1, SeqCst);
        return Some(format!("{MAGIC} OK {}", secure::to_hex(&sealed)));
    }
    None
}

/// Opens the control socket once (it stays for the rest of the run).
pub fn ensure_control() -> Result<(), String> {
    if RUNNING.swap(true, SeqCst) {
        return state().error.clone().map_or(Ok(()), Err);
    }
    let socket = match UdpSocket::bind(("0.0.0.0", CONTROL_PORT)) {
        Ok(s) => s,
        Err(e) => {
            let msg = format!("UDP {CONTROL_PORT}: {e}");
            state().error = Some(msg.clone());
            // The next try may work (port freed).
            RUNNING.store(false, SeqCst);
            return Err(msg);
        }
    };
    state().error = None;
    thread::Builder::new()
        .name("faderust-pair".into())
        .spawn(move || {
            let mut buf = [0u8; 512];
            loop {
                let Ok((n, from)) = socket.recv_from(&mut buf) else {
                    thread::sleep(Duration::from_millis(50));
                    continue;
                };
                let Ok(msg) = std::str::from_utf8(&buf[..n]) else {
                    continue;
                };
                let reply = answer(&mut state(), msg);
                if let Some(r) = reply {
                    let _ = socket.send_to(r.as_bytes(), from);
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(code: Option<&str>) -> State {
        State {
            paired: Vec::new(),
            code: code.map(|c| (c.to_string(), Instant::now())),
            tries: 0,
            computer: "Desk PC".into(),
            error: None,
            exchange: None,
        }
    }

    /// What a sender does, against `answer`: returns the token it gets, if any.
    fn pair_as(s: &mut State, code: &str, sender: &str) -> Option<(String, [u8; 32])> {
        let (st, msg_a) = Spake2::<Ed25519Group>::start_a(
            &Password::new(code.as_bytes()),
            &Identity::new(sender.as_bytes()),
            &Identity::new(b"Desk PC"),
        );
        let reply = answer(
            s,
            &format!("{MAGIC} PAKE1 {} {sender}", secure::to_hex(&msg_a)),
        )?;
        let msg_b = secure::from_hex(reply.strip_prefix("FDR1 PAKE2 ")?)?;
        let shared = st.finish(&msg_b).ok()?;
        let keys = secure::keys(&shared);
        let proof = secure::seal(&keys.confirm, b"confirm", b"confirm")?;
        let ok = answer(s, &format!("{MAGIC} CONF {}", secure::to_hex(&proof)))?;
        let sealed = secure::from_hex(ok.strip_prefix("FDR1 OK ")?)?;
        let plain = String::from_utf8(secure::open(&keys.token, b"token", &sealed)?).ok()?;
        let (token, computer) = plain.split_once(' ')?;
        assert_eq!(computer, "Desk PC");
        Some((token.to_string(), keys.audio))
    }

    #[test]
    fn hello_is_answered_with_the_computer_name() {
        let mut s = fresh(None);
        let r = answer(&mut s, &hello()).unwrap();
        assert_eq!(parse_here(&r).as_deref(), Some("Desk PC"));
    }

    #[test]
    fn the_right_code_pairs_and_gives_the_audio_key() {
        let mut s = fresh(Some("123456"));
        let (token, key) = pair_as(&mut s, "123456", "Laptop").unwrap();
        assert_eq!(s.paired.len(), 1);
        assert_eq!(s.paired[0].token, token);
        assert_eq!(s.paired[0].name, "Laptop");
        assert_eq!(s.paired[0].key, key);
        // The code works once.
        assert!(pair_as(&mut s, "123456", "Other").is_none());
        assert_eq!(s.paired.len(), 1);
    }

    #[test]
    fn a_wrong_code_is_refused_and_runs_out() {
        let mut s = fresh(Some("123456"));
        for _ in 0..MAX_TRIES {
            assert!(pair_as(&mut s, "000000", "X").is_none());
        }
        // After too many tries even the right code is withdrawn.
        assert!(pair_as(&mut s, "123456", "X").is_none());
        assert!(s.paired.is_empty());
    }

    #[test]
    fn without_pairing_nobody_pairs() {
        let mut s = fresh(None);
        assert!(pair_as(&mut s, "123456", "X").is_none());
        assert!(answer(&mut s, "something else").is_none());
    }

    #[test]
    fn saved_keys_load_back() {
        let mut s = fresh(Some("123456"));
        let (token, key) = pair_as(&mut s, "123456", "Laptop").unwrap();
        let saved = vec![(token.clone(), "Laptop".into(), secure::to_hex(&key))];
        load(saved.clone());
        assert_eq!(export(), saved);
        assert_eq!(super::key(&token), Some(key));
        assert!(super::key("strange").is_none());
        load(vec![("t".into(), "n".into(), "not hex".into())]);
        assert!(paired().is_empty());
    }

    #[test]
    fn codes_and_tokens_have_their_shape() {
        let code = random_code();
        assert_eq!(code.len(), 6);
        assert!(code.bytes().all(|b| b.is_ascii_digit()));
        let token = random_token().unwrap();
        assert_eq!(token.len(), 12);
        assert_ne!(token, random_token().unwrap());
    }
}
