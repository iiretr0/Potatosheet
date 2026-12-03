//! Terminal front-end. All editing logic lives in [`crate::app::AppState`];
//! this module only draws the sheet with ANSI escapes and maps keys.

use std::io::{self, IsTerminal, Read, Write};
use std::process::Command;
use std::time::Instant;

pub use crate::app::AppState;
use crate::app::{cell_name, col_label, CellKind};
use crate::audit::diff::Change;

const DEFAULT_COL_WIDTH: usize = 11;
const ROW_LABEL_WIDTH: usize = 5;
/// Lines used by everything but the grid: title, formula bar, column header,
/// sheet tabs, status, key hints.
const CHROME_LINES: u32 = 6;

// Colours (256-colour palette), picked to echo the potato logo.
const ACCENT: &str = "\x1B[38;5;214m";
const ACCENT_BG: &str = "\x1B[48;5;214m\x1B[38;5;16m";
const HEADER: &str = "\x1B[48;5;236m\x1B[38;5;250m";
const HEADER_ACTIVE: &str = "\x1B[48;5;94m\x1B[38;5;230m";
const SELECTED: &str = "\x1B[48;5;58m";
const ERROR: &str = "\x1B[38;5;203m";
const DIM: &str = "\x1B[38;5;244m";
const BOLD: &str = "\x1B[1m";
const RESET: &str = "\x1B[0m";
/// Review highlights: trace arrows and comparison results.
const PRECEDENT_BG: &str = "\x1B[48;5;24m";
const DEPENDENT_BG: &str = "\x1B[48;5;22m";
const ADDED_BG: &str = "\x1B[48;5;28m";
const EDITED_BG: &str = "\x1B[48;5;136m";
const REMOVED_BG: &str = "\x1B[48;5;88m";
const RECALC_BG: &str = "\x1B[48;5;60m";
const NOTE_MARK: &str = "\x1B[38;5;203m";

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
        // `min 0 time 10`: a read returns after at most a second even with no
        // key pressed, so auto-save can run while the user is away.
        let _ = Command::new("stty").args(["raw", "-echo", "min", "0", "time", "10"]).status();
        // Alternate screen, hide the cursor.
        print!("\x1B[?1049h\x1B[?25l");
        let _ = io::stdout().flush();
        Self { original_state }
    }
}

impl Drop for RawTerminalGuard {
    fn drop(&mut self) {
        print!("\x1B[?25h\x1B[?1049l");
        let _ = io::stdout().flush();
        match self.original_state {
            Some(ref state) => {
                let _ = Command::new("stty").arg(state).status();
            }
            None => {
                let _ = Command::new("stty").arg("sane").status();
            }
        }
    }
}

/// A key press decoded from raw terminal bytes.
#[derive(Debug, Clone, PartialEq)]
enum Key {
    Char(char),
    Ctrl(char),
    Up,
    Down,
    Left,
    Right,
    ShiftUp,
    ShiftDown,
    ShiftLeft,
    ShiftRight,
    Home,
    End,
    PageUp,
    PageDown,
    Delete,
    Backspace,
    Enter,
    Tab,
    BackTab,
    Esc,
    F2,
    Unknown,
}

/// Split a chunk of input bytes into keys. Handles escape sequences,
/// multi-byte UTF-8 and pasted text arriving in one read.
fn decode_keys(bytes: &[u8]) -> Vec<Key> {
    let mut keys = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == 0x1B {
            let rest = &bytes[i + 1..];
            let (key, used) = decode_escape(rest);
            keys.push(key);
            i += 1 + used;
            continue;
        }
        i += 1;
        keys.push(match b {
            b'\r' | b'\n' => Key::Enter,
            b'\t' => Key::Tab,
            0x7F | 0x08 => Key::Backspace,
            0x01..=0x1A => Key::Ctrl((b'a' + b - 1) as char),
            _ => {
                // UTF-8: find the length of this character.
                let len = match b {
                    0xC0..=0xDF => 2,
                    0xE0..=0xEF => 3,
                    0xF0..=0xF7 => 4,
                    _ => 1,
                };
                let end = (i - 1 + len).min(bytes.len());
                let ch = std::str::from_utf8(&bytes[i - 1..end])
                    .ok()
                    .and_then(|s| s.chars().next());
                i = end;
                match ch {
                    Some(c) if !c.is_control() => Key::Char(c),
                    _ => Key::Unknown,
                }
            }
        });
    }
    keys
}

