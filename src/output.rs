use crate::cli::{FeedsArgs, FeedsSort, ListArgs, ListSort};
use crate::config::Config;
use crate::db::{self, ArticleSort};
use crate::fetch::FetchSummary;
use anyhow::{Result, bail};
use rusqlite::Connection;
use std::borrow::Cow;
use std::path::Path;

/// Max content length (in Unicode scalar values) kept by `show --json --short`.
const SHORT_CONTENT_CHARS: usize = 400;

/// Combined template for single-file `--config <FILE>` init (settings + feeds).
const SINGLE_FILE_TEMPLATE: &str = r#"# rsstock configuration (single file)
# Docs: https://github.com/k16em/rsstock/blob/main/docs/specs/configuration.md

[settings]
concurrency   = 8
per_host_concurrency = 2
per_host_interval_ms = 1000
timeout_secs  = 30
max_items     = 20

# [[feeds]]
# name = "My Feed"
# url  = "https://example.com/feed.xml"
"#;

/// Template for `config.toml` (settings only) in directory init.
const CONFIG_TOML_TEMPLATE: &str = r#"# rsstock settings
# Docs: https://github.com/k16em/rsstock/blob/main/docs/specs/configuration.md

[settings]
concurrency   = 8
per_host_concurrency = 2
per_host_interval_ms = 1000
timeout_secs  = 30
max_items     = 20
"#;

/// Template for a starter feed file (the "feed" file) in directory init.
const FEED_FILE_TEMPLATE: &str = r#"# Feeds in the "feed" file (the file name is the --feed selector).
# Docs: https://github.com/k16em/rsstock/blob/main/docs/specs/configuration.md

# [[feeds]]
# name = "My Feed"
# url  = "https://example.com/feed.xml"
"#;

/// `init`: create the config scaffold and the database. A `--config` path
/// ending in `.toml` is treated as a single combined file; otherwise it is the
/// config directory (gets `config.toml` + a starter `feed.toml`).
pub fn init(config_path: &Path, db_path: &Path) -> Result<()> {
    if config_path.extension().and_then(|e| e.to_str()) == Some("toml") {
        if let Some(parent) = config_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        write_config_if_absent(config_path, SINGLE_FILE_TEMPLATE)?;
    } else {
        std::fs::create_dir_all(config_path)?;
        write_config_if_absent(&config_path.join("config.toml"), CONFIG_TOML_TEMPLATE)?;
        write_config_if_absent(&config_path.join("feed.toml"), FEED_FILE_TEMPLATE)?;
    }

    // Opening the DB creates the file and applies migrations.
    let _conn = db::open(db_path)?;
    println!("database ready: {}", db_path.display());
    Ok(())
}

/// Write a config file unless it already exists; report which happened.
fn write_config_if_absent(path: &Path, content: &str) -> Result<()> {
    if path.exists() {
        println!("config already exists: {}", path.display());
    } else {
        std::fs::write(path, content)?;
        println!("created config: {}", path.display());
    }
    Ok(())
}

/// `fetch` result summary, printed to stdout unless `--quiet`.
pub fn print_fetch_summary(summary: &FetchSummary, quiet: bool) {
    if quiet {
        return;
    }
    let name_width = summary
        .feeds
        .iter()
        .map(|f| f.name.chars().count())
        .max()
        .unwrap_or(0);
    for feed in &summary.feeds {
        match &feed.error {
            Some(msg) => println!(
                "{:<width$} : error - {}",
                feed.name,
                msg,
                width = name_width
            ),
            None => println!(
                "{:<width$} : {} new, {} skipped (ok)",
                feed.name,
                feed.new_count,
                feed.skipped_count,
                width = name_width
            ),
        }
    }
    println!("---");
    println!(
        "{}/{} feeds ok, {} new articles",
        summary.ok_count(),
        summary.feeds.len(),
        summary.total_new
    );
}

