//! Integration tests for the DB query layer (`list_articles`, `feed_stat`,
//! dedup on insert) against a real temporary SQLite database.

use rsstock::db::{self, NewArticle};
use rusqlite::Connection;

fn open() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let conn = db::open(&dir.path().join("rsstock.db")).unwrap();
    (dir, conn)
}

fn insert(
    conn: &Connection,
    feed_id: i64,
    guid: &str,
    title: &str,
    published: Option<&str>,
) -> bool {
    db::insert_article(
        conn,
        &NewArticle {
            feed_id,
            guid,
            title: Some(title),
            url: Some("https://example.com/x"),
            author: None,
            summary: None,
            content: None,
            published_at: published,
            read: false,
        },
    )
    .unwrap()
}

/// Seed two feeds (A: 2 articles, B: 1 article) with explicit publish dates.
fn seed(conn: &Connection) -> (i64, i64) {
    let a = db::upsert_feed(conn, "A", "https://a").unwrap();
    let b = db::upsert_feed(conn, "B", "https://b").unwrap();
    insert(conn, a, "a1", "A one", Some("2026-06-01T00:00:00Z"));
    insert(conn, a, "a2", "A two", Some("2026-06-03T00:00:00Z"));
    insert(conn, b, "b1", "B one", Some("2026-06-02T00:00:00Z"));
    (a, b)
}

fn titles(items: &[db::ArticleListItem]) -> Vec<String> {
    items.iter().map(|i| i.title.clone().unwrap()).collect()
}

#[test]
fn lists_all_newest_first() {
    let (_dir, conn) = open();
    seed(&conn);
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
    assert_eq!(titles(&items), ["A two", "B one", "A one"]);
}

#[test]
fn reverse_lists_oldest_first() {
    let (_dir, conn) = open();
    seed(&conn);
    let items =
        db::list_articles(&conn, None, None, 0, true, None, db::ArticleSort::Published).unwrap();
    assert_eq!(titles(&items), ["A one", "B one", "A two"]);
}

