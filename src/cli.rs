//! Command-line arguments shared by the desktop and terminal apps.

use std::path::PathBuf;

/// What the command line asks for.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Cli {
    /// A spreadsheet to open.
    pub file: Option<PathBuf>,
    /// The settings file to use instead of the standard one.
    pub config: Option<PathBuf>,
    pub action: Action,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum Action {
    #[default]
    Run,
    /// Print a settings file with every default value, then exit.
    PrintDefaultConfig,
    Help,
    Version,
}

impl Cli {
    /// Read the arguments (without the program name).
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Cli, String> {
        let mut cli = Cli::default();
        let mut args = args.into_iter();
        let mut only_files = false;
        while let Some(arg) = args.next() {
            if only_files || !arg.starts_with('-') || arg == "-" {
                if cli.file.is_some() {
                    return Err(format!("Only one file can be opened at a time (got '{}' too)", arg));
                }
                cli.file = Some(PathBuf::from(arg));
                continue;
            }
            match arg.as_str() {
                "--" => only_files = true,
                "-c" | "--config" => {
                    let path = args.next().ok_or("--config needs a file: --config my-settings.toml")?;
                    cli.config = Some(PathBuf::from(path));
                }
                "--print-default-config" => cli.action = Action::PrintDefaultConfig,
                "-h" | "--help" => cli.action = Action::Help,
                "-V" | "--version" => cli.action = Action::Version,
                // macOS once passed a process serial number to apps opened from Finder.
                a if a.starts_with("-psn_") => {}
                a => match a.strip_prefix("--config=") {
                    Some(path) if !path.is_empty() => cli.config = Some(PathBuf::from(path)),
                    _ => return Err(format!("Unknown option '{}' (try --help)", a)),
                },
            }
        }
        Ok(cli)
    }

    /// The `--help` text for a program called `name`.
    pub fn help(name: &str, what: &str) -> String {
        format!(
            "PotatoSheet {version}: {what}\n\n\
             Usage: {name} [options] [file]\n\n\
             Options:\n  \
               -c, --config <file>         use this settings file (created when settings are saved)\n      \
               --print-default-config  print a settings file with every option explained\n  \
               -h, --help                  show this help\n  \
               -V, --version               show the version\n\n\
             The settings file can also be chosen with the POTATOSHEET_CONFIG environment variable.\n\
             Make your own: {name} --print-default-config > my-settings.toml\n",
            version = env!("CARGO_PKG_VERSION"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, String> {
        Cli::parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn files_and_options() {
        assert_eq!(parse(&[]).unwrap(), Cli::default());
        let cli = parse(&["book.xlsx", "--config", "potato.toml"]).unwrap();
        assert_eq!(cli.file, Some(PathBuf::from("book.xlsx")));
        assert_eq!(cli.config, Some(PathBuf::from("potato.toml")));
        assert_eq!(parse(&["--config=a.toml"]).unwrap().config, Some(PathBuf::from("a.toml")));
        assert_eq!(parse(&["-c", "a.toml", "-psn_0_123"]).unwrap().config, Some(PathBuf::from("a.toml")));
        assert_eq!(parse(&["--print-default-config"]).unwrap().action, Action::PrintDefaultConfig);
        assert_eq!(parse(&["--", "-odd name.csv"]).unwrap().file, Some(PathBuf::from("-odd name.csv")));
    }

    #[test]
    fn mistakes_are_explained() {
        assert!(parse(&["--config"]).unwrap_err().contains("needs a file"));
        assert!(parse(&["--colour"]).unwrap_err().contains("Unknown option"));
        assert!(parse(&["a.xlsx", "b.xlsx"]).unwrap_err().contains("one file"));
    }
}
