//! OpenAI-compatible audio: speech to text (`POST {base}/audio/transcriptions`,
//! multipart, Whisper-style models) and text to speech
//! (`POST {base}/audio/speech`, JSON in, audio bytes out).
//!
//! Same rules as the other typed clients: no redirects, bounded reads, fixed
//! error texts that never carry a key, URL, audio or text. Audio passes
//! through memory only; nothing here writes or logs it.

use std::time::Duration;

use serde_json::{Value, json};

use crate::client::{ClientError, R, bad_request, valid_model_name};

/// Largest audio upload sent for transcription (OpenAI's own limit is 25 MB).
pub const TRANSCRIBE_MAX_AUDIO_BYTES: usize = 20 * 1024 * 1024;
/// Longest WAV recording accepted, in seconds (other containers are bounded
/// by size only: their length isn't known without decoding them).
pub const TRANSCRIBE_MAX_WAV_SECONDS: u64 = 10 * 60;
/// Largest transcription answer read.
pub const TRANSCRIBE_MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// Longest text read aloud in one call, in characters (OpenAI's limit).
pub const SPEECH_MAX_CHARS: usize = 4096;
/// Largest audio answer read.
pub const SPEECH_MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
/// Longest voice name.
pub const MAX_VOICE_CHARS: usize = 64;

/// Largest MP3 a device `speech` job may return, decoded. Below
/// [`SPEECH_MAX_RESPONSE_BYTES`] so its base64 stays near the media relay's
/// bound (4,096 characters of speech is a few MiB of MP3).
pub const DEVICE_SPEECH_MAX_AUDIO_BYTES: usize = 8 * 1024 * 1024;
/// Slack for the JSON around a device audio payload.
const DEVICE_AUDIO_ENVELOPE: usize = 16 * 1024;
/// Largest serialized device `transcribe` request: the base64 of the largest
/// recording plus a small envelope (~26.7 MiB).
pub const DEVICE_TRANSCRIBE_MAX_REQUEST_BYTES: usize =
    base64_len(TRANSCRIBE_MAX_AUDIO_BYTES) + DEVICE_AUDIO_ENVELOPE;
/// Largest serialized device `speech` response: the base64 of
/// [`DEVICE_SPEECH_MAX_AUDIO_BYTES`] plus a small envelope (~10.7 MiB).
pub const DEVICE_SPEECH_MAX_RESPONSE_BYTES: usize =
    base64_len(DEVICE_SPEECH_MAX_AUDIO_BYTES) + DEVICE_AUDIO_ENVELOPE;
/// The only audio type a device `speech` job answers with.
pub const DEVICE_SPEECH_MIME: &str = "audio/mpeg";

/// The padded standard base64 length of `n` bytes.
pub const fn base64_len(n: usize) -> usize {
    n.div_ceil(3) * 4
}

const TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(180);
const SPEECH_TIMEOUT: Duration = Duration::from_secs(120);

/// Audio containers Metro sends for transcription: `(MIME type, file
/// extension)`. The endpoint reads the format from the file name.
const AUDIO_TYPES: &[(&str, &str)] = &[
    ("audio/webm", "webm"),
    ("audio/ogg", "ogg"),
    ("audio/wav", "wav"),
    ("audio/mpeg", "mp3"),
    ("audio/mp4", "m4a"),
    ("audio/flac", "flac"),
];

/// The canonical audio type of `mime` (parameters, case and the usual
/// aliases folded), or `None` when Metro doesn't send it.
pub fn canonical_audio_type(mime: &str) -> Option<&'static str> {
    let base = mime.split(';').next()?.trim().to_ascii_lowercase();
    let base = match base.as_str() {
        "audio/x-wav" | "audio/wave" | "audio/vnd.wave" => "audio/wav",
        "audio/mp3" => "audio/mpeg",
        "audio/x-m4a" | "audio/m4a" | "audio/aac" => "audio/mp4",
        "audio/x-flac" => "audio/flac",
        "video/webm" => "audio/webm",
        other => other,
    };
    AUDIO_TYPES
        .iter()
        .find(|(m, _)| *m == base)
        .map(|(m, _)| *m)
}

fn extension(mime: &str) -> &'static str {
    AUDIO_TYPES
        .iter()
        .find(|(m, _)| *m == mime)
        .map_or("bin", |(_, e)| e)
}

