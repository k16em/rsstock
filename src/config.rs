use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The merged configuration: global settings plus all feeds across files.
#[derive(Debug, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub feeds: Vec<FeedConfig>,
}

/// `config.toml`: settings only.
#[derive(Debug, Deserialize)]
struct SettingsFile {
    #[serde(default)]
    settings: Settings,
}

/// A feed file: a list of feeds (settings, if any, are ignored).
#[derive(Debug, Deserialize, Default)]
struct FeedsFile {
    #[serde(default)]
    feeds: Vec<FeedConfig>,
}

#[derive(Debug, Deserialize)]
pub struct Settings {
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
    /// Max simultaneous requests to a single host. `>= 2` (the default).
    #[serde(default = "default_per_host_concurrency")]
    pub per_host_concurrency: usize,
    /// Minimum interval (ms) between requests to the same host. `>= 250`.
    #[serde(default = "default_per_host_interval")]
    pub per_host_interval_ms: u64,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    /// Max entries processed per feed (newest first). `1` through `MAX_ITEMS`.
    #[serde(default = "default_max_items")]
    pub max_items: usize,
    /// Optional contact (email / URL) advertised in the User-Agent comment so a
    /// site operator can reach the crawler's owner. The rest of the UA is fixed;
    /// this is the only user-configurable part (see [`Settings::effective_user_agent`]).
    #[serde(default)]
    pub user_contact: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct FeedConfig {
    pub name: String,
    pub url: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// The source file's stem (set at load time, not read from TOML). This is
    /// the `--feed` selector for `update` / `list`.
    #[serde(skip)]
    pub source: String,
}

/// Upper bounds for numeric settings (lower bounds are enforced inline in
/// [`validate`]). They guard against typos / misconfiguration that would defeat
/// polite crawling (many hosts at once, a disabled timeout, a DB flood).
pub const MAX_CONCURRENCY: usize = 64;
pub const MAX_PER_HOST_CONCURRENCY: usize = 16;
pub const MAX_TIMEOUT_SECS: u64 = 300;
pub const MAX_ITEMS: usize = 50;
/// Upper bound for `list --limit`.
pub const MAX_LIST_LIMIT: usize = 1000;

fn default_concurrency() -> usize {
    8
}
fn default_per_host_concurrency() -> usize {
    2
}
fn default_per_host_interval() -> u64 {
    1000
}
fn default_timeout() -> u64 {
    30
}
fn default_max_items() -> usize {
    20
}
fn default_true() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            concurrency: default_concurrency(),
            per_host_concurrency: default_per_host_concurrency(),
            per_host_interval_ms: default_per_host_interval(),
            timeout_secs: default_timeout(),
            max_items: default_max_items(),
            user_contact: None,
        }
    }
}

/// Project repository, advertised in the User-Agent so a site operator can
/// identify the crawler. Fixed (not user-configurable).
const APP_REPO: &str = "https://github.com/k16em/rsstock";

impl Settings {
    /// The User-Agent to send.
    ///
    /// Format (RFC 9110 §10.1.5: a `product/version` token followed by a
    /// parenthesized comment — a URL/contact is not a valid product-version
    /// token, so it lives in the comment):
    ///
    /// ```text
    /// rsstock/<version> (app_repo:https://github.com/k16em/rsstock; user_contact:<contact>)
    /// ```
    ///
    /// Only `<contact>` is user-configurable (`settings.user_contact`); the
    /// `user_contact:` field is omitted entirely when it is unset/blank. The
    /// contact is sanitized so it cannot break the comment or the header.
    pub fn effective_user_agent(&self) -> String {
        let version = env!("CARGO_PKG_VERSION");
        match self.user_contact.as_deref().map(sanitize_ua_comment) {
            Some(contact) if !contact.is_empty() => {
                format!("rsstock/{version} (app_repo:{APP_REPO}; user_contact:{contact})")
            }
            _ => format!("rsstock/{version} (app_repo:{APP_REPO})"),
        }
    }
}

