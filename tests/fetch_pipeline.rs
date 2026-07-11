//! Integration tests for the fetch pipeline, using a mock HTTP server and a
//! temporary SQLite database. These cover the IO wiring (HTTP -> parse ->
//! dedup -> store) that unit tests intentionally skip.

use rsstock::cli::UpdateArgs;
use rsstock::config::{Config, FeedConfig, Settings};
use rsstock::{db, fetch};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// A minimal RSS 2.0 feed with two items linking to `/a` and `/b`.
fn rss_feed(base: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0"><channel>
<title>Test Feed</title>
<link>{base}</link>
<item><title>First</title><link>{base}/a</link><guid>{base}/a</guid>
<pubDate>Mon, 01 Jun 2026 10:00:00 GMT</pubDate></item>
<item><title>Second</title><link>{base}/b</link><guid>{base}/b</guid>
<pubDate>Tue, 02 Jun 2026 10:00:00 GMT</pubDate></item>
</channel></rss>"#
    )
}

fn config_for(base: &str) -> Config {
    Config {
        settings: Settings {
            concurrency: 4,
            per_host_concurrency: 4,
            per_host_interval_ms: 0,
            timeout_secs: 30,
            max_items: 20,
            user_contact: None,
        },
        feeds: vec![FeedConfig {
            name: "test".into(),
            url: format!("{base}/feed"),
            enabled: true,
            source: "test".into(),
        }],
    }
}

fn default_args() -> UpdateArgs {
    UpdateArgs {
        feed: vec![],
        concurrency: Some(4),
        max_items: None,
    }
}

/// Start a mock server serving the feed. `update` never fetches the article
/// pages the feed links to, so only `/feed` is mounted.
async fn start_server() -> MockServer {
    let server = MockServer::start().await;
    let base = server.uri();
    Mock::given(method("GET"))
        .and(path("/feed"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(rss_feed(&base))
                .insert_header("content-type", "application/rss+xml"),
        )
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn fetch_stores_articles_then_dedups_on_second_run() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("rsstock.db");
    let config = config_for(&server.uri());
    let args = default_args();

    let mut conn = db::open(&db_path).unwrap();

    // First run: both items are new.
    let summary = fetch::update(&mut conn, &config, &args, |_: &str| {})
        .await
        .unwrap();
    assert_eq!(summary.total_new, 2, "both articles should be new");
    assert_eq!(summary.exit_code(), 0);
    assert_eq!(
        db::list_articles(
            &conn,
            None,
            None,
            0,
            false,
            None,
            db::ArticleSort::Published
        )
        .unwrap()
        .len(),
        2
    );

    // Second run: nothing new; both skipped via dedup.
    let summary2 = fetch::update(&mut conn, &config, &args, |_: &str| {})
        .await
        .unwrap();
    assert_eq!(summary2.total_new, 0, "no new articles on re-fetch");
    assert_eq!(summary2.feeds[0].skipped_count, 2);
    assert_eq!(
        db::list_articles(
            &conn,
            None,
            None,
            0,
            false,
            None,
            db::ArticleSort::Published
        )
        .unwrap()
        .len(),
        2,
        "no duplicate rows added"
    );
}

#[tokio::test]
async fn fetch_caps_entries_to_max_items_newest_first() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("rsstock.db");
    let config = config_for(&server.uri());
    // The feed lists "First" (/a) then "Second" (/b); cap to the first one.
    let args = UpdateArgs {
        max_items: Some(1),
        ..default_args()
    };

    let mut conn = db::open(&db_path).unwrap();
    let summary = fetch::update(&mut conn, &config, &args, |_: &str| {})
        .await
        .unwrap();

    assert_eq!(summary.total_new, 1, "only the newest entry is processed");
    let stored = db::list_articles(
        &conn,
        None,
        None,
        0,
        false,
        None,
        db::ArticleSort::Published,
    )
    .unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(
        stored[0].title.as_deref(),
        Some("First"),
        "the leading entry is kept"
    );
}

#[tokio::test]
async fn fetch_marks_new_articles_read_when_db_was_empty() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let mut conn = db::open(&dir.path().join("rsstock.db")).unwrap();
    let config = config_for(&server.uri());

    fetch::update(&mut conn, &config, &default_args(), |_: &str| {})
        .await
        .unwrap();

    let items = db::list_articles(
        &conn,
        None,
        None,
        0,
        false,
        None,
        db::ArticleSort::Published,
    )
    .unwrap();
    assert_eq!(items.len(), 2);
    assert!(
        items.iter().all(|i| i.read),
        "an empty-DB initial fetch stores everything as read"
    );
}