/// Decode the bytes after an ESC. Returns the key and how many bytes it used.
fn decode_escape(rest: &[u8]) -> (Key, usize) {
    match rest {
        [] => (Key::Esc, 0),
        [b'[', b'1', b';', b'2', k, ..] => (
            match k {
                b'A' => Key::ShiftUp,
                b'B' => Key::ShiftDown,
                b'C' => Key::ShiftRight,
                b'D' => Key::ShiftLeft,
                _ => Key::Unknown,
            },
            5,
        ),
        [b'[', b'A', ..] => (Key::Up, 2),
        [b'[', b'B', ..] => (Key::Down, 2),
        [b'[', b'C', ..] => (Key::Right, 2),
        [b'[', b'D', ..] => (Key::Left, 2),
        [b'[', b'H', ..] | [b'O', b'H', ..] => (Key::Home, 2),
        [b'[', b'F', ..] | [b'O', b'F', ..] => (Key::End, 2),
        [b'[', b'Z', ..] => (Key::BackTab, 2),
        [b'O', b'Q', ..] => (Key::F2, 2),
        [b'[', b'1', b'~', ..] => (Key::Home, 3),
        [b'[', b'3', b'~', ..] => (Key::Delete, 3),
        [b'[', b'4', b'~', ..] => (Key::End, 3),
        [b'[', b'5', b'~', ..] => (Key::PageUp, 3),
        [b'[', b'6', b'~', ..] => (Key::PageDown, 3),
        [b'[', b'1', b'2', b'~', ..] => (Key::F2, 4),
        [b'[', ..] => {
            // Unknown CSI sequence: skip to its final byte.
            let len = rest[1..]
                .iter()
                .position(|b| (0x40..=0x7E).contains(b))
                .map(|p| p + 2)
                .unwrap_or(rest.len());
            (Key::Unknown, len)
        }
        _ => (Key::Esc, 0),
    }
}

/// A one-line text editor with a cursor, for cell edits and `:` commands.
#[derive(Debug, Default, Clone)]
struct LineCursor {
    /// Cursor position in chars.
    pos: usize,
}

impl LineCursor {
    fn handle(&mut self, text: &mut String, key: &Key) -> bool {
        let len = text.chars().count();
        self.pos = self.pos.min(len);
        let byte = |s: &String, p: usize| s.char_indices().nth(p).map(|(b, _)| b).unwrap_or(s.len());
        match key {
            Key::Left => self.pos = self.pos.saturating_sub(1),
            Key::Right => self.pos = (self.pos + 1).min(len),
            Key::Home | Key::Ctrl('a') => self.pos = 0,
            Key::End | Key::Ctrl('e') => self.pos = len,
            Key::Ctrl('u') => {
                let at = byte(text, self.pos);
                text.replace_range(..at, "");
                self.pos = 0;
            }
            Key::Backspace if self.pos > 0 => {
                let at = byte(text, self.pos - 1);
                text.remove(at);
                self.pos -= 1;
            }
            Key::Delete if self.pos < len => {
                let at = byte(text, self.pos);
                text.remove(at);
            }
            Key::Char(c) => {
                let at = byte(text, self.pos);
                text.insert(at, *c);
                self.pos += 1;
            }
            Key::Backspace | Key::Delete => {}
            _ => return false,
        }
        true
    }

    /// Render `text` with an inverse-video cursor.
    fn render(&self, text: &str) -> String {
        let mut out = String::new();
        let mut placed = false;
        for (i, ch) in text.chars().enumerate() {
            if i == self.pos {
                out.push_str(&format!("\x1B[7m{}\x1B[27m", ch));
                placed = true;
            } else {
                out.push(ch);
            }
        }
        if !placed {
            out.push_str("\x1B[7m \x1B[27m");
        }
        out
    }
}

pub struct TerminalUI {
    pub app_state: AppState,
    stdout: io::Stdout,
    scroll_col: u32,
    scroll_row: u32,
    col_width: usize,
    term_size: (u32, u32),
    line: LineCursor,
    show_help: bool,
}

impl TerminalUI {
    pub fn new(app_state: AppState) -> Self {
        Self {
            app_state,
            stdout: io::stdout(),
            scroll_col: 0,
            scroll_row: 0,
            col_width: DEFAULT_COL_WIDTH,
            term_size: (80, 24),
            line: LineCursor::default(),
            show_help: false,
        }
    }

