//! SQLite access: one writer connection and a small pool of readers (WAL mode).
//!
//! All writes go through the single writer connection, so the server never competes with
//! itself for the write lock. Readers never block on the writer in WAL mode.

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Sqlite, SqlitePool, Transaction};
use std::path::Path;
use std::time::Duration;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

#[derive(Clone)]
pub struct Db {
    /// Read pool.
    pub r: SqlitePool,
    /// Write pool with exactly one connection.
    pub w: SqlitePool,
}

fn options(path: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(10))
        .pragma("temp_store", "MEMORY")
        .pragma("cache_size", "-16000")
        .pragma("mmap_size", "268435456")
        .statement_cache_capacity(256)
}

/// Owner-only permissions for the data directory and the database files.
mod private_files {
    use std::io;
    use std::path::{Path, PathBuf};

    /// The database file and the files SQLite keeps next to it in WAL mode.
    fn database_files(db: &Path) -> [PathBuf; 3] {
        let with = |suffix: &str| {
            let mut name = db.as_os_str().to_os_string();
            name.push(suffix);
            PathBuf::from(name)
        };
        [db.to_path_buf(), with("-wal"), with("-shm")]
    }

    #[cfg(unix)]
    pub fn create_dir(dir: &Path) -> io::Result<()> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        if let Ok(meta) = std::fs::metadata(dir) {
            // An existing directory is the owner's to arrange; say so once per start.
            if meta.permissions().mode() & 0o077 != 0 {
                eprintln!(
                    "kjko-workspace: {} 은(는) 다른 사용자도 열 수 있습니다. `chmod 700 {}` 을 권장합니다.",
                    dir.display(),
                    dir.display()
                );
            }
            return Ok(());
        }
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
    }

    #[cfg(not(unix))]
    pub fn create_dir(dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(dir)
    }

    /// Create the database file as 0600 when it is missing, and set 0600 on the files that
    /// exist. SQLite gives a new `-wal` / `-shm` file the mode of the database file.
    #[cfg(unix)]
    pub fn restrict_database(db: &Path) -> io::Result<()> {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(db)?;
        for file in database_files(db) {
            match std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    #[cfg(not(unix))]
    pub fn restrict_database(_db: &Path) -> io::Result<()> {
        Ok(())
    }
}

impl Db {
    /// Open (and create) the database file and apply embedded migrations.
    ///
    /// The journal holds prompts, commands and the login hashes, so on Unix a data directory
    /// created here is private to the owner (0700) and the database files are 0600 whatever
    /// the umask is.
    pub async fn open(path: &Path) -> Result<Db, sqlx::Error> {
        if let Some(dir) = path.parent()
            && !dir.as_os_str().is_empty()
        {
            private_files::create_dir(dir).map_err(sqlx::Error::Io)?;
        }
        private_files::restrict_database(path).map_err(sqlx::Error::Io)?;
        let w = SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(options(path).optimize_on_close(true, None))
            .await?;
        MIGRATOR.run(&w).await.map_err(|e| sqlx::Error::Configuration(Box::new(e)))?;
        let r = SqlitePoolOptions::new()
            .max_connections(4)
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(options(path))
            .await?;
        // The WAL and shared-memory files exist from here on.
        private_files::restrict_database(path).map_err(sqlx::Error::Io)?;
        Ok(Db { r, w })
    }

    /// Start a write transaction. `BEGIN IMMEDIATE` takes the write lock up front, so a
    /// concurrent CLI process (`kjko-workspace seed-demo` while the server runs) waits instead of failing.
    pub async fn begin(&self) -> Result<Transaction<'static, Sqlite>, sqlx::Error> {
        self.w.begin_with("BEGIN IMMEDIATE").await
    }

    pub async fn close(&self) {
        self.r.close().await;
        self.w.close().await;
    }
}
