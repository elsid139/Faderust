//! `faderust-send`: sends a microphone (or any input device) over the network
//! to Faderust on another computer, as VBAN (UDP, 16 bit).
//!
//! faderust-send --list
//! faderust-send [--device NAME]            (finds Faderust, asks for the code once)
//! faderust-send --to 192.168.1.20 [--pair 123456]

use std::net::{IpAddr, ToSocketAddrs, UdpSocket};
use std::process::ExitCode;
use std::sync::mpsc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, Sample, SampleFormat, SizedSample, StreamConfig};
use faderust_engine::net::secure;
use faderust_engine::net::{encode, MAX_PACKET_FRAMES, PORT};

mod gui;
mod link;

const USAGE: &str = "faderust-send: sends an input device to Faderust on another computer (VBAN)

  faderust-send --list
  faderust-send [--device NAME] [--pair CODE] [--to HOST[:PORT]]

The first time: in Faderust choose Devices > Network > Start pairing, then run
faderust-send and enter the code it shows (or give it with --pair). Faderust is
found on the network by itself; --to is only needed when it is not found.

  --device  part of the input device's name (default: the default input)
  --pair    the pairing code (asked for when needed)
  --to      address of the computer that runs Faderust (port 6980 by default)
  --list    show the input devices";

struct Args {
    to: Option<String>,
    device: Option<String>,
    pair: Option<String>,
    list: bool,
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut out = Args {
        to: None,
        device: None,
        pair: None,
        list: false,
    };
    let mut args = args;
    while let Some(a) = args.next() {
        let mut value = |what: &str| args.next().ok_or(format!("{what} needs a value"));
        match a.as_str() {
            "--list" => out.list = true,
            "--to" => out.to = Some(value("--to")?),
            "--device" => out.device = Some(value("--device")?),
            "--pair" => out.pair = Some(value("--pair")?),
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(out)
}

pub(crate) fn device_name(d: &Device) -> String {
    d.description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "?".into())
}

pub(crate) fn pick(host: &cpal::Host, wanted: Option<&str>) -> Result<Device, String> {
    match wanted {
        None => host
            .default_input_device()
            .ok_or_else(|| "no default input device (see --list)".to_string()),
        Some(part) => {
            let part = part.to_lowercase();
            host.input_devices()
                .map_err(|e| e.to_string())?
                .find(|d| device_name(d).to_lowercase().contains(&part))
                .ok_or_else(|| format!("no input device matches \"{part}\" (see --list)"))
        }
    }
}

/// Keeps what the device delivers until a packet is full, then sends it.
struct Packer {
    socket: UdpSocket,
    key: [u8; 32],
    name: String,
    rate: u32,
    channels: usize,
    pending: Vec<i16>,
    counter: u32,
}

impl Packer {
    fn push(&mut self, samples: &[i16]) {
        self.pending.extend_from_slice(samples);
        let size = MAX_PACKET_FRAMES * self.channels;
        while self.pending.len() >= size {
            if let Some(p) = encode(
                &self.name,
                self.counter,
                self.rate,
                self.channels,
                &self.pending[..size],
            ) {
                // Sealed with the pairing's key; a lost packet is a gap, not retried.
                if let Some(sealed) = secure::seal_packet(&self.key, &p) {
                    let _ = self.socket.send(&sealed);
                }
            }
            self.counter = self.counter.wrapping_add(1);
            self.pending.drain(..size);
        }
    }
}

pub(crate) fn start<T>(
    device: &Device,
    config: StreamConfig,
    mut packer: Packer,
    errors: mpsc::Sender<String>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    i16: FromSample<T>,
{
    let device_channels = config.channels as usize;
    let sent = packer.channels;
    let mut scratch: Vec<i16> = Vec::new();
    device
        .build_input_stream::<T, _, _>(
            config,
            move |data: &[T], _| {
                scratch.clear();
                // Mono stays mono, everything else is cut to the first two channels.
                for frame in data.chunks_exact(device_channels) {
                    scratch.extend(frame[..sent].iter().map(|s| i16::from_sample(*s)));
                }
                packer.push(&scratch);
            },
            move |e: cpal::Error| {
                let _ = errors.send(e.to_string());
            },
            None,
        )
        .map_err(|e| e.to_string())
}

/// Finds the Faderust computer and the pairing for it; pairs when there is
/// none yet. Returns the address of the audio port and the token.
pub(crate) fn connect(args: &Args) -> Result<(std::net::SocketAddr, String, String), String> {
    let given: Option<(IpAddr, u16)> = match &args.to {
        None => None,
        Some(to) => {
            let split = to
                .rsplit_once(':')
                .and_then(|(h, p)| p.parse::<u16>().ok().map(|p| (h, p)));
            let (host, port) = split.unwrap_or((to.as_str(), PORT));
            let addr = (host, port)
                .to_socket_addrs()
                .map_err(|e| format!("{to}: {e}"))?
                .next()
                .ok_or_else(|| format!("{to}: no address"))?;
            Some((addr.ip(), addr.port()))
        }
    };
    let found = link::search(given.map(|(ip, _)| ip))?;
    let saved = link::saved();
    let pc = found
        .iter()
        .find(|f| saved.iter().any(|(c, _, _)| *c == f.name))
        .or_else(|| found.first())
        .cloned();
    let Some(pc) = pc else {
        return Err(match given {
            Some((ip, _)) => format!(
                "{ip}: Faderust does not answer. Is the network input added in Faderust?"
            ),
            None => "Faderust was not found on the network. Is the network input added in Faderust? (--to <address> tries one address)".into(),
        });
    };
    let port = given.map_or(PORT, |(_, p)| p);
    let (token, key) = match saved.iter().find(|(c, _, _)| *c == pc.name) {
        Some((_, t, k)) if args.pair.is_none() => (t.clone(), k.clone()),
        _ => {
            let code = match &args.pair {
                Some(c) => c.clone(),
                None => link::ask_code(&pc.name)?,
            };
            let (token, key) = link::pair(pc.ip, &pc.name, &code, &link::own_name())?;
            link::save(&pc.name, &token, &key)?;
            println!("Paired with \"{}\".", pc.name);
            (token, key)
        }
    };
    Ok((std::net::SocketAddr::new(pc.ip, port), token, key))
}

fn run() -> Result<(), String> {
    let args = parse_args(std::env::args().skip(1))?;
    let host = cpal::default_host();
    if args.list {
        for d in host.input_devices().map_err(|e| e.to_string())? {
            println!("{}", device_name(&d));
        }
        return Ok(());
    }
    // Where the sound goes, and under which stream name (the pairing token).
    let (addr, token, key) = connect(&args)?;
    let device = pick(&host, args.device.as_deref())?;
    let (stream, errors) = open(&device, addr, token, key)?;
    println!(
        "Sending \"{}\" to {addr}. Press Ctrl+C to stop.",
        device_name(&device)
    );
    // The stream runs on its own thread; here only its errors are waited for.
    match errors.recv() {
        Ok(e) => Err(e),
        Err(_) => {
            drop(stream);
            Ok(())
        }
    }
}

/// Starts sending `device` to `addr` under the stream name `token`. The
/// stream runs until it is dropped; errors come back on the receiver.
pub(crate) fn open(
    device: &Device,
    addr: std::net::SocketAddr,
    token: String,
    key_hex: String,
) -> Result<(cpal::Stream, mpsc::Receiver<String>), String> {
    let key: [u8; 32] = secure::from_hex(&key_hex)
        .and_then(|k| k.try_into().ok())
        .ok_or("the saved pairing has no valid key: pair again")?;
    let socket = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    socket.connect(addr).map_err(|e| e.to_string())?;
    let supported = device.default_input_config().map_err(|e| e.to_string())?;
    let rate = supported.sample_rate();
    let device_channels = supported.channels();
    let channels = usize::from(device_channels.min(2));
    let config = StreamConfig {
        channels: device_channels,
        sample_rate: rate,
        buffer_size: cpal::BufferSize::Default,
    };
    let packer = Packer {
        socket,
        key,
        name: token,
        rate,
        channels,
        pending: Vec::new(),
        counter: 0,
    };
    if encode("", 0, rate, channels, &vec![0; channels]).is_none() {
        return Err(format!("the sample rate {rate} Hz has no VBAN index"));
    }
    let (tx, rx) = mpsc::channel();
    let stream = match supported.sample_format() {
        SampleFormat::F32 => start::<f32>(device, config, packer, tx),
        SampleFormat::I16 => start::<i16>(device, config, packer, tx),
        SampleFormat::I32 => start::<i32>(device, config, packer, tx),
        SampleFormat::U16 => start::<u16>(device, config, packer, tx),
        other => Err(format!("unsupported sample format {other:?}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, rx))
}

fn main() -> ExitCode {
    // Without options the window opens; with options it is the command line.
    if std::env::args().len() <= 1 {
        return match gui::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("faderust-send: {e}");
                ExitCode::FAILURE
            }
        };
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if e.is_empty() {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            eprintln!("faderust-send: {e}\n\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> impl Iterator<Item = String> {
        list.iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn options_are_read() {
        let a = parse_args(args(&[
            "--to", "10.0.0.2", "--device", "usb", "--pair", "123456",
        ]))
        .unwrap();
        assert_eq!(a.to.as_deref(), Some("10.0.0.2"));
        assert_eq!(a.device.as_deref(), Some("usb"));
        assert_eq!(a.pair.as_deref(), Some("123456"));
        assert!(parse_args(args(&["--list"])).unwrap().list);
    }

    #[test]
    fn wrong_options_are_refused() {
        assert!(parse_args(args(&["--nope"])).is_err());
        assert!(parse_args(args(&["--to"])).is_err());
        // --help comes back as the empty error that prints the usage.
        assert_eq!(parse_args(args(&["--help"])).err().as_deref(), Some(""));
    }
}