/// The length of a RIFF/WAVE recording in whole seconds, when its header
/// says (`None` for anything else or a header that can't be read).
pub fn wav_seconds(bytes: &[u8]) -> Option<u64> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut at = 12;
    let mut byte_rate = None;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().ok()?) as usize;
        let body = at + 8;
        if id == b"fmt " && body + 12 <= bytes.len() {
            byte_rate = Some(u32::from_le_bytes(
                bytes[body + 8..body + 12].try_into().ok()?,
            ));
        }
        if id == b"data" {
            let rate = byte_rate.filter(|r| *r > 0)? as u64;
            // A streamed header may claim more than was sent: count what is here.
            let data = (size as u64).min((bytes.len() - body) as u64);
            return Some(data / rate);
        }
        at = body.checked_add(size)?.checked_add(size & 1)?;
    }
    None
}

/// A voice name: 1..=64 characters of letters, digits and `_ - . + :`.
pub fn valid_voice(voice: &str) -> bool {
    !voice.is_empty()
        && voice.chars().count() <= MAX_VOICE_CHARS
        && voice
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | ':'))
}

/// One recording to transcribe, checked before anything is sent.
pub struct TranscribeRequest {
    model: String,
    mime: &'static str,
    audio: Vec<u8>,
    language: Option<String>,
}

impl std::fmt::Debug for TranscribeRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TranscribeRequest")
            .field("model", &self.model)
            .field("mime", &self.mime)
            .field("bytes", &self.audio.len())
            .finish_non_exhaustive()
    }
}

/// Check a transcription: a model name, a supported audio type, 1 byte to
/// [`TRANSCRIBE_MAX_AUDIO_BYTES`], a WAV at most
/// [`TRANSCRIBE_MAX_WAV_SECONDS`] long, and an optional two-to-eight letter
/// language hint (`en`, `fil`).
pub fn check_transcribe_request(
    model: &str,
    mime: &str,
    audio: Vec<u8>,
    language: Option<&str>,
) -> R<TranscribeRequest> {
    if !valid_model_name(model) {
        return Err(bad_request("the model name is not valid"));
    }
    let mime = canonical_audio_type(mime).ok_or_else(|| {
        bad_request("the audio type is not supported (WebM, Ogg, WAV, MP3, M4A or FLAC)")
    })?;
    if audio.is_empty() {
        return Err(bad_request("the recording is empty"));
    }
    if audio.len() > TRANSCRIBE_MAX_AUDIO_BYTES {
        return Err(bad_request("the recording is too large"));
    }
    if mime == "audio/wav" && wav_seconds(&audio).is_some_and(|s| s > TRANSCRIBE_MAX_WAV_SECONDS) {
        return Err(bad_request("the recording is too long"));
    }
    let language = match language.map(str::trim).filter(|l| !l.is_empty()) {
        None => None,
        Some(l) if (2..=8).contains(&l.len()) && l.chars().all(|c| c.is_ascii_alphabetic()) => {
            Some(l.to_ascii_lowercase())
        }
        Some(_) => return Err(bad_request("the language must be a code such as en")),
    };
    Ok(TranscribeRequest {
        model: model.to_owned(),
        mime,
        audio,
        language,
    })
}

/// One multipart/form-data body: `model`, `response_format=json`, the
/// optional `language`, and the recording as `file`.
fn multipart(req: &TranscribeRequest, boundary: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(req.audio.len() + 1024);
    let mut field = |name: &str, value: &str| {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    };
    field("model", &req.model);
    field("response_format", "json");
    if let Some(l) = &req.language {
        field("language", l);
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; \
             filename=\"recording.{}\"\r\nContent-Type: {}\r\n\r\n",
            extension(req.mime),
            req.mime
        )
        .as_bytes(),
    );
    body.extend_from_slice(&req.audio);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

fn boundary() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::from("metro-");
    for _ in 0..2 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

fn authorized(rb: reqwest::RequestBuilder, key: Option<&str>) -> R<reqwest::RequestBuilder> {
    match key.filter(|k| !k.is_empty()) {
        None => Ok(rb),
        Some(k) if k.chars().any(|c| c.is_whitespace() || c.is_control()) || k.len() > 4096 => {
            Err(ClientError::new("the API key is malformed"))
        }
        Some(k) => Ok(rb.bearer_auth(k)),
    }
}

