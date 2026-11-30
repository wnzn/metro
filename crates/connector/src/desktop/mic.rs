//! The microphone for dictation in the desktop app: the launcher records
//! (NSH 0.6.1 gives native UIs no microphone API) and hands the recording to
//! the UI over the bridge, which uploads it for transcription.
//!
//! - One recording at a time. `start` replaces one left running (a reloaded
//!   UI); `stop` returns it as a 16 kHz mono 16-bit WAV; `cancel` drops it.
//! - Bounded to the server's limits: at most [`MAX_SECONDS`] of audio
//!   (19.2 MB as WAV, under its 20 MiB cap). Samples past that are dropped
//!   and the recording reports it was cut short. A recording nobody stops is
//!   dropped [`ABANDON_AFTER`] past that.
//! - Audio lives in memory only, for as long as the recording: nothing is
//!   written to disk, logged, or kept after `stop` or `cancel`.
//! - The capture itself is a [`MicBackend`] the launcher supplies (cpal in
//!   `metro-desktop`), so this crate links no audio library and tests use a
//!   fake.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::core::{BridgeError, err};

/// Sample rate of what `stop` returns.
pub const RATE: u32 = 16_000;
/// Longest recording kept, in seconds (the server's WAV limit is 10 minutes).
pub const MAX_SECONDS: u32 = 600;
pub const MAX_SAMPLES: usize = (RATE * MAX_SECONDS) as usize;
/// A recording nobody stops or cancels is dropped this long after its limit.
pub const ABANDON_AFTER: Duration = Duration::from_secs(MAX_SECONDS as u64 + 60);

/// Why the microphone couldn't record. The messages are for the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MicError {
    /// The system refused microphone access to Metro.
    Denied,
    /// No input device.
    NoDevice,
    /// The device stopped or failed while recording.
    Failed(String),
}

impl MicError {
    pub fn bridge(&self) -> BridgeError {
        match self {
            MicError::Denied => err(
                403,
                "mic_denied",
                "Metro isn't allowed to use the microphone. Allow it in your system's privacy settings, then try again.",
            ),
            MicError::NoDevice => err(404, "mic_no_device", "No microphone was found."),
            MicError::Failed(m) => err(
                503,
                "mic_failed",
                format!("The microphone couldn't record: {m}"),
            ),
        }
    }
}

/// Where a backend delivers audio: interleaved samples of `channels` at
/// `rate`, any of the device's formats converted to `f32` in -1..=1.
#[derive(Clone)]
pub struct MicSink(Arc<Mutex<Buffer>>);

#[derive(Default)]
struct Buffer {
    samples: Vec<i16>,
    truncated: bool,
    failed: Option<String>,
    /// Box-filter resampler state: input samples summed since the last
    /// output, and the output clock in input-rate units.
    sum: f64,
    count: u32,
    clock: u64,
    last: f32,
}

impl MicSink {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Buffer::default())))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Buffer> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Mixes `data` down to mono and resamples it to [`RATE`].
    pub fn push(&self, data: &[f32], channels: u16, rate: u32) {
        let channels = usize::from(channels.max(1));
        if rate == 0 {
            return;
        }
        let mut b = self.lock();
        if b.samples.len() >= MAX_SAMPLES {
            b.truncated = true;
            return;
        }
        for frame in data.chunks(channels) {
            let mono = frame.iter().sum::<f32>() / frame.len() as f32;
            b.sum += f64::from(mono);
            b.count += 1;
            b.last = mono;
            b.clock += u64::from(RATE);
            while b.clock >= u64::from(rate) {
                b.clock -= u64::from(rate);
                let v = if b.count > 0 {
                    (b.sum / f64::from(b.count)) as f32
                } else {
                    b.last
                };
                b.sum = 0.0;
                b.count = 0;
                if b.samples.len() >= MAX_SAMPLES {
                    b.truncated = true;
                    return;
                }
                b.samples
                    .push((v.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16);
            }
        }
    }

    /// The device failed; `stop` reports it.
    pub fn fail(&self, message: &str) {
        let mut b = self.lock();
        b.failed
            .get_or_insert_with(|| message.chars().take(200).collect());
    }
}

