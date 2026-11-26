pub mod formula;
pub mod io;
pub mod sheet;
pub mod ui;

use std::env;
use std::path::PathBuf;

use io::load_sheet_csv_from_file;
use sheet::Workbook;
use ui::{AppState, TerminalUI};

fn main() {
    let mut workbook = Workbook::new();
    let sheet_name = "Sheet1".to_string();
    let mut initial_file: Option<PathBuf> = None;

    if let Some(arg) = env::args().nth(1) {
        let path = PathBuf::from(&arg);
        if let Err(err) = load_sheet_csv_from_file(&mut workbook, &sheet_name, &path) {
            eprintln!("Failed to load '{}': {}", arg, err);
            std::process::exit(1);
        }
        initial_file = Some(path);
    }

    let mut state = AppState::new(workbook, sheet_name);
    if let Some(path) = initial_file {
        state.status_message = format!("Loaded {}", path.display());
        state.file_path = Some(path);
    }

    let mut ui = TerminalUI::new(state);
    if let Err(err) = ui.run() {
        eprintln!("TUI error: {}", err);
        std::process::exit(1);
    }
}