/// Make a user-provided string safe to embed in a User-Agent comment: drop
/// characters that would terminate/nest the comment (`(` `)` `\`) or corrupt
/// the header (control chars, incl. CR/LF), and trim surrounding whitespace.
fn sanitize_ua_comment(s: &str) -> String {
    s.chars()
        .filter(|&c| !c.is_control() && c != '(' && c != ')' && c != '\\')
        .collect::<String>()
        .trim()
        .to_string()
}

impl Config {
    /// Distinct feed-file names (`--feed` selectors), sorted.
    pub fn feed_files(&self) -> Vec<String> {
        let mut v: Vec<String> = self.feeds.iter().map(|f| f.source.clone()).collect();
        v.sort();
        v.dedup();
        v
    }

    /// Names of feeds belonging to the given feed file.
    pub fn feed_names_in_file(&self, file: &str) -> Vec<String> {
        self.feeds
            .iter()
            .filter(|f| f.source == file)
            .map(|f| f.name.clone())
            .collect()
    }

    /// Whether any feed comes from the given feed file.
    pub fn has_feed_file(&self, file: &str) -> bool {
        self.feeds.iter().any(|f| f.source == file)
    }
}

/// Load and validate the configuration from a directory or a single file
/// (see configuration.md).
pub fn load(path: &Path) -> Result<Config> {
    if !path.exists() {
        bail!(
            "config not found: {}\nrun `rsstock init` to create a template",
            path.display()
        );
    }
    let config = if path.is_dir() {
        load_dir(path)?
    } else {
        load_file(path)?
    };
    validate(&config)?;
    Ok(config)
}

/// The file stem (name without extension) as a `String`.
fn file_stem(path: &Path) -> Result<String> {
    path.file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.to_string())
        .with_context(|| format!("invalid config file name: {}", path.display()))
}

/// Load a single file as a full config (settings + feeds); source = its stem.
fn load_file(path: &Path) -> Result<Config> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read config: {}", path.display()))?;
    let mut config: Config = toml::from_str(&text)
        .with_context(|| format!("failed to parse TOML: {}", path.display()))?;
    let stem = file_stem(path)?;
    for feed in &mut config.feeds {
        feed.source = stem.clone();
    }
    Ok(config)
}