#[tokio::test]
async fn fetch_marks_new_articles_unread_when_db_not_empty() {
    use db::NewArticle;

    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let mut conn = db::open(&dir.path().join("rsstock.db")).unwrap();
    let config = config_for(&server.uri());

    // Seed an unrelated article so the DB is not empty before fetch.
    let seed_feed = db::upsert_feed(&conn, "seed", "https://seed").unwrap();
    db::insert_article(
        &conn,
        &NewArticle {
            feed_id: seed_feed,
            guid: "seed1",
            title: Some("seed"),
            url: None,
            author: None,
            summary: None,
            content: None,
            published_at: None,
            read: true,
        },
    )
    .unwrap();

    fetch::update(&mut conn, &config, &default_args(), |_: &str| {})
        .await
        .unwrap();

    let names = vec!["test".to_string()];
    let items = db::list_articles(
        &conn,
        Some(&names),
        None,
        0,
        false,
        None,
        db::ArticleSort::Published,
    )
    .unwrap();
    assert_eq!(items.len(), 2);
    assert!(
        items.iter().all(|i| !i.read),
        "new articles are unread when the DB already had articles"
    );
}

#[tokio::test]
async fn update_leaves_content_null_when_feed_has_no_body() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("rsstock.db");
    let config = config_for(&server.uri());

    let mut conn = db::open(&db_path).unwrap();
    // The feed carries no embedded <content>, so `update` stores metadata only
    // and leaves the body empty. `update` never fetches article pages.
    fetch::update(&mut conn, &config, &default_args(), |_: &str| {})
        .await
        .unwrap();

    let items = db::list_articles(
        &conn,
        None,
        None,
        0,
        false,
        None,
        db::ArticleSort::Published,
    )
    .unwrap();
    let id = items.first().expect("at least one article").id;
    let detail = db::get_article(&conn, id).unwrap().expect("article exists");
    assert!(detail.content.is_none(), "content column stays null");
}

#[tokio::test]
async fn update_assigns_summary_and_feed_content_to_columns() {
    // The article pages are deliberately not served: `update` must not fetch
    // bodies. One item carries <content:encoded> (-> content column), the other
    // only <description> (-> summary column, content stays null).
    let server = MockServer::start().await;
    let base = server.uri();
    let feed = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:content="http://purl.org/rss/1.0/modules/content/"><channel>
<title>Embedded Feed</title><link>{base}</link>
<item><title>Full</title><link>{base}/full</link><guid>{base}/full</guid>
<description>抜粋テキスト</description>
<content:encoded>&lt;p&gt;feed 同梱の本文 HTML&lt;/p&gt;</content:encoded>
<pubDate>Tue, 02 Jun 2026 10:00:00 GMT</pubDate></item>
<item><title>Excerpt</title><link>{base}/excerpt</link><guid>{base}/excerpt</guid>
<description>説明だけの記事</description>
<pubDate>Mon, 01 Jun 2026 10:00:00 GMT</pubDate></item>
</channel></rss>"#
    );
    Mock::given(method("GET"))
        .and(path("/feed"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(feed)
                .insert_header("content-type", "application/rss+xml"),
        )
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let mut conn = db::open(&dir.path().join("rsstock.db")).unwrap();
    let config = config_for(&base);
    fetch::update(&mut conn, &config, &default_args(), |_: &str| {})
        .await
        .unwrap();

    let by_url = |needle: &str| {
        let items = db::list_articles(
            &conn,
            None,
            None,
            0,
            false,
            None,
            db::ArticleSort::Published,
        )
        .unwrap();
        let id = items
            .into_iter()
            .find(|i| i.url.as_deref().is_some_and(|u| u.ends_with(needle)))
            .expect("article exists")
            .id;
        db::get_article(&conn, id).unwrap().expect("detail exists")
    };

    let full = by_url("/full");
    assert_eq!(
        full.content.as_deref(),
        Some("<p>feed 同梱の本文 HTML</p>"),
        "feed <content> stored as-is in the content column"
    );
    assert_eq!(
        full.summary.as_deref(),
        Some("抜粋テキスト"),
        "description -> summary"
    );

    let excerpt = by_url("/excerpt");
    assert!(excerpt.content.is_none(), "content column stays null");
    assert_eq!(
        excerpt.summary.as_deref(),
        Some("説明だけの記事"),
        "description -> summary"
    );
}

#[tokio::test]
async fn fetch_reports_each_feed_via_callback() {
    use std::sync::{Arc, Mutex};

    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let mut conn = db::open(&dir.path().join("rsstock.db")).unwrap();
    let config = config_with(&server.uri(), &[("My Feed", "/feed")]);

    let reported = Arc::new(Mutex::new(Vec::new()));
    let sink = reported.clone();
    fetch::update(&mut conn, &config, &default_args(), move |name: &str| {
        sink.lock().unwrap().push(name.to_string());
    })
    .await
    .unwrap();

    assert_eq!(*reported.lock().unwrap(), vec!["My Feed".to_string()]);
}

/// A config with feeds built from `(name, path)` pairs.
fn config_with(base: &str, feeds: &[(&str, &str)]) -> Config {
    Config {
        settings: Settings {
            concurrency: 4,
            per_host_concurrency: 4,
            per_host_interval_ms: 0,
            timeout_secs: 30,
            max_items: 20,
            user_contact: None,
        },
        feeds: feeds
            .iter()
            .map(|(name, p)| FeedConfig {
                name: (*name).into(),
                url: format!("{base}{p}"),
                enabled: true,
                source: (*name).into(),
            })
            .collect(),
    }
}

