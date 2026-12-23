//! Daily backups while the server runs, and `worktrail backup` by hand.
//!
//! A backup is a folder `<backup dir>/<date>/` with everything that cannot be made again:
//! `workspace.db` (a consistent copy taken with `VACUUM INTO`, no server stop needed), `files/`
//! (the attachments) and `app-signing.key`. Putting those back in the data directory restores it.
//!
//! Attachments are written once and never changed, so a backup on the same file system holds
//! hard links to them: a file takes its space once, however many backups name it, and stays in
//! the backup when the original is removed.

use crate::config::Config;
use crate::db::Db;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often the server looks whether today's backup is there.
const LOOK_EVERY: Duration = Duration::from_secs(30 * 60);

fn is_date(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 10 && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
}

#[cfg(unix)]
fn private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}
#[cfg(not(unix))]
fn private_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)
}

/// Copy the plain files of `from` into `to`, as hard links where the file system allows it.
fn link_files(from: &Path, to: &Path) -> io::Result<()> {
    let entries = match std::fs::read_dir(from) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    private_dir(to)?;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        // An upload that is still running has a name with a dot; stored files have none.
        // Folders next to them hold previews, which are made again when asked for.
        if !entry.file_type()?.is_file() || name.to_string_lossy().contains('.') {
            continue;
        }
        let target = to.join(&name);
        if std::fs::hard_link(entry.path(), &target).is_err() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Write one backup as `<backup dir>/<name>`. It appears there only when it is complete.
pub async fn write(db: &Db, cfg: &Config, name: &str) -> Result<PathBuf, String> {
    let root = cfg.backup_dir();
    let done = root.join(name);
    if done.exists() {
        return Err(format!("{} 은(는) 이미 있습니다.", done.display()));
    }
    let part = root.join(format!(".{name}.part"));
    let at = |e: io::Error| format!("{}: {e}", part.display());
    if part.exists() {
        // Left behind by a server that was stopped in the middle.
        std::fs::remove_dir_all(&part).map_err(at)?;
    }
    private_dir(&part).map_err(at)?;
    // The database first: every attachment it knows is on the disk by then.
    let copy = part.join("workspace.db");
    let target = copy.to_str().ok_or("백업 폴더 이름을 읽을 수 없습니다.")?.to_string();
    sqlx::query("VACUUM INTO ?1").bind(target).execute(&db.r).await.map_err(|e| e.to_string())?;
    let (data, to) = (cfg.data_dir.clone(), part.clone());
    tokio::task::spawn_blocking(move || -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(to.join("workspace.db"), std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::File::open(to.join("workspace.db"))?.sync_all()?;
        link_files(&data.join("files"), &to.join("files"))?;
        let key = data.join("app-signing.key");
        if key.exists() {
            std::fs::copy(key, to.join("app-signing.key"))?;
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(at)?;
    std::fs::rename(&part, &done).map_err(at)?;
    Ok(done)
}

/// Remove the oldest daily backups beyond `keep`. Folders with another name are not touched.
fn prune(root: &Path, keep: usize) -> io::Result<()> {
    let mut days: Vec<String> = std::fs::read_dir(root)?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| is_date(n))
        .collect();
    days.sort();
    let extra = days.len().saturating_sub(keep);
    for day in &days[..extra] {
        std::fs::remove_dir_all(root.join(day))?;
    }
    Ok(())
}

/// Today's backup, unless it is there already or daily backups are off.
pub async fn daily(db: &Db, cfg: &Config) -> Result<Option<PathBuf>, String> {
    if cfg.backup_keep == 0 {
        return Ok(None);
    }
    let today = cfg.today();
    if cfg.backup_dir().join(&today).exists() {
        return Ok(None);
    }
    let made = write(db, cfg, &today).await?;
    // Only after a new one is complete: a disk that is full never costs the old ones.
    prune(&cfg.backup_dir(), cfg.backup_keep).map_err(|e| e.to_string())?;
    Ok(Some(made))
}

/// Runs next to the server: a backup at its start and one on every new day.
pub async fn run(db: Db, cfg: std::sync::Arc<Config>) {
    loop {
        match daily(&db, &cfg).await {
            Ok(Some(dir)) => eprintln!("worktrail: 백업했습니다: {}", dir.display()),
            Ok(None) => {}
            Err(e) => eprintln!("worktrail: 백업하지 못했습니다: {e}"),
        }
        tokio::time::sleep(LOOK_EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn setup() -> (tempfile::TempDir, Config, Db) {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config { data_dir: dir.path().join("data"), backup_keep: 2, ..Config::default() };
        let db = Db::open(&cfg.db_path()).await.unwrap();
        (dir, cfg, db)
    }

    #[tokio::test]
    async fn a_daily_backup_holds_the_database_the_files_and_the_key() {
        let (_dir, cfg, db) = setup().await;
        let files = cfg.data_dir.join("files");
        std::fs::create_dir_all(files.join("preview")).unwrap();
        std::fs::write(files.join("01ABC"), b"picture").unwrap();
        std::fs::write(files.join("01DEF.part"), b"half").unwrap();
        std::fs::write(cfg.data_dir.join("app-signing.key"), b"key").unwrap();
        sqlx::query("INSERT INTO tag (name) VALUES ('표식')").execute(&db.w).await.unwrap();

        let made = daily(&db, &cfg).await.unwrap().expect("a backup");
        assert!(daily(&db, &cfg).await.unwrap().is_none(), "one a day");
        std::fs::remove_file(files.join("01ABC")).unwrap();
        assert_eq!(std::fs::read(made.join("files/01ABC")).unwrap(), b"picture");
        assert!(!made.join("files/01DEF.part").exists());
        assert_eq!(std::fs::read(made.join("app-signing.key")).unwrap(), b"key");
        let copy = Db::open(&made.join("workspace.db")).await.unwrap();
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM tag WHERE name = '표식'").fetch_one(&copy.r).await.unwrap();
        assert_eq!(n, 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&made).unwrap().permissions().mode() & 0o077, 0);
        }
    }

    #[tokio::test]
    async fn old_days_go_and_everything_else_in_the_folder_stays() {
        let (_dir, cfg, db) = setup().await;
        let root = cfg.backup_dir();
        for name in ["2026-01-01", "2026-01-02", "2026-01-03", "before-update", ".2026-01-09.part"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        daily(&db, &cfg).await.unwrap().expect("a backup");
        let mut left: Vec<String> = std::fs::read_dir(&root).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, [".2026-01-09.part", "2026-01-03", &cfg.today(), "before-update"]);
    }

    #[tokio::test]
    async fn zero_turns_daily_backups_off() {
        let (_dir, mut cfg, db) = setup().await;
        cfg.backup_keep = 0;
        assert!(daily(&db, &cfg).await.unwrap().is_none());
        assert!(!cfg.backup_dir().exists());
    }
}
