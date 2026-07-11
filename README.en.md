# rsstock

[日本語](./README.md)

`rsstock` is a command-line tool that fetches RSS/Atom feeds into a local SQLite
database. Stored articles are printed as plain text, so the output can be piped
into other tools.

## Usage

```sh
# 1. Create the config file and database
rsstock init

# 2. Add feeds to a feed file in ~/.config/rsstock/ (see below)

# 3. Fetch feeds and store articles
rsstock update

# 4. List articles
rsstock list

# 5. Read an article's body by id
rsstock show 1
```

## Commands

| Command | Description |
|---|---|
| `rsstock init` | Create the config dir (`config.toml` + a `feed.toml` template) and the database |
| `rsstock update` | Fetch feeds and store new articles |
| `rsstock list` | Print stored articles as plain text |
| `rsstock show <ID>` | Print the body of the article with the given id |
| `rsstock feeds` | Show configured feeds and their fetch status |
| `rsstock skill install` | Write the skill to `~/.agents/skills/rsstock/SKILL.md` |
| `rsstock skill uninstall` | Remove that skill file |

See `rsstock <command> --help` for each command's options.

## Configuration

Edit the `~/.config/rsstock/` directory by hand (`rsstock` only reads it).
Settings `[settings]` live in `config.toml`; feeds live in any other `*.toml`
(**feed files**). The file name is the `--feed` selector (e.g. `blog.toml` →
`--feed blog`).

```toml
# config.toml — settings
[settings]
concurrency          = 8     # overall max simultaneous requests (default 8)
per_host_concurrency = 2     # max simultaneous requests to one host (default/floor 2)
per_host_interval_ms = 1000  # min interval between requests to one host, ms (default 1000, floor 250)
timeout_secs         = 30    # per-request timeout in seconds (default 30)
max_items            = 20    # max entries processed per feed (default 20, 0 = unlimited)
# user_contact       = "you@example.com"  # optional; fills the UA contact field (rest is fixed)
```

`per_host_concurrency`, `per_host_interval_ms`, and `max_items` are polite-crawler
settings that limit load on feed hosts. See `docs/specs/configuration.md` for details.

```toml
# blog.toml — a feed file (targeted by --feed blog)
[[feeds]]
name = "My Feed"
url  = "https://example.com/feed.xml"

[[feeds]]
name    = "Another Feed"
url     = "https://example.org/atom.xml"
enabled = true          # optional; false skips this feed
```

`name` must be unique across all feed files, and `url` must be `http` or `https`.

## File locations

- Config: `~/.config/rsstock/` (honors `$XDG_CONFIG_HOME`)
- Database: `~/.local/share/rsstock/rsstock.db` (honors `$XDG_DATA_HOME`)

## Security notes

Stored and displayed article text (title, body, summary, URL) is **untrusted
data from third-party feeds**. Text output strips control characters that could
tamper with the terminal, but the content itself must not be trusted. When
piping the output into an AI agent, keep the trust boundary in mind: article
bodies may contain injected instructions (prompt injection).

Note that `rsstock` does not consult `robots.txt` (it only fetches feeds you
have explicitly configured).

## Development

Development tools (Semgrep / pre-commit) are managed with
[mise](https://mise.jdx.dev/).

```sh
mise install                       # install the tools from mise.toml
pre-commit install                 # set up the static-analysis commit hook
cargo test                         # run tests
cargo clippy --all-targets         # lint (kept warning-free)
cargo fmt --check                  # formatting check (kept diff-free)
```
