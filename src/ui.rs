use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::Command;

use crate::io::{format_cell_input, load_sheet_csv_from_file, save_sheet_csv_to_file, ExportMode};
use crate::sheet::Workbook;

const COL_WIDTH: usize = 10;

fn viewport_dimensions() -> (u32, u32) {
    let (cols, rows) = get_terminal_size();
    let usable_cols = cols.saturating_sub(4) / COL_WIDTH as u32;
    let usable_rows = rows.saturating_sub(6);
    (usable_cols.max(1), usable_rows.max(1))
}

#[derive(Debug, Clone)]
pub struct AppState {
    pub workbook: Workbook,
    pub sheet_name: String,
    pub file_path: Option<PathBuf>,
    pub cursor_col: u32,
    pub cursor_row: u32,
    pub scroll_col: u32,
    pub scroll_row: u32,
    pub editing: bool,
    pub edit_buffer: String,
    pub command_mode: bool,
    pub command_buffer: String,
    pub status_message: String,
    pub should_quit: bool,
}

impl AppState {
    pub fn new(workbook: Workbook, sheet_name: String) -> Self {
        Self {
            workbook,
            sheet_name,
            file_path: None,
            cursor_col: 0,
            cursor_row: 0,
            scroll_col: 0,
            scroll_row: 0,
            editing: false,
            edit_buffer: String::new(),
            command_mode: false,
            command_buffer: String::new(),
            status_message: "hjkl/Arrows: move | i/Enter: edit | x: clear | :w/:we/:o/:sheet/:q".to_string(),
            should_quit: false,
        }
    }

    pub fn move_cursor(&mut self, d_col: i32, d_row: i32) {
        self.cursor_col = self.cursor_col.saturating_add_signed(d_col).min(9999);
        self.cursor_row = self.cursor_row.saturating_add_signed(d_row).min(9999);
        self.adjust_scroll();
    }

    pub fn raw_cell_text(&self, col: u32, row: u32) -> String {
        self.workbook
            .get_sheet(&self.sheet_name)
            .map(|s| format_cell_input(s.get_input(col, row)))
            .unwrap_or_default()
    }

    pub fn start_edit(&mut self) {
        self.edit_buffer = self.raw_cell_text(self.cursor_col, self.cursor_row);
        self.editing = true;
        self.command_mode = false;
    }

    pub fn commit_edit(&mut self) {
        if self.editing {
            let sheet = self.workbook.get_or_create_sheet(&self.sheet_name);
            if self.edit_buffer.trim().is_empty() {
                sheet.clear_cell(self.cursor_col, self.cursor_row);
            } else {
                sheet.set_raw_text(self.cursor_col, self.cursor_row, &self.edit_buffer);
            }
            self.editing = false;
            self.edit_buffer.clear();
            self.status_message = "Cell updated".to_string();
        }
    }

    pub fn cancel_edit(&mut self) {
        if self.editing {
            self.editing = false;
            self.edit_buffer.clear();
            self.status_message = "Edit cancelled".to_string();
        }
    }

    pub fn clear_current_cell(&mut self) {
        self.workbook
            .get_or_create_sheet(&self.sheet_name)
            .clear_cell(self.cursor_col, self.cursor_row);
        self.status_message = "Cell cleared".to_string();
    }

    fn adjust_scroll(&mut self) {
        let (viewport_width, viewport_height) = viewport_dimensions();

        if self.cursor_col < self.scroll_col {
            self.scroll_col = self.cursor_col;
        } else if self.cursor_col >= self.scroll_col + viewport_width {
            self.scroll_col = self.cursor_col.saturating_sub(viewport_width - 1);
        }

        if self.cursor_row < self.scroll_row {
            self.scroll_row = self.cursor_row;
        } else if self.cursor_row >= self.scroll_row + viewport_height {
            self.scroll_row = self.cursor_row.saturating_sub(viewport_height - 1);
        }
    }

    pub fn cell_display(&self, col: u32, row: u32) -> String {
        match self.workbook.evaluate_cell(Some(&self.sheet_name), col, row) {
            Ok(value) => Workbook::format_value(&value),
            Err(e) => format!("#ERR:{}", e),
        }
    }

