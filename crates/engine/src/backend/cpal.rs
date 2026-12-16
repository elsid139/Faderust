//! [`AudioBackend`] on top of cpal (WASAPI shared mode on Windows).

use ::cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ::cpal::{
    Device, ErrorKind, FromSample, Host, Sample, SampleFormat, SizedSample, Stream, StreamConfig,
};

use super::{
    AudioBackend, BackendError, DeviceInfo, ErrorCallback, InputCallback, OutputCallback,
    StreamFormat,
};

/// Frames converted per step between device samples and `f32`.
const CONVERT_FRAMES: usize = 1024;

/// Ids of programs recorded as inputs: `app:` and the executable, e.g.
/// `app:spotify.exe`. They are listed with the input devices while the
/// program plays audio (Windows only).
pub const PROGRAM_PREFIX: &str = "app:";

/// A device stream, or on Windows a program recording.
pub enum CpalStream {
    Device(Stream),
    /// The soundboard input, see [`crate::soundboard`].
    Sound(crate::soundboard::SoundStream),
    /// Audio from another computer, see [`crate::net`].
    Net(crate::net::NetStream),
    #[cfg(windows)]
    Program(crate::apps::capture::ProgramCapture),
}

#[cfg(windows)]
fn program_inputs() -> Vec<DeviceInfo> {
    // No programs is fine: older Windows, or nothing playing.
    crate::apps::capture::programs()
        .unwrap_or_default()
        .into_iter()
        .map(|a| DeviceInfo {
            id: format!("{PROGRAM_PREFIX}{}", a.exe.to_lowercase()),
            name: format!("Programm: {}", a.name),
        })
        .collect()
}

pub struct CpalBackend {
    host: Host,
    allow_auxiliary_inputs: bool,
}

impl Default for CpalBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl CpalBackend {
    pub fn new() -> Self {
        Self {
            host: ::cpal::default_host(),
            allow_auxiliary_inputs: true,
        }
    }

    pub fn for_soundlane() -> Self {
        Self {
            allow_auxiliary_inputs: false,
            ..Self::new()
        }
    }

    fn check_auxiliary_input(&self, id: &str) -> Result<(), BackendError> {
        if !self.allow_auxiliary_inputs && matches!(id, crate::soundboard::ID | crate::net::ID) {
            return Err(BackendError("The requested audio device is unavailable".into()));
        }
        Ok(())
    }

    fn device(&self, id: &str) -> Result<Device, BackendError> {
        let parsed = id
            .parse()
            .map_err(|e| BackendError(format!("invalid device id {id}: {e}")))?;
        self.host
            .device_by_id(&parsed)
            .ok_or_else(|| BackendError(format!("device {id} not found")))
    }
}

fn err(e: impl std::fmt::Display) -> BackendError {
    BackendError(e.to_string())
}

fn info(device: &Device) -> Option<DeviceInfo> {
    let id = device.id().ok()?.to_string();
    let name = device
        .description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| id.clone());
    Some(DeviceInfo { id, name })
}

fn config(format: StreamFormat) -> StreamConfig {
    StreamConfig {
        channels: format.channels,
        sample_rate: format.sample_rate,
        buffer_size: ::cpal::BufferSize::Default,
    }
}

impl AudioBackend for CpalBackend {
    type Stream = CpalStream;

    fn input_devices(&self) -> Result<Vec<DeviceInfo>, BackendError> {
        #[allow(unused_mut)]
        let mut list: Vec<DeviceInfo> = self
            .host
            .input_devices()
            .map_err(err)?
            .filter_map(|d| info(&d))
            .collect();
        #[cfg(windows)]
        list.extend(program_inputs());
        if self.allow_auxiliary_inputs {
            list.push(DeviceInfo {
                id: crate::soundboard::ID.into(),
                name: "Soundboard".into(),
            });
            list.push(DeviceInfo {
                id: crate::net::ID.into(),
                name: format!("Netzwerk (VBAN, UDP {})", crate::net::PORT),
            });
        }
        Ok(list)
    }

    fn output_devices(&self) -> Result<Vec<DeviceInfo>, BackendError> {
        Ok(self
            .host
            .output_devices()
            .map_err(err)?
            .filter_map(|d| info(&d))
            .collect())
    }

