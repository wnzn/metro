//! Voice over real HTTP, against a loopback fake of OpenAI's audio API
//! (`/v1/audio/transcriptions`, `/v1/audio/speech`, `/v1/models`): the
//! `transcription` and `speech` capabilities, per-capability defaults,
//! the operator allowlist for server-stored base URLs (plain HTTP allowed),
//! sharing (Space shares only in that Space, while both are members), the
//! transcribe and speech endpoints and their bounds, and that nothing of
//! the audio or text is kept by the server.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use metro_server::auth::{AuthFailure, AuthFuture, HumanAuth, UserIdentity};
use metro_server::db::Db;
use metro_server::providers::ProviderService;
use metro_server::providers::secret::MasterKey;
use metro_server::{AppState, Config, Limits, router};
use reqwest::StatusCode;
use serde_json::{Value, json};

const ALICE: &str = "alice-token";
const BOB: &str = "bob-token";
const CAROL: &str = "carol-token";
const KEY: &str = "sk-voice-very-secret-0123456789";
/// Bytes that stand for a recording; they must never be stored.
const RECORDING: &[u8] = b"OggS-METRO-RECORDING-SENTINEL-41";
/// Text that is read aloud; it must never be stored either.
const SPOKEN: &str = "Read this METRO-SPOKEN-SENTINEL-77 aloud";
const MP3: &[u8] = b"ID3-fake-mp3-bytes";

struct FakeAuth(HashMap<String, UserIdentity>);

impl HumanAuth for FakeAuth {
    fn identity<'a>(&'a self, bearer: &'a str) -> AuthFuture<'a> {
        Box::pin(async move {
            self.0
                .get(bearer)
                .cloned()
                .ok_or_else(|| AuthFailure::Rejected("unknown token".to_owned()))
        })
    }
    fn namespace(&self) -> &str {
        "dev"
    }
}

fn auth() -> Arc<FakeAuth> {
    let user = |id: &str| UserIdentity {
        id: id.to_owned(),
        actor: id.to_owned(),
    };
    Arc::new(FakeAuth(HashMap::from([
        (ALICE.to_owned(), user("alice")),
        (BOB.to_owned(), user("bob")),
        (CAROL.to_owned(), user("carol")),
    ])))
}

#[derive(Clone, Debug)]
struct Seen {
    path: String,
    authorization: Option<String>,
    content_type: String,
    body: Vec<u8>,
}

struct Fixture {
    base_url: String,
    seen: Arc<Mutex<Vec<Seen>>>,
    speech_hold: Arc<Mutex<Option<tokio::sync::oneshot::Receiver<()>>>>,
}

