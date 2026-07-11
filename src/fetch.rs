use crate::cli::UpdateArgs;
use crate::config::Config;
use crate::{db, feedmap};
use anyhow::{Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use futures::stream::{self, StreamExt};
use reqwest::Client;
use rusqlite::Connection;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Message recorded for a request skipped because its host was circuit-broken
/// after a prior `429` this run (fetching.md).
const SKIPPED_AFTER_429: &str = "skipped: host returned 429 earlier this run";

/// Hard cap on a single feed response body (decompressed) to guard against
/// runaway downloads and gzip/brotli decompression bombs (client-side OOM).
/// Feed XML is text and rarely large, so this is a safety net rather than a
/// tuning knob (fetching.md「礼儀・安全面」).
const MAX_FEED_BYTES: usize = 64 * 1024 * 1024;

/// Append `chunk` to `buf`, failing if that would push the total past `cap`.
/// Used to bound a streamed response body without buffering an oversized one.
fn push_capped(buf: &mut Vec<u8>, chunk: &[u8], cap: usize) -> Result<(), String> {
    if buf.len() + chunk.len() > cap {
        return Err(format!("feed response exceeds size limit of {cap} bytes"));
    }
    buf.extend_from_slice(chunk);
    Ok(())
}

/// Per-host request throttle: caps simultaneous requests to one host and
/// spaces consecutive requests by a minimum interval, to avoid hammering a
/// single site (and tripping `429 Too Many Requests`). Shared across the whole
/// run so feed fetches to the same host cooperate (fetching.md).
#[derive(Clone)]
struct HostThrottle {
    gates: Arc<Mutex<HashMap<String, Arc<HostGate>>>>,
    concurrency: usize,
    interval: Duration,
}

/// State for one host: a concurrency semaphore, the last request's start, and a
/// circuit-breaker flag set once the host returns `429` (fetching.md).
struct HostGate {
    sem: Arc<Semaphore>,
    last: tokio::sync::Mutex<Option<Instant>>,
    tripped: AtomicBool,
}

/// Decision returned by `HostThrottle::acquire`.
enum Gate {
    /// Proceed with the request. Hold the permit (if any) for its duration; a
    /// host with no parseable authority is not throttled and yields `None`.
    Go(Option<OwnedSemaphorePermit>),
    /// The host was circuit-broken by an earlier `429`; skip without requesting.
    Blocked,
}

impl HostThrottle {
    fn new(concurrency: usize, interval: Duration) -> Self {
        HostThrottle {
            gates: Arc::new(Mutex::new(HashMap::new())),
            concurrency: concurrency.max(1),
            interval,
        }
    }

    fn gate_for(&self, host: &str) -> Arc<HostGate> {
        let mut gates = self.gates.lock().unwrap();
        gates
            .entry(host.to_string())
            .or_insert_with(|| {
                Arc::new(HostGate {
                    sem: Arc::new(Semaphore::new(self.concurrency)),
                    last: tokio::sync::Mutex::new(None),
                    tripped: AtomicBool::new(false),
                })
            })
            .clone()
    }

    /// Wait until a request to `url`'s host may proceed, returning a permit to
    /// hold for the request's duration. URLs with no parseable host are not
    /// throttled (`Go(None)`). A host circuit-broken by an earlier `429` yields
    /// `Blocked` so the caller skips the request (fetching.md).
    async fn acquire(&self, url: &str) -> Gate {
        let Some(host) = feedmap::host_of(url) else {
            return Gate::Go(None);
        };
        let gate = self.gate_for(&host);
        if gate.tripped.load(Ordering::Acquire) {
            return Gate::Blocked;
        }
        let Ok(permit) = gate.sem.clone().acquire_owned().await else {
            return Gate::Go(None);
        };
        // Acquiring the permit may have blocked; re-check in case the host was
        // tripped while we waited, so queued requests bail out too.
        if gate.tripped.load(Ordering::Acquire) {
            return Gate::Blocked;
        }
        if !self.interval.is_zero() {
            // Hold the per-host lock across the sleep so request *starts* to one
            // host are serialized at least `interval` apart.
            let mut last = gate.last.lock().await;
            if let Some(prev) = *last {
                let elapsed = prev.elapsed();
                if elapsed < self.interval {
                    tokio::time::sleep(self.interval - elapsed).await;
                }
            }
            *last = Some(Instant::now());
        }
        Gate::Go(Some(permit))
    }

    /// Circuit-break `url`'s host: every later `acquire` for it returns
    /// `Blocked` for the rest of the run. Called when a request gets `429`.
    /// URLs with no parseable host are ignored.
    fn trip(&self, url: &str) {
        if let Some(host) = feedmap::host_of(url) {
            self.gate_for(&host).tripped.store(true, Ordering::Release);
        }
    }
}

/// Outcome for a single feed after a fetch run.
pub struct FeedSummary {
    pub name: String,
    pub new_count: usize,
    pub skipped_count: usize,
    /// `None` means success; `Some(msg)` means the feed failed.
    pub error: Option<String>,
}

/// Aggregate result of a `fetch` run.
pub struct FetchSummary {
    pub feeds: Vec<FeedSummary>,
    pub total_new: usize,
}

impl FetchSummary {
    pub fn ok_count(&self) -> usize {
        self.feeds.iter().filter(|f| f.error.is_none()).count()
    }

    /// Exit code per the CLI spec: 0 all ok, 2 partial failure, 3 all failed.
    pub fn exit_code(&self) -> u8 {
        feedmap::compute_exit_code(self.feeds.len(), self.ok_count())
    }
}

/// A parsed feed document.
struct ParsedFeed {
    title: Option<String>,
    entries: Vec<ParsedEntry>,
}

/// A single entry extracted from a feed.
struct ParsedEntry {
    guid: String,
    title: Option<String>,
    url: Option<String>,
    author: Option<String>,
    /// Feed-provided summary/excerpt (RSS `<description>` / Atom `<summary>`).
    summary: Option<String>,
    /// Feed-provided full content (RSS `<content:encoded>` / Atom `<content>`).
    content: Option<String>,
    published_at: Option<String>,
}

/// Per-feed working state during the run.
struct FeedState {
    feed_id: i64,
    name: String,
    title: Option<String>,
    error: Option<String>,
    new_count: usize,
    skipped_count: usize,
    /// Conditional-GET validators to persist (kept as-is on 304 / error).
    etag: Option<String>,
    last_modified: Option<String>,
}

/// Outcome of fetching one feed with conditional GET.
enum FeedFetch {
    /// Server returned `304 Not Modified`: nothing changed, skip parsing.
    NotModified,
    /// Server returned the feed; carries the fresh validators from its headers.
    Parsed {
        feed: ParsedFeed,
        etag: Option<String>,
        last_modified: Option<String>,
    },
}

/// A new article awaiting insertion.
struct Pending {
    feed_idx: usize,
    entry: ParsedEntry,
    content: Option<String>,
}

/// Build the shared HTTP client from settings (TLS, gzip/br, redirects).
fn build_client(config: &Config) -> Result<Client> {
    Client::builder()
        .user_agent(config.settings.effective_user_agent())
        .timeout(Duration::from_secs(config.settings.timeout_secs))
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()
        .context("failed to build HTTP client")
}

/// Run the feed update: fetch feeds (parallel) -> dedup (DB) -> assign columns
/// (summary/content from the feed) -> insert (single writer). Does not fetch
/// article bodies over the network; that is `fetch_one` (fetching.md).
pub async fn update<F>(
    conn: &mut Connection,
    config: &Config,
    args: &UpdateArgs,
    on_feed_start: F,
) -> Result<FetchSummary>
where
    F: Fn(&str) + Send + Sync,
{
    let concurrency = args
        .concurrency
        .unwrap_or(config.settings.concurrency)
        .max(1);
    let max_items = feedmap::effective_max_items(args.max_items, config.settings.max_items);
    let throttle = HostThrottle::new(
        config.settings.per_host_concurrency,
        Duration::from_millis(config.settings.per_host_interval_ms),
    );
    let client = build_client(config)?;

    // Select target feeds (enabled, and from a feed file named by --feed if given).
    let targets: Vec<&crate::config::FeedConfig> = config
        .feeds
        .iter()
        .filter(|f| f.enabled)
        .filter(|f| args.feed.is_empty() || args.feed.iter().any(|n| n == &f.source))
        .collect();

    // Load each feed's stored conditional-GET validators (etag, last_modified)
    // before fetching, to send `If-None-Match` / `If-Modified-Since`.
    let validators: Vec<(Option<String>, Option<String>)> = targets
        .iter()
        .map(|f| db::feed_validators(conn, &f.name))
        .collect::<Result<_>>()?;

    // Phase A: fetch + parse all feeds concurrently, reporting each as it starts.
    let on_feed_start = &on_feed_start;
    let fetched: Vec<(usize, Result<FeedFetch, String>)> = stream::iter(targets.iter().enumerate())
        .map(|(i, feed)| {
            let client = &client;
            let throttle = &throttle;
            let (etag, last_modified) = &validators[i];
            async move {
                on_feed_start(&feed.name);
                let fetch = fetch_and_parse(
                    client,
                    throttle,
                    &feed.url,
                    etag.as_deref(),
                    last_modified.as_deref(),
                )
                .await;
                (i, fetch)
            }
        })
        .buffer_unordered(concurrency)
        .collect()
        .await;

    // Phase B: dedup against the DB and decide what's new (single-threaded).
    let mut states: Vec<FeedState> = Vec::with_capacity(targets.len());
    let mut pendings: Vec<Pending> = Vec::new();

    // Restore feed order (buffer_unordered yields out of order).
    let mut fetched = fetched;
    fetched.sort_by_key(|(i, _)| *i);

    for (i, result) in fetched {
        let feed = targets[i];
        let feed_id = db::upsert_feed(conn, &feed.name, &feed.url)?;
        // Validators previously stored; preserved as-is on 304 or error.
        let (prev_etag, prev_last_modified) = validators[i].clone();
        let idx = states.len();
        match result {
            Err(msg) => {
                states.push(FeedState {
                    feed_id,
                    name: feed.name.clone(),
                    title: None,
                    error: Some(msg),
                    new_count: 0,
                    skipped_count: 0,
                    etag: prev_etag,
                    last_modified: prev_last_modified,
                });
            }
            Ok(FeedFetch::NotModified) => {
                // Unchanged since last fetch: no entries, keep stored validators.
                states.push(FeedState {
                    feed_id,
                    name: feed.name.clone(),
                    title: None,
                    error: None,
                    new_count: 0,
                    skipped_count: 0,
                    etag: prev_etag,
                    last_modified: prev_last_modified,
                });
            }
            Ok(FeedFetch::Parsed {
                feed: parsed,
                etag,
                last_modified,
            }) => {
                let existing = db::existing_guids(conn, feed_id)?;
                let mut seen_in_batch = std::collections::HashSet::new();
                let mut skipped = 0;
                // Cap to the newest `max_items` entries before dedup so one long
                // feed can't flood the DB with a backlog at once (fetching.md).
                let mut entries = parsed.entries;
                if let Some(n) = max_items {
                    entries.truncate(n);
                }
                for mut entry in entries {
                    if existing.contains(&entry.guid) || !seen_in_batch.insert(entry.guid.clone()) {
                        skipped += 1;
                        continue;
                    }
                    // Store the feed-embedded `content` as-is (rule: そのまま).
                    // `update` never fetches article pages; content comes only
                    // from the feed itself (fetching.md).
                    let content = entry.content.take();
                    pendings.push(Pending {
                        feed_idx: idx,
                        content,
                        entry,
                    });
                }
                states.push(FeedState {
                    feed_id,
                    name: feed.name.clone(),
                    title: parsed.title,
                    error: None,
                    new_count: 0,
                    skipped_count: skipped,
                    etag,
                    last_modified,
                });
            }
        }
    }

    // The initial fetch of an empty DB marks everything read so the first
    // backlog import doesn't surface as a flood of unread items. Decide once,
    // before inserting, so the run's own inserts don't flip the result.
    let read_on_insert = db::count_articles(conn)? == 0;

    // Phase D: insert everything in a single transaction (single writer).
    let tx = conn.transaction()?;
    for p in &pendings {
        let inserted = db::insert_article(
            &tx,
            &db::NewArticle {
                feed_id: states[p.feed_idx].feed_id,
                guid: &p.entry.guid,
                title: p.entry.title.as_deref(),
                url: p.entry.url.as_deref(),
                author: p.entry.author.as_deref(),
                summary: p.entry.summary.as_deref(),
                content: p.content.as_deref(),
                published_at: p.entry.published_at.as_deref(),
                read: read_on_insert,
            },
        )?;
        if inserted {
            states[p.feed_idx].new_count += 1;
        }
    }
    for s in &states {
        let (status, err) = match &s.error {
            Some(msg) => ("error", Some(msg.as_str())),
            None => ("ok", None),
        };
        db::update_feed_meta(
            &tx,
            s.feed_id,
            s.title.as_deref(),
            status,
            err,
            s.etag.as_deref(),
            s.last_modified.as_deref(),
        )?;
    }
    tx.commit()?;

    let total_new = states.iter().map(|s| s.new_count).sum();
    let feeds = states
        .into_iter()
        .map(|s| FeedSummary {
            name: s.name,
            new_count: s.new_count,
            skipped_count: s.skipped_count,
            error: s.error,
        })
        .collect();
    Ok(FetchSummary { feeds, total_new })
}

/// Conditionally GET a feed URL and parse it as RSS/Atom.
///
/// Sends `If-None-Match` / `If-Modified-Since` from the stored validators. A
/// `304 Not Modified` short-circuits to [`FeedFetch::NotModified`]; a `200`
/// returns the parsed feed plus the response's fresh `ETag` / `Last-Modified`.
async fn fetch_and_parse(
    client: &Client,
    throttle: &HostThrottle,
    url: &str,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> Result<FeedFetch, String> {
    use reqwest::header::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED};

    let (bytes, new_etag, new_last_modified) = {
        let _permit = match throttle.acquire(url).await {
            Gate::Blocked => return Err(SKIPPED_AFTER_429.to_string()),
            Gate::Go(permit) => permit,
        };
        let mut req = client.get(url);
        if let Some(e) = etag {
            req = req.header(IF_NONE_MATCH, e);
        }
        if let Some(lm) = last_modified {
            req = req.header(IF_MODIFIED_SINCE, lm);
        }
        let resp = req.send().await.map_err(|e| e.to_string())?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(FeedFetch::NotModified);
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            throttle.trip(url);
            return Err(status.to_string());
        }
        let header = |name: reqwest::header::HeaderName| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let new_etag = header(ETAG);
        let new_last_modified = header(LAST_MODIFIED);
        let resp = resp.error_for_status().map_err(|e| e.to_string())?;
        let bytes = read_capped(resp, MAX_FEED_BYTES).await?;
        (bytes, new_etag, new_last_modified)
    };
    let feed = feed_rs::parser::parse(&bytes[..]).map_err(|e| e.to_string())?;
    Ok(FeedFetch::Parsed {
        feed: map_feed(feed),
        etag: new_etag,
        last_modified: new_last_modified,
    })
}

