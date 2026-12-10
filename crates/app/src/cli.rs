//! Command line of the `tomakast` binary.

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use tomakast_core::ItemId;

#[derive(Parser, Debug, PartialEq, Eq)]
#[command(name = "tomakast", version, about = "A fast keyboard-driven launcher")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum Command {
    /// Run the daemon (exits with code 3 if one is already running)
    Daemon,
    /// Show or hide the launcher window of the running daemon
    Toggle,
    /// Stop the running daemon; systemd does not start it again until the next login or
    /// `systemctl --user start tomakast`
    Quit,
    /// Run an item by its identifier, e.g. `apps/firefox.desktop`
    Run {
        #[arg(value_parser = parse_item_id)]
        id: ItemId,
    },
    /// Open the settings window of the running daemon
    Settings {
        /// The page to open, e.g. `plugin:weather`
        #[arg(long)]
        page: Option<String>,
    },
    /// Remove tomakast's global hotkeys from the desktop (KDE keeps them after the daemon
    /// exits); `just try` runs it on exit. The next daemon start binds them again.
    #[command(hide = true)]
    ReleaseHotkeys,
    /// Write the login entry for this executable per "Start at login", as the daemon does on
    /// each start, and print what starts the launcher: `systemd` (its user service) or `xdg`
    /// (an autostart entry). `just install` runs it before it starts the service.
    #[command(hide = true)]
    ApplyAutostart,
    /// Internal: compile a plugin component into the daemon's cache, then exit. The daemon runs
    /// this in a short-lived child process so that the compiler's memory never stays in it.
    #[command(hide = true)]
    CompilePlugin {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        sha256: String,
        #[arg(long)]
        output: PathBuf,
    },
}

fn parse_item_id(s: &str) -> Result<ItemId, String> {
    ItemId::parse(s).ok_or_else(|| format!("{s:?} is not of the form <provider>/<item>"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_subcommands() {
        let run = ItemId::parse("apps/x.desktop").unwrap();
        /// The arguments after `tomakast`, and the command they parse to (`Err`: refused).
        type Case<'a> = (&'a [&'a str], Result<Option<Command>, ()>);
        let cases: [Case; 9] = [
            (&[], Ok(None)),
            (&["toggle"], Ok(Some(Command::Toggle))),
            (
                &["run", "apps/x.desktop"],
                Ok(Some(Command::Run { id: run })),
            ),
            (&["run", "nosl"], Err(())),
            (&["quit"], Ok(Some(Command::Quit))),
            (&["apply-autostart"], Ok(Some(Command::ApplyAutostart))),
            (&["release-hotkeys"], Ok(Some(Command::ReleaseHotkeys))),
            (&["settings"], Ok(Some(Command::Settings { page: None }))),
            (
                &["settings", "--page", "plugin:weather"],
                Ok(Some(Command::Settings {
                    page: Some("plugin:weather".into()),
                })),
            ),
        ];
        for (args, want) in cases {
            let parsed = Cli::try_parse_from(std::iter::once(&"tomakast").chain(args));
            assert_eq!(
                parsed.map(|cli| cli.command).map_err(|_| ()),
                want,
                "{args:?}"
            );
        }
    }
}