    fn viewport(&self) -> (u32, u32) {
        let (cols, rows) = self.term_size;
        let usable_cols = (cols as usize).saturating_sub(ROW_LABEL_WIDTH) / (self.col_width + 1);
        (usable_cols.max(1) as u32, rows.saturating_sub(CHROME_LINES).max(1))
    }

    /// Keep the far corner of the selection on screen.
    fn adjust_scroll(&mut self) {
        let (vw, vh) = self.viewport();
        let (col, row) = if self.app_state.has_range() {
            self.app_state.sel_end
        } else {
            self.app_state.cursor()
        };
        if col < self.scroll_col {
            self.scroll_col = col;
        } else if col >= self.scroll_col + vw {
            self.scroll_col = col + 1 - vw;
        }
        if row < self.scroll_row {
            self.scroll_row = row;
        } else if !self.visible_rows(self.scroll_row, vh).contains(&row) {
            // Scroll so `row` is the last visible row on screen.
            let mut top = row;
            let mut shown = 1;
            while shown < vh && top > 0 {
                top -= 1;
                if !self.app_state.row_hidden(top) {
                    shown += 1;
                }
            }
            self.scroll_row = top;
        }
    }

    /// Up to `n` rows from `start` that are not hidden.
    fn visible_rows(&self, start: u32, n: u32) -> Vec<u32> {
        let hidden = self.app_state.hidden_rows();
        let mut rows = Vec::with_capacity(n as usize);
        let mut r = start;
        while rows.len() < n as usize && r <= crate::app::MAX_ROW {
            if hidden.binary_search(&r).is_err() {
                rows.push(r);
            }
            r += 1;
        }
        rows
    }

    pub fn render(&mut self) {
        self.term_size = get_terminal_size();
        self.adjust_scroll();
        let (vw, vh) = self.viewport();
        let (term_w, _) = self.term_size;
        let st = &self.app_state;
        let (cur_c, cur_r) = st.cursor();
        let ((s_c0, s_r0), (s_c1, s_r1)) = st.selection();
        let w = self.col_width;

        let mut out = String::new();
        out.push_str("\x1B[H");

        // Title
        let locks = match (st.sheet_protection().is_some(), st.workbook_protected()) {
            (true, true) => "  sheet and workbook protected",
            (true, false) => "  sheet protected",
            (false, true) => "  workbook protected",
            (false, false) => "",
        };
        let comparing = st.diff_view.as_ref().map(|d| format!("  comparing with {}", d.against)).unwrap_or_default();
        out.push_str(&format!(
            "{ACCENT}{BOLD} PotatoSheet{RESET}  {}{}  {DIM}[{}]{RESET}{ERROR}{}{RESET}{DIM}{}{RESET}\x1B[K\r\n",
            st.file_label(),
            if st.dirty { format!(" {ACCENT}●{RESET}") } else { String::new() },
            st.sheet_name,
            locks,
            comparing
        ));

        // Formula bar
        let name = st.selection_ref();
        let content = if st.editing {
            self.line.render(&st.edit_buffer)
        } else {
            st.raw_cell_text(cur_c, cur_r)
        };
        out.push_str(&format!(
            "{HEADER}{BOLD} {:<9}{RESET} {ACCENT}fx{RESET} {}\x1B[K\r\n",
            name, content
        ));

        let filter = st.filter();
        let trace = st.trace.as_ref().filter(|t| t.sheet == st.sheet_name).map(|t| &t.trace);
        let review_bg = |col: u32, row: u32| -> Option<&'static str> {
            if let Some(change) = st.diff_at(col, row) {
                return Some(match change {
                    Change::Added => ADDED_BG,
                    Change::Edited => EDITED_BG,
                    Change::Removed => REMOVED_BG,
                    Change::Recalculated => RECALC_BG,
                });
            }
            let t = trace?;
            if t.precedents.iter().any(|(s, b, _)| *s == st.sheet_name && b.contains(col, row)) {
                Some(PRECEDENT_BG)
            } else if t.dependents.iter().any(|(s, c, r, _)| *s == st.sheet_name && *c == col && *r == row) {
                Some(DEPENDENT_BG)
            } else {
                None
            }
        };
        // Column header
        out.push_str(&format!("{HEADER}{:width$}{RESET}", "", width = ROW_LABEL_WIDTH));
        for col in self.scroll_col..self.scroll_col + vw {
            let style = if (s_c0..=s_c1).contains(&col) { HEADER_ACTIVE } else { HEADER };
            out.push_str(&format!("{style}{:^width$}{RESET}{HEADER}│{RESET}", col_label(col), width = w));
        }
        out.push_str("\x1B[K\r\n");

