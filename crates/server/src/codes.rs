//! Numbers of items (`props.code`): `CC-<n>` for the journal entries of a Claude Code
//! session, and for documents the prefix of the top-level document continued downwards
//! (`TRIP`, `TRIP-1`, `TRIP-1-2`). A document below another may carry a word of its own
//! (`props.code_tag`) that takes the place of its number (`TRIP-SPEC`, `TRIP-SPEC-1`).

use serde_json::Value;
use sqlx::SqliteConnection;

pub const CODE_KEY: &str = "code";
pub const CODE_MAX_CHARS: usize = 24;
pub const TAG_KEY: &str = "code_tag";

/// The owner's own word for a document below another (as stored text).
pub fn tag_of(props: &str) -> Option<String> {
    serde_json::from_str::<Value>(props)
        .ok()?
        .get(TAG_KEY)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// A word typed for a document below another: like a prefix, and not a bare number (those
/// are the ones handed out).
pub fn clean_tag(raw: &str) -> Result<Option<String>, &'static str> {
    let tag = clean_prefix(raw)?;
    if tag.as_deref().is_some_and(|t| t.chars().all(|c| c.is_ascii_digit())) {
        return Err("숫자만으로 된 번호는 자동으로 붙는 번호와 겹칩니다. 문자를 넣어 주세요.");
    }
    Ok(tag)
}

/// The code in a props object (as stored text).
pub fn code_of(props: &str) -> Option<String> {
    serde_json::from_str::<Value>(props)
        .ok()?
        .get(CODE_KEY)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// A prefix the owner typed: trimmed, without spaces, not too long. `None` = no code.
pub fn clean_prefix(raw: &str) -> Result<Option<String>, &'static str> {
    let s: String = raw.trim().split_whitespace().collect::<Vec<_>>().join("-");
    if s.is_empty() {
        return Ok(None);
    }
    if s.chars().count() > CODE_MAX_CHARS {
        return Err("문서 번호는 24자까지 쓸 수 있습니다.");
    }
    Ok(Some(s))
}

/// The number after `<parent>-` when `code` is a direct continuation of `parent`.
fn child_number(code: &str, parent: &str) -> Option<u32> {
    code.strip_prefix(parent)?.strip_prefix('-')?.parse().ok()
}

