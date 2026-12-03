use std::env;
use std::path::PathBuf;

use potatosheet::app::AppState;
use potatosheet::ui::TerminalUI;

fn main() {
    let file = env::args().nth(1).map(PathBuf::from);
    let mut state = AppState::startup(file.as_deref());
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
