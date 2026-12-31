use crate::{microsoft, sso};
use base64::Engine;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

/// Settings, all read from the environment.
#[derive(Clone)]
pub struct Config {
    pub database_url: String,
    /// Encrypts stored passwords, keys and client secrets.
    pub secret_key: [u8; 32],
    pub data_dir: PathBuf,
    pub listen: SocketAddr,
    /// The address people type into the browser, such as `https://reports.example.com`.
    pub public_url: String,
    /// Folders on the server from which admins may connect SQLite files.
    pub sqlite_dirs: Vec<PathBuf>,
    pub web_dir: Option<PathBuf>,
    /// Fonts to offer besides the bundled ones.
    pub fonts_dir: Option<PathBuf>,
    pub workers: usize,
    pub run_timeout: Duration,
    pub keep_output: Duration,
    pub max_rows: usize,
    /// Trusted besides the usual authorities, for a mail server with its own. Admins set up the
    /// rest in the app, but a file on the server is not theirs to choose.
    pub mail_ca_file: Option<PathBuf>,
    /// How long to wait after a passing problem with the mail server. Cannot be set from outside.
    pub mail_retry_after: Duration,
    /// Cannot be set from outside.
    pub microsoft: microsoft::Places,
    /// The program `claude`, for admins who want to try the assistant with their own sign-in.
    pub claude_code: Option<PathBuf>,
    /// A provider besides those that admins set up in the app.
    pub sso: Option<sso::Settings>,
    /// Stands in for Google, Microsoft and Zoho in tests. Cannot be set from outside.
    pub sso_test_issuer: Option<String>,
    /// Stands in for the providers of AI models in tests. Cannot be set from outside.
    pub ai_test_url: Option<String>,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let get = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let need = |name: &str| get(name).ok_or_else(|| format!("{name} is not set"));
        fn number(name: &str, value: Option<String>, default: u64) -> Result<u64, String> {
            match value {
                Some(v) => v.parse().map_err(|_| format!("{name} must be a whole number")),
                None => Ok(default),
            }
        }
        let read = |name: &str, default| number(name, get(name), default);
        let public_url =
            get("REPORTER_PUBLIC_URL").unwrap_or_else(|| "http://localhost:8080".into());
        Ok(Config {
            database_url: need("REPORTER_DATABASE_URL")?,
            secret_key: parse_key(&need("REPORTER_SECRET_KEY")?)?,
            data_dir: get("REPORTER_DATA_DIR").unwrap_or_else(|| "data".into()).into(),
            listen: get("REPORTER_LISTEN")
                .unwrap_or_else(|| "127.0.0.1:8080".into())
                .parse()
                .map_err(|_| "REPORTER_LISTEN must look like 127.0.0.1:8080")?,
            public_url: public_url.trim_end_matches('/').to_owned(),
            sqlite_dirs: get("REPORTER_SQLITE_DIRS")
                .map(|v| std::env::split_paths(&v).collect())
                .unwrap_or_default(),
            web_dir: get("REPORTER_WEB_DIR").map(Into::into),
            fonts_dir: get("REPORTER_FONTS_DIR").map(Into::into),
            workers: read("REPORTER_WORKERS", 2)?.clamp(1, 64) as usize,
            run_timeout: Duration::from_secs(read("REPORTER_RUN_TIMEOUT_SECONDS", 120)?.max(1)),
            keep_output: Duration::from_secs(read("REPORTER_KEEP_OUTPUT_HOURS", 24)?.max(1) * 3600),
            max_rows: read("REPORTER_MAX_ROWS", 100_000)?.max(1) as usize,
            mail_ca_file: get("REPORTER_SMTP_CA_FILE").map(Into::into),
            mail_retry_after: Duration::from_secs(30),
            microsoft: microsoft::Places::default(),
            claude_code: get("REPORTER_CLAUDE_CODE").map(Into::into),
            sso: sso::Settings::from_env(get)?,
            sso_test_issuer: None,
            ai_test_url: None,
        })
    }

    pub fn secure_cookies(&self) -> bool {
        self.public_url.starts_with("https://")
    }
}

fn parse_key(text: &str) -> Result<[u8; 32], String> {
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| {
            "REPORTER_SECRET_KEY must come from `reporter-server generate-key`".to_owned()
        })
}
