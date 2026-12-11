//! Links and tags.

use crate::error::{ApiError, ApiResult};
use crate::items::{ItemRec, item_cols};
use crate::router::{ApiJson, AppState, json_response};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::SqliteConnection;
use workspace_core::Rel;
use workspace_core::text::nfc_string;
use workspace_core::time::{fmt_ts, now_ms};

#[derive(Deserialize)]
pub struct LinkBody {
    #[serde(default)]
    src: String,
    #[serde(default)]
    dst: String,
    #[serde(default)]
    rel: String,
}

/// Insert a link after validating both ends. `depends_on` links are checked for cycles.
pub async fn put_link_tx(conn: &mut SqliteConnection, src: &str, dst: &str, rel: Rel) -> ApiResult<()> {
    let src_kind: Option<String> = sqlx::query_scalar("SELECT kind FROM item WHERE id = ?1 AND deleted_at IS NULL")
        .bind(src)
        .fetch_optional(&mut *conn)
        .await?;
    let dst_kind: Option<String> = sqlx::query_scalar("SELECT kind FROM item WHERE id = ?1 AND deleted_at IS NULL")
        .bind(dst)
        .fetch_optional(&mut *conn)
        .await?;
    let (Some(src_kind), Some(dst_kind)) = (src_kind, dst_kind) else {
        return Err(ApiError::NotFound);
    };
    match rel {
        Rel::DependsOn => {
            if src_kind != "task" || dst_kind != "task" {
                return Err(ApiError::validation("depends_on 은 태스크 사이에만 걸 수 있습니다."));
            }
            if src == dst {
                return Err(ApiError::Cycle("태스크가 자기 자신에 의존할 수 없습니다.".into()));
            }
            // Adding src -> dst closes a cycle when dst already (transitively) depends on src.
            let cycle: Option<i64> = sqlx::query_scalar(
                "WITH RECURSIVE reach (id) AS (SELECT ?1 UNION SELECT l.dst FROM link l JOIN reach ON l.src = reach.id \
                 WHERE l.rel = 'depends_on') SELECT 1 FROM reach WHERE id = ?2 LIMIT 1",
            )
            .bind(dst)
            .bind(src)
            .fetch_optional(&mut *conn)
            .await?;
            if cycle.is_some() {
                return Err(ApiError::Cycle("이 의존 관계를 추가하면 순환이 생깁니다.".into()));
            }
        }
        Rel::Logs => {
            if src_kind != "entry" || dst_kind != "task" {
                return Err(ApiError::validation("logs 는 일지 칸(src)에서 태스크(dst)로만 걸 수 있습니다."));
            }
        }
        Rel::Mentions | Rel::Continues => {
            if src == dst {
                return Err(ApiError::validation("자기 자신으로의 링크는 만들 수 없습니다."));
            }
        }
    }
    sqlx::query("INSERT OR IGNORE INTO link (src, dst, rel) VALUES (?1, ?2, ?3)")
        .bind(src)
        .bind(dst)
        .bind(rel.as_str())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// `PUT /api/v1/links`
pub async fn put_link(State(state): State<AppState>, ApiJson(body): ApiJson<LinkBody>) -> ApiResult<Response> {
    let rel =
        Rel::parse(&body.rel).ok_or_else(|| ApiError::validation("rel: depends_on, logs, mentions, continues 중 하나여야 합니다."))?;
    if body.src.is_empty() || body.dst.is_empty() {
        return Err(ApiError::validation("src 와 dst 가 필요합니다."));
    }
    let mut tx = state.db.begin().await?;
    put_link_tx(&mut tx, &body.src, &body.dst, rel).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Deserialize)]
pub struct LinkParams {
    src: Option<String>,
    dst: Option<String>,
    rel: Option<String>,
}

/// `DELETE /api/v1/links?src=&dst=&rel=`
pub async fn delete_link(State(state): State<AppState>, Query(p): Query<LinkParams>) -> ApiResult<Response> {
    let (Some(src), Some(dst), Some(rel)) = (p.src, p.dst, p.rel) else {
        return Err(ApiError::bad_request("src, dst, rel 이 모두 필요합니다."));
    };
    if Rel::parse(&rel).is_none() {
        return Err(ApiError::bad_request("rel: 알 수 없는 값입니다."));
    }
    sqlx::query("DELETE FROM link WHERE src = ?1 AND dst = ?2 AND rel = ?3")
        .bind(src)
        .bind(dst)
        .bind(rel)
        .execute(&state.db.w)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Serialize, sqlx::FromRow)]
pub struct TagOut {
    id: i64,
    name: String,
    color: Option<String>,
    count: i64,
}

const TAG_SELECT: &str = "SELECT t.id, t.name, t.color, \
     (SELECT COUNT(*) FROM item_tag it JOIN item i ON i.pk = it.item_pk WHERE it.tag_id = t.id AND i.deleted_at IS NULL) AS count \
     FROM tag t";