#[tokio::test]
async fn fetch_only_processes_the_named_feed_file() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let mut conn = db::open(&dir.path().join("rsstock.db")).unwrap();

    // Two feeds in different feed files ("blog" and "news"), same endpoint.
    let config = Config {
        settings: Settings {
            concurrency: 4,
            per_host_concurrency: 4,
            per_host_interval_ms: 0,
            timeout_secs: 30,
            max_items: 20,
            user_contact: None,
        },
        feeds: vec![
            FeedConfig {
                name: "blog-feed".into(),
                url: format!("{}/feed", server.uri()),
                enabled: true,
                source: "blog".into(),
            },
            FeedConfig {
                name: "news-feed".into(),
                url: format!("{}/feed", server.uri()),
                enabled: true,
                source: "news".into(),
            },
        ],
    };
    let args = UpdateArgs {
        feed: vec!["blog".to_string()],
        concurrency: Some(4),
        max_items: None,
    };

    let summary = fetch::update(&mut conn, &config, &args, |_: &str| {})
        .await
        .unwrap();
    assert_eq!(
        summary.feeds.len(),
        1,
        "only the named feed file is processed"
    );
    assert_eq!(summary.feeds[0].name, "blog-feed");
    assert_eq!(summary.total_new, 2);
}

#[tokio::test]
async fn one_failing_feed_yields_partial_failure_exit_2() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let mut conn = db::open(&dir.path().join("rsstock.db")).unwrap();
    // "/missing" has no mock -> 404.
    let config = config_with(&server.uri(), &[("ok", "/feed"), ("broken", "/missing")]);

    let summary = fetch::update(&mut conn, &config, &default_args(), |_: &str| {})
        .await
        .unwrap();

    assert_eq!(summary.exit_code(), 2, "partial failure");
    assert_eq!(
        summary.total_new, 2,
        "the healthy feed still stores articles"
    );
    let ok = summary.feeds.iter().find(|f| f.name == "ok").unwrap();
    assert!(ok.error.is_none());
    let broken = summary.feeds.iter().find(|f| f.name == "broken").unwrap();
    assert!(
        broken.error.is_some(),
        "the 404 feed is recorded as an error"
    );
}

#[tokio::test]
async fn all_feeds_failing_yields_exit_3() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let mut conn = db::open(&dir.path().join("rsstock.db")).unwrap();
    let config = config_with(&server.uri(), &[("broken", "/missing")]);

    let summary = fetch::update(&mut conn, &config, &default_args(), |_: &str| {})
        .await
        .unwrap();

    assert_eq!(summary.exit_code(), 3, "all feeds failed");
    assert_eq!(summary.total_new, 0);
    assert!(summary.feeds[0].error.is_some());
}

#[tokio::test]
async fn update_stores_etag_then_sends_conditional_get_and_handles_304() {
    use wiremock::matchers::header;

    // First server returns 200 with an ETag and one item.
    let server1 = MockServer::start().await;
    let feed = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0"><channel><title>F</title><link>{base}</link>
<item><title>A</title><link>{base}/a</link><guid>{base}/a</guid>
<pubDate>Mon, 01 Jun 2026 10:00:00 GMT</pubDate></item>
</channel></rss>"#,
        base = server1.uri()
    );
    Mock::given(method("GET"))
        .and(path("/feed"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(feed)
                .insert_header("content-type", "application/rss+xml")
                .insert_header("etag", "\"v1\""),
        )
        .mount(&server1)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let mut conn = db::open(&dir.path().join("rsstock.db")).unwrap();
    let mut config = config_for(&server1.uri());
    let s1 = fetch::update(&mut conn, &config, &default_args(), |_: &str| {})
        .await
        .unwrap();
    assert_eq!(s1.total_new, 1);
    // The response ETag was stored for next time.
    let (etag, _) = db::feed_validators(&conn, "test").unwrap();
    assert_eq!(
        etag.as_deref(),
        Some("\"v1\""),
        "ETag persisted on the feed"
    );

    // Second server only answers when the request carries the stored ETag, with
    // 304. If our conditional header were missing, no mock matches (404 -> error).
    let server2 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/feed"))
        .and(header("if-none-match", "\"v1\""))
        .respond_with(ResponseTemplate::new(304))
        .mount(&server2)
        .await;

    config.feeds[0].url = format!("{}/feed", server2.uri());
    let s2 = fetch::update(&mut conn, &config, &default_args(), |_: &str| {})
        .await
        .unwrap();
    assert_eq!(s2.total_new, 0, "304 Not Modified -> nothing new");
    assert!(
        s2.feeds[0].error.is_none(),
        "304 is a success, not an error"
    );

    // Nothing was wiped: the single article is still there.
    let items = db::list_articles(
        &conn,
        None,
        None,
        0,
        false,
        None,
        db::ArticleSort::Published,
    )
    .unwrap();
    assert_eq!(items.len(), 1, "304 keeps existing articles");
}
