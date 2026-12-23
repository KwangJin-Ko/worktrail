//! The "오늘" screen: what is overdue, what is under way and the open check boxes of the
//! documents (`GET /api/v1/today`), and ticking one of those (`POST /api/v1/items/{id}/check`).

use crate::error::{ApiError, ApiResult};
use crate::items::{ItemLite, ItemRec, item_cols, item_cols_lite, load_by_id, patch_item_tx};
use crate::projects::NOT_HIDDEN;
use crate::router::{ApiJson, AppState, json_response};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::{QueryBuilder, Sqlite};
use workspace_core::checklist::{OpenCheck, checklist, set_checked};
use workspace_core::time::{fmt_ts, now_ms};

#[derive(Serialize)]
struct Todos<'a> {
    item: ItemLite<'a>,
    open: Vec<OpenCheck>,
    done: usize,
}

/// `GET /api/v1/today`
pub async fn today(State(state): State<AppState>) -> ApiResult<Response> {
    let now = fmt_ts(now_ms());
    let mut conn = state.db.r.acquire().await?;
    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(concat!(
        "SELECT ",
        item_cols_lite!(),
        " FROM item i WHERE i.deleted_at IS NULL AND i.work_state IN ('planning', 'todo', 'doing')"
    ));
    qb.push(NOT_HIDDEN);
    // What ends first comes first; without an end, in the order of the board.
    qb.push(" ORDER BY i.end_at IS NULL, i.end_at, i.sort_key IS NULL, i.sort_key, i.work_state_at DESC, i.pk DESC");
    let rows: Vec<ItemRec> = qb.build_query_as().fetch_all(&mut *conn).await?;
    let (mut overdue, mut doing) = (Vec::new(), Vec::new());
    let (mut planning, mut todo) = (0, 0);
    for rec in &rows {
        // The end of a journal entry or a time block is when it happened, not a deadline.
        let deadline = matches!(rec.kind.as_str(), "page" | "task");
        if deadline && rec.end_at.as_deref().is_some_and(|end| end < now.as_str()) {
            overdue.push(rec.lite());
            continue;
        }
        match rec.work_state.as_deref() {
            Some("doing") => doing.push(rec.lite()),
            Some("planning") => planning += 1,
            _ => todo += 1,
        }
    }
    // Entries carry an end too, but among the work under way a deadline comes first.
    doing.sort_by_key(|i| !matches!(i.kind, "page" | "task"));

    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(concat!(
        "SELECT ",
        item_cols!(),
        " FROM item i WHERE i.deleted_at IS NULL AND i.kind IN ('page', 'task', 'day') AND instr(i.body_md, '[ ]') > 0 \
         AND (i.work_state IS NULL OR i.work_state NOT IN ('done', 'cancelled'))"
    ));
    qb.push(NOT_HIDDEN);
    // What is being worked on first, then what was written in last.
    qb.push(" ORDER BY i.work_state IS NOT 'doing', i.updated_at DESC, i.pk DESC");
    let docs: Vec<ItemRec> = qb.build_query_as().fetch_all(&mut *conn).await?;
    let todos: Vec<Todos<'_>> = docs
        .iter()
        .filter_map(|rec| {
            let list = checklist(&rec.body_md);
            (!list.open.is_empty()).then(|| Todos { item: rec.lite(), open: list.open, done: list.done })
        })
        .collect();
    Ok(json_response(
        StatusCode::OK,
        &json!({
            "date": state.cfg.today(),
            "overdue": overdue,
            "doing": doing,
            "waiting": {"planning": planning, "todo": todo},
            "todos": todos,
        }),
    ))
}

#[derive(Deserialize)]
pub struct CheckBody {
    line: usize,
    text: String,
    checked: bool,
}

/// `POST /api/v1/items/{id}/check`: an ordinary edit of the body (it writes a revision), read and
/// written in one transaction, so it cannot write over a change made elsewhere.
pub async fn check(State(state): State<AppState>, Path(id): Path<String>, ApiJson(b): ApiJson<CheckBody>) -> ApiResult<Response> {
    let mut tx = state.db.begin().await?;
    let rec = load_by_id(&mut tx, &id).await?.filter(|r| r.deleted_at.is_none()).ok_or(ApiError::NotFound)?;
    if !matches!(rec.kind.as_str(), "page" | "task" | "day") {
        return Err(ApiError::validation("문서와 할 일, 하루 메모의 체크박스만 바꿀 수 있습니다."));
    }
    let Some(body) = set_checked(&rec.body_md, b.line, &b.text, b.checked) else {
        return Err(ApiError::Conflict("그 할 일이 문서에서 바뀌었습니다.".into(), Some(serde_json::to_value(&rec)?)));
    };
    let mut map = Map::new();
    map.insert("body_md".into(), Value::String(body));
    let rec = patch_item_tx(&mut tx, &state.cfg, &id, &map, None, "user").await?;
    tx.commit().await?;
    Ok(json_response(StatusCode::OK, &rec))
}