/// Read a response body into memory, rejecting it once it exceeds `cap` bytes.
///
/// Uses the `Content-Length` header for an early bail, then streams the body in
/// chunks so an oversized (or decompression-bombed) response is stopped without
/// buffering the whole thing.
async fn read_capped(mut resp: reqwest::Response, cap: usize) -> Result<Vec<u8>, String> {
    if let Some(len) = resp.content_length()
        && len > cap as u64
    {
        return Err(format!("feed response exceeds size limit of {cap} bytes"));
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        push_capped(&mut buf, &chunk, cap)?;
    }
    Ok(buf)
}

/// Convert a `feed_rs::model::Feed` into our internal representation.
fn map_feed(feed: feed_rs::model::Feed) -> ParsedFeed {
    let title = feed.title.map(|t| t.content);
    let entries = feed.entries.into_iter().map(map_entry).collect();
    ParsedFeed { title, entries }
}

fn map_entry(entry: feed_rs::model::Entry) -> ParsedEntry {
    let links: Vec<feedmap::EntryLink> = entry
        .links
        .iter()
        .map(|l| feedmap::EntryLink {
            href: l.href.clone(),
            rel: l.rel.clone(),
        })
        .collect();
    let url = feedmap::pick_url(&links);

    let published_at = entry.published.or(entry.updated).map(fmt_dt);
    let title = entry.title.map(|t| t.content);
    let guid = feedmap::derive_guid(
        &entry.id,
        url.as_deref(),
        title.as_deref(),
        published_at.as_deref(),
    );

    // Keep summary and content distinct: summary = description/summary,
    // content = the feed's full content element (fetching.md「列の割り当て」).
    let summary = entry.summary.map(|t| t.content);
    let content = entry.content.and_then(|c| c.body);
    let author = entry.authors.into_iter().next().map(|p| p.name);

    ParsedEntry {
        guid,
        title,
        url,
        author,
        summary,
        content,
        published_at,
    }
}