    pub fn process_command(&mut self, command: &str) -> Result<(), String> {
        let trimmed = command.trim();
        let mut parts = trimmed.splitn(2, ' ');
        let cmd = parts.next().unwrap_or("");
        let arg = parts.next().map(str::trim).filter(|s| !s.is_empty());

        match cmd {
            ":q" | ":quit" => {
                self.should_quit = true;
            }
            ":w" | ":write" => {
                let target = arg
                    .map(PathBuf::from)
                    .or_else(|| self.file_path.clone())
                    .ok_or_else(|| "No file path specified (use :w path.csv)".to_string())?;
                save_sheet_csv_to_file(&self.workbook, &self.sheet_name, &target, ExportMode::Raw)?;
                self.file_path = Some(target.clone());
                self.status_message = format!("Saved {}", target.display());
            }
            ":we" | ":w!" => {
                let target = arg
                    .map(PathBuf::from)
                    .or_else(|| self.file_path.clone())
                    .ok_or_else(|| "No file path specified (use :we path.csv)".to_string())?;
                save_sheet_csv_to_file(&self.workbook, &self.sheet_name, &target, ExportMode::Evaluated)?;
                self.file_path = Some(target.clone());
                self.status_message = format!("Saved {} (evaluated)", target.display());
            }
            ":wq" => {
                self.process_command(":w")?;
                self.should_quit = true;
            }
            ":o" | ":open" => {
                let target = arg
                    .map(PathBuf::from)
                    .ok_or_else(|| "Usage: :o path.csv".to_string())?;
                load_sheet_csv_from_file(&mut self.workbook, &self.sheet_name, &target)?;
                self.file_path = Some(target.clone());
                self.status_message = format!("Loaded {}", target.display());
            }
            ":s" | ":sheet" => {
                let name = arg.ok_or_else(|| "Usage: :sheet <name>".to_string())?;
                let _ = self.workbook.get_or_create_sheet(name);
                self.workbook.set_active_sheet(name)?;
                self.sheet_name = name.to_string();
                self.status_message = format!("Switched to sheet '{}'", name);
            }
            _ => {
                self.status_message = format!("Unknown command: {}", trimmed);
            }
        }
        Ok(())
    }
}

struct RawTerminalGuard {
    original_state: Option<String>,
}

impl RawTerminalGuard {
    fn enter() -> Self {
        let original_state = Command::new("stty")
            .arg("-g")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());

        let _ = Command::new("stty").args(["raw", "-echo"]).status();
        Self { original_state }
    }
}

impl Drop for RawTerminalGuard {
    fn drop(&mut self) {
        if let Some(ref state) = self.original_state {
            let _ = Command::new("stty").arg(state).status();
        } else {
            let _ = Command::new("stty").arg("sane").status();
        }
    }
}

pub struct TerminalUI {
    pub app_state: AppState,
    stdout: io::Stdout,
}

impl TerminalUI {
    pub fn new(app_state: AppState) -> Self {
        Self {
            app_state,
            stdout: io::stdout(),
        }
    }