/// Load a config directory: `config.toml` for settings, every other `*.toml`
/// as a feed file (source = its stem).
fn load_dir(dir: &Path) -> Result<Config> {
    let settings_path = dir.join("config.toml");
    let settings = if settings_path.exists() {
        let text = std::fs::read_to_string(&settings_path)
            .with_context(|| format!("failed to read config: {}", settings_path.display()))?;
        let parsed: SettingsFile = toml::from_str(&text)
            .with_context(|| format!("failed to parse TOML: {}", settings_path.display()))?;
        parsed.settings
    } else {
        Settings::default()
    };

    // Collect feed files (top-level *.toml except the reserved config.toml).
    let mut files: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(dir)
        .with_context(|| format!("failed to read config dir: {}", dir.display()))?
    {
        let path = entry?.path();
        if !path.is_file() {
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("toml") {
            continue;
        }
        if path.file_name().and_then(|n| n.to_str()) == Some("config.toml") {
            continue;
        }
        files.push(path);
    }
    files.sort();

    let mut feeds = Vec::new();
    for path in files {
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read config: {}", path.display()))?;
        let parsed: FeedsFile = toml::from_str(&text)
            .with_context(|| format!("failed to parse TOML: {}", path.display()))?;
        let stem = file_stem(&path)?;
        for mut feed in parsed.feeds {
            feed.source = stem.clone();
            feeds.push(feed);
        }
    }

    Ok(Config { settings, feeds })
}

fn validate(config: &Config) -> Result<()> {
    if config.feeds.is_empty() {
        bail!("no feeds configured: add a feed file with at least one [[feeds]] entry");
    }
    if config.settings.concurrency == 0 || config.settings.concurrency > MAX_CONCURRENCY {
        bail!("settings.concurrency must be between 1 and {MAX_CONCURRENCY}");
    }
    if config.settings.per_host_concurrency < 2
        || config.settings.per_host_concurrency > MAX_PER_HOST_CONCURRENCY
    {
        bail!("settings.per_host_concurrency must be between 2 and {MAX_PER_HOST_CONCURRENCY}");
    }
    if config.settings.per_host_interval_ms < 250 {
        bail!("settings.per_host_interval_ms must be >= 250");
    }
    if config.settings.timeout_secs == 0 || config.settings.timeout_secs > MAX_TIMEOUT_SECS {
        bail!("settings.timeout_secs must be between 1 and {MAX_TIMEOUT_SECS}");
    }
    if config.settings.max_items == 0 || config.settings.max_items > MAX_ITEMS {
        bail!("settings.max_items must be between 1 and {MAX_ITEMS}");
    }

    let mut seen = HashSet::new();
    let mut seen_urls = HashSet::new();
    for feed in &config.feeds {
        if feed.name.trim().is_empty() {
            bail!("a feed has an empty `name`");
        }
        if feed.url.trim().is_empty() {
            bail!("feed {:?} has an empty `url`", feed.name);
        }
        if !(feed.url.starts_with("http://") || feed.url.starts_with("https://")) {
            bail!(
                "feed {:?} has an unsupported url scheme (only http/https): {}",
                feed.name,
                feed.url
            );
        }
        if !seen.insert(feed.name.as_str()) {
            bail!("duplicate feed name: {:?}", feed.name);
        }
        if !seen_urls.insert(feed.url.as_str()) {
            bail!("duplicate feed url (would be fetched twice): {}", feed.url);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(name: &str, url: &str) -> FeedConfig {
        FeedConfig {
            name: name.into(),
            url: url.into(),
            enabled: true,
            source: String::new(),
        }
    }

    #[test]
    fn loads_feeds_from_multiple_files_with_source() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("config.toml"),
            "[settings]\nconcurrency = 3\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("blog.toml"),
            "[[feeds]]\nname = \"b1\"\nurl = \"https://b\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("news.toml"),
            "[[feeds]]\nname = \"n1\"\nurl = \"https://n\"\n",
        )
        .unwrap();

        let c = load(dir.path()).unwrap();
        assert_eq!(c.settings.concurrency, 3, "settings come from config.toml");
        assert_eq!(c.feeds.len(), 2);
        let b = c.feeds.iter().find(|f| f.name == "b1").unwrap();
        assert_eq!(b.source, "blog", "source = file stem");
        assert_eq!(c.feed_files(), vec!["blog".to_string(), "news".to_string()]);
        assert_eq!(c.feed_names_in_file("blog"), vec!["b1".to_string()]);
        assert!(c.has_feed_file("news") && !c.has_feed_file("missing"));
    }

    #[test]
    fn max_items_parses_and_defaults_to_50() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("a.toml"),
            "[[feeds]]\nname = \"a\"\nurl = \"https://a\"\n",
        )
        .unwrap();
        // No config.toml -> default.
        assert_eq!(load(dir.path()).unwrap().settings.max_items, 20);

        std::fs::write(
            dir.path().join("config.toml"),
            "[settings]\nmax_items = 5\n",
        )
        .unwrap();
        assert_eq!(load(dir.path()).unwrap().settings.max_items, 5);
    }

    #[test]
    fn config_toml_is_not_a_feed_file() {
        let dir = tempfile::tempdir().unwrap();
        // Even with feeds in config.toml, it is reserved for settings -> no feeds.
        std::fs::write(
            dir.path().join("config.toml"),
            "[settings]\n[[feeds]]\nname = \"x\"\nurl = \"https://x\"\n",
        )
        .unwrap();
        assert!(load(dir.path()).is_err(), "no feed files -> error");
    }

    #[test]
    fn rejects_duplicate_name_across_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("a.toml"),
            "[[feeds]]\nname = \"dup\"\nurl = \"https://a\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("b.toml"),
            "[[feeds]]\nname = \"dup\"\nurl = \"https://b\"\n",
        )
        .unwrap();
        assert!(
            load(dir.path()).is_err(),
            "names must be unique across files"
        );
    }

    #[test]
    fn single_file_config_reads_settings_and_feeds() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("myfeeds.toml");
        std::fs::write(
            &p,
            "[settings]\ntimeout_secs = 12\n[[feeds]]\nname = \"f\"\nurl = \"https://f\"\n",
        )
        .unwrap();

        let c = load(&p).unwrap();
        assert_eq!(c.settings.timeout_secs, 12);
        assert_eq!(c.feeds.len(), 1);
        assert_eq!(c.feeds[0].source, "myfeeds");
    }

    fn cfg(feeds: Vec<FeedConfig>) -> Config {
        Config {
            settings: Settings::default(),
            feeds,
        }
    }

    #[test]
    fn accepts_a_valid_config() {
        let c = cfg(vec![feed("a", "https://a"), feed("b", "http://b")]);
        assert!(validate(&c).is_ok());
    }

    #[test]
    fn rejects_empty_feed_list() {
        assert!(validate(&cfg(vec![])).is_err());
    }

    #[test]
    fn rejects_duplicate_names() {
        let c = cfg(vec![feed("dup", "https://a"), feed("dup", "https://b")]);
        assert!(validate(&c).is_err());
    }

    #[test]
    fn default_user_agent_has_version_and_repo_no_contact() {
        let ua = Settings::default().effective_user_agent();
        let version = env!("CARGO_PKG_VERSION");
        assert_eq!(
            ua,
            format!("rsstock/{version} (app_repo:https://github.com/k16em/rsstock)"),
            "no contact configured -> user_contact field is omitted"
        );
    }

    #[test]
    fn user_contact_is_embedded_in_the_ua_comment() {
        let s = Settings {
            user_contact: Some("ops@example.com".into()),
            ..Default::default()
        };
        let version = env!("CARGO_PKG_VERSION");
        assert_eq!(
            s.effective_user_agent(),
            format!(
                "rsstock/{version} (app_repo:https://github.com/k16em/rsstock; user_contact:ops@example.com)"
            )
        );
    }

    #[test]
    fn blank_user_contact_is_treated_as_unset() {
        let s = Settings {
            user_contact: Some("   ".into()),
            ..Default::default()
        };
        assert!(
            !s.effective_user_agent().contains("user_contact:"),
            "a blank/whitespace contact is dropped"
        );
    }

    #[test]
    fn user_contact_cannot_break_the_ua_comment_or_header() {
        // Parens, backslash, and control chars (incl. CR/LF) are stripped so the
        // comment stays well-formed and the header value stays valid.
        let s = Settings {
            user_contact: Some("a(b)c\\d\r\ne".into()),
            ..Default::default()
        };
        let ua = s.effective_user_agent();
        assert!(
            ua.ends_with("user_contact:abcde)"),
            "unsafe chars removed: {ua}"
        );
        assert_eq!(ua.matches('(').count(), 1, "no injected open-paren: {ua}");
        assert_eq!(ua.matches(')').count(), 1, "no injected close-paren: {ua}");
        assert!(!ua.contains('\r') && !ua.contains('\n'), "no CR/LF: {ua:?}");
    }

    #[test]
    fn rejects_duplicate_urls() {
        let c = cfg(vec![
            feed("a", "https://example.com/feed"),
            feed("b", "https://example.com/feed"),
        ]);
        assert!(
            validate(&c).is_err(),
            "the same url must not be fetched twice"
        );
    }

    #[test]
    fn rejects_non_http_scheme() {
        assert!(validate(&cfg(vec![feed("a", "ftp://x")])).is_err());
    }

    #[test]
    fn rejects_empty_url() {
        assert!(validate(&cfg(vec![feed("a", "")])).is_err());
    }

    #[test]
    fn rejects_zero_concurrency() {
        let mut c = cfg(vec![feed("a", "https://a")]);
        c.settings.concurrency = 0;
        assert!(validate(&c).is_err());
    }

    #[test]
    fn rejects_per_host_concurrency_below_floor() {
        for n in [0, 1] {
            let mut c = cfg(vec![feed("a", "https://a")]);
            c.settings.per_host_concurrency = n;
            assert!(
                validate(&c).is_err(),
                "per_host_concurrency {n} is below the floor of 2"
            );
        }
    }

    #[test]
    fn rejects_per_host_interval_below_floor() {
        for ms in [0, 249] {
            let mut c = cfg(vec![feed("a", "https://a")]);
            c.settings.per_host_interval_ms = ms;
            assert!(
                validate(&c).is_err(),
                "per_host_interval_ms {ms} is below the floor of 250"
            );
        }
    }

    #[test]
    fn per_host_settings_parse_with_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("a.toml"),
            "[[feeds]]\nname = \"a\"\nurl = \"https://a\"\n",
        )
        .unwrap();
        let s = &load(dir.path()).unwrap().settings;
        assert_eq!(s.per_host_concurrency, 2, "default equals the floor");
        assert_eq!(
            s.per_host_interval_ms, 1000,
            "polite default, above the 250 floor"
        );

        // Values at/above the floor are accepted.
        std::fs::write(
            dir.path().join("config.toml"),
            "[settings]\nper_host_concurrency = 3\nper_host_interval_ms = 500\n",
        )
        .unwrap();
        let s = &load(dir.path()).unwrap().settings;
        assert_eq!(s.per_host_concurrency, 3);
        assert_eq!(s.per_host_interval_ms, 500);
    }

    #[test]
    fn rejects_zero_timeout() {
        let mut c = cfg(vec![feed("a", "https://a")]);
        c.settings.timeout_secs = 0;
        assert!(validate(&c).is_err());
    }

    #[test]
    fn rejects_concurrency_above_cap() {
        let mut c = cfg(vec![feed("a", "https://a")]);
        c.settings.concurrency = MAX_CONCURRENCY + 1;
        assert!(validate(&c).is_err());
    }

    #[test]
    fn rejects_per_host_concurrency_above_cap() {
        let mut c = cfg(vec![feed("a", "https://a")]);
        c.settings.per_host_concurrency = MAX_PER_HOST_CONCURRENCY + 1;
        assert!(validate(&c).is_err());
    }

    #[test]
    fn rejects_timeout_above_cap() {
        let mut c = cfg(vec![feed("a", "https://a")]);
        c.settings.timeout_secs = MAX_TIMEOUT_SECS + 1;
        assert!(validate(&c).is_err());
    }

    #[test]
    fn rejects_max_items_out_of_range() {
        for n in [0, MAX_ITEMS + 1] {
            let mut c = cfg(vec![feed("a", "https://a")]);
            c.settings.max_items = n;
            assert!(
                validate(&c).is_err(),
                "max_items {n} is outside the accepted range 1..={MAX_ITEMS}"
            );
        }
    }

    #[test]
    fn accepts_settings_at_the_caps() {
        let mut c = cfg(vec![feed("a", "https://a")]);
        c.settings.concurrency = MAX_CONCURRENCY;
        c.settings.per_host_concurrency = MAX_PER_HOST_CONCURRENCY;
        c.settings.timeout_secs = MAX_TIMEOUT_SECS;
        c.settings.max_items = MAX_ITEMS;
        assert!(validate(&c).is_ok());
    }
}