fn fmt_dt(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_capped_accumulates_within_the_cap() {
        let mut buf = Vec::new();
        assert!(push_capped(&mut buf, b"hello", 10).is_ok());
        assert!(push_capped(&mut buf, b"world", 10).is_ok());
        assert_eq!(buf, b"helloworld");
    }

    #[test]
    fn push_capped_rejects_when_exceeding_the_cap() {
        let mut buf = Vec::new();
        assert!(
            push_capped(&mut buf, b"hello", 3).is_err(),
            "single chunk over cap"
        );

        let mut buf = b"hel".to_vec();
        let err = push_capped(&mut buf, b"lo", 4).unwrap_err();
        assert!(
            err.contains("size limit"),
            "reports the size-limit error: {err}"
        );
        assert_eq!(
            buf, b"hel",
            "buffer is left untouched when a chunk is rejected"
        );
    }

    #[test]
    fn push_capped_allows_reaching_the_cap_exactly() {
        let mut buf = Vec::new();
        assert!(
            push_capped(&mut buf, b"abcd", 4).is_ok(),
            "exactly at the cap is fine"
        );
    }

    #[tokio::test]
    async fn tripping_a_host_blocks_only_that_host() {
        let throttle = HostThrottle::new(2, Duration::ZERO);
        // Before tripping, requests to the host proceed.
        assert!(matches!(
            throttle.acquire("https://zenn.dev/feed").await,
            Gate::Go(_)
        ));
        // A 429 on any URL of the host trips the whole host...
        throttle.trip("https://zenn.dev/topics/rust/feed");
        // ...so later requests to it (any path) are skipped.
        assert!(matches!(
            throttle.acquire("https://zenn.dev/u/x/articles/y").await,
            Gate::Blocked
        ));
        // A different host is unaffected.
        assert!(matches!(
            throttle.acquire("https://example.com/feed").await,
            Gate::Go(_)
        ));
    }

    #[tokio::test]
    async fn unparseable_url_is_never_throttled_or_blocked() {
        let throttle = HostThrottle::new(2, Duration::ZERO);
        assert!(matches!(
            throttle.acquire("not a url").await,
            Gate::Go(None)
        ));
        // Tripping a host-less URL is a no-op.
        throttle.trip("not a url");
        assert!(matches!(
            throttle.acquire("not a url").await,
            Gate::Go(None)
        ));
    }
}