/// `list`: print stored articles as plain text. `feed_names` (resolved from
/// `--feed`, a feed-file name) restricts to those feeds; `None` = all feeds.
pub fn list(conn: &Connection, args: &ListArgs, feed_names: Option<&[String]>) -> Result<()> {
    let since = args.since.as_ref().map(|d| format!("{d}T00:00:00Z"));
    // --read / --unread are mutually exclusive (enforced by clap); None = all.
    let read_filter = if args.read {
        Some(true)
    } else if args.unread {
        Some(false)
    } else {
        None
    };
    let sort = match args.sort {
        ListSort::Published => ArticleSort::Published,
        ListSort::Id => ArticleSort::Id,
        ListSort::Fetched => ArticleSort::Fetched,
    };
    // A `list --limit` outside the range is clamped (config never validates it).
    let limit = args.limit.clamp(1, crate::config::MAX_LIST_LIMIT);
    let items = db::list_articles(
        conn,
        feed_names,
        since.as_deref(),
        limit,
        args.reverse,
        read_filter,
        sort,
    )?;
    for item in items {
        print!("{}", format_list_item(&item));
    }
    Ok(())
}

/// Render one `list` row block: the id/date/feed line, the title line, an
/// optional URL line, and a trailing blank line. Feed-provided title/URL are
/// sanitized to one line each (see [`sanitize_line`]).
fn format_list_item(item: &db::ArticleListItem) -> String {
    let (date, approx) = match &item.published_at {
        Some(p) => (date_part(p), ""),
        None => (date_part(&item.fetched_at), "~"),
    };
    let title = item.title.as_deref().unwrap_or("(no title)");
    // `*` flags unread; read rows align with a leading space.
    let mark = if item.read { ' ' } else { '*' };
    let mut out = format!(
        "{mark} [{}] {}{}  {}\n       {}\n",
        item.id,
        approx,
        date,
        item.feed_name,
        sanitize_line(title),
    );
    if let Some(url) = &item.url {
        out.push_str(&format!("       {}\n", sanitize_line(url)));
    }
    out.push('\n');
    out
}

/// `show`: print a single article as plain text, or JSON when `json` is set.
/// `short` truncates the body in JSON output (see [`article_view`]).
pub fn show(conn: &Connection, id: i64, json: bool, short: bool) -> Result<()> {
    let Some(mut article) = db::get_article(conn, id)? else {
        bail!("no article with id {id}");
    };
    // Opening an article marks it read (see cli.md / database.md); reflect the
    // post-show state in the output.
    db::mark_read(conn, id)?;
    article.read = true;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&article_view(&article, short))?
        );
        return Ok(());
    }
    render_article_text(&article);
    Ok(())
}

/// `show unread`: print every unread article's body in publish order, marking
/// each read. JSON mode emits an array; text mode separates articles by a rule.
/// `short` truncates each body in JSON output (see [`article_view`]).
pub fn show_unread(conn: &Connection, json: bool, short: bool) -> Result<()> {
    let mut articles = db::unread_articles(conn)?;
    // Showing an article marks it read (consistent with `show <ID>`).
    for article in &mut articles {
        db::mark_read(conn, article.id)?;
        article.read = true;
    }

    if json {
        let views: Vec<_> = articles.iter().map(|a| article_view(a, short)).collect();
        println!("{}", serde_json::to_string_pretty(&views)?);
        return Ok(());
    }

    if articles.is_empty() {
        eprintln!("note: no unread articles");
        return Ok(());
    }
    for (i, article) in articles.iter().enumerate() {
        if i > 0 {
            println!("\n{}\n", "=".repeat(64));
        }
        render_article_text(article);
    }
    Ok(())
}

/// Drop control characters (C0 / C1 / DEL, including a lone CR) from
/// feed-provided text, keeping newlines and tabs. Guards the terminal against
/// ANSI-escape injection (see cli.md「制御文字のサニタイズ」).
fn sanitize_block(s: &str) -> Cow<'_, str> {
    let keep = |c: char| !c.is_control() || c == '\n' || c == '\t';
    if s.chars().all(keep) {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(s.chars().filter(|&c| keep(c)).collect())
    }
}

/// Like [`sanitize_block`], but also flattens newlines / tabs to a single
/// space so the value stays on one line (`list` rows, `show` header fields).
fn sanitize_line(s: &str) -> Cow<'_, str> {
    if !s.chars().any(char::is_control) {
        return Cow::Borrowed(s);
    }
    Cow::Owned(
        s.chars()
            .filter_map(|c| match c {
                '\n' | '\t' => Some(' '),
                c if c.is_control() => None,
                c => Some(c),
            })
            .collect(),
    )
}

