use anyhow::{Context, Result};
use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, params};
use rusqlite_migration::{M, Migrations};
use std::collections::HashSet;
use std::path::Path;
use std::sync::LazyLock;

static MIGRATIONS: LazyLock<Migrations<'static>> = LazyLock::new(|| {
    Migrations::new(vec![
        M::up(
            r#"
        CREATE TABLE feeds (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            name            TEXT NOT NULL UNIQUE,
            url             TEXT NOT NULL,
            title           TEXT,
            created_at      TEXT NOT NULL,
            last_fetched_at TEXT,
            last_status     TEXT,
            last_error      TEXT
        );

        CREATE TABLE articles (
            id             INTEGER PRIMARY KEY AUTOINCREMENT,
            feed_id        INTEGER NOT NULL REFERENCES feeds(id) ON DELETE CASCADE,
            guid           TEXT NOT NULL,
            title          TEXT,
            url            TEXT,
            author         TEXT,
            summary        TEXT,
            content        TEXT,
            published_at   TEXT,
            fetched_at     TEXT NOT NULL
        );

        CREATE UNIQUE INDEX idx_articles_dedup ON articles(feed_id, guid);
        CREATE INDEX idx_articles_published ON articles(published_at);
        CREATE INDEX idx_articles_feed ON articles(feed_id);
        "#,
        ),
        // Read/unread tracking. Existing rows default to unread.
        M::up("ALTER TABLE articles ADD COLUMN read INTEGER NOT NULL DEFAULT 0;"),
        // Conditional-GET validators for feeds (ETag / Last-Modified).
        M::up("ALTER TABLE feeds ADD COLUMN etag TEXT;"),
        M::up("ALTER TABLE feeds ADD COLUMN last_modified TEXT;"),
    ])
});

/// The current UTC time as an RFC3339 string (e.g. `2026-06-25T12:34:56Z`).
pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Open the database, apply PRAGMAs, and run migrations to the latest version.
pub fn open(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create data dir: {}", parent.display()))?;
    }
    let mut conn = Connection::open(path)
        .with_context(|| format!("failed to open database: {}", path.display()))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5000)?;
    MIGRATIONS
        .to_latest(&mut conn)
        .context("failed to run database migrations")?;
    Ok(conn)
}

/// Insert or update a feed row keyed by its (unique) name; returns its id.
pub fn upsert_feed(conn: &Connection, name: &str, url: &str) -> Result<i64> {
    conn.execute(
        "INSERT INTO feeds(name, url, created_at) VALUES(?1, ?2, ?3)
         ON CONFLICT(name) DO UPDATE SET url = excluded.url",
        params![name, url, now_rfc3339()],
    )?;
    let id = conn.query_row("SELECT id FROM feeds WHERE name = ?1", [name], |r| r.get(0))?;
    Ok(id)
}

/// Total number of stored articles across all feeds.
pub fn count_articles(conn: &Connection) -> Result<i64> {
    let n = conn.query_row("SELECT COUNT(*) FROM articles", [], |r| r.get(0))?;
    Ok(n)
}

/// Mark an article as read. No-op if the id doesn't exist.
pub fn mark_read(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("UPDATE articles SET read = 1 WHERE id = ?1", [id])?;
    Ok(())
}

/// The set of article guids already stored for a feed (for dedup).
pub fn existing_guids(conn: &Connection, feed_id: i64) -> Result<HashSet<String>> {
    let mut stmt = conn.prepare("SELECT guid FROM articles WHERE feed_id = ?1")?;
    let rows = stmt.query_map([feed_id], |r| r.get::<_, String>(0))?;
    let mut set = HashSet::new();
    for guid in rows {
        set.insert(guid?);
    }
    Ok(set)
}

/// The stored conditional-GET validators `(etag, last_modified)` for a feed by
/// name, or `(None, None)` when the feed has no row yet (fetching.md).
pub fn feed_validators(conn: &Connection, name: &str) -> Result<(Option<String>, Option<String>)> {
    match conn.query_row(
        "SELECT etag, last_modified FROM feeds WHERE name = ?1",
        [name],
        |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
            ))
        },
    ) {
        Ok(v) => Ok(v),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok((None, None)),
        Err(e) => Err(e.into()),
    }
}

