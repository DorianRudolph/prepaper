//! Configuration, read from a TOML file. Every field has a default, so an empty
//! file (or no file at all) yields a working development setup.

use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Demo accounts and data, with a local ORCID service when linking is enabled.
    #[default]
    Dev,
    /// Real external APIs. Mock routes are not mounted.
    Prod,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub mode: Mode,
    /// Socket address to listen on.
    pub bind: String,
    /// Public base URL of the site, without trailing slash.
    pub base_url: String,
    /// Path of the single SQLite database holding all data.
    pub database: PathBuf,
    /// Seed demo accounts and announcements into an empty database (dev mode only).
    pub seed_demo_data: bool,
    /// E-mail address shown on the About page, for authorship disputes and other problems.
    pub contact_email: String,
    /// Source code repository, linked in the page footer. Empty hides the link.
    pub source_url: String,
    pub orcid: OrcidConfig,
    /// Opt in to independent timestamps for new submissions in production.
    pub dfn_timestamps: bool,
    pub legal: LegalConfig,
    pub limits: Limits,
    pub announce: AnnounceConfig,
    pub retention: RetentionConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            mode: Mode::Dev,
            bind: "127.0.0.1:3000".into(),
            base_url: String::new(),
            database: PathBuf::new(),
            seed_demo_data: true,
            contact_email: String::new(),
            source_url: "https://github.com/DorianRudolph/prepaper".into(),
            orcid: OrcidConfig::default(),
            dfn_timestamps: false,
            legal: LegalConfig::default(),
            limits: Limits::default(),
            announce: AnnounceConfig::default(),
            retention: RetentionConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct OrcidConfig {
    pub enabled: bool,
    pub client_id: String,
    pub client_secret: String,
    /// Browser-facing authorization endpoint.
    #[serde(skip)]
    pub authorize_url: String,
    /// Server-to-server token endpoint.
    #[serde(skip)]
    pub token_url: String,
    #[serde(skip)]
    pub revoke_url: String,
}

/// The site's operator: named on the legal notice (Impressum) and as the
/// controller in the privacy notice.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct LegalConfig {
    /// Name of the person or organization running the site.
    pub name: String,
    /// Postal address, one line per entry.
    pub address: Vec<String>,
    /// Defaults to `contact_email`.
    pub email: String,
    /// Optional.
    pub phone: String,
}