        // Rows (hidden rows are skipped; a gap in the numbers shows where)
        let rows = self.visible_rows(self.scroll_row, vh);
        for &row in &rows {
            let style = if (s_r0..=s_r1).contains(&row) { HEADER_ACTIVE } else { HEADER };
            out.push_str(&format!("{style}{:>width$} {RESET}", row + 1, width = ROW_LABEL_WIDTH - 1));
            for col in self.scroll_col..self.scroll_col + vw {
                let view = st.cell_view(col, row);
                // Filter buttons: ▾ on the header row, ▼ where a column is filtered.
                let button = filter.as_ref().filter(|f| f.bounds.r0 == row && (f.bounds.c0..=f.bounds.c1).contains(&col)).map(|f| {
                    if f.criteria.contains_key(&col) { '▼' } else { '▾' }
                });
                // Notes: a red mark in the cell's last column.
                let text = match (button, st.has_note(col, row)) {
                    (Some(b), _) => format!("{}{}", fit(&view.text, w - 1, view.kind), b),
                    (None, true) => format!("{}{NOTE_MARK}◥{RESET}", fit(&view.text, w - 1, view.kind)),
                    (None, false) => fit(&view.text, w, view.kind),
                };
                let is_cursor = col == cur_c && row == cur_r;
                let in_sel = st.in_selection(col, row);
                let look = st.cell_look(col, row);
                let mut fg = match view.kind {
                    CellKind::Error => ERROR.to_string(),
                    _ => String::new(),
                };
                let mut bg = String::new();
                if let Some(tint) = review_bg(col, row) {
                    bg = tint.to_string();
                } else if let Some(look) = &look {
                    if let Some([r, g, b]) = look.style.text {
                        fg = format!("\x1B[38;2;{};{};{}m", r, g, b);
                    }
                    if look.style.bold {
                        fg.push_str(BOLD);
                    }
                    if let Some([r, g, b]) = look.style.fill {
                        bg = format!("\x1B[48;2;{};{};{}m", r, g, b);
                    }
                }
                if is_cursor {
                    out.push_str(&format!("{ACCENT_BG}{BOLD}{}{RESET}", text));
                } else if in_sel {
                    out.push_str(&format!("{SELECTED}{fg}{}{RESET}", text));
                } else if let Some((frac, [r, g, b])) = look.and_then(|l| l.bar).filter(|_| review_bg(col, row).is_none()) {
                    // A data bar: the first part of the cell gets the bar colour.
                    let filled = ((w as f32 * frac).round() as usize).min(w);
                    let chars: Vec<char> = text.chars().collect();
                    let (head, tail): (String, String) = (chars[..filled].iter().collect(), chars[filled..].iter().collect());
                    out.push_str(&format!("\x1B[48;2;{};{};{}m\x1B[38;5;16m{}{RESET}{bg}{fg}{}{RESET}", r, g, b, head, tail));
                } else {
                    out.push_str(&format!("{bg}{fg}{}{RESET}", text));
                }
                out.push_str(&format!("{DIM}│{RESET}"));
            }
            out.push_str("\x1B[K\r\n");
        }
        for _ in rows.len()..vh as usize {
            out.push_str("\x1B[K\r\n");
        }

        // Sheet tabs
        out.push(' ');
        for name in st.workbook.visible_sheet_names() {
            if let Some([r, g, b]) = st.workbook.get_sheet(&name).and_then(|s| s.tab_color()) {
                out.push_str(&format!("\x1B[38;2;{};{};{}m▌{RESET}", r, g, b));
            }
            if name == st.sheet_name {
                out.push_str(&format!("{ACCENT_BG}{BOLD} {} {RESET} ", name));
            } else {
                out.push_str(&format!("{HEADER} {} {RESET} ", name));
            }
        }
        out.push_str(&format!("{DIM}  [ / ] switch sheet{RESET}\x1B[K\r\n"));

