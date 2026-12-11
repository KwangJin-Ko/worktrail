//! Maintenance commands: `kjko-workspace reindex` and `kjko-workspace refold`.

use crate::config::Config;
use crate::db::Db;
use crate::error::ApiResult;
use crate::ingest;
use crate::items::{ItemRec, item_cols};
use serde_json::Value;
use sqlx::SqliteConnection;
use workspace_core::redact_value;

pub struct ReindexReport {
    /// Stored events and automatic revisions in which redaction found something new.
    pub redacted: usize,
    pub sessions: usize,
    pub items: usize,
    pub refreshed: usize,
}

/// Run the current redaction rules over one stored JSON text. Returns the new text when
/// something was redacted.
fn redact_stored(json: &str) -> Option<String> {
    let mut value: Value = serde_json::from_str(json).ok()?;
    let before = value.clone();
    redact_value(&mut value);
    (value != before).then(|| value.to_string())
}

/// Apply the current redaction rules to what is already stored: the session events (the
/// entries are folded from them right after) and the snapshots of automatic revisions.
/// Redaction otherwise runs only when an event arrives, so this is how an improved rule
/// reaches old data. Text the owner wrote (bodies of locked entries, `user` revisions) is
/// not touched.
async fn redact_stored_events(conn: &mut SqliteConnection) -> ApiResult<usize> {
    let mut changed = 0;
    let sessions: Vec<String> = sqlx::query_scalar("SELECT DISTINCT session_id FROM session_event")
        .fetch_all(&mut *conn)
        .await?;
    for session in &sessions {
        let rows: Vec<(String, String)> = sqlx::query_as("SELECT id, payload FROM session_event WHERE session_id = ?1")
            .bind(session)
            .fetch_all(&mut *conn)
            .await?;
        for (id, payload) in rows {
            if let Some(clean) = redact_stored(&payload) {
                sqlx::query("UPDATE session_event SET payload = ?1 WHERE id = ?2")
                    .bind(clean)
                    .bind(id)
                    .execute(&mut *conn)
                    .await?;
                changed += 1;
            }
        }
    }
    let revs: Vec<(i64, String)> = sqlx::query_as("SELECT id, snapshot FROM item_rev WHERE actor = 'hook'")
        .fetch_all(&mut *conn)
        .await?;
    for (id, snapshot) in revs {
        if let Some(clean) = redact_stored(&snapshot) {
            sqlx::query("UPDATE item_rev SET snapshot = ?1 WHERE id = ?2")
                .bind(clean)
                .bind(id)
                .execute(&mut *conn)
                .await?;
            changed += 1;
        }
    }
    Ok(changed)
}

/// Rebuild everything that is derived from other data:
/// 1. rebuild the full-text index from the item table,
/// 2. apply the current redaction rules to the stored session events,
/// 3. re-fold every stored session (picks up changes of the fold, of the redaction rules or
///    of the time zone setting),
/// 4. recompute `search_extra` and `active_minutes` of every item,
/// 5. optimise the full-text index.
pub async fn reindex(db: &Db, cfg: &Config) -> ApiResult<ReindexReport> {
    let mut tx = db.begin().await?;
    // Rebuild the index from the table first: the updates below go through the sync
    // triggers, which only work on an index that matches the table.
    sqlx::query("INSERT INTO item_fts (item_fts) VALUES ('rebuild')")
        .execute(&mut *tx)
        .await?;
    let redacted = redact_stored_events(&mut tx).await?;
    let sessions = ingest::refold_all(&mut tx, cfg).await?;

    let recs: Vec<ItemRec> = sqlx::query_as(concat!("SELECT ", item_cols!(), " FROM item i"))
        .fetch_all(&mut *tx)
        .await?;
    let items = recs.len();
    let mut refreshed = 0;
    for mut rec in recs {
        let (extra, minutes) = (rec.search_extra.clone(), rec.active_minutes);
        rec.refresh_derived();
        if rec.search_extra != extra || rec.active_minutes != minutes {
            sqlx::query("UPDATE item SET search_extra = ?1, active_minutes = ?2 WHERE pk = ?3")
                .bind(&rec.search_extra)
                .bind(rec.active_minutes)
                .bind(rec.pk)
                .execute(&mut *tx)
                .await?;
            refreshed += 1;
        }
    }
    sqlx::query("INSERT INTO item_fts (item_fts) VALUES ('optimize')")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(ReindexReport {
        redacted,
        sessions,
        items,
        refreshed,
    })
}

pub struct RefoldReport {
    pub sessions: usize,
    /// Session entries after the fold (the trash included).
    pub entries: usize,
    /// Entries the fold changed in any way.
    pub changed: usize,
    /// Entries whose title is different now.
    pub retitled: usize,
    /// Entries whose title stayed because the owner had set it by hand.
    pub kept_titles: usize,
}

/// Re-fold every stored session and nothing else: how a change of the fold (the title
/// rule, a new section) reaches entries that are already stored, without importing or
/// capturing anything again. Fields the owner edited (`locked_fields`) stay as they are.
pub async fn refold(db: &Db, cfg: &Config) -> ApiResult<RefoldReport> {
    const ENTRIES: &str = "SELECT id, title, updated_at, locked_fields FROM item WHERE source = 'claude_code' ORDER BY id";
    let mut tx = db.begin().await?;
    let before: Vec<(String, String, String, String)> = sqlx::query_as(ENTRIES).fetch_all(&mut *tx).await?;
    let sessions = ingest::refold_all(&mut tx, cfg).await?;
    let after: Vec<(String, String, String, String)> = sqlx::query_as(ENTRIES).fetch_all(&mut *tx).await?;
    tx.commit().await?;

    let old: std::collections::HashMap<&str, (&str, &str)> = before
        .iter()
        .map(|(id, title, at, _)| (id.as_str(), (title.as_str(), at.as_str())))
        .collect();
    let mut report = RefoldReport {
        sessions,
        entries: after.len(),
        changed: 0,
        retitled: 0,
        kept_titles: 0,
    };
    for (id, title, at, locked) in &after {
        match old.get(id.as_str()) {
            Some((old_title, old_at)) => {
                report.changed += usize::from(old_at != at);
                report.retitled += usize::from(old_title != title);
            }
            None => report.changed += 1,
        }
        let locked: Vec<String> = serde_json::from_str(locked).unwrap_or_default();
        report.kept_titles += usize::from(locked.iter().any(|f| f == "title"));
    }
    Ok(report)
}