impl LegalConfig {
    pub fn is_set(&self) -> bool {
        !self.name.trim().is_empty() && !self.address.is_empty()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// Maximum size of a single figure after sanitising, in bytes.
    pub figure_bytes: usize,
    pub figures_per_announcement: usize,
    /// Abstract length limit, counted with LaTeX markup discounted (see `doc::effective_len`).
    pub abstract_chars: usize,
    /// Hard cap on the raw abstract length, markup included.
    pub abstract_raw_chars: usize,
    pub title_chars: usize,
    pub body_chars: usize,
    pub bib_bytes: usize,
    pub authors: usize,
    pub keywords: usize,
    pub macros: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            figure_bytes: 1024 * 1024,
            figures_per_announcement: 20,
            abstract_chars: 2000,
            abstract_raw_chars: 6000,
            title_chars: 300,
            body_chars: 100_000,
            bib_bytes: 256 * 1024,
            authors: 100,
            keywords: 12,
            macros: 200,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AnnounceConfig {
    /// Times of day (UTC, "HH:MM") at which pending submissions are announced.
    pub times_utc: Vec<String>,
    /// Days on which announcements happen ("mon", "tue", ...).
    pub weekdays: Vec<String>,
    /// As on arXiv, an announcement includes the submissions made (or last
    /// edited) at least this many hours before it; later ones, and edits made
    /// after this deadline, wait for the following announcement.
    pub cutoff_hours: u32,
    /// Announce only submissions an administrator has approved. Otherwise
    /// every submission is announced at the next time unless one holds it.
    pub review: bool,
}

impl Default for AnnounceConfig {
    fn default() -> Self {
        Self {
            times_utc: vec!["20:00".into()],
            weekdays: ["mon", "tue", "wed", "thu", "fri"].iter().map(|s| s.to_string()).collect(),
            cutoff_hours: 6,
            review: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RetentionConfig {
    pub session_days: i64,
    /// Account activity log entries are deleted after this many days.
    pub activity_days: i64,
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self { session_days: 30, activity_days: 365 }
    }
}

impl Config {
    /// Reads the configuration file (or uses development defaults) and applies
    /// command-line overrides before deriving dependent values.
    pub fn load(path: Option<&Path>, bind: Option<String>, base_url: Option<String>, database: Option<PathBuf>) -> anyhow::Result<Self> {
        let mut cfg: Config = match path {
            Some(p) => {
                let text = std::fs::read_to_string(p)
                    .map_err(|e| anyhow::anyhow!("reading {}: {e}", p.display()))?;
                Self::parse(&text).map_err(|e| anyhow::anyhow!("parsing {}: {e}", p.display()))?
            }
            None => Config::default(),
        };
        if let Some(b) = bind {
            cfg.bind = b;
        }
        if let Some(u) = base_url {
            cfg.base_url = u;
        }
        if let Some(d) = database {
            cfg.database = d;
        }
        cfg.finish()?;
        Ok(cfg)
    }

    fn parse(text: &str) -> Result<Self, toml::de::Error> {
        // Existing pilot configs may still contain sections for the retired lookup worker.
        let mut table: toml::Table = toml::from_str(text)?;
        for key in ["access", "ban_key", "dblp", "zbmath", "inspire", "crossref", "endorsement", "jobs", "mock"] {
            table.remove(key);
        }
        if let Some(retention) = table.get_mut("retention").and_then(toml::Value::as_table_mut) {
            retention.remove("finished_job_days");
        }
        if let Some(orcid) = table.get_mut("orcid").and_then(toml::Value::as_table_mut) {
            orcid.remove("authorize_url");
            orcid.remove("token_url");
        }
        table.try_into()
    }

    /// Fill in defaults that depend on other fields and check consistency.
    fn finish(&mut self) -> anyhow::Result<()> {
        if self.database.as_os_str().is_empty() {
            self.database = PathBuf::from(match self.mode {
                Mode::Dev => "prepaper-dev-v17.sqlite3",
                Mode::Prod => "prepaper.sqlite3",
            });
        }
        if self.base_url.is_empty() {
            let local = self.bind.replace("0.0.0.0", "127.0.0.1");
            self.base_url = format!("http://{}", if self.is_dev() { local.replace("127.0.0.1", "localhost") } else { local });
        }
        self.base_url = self.base_url.trim_end_matches('/').to_string();
        if self.legal.email.is_empty() {
            self.legal.email = self.contact_email.clone();
        }
        anyhow::ensure!(
            self.source_url.is_empty() || self.source_url.starts_with("https://") || self.source_url.starts_with("http://"),
            "source_url must be an http(s) URL, or empty to hide the link"
        );
        let origin = url::Url::parse(&self.base_url)?;
        anyhow::ensure!(
            matches!(origin.scheme(), "http" | "https")
                && origin.username().is_empty() && origin.password().is_none()
                && origin.path() == "/" && origin.query().is_none() && origin.fragment().is_none(),
            "base_url must be an http(s) origin, without credentials, path, query or fragment"
        );
        self.base_url = origin.origin().ascii_serialization();
        self.announce.review = true;
        if self.is_dev() {
            self.dfn_timestamps = false;
        }
        if self.orcid.enabled && !cfg!(feature = "orcid-linking") {
            tracing::warn!("ORCID linking is disabled in this build");
            self.orcid.enabled = false;
        }
        if self.orcid.enabled {
            if self.is_dev() {
                let local = self.bind.replace("0.0.0.0", "127.0.0.1");
                self.orcid.authorize_url = format!("{}/_mock/orcid/oauth/authorize", self.base_url);
                self.orcid.token_url = format!("http://{local}/_mock/orcid/oauth/token");
                self.orcid.revoke_url = format!("http://{local}/_mock/orcid/oauth/revoke");
                self.orcid.client_id = "prepaper-demo".into();
                self.orcid.client_secret = "development-only".into();
            } else {
                anyhow::ensure!(!self.orcid.client_id.trim().is_empty() && !self.orcid.client_secret.trim().is_empty(),
                    "ORCID linking requires orcid.client_id and orcid.client_secret");
                self.orcid.authorize_url = "https://orcid.org/oauth/authorize".into();
                self.orcid.token_url = "https://orcid.org/oauth/token".into();
                self.orcid.revoke_url = "https://orcid.org/oauth/revoke".into();
            }
        }
        if !self.is_dev() {
                anyhow::ensure!(self.base_url.starts_with("https://"), "prod mode requires an https base_url");
                anyhow::ensure!(self.contact_email.contains('@'), "prod mode requires contact_email (shown for authorship disputes)");
                anyhow::ensure!(
                    self.legal.is_set() && !self.legal.address.iter().any(|l| l.contains("Musterstra")),
                    "prod mode requires [legal] name and address, shown on the legal notice and the privacy page"
                );
        }
        crate::announce::Schedule::parse(&self.announce)?;
        Ok(())
    }

    pub fn is_dev(&self) -> bool {
        self.mode == Mode::Dev
    }

    pub fn timestamps_enabled(&self) -> bool {
        self.is_dev() || self.dfn_timestamps
    }

    pub fn secure_cookies(&self) -> bool {
        self.base_url.starts_with("https://")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(toml_text: &str) -> anyhow::Result<Config> {
        let mut cfg = Config::parse(toml_text)?;
        cfg.finish()?;
        Ok(cfg)
    }

    #[test]
    fn old_credentials_do_not_enable_transfers_or_change_registration() {
        let cfg = load("ban_key = 'old'
[orcid]
client_id = 'old'
client_secret = 'old'
[dblp]
enabled = true").unwrap();
        assert!(!cfg.orcid.enabled);
        assert!(cfg.announce.review);
        let demo = load("[orcid]
enabled = true").unwrap();
        assert_eq!(demo.orcid.enabled, cfg!(feature = "orcid-linking"));
        assert_eq!(demo.orcid.token_url.contains("/_mock/"), demo.orcid.enabled);
        assert_eq!(cfg.database, demo.database);
    }

    #[test]
    fn legal_email_defaults_to_the_contact_address() {
        let cfg = load("contact_email = \"a@example.org\"\n[legal]\nname = \"N\"\naddress = [\"A\"]\n").unwrap();
        assert_eq!(cfg.legal.email, "a@example.org");
        assert!(cfg.legal.is_set());
    }

    #[test]
    fn source_url_must_be_a_web_link() {
        assert!(load("source_url = \"javascript:alert(1)\"\n").is_err());
        assert_eq!(load("source_url = \"\"\n").unwrap().source_url, "");
    }
}
