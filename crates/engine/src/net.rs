//! Network input: audio from another computer, received as VBAN.
//!
//! VBAN is an open protocol: UDP packets with a 28 byte header and plain PCM
//! (or float) samples. The input `net:vban` listens on [`PORT`], locks onto
//! the first sender and hands the engine 10 ms of stereo audio at [`RATE`]
//! at a time, from a small buffer that evens out the network's jitter.
//! Silence while nothing arrives. Mono is doubled, channels beyond two are
//! dropped, other sample rates are converted linearly. The sound is neither
//! encrypted nor authenticated: it is meant for a trusted home network.

use std::collections::VecDeque;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::backend::InputCallback;

pub mod pair;
pub mod secure;

/// Id of the network input.
pub const ID: &str = "net:vban";
/// UDP port VBAN uses by default.
pub const PORT: u16 = 6980;
pub const RATE: u32 = 48_000;
pub const CHANNELS: u16 = 2;

/// Audio handed to the engine per step.
const STEP: Duration = Duration::from_millis(10);
const STEP_FRAMES: usize = (RATE / 100) as usize;
/// Frames collected before playing starts (and again after a gap).
const TARGET_FRAMES: usize = STEP_FRAMES * 3;
/// More than this is queued: the oldest audio is dropped, so a sender that
/// runs a little fast does not build up a delay.
const MAX_FRAMES: usize = STEP_FRAMES * 10;
/// After a stall (sleeping thread) at most this many steps are caught up.
const MAX_CATCH_UP: u32 = 10;
/// A sender that sent nothing for this long may be replaced by another.
const SENDER_TIMEOUT: Duration = Duration::from_secs(2);
const HEADER: usize = 28;

/// Sample rates by VBAN's index.
const RATES: [u32; 21] = [
    6_000, 12_000, 24_000, 48_000, 96_000, 192_000, 384_000, 8_000, 16_000, 32_000, 64_000,
    128_000, 256_000, 512_000, 11_025, 22_050, 44_100, 88_200, 176_400, 352_800, 705_600,
];

/// An audio packet: the header's facts and the samples after it.
#[derive(Debug, PartialEq)]
struct Packet<'a> {
    rate: u32,
    channels: usize,
    /// VBAN's data format: 0 u8, 1 i16, 2 i24, 3 i32, 4 f32, 5 f64.
    format: u8,
    frames: usize,
    data: &'a [u8],
}

fn bytes_per_sample(format: u8) -> Option<usize> {
    match format {
        0 => Some(1),
        1 => Some(2),
        2 => Some(3),
        3 | 4 => Some(4),
        5 => Some(8),
        _ => None,
    }
}

/// Reads a packet; `None` for anything that is not plain PCM audio.
fn parse(p: &[u8]) -> Option<Packet<'_>> {
    if p.len() <= HEADER || &p[..4] != b"VBAN" {
        return None;
    }
    // Sub protocol 0 is audio, codec 0 is PCM.
    if p[4] >> 5 != 0 || p[7] >> 4 != 0 {
        return None;
    }
    let rate = *RATES.get((p[4] & 0x1f) as usize)?;
    let channels = p[6] as usize + 1;
    let format = p[7] & 0x07;
    let width = bytes_per_sample(format)?;
    let data = &p[HEADER..];
    // Only whole frames, whatever the header promises.
    let frames = (p[5] as usize + 1).min(data.len() / (width * channels));
    (frames > 0).then_some(Packet {
        rate,
        channels,
        format,
        frames,
        data: &data[..frames * width * channels],
    })
}

/// The stream name in a packet's header ("" for anything too short).
fn stream_name(p: &[u8]) -> &str {
    p.get(8..24)
        .map(|n| n.split(|b| *b == 0).next().unwrap_or(&[]))
        .and_then(|n| std::str::from_utf8(n).ok())
        .unwrap_or("")
}

fn sample(format: u8, b: &[u8]) -> f32 {
    match format {
        0 => (b[0] as f32 - 128.0) / 128.0,
        1 => i16::from_le_bytes([b[0], b[1]]) as f32 / 32_768.0,
        2 => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
        3 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
        4 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        _ => f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as f32,
    }
    .clamp(-1.0, 1.0)
}

/// Linear conversion of stereo frames to [`RATE`].
struct Resampler {
    prev: [f32; 2],
    /// Where the next output frame lies between `prev` and the next input.
    phase: f64,
    rate: u32,
}

impl Resampler {
    fn new() -> Self {
        Self {
            prev: [0.0; 2],
            phase: 0.0,
            rate: RATE,
        }
    }