        // Status line
        let mode = if st.editing {
            "EDIT"
        } else if st.command_mode {
            "CMD"
        } else {
            "READY"
        };
        let stats = st
            .status_summary()
            .iter()
            .map(|(label, value)| format!("{} {}", label, value))
            .collect::<Vec<_>>()
            .join("  ");
        let left = format!(" {} │ {}", mode, st.status_message);
        let pad = (term_w as usize).saturating_sub(left.chars().count() + stats.chars().count() + 1);
        out.push_str(&format!(
            "{ACCENT_BG}{BOLD} {} {RESET} {}{:pad$}{DIM}{}{RESET}\x1B[K\r\n",
            mode,
            st.status_message,
            "",
            stats,
            pad = pad.saturating_sub(4)
        ));

        // Command line / hints
        if let Some(p) = &st.pending_entry {
            out.push_str(&format!(
                "{ERROR}{}{RESET}: {} — keep {}? {BOLD}y{RESET}/{BOLD}n{RESET}\x1B[K",
                p.violation.title,
                p.violation.message,
                cell_name(p.col, p.row)
            ));
        } else if st.command_mode {
            out.push_str(&format!(":{}\x1B[K", self.line.render(&st.command_buffer)));
        } else if st.editing {
            out.push_str(&format!(
                "{DIM}Editing {} — Enter: save ↓  Tab: save →  Esc: cancel  ←/→ move cursor{RESET}\x1B[K",
                cell_name(cur_c, cur_r)
            ));
        } else if let Some(e) = &st.evaluation {
            let step = e.current();
            out.push_str(&format!(
                "{ACCENT}Evaluate {} {}/{}{RESET}  ={}{ACCENT_BG}{}{RESET}{}  → {BOLD}{}{RESET}  {DIM}Space next · Backspace back · Esc close{RESET}\x1B[K",
                cell_name(e.cell.0, e.cell.1),
                e.pos + 1,
                e.steps.len(),
                &step.text[..step.focus.start],
                &step.text[step.focus.clone()],
                &step.text[step.focus.end..],
                step.result
            ));
        } else if let Some(note) = st.note(cur_c, cur_r) {
            let author = if note.author.is_empty() { String::new() } else { format!(" ({})", note.author) };
            out.push_str(&format!("{NOTE_MARK}Note{RESET}{DIM}{}{RESET}: {}\x1B[K", author, note.text.replace('\n', " ⏎ ")));
        } else if let Some((title, msg)) = st.input_message(cur_c, cur_r) {
            out.push_str(&format!("{ACCENT}{}{RESET} {}\x1B[K", title, msg));
        } else if st.diff_view.is_some() {
            out.push_str(&format!(
                "{DIM}Comparing: {RESET}{ADDED_BG} new {RESET} {EDITED_BG} changed {RESET} {REMOVED_BG} removed {RESET} {RECALC_BG} new result {RESET}{DIM}  n / N next / previous change · :diff report · :diff off{RESET}\x1B[K"
            ));
        } else if st.trace.is_some() {
            out.push_str(&format!(
                "{DIM}Arrows: {RESET}{PRECEDENT_BG} reads {RESET} {DEPENDENT_BG} read by {RESET}{DIM}  :trace again goes a level further · :trace off{RESET}\x1B[K"
            ));
        } else {
            out.push_str(&format!(
                "{DIM}hjkl/arrows move · HJKL/Shift+arrows select · i/Enter edit · = formula · x clear · u undo · y/p copy/paste · ? help{RESET}\x1B[K"
            ));
        }
        out.push_str("\x1B[J");

        if self.show_help {
            out.push_str(&help_overlay(self.term_size));
        }