#[test]
fn filters_by_feed_names() {
    let (_dir, conn) = open();
    seed(&conn);

    let a = vec!["A".to_string()];
    let only_a = db::list_articles(
        &conn,
        Some(&a),
        None,
        0,
        false,
        None,
        db::ArticleSort::Published,
    )
    .unwrap();
    assert_eq!(titles(&only_a), ["A two", "A one"]);

    let both = vec!["A".to_string(), "B".to_string()];
    let all = db::list_articles(
        &conn,
        Some(&both),
        None,
        0,
        false,
        None,
        db::ArticleSort::Published,
    )
    .unwrap();
    assert_eq!(all.len(), 3, "multiple feed names are unioned");

    // An empty set matches nothing; an unknown name yields no rows.
    let empty: Vec<String> = vec![];
    assert!(
        db::list_articles(
            &conn,
            Some(&empty),
            None,
            0,
            false,
            None,
            db::ArticleSort::Published
        )
        .unwrap()
        .is_empty()
    );
    let missing = vec!["nope".to_string()];
    assert!(
        db::list_articles(
            &conn,
            Some(&missing),
            None,
            0,
            false,
            None,
            db::ArticleSort::Published
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn filters_since_date_inclusive() {
    let (_dir, conn) = open();
    seed(&conn);
    let items = db::list_articles(
        &conn,
        None,
        Some("2026-06-02T00:00:00Z"),
        0,
        false,
        None,
        db::ArticleSort::Published,
    )
    .unwrap();
    assert_eq!(titles(&items), ["A two", "B one"]);
}

#[test]
fn respects_limit() {
    let (_dir, conn) = open();
    seed(&conn);
    let items = db::list_articles(
        &conn,
        None,
        None,
        1,
        false,
        None,
        db::ArticleSort::Published,
    )
    .unwrap();
    assert_eq!(titles(&items), ["A two"]);
}

#[test]
fn sorts_by_id() {
    let (_dir, conn) = open();
    seed(&conn); // insertion order -> ids: 1=A one, 2=A two, 3=B one
    let desc = db::list_articles(&conn, None, None, 0, false, None, db::ArticleSort::Id).unwrap();
    assert_eq!(titles(&desc), ["B one", "A two", "A one"]);
    let asc = db::list_articles(&conn, None, None, 0, true, None, db::ArticleSort::Id).unwrap();
    assert_eq!(titles(&asc), ["A one", "A two", "B one"]);
}

#[test]
fn sorts_by_fetched_time() {
    let (_dir, conn) = open();
    let a = db::upsert_feed(&conn, "A", "https://a").unwrap();
    insert(&conn, a, "x1", "first stored", Some("2026-06-03T00:00:00Z"));
    insert(
        &conn,
        a,
        "x2",
        "second stored",
        Some("2026-06-01T00:00:00Z"),
    );
    // Force distinct fetch times, decoupled from publish dates and insert timing.
    conn.execute(
        "UPDATE articles SET fetched_at = '2026-06-10T00:00:00Z' WHERE guid = 'x1'",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE articles SET fetched_at = '2026-06-11T00:00:00Z' WHERE guid = 'x2'",
        [],
    )
    .unwrap();
    // Sorting by fetch time (newest first) differs from publish-date order.
    let by_fetched =
        db::list_articles(&conn, None, None, 0, false, None, db::ArticleSort::Fetched).unwrap();
    assert_eq!(titles(&by_fetched), ["second stored", "first stored"]);
}

#[test]
fn feed_stat_counts_articles() {
    let (_dir, conn) = open();
    seed(&conn);
    let stat = db::feed_stat(&conn, "A").unwrap().expect("feed A exists");
    assert_eq!(stat.article_count, 2);
    // never fetched -> no metadata yet
    assert!(stat.last_fetched_at.is_none());
}

#[test]
fn feed_stat_is_none_for_unknown_feed() {
    let (_dir, conn) = open();
    seed(&conn);
    assert!(db::feed_stat(&conn, "missing").unwrap().is_none());
}

#[test]
fn mark_read_sets_flag_and_unread_filter_excludes_it() {
    let (_dir, conn) = open();
    let a = db::upsert_feed(&conn, "A", "https://a").unwrap();
    insert(&conn, a, "a1", "unread one", None);

    let id = db::list_articles(
        &conn,
        None,
        None,
        0,
        false,
        None,
        db::ArticleSort::Published,
    )
    .unwrap()[0]
        .id;

    // Inserted unread: visible under --unread, flagged read=false.
    let unread = db::list_articles(
        &conn,
        None,
        None,
        0,
        false,
        Some(false),
        db::ArticleSort::Published,
    )
    .unwrap();
    assert_eq!(unread.len(), 1);
    assert!(!unread[0].read);

    db::mark_read(&conn, id).unwrap();

    // Now excluded by --unread and reported as read.
    assert!(
        db::list_articles(
            &conn,
            None,
            None,
            0,
            false,
            Some(false),
            db::ArticleSort::Published
        )
        .unwrap()
        .is_empty(),
        "a read article is excluded by --unread"
    );
    let all = db::list_articles(
        &conn,
        None,
        None,
        0,
        false,
        None,
        db::ArticleSort::Published,
    )
    .unwrap();
    assert!(all[0].read, "article is flagged read after mark_read");

    let detail = db::get_article(&conn, id).unwrap().unwrap();
    assert!(detail.read);
}

#[test]
fn read_filter_selects_only_read_articles() {
    let (_dir, conn) = open();
    let a = db::upsert_feed(&conn, "A", "https://a").unwrap();
    insert(&conn, a, "u1", "stays unread", Some("2026-06-01T00:00:00Z"));
    insert(&conn, a, "r1", "gets read", Some("2026-06-02T00:00:00Z"));

    let read_id = db::list_articles(
        &conn,
        None,
        None,
        0,
        false,
        None,
        db::ArticleSort::Published,
    )
    .unwrap()
    .iter()
    .find(|i| i.title.as_deref() == Some("gets read"))
    .unwrap()
    .id;
    db::mark_read(&conn, read_id).unwrap();

    // Some(true) -> only the read one; Some(false) -> only the unread one.
    let read_only = db::list_articles(
        &conn,
        None,
        None,
        0,
        false,
        Some(true),
        db::ArticleSort::Published,
    )
    .unwrap();
    assert_eq!(titles(&read_only), ["gets read"]);
    assert!(read_only[0].read);

    let unread_only = db::list_articles(
        &conn,
        None,
        None,
        0,
        false,
        Some(false),
        db::ArticleSort::Published,
    )
    .unwrap();
    assert_eq!(titles(&unread_only), ["stays unread"]);
}

#[test]
fn unread_articles_are_returned_in_publish_order_excluding_read() {
    let (_dir, conn) = open();
    let a = db::upsert_feed(&conn, "A", "https://a").unwrap();
    insert(
        &conn,
        a,
        "u_new",
        "newer unread",
        Some("2026-06-05T00:00:00Z"),
    );
    insert(
        &conn,
        a,
        "u_old",
        "older unread",
        Some("2026-06-01T00:00:00Z"),
    );
    insert(&conn, a, "r1", "read one", Some("2026-06-03T00:00:00Z"));

    // Mark "read one" as read so it is excluded.
    let read_id = db::list_articles(
        &conn,
        None,
        None,
        0,
        false,
        None,
        db::ArticleSort::Published,
    )
    .unwrap()
    .iter()
    .find(|i| i.title.as_deref() == Some("read one"))
    .unwrap()
    .id;
    db::mark_read(&conn, read_id).unwrap();

    let unread = db::unread_articles(&conn).unwrap();
    let titles: Vec<_> = unread.iter().map(|d| d.title.clone().unwrap()).collect();
    // Publish ascending (oldest first), read article excluded.
    assert_eq!(titles, ["older unread", "newer unread"]);
    assert!(
        unread.iter().all(|d| !d.read),
        "only unread rows are returned"
    );
    assert!(unread.iter().all(|d| d.id > 0), "each row carries its id");
}

#[test]
fn insert_stores_read_flag() {
    let (_dir, conn) = open();
    let a = db::upsert_feed(&conn, "A", "https://a").unwrap();
    db::insert_article(
        &conn,
        &NewArticle {
            feed_id: a,
            guid: "read1",
            title: Some("already read"),
            url: None,
            author: None,
            summary: None,
            content: None,
            published_at: None,
            read: true,
        },
    )
    .unwrap();
    let item = &db::list_articles(
        &conn,
        None,
        None,
        0,
        false,
        None,
        db::ArticleSort::Published,
    )
    .unwrap()[0];
    assert!(item.read, "inserting with read=true stores it");
}

#[test]
fn insert_is_idempotent_per_guid() {
    let (_dir, conn) = open();
    let a = db::upsert_feed(&conn, "A", "https://a").unwrap();
    assert!(
        insert(&conn, a, "same", "first", None),
        "first insert adds a row"
    );
    assert!(
        !insert(&conn, a, "same", "again", None),
        "duplicate guid is ignored"
    );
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
    assert_eq!(items.len(), 1);
}
