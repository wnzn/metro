//! Voice: speech to text for the composers and text to speech for reading
//! messages aloud, on a person's own `transcription` and `speech` model
//! connections (or ones shared with them), never anyone else's otherwise.
//!
//! - `POST /v1/voice/transcribe[?space_id=SID]`: the body is one recording
//!   (`Content-Type` an audio type such as `audio/webm`), at most
//!   [`metro_model_protocol::TRANSCRIBE_MAX_AUDIO_BYTES`]; answers
//!   `{"text"}`. The text goes back to the person only: it is never posted,
//!   stored or sent anywhere else by this endpoint.
//! - `POST /v1/voice/speech` with `{"text", "space_id"?, "automatic_revision"?}`: answers MP3
//!   bytes (`Cache-Control: no-store`).
//! - `GET|PUT /v1/voice/settings`: the person's choices: which connection
//!   (null: their own default of that capability), the voice, and whether
//!   agent replies are read aloud automatically (off by default).
//!
//! Audio and text pass through memory for the one request: Metro never
//! stores, logs or indexes them. Whoever runs the endpoint (OpenAI, an
//! operator's server, the owner of a shared connection's endpoint) receives
//! them. `space_id` names the Space whose conversation the request is for,
//! so a connection shared with that Space can be used; the caller must be a
//! member (else 404), rechecked by every provider call.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, ApiResult};
use crate::auth::Human;
use crate::providers::{Capability, ProviderError, UseError, sharing, store};

/// The voice used when a person picked none (one of OpenAI's).
pub const DEFAULT_VOICE: &str = "alloy";
/// How long the apps let one recording run, in seconds.
pub const MAX_RECORDING_SECONDS: u64 = 5 * 60;
const NOT_SET_UP: &str = "voice_not_set_up";

pub fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS voice_settings (
             user_id                  TEXT PRIMARY KEY NOT NULL,
             transcription_connection TEXT,
             speech_connection        TEXT,
             voice                    TEXT,
             read_replies_aloud       INTEGER NOT NULL DEFAULT 0
                 CHECK (read_replies_aloud IN (0, 1)),
             updated_at               INTEGER NOT NULL
         );",
    )
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/voice/transcribe",
            post(transcribe).layer(DefaultBodyLimit::max(
                metro_model_protocol::TRANSCRIBE_MAX_AUDIO_BYTES,
            )),
        )
        .route("/v1/voice/speech", post(speech))
        .route("/v1/voice/settings", get(get_settings).put(put_settings))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Settings {
    transcription: Option<String>,
    speech: Option<String>,
    voice: Option<String>,
    read_replies_aloud: bool,
    revision: i64,
}