    /// Appends the packet as stereo frames at [`RATE`] to `out`.
    fn push(&mut self, packet: &Packet, out: &mut VecDeque<[f32; 2]>) {
        if packet.rate != self.rate {
            self.rate = packet.rate;
            self.phase = 0.0;
        }
        let width = bytes_per_sample(packet.format).unwrap_or(1);
        let step = packet.rate as f64 / RATE as f64;
        for frame in packet.data.chunks_exact(width * packet.channels) {
            let left = sample(packet.format, &frame[..width]);
            let right = if packet.channels > 1 {
                sample(packet.format, &frame[width..2 * width])
            } else {
                left
            };
            let cur = [left, right];
            if packet.rate == RATE {
                out.push_back(cur);
                continue;
            }
            while self.phase < 1.0 {
                let t = self.phase as f32;
                out.push_back([
                    self.prev[0] + (cur[0] - self.prev[0]) * t,
                    self.prev[1] + (cur[1] - self.prev[1]) * t,
                ]);
                self.phase += step;
            }
            self.phase -= 1.0;
            self.prev = cur;
        }
    }
}

/// Most frames one packet carries (the header holds the count minus one).
pub const MAX_PACKET_FRAMES: usize = 256;

/// Builds a VBAN audio packet of 16 bit samples (interleaved, 1 or 2 channels
/// for [`MAX_PACKET_FRAMES`] frames at most). `None` for a sample rate VBAN
/// has no index for, a bad channel count or too many frames.
pub fn encode(
    name: &str,
    counter: u32,
    rate: u32,
    channels: usize,
    samples: &[i16],
) -> Option<Vec<u8>> {
    let index = RATES.iter().position(|r| *r == rate)? as u8;
    if channels == 0
        || channels > 256
        || samples.is_empty()
        || samples.len() / channels * channels != samples.len()
    {
        return None;
    }
    let frames = samples.len() / channels;
    if frames > MAX_PACKET_FRAMES {
        return None;
    }
    let mut p = Vec::with_capacity(HEADER + samples.len() * 2);
    p.extend(b"VBAN");
    p.extend([index, (frames - 1) as u8, (channels - 1) as u8, 1]);
    let mut label = [0u8; 16];
    for (d, b) in label.iter_mut().zip(name.bytes().take(15)) {
        *d = b;
    }
    p.extend(label);
    p.extend(counter.to_le_bytes());
    for s in samples {
        p.extend(s.to_le_bytes());
    }
    Some(p)
}

