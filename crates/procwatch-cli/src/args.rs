use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "procwatch",
    version,
    about = "Run and supervise Node.js applications",
    after_help = "Quick start:\n  procwatch start server.js\n  procwatch list\n  procwatch logs server -f\n  procwatch stop server\n\nUse 'procwatch <command> --help' for more details."
)]
pub(super) struct Cli {
    /// Print machine-readable JSON
    #[arg(long, global = true)]
    pub json: bool,
    /// Apply the named env_<ENV> overlay from the ecosystem config
    #[arg(long, global = true)]
    pub env: Option<String>,
    #[command(subcommand)]
    pub command: Commands,
    #[arg(long, global = true, hide = true)]
    pub service_env: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub(super) enum Commands {
    /// Create a starter JSON config without overwriting existing files
    Init {
        #[arg(default_value = "ecosystem.config.json")]
        output: PathBuf,
    },
    /// Check the config, entrypoints, loaders and restart policies
    Validate { config: Option<PathBuf> },
    /// Diagnose the runtime, directories, service and optional config
    Doctor { config: Option<PathBuf> },
    /// Start a script or apps from an ecosystem config
    #[command(
        after_help = "Examples:\n  procwatch start server.js\n  procwatch start --wait ecosystem.config.ts --env production"
    )]
    Start {
        /// Script, config or directory (default: current directory)
        target: Option<PathBuf>,
        /// Supervise in the foreground until Ctrl+C
        #[arg(long)]
        wait: bool,
    },
    /// Show managed processes, resource use and uptime
    #[command(visible_alias = "ls")]
    List,
    /// Inspect process details and log paths
    Status {
        /// Show a single app by name or PID (default: all)
        #[arg(value_name = "NAME|PID")]
        name: Option<String>,
    },
    /// Show recent output from managed apps
    Logs {
        /// App name or PID (default: all)
        #[arg(value_name = "NAME|PID")]
        name: Option<String>,
        /// Lines to show per stream, use 0 with -f for new output only
        #[arg(short = 'n', long, default_value_t = 80)]
        lines: usize,
        /// Follow new output until Ctrl+C
        #[arg(short, long)]
        follow: bool,
    },
    /// Stop an app by name or PID, or stop all managed apps
    Stop {
        #[arg(value_name = "NAME|PID|all")]
        name: String,
    },
    /// Restart apps using saved settings or a fresh config
    Restart {
        /// Name, PID, all, script or config (default: current directory)
        target: Option<PathBuf>,
    },
    /// Replace cluster workers or restart forked apps
    Reload {
        /// Name, PID, all, script or config (default: current directory)
        target: Option<PathBuf>,
    },
    /// Set the number of cluster workers
    Scale {
        /// Name, PID, all or config path
        target: PathBuf,
        /// Positive worker count
        #[arg(value_parser = clap::value_parser!(u16).range(1..))]
        instances: u16,
    },
    /// Restart or reload apps when files change
    Watch {
        /// Script, config or directory (default: current directory)
        target: Option<PathBuf>,
        /// Foreground poll interval in milliseconds (minimum 100)
        #[arg(long, default_value_t = 1000)]
        interval_ms: u64,
    },
    /// Open the interactive process and log dashboard
    Tui { config: Option<PathBuf> },
    /// Remove stale process records
    Prune,
    /// Manage the background supervisor for this Procwatch home
    Daemon {
        #[command(subcommand)]
        command: DaemonCommand,
    },
    /// Manage the operating system startup service
    Service {
        #[command(subcommand)]
        command: ServiceCommand,
    },
}

#[derive(Debug, Subcommand)]
pub(super) enum ServiceCommand {
    /// Save a startup definition and runtime environment
    Install { config: Option<PathBuf> },
    /// Start the installed service
    Start,
    /// Stop the service
    Stop,
    /// Remove the service and its metadata
    Uninstall,
    /// Inspect the service and its installation path
    Status,
}

#[derive(Debug, Subcommand)]
pub(super) enum DaemonCommand {
    /// Start the daemon with a config and restore saved apps
    Start { config: Option<PathBuf> },
    /// Stop the daemon and its apps, preserving saved settings
    Stop,
    /// Check daemon PID and IPC readiness
    Status,
    /// Test the daemon connection
    Ping,
    /// List processes through the daemon
    List,
    #[command(hide = true)]
    Run { config: PathBuf },
    #[command(hide = true)]
    ServiceRun { config: PathBuf },
}

impl Cli {
    // Global flags can appear before or after a subcommand.
    pub(super) fn check_output_mode(&self) -> anyhow::Result<()> {
        if self.json {
            match self.command {
                Commands::Logs { follow: true, .. } => anyhow::bail!("--follow requires text output. Remove --json or omit --follow for a snapshot"),
                Commands::Tui { .. } => anyhow::bail!("tui requires an interactive terminal. Use `procwatch list --json` for JSON output"),
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_aliases_and_rejects_ambiguous_options() {
        assert!(matches!(
            Cli::try_parse_from(["procwatch", "ls"]).unwrap().command,
            Commands::List
        ));
        assert!(Cli::try_parse_from(["procwatch", "scale", "worker", "0"]).is_err());
        assert!(Cli::try_parse_from(["procwatch", "--json", "logs", "-f"])
            .unwrap()
            .check_output_mode()
            .is_err());
        assert!(Cli::try_parse_from(["procwatch", "logs", "-f", "--json"])
            .unwrap()
            .check_output_mode()
            .is_err());
        assert!(Cli::try_parse_from(["procwatch", "logs", "-f", "-n", "0"]).is_ok());
    }
}
