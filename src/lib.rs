pub mod cli;
pub mod config;
pub mod db;
pub mod feedmap;
pub mod fetch;
pub mod output;
pub mod paths;
pub mod skill;

use anyhow::Result;
use cli::{Cli, Command, ShowCommand, SkillCommand};

/// Run a parsed CLI invocation, returning the process exit code.
pub async fn run(cli: Cli) -> Result<u8> {
    let config_path = paths::config_path(cli.config.as_deref())?;
    let db_path = paths::db_path(cli.db.as_deref())?;

    match cli.command {
        Command::Init => {
            output::init(&config_path, &db_path)?;
            Ok(0)
        }
        Command::Update(args) => {
            let config = config::load(&config_path)?;
            for file in &args.feed {
                if !config.has_feed_file(file) {
                    anyhow::bail!(
                        "no feed file named {file:?} (available: {})",
                        config.feed_files().join(", ")
                    );
                }
            }
            let mut conn = db::open(&db_path)?;
            let quiet = cli.quiet;
            let summary = fetch::update(&mut conn, &config, &args, |name: &str| {
                if !quiet {
                    // Progress to stderr so it never pollutes piped stdout.
                    eprintln!("updating: {name}");
                }
            })
            .await?;
            output::print_fetch_summary(&summary, cli.quiet);
            Ok(summary.exit_code())
        }
        Command::List(args) => {
            let conn = db::open(&db_path)?;
            // Resolve --feed (a feed-file name) to its feed names via the config.
            // Only load the config when filtering, so plain `list` needs no config.
            let feed_names: Option<Vec<String>> = match args.feed.as_deref() {
                Some(file) => {
                    let config = config::load(&config_path)?;
                    if !config.has_feed_file(file) {
                        anyhow::bail!(
                            "no feed file named {file:?} (available: {})",
                            config.feed_files().join(", ")
                        );
                    }
                    Some(config.feed_names_in_file(file))
                }
                None => None,
            };
            output::list(&conn, &args, feed_names.as_deref())?;
            Ok(0)
        }
        Command::Show(args) => {
            let conn = db::open(&db_path)?;
            match args.command {
                Some(ShowCommand::Unread(u)) => output::show_unread(&conn, u.json, u.short)?,
                None => {
                    let Some(id) = args.id else {
                        anyhow::bail!("specify an article id or a subcommand (e.g. `show unread`)");
                    };
                    output::show(&conn, id, args.json, args.short)?;
                }
            }
            Ok(0)
        }
        Command::Feeds(args) => {
            let config = config::load(&config_path)?;
            let conn = db::open(&db_path)?;
            output::feeds(&conn, &config, &args)?;
            Ok(0)
        }
        Command::Skill { command } => {
            let dest = paths::skill_path()?;
            match command {
                SkillCommand::Install => {
                    skill::install(&dest)?;
                    println!("installed skill: {}", dest.display());
                }
                SkillCommand::Uninstall => {
                    if skill::uninstall(&dest)? {
                        println!("removed skill: {}", dest.display());
                    } else {
                        println!("skill not installed: {}", dest.display());
                    }
                }
            }
            Ok(0)
        }
    }
}

/// Configure tracing: warnings by default, more with `-v`, quiet with `--quiet`.
/// `RUST_LOG` overrides the verbosity flags when set.
pub fn init_tracing(verbose: u8, quiet: bool) {
    use tracing_subscriber::{EnvFilter, fmt};

    let level = if quiet {
        "error"
    } else {
        match verbose {
            0 => "warn",
            1 => "info",
            _ => "debug",
        }
    };
    // Only surface our own crate's logs by default; third-party crates
    // (e.g. the HTML parser) emit noisy warnings we don't want on stderr.
    // RUST_LOG still overrides everything when set.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(format!("error,rsstock={level}")));
    fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(filter)
        .with_target(false)
        .init();
}