async fn read_bounded(mut resp: reqwest::Response, cap: usize) -> R<Vec<u8>> {
    let too_large = || ClientError::new("the model endpoint's response is too large");
    if resp.content_length().is_some_and(|l| l > cap as u64) {
        return Err(too_large());
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| crate::client::send_error(&e))?
    {
        if buf.len() + chunk.len() > cap {
            return Err(too_large());
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// The text of one recording. The answer must be `{"text": STRING}`; the
/// text is returned trimmed.
pub async fn transcribe(base: &str, key: Option<&str>, req: TranscribeRequest) -> R<String> {
    let url = format!("{}/audio/transcriptions", crate::client::base_url(base)?);
    let boundary = boundary();
    let body = multipart(&req, &boundary);
    drop(req);
    let rb = crate::client::http(TRANSCRIBE_TIMEOUT)?
        .post(url)
        .header("Accept", "application/json")
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body);
    let resp = authorized(rb, key)?
        .send()
        .await
        .map_err(|e| crate::client::send_error(&e))?;
    if !resp.status().is_success() {
        return Err(crate::client::status_error(resp.status()));
    }
    let bytes = read_bounded(resp, TRANSCRIBE_MAX_RESPONSE_BYTES).await?;
    let v: Value = serde_json::from_slice(&bytes)
        .map_err(|_| ClientError::new("the model endpoint's response is not JSON"))?;
    check_transcription(&v)
}

/// The text of a transcription answer `{"text": STRING, ...}`.
pub fn check_transcription(v: &Value) -> R<String> {
    v.get("text")
        .and_then(Value::as_str)
        .map(|t| t.trim().to_owned())
        .ok_or_else(|| {
            ClientError::new("the model endpoint returned an invalid transcription response")
        })
}

/// One text to read aloud, checked before anything is sent.
#[derive(Debug, Clone)]
pub struct SpeechRequest {
    body: Value,
}

/// Check a speech request: a model, 1..=[`SPEECH_MAX_CHARS`] characters of
/// text that isn't only whitespace, and a [`valid_voice`]. The audio comes
/// back as MP3.
pub fn check_speech_request(model: &str, text: &str, voice: &str) -> R<SpeechRequest> {
    if !valid_model_name(model) {
        return Err(bad_request("the model name is not valid"));
    }
    if text.trim().is_empty() {
        return Err(bad_request("there is no text to read"));
    }
    if text.chars().count() > SPEECH_MAX_CHARS {
        return Err(bad_request("the text is too long to read in one go"));
    }
    if !valid_voice(voice) {
        return Err(bad_request("the voice name is not valid"));
    }
    Ok(SpeechRequest {
        body: json!({"model": model, "input": text, "voice": voice, "response_format": "mp3"}),
    })
}

/// Audio of one text, as MP3 bytes. The answer must be audio
/// (`audio/*` or `application/octet-stream`), not empty.
pub async fn speak(base: &str, key: Option<&str>, req: SpeechRequest) -> R<Vec<u8>> {
    let url = format!("{}/audio/speech", crate::client::base_url(base)?);
    let body = serde_json::to_vec(&req.body).map_err(|_| bad_request("cannot encode"))?;
    let rb = crate::client::http(SPEECH_TIMEOUT)?
        .post(url)
        .header("Accept", "audio/mpeg")
        .header("Content-Type", "application/json")
        .body(body);
    let resp = authorized(rb, key)?
        .send()
        .await
        .map_err(|e| crate::client::send_error(&e))?;
    if !resp.status().is_success() {
        return Err(crate::client::status_error(resp.status()));
    }
    let audio_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_ascii_lowercase());
    if !audio_type
        .as_deref()
        .is_none_or(|t| t.starts_with("audio/") || t.starts_with("application/octet-stream"))
    {
        return Err(ClientError::new(
            "the model endpoint returned something that is not audio",
        ));
    }
    let bytes = read_bounded(resp, SPEECH_MAX_RESPONSE_BYTES).await?;
    if bytes.is_empty() {
        return Err(ClientError::new("the model endpoint returned no audio"));
    }
    Ok(bytes)
}

// ---------------------------------------------------------------------------
// The device relay wire: what Metro hands a `device-transcription` or
// `device-speech` connector, and what comes back. Checked in full on both
// sides; error texts are fixed and never carry audio, text, keys or URLs.
//
// - `transcribe` request: `{"model", "mime_type", "audio_base64",
//   "language"?}` (canonical padded base64 of 1 byte to
//   [`TRANSCRIBE_MAX_AUDIO_BYTES`]); response `{"text"}`.
// - `speech` request: `{"model", "input", "voice", "response_format":"mp3"}`;
//   response `{"mime_type":"audio/mpeg", "audio_base64"}` of 1 byte to
//   [`DEVICE_SPEECH_MAX_AUDIO_BYTES`].

use base64::Engine as _;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

fn object_with<'a>(
    v: &'a Value,
    allowed: &[&str],
    what: &'static str,
) -> R<&'a serde_json::Map<String, Value>> {
    let obj = v.as_object().ok_or_else(|| bad_request(what))?;
    if obj.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err(bad_request(what));
    }
    Ok(obj)
}

