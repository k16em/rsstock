use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

/// Fetch RSS/Atom feeds and store their articles locally.
#[derive(Parser, Debug)]
#[command(name = "rsstock", version, about)]
pub struct Cli {
    /// Path to the config directory or a single config file (overrides the default).
    #[arg(long, global = true, value_name = "PATH")]
    pub config: Option<PathBuf>,

    /// Path to the SQLite database (overrides the default location).
    #[arg(long, global = true, value_name = "PATH")]
    pub db: Option<PathBuf>,

    /// Increase log verbosity (-v, -vv).
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    pub verbose: u8,

    /// Suppress progress and warnings on stderr (errors are still shown).
    #[arg(short, long, global = true)]
    pub quiet: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Create the config/data directories, starter config files, and the database.
    Init,
    /// Fetch feeds and store new articles.
    Update(UpdateArgs),
    /// Print stored articles as plain text.
    List(ListArgs),
    /// Print a single article's body by id, or use a subcommand (e.g. `unread`).
    Show(ShowArgs),
    /// Show configured feeds and their fetch status.
    Feeds(FeedsArgs),
    /// Manage the rsstock agent skill.
    Skill {
        #[command(subcommand)]
        command: SkillCommand,
    },
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct ShowArgs {
    /// Article id (the number shown in `list`). Omit when using a subcommand.
    pub id: Option<i64>,

    /// Output the article as JSON.
    #[arg(long, short = 'j')]
    pub json: bool,

    /// With --json, truncate the body to 400 characters.
    #[arg(long, requires = "json")]
    pub short: bool,

    #[command(subcommand)]
    pub command: Option<ShowCommand>,
}

#[derive(Subcommand, Debug)]
pub enum ShowCommand {
    /// Print unread articles' bodies in publish order (marks them read).
    Unread(ShowUnreadArgs),
}

#[derive(Args, Debug)]
pub struct ShowUnreadArgs {
    /// Output the articles as a JSON array.
    #[arg(long, short = 'j')]
    pub json: bool,

    /// With --json, truncate each body to 400 characters.
    #[arg(long, requires = "json")]
    pub short: bool,
}

#[derive(Subcommand, Debug)]
pub enum SkillCommand {
    /// Write the skill to ~/.agents/skills/rsstock/SKILL.md.
    Install,
    /// Remove the installed skill from ~/.agents/skills/rsstock/SKILL.md.
    Uninstall,
}

#[derive(Args, Debug)]
pub struct UpdateArgs {
    /// Only fetch feeds from this feed file (file name; repeatable).
    #[arg(long, value_name = "NAME")]
    pub feed: Vec<String>,

    /// Override the configured concurrency (max simultaneous requests).
    #[arg(long, value_name = "N")]
    pub concurrency: Option<usize>,

    /// Override the per-feed entry cap (newest first; clamped to 1..=50).
    #[arg(long, value_name = "N")]
    pub max_items: Option<usize>,
}

#[derive(Args, Debug)]
pub struct ListArgs {
    /// Only list articles from this feed file (file name).
    #[arg(long, value_name = "NAME")]
    pub feed: Option<String>,

    /// Maximum number of articles (clamped to 1..=1000).
    #[arg(long, default_value_t = 20)]
    pub limit: usize,

    /// Only list articles published on/after this date (YYYY-MM-DD).
    #[arg(long, value_name = "DATE")]
    pub since: Option<String>,

    /// Only list unread articles.
    #[arg(long)]
    pub unread: bool,

    /// Only list read articles.
    #[arg(long, conflicts_with = "unread")]
    pub read: bool,

    /// Sort key (default: publish date).
    #[arg(long, value_enum, default_value_t = ListSort::Published)]
    pub sort: ListSort,

    /// Reverse the sort order (oldest/smallest first).
    #[arg(long)]
    pub reverse: bool,
}

/// Sort key for `list`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ListSort {
    /// Publish date (falls back to fetch time when missing).
    Published,
    /// Article id.
    Id,
    /// Fetch time (when the article was stored).
    Fetched,
}

#[derive(Args, Debug)]
pub struct FeedsArgs {
    /// Sort key (default: configuration order).
    #[arg(long, value_enum)]
    pub sort: Option<FeedsSort>,

    /// Reverse the sort order.
    #[arg(long)]
    pub reverse: bool,
}

/// Sort key for `feeds`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum FeedsSort {
    /// Feed id.
    Id,
    /// Number of stored articles.
    Articles,
    /// Last fetch time.
    Fetched,
    /// Config file name (stem).
    File,
}
