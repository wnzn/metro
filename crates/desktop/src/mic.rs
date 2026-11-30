//! The launcher's microphone capture for dictation: cpal on the system's
//! default input device (ALSA on Linux, WASAPI on Windows, Core Audio on
//! macOS). Samples go straight into the bridge's in-memory recording
//! (`metro_connector::desktop::mic`); nothing is written to disk.
//!
//! cpal streams aren't `Send` on every platform, so each recording owns a
//! thread that builds, plays and finally drops its stream; dropping the
//! handle tells that thread to stop.

use std::sync::mpsc;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, SampleFormat, SizedSample};
use metro_connector::desktop::mic::{MicBackend, MicError, MicSink, MicStream};

pub struct CpalMic;

struct Running {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl MicStream for Running {}

impl Drop for Running {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn mic_error(e: &cpal::Error) -> MicError {
    match e.kind() {
        ErrorKind::PermissionDenied => MicError::Denied,
        ErrorKind::DeviceNotAvailable | ErrorKind::HostUnavailable => MicError::NoDevice,
        kind => MicError::Failed(kind.to_string()),
    }
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    sink: MicSink,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let (channels, rate) = (config.channels, config.sample_rate);
    let failed = sink.clone();
    let mut scratch: Vec<f32> = Vec::new();
    device.build_input_stream::<T, _, _>(
        config,
        move |data: &[T], _| {
            scratch.clear();
            scratch.extend(data.iter().map(|s| s.to_sample::<f32>()));
            sink.push(&scratch, channels, rate);
        },
        move |e: cpal::Error| {
            // A rerouted default device keeps recording; anything else ends it.
            if !matches!(e.kind(), ErrorKind::DeviceChanged | ErrorKind::Xrun) {
                failed.fail(&e.kind().to_string());
            }
        },
        None,
    )
}

fn open(sink: MicSink) -> Result<cpal::Stream, MicError> {
    let host = cpal::default_host();
    let device = host.default_input_device().ok_or(MicError::NoDevice)?;
    let supported = device.default_input_config().map_err(|e| mic_error(&e))?;
    let config = supported.config();
    let stream = match supported.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, config, sink),
        SampleFormat::I16 => build::<i16>(&device, config, sink),
        SampleFormat::U16 => build::<u16>(&device, config, sink),
        SampleFormat::I32 => build::<i32>(&device, config, sink),
        SampleFormat::U8 => build::<u8>(&device, config, sink),
        SampleFormat::I8 => build::<i8>(&device, config, sink),
        SampleFormat::F64 => build::<f64>(&device, config, sink),
        other => {
            return Err(MicError::Failed(format!(
                "unsupported sample format {other}"
            )));
        }
    }
    .map_err(|e| mic_error(&e))?;
    stream.play().map_err(|e| mic_error(&e))?;
    Ok(stream)
}

impl MicBackend for CpalMic {
    fn start(&self, sink: MicSink) -> Result<Box<dyn MicStream>, MicError> {
        let (started_tx, started_rx) = mpsc::channel();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("metro-mic".into())
            .spawn(move || match open(sink) {
                Ok(stream) => {
                    let _ = started_tx.send(Ok(()));
                    // Until the handle is dropped (the sender goes).
                    let _ = stop_rx.recv();
                    drop(stream);
                }
                Err(e) => {
                    let _ = started_tx.send(Err(e));
                }
            })
            .map_err(|_| MicError::Failed("cannot start the recording thread".into()))?;
        let mut running = Running {
            stop: Some(stop_tx),
            thread: Some(thread),
        };
        match started_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(())) => Ok(Box::new(running)),
            Ok(Err(e)) => Err(e),
            Err(_) => {
                // Still opening: let it stop by itself once it does, unjoined.
                running.thread = None;
                Err(MicError::Failed("the microphone didn't start".into()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use metro_connector::desktop::mic::Mic;

    /// On a machine with a microphone (and permission), records half a
    /// second; anywhere else, says why. Never panics on a missing device.
    #[test]
    #[ignore = "uses this machine's real microphone"]
    fn records_from_the_default_input_or_says_why() {
        let mic = Mic::new(Some(std::sync::Arc::new(CpalMic)));
        match mic.start() {
            Ok(id) => {
                std::thread::sleep(Duration::from_millis(500));
                match mic.stop(&id) {
                    Ok(rec) => eprintln!("recorded {:.2}s, {} bytes", rec.seconds, rec.wav.len()),
                    Err(e) => eprintln!("stopped with {}: {}", e.code, e.message),
                }
            }
            Err(e) => eprintln!("refused with {}: {}", e.code, e.message),
        }
    }
}
