//! Encryption of the network sound and the pairing messages.
//!
//! The pairing code is turned into a shared secret with SPAKE2, so a listener
//! learns nothing it could check offline. From that secret three keys are
//! derived with HKDF: one proves the sender knows the code, one protects the
//! token sent back, one seals the sound. Sound packets are ChaCha20-Poly1305
//! sealed; the VBAN header stays in the clear and is authenticated as
//! additional data.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use hmac::{Hmac, Mac};
use sha2::Sha256;

/// Size of a VBAN header (see `net::parse`).
pub const HEADER: usize = 28;
const NONCE: usize = 12;
const TAG: usize = 16;

/// The three keys derived from one SPAKE2 secret.
pub struct Keys {
    pub confirm: [u8; 32],
    pub token: [u8; 32],
    pub audio: [u8; 32],
}

/// Derives the keys from the shared secret of one pairing.
pub fn keys(shared: &[u8]) -> Keys {
    Keys {
        confirm: derive(shared, LABEL_CONFIRM),
        token: derive(shared, LABEL_TOKEN),
        audio: derive(shared, LABEL_AUDIO),
    }
}

/// Domain separation: one key per purpose, each the HMAC of its label.
const LABEL_CONFIRM: &[u8] = b"faderust confirm";
const LABEL_TOKEN: &[u8] = b"faderust token";
const LABEL_AUDIO: &[u8] = b"faderust audio";

fn derive(shared: &[u8], label: &[u8]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(shared)
        .unwrap_or_else(|_| unreachable!("HMAC takes keys of any length"));
    mac.update(label);
    mac.finalize().into_bytes().into()
}

fn random_nonce() -> Option<[u8; NONCE]> {
    let mut n = [0u8; NONCE];
    // Without a random source a fixed nonce would be reused: refuse.
    getrandom::fill(&mut n).ok()?;
    (n != [0; NONCE]).then_some(n)
}

/// Seals `msg` under `key`: nonce followed by the ciphertext.
pub fn seal(key: &[u8; 32], aad: &[u8], msg: &[u8]) -> Option<Vec<u8>> {
    let nonce = random_nonce()?;
    let cipher = ChaCha20Poly1305::new(&(*key).into());
    let ct = cipher
        .encrypt(&Nonce::from(nonce), Payload { msg, aad })
        .ok()?;
    let mut out = nonce.to_vec();
    out.extend(ct);
    Some(out)
}

/// Opens what [`seal`] made; `None` when the key or the data is wrong.
pub fn open(key: &[u8; 32], aad: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < NONCE + TAG {
        return None;
    }
    let (nonce, ct) = data.split_at(NONCE);
    let nonce: [u8; NONCE] = nonce.try_into().ok()?;
    let cipher = ChaCha20Poly1305::new(&(*key).into());
    cipher
        .decrypt(&Nonce::from(nonce), Payload { msg: ct, aad })
        .ok()
}

/// Seals a whole VBAN packet: the header stays, the samples are encrypted.
pub fn seal_packet(key: &[u8; 32], packet: &[u8]) -> Option<Vec<u8>> {
    if packet.len() < HEADER {
        return None;
    }
    let (header, body) = packet.split_at(HEADER);
    let mut out = header.to_vec();
    out.extend(seal(key, header, body)?);
    Some(out)
}

/// Opens a sealed VBAN packet back into the plain packet; `None` for plain or
/// forged packets.
pub fn open_packet(key: &[u8; 32], packet: &[u8]) -> Option<Vec<u8>> {
    if packet.len() < HEADER {
        return None;
    }
    let (header, body) = packet.split_at(HEADER);
    let plain = open(key, header, body)?;
    let mut out = header.to_vec();
    out.extend(plain);
    Some(out)
}

pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn from_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() & 1 == 1 || !s.is_ascii() {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_data_opens_with_the_right_key_only() {
        let k = keys(b"secret").audio;
        let other = keys(b"other").audio;
        let sealed = seal(&k, b"aad", b"hello").unwrap();
        assert_eq!(open(&k, b"aad", &sealed).as_deref(), Some(&b"hello"[..]));
        assert!(open(&other, b"aad", &sealed).is_none());
        assert!(open(&k, b"xxx", &sealed).is_none());
    }

    #[test]
    fn packets_keep_their_header_and_hide_the_samples() {
        let k = keys(b"secret").audio;
        let mut plain = vec![b'V'; HEADER];
        plain.extend([1u8, 2, 3, 4]);
        let sealed = seal_packet(&k, &plain).unwrap();
        assert_eq!(&sealed[..HEADER], &plain[..HEADER]);
        assert_ne!(&sealed[HEADER..HEADER + 4], &[1u8, 2, 3, 4]);
        assert_eq!(open_packet(&k, &sealed).unwrap(), plain);
        // A plain packet is not accepted.
        assert!(open_packet(&k, &plain).is_none());
    }

    #[test]
    fn hex_round_trips() {
        assert_eq!(from_hex(&to_hex(&[0, 255, 16])).unwrap(), vec![0, 255, 16]);
        assert!(from_hex("abc").is_none());
    }
}