impl Fixture {
    async fn start() -> Self {
        let seen = Arc::new(Mutex::new(Vec::<Seen>::new()));
        let record = |seen: &Arc<Mutex<Vec<Seen>>>, path: &str, h: &HeaderMap, body: &[u8]| {
            seen.lock().unwrap().push(Seen {
                path: path.to_owned(),
                authorization: h
                    .get("authorization")
                    .map(|v| v.to_str().unwrap().to_owned()),
                content_type: h
                    .get("content-type")
                    .map(|v| v.to_str().unwrap().to_owned())
                    .unwrap_or_default(),
                body: body.to_vec(),
            });
        };
        let (s1, s2, s3) = (seen.clone(), seen.clone(), seen.clone());
        let speech_hold = Arc::new(Mutex::new(None::<tokio::sync::oneshot::Receiver<()>>));
        let hold = speech_hold.clone();
        let app = Router::new()
            .route(
                "/v1/models",
                get(move |h: HeaderMap| {
                    let seen = s1.clone();
                    async move {
                        record(&seen, "/v1/models", &h, b"");
                        Json(json!({"data": [{"id": "whisper-1"}, {"id": "tts-1"},
                                             {"id": "gpt-4o-mini-transcribe"}]}))
                    }
                }),
            )
            .route(
                "/v1/audio/transcriptions",
                post(move |h: HeaderMap, body: Bytes| {
                    let seen = s2.clone();
                    async move {
                        record(&seen, "/v1/audio/transcriptions", &h, &body);
                        Json(json!({"text": "  hello from the fixture  "}))
                    }
                }),
            )
            .route(
                "/v1/audio/speech",
                post(move |h: HeaderMap, body: Bytes| {
                    let seen = s3.clone();
                    let hold = hold.clone();
                    async move {
                        let wait = hold.lock().unwrap().take();
                        record(&seen, "/v1/audio/speech", &h, &body);
                        if let Some(wait) = wait {
                            wait.await.unwrap();
                        }
                        ([("content-type", "audio/mpeg")], MP3.to_vec()).into_response()
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            base_url: format!("http://{addr}/v1"),
            seen,
            speech_hold,
        }
    }

    fn seen(&self, path: &str) -> Vec<Seen> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.path == path)
            .cloned()
            .collect()
    }
}

#[tokio::test]
async fn automatic_speech_rechecks_account_consent_before_and_after_the_provider() {
    let s = Server::start().await;
    s.connect(ALICE, "custom-speech", "tts-1").await;
    let settings = "/v1/voice/settings";
    let (_, on) = s
        .put(ALICE, settings, json!({"read_replies_aloud": true}))
        .await;
    let request = json!({"text": SPOKEN, "automatic_revision": on["automatic_revision"]});
    let (release, hold) = tokio::sync::oneshot::channel();
    *s.fixture.speech_hold.lock().unwrap() = Some(hold);
    let other_client = reqwest::Client::new();
    let set = |enabled| {
        other_client
            .put(format!("{}{settings}", s.base))
            .bearer_auth(ALICE)
            .json(&json!({"read_replies_aloud": enabled}))
            .send()
    };
    let (pending, ()) = tokio::join!(s.speech(ALICE, request.clone()), async {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while s.fixture.seen("/v1/audio/speech").is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(set(false).await.unwrap().status(), StatusCode::OK);
        let (status, _, body) = s.speech(ALICE, request.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap()["code"],
            "voice_automatic_stale"
        );
        assert_eq!(s.fixture.seen("/v1/audio/speech").len(), 1);
        // Turning it back on must not revive the pending request.
        assert_eq!(set(true).await.unwrap().status(), StatusCode::OK);
        release.send(()).unwrap();
    });
    assert_eq!(pending.0, StatusCode::FORBIDDEN);
    assert_ne!(pending.2, MP3);
    assert_eq!(s.speech(ALICE, request).await.0, StatusCode::FORBIDDEN);
    assert_eq!(s.fixture.seen("/v1/audio/speech").len(), 1);
    assert_eq!(set(false).await.unwrap().status(), StatusCode::OK);
    let manual = s.speech(ALICE, json!({"text": SPOKEN})).await;
    assert_eq!(manual.0, StatusCode::OK);
    assert_eq!(manual.2, MP3);
}

struct Server {
    base: String,
    http: reqwest::Client,
    db_path: std::path::PathBuf,
    _dir: tempfile::TempDir,
    fixture: Fixture,
}

impl Server {
    async fn start() -> Self {
        let fixture = Fixture::start().await;
        let config = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            db_path: ":memory:".into(),
            model: None,
            limits: Limits::default(),
            org_admins: vec![],
        };
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("metro.db");
        let mut state = AppState::new(config, Db::open(&db_path).unwrap(), auth())
            .await
            .unwrap();
        let master =
            MasterKey::parse(&base64::engine::general_purpose::STANDARD.encode([9u8; 32])).unwrap();
        // Plain HTTP is fine for an approved endpoint.
        state.providers =
            ProviderService::new(Some(master), vec![fixture.base_url.clone()]).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = router(state.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            base,
            http: reqwest::Client::new(),
            db_path,
            _dir: dir,
            fixture,
        }
    }

    async fn send(
        &self,
        method: reqwest::Method,
        token: &str,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(token);
        if let Some(body) = body {
            req = req.json(&body);
        }
        let r = req.send().await.unwrap();
        let status = r.status();
        (status, r.json().await.unwrap_or(Value::Null))
    }

    async fn post(&self, token: &str, path: &str, body: Value) -> (StatusCode, Value) {
        self.send(reqwest::Method::POST, token, path, Some(body))
            .await
    }

    async fn put(&self, token: &str, path: &str, body: Value) -> (StatusCode, Value) {
        self.send(reqwest::Method::PUT, token, path, Some(body))
            .await
    }