/// Give every journal entry of the session its `CC-<n>` (handing out the number first).
pub async fn stamp_session(conn: &mut SqliteConnection, session_id: &str) -> Result<(), sqlx::Error> {
    let like = format!("{}#%", session_id.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let any: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM item WHERE kind = 'entry' AND source = 'claude_code' AND source_ref LIKE ?1 ESCAPE '\\' LIMIT 1",
    )
    .bind(&like)
    .fetch_optional(&mut *conn)
    .await?;
    if any.is_none() {
        return Ok(());
    }
    sqlx::query("INSERT OR IGNORE INTO session_number (session_id, n) VALUES (?1, (SELECT COALESCE(MAX(n), 0) + 1 FROM session_number))")
        .bind(session_id)
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "UPDATE item SET props = json_set(CASE WHEN json_valid(props) THEN props ELSE '{}' END, '$.code', \
           'CC-' || (SELECT n FROM session_number WHERE session_id = ?2)) \
         WHERE kind = 'entry' AND source = 'claude_code' AND source_ref LIKE ?1 ESCAPE '\\' \
         AND COALESCE(json_extract(props, '$.code'), '') <> 'CC-' || (SELECT n FROM session_number WHERE session_id = ?2)",
    )
    .bind(&like)
    .bind(session_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn set_code(conn: &mut SqliteConnection, pk: i64, code: Option<&str>) -> Result<(), sqlx::Error> {
    match code {
        Some(code) => {
            sqlx::query("UPDATE item SET props = json_set(CASE WHEN json_valid(props) THEN props ELSE '{}' END, '$.code', ?2) WHERE pk = ?1")
                .bind(pk)
                .bind(code)
                .execute(&mut *conn)
                .await?
        }
        None => {
            sqlx::query("UPDATE item SET props = json_remove(props, '$.code') WHERE pk = ?1 AND json_valid(props)")
                .bind(pk)
                .execute(&mut *conn)
                .await?
        }
    };
    Ok(())
}

/// Bring the codes of everything below the document `id` in line with its own code:
/// a child that already continues it keeps its number, the others get the next free one
/// (in tree order); below a document without a code nothing has one.
pub async fn recode_below(conn: &mut SqliteConnection, id: &str) -> Result<(), sqlx::Error> {
    let mut queue: Vec<String> = vec![id.to_string()];
    let mut guard = 0usize;
    while let Some(parent_id) = queue.pop() {
        guard += 1;
        if guard > 100_000 {
            break;
        }
        let parent: Option<String> = sqlx::query_scalar("SELECT props FROM item WHERE id = ?1")
            .bind(&parent_id)
            .fetch_optional(&mut *conn)
            .await?;
        let parent_code = parent.as_deref().and_then(code_of);
        // The trash counts for the numbers that are taken: a restored document keeps its own.
        let children: Vec<(i64, String, String, Option<String>)> = sqlx::query_as(
            "SELECT pk, id, props, deleted_at FROM item WHERE parent_id = ?1 AND kind = 'page' \
             ORDER BY sort_key IS NULL, sort_key, created_at, pk",
        )
        .bind(&parent_id)
        .fetch_all(&mut *conn)
        .await?;
        let mut taken: Vec<u32> = match &parent_code {
            Some(pc) => children.iter().filter_map(|c| child_number(&code_of(&c.2)?, pc)).collect(),
            None => Vec::new(),
        };
        let mut seen: Vec<u32> = Vec::new();
        for (pk, child_id, props, deleted_at) in &children {
            let own = code_of(props);
            let want = match (&parent_code, tag_of(props)) {
                // Its own word takes the place of the number (and stands alone below a
                // document without a number).
                (Some(pc), Some(tag)) => Some(format!("{pc}-{tag}")),
                (None, Some(tag)) => Some(tag),
                (None, None) => None,
                (Some(pc), None) => {
                    let n = match own.as_deref().and_then(|c| child_number(c, pc)).filter(|n| !seen.contains(n)) {
                        Some(n) => n,
                        None => {
                            // A number it had under another prefix stays when it is free
                            // (the prefix of the top document was changed).
                            let old = own.as_deref().and_then(|c| c.rsplit_once('-')).and_then(|(_, n)| n.parse::<u32>().ok());
                            let n = match old.filter(|n| !taken.contains(n)) {
                                Some(n) => n,
                                None => taken.iter().max().copied().unwrap_or(0) + 1,
                            };
                            taken.push(n);
                            n
                        }
                    };
                    seen.push(n);
                    Some(format!("{pc}-{n}"))
                }
            };
            if want != own {
                set_code(conn, *pk, want.as_deref()).await?;
            }
            if deleted_at.is_none() || want != own {
                queue.push(child_id.clone());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_and_child_numbers() {
        assert_eq!(clean_prefix("  TRIP ").unwrap().as_deref(), Some("TRIP"));
        assert_eq!(clean_prefix("여행 계획").unwrap().as_deref(), Some("여행-계획"));
        assert_eq!(clean_prefix("   ").unwrap(), None);
        assert!(clean_prefix(&"가".repeat(25)).is_err());
        assert_eq!(child_number("TRIP-3", "TRIP"), Some(3));
        assert_eq!(child_number("TRIP-3-1", "TRIP"), None);
        assert_eq!(child_number("TRIPS-3", "TRIP"), None);
        assert_eq!(code_of(r#"{"code":" CC-4 "}"#).as_deref(), Some("CC-4"));
        assert_eq!(code_of("{}"), None);
        assert_eq!(tag_of(r#"{"code_tag":"SPEC"}"#).as_deref(), Some("SPEC"));
        assert_eq!(clean_tag("설계 문서").unwrap().as_deref(), Some("설계-문서"));
        assert!(clean_tag("12").is_err());
        assert_eq!(clean_tag("").unwrap(), None);
    }
}