        let _ = self.stdout.write_all(out.as_bytes());
        let _ = self.stdout.flush();
    }

    /// Read and handle pending keys. Returns false when the read timed out
    /// with no input.
    pub fn handle_input(&mut self) -> Result<bool, String> {
        let mut buf = [0u8; 4096];
        let mut stdin = io::stdin();
        let n = stdin.read(&mut buf).map_err(|e| format!("Failed to read input: {}", e))?;
        if n == 0 {
            // A terminal read times out every second; anything else at 0 bytes has ended.
            if !stdin.is_terminal() {
                self.app_state.should_quit = true;
            }
            return Ok(false);
        }
        let keys = decode_keys(&buf[..n]);

        // Many plain characters in one read is a paste: in normal mode it
        // goes into the grid as tab-separated data.
        let is_paste = keys.len() > 8 && !self.app_state.editing && !self.app_state.command_mode;
        if is_paste {
            let text = String::from_utf8_lossy(&buf[..n]).replace('\r', "\n");
            self.app_state.paste_text(&text);
            return Ok(true);
        }

        for key in keys {
            self.handle_key(key);
        }
        Ok(true)
    }

    fn handle_key(&mut self, key: Key) {
        let page = self.viewport().1 as i32;
        let st = &mut self.app_state;

        if self.show_help {
            self.show_help = false;
            return;
        }

        // A warning about an entry waits for an answer.
        if st.pending_entry.is_some() {
            match key {
                Key::Char('y') | Key::Char('Y') | Key::Enter => st.confirm_pending(true),
                Key::Char('n') | Key::Char('N') | Key::Esc => st.confirm_pending(false),
                _ => {}
            }
            return;
        }
        st.validation_alert = None;
        st.protection_alert = None;

        // Stepping through a formula.
        if st.evaluation.is_some() && !st.editing && !st.command_mode {
            match key {
                Key::Char(' ') | Key::Right => {
                    st.step_evaluation(1);
                    return;
                }
                Key::Backspace | Key::Left => {
                    st.step_evaluation(-1);
                    return;
                }
                Key::Esc => {
                    st.end_evaluation();
                    return;
                }
                _ => st.end_evaluation(),
            }
        }

        if st.editing {
            match key {
                Key::Enter => st.press_enter(false),
                Key::Tab => st.press_tab(false),
                Key::BackTab => st.press_tab(true),
                Key::Up => st.commit_and_move(0, -1),
                Key::Down => st.commit_and_move(0, 1),
                Key::Esc => st.cancel_edit(),
                other => {
                    self.line.handle(&mut st.edit_buffer, &other);
                }
            }
            return;
        }

        if st.command_mode {
            match key {
                Key::Enter => {
                    let cmd = format!(":{}", st.command_buffer);
                    st.command_mode = false;
                    st.command_buffer.clear();
                    if let Err(err) = st.process_command(&cmd) {
                        st.status_message = err;
                    }
                }
                Key::Esc => {
                    st.command_mode = false;
                    st.command_buffer.clear();
                    st.status_message = "Cancelled".to_string();
                }
                Key::Backspace if st.command_buffer.is_empty() => st.command_mode = false,
                other => {
                    self.line.handle(&mut st.command_buffer, &other);
                }
            }
            return;
        }

        match key {
            Key::Up | Key::Char('k') => st.move_cursor(0, -1),
            Key::Down | Key::Char('j') => st.move_cursor(0, 1),
            Key::Left | Key::Char('h') => st.move_cursor(-1, 0),
            Key::Right | Key::Char('l') => st.move_cursor(1, 0),
            Key::ShiftUp | Key::Char('K') => st.extend_selection(0, -1),
            Key::ShiftDown | Key::Char('J') => st.extend_selection(0, 1),
            Key::ShiftLeft | Key::Char('H') => st.extend_selection(-1, 0),
            Key::ShiftRight | Key::Char('L') => st.extend_selection(1, 0),
            Key::Tab => st.press_tab(false),
            Key::BackTab => st.press_tab(true),
            Key::Home | Key::Char('^') => {
                let r = st.cursor_row;
                st.select_cell(0, r);
            }
            Key::Char('g') => st.select_cell(0, 0),
            Key::Char('G') => {
                let (c, r) = st.used_extent().unwrap_or((0, 0));
                st.select_cell(c, r);
            }
            Key::End | Key::Char('$') => {
                let r = st.cursor_row;
                let c = st.used_extent().map(|(c, _)| c).unwrap_or(0);
                st.select_cell(c, r);
            }
            Key::PageUp | Key::Ctrl('b') => st.move_cursor(0, -page),
            Key::PageDown | Key::Ctrl('f') => st.move_cursor(0, page),
            Key::Char('i') | Key::Char('a') | Key::Enter | Key::F2 => {
                st.start_edit();
                self.line.pos = st.edit_buffer.chars().count();
            }
            Key::Char('c') | Key::Char('s') => {
                st.start_edit_with("");
                self.line.pos = 0;
            }
            Key::Char(c) if c == '=' || c == '-' || c == '+' || c == '.' || c.is_ascii_digit() => {
                st.start_edit_with(&c.to_string());
                self.line.pos = 1;
            }
            Key::Char('x') | Key::Delete | Key::Backspace => st.clear_selection(),
            Key::Char('y') => {
                st.copy_selection();
            }
            Key::Char('d') => {
                st.cut_selection();
            }
            Key::Char('p') => st.paste_internal(),
            Key::Char('u') | Key::Ctrl('z') => st.undo(),
            Key::Ctrl('r') | Key::Ctrl('y') => st.redo(),
            Key::Char('V') => {
                let r = st.cursor_row;
                st.select_row(r);
            }
            Key::Ctrl('v') => {
                let c = st.cursor_col;
                st.select_column(c);
            }
            Key::Char('[') => st.cycle_sheet(-1),
            Key::Char(']') => st.cycle_sheet(1),
            Key::Char('<') => self.col_width = self.col_width.saturating_sub(1).max(4),
            Key::Char('>') => self.col_width = (self.col_width + 1).min(40),
            Key::Char('?') => self.show_help = true,
            Key::Char(':') => {
                st.command_mode = true;
                st.command_buffer.clear();
                self.line.pos = 0;
            }
            Key::Esc => {
                let (c, r) = st.cursor();
                st.select_cell(c, r);
            }
            Key::Char('n') if st.diff_view.is_some() => {
                if let Err(e) = st.diff_step(1) {
                    st.status_message = e;
                }
            }
            Key::Char('N') if st.diff_view.is_some() => {
                if let Err(e) = st.diff_step(-1) {
                    st.status_message = e;
                }
            }
            Key::Char('q') => st.request_quit(),
            Key::Ctrl('c') => st.request_quit(),
            _ => {}
        }
    }

    pub fn run(&mut self) -> Result<(), String> {
        let _raw_guard = RawTerminalGuard::enter();
        let mut needs_render = true;
        while !self.app_state.should_quit {
            if needs_render {
                self.render();
            }
            let got_input = self.handle_input()?;
            let autosaved = self.app_state.autosave_tick(Instant::now());
            needs_render = got_input || autosaved;
        }
        if let Err(e) = self.app_state.save_settings() {
            eprintln!("Could not save settings: {}", e);
        }
        Ok(())
    }
}