/// Build the plain-text `show` block (header + body, with a summary fallback
/// when the body is missing). Feed-provided fields are sanitized.
fn format_article_text(article: &db::ArticleDetail) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let title = article.title.as_deref().unwrap_or("(no title)");
    let _ = writeln!(out, "Title : {}", sanitize_line(title));
    let _ = writeln!(out, "Feed  : {}", article.feed_name);
    if let Some(url) = &article.url {
        let _ = writeln!(out, "URL   : {}", sanitize_line(url));
    }
    let date = article
        .published_at
        .as_deref()
        .unwrap_or(&article.fetched_at);
    let _ = writeln!(out, "Date  : {date}");
    let _ = writeln!(out);

    match article.content.as_deref() {
        Some(body) if !body.is_empty() => {
            let _ = writeln!(out, "{}", sanitize_block(body));
        }
        // content is NULL/empty: fall back to the feed-provided summary silently.
        _ => {
            if let Some(summary) = article.summary.as_deref() {
                let _ = writeln!(out, "{}", sanitize_block(summary));
            }
        }
    }
    out
}

/// Print one article as the plain-text `show` block.
fn render_article_text(article: &db::ArticleDetail) {
    print!("{}", format_article_text(article));
}

/// Serializable view of an article for `show --json`.
#[derive(serde::Serialize)]
struct ArticleJson<'a> {
    id: i64,
    title: Option<&'a str>,
    feed: &'a str,
    url: Option<&'a str>,
    published_at: Option<&'a str>,
    fetched_at: &'a str,
    read: bool,
    summary: Option<&'a str>,
    content: Option<Cow<'a, str>>,
}

/// Build the serializable JSON view of an article. When `short`, the body is
/// truncated to [`SHORT_CONTENT_CHARS`] characters.
fn article_view(article: &db::ArticleDetail, short: bool) -> ArticleJson<'_> {
    let content = article.content.as_deref().map(|c| {
        if short {
            truncate_chars(c, SHORT_CONTENT_CHARS)
        } else {
            Cow::Borrowed(c)
        }
    });
    ArticleJson {
        id: article.id,
        title: article.title.as_deref(),
        feed: &article.feed_name,
        url: article.url.as_deref(),
        published_at: article.published_at.as_deref(),
        fetched_at: &article.fetched_at,
        read: article.read,
        summary: article.summary.as_deref(),
        content,
    }
}

/// Truncate to the first `max` characters (Unicode scalar values) only when the
/// string is longer; otherwise borrow it unchanged. No ellipsis is added.
fn truncate_chars(s: &str, max: usize) -> Cow<'_, str> {
    if s.chars().count() > max {
        Cow::Owned(s.chars().take(max).collect())
    } else {
        Cow::Borrowed(s)
    }
}

/// A display row for the `feeds` command. `id` / `last_fetched_at` are `None`
/// for feeds that have never been fetched (no DB row yet).
struct FeedRow {
    id: Option<i64>,
    name: String,
    file: String,
    count: i64,
    last_fetched_at: Option<String>,
    status: String,
}

/// `feeds`: print configured feeds and their fetch status.
pub fn feeds(conn: &Connection, config: &Config, args: &FeedsArgs) -> Result<()> {
    let name_width = config
        .feeds
        .iter()
        .map(|f| f.name.chars().count())
        .max()
        .unwrap_or(4)
        .max(4);
    let file_width = config
        .feeds
        .iter()
        .map(|f| f.source.chars().count())
        .max()
        .unwrap_or(4)
        .max(4);

    let mut rows = Vec::with_capacity(config.feeds.len());
    for feed in &config.feeds {
        let stat = db::feed_stat(conn, &feed.name)?;
        rows.push(match stat {
            Some(s) => FeedRow {
                id: Some(s.id),
                name: feed.name.clone(),
                file: feed.source.clone(),
                count: s.article_count,
                last_fetched_at: s.last_fetched_at,
                status: s.last_status.unwrap_or_else(|| "-".to_string()),
            },
            None => FeedRow {
                id: None,
                name: feed.name.clone(),
                file: feed.source.clone(),
                count: 0,
                last_fetched_at: None,
                status: "-".to_string(),
            },
        });
    }
    sort_feed_rows(&mut rows, args.sort, args.reverse);

    println!(
        "{:>4}  {:<name_width$}  {:<file_width$}  {:>8}  {:<20}  STATUS",
        "ID", "NAME", "FILE", "ARTICLES", "LAST_FETCH",
    );
    for row in &rows {
        println!(
            "{:>4}  {:<name_width$}  {:<file_width$}  {:>8}  {:<20}  {}",
            row.id
                .map(|i| i.to_string())
                .unwrap_or_else(|| "-".to_string()),
            row.name,
            row.file,
            row.count,
            row.last_fetched_at.as_deref().unwrap_or("-"),
            row.status,
        );
    }
    Ok(())
}

