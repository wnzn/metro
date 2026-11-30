//! HTTP handlers for personal model connections.
//!
//! Every connection belongs to the person who created it, and only they can
//! see, change, share, list models with or delete it: another user's
//! connection id answers 404, exactly like an unknown one, even when it is
//! shared with the caller (shared models are listed by
//! `GET /v1/models/available`, without keys or endpoints). API keys are
//! accepted and never returned (`has_key` says whether one is saved).

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use rig_core::completion::CompletionRequest;
use rig_core::error::ProviderError as RigProviderError;
use rig_core::model::ModelList;
use rig_core::providers::registry::ProviderConfig;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;
use std::time::Duration;

use super::budget::{BudgetedHttp, LISTING_MAX_RESPONSE_BYTES, PROBE_MAX_RESPONSE_BYTES};
use super::catalog::{self, Adapter, Capability, Entry, Execution};
use super::models::{self, ModelView, Thinking};
use super::secret::MAX_API_KEY_BYTES;
use super::store::{self, Row};
use super::{
    LIST_TIMEOUT, MAX_CONNECTIONS_PER_USER, MAX_LISTED_MODELS, MAX_MODEL_CHARS, MAX_NAME_CHARS,
    ProviderError, UseError, normalize_base_url,
};
use crate::AppState;
use crate::api::ApiError;
use crate::auth::Human;
use crate::device_relay::DeviceError;

type ApiResult<T> = Result<T, ApiError>;

const NO_CONNECTION: &str = "no such model connection";
// Codes mean the endpoint PATCH did not commit, not just that it errored.
const ENDPOINT_REJECTED: &str = "endpoint_rejected";
const ENDPOINT_NOT_APPROVED: &str = "endpoint_not_approved";
const ENDPOINT_PROBE_BUSY: &str = "endpoint_probe_busy";
const ENDPOINT_PROBE_FAILED: &str = "endpoint_probe_failed";
const ENDPOINT_CONFLICT: &str = "endpoint_conflict";
const ENDPOINT_MISSING: &str = "endpoint_missing";

fn endpoint_code(endpoint: bool, error: ApiError, code: &'static str) -> ApiError {
    if endpoint {
        error.with_code(code)
    } else {
        error
    }
}

fn bad_request(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, message)
}
fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, NO_CONNECTION)
}
fn conflict(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, message)
}

/// A connection as its owner sees it.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ConnectionView {
    pub id: String,
    pub name: String,
    pub provider_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Only in the owner's view. An old server rejects this PATCH field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint_revision: Option<String>,
    /// Empty until a model is chosen.
    pub model: String,
    pub is_default: bool,
    pub has_key: bool,
    pub execution: Execution,
    /// Fixed by the provider: what this connection is used for.
    pub capability: Capability,
    /// Whether it embeds documents and media (EmbeddingGemma 2 adapters).
    pub media_inputs: bool,
    /// Whether its models take per-model thinking options (self-hosted
    /// OpenAI-compatible endpoints).
    pub custom_thinking: bool,
    /// Its models (`GET /v1/providers/{id}/model-list` has the same list).
    pub models: Vec<ModelView>,
    /// Why the model list could not be fetched on create (`fetch_models`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models_error: Option<String>,
}

impl From<&Row> for ConnectionView {
    fn from(row: &Row) -> Self {
        Self {
            id: row.id.clone(),
            name: row.name.clone(),
            provider_id: row.provider_id.clone(),
            base_url: row.base_url.clone(),
            endpoint_revision: catalog::find(&row.provider_id)
                .filter(|e| !e.is_device())
                .map(|_| row.edit_rev.to_string()),
            model: row.model.clone(),
            is_default: row.is_default,
            has_key: row.sealed_key.is_some(),
            execution: catalog::find(&row.provider_id).map_or(Execution::Server, |e| e.execution),
            capability: row.capability,
            media_inputs: catalog::find(&row.provider_id).is_some_and(|e| e.media_inputs),
            custom_thinking: catalog::find(&row.provider_id).is_some_and(models::custom_thinking),
            models: Vec::new(),
            models_error: None,
        }
    }
}

impl ConnectionView {
    /// The view of `row` with its models, read on `conn`.
    pub fn read(conn: &rusqlite::Connection, row: &Row) -> rusqlite::Result<Self> {
        let mut view = Self::from(row);
        view.models = models::views(row, &models::list(conn, &row.id)?);
        Ok(view)
    }
}

async fn view_of(state: &AppState, row: Row) -> ApiResult<ConnectionView> {
    state
        .db
        .call(move |db| Ok(ConnectionView::read(&db.lock(), &row)?))
        .await
        .map_err(ApiError::internal)
}