/// Pad or cut cell text to exactly `width` columns, aligned by kind.
fn fit(text: &str, width: usize, kind: CellKind) -> String {
    let count = text.chars().count();
    if count > width {
        if kind == CellKind::Number {
            return "#".repeat(width);
        }
        let mut cut: String = text.chars().take(width.saturating_sub(1)).collect();
        cut.push('…');
        return cut;
    }
    match kind {
        CellKind::Number => format!("{:>width$}", text),
        CellKind::Boolean | CellKind::Error => format!("{:^width$}", text),
        _ => format!("{:<width$}", text),
    }
}

fn help_overlay((w, h): (u32, u32)) -> String {
    const LINES: &[&str] = &[
        "PotatoSheet keys",
        "",
        "hjkl / arrows      move           g / G     first / last cell",
        "HJKL / Shift+arrow select range   ^ / $     row start / end",
        "V / Ctrl+V         select row/col PgUp/PgDn page",
        "i a Enter F2       edit cell      c s       replace cell",
        "= 0-9 - + .        start typing   x Del     clear selection",
        "y / d / p          copy/cut/paste u / Ctrl+R undo / redo",
        "[ / ]              prev/next sheet  < / >   column width",
        "",
        ":w [file]      save (.xlsx .ods .csv .tsv .json)",
        ":we file       save values only   :o file       open any of those",
        ":sheet NAME    switch/create      :rename NAME  rename sheet",
        ":dupsheet      copy sheet         :delsheet     delete sheet",
        ":movesheet left|right|N           :tabcolor red|#RRGGBB|none",
        ":hide / :unhide NAME              hide / show a sheet",
        ":name N [=ref] name selection     :names  :unname N",
        ":table N       selection to table :tables :untable N",
        ":B12 / :Name   go to cell or name :q  :q!  :wq  quit",
        "",
        "Data (on the selection, or the block around the cursor)",
        ":sort [B desc, A]   sort          :filter [B >100|top 10|a,b] filter",
        ":filter clear|off|reapply         :hiderows  :unhiderows",
        ":dedupe [A,C]   remove duplicates :t2c comma|fixed 4,7  split column",
        ":flash          Flash Fill column :goal B5 1000 B1  goal seek",
        ":validate list a,b|whole between 1 10|off  :invalid  :pick N",
        ":cf >100 red|top 10|dup|=$B1>0|scale|bar|clear  conditional format",
        ":pivot rows=A cols=B values=sum:D [at=F1]   :pivot refresh",
        "",
        "Review",
        ":note TEXT|off  note on cell (\\n = new line)   :notes [prev]  next note",
        ":trace [dep|off] trace arrows    :why [go]  where an error starts",
        ":eval  step through formula (Space/Backspace)  :circ  circular refs",
        ":lock / :unlock  :hideformula / :showformula   (selection)",
        ":protect [pw] [allow=sort,filter,format,rows,notes]  :unprotect [pw]",
        ":protectbook [pw]  :unprotectbook [pw]   workbook structure",
        ":snap [name]  :snaps  :restore N|name|last  :delsnap N",
        ":diff [N|name|file]  compare   n/N next/prev  :diff report|off",
        "",
        "press any key to close",
    ];
    let box_w = LINES.iter().map(|l| l.chars().count()).max().unwrap_or(0) + 4;
    let box_h = LINES.len() + 2;
    let left = (w as usize).saturating_sub(box_w) / 2 + 1;
    let top = (h as usize).saturating_sub(box_h) / 2 + 1;
    let mut out = String::new();
    let border = "─".repeat(box_w - 2);
    out.push_str(&format!("\x1B[{};{}H{ACCENT}╭{}╮{RESET}", top, left, border));
    for (i, line) in LINES.iter().enumerate() {
        let style = if i == 0 { format!("{ACCENT}{BOLD}") } else { String::new() };
        out.push_str(&format!(
            "\x1B[{};{}H{ACCENT}│{RESET}\x1B[48;5;235m {style}{:<inner$}{RESET}\x1B[48;5;235m {RESET}{ACCENT}│{RESET}",
            top + 1 + i,
            left,
            line,
            inner = box_w - 4
        ));
    }
    out.push_str(&format!("\x1B[{};{}H{ACCENT}╰{}╯{RESET}", top + box_h - 1, left, border));
    out
}

