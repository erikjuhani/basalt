use clap::Parser;
use std::path::PathBuf;

use crate::{debug_log::LogLevel, version};

const VERSION_INFO: version::VersionInfo = version::VersionInfo::from_env();

#[derive(Parser)]
#[command(name = "basalt", version = VERSION_INFO.to_string())]
pub struct Cli {
    /// Open a single markdown file instead of a vault. The file is created if it does not exist
    #[arg(value_name = "FILE")]
    pub path: Option<PathBuf>,

    /// Open the vault at this directory instead of choosing one from the Obsidian config
    #[arg(long, value_name = "DIR", conflicts_with = "path")]
    pub vault: Option<PathBuf>,

    /// Open a temporary vault with sample notes. Basalt deletes the vault on quit
    #[arg(long, conflicts_with_all = ["path", "vault"])]
    pub sandbox: bool,

    /// Open the debug log overlay on startup
    #[arg(long)]
    pub debug: bool,

    /// Minimum log level shown in the debug log overlay
    #[arg(long, value_enum, default_value_t = LogLevel::Trace)]
    pub log_level: LogLevel,

    /// Override the configured theme by name (e.g. "causeway-dark")
    #[arg(long)]
    pub theme: Option<String>,
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use crate::{cli::Cli, version};

    #[test]
    fn version_output() {
        let help = Cli::command()
            .version(
                version::VersionInfo {
                    version: "0.12.5",
                    hash: Some("abc123def0123456789"),
                    short_hash: Some("abc123def"),
                    date: Some("2026-05-15"),
                    ..Default::default()
                }
                .to_string(),
            )
            .render_version()
            .to_string();
        insta::assert_snapshot!(help)
    }

    #[test]
    fn help_output() {
        let help = Cli::command().render_help().to_string();
        insta::assert_snapshot!(help)
    }
}