/// Connection ids are `pc_` and 32 lowercase hex digits.
pub fn valid_connection_id(id: &str) -> bool {
    id.strip_prefix("pc_").is_some_and(|hex| {
        hex.len() == 32
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn new_connection_id() -> String {
    format!("pc_{}", uuid::Uuid::new_v4().simple())
}

fn check_name(name: &str) -> ApiResult<String> {
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > MAX_NAME_CHARS
        || name.chars().any(char::is_control)
    {
        return Err(bad_request(format!(
            "name must be 1..={MAX_NAME_CHARS} printable characters"
        )));
    }
    Ok(name.to_owned())
}

/// A model id as written, or "" for none. Ids such as `qwen3:4b`,
/// `models/gemini-2.5-pro` or `org/model` are all accepted.
pub fn check_model(model: &str) -> ApiResult<String> {
    let model = model.trim();
    if model.chars().count() > MAX_MODEL_CHARS
        || model.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(bad_request(format!(
            "model must be at most {MAX_MODEL_CHARS} characters without spaces"
        )));
    }
    Ok(model.to_owned())
}

fn check_key(key: &str) -> ApiResult<String> {
    let key = key.trim();
    if key.is_empty() || key.len() > MAX_API_KEY_BYTES || key.chars().any(char::is_control) {
        return Err(bad_request(format!(
            "api_key must be 1..={MAX_API_KEY_BYTES} bytes without control characters"
        )));
    }
    Ok(key.to_owned())
}

fn no_master_key() -> ApiError {
    conflict(
        "API keys cannot be saved: this server has no provider master key configured \
         (METRO_PROVIDER_MASTER_KEY or METRO_PROVIDER_KEY_FILE)",
    )
}

fn device_has_no_key() -> ApiError {
    bad_request(
        "device connections keep their credentials on your device; Metro accepts no api_key or \
         base_url for them",
    )
}

/// The provider `id`, if this server offers it.
fn entry_for(state: &AppState, id: &str) -> ApiResult<&'static Entry> {
    catalog::find(id)
        .filter(|e| catalog::usable(e, state.providers.allowed_base_urls()))
        .ok_or_else(|| bad_request("provider_id is not in this server's provider catalog"))
}

async fn load(state: &AppState, who: &Human, id: &str) -> ApiResult<Row> {
    if !valid_connection_id(id) {
        return Err(not_found());
    }
    let (user, id) = (who.id.clone(), id.to_owned());
    state
        .db
        .call(move |db| Ok(store::get(&db.lock(), &user, &id)?))
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(not_found)
}

// ---- Catalog ----

pub async fn catalog(State(state): State<AppState>, _who: Human) -> Json<serde_json::Value> {
    let allowed = state.providers.allowed_base_urls();
    Json(json!({
        "providers": catalog::view(allowed),
        "allowed_base_urls": allowed,
    }))
}

// ---- Connections ----

pub async fn list(State(state): State<AppState>, who: Human) -> ApiResult<Json<serde_json::Value>> {
    let user = who.id.clone();
    let connections: Vec<ConnectionView> = state
        .db
        .call(move |db| {
            let conn = db.lock();
            store::list(&conn, &user)?
                .iter()
                .map(|row| ConnectionView::read(&conn, row))
                .collect::<rusqlite::Result<_>>()
                .map_err(Into::into)
        })
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({ "connections": connections })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateBody {
    name: String,
    provider_id: String,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    model: Option<String>,
    /// Explicitly make (or not make) this the default for its capability.
    /// When omitted, a connection created with a model becomes the default
    /// if the user has none of that capability yet.
    #[serde(default)]
    is_default: Option<bool>,
    /// Fetch the provider's model list right after saving (server
    /// connections whose provider lists models): every listed chat model is
    /// added, enabled. A failed listing does not fail the create.
    #[serde(default)]
    fetch_models: bool,
    /// Model ids to add by hand (self-hosted endpoints and any provider).
    #[serde(default)]
    models: Vec<ManualModel>,
}

/// A model added by hand on create.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManualModel {
    model_id: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    thinking: Option<Thinking>,
}

pub async fn create(
    State(state): State<AppState>,
    who: Human,
    body: Result<Json<CreateBody>, JsonRejection>,
) -> ApiResult<Response> {
    let Json(body) = body?;
    let name = check_name(&body.name)?;
    let entry = entry_for(&state, body.provider_id.trim())?;
    // An adapter's suggested model only when none is given at all; an
    // explicit "" (choose later) or any other model is kept as written.
    let mut model = check_model(body.model.as_deref().or(entry.default_model).unwrap_or(""))?;
    if body.models.len() > models::MAX_MODELS_PER_CONNECTION {
        return Err(bad_request("too many models"));
    }
    let mut manual: Vec<(String, Option<String>, Option<Thinking>)> = Vec::new();
    for m in body.models {
        let id = check_model(&m.model_id)?;
        if id.is_empty() {
            return Err(bad_request("models[].model_id is required"));
        }
        if manual.iter().any(|(i, ..)| *i == id) {
            return Err(bad_request("models has a duplicate model_id"));
        }
        let name = m
            .display_name
            .as_deref()
            .map(models::check_display_name)
            .transpose()?
            .flatten();
        let thinking = models::thinking_for(entry, m.thinking)?;
        manual.push((id, name, thinking));
    }
    // A connection created with models but no `model` defaults to the first.
    if body.model.is_none()
        && entry.default_model.is_none()
        && let Some((first, ..)) = manual.first()
    {
        model.clone_from(first);
    }
    if body.is_default == Some(true) && model.is_empty() {
        return Err(conflict(
            "a default connection needs a model; choose one first",
        ));
    }
    let id = new_connection_id();

    let (base_url, sealed_key) = if entry.is_device() {
        if body.base_url.is_some() || body.api_key.is_some() {
            return Err(device_has_no_key());
        }
        (None, None)
    } else {
        let base_url = match body.base_url.as_deref() {
            Some(url) => Some(approved_base_url(&state, url, false)?),
            None if entry.default_base_url.is_some() => None,
            None => {
                return Err(bad_request(
                    "this provider has no public endpoint; choose a base_url from \
                     allowed_base_urls",
                ));
            }
        };
        let key = body.api_key.as_deref().map(check_key).transpose()?;
        if entry.requires_key && key.is_none() {
            return Err(bad_request("this provider needs an api_key"));
        }
        let sealed = match key {
            None => None,
            Some(key) => {
                let master = state.providers.master().ok_or_else(no_master_key)?;
                Some(
                    master
                        .seal(&who.id, &id, &key)
                        .map_err(ApiError::internal)?,
                )
            }
        };
        (base_url, sealed)
    };

    let mut row = Row {
        id,
        user_id: who.id.clone(),
        name,
        provider_id: entry.id.clone(),
        base_url,
        model,
        is_default: false,
        sealed_key,
        capability: entry.capability,
        config_rev: 0,
        edit_rev: 0,
    };
    let explicit = body.is_default;
    let saved = state
        .db
        .call(move |db| {
            let mut conn = db.lock();
            row.is_default = match explicit {
                Some(flag) => flag,
                None => {
                    !row.model.is_empty()
                        && store::default_for(&conn, &row.user_id, row.capability)?.is_none()
                }
            };
            if !store::insert(&mut conn, &row, MAX_CONNECTIONS_PER_USER)? {
                return Ok(None);
            }
            let tx = conn.transaction()?;
            for (id, name, thinking) in &manual {
                if id == &row.model {
                    models::patch(
                        &tx,
                        &row.id,
                        id,
                        &models::Patch {
                            display_name: Some(name.clone()),
                            thinking: Some(thinking.clone()),
                            ..models::Patch::default()
                        },
                    )?;
                } else {
                    models::add_manual(&tx, &row.id, id, name.as_deref(), true, thinking.as_ref())?;
                }
            }
            tx.commit()?;
            Ok(Some(row))
        })
        .await
        .map_err(ApiError::internal)?;
    let Some(row) = saved else {
        return Err(conflict(format!(
            "you already have {MAX_CONNECTIONS_PER_USER} model connections"
        )));
    };
    tracing::info!(connection = %row.id, provider = %row.provider_id, "model connection created");
    let mut row = row;
    let mut models_error = None;
    if body.fetch_models && entry.lists_models && super::listed::server_chat(entry, &row) {
        match list_server_models(&state, entry, &row).await {
            Ok(listed) => {
                match super::listed::merge_chat_listing(
                    &state.db,
                    row.clone(),
                    clean_listed(listed),
                )
                .await
                .map_err(ApiError::internal)?
                {
                    Some((settled, _)) => row = settled,
                    None => {
                        models_error = Some("the connection changed while fetching models".into())
                    }
                }
                if explicit == Some(false) && row.is_default {
                    // Only the flag: anything else changed since the listing
                    // keeps its committed value.
                    let (user, cid) = (row.user_id.clone(), row.id.clone());
                    let unset = store::Patch {
                        is_default: Some(false),
                        ..store::Patch::default()
                    };
                    if let store::Patched::Saved(saved) = state
                        .db
                        .call(move |db| {
                            Ok(store::patch(&mut db.lock(), &user, &cid, &unset, None)?)
                        })
                        .await
                        .map_err(ApiError::internal)?
                    {
                        row = saved;
                    }
                }
            }
            Err(e) => models_error = Some(e.message().to_owned()),
        }
    }
    let mut view = view_of(&state, row).await?;
    view.models_error = models_error;
    Ok((StatusCode::CREATED, Json(view)).into_response())
}

/// Clean a listing: valid unique ids in listed order, with usable names.
fn clean_listed(listed: Vec<(String, Option<String>)>) -> Vec<(String, Option<String>)> {
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    for (id, name) in listed {
        let Ok(id) = check_model(&id) else { continue };
        if id.is_empty() || out.iter().any(|(i, _)| *i == id) {
            continue;
        }
        out.push((id, models::clean_listed_name(name.as_deref())));
        if out.len() >= MAX_LISTED_MODELS {
            break;
        }
    }
    out
}

/// `Some(None)` for an explicit `null`, `None` when the field is absent.
fn explicit_null<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

fn approved_base_url(state: &AppState, url: &str, endpoint_patch: bool) -> ApiResult<String> {
    let url =
        normalize_base_url(url).map_err(|e| bad_request(format!("base_url is invalid: {e}")))?;
    if !state.providers.allowed_base_urls().contains(&url) {
        return Err(endpoint_code(
            endpoint_patch,
            bad_request("base_url must be exactly one of this server's allowed_base_urls"),
            ENDPOINT_NOT_APPROVED,
        ));
    }
    Ok(url)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateBody {
    #[serde(default)]
    name: Option<String>,
    /// `""` or `null` clears the model.
    #[serde(default, deserialize_with = "explicit_null")]
    model: Option<Option<String>>,
    #[serde(default)]
    is_default: Option<bool>,
    /// Absent: unchanged. A string: replaces the key. `null`: removes it
    /// (only for providers that do not need one).
    #[serde(default, deserialize_with = "explicit_null")]
    api_key: Option<Option<String>>,
    /// Absent: unchanged. An explicit null cannot reset the endpoint.
    #[serde(default, deserialize_with = "explicit_null")]
    base_url: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit_null")]
    expected_endpoint_revision: Option<Option<String>>,
}

fn endpoint_conflict() -> ApiError {
    conflict("the connection changed while this change was being saved; reload it and try again")
        .with_code(ENDPOINT_CONFLICT)
}

pub async fn update(
    State(state): State<AppState>,
    who: Human,
    Path(id): Path<String>,
    body: Result<Json<UpdateBody>, JsonRejection>,
) -> ApiResult<Json<ConnectionView>> {
    let endpoint = body
        .as_ref()
        .is_ok_and(|Json(body)| body.base_url.is_some());
    let missing = |error: ApiError| {
        endpoint_code(
            endpoint && error.status() == StatusCode::NOT_FOUND,
            error,
            ENDPOINT_MISSING,
        )
    };
    let previous = load(&state, &who, &id).await.map_err(missing)?;
    let Json(body) = body?;
    let expected = match body.expected_endpoint_revision.as_ref() {
        None => None, // Legacy endpoint edits retain their existing preflight and CAS.
        Some(Some(rev)) if endpoint => Some(
            rev.parse::<i64>()
                .ok()
                .filter(|n| *n >= 0 && n.to_string() == *rev)
                .ok_or_else(|| {
                    bad_request("invalid expected_endpoint_revision").with_code(ENDPOINT_REJECTED)
                })?,
        ),
        Some(_) => {
            return Err(endpoint_code(
                endpoint,
                bad_request("expected_endpoint_revision requires a non-null revision and base_url"),
                ENDPOINT_REJECTED,
            ));
        }
    };
    if expected.is_some_and(|rev| rev != previous.edit_rev) {
        return Err(endpoint_conflict());
    }
    let entry = catalog::find(&previous.provider_id).ok_or_else(|| {
        endpoint_code(
            endpoint,
            conflict("this connection's provider is no longer supported"),
            ENDPOINT_REJECTED,
        )
    })?;
    let mut patch = patch_of(&state, entry, &previous, body)
        .map_err(|e| endpoint_code(endpoint, e, ENDPOINT_REJECTED))?;
    patch.edit_rev_is = expected;
    match save_update(&state, entry, patch, previous).await? {
        store::Patched::Saved(row) => Ok(Json(view_of(&state, row).await?)),
        store::Patched::Missing => Err(missing(not_found())),
        store::Patched::DefaultNeedsModel => Err(endpoint_code(
            endpoint,
            default_needs_model(),
            ENDPOINT_REJECTED,
        )),
        store::Patched::Changed => {
            load(&state, &who, &id).await.map_err(missing)?;
            Err(if endpoint {
                endpoint_conflict()
            } else {
                conflict(
                    "the connection changed while this change was being saved; reload it and try again",
                )
            })
        }
    }
}

/// The checked change `body` asks for on `previous`.
fn patch_of(
    state: &AppState,
    entry: &Entry,
    previous: &Row,
    body: UpdateBody,
) -> ApiResult<store::Patch> {
    let mut patch = store::Patch::default();
    if let Some(url) = body.base_url {
        if entry.is_device() {
            return Err(device_has_no_key());
        }
        let url = url.ok_or_else(|| bad_request("base_url must be an approved URL, not null"))?;
        let url = approved_base_url(state, &url, true)?;
        if previous.base_url.as_deref() == Some(url.as_str()) {
            // Named but unchanged: still a precondition of the write.
            patch.base_url_is = Some(url);
        } else {
            patch.base_url = Some(url);
        }
    }
    if let Some(name) = &body.name {
        patch.name = Some(check_name(name)?);
    }
    if let Some(model) = &body.model {
        patch.model = Some(check_model(model.as_deref().unwrap_or(""))?);
    }
    match &body.api_key {
        None => {}
        Some(_) if entry.is_device() => return Err(device_has_no_key()),
        Some(None) if entry.requires_key => {
            return Err(bad_request(
                "this provider needs an api_key; it cannot be removed",
            ));
        }
        Some(None) => patch.sealed_key = Some(None),
        Some(Some(key)) => {
            let key = check_key(key)?;
            let master = state.providers.master().ok_or_else(no_master_key)?;
            patch.sealed_key = Some(Some(
                master
                    .seal(&previous.user_id, &previous.id, &key)
                    .map_err(ApiError::internal)?,
            ));
        }
    }
    patch.is_default = body.is_default;
    Ok(patch)
}

fn default_needs_model() -> ApiError {
    conflict("a default connection needs a model; choose one first")
}

/// The connection as `patch` would leave `previous`.
fn patched(previous: &Row, patch: &store::Patch) -> Row {
    let mut row = previous.clone();
    if let Some(name) = &patch.name {
        row.name = name.clone();
    }
    if let Some(model) = &patch.model {
        row.model = model.clone();
    }
    if let Some(flag) = patch.is_default {
        row.is_default = flag;
    }
    if let Some(key) = &patch.sealed_key {
        row.sealed_key = key.clone();
    }
    if let Some(url) = &patch.base_url {
        row.base_url = Some(url.clone());
    }
    row
}

/// Save `patch`. Fields it doesn't set keep their committed values. A new
/// endpoint is first tested with the connection as `previous` plus the
/// patch, then saved only while the connection still equals `previous`.
async fn save_update(
    state: &AppState,
    entry: &Entry,
    patch: store::Patch,
    previous: Row,
) -> ApiResult<store::Patched> {
    let expected = if patch.base_url.is_some() {
        let candidate = patched(&previous, &patch);
        if candidate.is_default && candidate.model.is_empty() {
            return Err(default_needs_model().with_code(ENDPOINT_REJECTED));
        }
        test_endpoint(state, entry, &candidate).await?;
        Some(previous.clone())
    } else {
        None
    };
    state
        .db
        .call(move |db| {
            Ok(store::patch(
                &mut db.lock(),
                &previous.user_id,
                &previous.id,
                &patch,
                expected.as_ref(),
            )?)
        })
        .await
        .map_err(ApiError::internal)
}

/// Test only the candidate config. Never include upstream response bodies,
/// request data, or arbitrary provider error text in logs or the API response.
async fn test_endpoint(state: &AppState, entry: &Entry, row: &Row) -> ApiResult<()> {
    probe(state, entry, row, LIST_TIMEOUT)
        .await
        .map_err(|e| e.with_code(ENDPOINT_REJECTED))
}

/// [`test_endpoint`] with every upstream call bounded by `deadline`.
async fn probe(state: &AppState, entry: &Entry, row: &Row, deadline: Duration) -> ApiResult<()> {
    if entry.lists_models {
        let result = match entry.adapter {
            Adapter::SystemOne | Adapter::Embeddings | Adapter::Audio => {
                list_typed_models_within(state, entry, row, deadline, ListingPurpose::EndpointProbe)
                    .await
                    .map(|_| ())
            }
            _ => list_server_models_within(
                state,
                entry,
                row,
                deadline,
                ListingPurpose::EndpointProbe,
            )
            .await
            .map(|_| ()),
        };
        return result.map_err(|e| match e.status() {
            StatusCode::BAD_GATEWAY | StatusCode::GATEWAY_TIMEOUT => ApiError::new(
                e.status(),
                format!(
                    "the new endpoint failed its model listing test: {}",
                    e.message()
                ),
            )
            .with_code(ENDPOINT_PROBE_FAILED),
            _ => e,
        });
    }
    if row.model.is_empty() {
        return Err(bad_request(
            "choose a model before testing an endpoint that does not list models",
        ));
    }
    let _permit = listing_permit(state, ListingPurpose::EndpointProbe)?;
    // A spent deadline is a gateway timeout; any other upstream failure is
    // a bad gateway.
    let failed = |what: &str| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            format!("the new endpoint failed its {what} test"),
        )
        .with_code(ENDPOINT_PROBE_FAILED)
    };
    let timed_out = |what: &str| {
        ApiError::new(
            StatusCode::GATEWAY_TIMEOUT,
            format!("the new endpoint failed its {what} test (timed out)"),
        )
        .with_code(ENDPOINT_PROBE_FAILED)
    };
    let typed_failed = |what: &str, e: ProviderError| match e.status() {
        StatusCode::GATEWAY_TIMEOUT => timed_out(what),
        _ => failed(what),
    };
    match entry.adapter {
        Adapter::SystemOne => {
            let (base, key) = state
                .providers
                .typed_endpoint(entry, row)
                .map_err(use_error)?;
            let request = super::typed::decision_request(
                &row.model,
                json!({"value": true}),
                json!({"check": {"type": "noul", "instructions": "Is value true?"}}),
            )
            .map_err(|_| failed("System One request setup"))?;
            match tokio::time::timeout(
                deadline,
                super::typed::decide(&base, key.as_deref(), request),
            )
            .await
            {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(e)) => Err(typed_failed("System One Noul", e)),
                Err(_) => Err(timed_out("System One Noul")),
            }
        }
        Adapter::Embeddings => {
            let (base, key) = state
                .providers
                .typed_endpoint(entry, row)
                .map_err(use_error)?;
            let request =
                super::typed::embedding_request(&row.model, &["Metro connection test".into()])
                    .map_err(|_| failed("embeddings request setup"))?;
            match tokio::time::timeout(
                deadline,
                super::typed::embed(&base, key.as_deref(), request),
            )
            .await
            {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(e)) => Err(typed_failed("embeddings", e)),
                Err(_) => Err(timed_out("embeddings")),
            }
        }
        Adapter::Registered(_) | Adapter::Custom => {
            let config = state
                .providers
                .server_config(entry, row)
                .map_err(use_error)?;
            let http = BudgetedHttp::client(state.providers.http(), PROBE_MAX_RESPONSE_BYTES);
            let model = config.completion_model(&row.model, http, Default::default());
            let request = CompletionRequest::new("Reply OK.").max_tokens(16);
            match tokio::time::timeout(deadline, model.call(request)).await {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(e)) if too_large(&e) => Err(failed("chat completion (response too large)")),
                Ok(Err(_)) => Err(failed("chat completion")),
                Err(_) => Err(timed_out("chat completion")),
            }
        }
        // Audio adapters list models, so they are tested above.
        Adapter::Audio => Err(failed("model listing")),
        Adapter::Device => Err(device_has_no_key()),
    }
}