    pub fn render(&mut self) {
        let (visible_cols, visible_rows) = viewport_dimensions();

        let active_coord = format!(
            "{}{}",
            col_to_letter(self.app_state.cursor_col),
            self.app_state.cursor_row + 1
        );
        let raw_formula = self
            .app_state
            .raw_cell_text(self.app_state.cursor_col, self.app_state.cursor_row);

        let mut out = String::new();
        out.push_str("\x1B[2J\x1B[1;1H");
        out.push_str(&format!(
            "PotatoSheet [{}] | Cell {}: {}\x1B[K\r\n\r\n",
            self.app_state.sheet_name, active_coord, raw_formula
        ));

        out.push_str("    ");
        for col in self.app_state.scroll_col..(self.app_state.scroll_col + visible_cols) {
            out.push_str(&format!("{:>width$}", col_to_letter(col), width = COL_WIDTH));
        }
        out.push_str("\x1B[K\r\n");

        for row in self.app_state.scroll_row..(self.app_state.scroll_row + visible_rows) {
            out.push_str(&format!("{:>3} ", row + 1));
            for col in self.app_state.scroll_col..(self.app_state.scroll_col + visible_cols) {
                let text: String = self
                    .app_state
                    .cell_display(col, row)
                    .chars()
                    .take(COL_WIDTH - 2)
                    .collect();
                if self.app_state.cursor_col == col && self.app_state.cursor_row == row {
                    out.push_str(&format!("\x1B[7m{:>width$}\x1B[0m", text, width = COL_WIDTH));
                } else {
                    out.push_str(&format!("{:>width$}", text, width = COL_WIDTH));
                }
            }
            out.push_str("\x1B[K\r\n");
        }

        out.push_str("\r\n");
        if self.app_state.editing {
            out.push_str(&format!(
                "Edit [{}]: {}\x1B[K",
                active_coord, self.app_state.edit_buffer
            ));
        } else if self.app_state.command_mode {
            out.push_str(&format!(":{}\x1B[K", self.app_state.command_buffer));
        } else {
            out.push_str(&format!("Status: {}\x1B[K\r\n", self.app_state.status_message));
            out.push_str("Keys: Arrows/hjkl move | i/Enter edit | x clear | :w/:we file.csv | :o file.csv | :sheet Name | :q quit\x1B[K");
        }

        let _ = self.stdout.write_all(out.as_bytes());
        let _ = self.stdout.flush();
    }

    pub fn handle_input(&mut self) -> Result<(), String> {
        let mut stdin = io::stdin();
        let mut buf = [0u8; 3];
        let n = stdin
            .read(&mut buf)
            .map_err(|e| format!("Failed to read input: {}", e))?;
        if n == 0 {
            self.app_state.should_quit = true;
            return Ok(());
        }

        if self.app_state.editing {
            match &buf[..n] {
                [b'\r' | b'\n', ..] => self.app_state.commit_edit(),
                [0x1B] => self.app_state.cancel_edit(),
                [0x7F | 0x08, ..] => {
                    self.app_state.edit_buffer.pop();
                }
                bytes => {
                    if let Ok(s) = std::str::from_utf8(bytes) {
                        for ch in s.chars().filter(|c| !c.is_control()) {
                            self.app_state.edit_buffer.push(ch);
                        }
                    }
                }
            }
            return Ok(());
        }

        if self.app_state.command_mode {
            match &buf[..n] {
                [b'\r' | b'\n', ..] => {
                    let cmd = format!(":{}", self.app_state.command_buffer);
                    self.app_state.command_mode = false;
                    self.app_state.command_buffer.clear();
                    if let Err(err) = self.app_state.process_command(&cmd) {
                        self.app_state.status_message = err;
                    }
                }
                [0x1B] => {
                    self.app_state.command_mode = false;
                    self.app_state.command_buffer.clear();
                    self.app_state.status_message = "Cancelled".to_string();
                }
                [0x7F | 0x08, ..] => {
                    self.app_state.command_buffer.pop();
                }
                bytes => {
                    if let Ok(s) = std::str::from_utf8(bytes) {
                        for ch in s.chars().filter(|c| !c.is_control()) {
                            self.app_state.command_buffer.push(ch);
                        }
                    }
                }
            }
            return Ok(());
        }

        match &buf[..n] {
            [0x1B, b'[', b'A'] | [b'k'] => self.app_state.move_cursor(0, -1),
            [0x1B, b'[', b'B'] | [b'j'] => self.app_state.move_cursor(0, 1),
            [0x1B, b'[', b'C'] | [b'l'] => self.app_state.move_cursor(1, 0),
            [0x1B, b'[', b'D'] | [b'h'] => self.app_state.move_cursor(-1, 0),
            [b'i'] | [b'\r' | b'\n'] => self.app_state.start_edit(),
            [b'x'] | [0x7F] => self.app_state.clear_current_cell(),
            [b':'] => {
                self.app_state.command_mode = true;
                self.app_state.command_buffer.clear();
            }
            [b'q'] | [0x03] => self.app_state.should_quit = true,
            _ => {}
        }

        Ok(())
    }