    async fn connect(&self, token: &str, provider: &str, model: &str) -> String {
        let (status, c) = self
            .post(
                token,
                "/v1/providers",
                json!({"name": provider, "provider_id": provider, "model": model,
                       "base_url": self.fixture.base_url, "api_key": KEY}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{c}");
        c["id"].as_str().unwrap().to_owned()
    }

    async fn transcribe(
        &self,
        token: &str,
        query: &str,
        mime: &str,
        audio: Vec<u8>,
    ) -> (StatusCode, Value) {
        let r = self
            .http
            .post(format!("{}/v1/voice/transcribe{query}", self.base))
            .bearer_auth(token)
            .header("content-type", mime)
            .body(audio)
            .send()
            .await
            .unwrap();
        let status = r.status();
        (status, r.json().await.unwrap_or(Value::Null))
    }

    async fn speech(&self, token: &str, body: Value) -> (StatusCode, HeaderMap, Vec<u8>) {
        let r = self
            .http
            .post(format!("{}/v1/voice/speech", self.base))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap();
        (
            r.status(),
            r.headers().clone(),
            r.bytes().await.unwrap().to_vec(),
        )
    }

    async fn space(&self, token: &str, name: &str, members: &[&str]) -> String {
        let (status, space) = self.post(token, "/v1/spaces", json!({"name": name})).await;
        assert_eq!(status, StatusCode::CREATED, "{space}");
        let sid = space["id"].as_str().unwrap().to_owned();
        for m in members {
            let (status, body) = self
                .post(
                    token,
                    &format!("/v1/spaces/{sid}/members"),
                    json!({"user_id": m}),
                )
                .await;
            assert!(status.is_success(), "{status} {body}");
        }
        sid
    }

    /// Every text and blob cell of the database, for leak checks.
    fn database_text(&self) -> String {
        let conn = rusqlite::Connection::open(&self.db_path).unwrap();
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let mut out = String::new();
        for t in tables {
            let mut stmt = conn.prepare(&format!("SELECT * FROM \"{t}\"")).unwrap();
            let n = stmt.column_count();
            let mut rows = stmt.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                for i in 0..n {
                    if let rusqlite::types::ValueRef::Text(b) | rusqlite::types::ValueRef::Blob(b) =
                        row.get_ref(i).unwrap()
                    {
                        out.push_str(&String::from_utf8_lossy(b));
                        out.push('\n');
                    }
                }
            }
        }
        out
    }
}

#[tokio::test]
async fn voice_connections_transcribe_and_speak_without_storing_audio() {
    let s = Server::start().await;

    // The catalog offers both capabilities, with OpenAI and approved endpoints.
    let (_, catalog) = s
        .send(reqwest::Method::GET, ALICE, "/v1/provider-catalog", None)
        .await;
    let providers = catalog["providers"].as_array().unwrap();
    for (id, capability) in [
        ("openai-transcription", "transcription"),
        ("custom-transcription", "transcription"),
        ("openai-speech", "speech"),
        ("custom-speech", "speech"),
    ] {
        let p = providers
            .iter()
            .find(|p| p["id"] == id)
            .unwrap_or_else(|| panic!("{id}"));
        assert_eq!(p["capability"], capability, "{id}");
        assert_eq!(p["execution"], "server");
    }

    // Not set up yet: a clear refusal, nothing sent anywhere.
    let (status, body) = s
        .transcribe(ALICE, "", "audio/webm", RECORDING.to_vec())
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "voice_not_set_up");
    let (status, _, _) = s.speech(ALICE, json!({"text": SPOKEN})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(s.fixture.seen("/v1/audio/transcriptions").is_empty());

    // A base URL off the operator's allowlist is refused, even on plain HTTP.
    let (status, body) = s
        .post(
            ALICE,
            "/v1/providers",
            json!({"name": "x", "provider_id": "custom-transcription", "model": "whisper-1",
                   "base_url": "http://127.0.0.1:9/v1"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // The first connection of each capability becomes its default.
    let stt = s.connect(ALICE, "custom-transcription", "whisper-1").await;
    let tts = s.connect(ALICE, "custom-speech", "tts-1").await;
    let (_, list) = s
        .send(reqwest::Method::GET, ALICE, "/v1/providers", None)
        .await;
    for c in list["connections"].as_array().unwrap() {
        assert_eq!(c["is_default"], true, "{c}");
    }

    // Listing models goes to the approved endpoint with the key.
    let (status, models) = s
        .post(ALICE, &format!("/v1/providers/{stt}/models"), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{models}");
    assert!(
        models["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m == "whisper-1")
    );

    // Settings show what is used.
    let (status, settings) = s
        .send(reqwest::Method::GET, ALICE, "/v1/voice/settings", None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        settings["transcription"]["effective"]["connection_id"],
        stt.as_str()
    );
    assert_eq!(settings["speech"]["effective"]["model"], "tts-1");
    assert_eq!(settings["read_replies_aloud"], false);
    assert_eq!(settings["default_voice"], "alloy");

    // Transcribe: multipart with the saved model, the key, and the recording.
    let (status, body) = s
        .transcribe(ALICE, "", "audio/webm;codecs=opus", RECORDING.to_vec())
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["text"], "hello from the fixture");
    let sent = s.fixture.seen("/v1/audio/transcriptions");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].authorization.as_deref(),
        Some(format!("Bearer {KEY}").as_str())
    );
    assert!(
        sent[0]
            .content_type
            .starts_with("multipart/form-data; boundary=")
    );
    let form = String::from_utf8_lossy(&sent[0].body);
    assert!(form.contains("name=\"model\"\r\n\r\nwhisper-1"), "{form}");
    assert!(form.contains("filename=\"recording.webm\""), "{form}");
    assert!(
        sent[0]
            .body
            .windows(RECORDING.len())
            .any(|w| w == RECORDING)
    );

    // Bounds: an unsupported type, an empty body and an oversized one.
    let (status, _) = s.transcribe(ALICE, "", "text/plain", b"hi".to_vec()).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let (status, _) = s.transcribe(ALICE, "", "audio/webm", vec![]).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let huge = vec![0u8; metro_model_protocol::TRANSCRIBE_MAX_AUDIO_BYTES + 1];
    let (status, _) = s.transcribe(ALICE, "", "audio/webm", huge).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(s.fixture.seen("/v1/audio/transcriptions").len(), 1);

    // Speech: the saved model and voice, MP3 back, never cached.
    let (status, body) = s
        .put(
            ALICE,
            "/v1/voice/settings",
            json!({"voice": "nova", "read_replies_aloud": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["voice"], "nova");
    assert_eq!(body["read_replies_aloud"], true);
    let (status, headers, audio) = s.speech(ALICE, json!({"text": SPOKEN})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "audio/mpeg");
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(audio, MP3);
    let spoken = s.fixture.seen("/v1/audio/speech");
    let request: Value = serde_json::from_slice(&spoken[0].body).unwrap();
    assert_eq!(
        request,
        json!({"model": "tts-1", "input": SPOKEN, "voice": "nova", "response_format": "mp3"})
    );
    let long = "a".repeat(metro_model_protocol::SPEECH_MAX_CHARS + 1);
    let (status, _, _) = s.speech(ALICE, json!({"text": long})).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    let (status, _) = s
        .put(ALICE, "/v1/voice/settings", json!({"voice": "bad voice"}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A chat or wrong-capability connection can't be chosen for voice.
    let (status, _) = s
        .put(
            ALICE,
            "/v1/voice/settings",
            json!({"transcription_connection_id": tts}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Nothing of the recording or the spoken text stayed in the database.
    let stored = s.database_text();
    assert!(!stored.contains("METRO-RECORDING-SENTINEL"));
    assert!(!stored.contains("METRO-SPOKEN-SENTINEL"));
    assert!(!stored.contains("hello from the fixture"));
}

#[tokio::test]
async fn shared_voice_connections_follow_space_membership() {
    let s = Server::start().await;
    let sid = s.space(ALICE, "Team", &["bob"]).await;
    let stt = s.connect(ALICE, "custom-transcription", "whisper-1").await;
    let (status, body) = s
        .put(
            ALICE,
            &format!("/v1/providers/{stt}/sharing"),
            json!({"visibility": "spaces", "space_ids": [sid]}),
        )
        .await;
    assert!(status.is_success(), "{body}");

    // Carol is not in the Space: she can't choose it, and has none.
    let (status, _) = s
        .put(
            CAROL,
            "/v1/voice/settings",
            json!({"transcription_connection_id": stt}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = s
        .transcribe(
            CAROL,
            &format!("?space_id={sid}"),
            "audio/webm",
            RECORDING.to_vec(),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Bob chooses it: it works in that Space, not in his personal Chat.
    let (status, body) = s
        .put(
            BOB,
            "/v1/voice/settings",
            json!({"transcription_connection_id": stt}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["transcription"]["effective"]["owned"], false);
    assert!(!body.to_string().contains(KEY));
    assert!(!body.to_string().contains(&s.fixture.base_url));
    let (status, body) = s
        .transcribe(
            BOB,
            &format!("?space_id={sid}"),
            "audio/webm",
            RECORDING.to_vec(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = s
        .transcribe(BOB, "", "audio/webm", RECORDING.to_vec())
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "voice_not_set_up");

    // Once Bob leaves the Space, the share no longer reaches him.
    let (status, body) = s
        .send(
            reqwest::Method::DELETE,
            ALICE,
            &format!("/v1/spaces/{sid}/members"),
            Some(json!({"user_id": "bob"})),
        )
        .await;
    assert!(status.is_success(), "{status} {body}");
    let before = s.fixture.seen("/v1/audio/transcriptions").len();
    let (status, _) = s
        .transcribe(
            BOB,
            &format!("?space_id={sid}"),
            "audio/webm",
            RECORDING.to_vec(),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(s.fixture.seen("/v1/audio/transcriptions").len(), before);
}