fn str_field<'a>(obj: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str)
}

/// Canonical padded base64 of at most `max` decoded bytes, decoded. The
/// length is checked before anything is allocated.
fn decode_bounded(data: &str, max: usize) -> Option<Vec<u8>> {
    if data.is_empty() || data.len() > base64_len(max) || !data.len().is_multiple_of(4) {
        return None;
    }
    B64.decode(data).ok().filter(|b| !b.is_empty() && b.len() <= max)
}

impl TranscribeRequest {
    pub fn model(&self) -> &str {
        &self.model
    }

    /// The device job body and its serialized length. The recording is
    /// consumed: its bytes are dropped once encoded.
    pub fn into_device_json(self) -> (Value, usize) {
        let TranscribeRequest {
            model,
            mime,
            audio,
            language,
        } = self;
        let encoded = B64.encode(&audio);
        drop(audio);
        let mut body = json!({"model": model, "mime_type": mime, "audio_base64": encoded});
        if let Some(l) = language {
            body["language"] = Value::String(l);
        }
        let len = crate::json_len(&body);
        (body, len)
    }
}

/// A device `transcribe` request, checked in full like
/// [`check_transcribe_request`].
pub fn parse_device_transcribe(v: &Value) -> R<TranscribeRequest> {
    const WHAT: &str = "the transcription request is not valid";
    let obj = object_with(
        v,
        &["model", "mime_type", "audio_base64", "language"],
        WHAT,
    )?;
    let (Some(model), Some(mime), Some(data)) = (
        str_field(obj, "model"),
        str_field(obj, "mime_type"),
        str_field(obj, "audio_base64"),
    ) else {
        return Err(bad_request(WHAT));
    };
    let language = match obj.get("language") {
        None | Some(Value::Null) => None,
        Some(Value::String(l)) => Some(l.as_str()),
        Some(_) => return Err(bad_request(WHAT)),
    };
    // Only the canonical names travel on the device wire.
    if canonical_audio_type(mime) != Some(mime) {
        return Err(bad_request(
            "the audio type is not supported (WebM, Ogg, WAV, MP3, M4A or FLAC)",
        ));
    }
    let audio = decode_bounded(data, TRANSCRIBE_MAX_AUDIO_BYTES)
        .ok_or_else(|| bad_request("the recording is not valid base64 of a bounded size"))?;
    check_transcribe_request(model, mime, audio, language)
}

/// What a device answers for a transcription.
pub fn device_transcription_response(text: &str) -> Value {
    json!({ "text": text })
}

/// The text of a device's `transcribe` answer: exactly `{"text": STRING}`,
/// at most [`TRANSCRIBE_MAX_RESPONSE_BYTES`], returned trimmed.
pub fn check_device_transcription(v: &Value) -> R<String> {
    const WHAT: &str = "the device returned an invalid transcription response";
    let obj = object_with(v, &["text"], WHAT).map_err(|_| ClientError::new(WHAT))?;
    match str_field(obj, "text") {
        Some(t) if t.len() <= TRANSCRIBE_MAX_RESPONSE_BYTES => Ok(t.trim().to_owned()),
        _ => Err(ClientError::new(WHAT)),
    }
}

impl SpeechRequest {
    /// The device job body (the same JSON the endpoint receives).
    pub fn device_json(&self) -> Value {
        self.body.clone()
    }

    pub fn model(&self) -> &str {
        self.body["model"].as_str().unwrap_or_default()
    }
}

/// A device `speech` request, checked in full like [`check_speech_request`].
pub fn parse_device_speech(v: &Value) -> R<SpeechRequest> {
    const WHAT: &str = "the speech request is not valid";
    let obj = object_with(v, &["model", "input", "voice", "response_format"], WHAT)?;
    let (Some(model), Some(input), Some(voice)) = (
        str_field(obj, "model"),
        str_field(obj, "input"),
        str_field(obj, "voice"),
    ) else {
        return Err(bad_request(WHAT));
    };
    match obj.get("response_format") {
        None => {}
        Some(Value::String(f)) if f == "mp3" => {}
        Some(_) => return Err(bad_request(WHAT)),
    }
    check_speech_request(model, input, voice)
}