/// The running network input. Dropping it stops the thread.
pub struct NetStream {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for NetStream {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Starts listening on [`PORT`]; `data` gets stereo audio at [`RATE`].
/// Fails when the port is in use.
pub fn open(mut data: InputCallback) -> Result<NetStream, String> {
    // So that senders can find this computer, also after a restart. A failure
    // shows in the pairing window; the sound may still come from known senders.
    let _ = pair::ensure_control();
    let socket = UdpSocket::bind(("0.0.0.0", PORT)).map_err(|e| format!("UDP {PORT}: {e}"))?;
    socket
        .set_read_timeout(Some(Duration::from_millis(5)))
        .map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let thread = thread::Builder::new()
        .name("faderust-net".into())
        .spawn(move || {
            let mut packet = [0u8; 2048];
            let mut queue: VecDeque<[f32; 2]> = VecDeque::new();
            let mut resampler = Resampler::new();
            let mut sender: Option<(SocketAddr, Instant)> = None;
            let mut buffering = true;
            let mut buf = vec![0.0f32; STEP_FRAMES * 2];
            let mut due = Instant::now();
            while !flag.load(Relaxed) {
                if let Ok((n, from)) = socket.recv_from(&mut packet) {
                    let now = Instant::now();
                    let mine = match sender {
                        Some((addr, seen)) => {
                            addr.ip() == from.ip() || now.duration_since(seen) > SENDER_TIMEOUT
                        }
                        None => true,
                    };
                    // Only sound sealed with the key of a paired sender is played.
                    let plain = if mine {
                        pair::key(stream_name(&packet[..n]))
                            .and_then(|k| secure::open_packet(&k, &packet[..n]))
                    } else {
                        None
                    };
                    if let Some(plain) = plain {
                        if let Some(p) = parse(&plain) {
                            if sender.is_none_or(|(addr, _)| addr.ip() != from.ip()) {
                                queue.clear();
                                buffering = true;
                            }
                            sender = Some((from, now));
                            resampler.push(&p, &mut queue);
                        }
                    }
                }
                let now = Instant::now();
                if sender.is_some_and(|(_, seen)| now.duration_since(seen) > SENDER_TIMEOUT) {
                    sender = None;
                    queue.clear();
                    buffering = true;
                }
                while queue.len() > MAX_FRAMES {
                    queue.drain(..queue.len() - TARGET_FRAMES);
                }
                if due > now {
                    continue;
                }
                // Behind schedule: catch up, but never in an endless burst.
                let late = now.duration_since(due).as_millis() / STEP.as_millis();
                if late as u32 > MAX_CATCH_UP {
                    due = now;
                }
                due += STEP;

                if buffering && queue.len() >= TARGET_FRAMES {
                    buffering = false;
                }
                if !buffering && queue.len() < STEP_FRAMES {
                    // Ran dry: wait for the buffer to fill again.
                    buffering = true;
                }
                buf.fill(0.0);
                if !buffering {
                    for (out, frame) in buf.chunks_exact_mut(2).zip(queue.drain(..STEP_FRAMES)) {
                        out.copy_from_slice(&frame);
                    }
                }
                data(&buf);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(NetStream {
        stop,
        thread: Some(thread),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(sr_index: u8, channels: u8, format: u8, samples: &[u8], frames: u8) -> Vec<u8> {
        let mut p = b"VBAN".to_vec();
        p.extend([sr_index, frames - 1, channels - 1, format]);
        p.extend(b"Stream1\0\0\0\0\0\0\0\0\0");
        p.extend(0u32.to_le_bytes());
        p.extend(samples);
        p
    }

    #[test]
    fn a_pcm_packet_is_read() {
        let samples = [0x00, 0x40, 0x00, 0xc0]; // 16384, -16384
        let p = packet(3, 2, 1, &samples, 1);
        let parsed = parse(&p).unwrap();
        assert_eq!(parsed.rate, 48_000);
        assert_eq!((parsed.channels, parsed.frames), (2, 1));
        let mut out = VecDeque::new();
        Resampler::new().push(&parsed, &mut out);
        assert_eq!(out.len(), 1);
        assert!((out[0][0] - 0.5).abs() < 1e-4 && (out[0][1] + 0.5).abs() < 1e-4);
    }

    #[test]
    fn the_stream_name_is_read() {
        let p = packet(3, 2, 1, &[0; 4], 1);
        assert_eq!(stream_name(&p), "Stream1");
        assert_eq!(stream_name(&p[..10]), "");
    }

    #[test]
    fn what_encode_builds_parse_reads() {
        let samples: Vec<i16> = vec![1000, -1000, 2000, -2000, 3000, -3000];
        let p = encode("Laptop", 7, 44_100, 2, &samples).unwrap();
        assert_eq!(&p[8..14], b"Laptop");
        assert_eq!(&p[24..28], &7u32.to_le_bytes());
        let parsed = parse(&p).unwrap();
        assert_eq!(
            (parsed.rate, parsed.channels, parsed.frames),
            (44_100, 2, 3)
        );
        assert!(encode("x", 0, 12_345, 2, &samples).is_none());
        assert!(encode("x", 0, 48_000, 2, &[0; 3]).is_none());
        assert!(encode("x", 0, 48_000, 1, &[0; MAX_PACKET_FRAMES + 1]).is_none());
        // A full stereo packet fits a Ethernet frame.
        let full = encode("x", 0, 48_000, 2, &[0; MAX_PACKET_FRAMES * 2]).unwrap();
        assert!(full.len() <= 1436);
    }

    #[test]
    fn other_things_are_not_audio() {
        assert!(parse(b"VBAN").is_none());
        assert!(parse(&[0u8; 40]).is_none());
        // Serial sub protocol, or a codec that is not PCM.
        assert!(parse(&packet(0x20 | 3, 2, 1, &[0; 4], 1)).is_none());
        assert!(parse(&packet(3, 2, 0x10 | 1, &[0; 4], 1)).is_none());
        // A sample rate the table lacks.
        assert!(parse(&packet(31, 2, 1, &[0; 4], 1)).is_none());
    }

    #[test]
    fn a_short_packet_loses_the_half_frame() {
        // The header says 4 frames, the data holds 2 and a bit.
        let p = packet(3, 2, 1, &[0; 10], 4);
        assert_eq!(parse(&p).unwrap().frames, 2);
    }

    #[test]
    fn mono_is_doubled_and_float_is_read() {
        let mut samples = Vec::new();
        samples.extend(0.25f32.to_le_bytes());
        let p = packet(3, 1, 4, &samples, 1);
        let mut out = VecDeque::new();
        Resampler::new().push(&parse(&p).unwrap(), &mut out);
        assert_eq!(out[0], [0.25, 0.25]);
    }

    #[test]
    fn a_slower_rate_is_stretched_to_48_khz() {
        // 44.1 kHz in, a second of a constant level: about 48000 frames out.
        let mut r = Resampler::new();
        let mut out = VecDeque::new();
        let frame = [0x00, 0x20, 0x00, 0x20]; // 8192 both channels
        for _ in 0..(44_100 / 100) {
            let data: Vec<u8> = frame.iter().copied().cycle().take(4 * 100).collect();
            r.push(&parse(&packet(16, 2, 1, &data, 100)).unwrap(), &mut out);
        }
        assert!((out.len() as i64 - 48_000).abs() < 8, "{}", out.len());
        // After the first frames the level holds.
        assert!((out[out.len() - 1][0] - 0.25).abs() < 1e-3);
    }
}