/// Sort feed rows in place. `None` key keeps the original (configuration) order.
/// Rows missing the key (never fetched) always sort last, regardless of
/// `reverse`, so they stay grouped at the bottom.
fn sort_feed_rows(rows: &mut [FeedRow], sort: Option<FeedsSort>, reverse: bool) {
    let Some(key) = sort else { return };
    rows.sort_by(|a, b| match key {
        FeedsSort::Id => cmp_opt_last(a.id, b.id, reverse),
        FeedsSort::Articles => {
            let o = a.count.cmp(&b.count);
            if reverse { o.reverse() } else { o }
        }
        FeedsSort::Fetched => cmp_opt_last(
            a.last_fetched_at.as_deref(),
            b.last_fetched_at.as_deref(),
            reverse,
        ),
        FeedsSort::File => {
            let o = a.file.cmp(&b.file);
            if reverse { o.reverse() } else { o }
        }
    });
}

/// Compare two optional keys, ordering `None` last in both directions.
fn cmp_opt_last<T: Ord>(a: Option<T>, b: Option<T>, reverse: bool) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (Some(x), Some(y)) => {
            let o = x.cmp(&y);
            if reverse { o.reverse() } else { o }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Take the `YYYY-MM-DD` portion of an RFC3339 timestamp.
fn date_part(ts: &str) -> &str {
    ts.get(0..10).unwrap_or(ts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{ArticleDetail, ArticleListItem};

    fn list_item() -> ArticleListItem {
        ArticleListItem {
            id: 42,
            title: Some("Example title".into()),
            url: Some("https://example.com/p/42".into()),
            published_at: Some("2026-06-25T09:00:00Z".into()),
            fetched_at: "2026-06-26T00:00:00Z".into(),
            feed_name: "My Feed".into(),
            read: false,
        }
    }

    #[test]
    fn format_list_item_renders_unread_row_with_date_and_url() {
        let out = format_list_item(&list_item());
        assert_eq!(
            out,
            "* [42] 2026-06-25  My Feed\n       Example title\n       https://example.com/p/42\n\n"
        );
    }

    #[test]
    fn format_list_item_read_uses_space_marker() {
        let mut item = list_item();
        item.read = true;
        assert!(
            format_list_item(&item).starts_with("  [42]"),
            "read rows align with a leading space instead of *"
        );
    }

    #[test]
    fn format_list_item_falls_back_to_fetched_date_with_tilde() {
        let mut item = list_item();
        item.published_at = None;
        let out = format_list_item(&item);
        assert!(
            out.contains("[42] ~2026-06-26  My Feed"),
            "missing publish date is marked with ~:\n{out}"
        );
    }

    #[test]
    fn format_list_item_omits_url_line_and_defaults_title() {
        let mut item = list_item();
        item.url = None;
        item.title = None;
        let out = format_list_item(&item);
        assert!(
            out.contains("(no title)"),
            "missing title shows a placeholder"
        );
        assert_eq!(
            out.matches('\n').count(),
            3,
            "no URL line: mark line + title line + blank"
        );
    }

    #[test]
    fn format_list_item_sanitizes_control_chars_in_title_and_url() {
        let mut item = list_item();
        item.title = Some("evil\x1b[2Jtitle\nsecond".into());
        item.url = Some("https://example.com/\x1b]0;x\x07p".into());
        let out = format_list_item(&item);
        assert!(!out.contains('\x1b'), "escape bytes are stripped:\n{out}");
        assert!(
            out.contains("evil[2Jtitle second"),
            "title collapses to one line:\n{out}"
        );
    }

    fn sample() -> ArticleDetail {
        ArticleDetail {
            id: 42,
            title: Some("Hello".into()),
            feed_name: "My Feed".into(),
            url: Some("https://example.com/p/1".into()),
            published_at: Some("2026-06-01T00:00:00Z".into()),
            fetched_at: "2026-06-02T00:00:00Z".into(),
            content: Some("body text".into()),
            summary: None,
            read: true,
        }
    }

    fn feed_row(id: Option<i64>, name: &str, last: Option<&str>) -> FeedRow {
        FeedRow {
            id,
            name: name.into(),
            file: String::new(),
            count: 0,
            last_fetched_at: last.map(Into::into),
            status: "ok".into(),
        }
    }

    fn feed_row_count(id: Option<i64>, name: &str, count: i64) -> FeedRow {
        FeedRow {
            id,
            name: name.into(),
            file: String::new(),
            count,
            last_fetched_at: None,
            status: "ok".into(),
        }
    }

    fn feed_row_file(name: &str, file: &str) -> FeedRow {
        FeedRow {
            id: Some(1),
            name: name.into(),
            count: 0,
            last_fetched_at: None,
            status: "ok".into(),
            file: file.into(),
        }
    }

    fn names(rows: &[FeedRow]) -> Vec<&str> {
        rows.iter().map(|r| r.name.as_str()).collect()
    }

    fn files(rows: &[FeedRow]) -> Vec<&str> {
        rows.iter().map(|r| r.file.as_str()).collect()
    }

    #[test]
    fn feed_sort_none_keeps_feed_toml_order() {
        let mut rows = vec![feed_row(Some(2), "B", None), feed_row(Some(1), "A", None)];
        sort_feed_rows(&mut rows, None, false);
        assert_eq!(names(&rows), ["B", "A"]);
    }

    #[test]
    fn feed_sort_by_id_ascending_then_reversed() {
        let mut rows = vec![feed_row(Some(2), "B", None), feed_row(Some(1), "A", None)];
        sort_feed_rows(&mut rows, Some(FeedsSort::Id), false);
        assert_eq!(names(&rows), ["A", "B"]);
        sort_feed_rows(&mut rows, Some(FeedsSort::Id), true);
        assert_eq!(names(&rows), ["B", "A"]);
    }

    #[test]
    fn feed_sort_keeps_unfetched_rows_last_in_both_directions() {
        let mut rows = vec![
            feed_row(None, "never", None),
            feed_row(Some(5), "has", None),
        ];
        sort_feed_rows(&mut rows, Some(FeedsSort::Id), false);
        assert_eq!(names(&rows), ["has", "never"]);
        sort_feed_rows(&mut rows, Some(FeedsSort::Id), true);
        assert_eq!(names(&rows), ["has", "never"]);
    }

    #[test]
    fn feed_sort_by_article_count() {
        let mut rows = vec![
            feed_row_count(Some(1), "mid", 5),
            feed_row_count(Some(2), "low", 1),
            feed_row_count(Some(3), "high", 9),
        ];
        sort_feed_rows(&mut rows, Some(FeedsSort::Articles), false);
        assert_eq!(names(&rows), ["low", "mid", "high"]);
        sort_feed_rows(&mut rows, Some(FeedsSort::Articles), true);
        assert_eq!(names(&rows), ["high", "mid", "low"]);
    }

    #[test]
    fn feed_sort_by_fetched_time() {
        let mut rows = vec![
            feed_row(Some(1), "old", Some("2026-06-01T00:00:00Z")),
            feed_row(Some(2), "new", Some("2026-06-09T00:00:00Z")),
            feed_row(Some(3), "never", None),
        ];
        sort_feed_rows(&mut rows, Some(FeedsSort::Fetched), false);
        assert_eq!(names(&rows), ["old", "new", "never"]);
        sort_feed_rows(&mut rows, Some(FeedsSort::Fetched), true);
        assert_eq!(names(&rows), ["new", "old", "never"]);
    }

    #[test]
    fn feed_sort_by_file_ascending_then_reversed_stable_within_file() {
        let mut rows = vec![
            feed_row_file("n1", "news"),
            feed_row_file("b1", "blog"),
            feed_row_file("n2", "news"),
            feed_row_file("b2", "blog"),
        ];
        sort_feed_rows(&mut rows, Some(FeedsSort::File), false);
        assert_eq!(files(&rows), ["blog", "blog", "news", "news"]);
        // Stable within the same file: original configuration order is kept.
        assert_eq!(names(&rows), ["b1", "b2", "n1", "n2"]);
        sort_feed_rows(&mut rows, Some(FeedsSort::File), true);
        assert_eq!(files(&rows), ["news", "news", "blog", "blog"]);
        assert_eq!(names(&rows), ["n1", "n2", "b1", "b2"]);
    }

    #[test]
    fn sanitize_block_keeps_newline_and_tab_but_drops_other_controls() {
        assert_eq!(
            sanitize_block("line1\nline2\ttabbed"),
            "line1\nline2\ttabbed"
        );
        assert_eq!(sanitize_block("a\x1b[31mred\x1b[0mb"), "a[31mred[0mb");
        assert_eq!(sanitize_block("a\r\nb\rc"), "a\nbc");
        assert_eq!(sanitize_block("a\x00b\x7fc\u{9b}d"), "abcd");
    }

    #[test]
    fn sanitize_block_borrows_clean_input() {
        assert!(matches!(
            sanitize_block("plain text\nwith lines"),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn sanitize_line_flattens_newline_and_tab_to_space() {
        assert_eq!(sanitize_line("a\nb\tc"), "a b c");
        assert_eq!(sanitize_line("t\x1b]0;evil\x07itle"), "t]0;evilitle");
        assert!(matches!(sanitize_line("clean title"), Cow::Borrowed(_)));
    }

    #[test]
    fn format_article_text_sanitizes_feed_controlled_fields() {
        let mut a = sample();
        a.title = Some("Fake\x1b[2Jtitle\nsecond".into());
        a.url = Some("https://example.com/\x1b[8mhidden".into());
        a.content = Some("body\x1b[31m red\nnext line".into());
        let text = format_article_text(&a);
        assert!(
            !text.contains('\x1b'),
            "escape bytes must not reach the terminal:\n{text}"
        );
        assert!(
            text.contains("Title : Fake[2Jtitle second"),
            "title collapses to one line:\n{text}"
        );
        assert!(
            text.contains("body[31m red\nnext line"),
            "body keeps its newlines:\n{text}"
        );
    }

    #[test]
    fn format_article_text_falls_back_to_summary() {
        let mut a = sample();
        a.content = None;
        a.summary = Some("summary\x07 text".into());
        let text = format_article_text(&a);
        assert!(
            text.ends_with("summary text\n"),
            "summary fallback is sanitized:\n{text}"
        );
    }

    #[test]
    fn article_json_serializes_expected_fields() {
        let json = serde_json::to_string_pretty(&article_view(&sample(), false)).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["id"], 42);
        assert_eq!(v["title"], "Hello");
        assert_eq!(v["feed"], "My Feed");
        assert_eq!(v["url"], "https://example.com/p/1");
        assert_eq!(v["published_at"], "2026-06-01T00:00:00Z");
        assert_eq!(v["content"], "body text");
        assert_eq!(v["read"], true);
        assert!(v["summary"].is_null());
    }

    #[test]
    fn truncate_chars_only_cuts_when_over_limit() {
        // Counts Unicode scalar values, not bytes.
        let multibyte = "あ".repeat(500);
        let cut = truncate_chars(&multibyte, 400);
        assert_eq!(cut.chars().count(), 400);

        let short = "あ".repeat(400);
        // Exactly at the limit is left untouched (borrowed, no allocation).
        assert!(matches!(
            truncate_chars(&short, 400),
            std::borrow::Cow::Borrowed(_)
        ));
        assert_eq!(truncate_chars(&short, 400).chars().count(), 400);

        let tiny = "hello";
        assert_eq!(truncate_chars(tiny, 400), "hello");
    }

    #[test]
    fn article_view_short_truncates_content_to_400_chars() {
        let mut a = sample();
        a.content = Some("x".repeat(500));

        // Without --short the body is untouched.
        assert_eq!(
            article_view(&a, false).content.as_deref().unwrap().len(),
            500
        );

        // With --short it is cut to 400 chars; summary is unaffected.
        let short = article_view(&a, true);
        assert_eq!(short.content.as_deref().unwrap().chars().count(), 400);
    }

    #[test]
    fn article_view_short_leaves_short_body_and_missing_body() {
        let mut a = sample();
        a.content = Some("short body".into());
        assert_eq!(
            article_view(&a, true).content.as_deref().unwrap(),
            "short body"
        );

        a.content = None;
        assert!(article_view(&a, true).content.is_none());
    }
}
