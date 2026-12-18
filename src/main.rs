use std::env;

use potatosheet::app::AppState;
use potatosheet::cli::{Action, Cli};
use potatosheet::settings::AppSettings;
use potatosheet::ui::TerminalUI;

#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;
potatosheet::mimalloc_commit_lazily!();

fn main() {
    // `potatosheet calc …`, `diff`, `cat`, … run without the terminal UI.
    let args: Vec<String> = env::args().skip(1).collect();
    if let Some(first) = args.first()
        && potatosheet::commands::NAMES.contains(&first.as_str())
    {
        let mut out = std::io::stdout().lock();
        match potatosheet::commands::run(first, &args[1..], &mut out) {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                eprintln!("{}", e);
                std::process::exit(2);
            }
        }
    }
    let cli = match Cli::parse(args) {
        Ok(cli) => cli,
        Err(e) => {
            eprintln!("{}", e);
            std::process::exit(2);
        }
    };
    match cli.action {
        Action::Run => {}
        Action::Help => {
            print!("{}", Cli::help("potatosheet", "a spreadsheet in your terminal"));
            print!("\n{}", potatosheet::commands::HELP);
            return;
        }
        Action::Version => {
            println!("potatosheet {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Action::PrintDefaultConfig => {
            print!("{}", AppSettings::default().to_toml_string());
            return;
        }
    }
    let file = cli.file;
    let mut state = AppState::startup_with(file.as_deref(), cli.config.as_deref());
    if file.is_some() && state.file_path.is_none() {
        eprintln!("{}", state.status_message);
        std::process::exit(1);
    }
    if file.is_none() && state.status_message == "Ready" {
        state.status_message = "Welcome! Press ? for keys · :set to change settings".to_string();
    }

    let mut ui = TerminalUI::new(state);
    if let Err(err) = ui.run() {
        eprintln!("TUI error: {}", err);
        std::process::exit(1);
    }
}