/// A state with no master key whose providers may use `allowed`.
#[cfg(test)]
pub(crate) async fn probe_state(allowed: Vec<String>) -> AppState {
    use std::sync::Arc;

    let auth = metro_auth::Authenticator::from_lookup(|key| {
        Ok((key == metro_auth::env::DEV_USERS).then(|| r#"{"user":"fixture-dev-token"}"#.into()))
    })
    .await
    .unwrap();
    let config = crate::Config {
        bind: "127.0.0.1:0".parse().unwrap(),
        db_path: ":memory:".into(),
        model: None,
        limits: crate::Limits::default(),
        org_admins: vec![],
    };
    let mut state = AppState::new(
        config,
        crate::db::Db::open_in_memory().unwrap(),
        Arc::new(auth),
    )
    .await
    .unwrap();
    state.providers = super::ProviderService::new(None, allowed).unwrap();
    state
}

/// A saved connection of `provider` at `base_url` with model `probe-model`.
#[cfg(test)]
pub(crate) fn probe_row(state: &AppState, provider: &str, base_url: &str) -> Row {
    let row = Row {
        id: new_connection_id(),
        user_id: "user".into(),
        name: "fixture".into(),
        provider_id: provider.into(),
        base_url: Some(base_url.into()),
        model: "probe-model".into(),
        is_default: false,
        sealed_key: None,
        capability: catalog::find(provider).unwrap().capability,
        config_rev: 0,
        edit_rev: 0,
    };
    assert!(store::insert(&mut state.db.lock(), &row, 20).unwrap());
    row
}

#[cfg(test)]
#[tokio::test]
async fn oversized_probe_responses_fail_the_change_and_stop_reading() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::body::Body;
    use axum::{Router, routing::get, routing::post};

    const PAD: usize = 64 * 1024;
    const PADS: usize = 1024; // 64 MiB, chunked, valid JSON
    fn padded(head: &'static str, tail: &'static str, produced: Arc<AtomicUsize>) -> Body {
        let pads = futures::stream::iter(0..PADS).map(move |_| {
            produced.fetch_add(PAD, Ordering::SeqCst);
            Ok::<_, std::io::Error>(Bytes::from(vec![b'a'; PAD]))
        });
        let stream = futures::stream::once(async move { Ok(Bytes::from(head)) })
            .chain(pads)
            .chain(futures::stream::once(async move { Ok(Bytes::from(tail)) }));
        Body::from_stream(stream)
    }
    use futures::StreamExt;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (original, big) = (format!("{origin}/original/v1"), format!("{origin}/big/v1"));
    let produced = Arc::new(AtomicUsize::new(0));
    let (listing, completion) = (produced.clone(), produced.clone());
    let app = Router::new()
        .route(
            "/big/v1/models",
            get(move || {
                let produced = listing.clone();
                async move {
                    padded(
                        r#"{"object":"list","data":[{"id":"probe-model","object":"model","created":0,"owned_by":"x","pad":""#,
                        r#""}]}"#,
                        produced,
                    )
                }
            }),
        )
        .route(
            "/big/v1/chat/completions",
            post(move || {
                let produced = completion.clone();
                async move {
                    padded(
                        r#"{"id":"c","object":"chat.completion","model":"probe-model","created":0,"choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"OK"}}],"pad":""#,
                        r#""}"#,
                        produced,
                    )
                }
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let state = probe_state(vec![original.clone(), big.clone()]).await;

    for lists_models in [true, false] {
        let mut entry = catalog::find(catalog::CUSTOM).unwrap().clone();
        entry.lists_models = lists_models;
        let previous = probe_row(&state, catalog::CUSTOM, &original);
        produced.store(0, Ordering::SeqCst);
        let change = store::Patch {
            base_url: Some(big.clone()),
            ..store::Patch::default()
        };
        let err = save_update(&state, &entry, change, previous.clone())
            .await
            .unwrap_err();
        assert_eq!(err.status(), StatusCode::BAD_GATEWAY, "{}", err.message());
        assert!(err.message().contains("too large"), "{}", err.message());
        let saved = store::get(&state.db.lock(), &previous.user_id, &previous.id).unwrap();
        assert_eq!(saved.as_ref(), Some(&previous));
        // Reading stopped near the budget (plus socket buffers), far short
        // of the 64 MiB the endpoint would have sent.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let sent = produced.load(Ordering::SeqCst);
        assert!(sent < 32 * 1024 * 1024, "{sent} bytes produced");
    }
}

#[cfg(test)]
#[tokio::test]
async fn probes_past_their_deadline_answer_gateway_timeout() {
    use std::time::Duration;

    use axum::{Router, routing::any};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let slow = format!("{origin}/v1");
    let app = Router::new().route(
        "/v1/{*rest}",
        any(|| async {
            tokio::time::sleep(Duration::from_secs(30)).await;
            StatusCode::OK
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let state = probe_state(vec![slow.clone()]).await;
    for id in [
        catalog::CUSTOM_SYSTEMONE,
        catalog::CUSTOM_EMBEDDINGS,
        catalog::CUSTOM,
    ] {
        let row = probe_row(&state, id, &slow);
        for lists_models in [true, false] {
            let mut entry = catalog::find(id).unwrap().clone();
            entry.lists_models = lists_models;
            let err = probe(&state, &entry, &row, Duration::from_millis(300))
                .await
                .unwrap_err();
            assert_eq!(
                err.status(),
                StatusCode::GATEWAY_TIMEOUT,
                "{id} lists={lists_models}: {}",
                err.message()
            );
        }
    }
}

#[cfg(test)]
#[tokio::test]
async fn endpoint_changes_probe_capabilities_and_keep_the_old_url_on_failure() {
    use axum::{Router, routing::post};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let base = format!("{origin}/v1");
    let failing = format!("{origin}/failed/v1");
    let original = format!("{origin}/original/v1");
    let app = Router::new()
            .route(
                "/v1/systemone",
                post(|Json(req): Json<serde_json::Value>| async move {
                    assert_eq!(req["model"], "probe-model");
                    assert_eq!(req["state"], json!({"value": true}));
                    assert_eq!(req["questions"].as_object().unwrap().len(), 1);
                    assert_eq!(req["questions"]["check"]["type"], "noul");
                    Json(json!({"model": "probe-model", "answers": {
                        "check": {"type": "noul", "noul": 0.9}
                    }}))
                }),
            )
            .route(
                "/v1/embeddings",
                post(|Json(req): Json<serde_json::Value>| async move {
                    assert_eq!(req["model"], "probe-model");
                    assert_eq!(req["input"], json!(["Metro connection test"]));
                    Json(json!({"data": [{"index": 0, "embedding": [1.0]}]}))
                }),
            )
            .route(
                "/v1/chat/completions",
                post(|Json(req): Json<serde_json::Value>| async move {
                    assert_eq!(req["model"], "probe-model");
                    assert!(req.get("tools").is_none());
                    assert_eq!(req["messages"].as_array().unwrap().len(), 1);
                    assert_eq!(req["messages"][0]["content"], "Reply OK.");
                    Json(json!({
                        "id": "c", "object": "chat.completion", "model": "probe-model", "created": 0,
                        "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": "OK"}}],
                    }))
                }),
            )
            .fallback(|| async { StatusCode::BAD_GATEWAY });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let state = probe_state(vec![base.clone(), original.clone(), failing.clone()]).await;
    for (id, operation) in [
        (catalog::CUSTOM_SYSTEMONE, "System One Noul"),
        (catalog::CUSTOM_EMBEDDINGS, "embeddings"),
        (catalog::CUSTOM, "chat completion"),
    ] {
        let mut entry = catalog::find(id).unwrap().clone();
        let previous = Row {
            id: new_connection_id(),
            user_id: "user".into(),
            name: "fixture".into(),
            provider_id: id.into(),
            base_url: Some(original.clone()),
            model: "probe-model".into(),
            is_default: false,
            sealed_key: None,
            capability: entry.capability,
            config_rev: 0,
            edit_rev: 0,
        };
        assert!(store::insert(&mut state.db.lock(), &previous, 20).unwrap());

        let to = |url: &str| store::Patch {
            base_url: Some(url.to_owned()),
            ..store::Patch::default()
        };
        let permit = state
            .providers
            .inner
            .listings
            .try_acquire_many(super::MAX_LISTINGS as u32)
            .unwrap();
        for lists_models in [true, false] {
            entry.lists_models = lists_models;
            let err = save_update(&state, &entry, to(&base), previous.clone())
                .await
                .unwrap_err();
            assert_eq!(err.status(), StatusCode::SERVICE_UNAVAILABLE);
            let response = err.into_response();
            let bytes = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
                json!({
                    "error": "too many endpoint tests are running; try again shortly",
                    "code": "endpoint_probe_busy",
                })
            );
            assert_eq!(
                store::get(&state.db.lock(), &previous.user_id, &previous.id).unwrap(),
                Some(previous.clone())
            );
        }
        drop(permit);

        // Listing errors local to Metro must keep their status and message.
        entry.lists_models = true;
        let keyed = store::Patch {
            sealed_key: Some(Some(vec![0])),
            ..to(&failing)
        };
        let err = save_update(&state, &entry, keyed, previous.clone())
            .await
            .unwrap_err();
        assert_eq!(err.status(), StatusCode::CONFLICT);
        assert_eq!(err.message(), UseError::NoMasterKey.to_string());

        // Exercise the minimal wire even when today's catalog lists models.
        entry.lists_models = false;
        let err = save_update(&state, &entry, to(&failing), previous.clone())
            .await
            .unwrap_err();
        assert_eq!(err.status(), StatusCode::BAD_GATEWAY);
        assert!(
            err.message()
                .contains(&format!("failed its {operation} test"))
        );
        let saved = store::get(&state.db.lock(), &previous.user_id, &previous.id).unwrap();
        assert_eq!(saved.as_ref(), Some(&previous));

        let store::Patched::Saved(saved) = save_update(&state, &entry, to(&base), previous.clone())
            .await
            .unwrap()
        else {
            panic!("the tested endpoint was not saved");
        };
        assert_eq!(saved.base_url.as_deref(), Some(base.as_str()));

        // A rename read `saved`; before it writes, an endpoint, key and model
        // rotation commits. The rename must keep all three.
        let rotation = store::Patch {
            model: Some("rotated-model".into()),
            sealed_key: Some(Some(vec![7; 40])),
            ..to(&original)
        };
        let store::Patched::Saved(rotated) = store::patch(
            &mut state.db.lock(),
            &saved.user_id,
            &saved.id,
            &rotation,
            Some(&saved),
        )
        .unwrap() else {
            panic!("the rotation was not saved");
        };
        let rename = store::Patch {
            name: Some("Renamed".into()),
            ..store::Patch::default()
        };
        let store::Patched::Saved(renamed) =
            save_update(&state, &entry, rename, saved).await.unwrap()
        else {
            panic!("the rename was not saved");
        };
        assert_eq!(renamed.name, "Renamed");
        assert_eq!(renamed.base_url.as_deref(), Some(original.as_str()));
        assert_eq!(renamed.sealed_key, Some(vec![7; 40]));
        assert_eq!(renamed.model, "rotated-model");
        assert_eq!(renamed.config_rev, rotated.config_rev);

        // An endpoint change tested from a stale snapshot is not saved.
        let stale = save_update(&state, &entry, to(&base), previous.clone())
            .await
            .unwrap();
        assert!(matches!(stale, store::Patched::Changed));
    }
}

pub async fn remove(
    State(state): State<AppState>,
    who: Human,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    if !valid_connection_id(&id) {
        return Err(not_found());
    }
    let (user, key) = (who.id.clone(), id.clone());
    let deleted = state
        .db
        .call(move |db| Ok(store::delete(&db.lock(), &user, &key)?))
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(not_found)?;
    if catalog::is_device(&deleted.provider_id) {
        // The relay already refuses the device token of a deleted connection
        // (it rechecks the connection on every request); this drops the
        // token hash and fails its pending jobs.
        if let Err(e) = state
            .device
            .connection_removed(&state.db, &deleted.id)
            .await
        {
            tracing::error!(error = %format!("{e:#}"), connection = %deleted.id, "device cleanup");
        }
    }
    tracing::info!(connection = %deleted.id, "model connection deleted");
    Ok(StatusCode::NO_CONTENT)
}

// ---- Model listing ----

pub async fn models(
    State(state): State<AppState>,
    who: Human,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Json<serde_json::Value>> {
    let row = load(&state, &who, &id).await?;
    crate::api::empty_object(&body)?;
    let entry = catalog::find(&row.provider_id)
        .ok_or_else(|| conflict("this connection's provider is no longer supported"))?;
    let listed: Vec<(String, Option<String>)> = match entry.adapter {
        Adapter::Device => state
            .device
            .models_named(&state.db, &who.id, &row.id)
            .await
            .map_err(device_error)?,
        Adapter::SystemOne | Adapter::Embeddings | Adapter::Audio => {
            list_typed_models(&state, entry, &row)
                .await?
                .into_iter()
                .map(|id| (id, None))
                .collect()
        }
        Adapter::Registered(_) | Adapter::Custom => list_server_models(&state, entry, &row).await?,
    };
    let listed = clean_listed(listed);
    let models = clean_model_ids(listed.iter().map(|(id, _)| id.clone()));
    if row.capability != Capability::Chat || entry.capability != Capability::Chat {
        return Ok(Json(json!({ "models": models })));
    }
    let Some((row, synced)) = super::listed::merge_chat_listing(&state.db, row, listed)
        .await
        .map_err(ApiError::internal)?
    else {
        return Err(conflict(
            "the connection changed while fetching models; fetch them again",
        ));
    };
    let view = view_of(&state, row).await?;
    Ok(Json(json!({
        "models": models,
        "added": synced.added,
        "unavailable": synced.unavailable,
        "connection": view,
    })))
}

/// Valid, unique model ids, sorted, at most [`MAX_LISTED_MODELS`].
pub fn clean_model_ids(models: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut ids: Vec<String> = models
        .into_iter()
        .filter_map(|m| check_model(&m).ok().filter(|m| !m.is_empty()))
        .collect();
    ids.sort();
    ids.dedup();
    ids.truncate(MAX_LISTED_MODELS);
    ids
}

pub(crate) fn use_error(e: UseError) -> ApiError {
    let status = match e {
        UseError::NotFound => StatusCode::NOT_FOUND,
        UseError::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        UseError::Unsupported
        | UseError::WrongCapability { .. }
        | UseError::MediaUnsupported
        | UseError::TurnModelNotAllowed
        | UseError::TurnEffortNotAllowed => StatusCode::UNPROCESSABLE_ENTITY,
        UseError::Busy | UseError::DeviceOffline => StatusCode::SERVICE_UNAVAILABLE,
        UseError::Revoked => StatusCode::FORBIDDEN,
        _ => StatusCode::CONFLICT,
    };
    ApiError::new(status, e.to_string())
}

fn device_error(e: DeviceError) -> ApiError {
    let status = match &e {
        // A lost grant looks like a connection the caller can't see.
        DeviceError::NotFound | DeviceError::AccessRevoked => return not_found(),
        DeviceError::NotPaired => StatusCode::CONFLICT,
        DeviceError::InvalidRequest(_) => StatusCode::UNPROCESSABLE_ENTITY,
        DeviceError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        DeviceError::Offline | DeviceError::QueueFull | DeviceError::NotClaimed => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        DeviceError::TimedOut => StatusCode::GATEWAY_TIMEOUT,
        DeviceError::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::BAD_GATEWAY,
    };
    ApiError::new(status, e.to_string())
}

enum ListingPurpose {
    Refresh,
    EndpointProbe,
}

fn listing_permit(
    state: &AppState,
    purpose: ListingPurpose,
) -> ApiResult<tokio::sync::SemaphorePermit<'_>> {
    state
        .providers
        .inner
        .listings
        .try_acquire()
        .map_err(|_| match purpose {
            ListingPurpose::Refresh => {
                ApiError::unavailable("too many model listings are running; try again shortly")
            }
            ListingPurpose::EndpointProbe => {
                ApiError::unavailable("too many endpoint tests are running; try again shortly")
                    .with_code(ENDPOINT_PROBE_BUSY)
            }
        })
}

async fn list_server_models(
    state: &AppState,
    entry: &Entry,
    row: &Row,
) -> ApiResult<Vec<(String, Option<String>)>> {
    list_server_models_within(state, entry, row, LIST_TIMEOUT, ListingPurpose::Refresh).await
}

async fn list_server_models_within(
    state: &AppState,
    entry: &Entry,
    row: &Row,
    deadline: Duration,
    purpose: ListingPurpose,
) -> ApiResult<Vec<(String, Option<String>)>> {
    if !entry.lists_models {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "this provider offers no model list; enter the model id yourself",
        ));
    }
    let config = state
        .providers
        .server_config(entry, row)
        .map_err(use_error)?;
    let _permit = listing_permit(state, purpose)?;
    // Every page together reads at most this many bytes.
    let http = BudgetedHttp::client(state.providers.http(), LISTING_MAX_RESPONSE_BYTES);
    match tokio::time::timeout(deadline, list_upstream(config, http)).await {
        Ok(Ok(list)) => Ok(list.data.into_iter().map(|m| (m.id, m.name)).collect()),
        Ok(Err(e)) => {
            // Only the error's kind is logged: upstream text may echo input.
            tracing::warn!(
                connection = %row.id,
                provider = %row.provider_id,
                kind = error_kind(&e),
                "model listing failed"
            );
            Err(ApiError::new(
                StatusCode::BAD_GATEWAY,
                match e {
                    RigProviderError::InvalidAuthentication(_) => {
                        "the provider rejected the API key"
                    }
                    e if too_large(&e) => {
                        "the provider's model list is too large; you can still enter the model \
                         id yourself"
                    }
                    _ => {
                        "the provider did not return a model list; you can still enter the \
                         model id yourself"
                    }
                },
            ))
        }
        Err(_) => Err(ApiError::new(
            StatusCode::GATEWAY_TIMEOUT,
            "the provider took too long to list its models; you can enter the model id yourself",
        )),
    }
}

/// A System One (`{models: [{name}]}`) or embeddings (`{data: [{id}]}`)
/// listing, with the connection's own endpoint and key, no redirects.
async fn list_typed_models(state: &AppState, entry: &Entry, row: &Row) -> ApiResult<Vec<String>> {
    list_typed_models_within(state, entry, row, LIST_TIMEOUT, ListingPurpose::Refresh).await
}

async fn list_typed_models_within(
    state: &AppState,
    entry: &Entry,
    row: &Row,
    deadline: Duration,
    purpose: ListingPurpose,
) -> ApiResult<Vec<String>> {
    let (base, key) = state
        .providers
        .typed_endpoint(entry, row)
        .map_err(use_error)?;
    let _permit = listing_permit(state, purpose)?;
    let listed = tokio::time::timeout(
        deadline,
        super::typed::list_models(&base, key.as_deref(), entry.capability),
    )
    .await
    .unwrap_or_else(|_| {
        Err(ProviderError::Endpoint(
            "the model endpoint did not answer in time".into(),
        ))
    });
    match listed {
        // OpenAI lists every model; only its embedding models apply here.
        Ok(models) if entry.id == catalog::OPENAI_EMBEDDINGS => Ok(models
            .into_iter()
            .filter(|m| m.contains("embedding"))
            .collect()),
        // Likewise its speech to text and text to speech models.
        Ok(models) if entry.id == catalog::OPENAI_TRANSCRIPTION => Ok(models
            .into_iter()
            .filter(|m| m.contains("whisper") || m.contains("transcribe"))
            .collect()),
        Ok(models) if entry.id == catalog::OPENAI_SPEECH => {
            Ok(models.into_iter().filter(|m| m.contains("tts")).collect())
        }
        Ok(models) => Ok(models),
        Err(e) => {
            tracing::warn!(connection = %row.id, provider = %row.provider_id,
                category = e.category(), status = e.status().as_u16(),
                "typed model listing failed");
            Err(ApiError::new(
                e.status(),
                format!("{e}; you can still enter the model name yourself"),
            ))
        }
    }
}

/// One listing with the provider's own wire: OpenAI-family `GET /models`
/// (the dialect's path), Anthropic `GET /v1/models`, Gemini `GET /v1beta/models`.
#[allow(clippy::result_large_err)]
async fn list_upstream(
    config: ProviderConfig,
    http: rig_core::http_client::DynHttpClient,
) -> Result<ModelList, RigProviderError> {
    match config {
        ProviderConfig::OpenAi(c) => c.connect(http).list_models().await,
        ProviderConfig::Anthropic(c) => c.connect(http).list_models().await,
        ProviderConfig::Gemini(c) => c.connect(http).list_models().await,
    }
}

/// Whether Rig's error came from a spent response budget.
fn too_large(e: &RigProviderError) -> bool {
    match e {
        RigProviderError::Http(e) => super::budget::is_too_large(&**e),
        e => super::budget::is_too_large(e),
    }
}

fn error_kind(e: &RigProviderError) -> &'static str {
    match e {
        RigProviderError::Http(_) => "http",
        RigProviderError::Json(_) => "json",
        RigProviderError::Url(_) => "url",
        RigProviderError::Request(_) => "request",
        RigProviderError::Response(_) => "response",
        RigProviderError::Provider(_) => "provider",
        RigProviderError::ProviderResponse(_) => "provider_response",
        RigProviderError::InvalidAuthentication(_) => "invalid_authentication",
        _ => "other",
    }
}