/// `GET /api/v1/tags`
pub async fn list_tags(State(state): State<AppState>) -> ApiResult<Response> {
    let tags: Vec<TagOut> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{TAG_SELECT} ORDER BY t.name")))
        .fetch_all(&state.db.r)
        .await?;
    Ok(json_response(StatusCode::OK, &json!({"tags": tags})))
}

/// Recompute `search_extra` (which contains tag names) for every item carrying a tag.
async fn refresh_items_of_tag(conn: &mut SqliteConnection, tag_id: i64) -> Result<(), sqlx::Error> {
    let recs: Vec<ItemRec> = sqlx::query_as(concat!(
        "SELECT ",
        item_cols!(),
        " FROM item i JOIN item_tag xt ON xt.item_pk = i.pk WHERE xt.tag_id = ?1"
    ))
    .bind(tag_id)
    .fetch_all(&mut *conn)
    .await?;
    for mut rec in recs {
        let before = rec.search_extra.clone();
        rec.refresh_derived();
        if rec.search_extra != before {
            sqlx::query("UPDATE item SET search_extra = ?1 WHERE pk = ?2")
                .bind(&rec.search_extra)
                .bind(rec.pk)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

/// `PATCH /api/v1/tags/{id}`: rename and/or recolour. Renaming to an existing name merges
/// this tag into the existing one, which is returned.
pub async fn patch_tag(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Map<String, Value>>,
) -> ApiResult<Response> {
    let id: i64 = id.parse().map_err(|_| ApiError::NotFound)?;
    let mut tx = state.db.begin().await?;
    let current: Option<String> = sqlx::query_scalar("SELECT name FROM tag WHERE id = ?1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    let current = current.ok_or(ApiError::NotFound)?;
    let mut result_id = id;

    match body.get("color") {
        None => {}
        Some(Value::Null) => {
            sqlx::query("UPDATE tag SET color = NULL WHERE id = ?1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        Some(Value::String(c)) if c.chars().count() <= 32 => {
            sqlx::query("UPDATE tag SET color = ?1 WHERE id = ?2")
                .bind(c.trim())
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        Some(_) => {
            return Err(ApiError::validation("color: 짧은 문자열 또는 null 이어야 합니다."));
        }
    }

    if let Some(v) = body.get("name") {
        let name = v
            .as_str()
            .map(|s| nfc_string(s.trim().trim_start_matches('#').trim()))
            .unwrap_or_default();
        if name.is_empty() || name.chars().count() > 40 {
            return Err(ApiError::validation("name: 1~40자의 문자열이어야 합니다."));
        }
        if name != current {
            let other: Option<i64> = sqlx::query_scalar("SELECT id FROM tag WHERE name = ?1")
                .bind(&name)
                .fetch_optional(&mut *tx)
                .await?;
            match other {
                Some(target) => {
                    // A merge cannot be told apart afterwards, so every item that carries the
                    // tag being merged away gets a revision holding its tags as they were.
                    let carriers: Vec<ItemRec> = sqlx::query_as(concat!(
                        "SELECT ",
                        item_cols!(),
                        " FROM item i JOIN item_tag xt ON xt.item_pk = i.pk WHERE xt.tag_id = ?1"
                    ))
                    .bind(id)
                    .fetch_all(&mut *tx)
                    .await?;
                    let now = fmt_ts(now_ms());
                    for rec in &carriers {
                        crate::items::write_rev(&mut tx, rec, "user", &now).await?;
                    }
                    // Merge: move the items over, keep the target's colour unless it has none.
                    sqlx::query("INSERT OR IGNORE INTO item_tag (item_pk, tag_id) SELECT item_pk, ?1 FROM item_tag WHERE tag_id = ?2")
                        .bind(target)
                        .bind(id)
                        .execute(&mut *tx)
                        .await?;
                    sqlx::query("UPDATE tag SET color = COALESCE(color, (SELECT color FROM tag WHERE id = ?2)) WHERE id = ?1")
                        .bind(target)
                        .bind(id)
                        .execute(&mut *tx)
                        .await?;
                    sqlx::query("DELETE FROM tag WHERE id = ?1").bind(id).execute(&mut *tx).await?;
                    result_id = target;
                }
                None => {
                    sqlx::query("UPDATE tag SET name = ?1 WHERE id = ?2")
                        .bind(&name)
                        .bind(id)
                        .execute(&mut *tx)
                        .await?;
                }
            }
            refresh_items_of_tag(&mut tx, result_id).await?;
        }
    }

    let tag: TagOut = sqlx::query_as(sqlx::AssertSqlSafe(format!("{TAG_SELECT} WHERE t.id = ?1")))
        .bind(result_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(json_response(StatusCode::OK, &tag))
}