    fn default_input(&self) -> Option<DeviceInfo> {
        info(&self.host.default_input_device()?)
    }

    fn default_output(&self) -> Option<DeviceInfo> {
        info(&self.host.default_output_device()?)
    }

    fn input_format(&self, id: &str) -> Result<StreamFormat, BackendError> {
        self.check_auxiliary_input(id)?;
        if id == crate::soundboard::ID {
            return Ok(StreamFormat {
                sample_rate: crate::soundboard::RATE,
                channels: crate::soundboard::CHANNELS,
            });
        }
        if id == crate::net::ID {
            return Ok(StreamFormat {
                sample_rate: crate::net::RATE,
                channels: crate::net::CHANNELS,
            });
        }
        #[cfg(windows)]
        if id.starts_with(PROGRAM_PREFIX) {
            return Ok(StreamFormat {
                sample_rate: crate::apps::capture::SAMPLE_RATE,
                channels: crate::apps::capture::CHANNELS,
            });
        }
        let c = self.device(id)?.default_input_config().map_err(err)?;
        Ok(StreamFormat {
            sample_rate: c.sample_rate(),
            channels: c.channels(),
        })
    }

    fn output_format(&self, id: &str) -> Result<StreamFormat, BackendError> {
        let c = self.device(id)?.default_output_config().map_err(err)?;
        Ok(StreamFormat {
            sample_rate: c.sample_rate(),
            channels: c.channels(),
        })
    }

    fn open_input(
        &self,
        id: &str,
        format: StreamFormat,
        data: InputCallback,
        error: ErrorCallback,
    ) -> Result<CpalStream, BackendError> {
        self.check_auxiliary_input(id)?;
        if id == crate::soundboard::ID {
            let _ = error;
            return Ok(CpalStream::Sound(crate::soundboard::open(data)));
        }
        if id == crate::net::ID {
            let _ = error;
            return crate::net::open(data)
                .map(CpalStream::Net)
                .map_err(BackendError);
        }
        #[cfg(windows)]
        if let Some(exe) = id.strip_prefix(PROGRAM_PREFIX) {
            return crate::apps::capture::open(exe, data, error)
                .map(CpalStream::Program)
                .map_err(|e| BackendError(e.0));
        }
        let device = self.device(id)?;
        let sample_format = device.default_input_config().map_err(err)?.sample_format();
        let stream = match sample_format {
            SampleFormat::F32 => build_input::<f32>(&device, format, data, error),
            SampleFormat::I16 => build_input::<i16>(&device, format, data, error),
            SampleFormat::I32 => build_input::<i32>(&device, format, data, error),
            SampleFormat::U16 => build_input::<u16>(&device, format, data, error),
            other => return Err(BackendError(format!("unsupported sample format {other:?}"))),
        }?;
        stream.play().map_err(err)?;
        Ok(CpalStream::Device(stream))
    }

    fn open_output(
        &self,
        id: &str,
        format: StreamFormat,
        data: OutputCallback,
        error: ErrorCallback,
    ) -> Result<CpalStream, BackendError> {
        let device = self.device(id)?;
        let sample_format = device.default_output_config().map_err(err)?.sample_format();
        let stream = match sample_format {
            SampleFormat::F32 => build_output::<f32>(&device, format, data, error),
            SampleFormat::I16 => build_output::<i16>(&device, format, data, error),
            SampleFormat::I32 => build_output::<i32>(&device, format, data, error),
            SampleFormat::U16 => build_output::<u16>(&device, format, data, error),
            other => return Err(BackendError(format!("unsupported sample format {other:?}"))),
        }?;
        stream.play().map_err(err)?;
        Ok(CpalStream::Device(stream))
    }

    fn releasable(&self, id: &str) -> bool {
        // Only Bluetooth gains from it. When Windows does not say, release:
        // a wired device only loses a moment.
        #[cfg(windows)]
        if let Some(endpoint) = id.strip_prefix("wasapi:") {
            return crate::apps::wasapi::is_bluetooth(endpoint).unwrap_or(true);
        }
        let _ = id;
        true
    }

