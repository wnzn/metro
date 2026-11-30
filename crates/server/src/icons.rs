//! Shared icon metadata for Spaces, rooms/threads, and Pages.

use axum::extract::{Path, State};
use axum::routing::get;
use axum::{Json, Router};
use rusqlite::{Connection, params};
use serde::{Deserialize, Deserializer};

use crate::AppState;
use crate::api::{ApiError, ApiResult, JsonBody, db};
use crate::auth::Human;
use crate::db::{Db, Role, Room};

pub(crate) fn init(conn: &Connection) -> rusqlite::Result<()> {
    for table in ["spaces", "space_rooms"] {
        let exists: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = 'icon')",
            [table],
            |r| r.get(0),
        )?;
        if !exists {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN icon TEXT"))?;
        }
    }
    Ok(())
}

/// An icon field: missing keeps the old icon; explicit null, `""` or only
/// whitespace clears it.
pub(crate) fn present_icon<'de, D>(d: D) -> Result<Option<Option<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Some(
        Option::<String>::deserialize(d)?.filter(|s| !s.trim().is_empty()),
    ))
}

pub(crate) fn validate(icon: Option<&str>) -> ApiResult<()> {
    if let Some(icon) = icon
        && (icon.chars().count() > 16 || crate::pages::tsx::invalid_char_in(icon).is_some())
    {
        return Err(ApiError::bad_request(
            "icon is at most 16 printable characters, without control, invisible or \
             text-direction characters",
        ));
    }
    Ok(())
}

pub(crate) fn router() -> Router<AppState> {
    Router::new().route(
        "/v1/spaces/{sid}/rooms/{rid}",
        get(get_room)
            .patch(patch_room)
            .delete(crate::thread_deletion::delete_room),
    )
}

async fn get_room(
    State(state): State<AppState>,
    who: Human,
    Path((sid, rid)): Path<(String, String)>,
) -> ApiResult<Json<Room>> {
    db(&state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction()?;
        if !Db::room_member_in(&tx, &sid, &rid, &who.id)? {
            return Ok(None);
        }
        Ok(Db::room_in(&tx, &sid, &rid)?)
    })
    .await?
    .map(Json)
    .ok_or_else(|| ApiError::not_found("no such room"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    name: Option<String>,
    #[serde(default, deserialize_with = "present_icon")]
    icon: Option<Option<String>>,
}

async fn patch_room(
    State(state): State<AppState>,
    who: Human,
    Path((sid, rid)): Path<(String, String)>,
    body: JsonBody<Patch>,
) -> ApiResult<Json<Room>> {
    let config = state.clone();
    db(&state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let Some(space) = Db::membership_in(&tx, &sid, &who.id)? else {
            return Ok(Err(ApiError::not_found("no such Space")));
        };
        let Some(mut room) = Db::room_in(&tx, &sid, &rid)? else {
            return Ok(Err(ApiError::not_found("no such room")));
        };
        if space.role != Role::Owner {
            return Ok(Err(ApiError::forbidden(
                "only the Space owner can edit rooms and threads",
            )));
        }
        let result = (|| {
            let Json(body) = body?;
            validate(body.icon.as_ref().and_then(|icon| icon.as_deref()))?;
            let name = body
                .name
                .as_deref()
                .map(|name| crate::api::check_name(&config, name))
                .transpose()?;
            if name.as_ref().is_some_and(|name| {
                name != &room.name && crate::replies::is_reply_thread_name(name)
            }) {
                return Err(ApiError::bad_request(
                    "names like reply-1 are reserved for reply threads",
                ));
            }
            Ok((name, body.icon))
        })();
        let (name, icon) = match result {
            Ok(patch) => patch,
            Err(err) => return Ok(Err(err)),
        };
        if let Some(name) = name {
            match tx.execute(
                "UPDATE space_rooms SET name = ?3 WHERE space_id = ?1 AND id = ?2",
                params![sid, rid, name],
            ) {
                Ok(_) => room.name = name,
                Err(e) if crate::db::is_unique_violation(&e) => {
                    return Ok(Err(ApiError::conflict(
                        "a room with this name already exists",
                    )));
                }
                Err(e) => return Err(e.into()),
            }
        }
        if let Some(icon) = icon {
            tx.execute(
                "UPDATE space_rooms SET icon = ?3 WHERE space_id = ?1 AND id = ?2",
                params![sid, rid, icon],
            )?;
            room.icon = icon;
        }
        tx.commit()?;
        Ok(Ok(Json(room)))
    })
    .await?
}

#[cfg(test)]
mod tests {
    #[derive(serde::Deserialize)]
    struct P {
        #[serde(default, deserialize_with = "super::present_icon")]
        icon: Option<Option<String>>,
    }

    #[test]
    fn blank_icons_clear_and_missing_keeps() {
        let p = |j: &str| serde_json::from_str::<P>(j).unwrap().icon;
        assert_eq!(p("{}"), None);
        assert_eq!(p(r#"{"icon": null}"#), Some(None));
        assert_eq!(p(r#"{"icon": ""}"#), Some(None));
        assert_eq!(p(r#"{"icon": "  "}"#), Some(None));
        assert_eq!(p(r#"{"icon": "🚀"}"#), Some(Some("🚀".into())));
    }
}
