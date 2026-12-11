//! Server configuration from environment variables (see `docs/api-v1.md`).

use jiff::tz::TimeZone;
use std::env;
use std::path::PathBuf;
use workspace_core::FoldConfig;
use workspace_core::time;

#[derive(Clone, Debug)]
pub struct Config {
    pub bind: String,
    pub data_dir: PathBuf,
    pub cookie_secure: bool,
    pub tz_name: String,
    pub tz: TimeZone,
    pub day_boundary_hour: i8,
    pub web_dir: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            bind: "0.0.0.0:8787".to_string(),
            data_dir: PathBuf::from("./data"),
            cookie_secure: false,
            tz_name: "Asia/Seoul".to_string(),
            tz: time::tz_or_utc("Asia/Seoul"),
            day_boundary_hour: 4,
            web_dir: None,
        }
    }
}

fn env_nonempty(key: &str) -> Option<String> {
    env::var(key).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

impl Config {
    /// Read `WORKTRAIL_*` variables. Invalid values are reported on stderr and replaced by defaults.
    pub fn from_env() -> Config {
        let mut cfg = Config::default();
        if let Some(v) = env_nonempty("WORKTRAIL_BIND") {
            cfg.bind = v;
        }
        if let Some(v) = env_nonempty("WORKTRAIL_DATA_DIR") {
            cfg.data_dir = PathBuf::from(v);
        }
        if let Some(v) = env_nonempty("WORKTRAIL_COOKIE_SECURE") {
            cfg.cookie_secure = matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on");
        }
        if let Some(v) = env_nonempty("WORKTRAIL_TZ") {
            match TimeZone::get(&v) {
                Ok(tz) => {
                    cfg.tz = tz;
                    cfg.tz_name = v;
                }
                Err(e) => eprintln!("worktrail: WORKTRAIL_TZ={v} is not a known time zone ({e}); using {}", cfg.tz_name),
            }
        }
        if let Some(v) = env_nonempty("WORKTRAIL_DAY_BOUNDARY_HOUR") {
            match v.parse::<i8>() {
                Ok(h) if (0..=23).contains(&h) => cfg.day_boundary_hour = h,
                _ => eprintln!(
                    "worktrail: WORKTRAIL_DAY_BOUNDARY_HOUR={v} must be 0..23; using {}",
                    cfg.day_boundary_hour
                ),
            }
        }
        cfg.web_dir = env_nonempty("WORKTRAIL_WEB_DIR").map(PathBuf::from);
        cfg
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("workspace.db")
    }

    pub fn fold_config(&self) -> FoldConfig {
        FoldConfig {
            tz: self.tz.clone(),
            day_boundary_hour: self.day_boundary_hour,
        }
    }

    /// Journal date of an instant (epoch milliseconds).
    pub fn local_date(&self, ms: i64) -> String {
        time::local_date_of(ms, &self.tz, self.day_boundary_hour)
    }

    /// Today's journal date.
    pub fn today(&self) -> String {
        self.local_date(time::now_ms())
    }
}