/// Update a feed's fetch-status metadata, including conditional-GET validators.
pub fn update_feed_meta(
    conn: &Connection,
    feed_id: i64,
    title: Option<&str>,
    status: &str,
    error: Option<&str>,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE feeds
            SET title = COALESCE(?2, title),
                last_fetched_at = ?3,
                last_status = ?4,
                last_error = ?5,
                etag = ?6,
                last_modified = ?7
          WHERE id = ?1",
        params![
            feed_id,
            title,
            now_rfc3339(),
            status,
            error,
            etag,
            last_modified
        ],
    )?;
    Ok(())
}

/// A row to be inserted into `articles`.
pub struct NewArticle<'a> {
    pub feed_id: i64,
    pub guid: &'a str,
    pub title: Option<&'a str>,
    pub url: Option<&'a str>,
    pub author: Option<&'a str>,
    pub summary: Option<&'a str>,
    pub content: Option<&'a str>,
    pub published_at: Option<&'a str>,
    /// Initial read state (true = already read; see fetching.md).
    pub read: bool,
}

/// Insert an article, ignoring duplicates. Returns true if a row was inserted.
pub fn insert_article(conn: &Connection, a: &NewArticle) -> Result<bool> {
    let n = conn.execute(
        "INSERT OR IGNORE INTO articles
            (feed_id, guid, title, url, author, summary, content, published_at, fetched_at, read)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            a.feed_id,
            a.guid,
            a.title,
            a.url,
            a.author,
            a.summary,
            a.content,
            a.published_at,
            now_rfc3339(),
            a.read as i64,
        ],
    )?;
    Ok(n > 0)
}

/// Sort key for `list_articles`.
#[derive(Clone, Copy)]
pub enum ArticleSort {
    /// Publish date, falling back to fetch time when missing.
    Published,
    /// Article id.
    Id,
    /// Fetch time.
    Fetched,
}

impl ArticleSort {
    /// The ORDER BY expression for this key (column names are constants, never
    /// user input, so they're safe to interpolate).
    fn order_expr(self) -> &'static str {
        match self {
            ArticleSort::Published => "COALESCE(a.published_at, a.fetched_at)",
            ArticleSort::Id => "a.id",
            ArticleSort::Fetched => "a.fetched_at",
        }
    }
}

/// A summary row for the `list` command.
pub struct ArticleListItem {
    pub id: i64,
    pub title: Option<String>,
    pub url: Option<String>,
    pub published_at: Option<String>,
    pub fetched_at: String,
    pub feed_name: String,
    pub read: bool,
}