    fn reports_own_end(&self, id: &str) -> bool {
        // A recording signals an error once its program quits.
        id.starts_with(PROGRAM_PREFIX) || id == crate::soundboard::ID || id == crate::net::ID
    }
}

/// Whether a stream error means the stream is gone. Glitches (WASAPI reports
/// one for every capture discontinuity), a refused real-time boost and an
/// automatic reroute leave the stream running; reconnecting for them only
/// causes the next glitch.
fn is_fatal(kind: ErrorKind) -> bool {
    !matches!(
        kind,
        ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged
    )
}

/// Names the audio thread cpal started for a stream, so the CPU log can tell
/// a thread that serves a live stream from one that does not. A constant
/// string: nothing is allocated on the audio thread.
#[cfg(windows)]
fn name_audio_thread(input: bool) {
    use windows::core::w;
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadDescription};
    let name = if input {
        w!("audio in")
    } else {
        w!("audio out")
    };
    // SAFETY: the pseudo handle of the current thread needs no closing.
    unsafe {
        let _ = SetThreadDescription(GetCurrentThread(), name);
    }
}

#[cfg(not(windows))]
fn name_audio_thread(_input: bool) {}

fn build_input<T>(
    device: &Device,
    format: StreamFormat,
    mut data: InputCallback,
    mut error: ErrorCallback,
) -> Result<Stream, BackendError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = format.channels as usize;
    // Preallocated so the callback never allocates. Copying even f32 data is
    // negligible next to the mixing and keeps one code path.
    let mut scratch = vec![0.0f32; CONVERT_FRAMES * channels];
    let mut named = false;
    device
        .build_input_stream::<T, _, _>(
            config(format),
            move |samples: &[T], _| {
                if !named {
                    named = true;
                    name_audio_thread(true);
                }
                for chunk in samples.chunks(CONVERT_FRAMES * channels) {
                    let buf = &mut scratch[..chunk.len()];
                    for (d, s) in buf.iter_mut().zip(chunk) {
                        *d = f32::from_sample(*s);
                    }
                    data(buf);
                }
            },
            move |e: ::cpal::Error| {
                if is_fatal(e.kind()) {
                    error();
                }
            },
            None,
        )
        .map_err(err)
}

fn build_output<T>(
    device: &Device,
    format: StreamFormat,
    mut data: OutputCallback,
    mut error: ErrorCallback,
) -> Result<Stream, BackendError>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = format.channels as usize;
    let mut scratch = vec![0.0f32; CONVERT_FRAMES * channels];
    let mut named = false;
    device
        .build_output_stream::<T, _, _>(
            config(format),
            move |samples: &mut [T], _| {
                if !named {
                    named = true;
                    name_audio_thread(false);
                }
                for chunk in samples.chunks_mut(CONVERT_FRAMES * channels) {
                    let buf = &mut scratch[..chunk.len()];
                    data(buf);
                    for (d, s) in chunk.iter_mut().zip(buf.iter()) {
                        *d = T::from_sample(*s);
                    }
                }
            },
            move |e: ::cpal::Error| {
                if is_fatal(e.kind()) {
                    error();
                }
            },
            None,
        )
        .map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soundlane_rejects_auxiliary_input_streams() {
        let backend = CpalBackend::for_soundlane();
        for id in [crate::soundboard::ID, crate::net::ID] {
            let format = StreamFormat { sample_rate: 48_000, channels: 2 };
            assert!(backend.input_format(id).is_err());
            let result = backend.open_input(id, format, Box::new(|_| {}), Box::new(|| {}));
            assert!(matches!(result, Err(BackendError(message)) if message == "The requested audio device is unavailable"));
        }
    }

    #[test]
    fn glitches_are_not_fatal() {
        assert!(!is_fatal(ErrorKind::Xrun));
        assert!(!is_fatal(ErrorKind::RealtimeDenied));
        assert!(!is_fatal(ErrorKind::DeviceChanged));
        assert!(is_fatal(ErrorKind::DeviceNotAvailable));
        assert!(is_fatal(ErrorKind::StreamInvalidated));
        assert!(is_fatal(ErrorKind::BackendError));
    }
}
