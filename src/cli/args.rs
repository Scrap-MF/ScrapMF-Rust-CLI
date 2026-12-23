use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(
    name = "scrapmf",
    version,
    about = "Safe, interactive archiver for social media galleries",
    long_about = "scrapmf orchestrates gallery-dl (and optional plugins) to archive social media galleries.\n\
                  Run without a subcommand to open the interactive TUI.",
    arg_required_else_help = false,
    styles = clap::builder::styling::Styles::styled(),
    help_template = "╭─ {name} {version} ─╮\n│ {about} │\n╰───────────────────╯\n\n{usage-heading} {usage}\n\n{all-args}{after-help}",
    after_help = "Examples:\n  scrapmf scrape https://www.instagram.com/user/ --dry-run\n  scrapmf scrape https://www.tiktok.com/@user -o ~/scrapmf --cookies-from-browser brave\n  scrapmf doctor\n  scrapmf plugins list"
)]
pub struct Cli {
    /// Increase verbosity (-v, -vv)
    #[arg(long, short = 'v', global = true, action = clap::ArgAction::Count)]
    pub verbose: u8,

    /// Emit JSON for scrape or doctor, including failures
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Scrape a URL using the configured backend
    #[command(
        after_help = "Examples:\n  scrapmf scrape https://www.instagram.com/user/ --dry-run\n  scrapmf scrape https://www.tiktok.com/@user -o ~/scrapmf --cookies-from-browser brave\n  scrapmf scrape URL --no-archive"
    )]
    Scrape {
        /// URL to scrape
        url: String,

        /// Output directory (overrides site/global output)
        #[arg(long, short = 'o', value_name = "PATH")]
        output: Option<PathBuf>,

        /// Preset from presets/ (forces a site config)
        #[arg(long, value_name = "NAME")]
        preset: Option<String>,

        /// Cookies file (Netscape cookies.txt)
        #[arg(long, value_name = "FILE")]
        cookies: Option<PathBuf>,

        /// Cookies from browser (e.g. firefox, brave, chrome)
        #[arg(long, value_name = "BROWSER")]
        cookies_from_browser: Option<String>,

        /// Do not download, only print what would be done
        #[arg(long)]
        dry_run: bool,

        /// Disable the download archive (dedup) for this run
        #[arg(long)]
        no_archive: bool,

        /// Threads only: download profile picture instead of posts
        #[arg(long)]
        profile_pic_only: bool,
    },

    /// Manage configuration
    Config {
        #[command(subcommand)]
        command: Option<ConfigCommands>,
    },

    /// Check backends and system
    Doctor,

    /// List available sites and their backends
    Sites {
        #[command(subcommand)]
        command: Option<SiteCommands>,
    },

    /// Manage cookie profiles
    Profiles {
        #[command(subcommand)]
        command: Option<ProfileCommands>,
    },

    /// Inspect or manually resume sessions paused after site restrictions
    Safety {
        #[command(subcommand)]
        command: SafetyCommands,
    },

    /// Schedule and manage recurring downloads
    Watch {
        #[command(subcommand)]
        command: WatchCommands,
    },

    /// Manage plugins (threads, tiktok, termux-scan)
    Plugins {
        #[command(subcommand)]
        command: Option<PluginCommands>,
    },

    /// Install the bundled pinned gallery-dl backend
    ///
    /// Hidden from `--help`: offered automatically on first interactive run.
    #[command(hide = true)]
    Setup {
        /// Skip the confirmation prompt
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum SiteCommands {
    /// List registered sites
    List,
}

#[derive(Subcommand, Debug)]
pub enum ProfileCommands {
    /// List stored cookie profiles
    List,
}

#[derive(Subcommand, Debug)]
pub enum WatchCommands {
    /// Register task:NAME, profile:NAME or custom:NAME
    Add {
        name: String,
        source: String,
        /// Seconds from completion to next start
        #[arg(long, default_value_t = 3600, value_parser = clap::value_parser!(u32).range(60..))]
        every: u32,
        /// Profile content labels, comma separated (default: All)
        #[arg(long, value_delimiter = ',')]
        kinds: Vec<String>,
        /// Desktop notification on completion
        #[arg(long)]
        notify: bool,
    },
    List,
    Pause {
        name: String,
    },
    Resume {
        name: String,
    },
    Remove {
        name: String,
    },
    History {
        name: Option<String>,
        /// Show earlier records from removed monitors or pre-ID databases
        #[arg(long)]
        archived: bool,
    },
    /// Run the scheduler in the foreground
    Run {
        /// Process only monitors currently due, then exit
        #[arg(long)]
        once: bool,
    },
    /// Print a systemd user service for this executable
    Unit,
    /// Manage scrapmf-watch.service in the current user's systemd
    Service {
        action: WatchService,
    },
    /// Update a monitor without losing its history or paused state
    Edit {
        name: String,
        #[arg(long)]
        source: Option<String>,
        #[arg(long, value_parser = clap::value_parser!(u32).range(60..))]
        every: Option<u32>,
        #[arg(long, value_delimiter = ',')]
        kinds: Option<Vec<String>>,
        #[arg(long, action=clap::ArgAction::Set)]
        notify: Option<bool>,
    },
    /// Delete completed history older than this many days
    Prune {
        #[arg(long, value_parser=clap::value_parser!(u32).range(1..))]
        days: u32,
    },
}

#[derive(clap::ValueEnum, Clone, Copy, Debug)]
pub enum WatchService {
    Install,
    Enable,
    Disable,
    Start,
    Stop,
    Restart,
    Status,
    Uninstall,
}

#[derive(Subcommand, Debug)]
pub enum SafetyCommands {
    /// List paused sessions without exposing cookies or browser paths
    List,
    /// Resume a session after resolving the restriction on the site
    Resume {
        /// Session ID shown by `scrapmf safety list`
        id: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum PluginCommands {
    /// List plugins and their state
    List,
    /// Enable (install) a plugin: threads | tiktok
    Enable {
        /// Plugin id
        id: String,
    },
    /// Disable a plugin (keeps files)
    Disable {
        /// Plugin id
        id: String,
    },
    /// Remove a plugin completely
    Remove {
        /// Plugin id
        id: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum ConfigCommands {
    /// List current configuration
    List,
    /// Print config file path
    Path,
    /// Edit config file with $EDITOR
    Edit,
}