    pub fn run(&mut self) -> Result<(), String> {
        let _raw_guard = RawTerminalGuard::enter();
        while !self.app_state.should_quit {
            self.render();
            self.handle_input()?;
        }
        print!("\x1B[2J\x1B[1;1H");
        let _ = self.stdout.flush();
        Ok(())
    }
}

fn col_to_letter(col: u32) -> String {
    let mut result = String::new();
    let mut n = col + 1;

    while n > 0 {
        let remainder = (n - 1) % 26;
        result.insert(0, (b'A' + remainder as u8) as char);
        n = (n - 1) / 26;
    }

    result
}

fn get_terminal_size() -> (u32, u32) {
    Command::new("stty")
        .arg("size")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| {
            let mut parts = s.trim().split_whitespace();
            let rows = parts.next()?.parse::<u32>().ok()?;
            let cols = parts.next()?.parse::<u32>().ok()?;
            if rows > 0 && cols > 0 {
                Some((cols, rows))
            } else {
                None
            }
        })
        .unwrap_or((80, 24))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cursor_movement() {
        let workbook = Workbook::new();
        let mut state = AppState::new(workbook, "Sheet1".to_string());

        state.move_cursor(1, 0);
        assert_eq!(state.cursor_col, 1);
        assert_eq!(state.cursor_row, 0);

        state.move_cursor(0, 1);
        assert_eq!(state.cursor_row, 1);

        state.move_cursor(-1, 0);
        assert_eq!(state.cursor_col, 0);

        state.move_cursor(0, -1);
        assert_eq!(state.cursor_row, 0);

        state.move_cursor(-1, -1);
        assert_eq!(state.cursor_col, 0);
        assert_eq!(state.cursor_row, 0);
    }

    #[test]
    fn test_editing() {
        let mut workbook = Workbook::new();
        {
            let sheet = workbook.get_or_create_sheet("Sheet1");
            sheet.set_raw_text(0, 0, "10");
            sheet.set_raw_text(1, 0, "20");
        }
        let mut state = AppState::new(workbook, "Sheet1".to_string());
        state.move_cursor(2, 0); // C1

        state.start_edit();
        assert!(state.editing);
        assert_eq!(state.edit_buffer, "");

        state.edit_buffer = "=A1+B1".to_string();
        state.commit_edit();
        assert!(!state.editing);
        assert_eq!(state.edit_buffer, "");

        assert_eq!(state.raw_cell_text(2, 0), "=A1+B1");
        assert_eq!(state.cell_display(2, 0), "30");
    }

    #[test]
    fn test_cancel_edit() {
        let workbook = Workbook::new();
        let mut state = AppState::new(workbook, "Sheet1".to_string());

        state.start_edit();
        state.edit_buffer = "test".to_string();
        state.cancel_edit();

        assert!(!state.editing);
        assert_eq!(state.edit_buffer, "");
        assert_eq!(state.raw_cell_text(0, 0), "");
    }

    #[test]
    fn test_clear_cell() {
        let mut workbook = Workbook::new();
        workbook
            .get_or_create_sheet("Sheet1")
            .set_raw_text(0, 0, "test");
        let mut state = AppState::new(workbook, "Sheet1".to_string());

        state.clear_current_cell();
        assert_eq!(state.raw_cell_text(0, 0), "");
    }

    #[test]
    fn test_process_commands() {
        let mut app = AppState::new(Workbook::new(), "Sheet1".to_string());

        assert!(app.process_command(":w").is_err());

        app.process_command(":sheet Sheet2").unwrap();
        assert_eq!(app.sheet_name, "Sheet2");

        app.process_command(":q").unwrap();
        assert!(app.should_quit);
    }

    #[test]
    fn test_process_we_command() {
        let mut app = AppState::new(Workbook::new(), "Sheet1".to_string());
        assert!(app.process_command(":we").is_err());
    }

    #[test]
    fn test_backspace_in_edit() {
        let mut app = AppState::new(Workbook::new(), "Sheet1".to_string());
        app.start_edit();
        app.edit_buffer = "test".to_string();
        app.edit_buffer.pop();
        assert_eq!(app.edit_buffer, "tes");
    }
}