fn get_terminal_size() -> (u32, u32) {
    Command::new("stty")
        .arg("size")
        .stdin(std::process::Stdio::inherit())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| {
            let mut parts = s.split_whitespace();
            let rows = parts.next()?.parse::<u32>().ok()?;
            let cols = parts.next()?.parse::<u32>().ok()?;
            (rows > 0 && cols > 0).then_some((cols, rows))
        })
        .unwrap_or((80, 24))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Workbook;

    #[test]
    fn test_decode_keys() {
        assert_eq!(decode_keys(b"\x1B[A"), vec![Key::Up]);
        assert_eq!(decode_keys(b"\x1B[1;2C"), vec![Key::ShiftRight]);
        assert_eq!(decode_keys(b"\x1B"), vec![Key::Esc]);
        assert_eq!(decode_keys(b"\x1B[3~x"), vec![Key::Delete, Key::Char('x')]);
        assert_eq!(decode_keys("é€".as_bytes()), vec![Key::Char('é'), Key::Char('€')]);
        assert_eq!(decode_keys(b"\x12"), vec![Key::Ctrl('r')]);
    }

    #[test]
    fn test_line_cursor_editing() {
        let mut line = LineCursor::default();
        let mut text = String::new();
        for k in [Key::Char('a'), Key::Char('c'), Key::Left, Key::Char('b')] {
            line.handle(&mut text, &k);
        }
        assert_eq!(text, "abc");
        line.handle(&mut text, &Key::Home);
        line.handle(&mut text, &Key::Delete);
        assert_eq!(text, "bc");
        line.handle(&mut text, &Key::End);
        line.handle(&mut text, &Key::Backspace);
        assert_eq!(text, "b");
    }

    #[test]
    fn test_fit() {
        assert_eq!(fit("42", 5, CellKind::Number), "   42");
        assert_eq!(fit("hello world", 6, CellKind::Text), "hello…");
        assert_eq!(fit("1234567", 4, CellKind::Number), "####");
    }

    #[test]
    fn test_typing_starts_edit_and_enter_moves_down() {
        let mut ui = TerminalUI::new(AppState::new(Workbook::new(), "Sheet1".into()));
        for k in [Key::Char('4'), Key::Char('2'), Key::Enter] {
            ui.handle_key(k);
        }
        assert_eq!(ui.app_state.raw_cell_text(0, 0), "42");
        assert_eq!(ui.app_state.cursor(), (0, 1));
        ui.handle_key(Key::Char('u'));
        assert_eq!(ui.app_state.raw_cell_text(0, 0), "");
    }
}
