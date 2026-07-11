//! Pure logic for mapping feed entries: URL selection, dedup-guid derivation,
//! and fetch exit-code computation. Kept free of IO so it can be unit-tested.

/// A link on a feed entry (a minimal, testable view of `feed_rs`'s `Link`).
#[derive(Debug, Clone)]
pub struct EntryLink {
    pub href: String,
    pub rel: Option<String>,
}

/// Choose the canonical article URL from an entry's links.
///
/// Prefers a link with `rel="alternate"`, otherwise the first link.
/// Returns `None` when there are no links.
pub fn pick_url(links: &[EntryLink]) -> Option<String> {
    links
        .iter()
        .find(|l| l.rel.as_deref() == Some("alternate"))
        .or_else(|| links.first())
        .map(|l| l.href.clone())
}

/// Derive the dedup key (`guid`) for an entry.
///
/// Precedence: the feed entry id, else the article url, else
/// `"{title}|{published}"` (with empty strings for missing parts).
pub fn derive_guid(
    id: &str,
    url: Option<&str>,
    title: Option<&str>,
    published: Option<&str>,
) -> String {
    if !id.is_empty() {
        id.to_string()
    } else if let Some(u) = url {
        u.to_string()
    } else {
        format!("{}|{}", title.unwrap_or(""), published.unwrap_or(""))
    }
}

/// Extract the host (authority, lowercased, without port) from an absolute
/// http(s) URL. Used to key the per-host request throttle. Returns `None` when
/// the URL has no parseable host.
pub fn host_of(url: &str) -> Option<String> {
    reqwest::Url::parse(url)
        .ok()?
        .host_str()
        .map(|h| h.to_ascii_lowercase())
}

/// Resolve the effective per-feed entry cap for a fetch run.
///
/// A CLI `--max-items` value overrides `settings.max_items`. The result is
/// always a positive cap, clamped to `1..=MAX_ITEMS`: the config file value is
/// validated to that range at load time, and an out-of-range CLI override is
/// clamped here (config never reaches [`crate::config::validate`]).
pub fn effective_max_items(cli_override: Option<usize>, settings_max: usize) -> usize {
    cli_override
        .unwrap_or(settings_max)
        .clamp(1, crate::config::MAX_ITEMS)
}

/// Compute the `fetch` exit code from feed counts.
///
/// `0` when all feeds succeeded (or none were processed), `3` when every
/// feed failed, `2` for a partial failure.
pub fn compute_exit_code(total: usize, ok: usize) -> u8 {
    if total == 0 || ok == total {
        0
    } else if ok == 0 {
        3
    } else {
        2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(href: &str, rel: Option<&str>) -> EntryLink {
        EntryLink {
            href: href.to_string(),
            rel: rel.map(str::to_string),
        }
    }

    #[test]
    fn pick_url_returns_none_when_no_links() {
        assert_eq!(pick_url(&[]), None);
    }

    #[test]
    fn pick_url_prefers_alternate() {
        let links = vec![
            link("https://example.com/self", Some("self")),
            link("https://example.com/post", Some("alternate")),
        ];
        assert_eq!(
            pick_url(&links),
            Some("https://example.com/post".to_string())
        );
    }

    #[test]
    fn pick_url_falls_back_to_first_when_no_alternate() {
        let links = vec![
            link("https://example.com/a", None),
            link("https://example.com/b", None),
        ];
        assert_eq!(pick_url(&links), Some("https://example.com/a".to_string()));
    }

    #[test]
    fn derive_guid_prefers_id() {
        let guid = derive_guid(
            "urn:uuid:1",
            Some("https://a"),
            Some("T"),
            Some("2026-01-01T00:00:00Z"),
        );
        assert_eq!(guid, "urn:uuid:1");
    }

    #[test]
    fn derive_guid_falls_back_to_url_when_id_empty() {
        let guid = derive_guid(
            "",
            Some("https://a"),
            Some("T"),
            Some("2026-01-01T00:00:00Z"),
        );
        assert_eq!(guid, "https://a");
    }

    #[test]
    fn derive_guid_falls_back_to_title_and_date() {
        let guid = derive_guid("", None, Some("Hello"), Some("2026-01-01T00:00:00Z"));
        assert_eq!(guid, "Hello|2026-01-01T00:00:00Z");
    }

    #[test]
    fn derive_guid_handles_all_missing() {
        assert_eq!(derive_guid("", None, None, None), "|");
    }

    #[test]
    fn exit_code_zero_when_no_feeds() {
        assert_eq!(compute_exit_code(0, 0), 0);
    }

    #[test]
    fn exit_code_zero_when_all_ok() {
        assert_eq!(compute_exit_code(3, 3), 0);
    }

    #[test]
    fn exit_code_three_when_all_failed() {
        assert_eq!(compute_exit_code(3, 0), 3);
    }

    #[test]
    fn exit_code_two_on_partial_failure() {
        assert_eq!(compute_exit_code(3, 1), 2);
        assert_eq!(compute_exit_code(3, 2), 2);
    }

    #[test]
    fn max_items_uses_settings_when_no_override() {
        assert_eq!(effective_max_items(None, 50), 50);
    }

    #[test]
    fn max_items_cli_override_wins() {
        assert_eq!(effective_max_items(Some(10), 50), 10);
    }

    #[test]
    fn max_items_clamps_out_of_range_override() {
        assert_eq!(effective_max_items(Some(0), 50), 1, "0 clamps up to 1");
        assert_eq!(
            effective_max_items(Some(crate::config::MAX_ITEMS + 1), 50),
            crate::config::MAX_ITEMS,
            "an over-cap override clamps down to the cap"
        );
    }

    #[test]
    fn host_of_extracts_authority() {
        assert_eq!(
            host_of("https://example.com/feed.xml"),
            Some("example.com".into())
        );
        assert_eq!(
            host_of("http://news.example.org/a/b"),
            Some("news.example.org".into())
        );
    }

    #[test]
    fn host_of_ignores_port_and_lowercases() {
        assert_eq!(
            host_of("https://Example.COM:8443/x"),
            Some("example.com".into())
        );
    }

    #[test]
    fn host_of_returns_none_for_unparseable() {
        assert_eq!(host_of("not a url"), None);
        assert_eq!(host_of("/relative/path"), None);
    }
}