/// A running capture; dropping it stops the device.
pub trait MicStream: Send {}

/// Starts captures into a sink. Implemented by the launcher.
pub trait MicBackend: Send + Sync + 'static {
    fn start(&self, sink: MicSink) -> Result<Box<dyn MicStream>, MicError>;
}

struct Active {
    id: String,
    sink: MicSink,
    _stream: Box<dyn MicStream>,
}

/// The one recording the UI may have, if this launcher can record.
pub struct Mic {
    backend: Option<Arc<dyn MicBackend>>,
    active: Arc<Mutex<Option<Active>>>,
}

/// A finished recording.
#[derive(Debug)]
pub struct Recording {
    pub wav: Vec<u8>,
    pub seconds: f64,
    pub truncated: bool,
}

impl Mic {
    pub fn new(backend: Option<Arc<dyn MicBackend>>) -> Self {
        Self {
            backend,
            active: Arc::new(Mutex::new(None)),
        }
    }

    pub fn available(&self) -> bool {
        self.backend.is_some()
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Option<Active>> {
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Starts recording (ending one left running) and returns its id.
    pub fn start(&self) -> Result<String, BridgeError> {
        let Some(backend) = self.backend.clone() else {
            return Err(err(
                503,
                "mic_unavailable",
                "This app can't record from the microphone.",
            ));
        };
        *self.slot() = None;
        let sink = MicSink::new();
        let stream = backend.start(sink.clone()).map_err(|e| e.bridge())?;
        let id = super::bridge::random_token()
            .map_err(|_| err(500, "local_error", "Cannot start recording"))?
            .expose()[..32]
            .to_owned();
        *self.slot() = Some(Active {
            id: id.clone(),
            sink,
            _stream: stream,
        });
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let (active, mine) = (self.active.clone(), id.clone());
            rt.spawn(async move {
                tokio::time::sleep(ABANDON_AFTER).await;
                let mut slot = active
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if slot.as_ref().is_some_and(|a| a.id == mine) {
                    *slot = None;
                }
            });
        }
        Ok(id)
    }

    fn take(&self, id: &str) -> Result<Active, BridgeError> {
        let mut slot = self.slot();
        match slot.take() {
            Some(a) if a.id == id => Ok(a),
            other => {
                *slot = other;
                Err(err(
                    404,
                    "no_recording",
                    "That recording isn't running any more.",
                ))
            }
        }
    }

    /// Stops recording `id` and returns it as WAV.
    pub fn stop(&self, id: &str) -> Result<Recording, BridgeError> {
        let active = self.take(id)?;
        let Active { sink, _stream, .. } = active;
        drop(_stream);
        let b = std::mem::take(&mut *sink.lock());
        if let Some(m) = b.failed {
            return Err(MicError::Failed(m).bridge());
        }
        if b.samples.is_empty() {
            return Err(err(422, "mic_empty", "Nothing was recorded."));
        }
        // macOS hands a denied app silence rather than an error.
        if b.samples.len() >= (RATE / 2) as usize && b.samples.iter().all(|s| *s == 0) {
            return Err(err(
                422,
                "mic_silent",
                "The recording was silent. If your system asked, allow Metro to use the microphone (on a Mac: System Settings → Privacy & Security → Microphone), then try again.",
            ));
        }
        Ok(Recording {
            seconds: b.samples.len() as f64 / f64::from(RATE),
            truncated: b.truncated,
            wav: wav(&b.samples),
        })
    }

    /// Drops recording `id` (nothing kept). Unknown ids are fine.
    pub fn cancel(&self, id: &str) {
        let _ = self.take(id);
    }
}

/// 16-bit PCM mono WAV at [`RATE`].
pub fn wav(samples: &[i16]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// A backend for tests: each start "records" what the test says.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;

    pub struct FakeStream(pub Arc<std::sync::atomic::AtomicUsize>);
    impl MicStream for FakeStream {}
    impl Drop for FakeStream {
        fn drop(&mut self) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    pub enum Script {
        /// Interleaved frames at a rate and channel count.
        Audio(Vec<f32>, u16, u32),
        Refuse(MicError),
        FailLater(String),
    }

    pub struct FakeBackend {
        pub script: Mutex<Script>,
        pub stopped: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl FakeBackend {
        pub fn new(script: Script) -> Arc<Self> {
            Arc::new(Self {
                script: Mutex::new(script),
                stopped: Arc::default(),
            })
        }
    }

    impl MicBackend for FakeBackend {
        fn start(&self, sink: MicSink) -> Result<Box<dyn MicStream>, MicError> {
            match &*self.script.lock().unwrap() {
                Script::Audio(data, ch, rate) => sink.push(data, *ch, *rate),
                Script::Refuse(e) => return Err(e.clone()),
                Script::FailLater(m) => sink.fail(m),
            }
            Ok(Box::new(FakeStream(self.stopped.clone())))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::*;
    use super::*;

    fn tone(rate: u32, channels: u16, seconds: f32) -> Vec<f32> {
        let n = (rate as f32 * seconds) as usize;
        (0..n)
            .flat_map(|i| {
                let v = (i as f32 * 0.05).sin() * 0.5;
                std::iter::repeat_n(v, usize::from(channels))
            })
            .collect()
    }

    #[test]
    fn stereo_48k_becomes_16k_mono_wav() {
        let backend = FakeBackend::new(Script::Audio(tone(48_000, 2, 1.0), 2, 48_000));
        let mic = Mic::new(Some(backend.clone()));
        let id = mic.start().unwrap();
        let rec = mic.stop(&id).unwrap();
        assert_eq!(rec.wav.len(), 44 + 16_000 * 2);
        assert_eq!(&rec.wav[..4], b"RIFF");
        assert_eq!(&rec.wav[8..16], b"WAVEfmt ");
        assert_eq!(
            u32::from_le_bytes(rec.wav[24..28].try_into().unwrap()),
            16_000
        );
        assert_eq!(u16::from_le_bytes(rec.wav[22..24].try_into().unwrap()), 1);
        assert!((rec.seconds - 1.0).abs() < 0.01 && !rec.truncated);
        assert_eq!(backend.stopped.load(std::sync::atomic::Ordering::SeqCst), 1);
        // A stopped recording is gone.
        assert_eq!(mic.stop(&id).unwrap_err().code, "no_recording");
    }

    #[test]
    fn low_rates_are_upsampled_and_long_recordings_cut_at_the_limit() {
        let sink = MicSink::new();
        sink.push(&tone(8_000, 1, 1.0), 1, 8_000);
        assert_eq!(sink.lock().samples.len(), 16_000);
        let sink = MicSink::new();
        let second = tone(16_000, 1, 1.0);
        for _ in 0..(MAX_SECONDS + 2) {
            sink.push(&second, 1, 16_000);
        }
        let b = sink.lock();
        assert_eq!(b.samples.len(), MAX_SAMPLES);
        assert!(b.truncated);
        const { assert!(44 + MAX_SAMPLES * 2 < 20 * 1024 * 1024) };
    }

    #[test]
    fn refusals_and_failures_say_why() {
        for (e, code, status) in [
            (MicError::Denied, "mic_denied", 403),
            (MicError::NoDevice, "mic_no_device", 404),
        ] {
            let mic = Mic::new(Some(FakeBackend::new(Script::Refuse(e))));
            let got = mic.start().unwrap_err();
            assert_eq!((got.code, got.status), (code, status));
        }
        let mic = Mic::new(Some(FakeBackend::new(Script::FailLater(
            "unplugged".into(),
        ))));
        let id = mic.start().unwrap();
        assert_eq!(mic.stop(&id).unwrap_err().code, "mic_failed");
        let mic = Mic::new(Some(FakeBackend::new(Script::Audio(
            vec![0.0; 16_000],
            1,
            16_000,
        ))));
        let id = mic.start().unwrap();
        assert_eq!(mic.stop(&id).unwrap_err().code, "mic_silent");
        let mic = Mic::new(Some(FakeBackend::new(Script::Audio(vec![], 1, 16_000))));
        let id = mic.start().unwrap();
        assert_eq!(mic.stop(&id).unwrap_err().code, "mic_empty");
        assert_eq!(Mic::new(None).start().unwrap_err().code, "mic_unavailable");
    }

    #[test]
    fn a_new_start_or_cancel_drops_the_old_recording() {
        let backend = FakeBackend::new(Script::Audio(tone(16_000, 1, 0.5), 1, 16_000));
        let mic = Mic::new(Some(backend.clone()));
        let first = mic.start().unwrap();
        let second = mic.start().unwrap();
        assert_ne!(first, second);
        assert_eq!(backend.stopped.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(mic.stop(&first).unwrap_err().code, "no_recording");
        mic.cancel("someone-else");
        assert!(mic.slot().is_some(), "a wrong id cancels nothing");
        mic.cancel(&second);
        assert!(mic.slot().is_none());
        assert_eq!(backend.stopped.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn bridge_routes_record_stop_and_cancel_behind_the_token() {
        use super::super::bridge;
        use super::super::core::{Desktop, DesktopConfig};
        let t = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new(Script::Audio(tone(44_100, 1, 0.5), 1, 44_100));
        let desktop = Desktop::new(DesktopConfig::new(t.path().join("d"), true, None));
        let b = bridge::start_with_mic(desktop, Some(backend.clone()))
            .await
            .unwrap();
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let post = |path: &str, body: serde_json::Value| {
            http.post(format!("{}{path}", b.url))
                .bearer_auth(b.token.expose())
                .header("content-type", "application/json")
                .body(body.to_string())
        };
        // No token, or from a web page: refused before any capture starts.
        let r = http
            .post(format!("{}/v1/mic/start", b.url))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 401);
        let r = post("/v1/mic/start", serde_json::json!({}))
            .header("origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 403);
        assert_eq!(backend.stopped.load(std::sync::atomic::Ordering::SeqCst), 0);

        let r = post("/v1/mic/start", serde_json::json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let v: serde_json::Value = serde_json::from_slice(&r.bytes().await.unwrap()).unwrap();
        assert_eq!(
            (v["max_seconds"].as_u64(), v["rate"].as_u64()),
            (Some(600), Some(16_000))
        );
        let id = v["recording"].as_str().unwrap().to_owned();
        let r = post("/v1/mic/stop", serde_json::json!({"recording": id}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["content-type"], "audio/wav");
        assert_eq!(r.headers()["cache-control"], "no-store");
        let wav = r.bytes().await.unwrap();
        assert_eq!(wav.len(), 44 + 8_000 * 2);
        let r = post("/v1/mic/stop", serde_json::json!({"recording": id}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 404);

        let r = post("/v1/mic/start", serde_json::json!({}))
            .send()
            .await
            .unwrap();
        let id: serde_json::Value = serde_json::from_slice(&r.bytes().await.unwrap()).unwrap();
        let r = post(
            "/v1/mic/cancel",
            serde_json::json!({"recording": id["recording"]}),
        )
        .send()
        .await
        .unwrap();
        assert_eq!(r.status(), 204);
        assert_eq!(backend.stopped.load(std::sync::atomic::Ordering::SeqCst), 2);
        let r = post(
            "/v1/mic/stop",
            serde_json::json!({"recording": "x", "more": 1}),
        )
        .send()
        .await
        .unwrap();
        assert_eq!(r.status(), 400);
        b.stop().await;

        // A refused microphone is a clear error; a bridge without one says so.
        let backend = FakeBackend::new(Script::Refuse(MicError::Denied));
        let desktop = Desktop::new(DesktopConfig::new(t.path().join("e"), true, None));
        let b = bridge::start_with_mic(desktop, Some(backend))
            .await
            .unwrap();
        let r = http
            .post(format!("{}/v1/mic/start", b.url))
            .bearer_auth(b.token.expose())
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 403);
        let v: serde_json::Value = serde_json::from_slice(&r.bytes().await.unwrap()).unwrap();
        assert_eq!(v["error"]["code"], "mic_denied");
        b.stop().await;
        let desktop = Desktop::new(DesktopConfig::new(t.path().join("f"), true, None));
        let b = bridge::start(desktop).await.unwrap();
        let r = http
            .post(format!("{}/v1/mic/start", b.url))
            .bearer_auth(b.token.expose())
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 503);
        b.stop().await;
    }
}