/// Query articles for `list`, newest first by default.
///
/// `feed_names` filters to articles whose feed name is in the given set
/// (`None` = all feeds; an empty slice matches nothing). `read` filters by read
/// state: `None` = all, `Some(true)` = read only, `Some(false)` = unread only.
pub fn list_articles(
    conn: &Connection,
    feed_names: Option<&[String]>,
    since: Option<&str>,
    limit: usize,
    reverse: bool,
    read: Option<bool>,
    sort: ArticleSort,
) -> Result<Vec<ArticleListItem>> {
    let order = if reverse { "ASC" } else { "DESC" };
    let sort_expr = sort.order_expr();
    // LIMIT -1 means "no limit" in SQLite. The user-facing `list --limit` is
    // clamped to a positive cap before it reaches here (see `output::list`);
    // `0` remains an internal "all rows" convenience for other callers/tests.
    let sql_limit: i64 = if limit == 0 { -1 } else { limit as i64 };
    let read_filter: Option<i64> = read.map(|b| b as i64);
    // Pass the name set as a JSON array and match via json_each (None = all).
    let feed_json: Option<String> =
        feed_names.map(|names| serde_json::to_string(names).expect("feed names serialize to JSON"));
    let sql = format!(
        "SELECT a.id, a.title, a.url, a.published_at, a.fetched_at, f.name, a.read
           FROM articles a JOIN feeds f ON a.feed_id = f.id
          WHERE (?1 IS NULL OR f.name IN (SELECT value FROM json_each(?1)))
            AND (?2 IS NULL OR COALESCE(a.published_at, a.fetched_at) >= ?2)
            AND (?4 IS NULL OR a.read = ?4)
          ORDER BY {sort_expr} {order}, a.id {order}
          LIMIT ?3"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![feed_json, since, sql_limit, read_filter], |r| {
        Ok(ArticleListItem {
            id: r.get(0)?,
            title: r.get(1)?,
            url: r.get(2)?,
            published_at: r.get(3)?,
            fetched_at: r.get(4)?,
            feed_name: r.get(5)?,
            read: r.get::<_, i64>(6)? != 0,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// A full article for the `show` command.
pub struct ArticleDetail {
    pub id: i64,
    pub title: Option<String>,
    pub feed_name: String,
    pub url: Option<String>,
    pub published_at: Option<String>,
    pub fetched_at: String,
    pub content: Option<String>,
    pub summary: Option<String>,
    pub read: bool,
}

/// Column list and row mapper shared by `get_article` / `unread_articles`.
const ARTICLE_DETAIL_COLS: &str = "a.id, a.title, f.name, a.url, a.published_at, a.fetched_at,
                a.content, a.summary, a.read";

fn map_article_detail(r: &rusqlite::Row) -> rusqlite::Result<ArticleDetail> {
    Ok(ArticleDetail {
        id: r.get(0)?,
        title: r.get(1)?,
        feed_name: r.get(2)?,
        url: r.get(3)?,
        published_at: r.get(4)?,
        fetched_at: r.get(5)?,
        content: r.get(6)?,
        summary: r.get(7)?,
        read: r.get::<_, i64>(8)? != 0,
    })
}

/// Fetch a single article by id, or `None` if it doesn't exist.
pub fn get_article(conn: &Connection, id: i64) -> Result<Option<ArticleDetail>> {
    let sql = format!(
        "SELECT {ARTICLE_DETAIL_COLS}
           FROM articles a JOIN feeds f ON a.feed_id = f.id
          WHERE a.id = ?1"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query_map([id], map_article_detail)?;
    match rows.next() {
        Some(row) => Ok(Some(row?)),
        None => Ok(None),
    }
}

/// All unread articles in publish order (oldest first; NULL publish date falls
/// back to fetch time), for `show unread`.
pub fn unread_articles(conn: &Connection) -> Result<Vec<ArticleDetail>> {
    let sql = format!(
        "SELECT {ARTICLE_DETAIL_COLS}
           FROM articles a JOIN feeds f ON a.feed_id = f.id
          WHERE a.read = 0
          ORDER BY COALESCE(a.published_at, a.fetched_at) ASC, a.id ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], map_article_detail)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Per-feed status info for the `feeds` command.
pub struct FeedStat {
    pub id: i64,
    pub article_count: i64,
    pub last_fetched_at: Option<String>,
    pub last_status: Option<String>,
}

/// Look up DB-side stats for a feed by name; `None` if never fetched.
pub fn feed_stat(conn: &Connection, name: &str) -> Result<Option<FeedStat>> {
    let mut stmt = conn.prepare(
        "SELECT f.id,
                (SELECT COUNT(*) FROM articles WHERE feed_id = f.id),
                f.last_fetched_at, f.last_status
           FROM feeds f WHERE f.name = ?1",
    )?;
    let mut rows = stmt.query_map([name], |r| {
        Ok(FeedStat {
            id: r.get(0)?,
            article_count: r.get(1)?,
            last_fetched_at: r.get(2)?,
            last_status: r.get(3)?,
        })
    })?;
    match rows.next() {
        Some(row) => Ok(Some(row?)),
        None => Ok(None),
    }
}