#[cfg(test)]
#[tokio::test]
async fn a_named_unchanged_endpoint_is_a_precondition_in_both_commit_orders() {
    use base64::Engine;

    let (a, b) = (
        "https://a.example.invalid/v1".to_owned(),
        "https://b.example.invalid/v1".to_owned(),
    );
    let mut state = probe_state(vec![a.clone(), b.clone()]).await;
    let master = super::secret::MasterKey::parse(
        &base64::engine::general_purpose::STANDARD.encode([9u8; 32]),
    )
    .unwrap();
    state.providers =
        super::ProviderService::new(Some(master), vec![a.clone(), b.clone()]).unwrap();
    let entry = catalog::find(catalog::CUSTOM).unwrap();
    // The new key, sent together with the endpoint it is meant for.
    let body = || -> UpdateBody {
        serde_json::from_value(json!({"base_url": a, "api_key": "sk-new-key-for-a"})).unwrap()
    };
    let switch_to_b = |_: &Row| store::Patch {
        base_url: Some(b.clone()),
        ..store::Patch::default()
    };

    // Order 1: a switch to B commits between the PATCH's read and write.
    let snapshot = probe_row(&state, catalog::CUSTOM, &a);
    let patch = patch_of(&state, entry, &snapshot, body()).unwrap();
    assert_eq!(patch.base_url, None);
    assert_eq!(patch.base_url_is.as_deref(), Some(a.as_str()));
    let store::Patched::Saved(switched) = store::patch(
        &mut state.db.lock(),
        &snapshot.user_id,
        &snapshot.id,
        &switch_to_b(&snapshot),
        Some(&snapshot),
    )
    .unwrap() else {
        panic!("switch not saved");
    };
    let saved = save_update(&state, entry, patch, snapshot.clone())
        .await
        .unwrap();
    assert!(matches!(saved, store::Patched::Changed), "{saved:?}");
    let now = store::get(&state.db.lock(), &snapshot.user_id, &snapshot.id).unwrap();
    assert_eq!(now.as_ref(), Some(&switched), "nothing was written");
    assert_eq!(
        now.unwrap().sealed_key,
        None,
        "the key for A never reached B"
    );

    // Order 2: the PATCH commits first; the switch, prepared from the older
    // snapshot, is then refused.
    let snapshot = probe_row(&state, catalog::CUSTOM, &a);
    let patch = patch_of(&state, entry, &snapshot, body()).unwrap();
    let store::Patched::Saved(keyed) = save_update(&state, entry, patch, snapshot.clone())
        .await
        .unwrap()
    else {
        panic!("key not saved");
    };
    assert_eq!(keyed.base_url.as_deref(), Some(a.as_str()));
    assert!(keyed.sealed_key.is_some());
    let late = store::patch(
        &mut state.db.lock(),
        &snapshot.user_id,
        &snapshot.id,
        &switch_to_b(&snapshot),
        Some(&snapshot),
    )
    .unwrap();
    assert!(matches!(late, store::Patched::Changed), "{late:?}");
    let now = store::get(&state.db.lock(), &snapshot.user_id, &snapshot.id).unwrap();
    assert_eq!(now.as_ref(), Some(&keyed));

    // Omitting the endpoint merges into whatever is committed.
    let omitted: UpdateBody = serde_json::from_value(json!({"name": "Renamed"})).unwrap();
    let patch = patch_of(&state, entry, &snapshot, omitted).unwrap();
    assert_eq!(patch.base_url_is, None);
    let store::Patched::Saved(renamed) = save_update(&state, entry, patch, snapshot.clone())
        .await
        .unwrap()
    else {
        panic!("rename not saved");
    };
    assert_eq!(renamed.name, "Renamed");
    assert_eq!(renamed.sealed_key, keyed.sealed_key);
}
