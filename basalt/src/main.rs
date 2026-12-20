use clap::Parser;
use std::time::Duration;

use basalt_core::obsidian::{self, Error, Vault};
use basalt_tui::{
    app::{App, Startup},
    cli::Cli,
    debug_log,
    sandbox::Sandbox,
    terminal_colors::TerminalColors,
};
use ratatui::crossterm::{cursor::SetCursorStyle, execute};
use ratatui_image::picker::Picker;

fn main() -> Result<(), Error> {
    let cli = Cli::parse();

    debug_log::init();

    let obsidian_config = obsidian::config::load();
    let obsidian_config_error = obsidian_config.as_ref().err().map(ToString::to_string);
    let obsidian_config = obsidian_config.unwrap_or_default();
    let vaults = obsidian_config.vaults();

    let sandbox = cli.sandbox.then(Sandbox::create).transpose()?;

    let initial_vault = cli
        .vault
        .map(|path| {
            let path = path.canonicalize()?;
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_string)
                .ok_or_else(|| Error::InvalidPathName(path.to_path_buf()))?;

            Ok::<_, Error>(Vault {
                name,
                path,
                open: false,
                ts: 0,
            })
        })
        .transpose()?;
    let initial_vault = sandbox.as_ref().map(Sandbox::vault).or(initial_vault);

    let initial_file = match cli.path {
        Some(path) => {
            if !path.exists() {
                if let Some(parent) = path
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&path, "")?;
            }
            Some(path.canonicalize()?)
        }
        _ => None,
    };

    let picker = Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks());

    let terminal_colors = TerminalColors::query(Duration::from_millis(200));

    let terminal = ratatui::init();

    // Only a main-thread panic restores the terminal; other threads catch theirs.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().name() == Some("main") {
            default_hook(info);
        } else {
            tracing::error!("background thread panicked: {info}");
        }
    }));

    let result = App::start(Startup {
        terminal,
        vaults,
        initial_vault,
        initial_file,
        debug: cli.debug,
        log_level: cli.log_level,
        theme_override: cli.theme,
        obsidian_config_error,
        picker,
        terminal_colors,
    });

    let _ = execute!(std::io::stdout(), SetCursorStyle::DefaultUserShape);
    ratatui::restore();

    result?;

    Ok(())
}