fn read(conn: &Connection, user: &str) -> rusqlite::Result<Settings> {
    Ok(conn
        .query_row(
            "SELECT transcription_connection, speech_connection, voice, read_replies_aloud, updated_at
             FROM voice_settings WHERE user_id = ?1",
            [user],
            |r| {
                Ok(Settings {
                    transcription: r.get(0)?,
                    speech: r.get(1)?,
                    voice: r.get(2)?,
                    read_replies_aloud: r.get(3)?,
                    revision: r.get(4)?,
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

fn write(conn: &Connection, user: &str, s: &Settings) -> rusqlite::Result<()> {
    // Also serves as the consent revision: an off/on cycle in the same
    // millisecond must not make a pending automatic request current again.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    conn.execute(
        "INSERT INTO voice_settings
             (user_id, transcription_connection, speech_connection, voice, read_replies_aloud,
              updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (user_id) DO UPDATE SET
             transcription_connection = excluded.transcription_connection,
             speech_connection = excluded.speech_connection,
             voice = excluded.voice,
             read_replies_aloud = excluded.read_replies_aloud,
             updated_at = max(voice_settings.updated_at + 1, excluded.updated_at)",
        params![
            user,
            s.transcription,
            s.speech,
            s.voice,
            s.read_replies_aloud,
            now
        ],
    )?;
    Ok(())
}

/// Whether `caller` may use connection `id` for `capability` somewhere now:
/// their own, an organization share, or a share with a Space both they and
/// its owner belong to. Only for validating a saved choice; every use checks
/// its own scope again.
fn usable_somewhere(
    conn: &Connection,
    caller: &str,
    id: &str,
    capability: Capability,
) -> rusqlite::Result<bool> {
    let Some(row) = store::find(conn, id)? else {
        return Ok(false);
    };
    if row.capability != capability || row.model.is_empty() {
        return Ok(false);
    }
    if sharing::visible(conn, caller, None, &row)?.is_some() {
        return Ok(true);
    }
    for sid in store::share_of(conn, &row.id)?.space_ids {
        if sharing::visible(conn, caller, Some(&sid), &row)?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What Settings shows for one capability: the saved choice and the
/// connection that would be used now (without a scope).
fn choice_view(
    conn: &Connection,
    caller: &str,
    chosen: Option<&str>,
    capability: Capability,
) -> rusqlite::Result<Value> {
    let row = match chosen {
        Some(id) => store::find(conn, id)?
            .filter(|_| usable_somewhere(conn, caller, id, capability).unwrap_or(false)),
        None => store::default_for(conn, caller, capability)?,
    };
    let entry = row
        .as_ref()
        .and_then(|r| crate::providers::catalog::find(&r.provider_id));
    Ok(json!({
        "connection_id": chosen,
        "effective": row.map(|r| json!({
            "connection_id": r.id,
            "name": r.name,
            "model": r.model,
            "owned": r.user_id == caller,
            "provider_name": entry.map(|e| e.name.clone()),
        })),
    }))
}

fn view(conn: &Connection, caller: &str, s: &Settings) -> rusqlite::Result<Value> {
    Ok(json!({
        "transcription": choice_view(conn, caller, s.transcription.as_deref(), Capability::Transcription)?,
        "speech": choice_view(conn, caller, s.speech.as_deref(), Capability::Speech)?,
        "voice": s.voice,
        "default_voice": DEFAULT_VOICE,
        "read_replies_aloud": s.read_replies_aloud,
        "automatic_revision": s.revision,
        "max_recording_seconds": MAX_RECORDING_SECONDS,
        "max_audio_bytes": metro_model_protocol::TRANSCRIBE_MAX_AUDIO_BYTES,
        "max_speech_chars": metro_model_protocol::SPEECH_MAX_CHARS,
    }))
}

async fn get_settings(State(state): State<AppState>, who: Human) -> ApiResult<Response> {
    let user = who.id.clone();
    state
        .db
        .call(move |db| {
            let conn = db.lock();
            let s = read(&conn, &user)?;
            Ok(view(&conn, &user, &s)?)
        })
        .await
        .map(|v| ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response())
        .map_err(ApiError::internal)
}

/// `Some(None)` for an explicit `null`, `None` when the field is absent.
fn explicit_null<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsBody {
    #[serde(default, deserialize_with = "explicit_null")]
    transcription_connection_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    speech_connection_id: Option<Option<String>>,
    /// `null` or `""`: the default voice.
    #[serde(default, deserialize_with = "explicit_null")]
    voice: Option<Option<String>>,
    #[serde(default)]
    read_replies_aloud: Option<bool>,
}

async fn put_settings(
    State(state): State<AppState>,
    who: Human,
    body: Result<Json<SettingsBody>, axum::extract::rejection::JsonRejection>,
) -> ApiResult<Json<Value>> {
    let Json(body) = body?;
    let voice = match body.voice {
        None => None,
        Some(v) => Some(
            match v.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                None => None,
                Some(v) if metro_model_protocol::valid_voice(v) => Some(v.to_owned()),
                Some(_) => {
                    return Err(ApiError::bad_request(
                        "voice must be 1 to 64 letters, digits or _ - . + :",
                    ));
                }
            },
        ),
    };
    let check_id = |id: &Option<Option<String>>| -> ApiResult<()> {
        if let Some(Some(id)) = id
            && !crate::providers::api::valid_connection_id(id)
        {
            return Err(ApiError::bad_request("that connection doesn't exist"));
        }
        Ok(())
    };
    check_id(&body.transcription_connection_id)?;
    check_id(&body.speech_connection_id)?;
    let user = who.id.clone();
    let saved = state
        .db
        .call(move |db| {
            let conn = db.lock();
            let mut s = read(&conn, &user)?;
            for (field, wanted, capability) in [
                (
                    &mut s.transcription,
                    body.transcription_connection_id,
                    Capability::Transcription,
                ),
                (&mut s.speech, body.speech_connection_id, Capability::Speech),
            ] {
                match wanted {
                    None => {}
                    Some(None) => *field = None,
                    Some(Some(id)) => {
                        if !usable_somewhere(&conn, &user, &id, capability)? {
                            return Ok(Err(capability));
                        }
                        *field = Some(id);
                    }
                }
            }
            if let Some(voice) = voice {
                s.voice = voice;
            }
            if let Some(flag) = body.read_replies_aloud {
                s.read_replies_aloud = flag;
            }
            write(&conn, &user, &s)?;
            Ok(Ok(view(&conn, &user, &read(&conn, &user)?)?))
        })
        .await
        .map_err(ApiError::internal)?;
    match saved {
        Ok(v) => Ok(Json(v)),
        Err(capability) => Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            match capability {
                Capability::Speech => "choose a text to speech connection you can use",
                _ => "choose a speech to text connection you can use",
            },
        )),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    #[serde(default)]
    space_id: Option<String>,
}

/// The connection `caller` uses for `capability` in `space`, after checking
/// they are a member there.
async fn connection_for(
    state: &AppState,
    caller: &str,
    space: Option<&str>,
    capability: Capability,
) -> ApiResult<String> {
    let (user, sid) = (caller.to_owned(), space.map(str::to_owned));
    let found = state
        .db
        .call(move |db| {
            let conn = db.lock();
            if let Some(sid) = &sid
                && !store::is_member(&conn, sid, &user)?
            {
                return Ok(Err(()));
            }
            let s = read(&conn, &user)?;
            let chosen = match capability {
                Capability::Speech => s.speech,
                _ => s.transcription,
            };
            Ok(Ok(match chosen {
                Some(id) => Some(id),
                None => store::default_for(&conn, &user, capability)?.map(|r| r.id),
            }))
        })
        .await
        .map_err(ApiError::internal)?
        .map_err(|()| ApiError::not_found("no such Space"))?;
    found.ok_or_else(|| {
        ApiError::new(
            StatusCode::CONFLICT,
            match capability {
                Capability::Speech => {
                    "Read aloud isn't set up: add a text to speech connection in Settings → Voice"
                }
                _ => "Dictation isn't set up: add a speech to text connection in Settings → Voice",
            },
        )
        .with_code(NOT_SET_UP)
    })
}

pub(crate) fn provider_error(e: ProviderError) -> ApiError {
    // A choice that stopped being usable reads as "not set up", not as a
    // missing resource.
    match &e {
        ProviderError::Use(UseError::NotFound | UseError::Revoked) => ApiError::new(
            StatusCode::CONFLICT,
            "your voice connection can't be used here any more; choose another in Settings → \
             Voice",
        )
        .with_code(NOT_SET_UP),
        _ => ApiError::new(e.status(), e.to_string()),
    }
}

async fn transcribe(
    State(state): State<AppState>,
    who: Human,
    query: Result<Query<Scope>, axum::extract::rejection::QueryRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let Query(scope) = query.map_err(|e| ApiError::bad_request(e.body_text()))?;
    let mime = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if metro_model_protocol::canonical_audio_type(mime).is_none() {
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "send the recording as WebM, Ogg, WAV, MP3, M4A or FLAC",
        ));
    }
    let space = scope.space_id.as_deref();
    let id = connection_for(&state, &who.id, space, Capability::Transcription).await?;
    let text = crate::providers::transcribe(&state, &who.id, space, &id, mime, body.into(), None)
        .await
        .map_err(provider_error)?;
    Ok(Json(json!({ "text": text })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpeechBody {
    text: String,
    #[serde(default)]
    space_id: Option<String>,
    #[serde(default, deserialize_with = "automatic_revision")]
    automatic_revision: Option<i64>,
}

// An explicit null must not turn automatic speech into manual speech.
fn automatic_revision<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    i64::deserialize(d).map(Some)
}

/// Whether `user`'s automatic Read aloud is on at exactly `revision`.
/// Called with the database lock held (also at a device claim).
pub(crate) fn automatic_current(
    conn: &Connection,
    user: &str,
    revision: i64,
) -> rusqlite::Result<bool> {
    let s = read(conn, user)?;
    Ok(s.read_replies_aloud && s.revision == revision)
}

pub(crate) async fn check_automatic(
    state: &AppState,
    caller: &str,
    revision: i64,
) -> ApiResult<()> {
    let user = caller.to_owned();
    let allowed = state
        .db
        .call(move |db| Ok(automatic_current(&db.lock(), &user, revision)?))
        .await
        .map_err(ApiError::internal)?;
    if !allowed {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "Automatic reading is off or its settings have changed",
        )
        .with_code("voice_automatic_stale"));
    }
    Ok(())
}

async fn speech(
    State(state): State<AppState>,
    who: Human,
    body: Result<Json<SpeechBody>, axum::extract::rejection::JsonRejection>,
) -> ApiResult<Response> {
    let Json(body) = body?;
    if body.text.chars().count() > metro_model_protocol::SPEECH_MAX_CHARS {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "that text is too long to read aloud in one go",
        ));
    }
    let space = body.space_id.as_deref();
    let id = connection_for(&state, &who.id, space, Capability::Speech).await?;
    let user = who.id.clone();
    let voice = state
        .db
        .call(move |db| Ok(read(&db.lock(), &user)?.voice))
        .await
        .map_err(ApiError::internal)?
        .unwrap_or_else(|| DEFAULT_VOICE.to_owned());
    let audio = crate::providers::speak(
        &state,
        &who.id,
        space,
        &id,
        &body.text,
        &voice,
        body.automatic_revision,
    )
    .await?;
    Ok((
        [
            (header::CONTENT_TYPE, "audio/mpeg"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        audio,
    )
        .into_response())
}