/// What a device answers for speech: the MP3 as base64, at most
/// [`DEVICE_SPEECH_MAX_AUDIO_BYTES`].
pub fn device_speech_response(audio: &[u8]) -> R<Value> {
    if audio.is_empty() {
        return Err(ClientError::new("the model endpoint returned no audio"));
    }
    if audio.len() > DEVICE_SPEECH_MAX_AUDIO_BYTES {
        return Err(ClientError::new(
            "the model endpoint's audio is too large to send to Metro",
        ));
    }
    Ok(json!({"mime_type": DEVICE_SPEECH_MIME, "audio_base64": B64.encode(audio)}))
}

/// The MP3 of a device's `speech` answer: exactly `{"mime_type":
/// "audio/mpeg", "audio_base64"}` of 1 byte to
/// [`DEVICE_SPEECH_MAX_AUDIO_BYTES`].
pub fn check_device_speech(v: &Value) -> R<Vec<u8>> {
    const WHAT: &str = "the device returned an invalid speech response";
    let obj = object_with(v, &["mime_type", "audio_base64"], WHAT).map_err(|_| ClientError::new(WHAT))?;
    if str_field(obj, "mime_type") != Some(DEVICE_SPEECH_MIME) {
        return Err(ClientError::new(WHAT));
    }
    str_field(obj, "audio_base64")
        .and_then(|d| decode_bounded(d, DEVICE_SPEECH_MAX_AUDIO_BYTES))
        .ok_or_else(|| ClientError::new(WHAT))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(seconds: u32) -> Vec<u8> {
        let rate = 8000u32; // 8 kHz, 8-bit mono: 8000 bytes per second.
        let data = rate * seconds;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&8u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data.to_le_bytes());
        b.resize(b.len() + data as usize, 0x80);
        b
    }

    #[test]
    fn audio_types_fold_aliases_and_refuse_the_rest() {
        assert_eq!(
            canonical_audio_type("audio/webm;codecs=opus"),
            Some("audio/webm")
        );
        assert_eq!(canonical_audio_type("Audio/X-WAV"), Some("audio/wav"));
        assert_eq!(canonical_audio_type("audio/mp3"), Some("audio/mpeg"));
        assert_eq!(canonical_audio_type("audio/x-m4a"), Some("audio/mp4"));
        assert_eq!(canonical_audio_type("text/plain"), None);
        assert_eq!(canonical_audio_type("image/png"), None);
    }

    #[test]
    fn wav_length_is_read_from_its_header() {
        assert_eq!(wav_seconds(&wav(3)), Some(3));
        assert_eq!(wav_seconds(b"not a wav at all"), None);
        let long = wav((TRANSCRIBE_MAX_WAV_SECONDS + 1) as u32);
        let e = check_transcribe_request("whisper-1", "audio/wav", long, None).unwrap_err();
        assert!(e.as_str().contains("too long"));
        assert!(check_transcribe_request("whisper-1", "audio/wav", wav(2), None).is_ok());
    }

    #[test]
    fn transcription_requests_are_bounded() {
        let e = check_transcribe_request("whisper-1", "audio/webm", vec![], None).unwrap_err();
        assert!(e.as_str().contains("empty"));
        let big = vec![0u8; TRANSCRIBE_MAX_AUDIO_BYTES + 1];
        let e = check_transcribe_request("whisper-1", "audio/webm", big, None).unwrap_err();
        assert!(e.as_str().contains("too large"));
        assert!(check_transcribe_request("bad model", "audio/webm", vec![1], None).is_err());
        assert!(check_transcribe_request("whisper-1", "audio/webm", vec![1], Some("e n")).is_err());
        let ok = check_transcribe_request("whisper-1", "audio/webm", vec![1], Some("EN")).unwrap();
        assert_eq!(ok.language.as_deref(), Some("en"));
        let body = String::from_utf8_lossy(&multipart(&ok, "b")).into_owned();
        assert!(body.contains("name=\"model\"\r\n\r\nwhisper-1"));
        assert!(body.contains("filename=\"recording.webm\""));
        assert!(body.ends_with("--b--\r\n"));
    }

    #[test]
    fn speech_requests_are_bounded() {
        assert!(check_speech_request("tts-1", "Hello", "alloy").is_ok());
        assert!(check_speech_request("tts-1", "  ", "alloy").is_err());
        let long = "a".repeat(SPEECH_MAX_CHARS + 1);
        assert!(check_speech_request("tts-1", &long, "alloy").is_err());
        assert!(check_speech_request("tts-1", "Hi", "al loy").is_err());
        assert!(check_speech_request("tts-1", "Hi", "af_bella+af_sky").is_ok());
        assert!(check_transcription(&json!({"text": " hi "})).is_ok_and(|t| t == "hi"));
        assert!(check_transcription(&json!({"words": []})).is_err());
    }

    #[test]
    fn device_transcribe_wire_round_trips_and_is_bounded() {
        let req = check_transcribe_request("whisper-1", "audio/x-wav", wav(1), Some("EN")).unwrap();
        let (body, len) = req.into_device_json();
        assert_eq!(len, serde_json::to_vec(&body).unwrap().len());
        assert_eq!(body["mime_type"], "audio/wav");
        assert_eq!(body["language"], "en");
        let back = parse_device_transcribe(&body).unwrap();
        assert_eq!(back.model(), "whisper-1");
        assert_eq!(back.audio, wav(1));
        // Strict: unknown fields, aliases, bad or empty base64 are refused.
        let mut extra = body.clone();
        extra["url"] = json!("http://example.com/a.wav");
        assert!(parse_device_transcribe(&extra).is_err());
        let mut alias = body.clone();
        alias["mime_type"] = json!("audio/x-wav");
        assert!(parse_device_transcribe(&alias).is_err());
        for bad in ["", "####", "AAA", "AA=="] {
            let mut b = body.clone();
            b["audio_base64"] = json!(bad);
            // "AA==" is one zero byte: a valid (if silent) recording.
            assert_eq!(parse_device_transcribe(&b).is_ok(), bad == "AA==", "{bad}");
        }
        // Larger than the recording bound: refused before decoding.
        let mut huge = body;
        huge["audio_base64"] = json!("A".repeat(base64_len(TRANSCRIBE_MAX_AUDIO_BYTES) + 4));
        let e = parse_device_transcribe(&huge).err().unwrap();
        assert!(!e.as_str().contains("AAAA"));
        assert!(DEVICE_TRANSCRIBE_MAX_REQUEST_BYTES > base64_len(TRANSCRIBE_MAX_AUDIO_BYTES));

        assert_eq!(
            check_device_transcription(&device_transcription_response(" hi ")).unwrap(),
            "hi"
        );
        assert!(check_device_transcription(&json!({"text": "x", "segments": []})).is_err());
        assert!(check_device_transcription(&json!({"text": 1})).is_err());
        let long = "a".repeat(TRANSCRIBE_MAX_RESPONSE_BYTES + 1);
        assert!(check_device_transcription(&json!({ "text": long })).is_err());
    }

    #[test]
    fn device_speech_wire_round_trips_and_is_bounded() {
        let req = check_speech_request("kokoro", "Hello", "af_bella").unwrap();
        let body = req.device_json();
        assert_eq!(parse_device_speech(&body).unwrap().model(), "kokoro");
        let mut wav_out = body.clone();
        wav_out["response_format"] = json!("wav");
        assert!(parse_device_speech(&wav_out).is_err());
        let mut extra = body;
        extra["speed"] = json!(2);
        assert!(parse_device_speech(&extra).is_err());

        let answer = device_speech_response(b"ID3mp3").unwrap();
        assert_eq!(check_device_speech(&answer).unwrap(), b"ID3mp3");
        assert!(device_speech_response(b"").is_err());
        assert!(device_speech_response(&vec![0; DEVICE_SPEECH_MAX_AUDIO_BYTES + 1]).is_err());
        let mut other = answer.clone();
        other["mime_type"] = json!("audio/wav");
        assert!(check_device_speech(&other).is_err());
        let mut extra = answer;
        extra["note"] = json!("x");
        assert!(check_device_speech(&extra).is_err());
        let big = json!({
            "mime_type": "audio/mpeg",
            "audio_base64": "A".repeat(base64_len(DEVICE_SPEECH_MAX_AUDIO_BYTES) + 4),
        });
        assert!(check_device_speech(&big).is_err());
        assert!(
            crate::json_len(&big) > DEVICE_SPEECH_MAX_AUDIO_BYTES
                && DEVICE_SPEECH_MAX_RESPONSE_BYTES < SPEECH_MAX_RESPONSE_BYTES
        );
    }
}
