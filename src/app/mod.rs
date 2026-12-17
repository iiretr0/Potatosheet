//! Front-end independent editor state shared by the GUI and the TUI.
//!
//! Everything a spreadsheet UI does that is not drawing or key mapping lives
//! here: the selection, cell editing, undo/redo, clipboard, sheet management
//! and file operations. Both front-ends only translate input into calls on
//! [`AppState`] and render what it exposes.

mod data;
mod fill;
mod format;
mod review;

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::formula::value::Value;
use crate::backup;
use crate::formula::ast::Bounds;
use crate::io::{self, ExportMode, FileFormat};
use crate::model::address::parse_a1;
use crate::model::rules::SheetRules;
use crate::model::layout::{FmtKey, SheetLayout};
use crate::model::{validate_name, CellInput, Visibility, Workbook};
use crate::settings::AppSettings;
use crate::tools::condfmt::Formatter;
use crate::tools::pivot::Pivot;
use crate::tools::validate::Violation;

pub use data::{filter_ticks, PendingEntry};
pub use fill::FillDir;
pub use format::{edit_text_for_format, typed_entry, BorderKind};
pub use review::{DiffView, Evaluation, TraceView};

pub use crate::model::address::{cell_name, col_label, MAX_COL, MAX_ROW};

/// How a cell's value should be laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellKind {
    Empty,
    Number,
    Text,
    Boolean,
    Error,
}

/// What a cell shows: its text, its kind, and the full error message if any.
#[derive(Debug, Clone, PartialEq)]
pub struct CellView {
    pub text: String,
    pub kind: CellKind,
    pub error: Option<String>,
}

impl CellView {
    /// `note` is extra detail for errors, such as why a formula did not parse.
    pub fn from_value(value: &Value, note: Option<String>) -> Self {
        let kind = match value {
            Value::Empty => CellKind::Empty,
            Value::Number(_) => CellKind::Number,
            Value::Text(_) => CellKind::Text,
            Value::Bool(_) => CellKind::Boolean,
            Value::Error(_) => CellKind::Error,
        };
        let error = match value {
            Value::Error(e) => Some(note.unwrap_or_else(|| e.description().to_string())),
            _ => None,
        };
        Self { text: value.display(), kind, error }
    }
}

/// Summary of the numbers in the selection, for the status bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SelectionStats {
    /// Non-empty cells.
    pub count: usize,
    /// Cells holding a finite number.
    pub numeric: usize,
    pub sum: f64,
    pub min: f64,
    pub max: f64,
}

impl SelectionStats {
    pub fn average(&self) -> Option<f64> {
        (self.numeric > 0).then(|| self.sum / self.numeric as f64)
    }
}

#[derive(Debug, Clone, PartialEq)]
struct CellChange {
    sheet: String,
    col: u32,
    row: u32,
    before: CellInput,
    after: CellInput,
}

/// A sheet's rules before and after a change (filter, validation, formats).
#[derive(Debug, Clone, PartialEq)]
struct RuleChange {
    sheet: String,
    before: SheetRules,
    after: SheetRules,
}

/// A cell's, column's or row's style id before and after a change.
#[derive(Debug, Clone, PartialEq)]
struct FormatChange {
    sheet: String,
    key: FmtKey,
    before: u32,
    after: u32,
}

/// A sheet's layout (widths, heights, merges, panes, pictures) before and after.
#[derive(Debug, Clone, PartialEq)]
struct LayoutChange {
    sheet: String,
    before: SheetLayout,
    after: SheetLayout,
}

/// Everything one undoable step writes to the current sheet.
#[derive(Debug, Default)]
pub(crate) struct Step {
    pub cells: Vec<(u32, u32, CellInput)>,
    pub rules: Option<SheetRules>,
    pub formats: Vec<(FmtKey, u32)>,
    pub layout: Option<SheetLayout>,
}

/// The whole workbook as it was on the other side of a step that moved
/// cells around (inserting or deleting rows and columns). Undo and redo
/// swap it with the current one.
#[derive(Clone)]
struct BookSwap(std::rc::Rc<RefCell<Workbook>>, &'static str, usize);

impl PartialEq for BookSwap {
    fn eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for BookSwap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BookSwap({})", self.1)
    }
}

/// How many row and column inserts and deletes undo keeps (each holds a
/// copy of the workbook).
const BOOK_UNDO_LIMIT: usize = 12;

/// ...and together they never hold more than this many cells (the newest
/// step is always kept), so a huge workbook does not pile up copies.
const BOOK_UNDO_CELLS: usize = 2_000_000;

/// One undoable step: every cell it touched, with old and new content.
#[derive(Debug, Clone, Default, PartialEq)]
struct Edit {
    changes: Vec<CellChange>,
    rules: Vec<RuleChange>,
    formats: Vec<FormatChange>,
    layouts: Vec<LayoutChange>,
    book: Option<BookSwap>,
    /// Where the cursor was, so undo can bring the user back to it.
    cursor: (u32, u32),
}

impl Edit {
    fn is_empty(&self) -> bool {
        self.changes.is_empty() && self.rules.is_empty() && self.formats.is_empty() && self.layouts.is_empty() && self.book.is_none()
    }

    /// Drop what this step did to `sheet`; true if nothing is left.
    fn forget_sheet(&mut self, sheet: &str) -> bool {
        self.changes.retain(|c| c.sheet != sheet);
        self.rules.retain(|c| c.sheet != sheet);
        self.formats.retain(|c| c.sheet != sheet);
        self.layouts.retain(|c| c.sheet != sheet);
        self.is_empty()
    }

    fn rename_sheet(&mut self, old: &str, new: &str) {
        let fix = |s: &mut String| {
            if s == old {
                *s = new.to_string();
            }
        };
        self.changes.iter_mut().for_each(|c| fix(&mut c.sheet));
        self.rules.iter_mut().for_each(|c| fix(&mut c.sheet));
        self.formats.iter_mut().for_each(|c| fix(&mut c.sheet));
        self.layouts.iter_mut().for_each(|c| fix(&mut c.sheet));
    }

    fn sheets(&self) -> impl Iterator<Item = &String> {
        self.changes
            .iter()
            .map(|c| &c.sheet)
            .chain(self.rules.iter().map(|c| &c.sheet))
            .chain(self.formats.iter().map(|c| &c.sheet))
            .chain(self.layouts.iter().map(|c| &c.sheet))
    }

    fn summary(&self, verb: &str) -> String {
        if let Some(b) = &self.book {
            return format!("{} ({})", verb, b.1);
        }
        let n = self.changes.len();
        if n == 0 && self.rules.is_empty() {
            return match (self.formats.is_empty(), self.layouts.is_empty()) {
                (false, true) => format!("{} (formatting)", verb),
                (true, false) => format!("{} (layout)", verb),
                _ => format!("{} (formatting and layout)", verb),
            };
        }
        match (n, self.rules.is_empty()) {
            (0, false) => format!("{} (filter, rules or formats)", verb),
            (n, true) => format!("{} ({} cell{})", verb, n, plural(n)),
            (n, false) => format!("{} ({} cell{} and sheet rules)", verb, n, plural(n)),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AppState {
    pub workbook: Workbook,
    pub sheet_name: String,
    pub file_path: Option<PathBuf>,
    /// The active cell: where typing goes.
    pub cursor_col: u32,
    pub cursor_row: u32,
    /// The other corner of the selection. Equal to the cursor when one cell is selected.
    pub sel_end: (u32, u32),
    pub editing: bool,
    pub edit_buffer: String,
    pub command_mode: bool,
    pub command_buffer: String,
    pub status_message: String,
    pub should_quit: bool,
    /// Changes not yet saved.
    pub dirty: bool,
    /// Internal clipboard (TSV), used when the front-end has no system clipboard.
    pub clipboard: String,
    undo_stack: Vec<Edit>,
    redo_stack: Vec<Edit>,
    /// The user's preferences. Change them through [`AppState::set_settings`]
    /// or [`AppState::change_setting`] so limits are enforced.
    pub settings: AppSettings,
    /// Where settings are saved; `None` keeps them in memory only (tests).
    settings_path: Option<PathBuf>,
    /// Settings changed since they were last written to disk.
    settings_unsaved: bool,
    /// When the oldest unsaved change was made.
    dirty_since: Option<Instant>,
    /// When auto-save last ran.
    last_autosave: Option<Instant>,
    /// Files already backed up this session (backed up once, before the first overwrite).
    backed_up: HashSet<PathBuf>,
    /// A validation message for the front-end to show (refused or noted entry).
    pub validation_alert: Option<Violation>,
    /// An entry a "warning" validation rule questioned, waiting for the user.
    pub pending_entry: Option<PendingEntry>,
    /// Pivot tables made in this session (refreshable).
    pub pivots: Vec<Pivot>,
    /// Conditional-format statistics, kept between frames.
    formatter: RefCell<Formatter>,
    /// Why the last change was refused by protection, for a front-end to
    /// show (cleared by the front-end).
    pub protection_alert: Option<String>,
    /// Trace arrows being shown.
    pub trace: Option<TraceView>,
    /// A formula being evaluated step by step.
    pub evaluation: Option<Evaluation>,
    /// The result of comparing with a snapshot or file.
    pub diff_view: Option<DiffView>,
}

/// What carries over when a different workbook is opened in the same window.
struct Carry {
    clipboard: String,
    settings: AppSettings,
    settings_path: Option<PathBuf>,
    settings_unsaved: bool,
    backed_up: HashSet<PathBuf>,
}

impl AppState {
    pub fn new(workbook: Workbook, sheet_name: String) -> Self {
        Self {
            workbook,
            sheet_name,
            file_path: None,
            cursor_col: 0,
            cursor_row: 0,
            sel_end: (0, 0),
            editing: false,
            edit_buffer: String::new(),
            command_mode: false,
            command_buffer: String::new(),
            status_message: "Ready".to_string(),
            should_quit: false,
            dirty: false,
            clipboard: String::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            settings: AppSettings::default(),
            settings_path: None,
            settings_unsaved: false,
            dirty_since: None,
            last_autosave: None,
            backed_up: HashSet::new(),
            validation_alert: None,
            pending_entry: None,
            pivots: Vec::new(),
            formatter: RefCell::new(Formatter::new()),
            protection_alert: None,
            trace: None,
            evaluation: None,
            diff_view: None,
        }
    }

    /// How a front-end starts: load the user's settings, open `file` if
    /// given, and put anything worth knowing (settings problems, recovered
    /// work, a file that would not open) in the status line.
    pub fn startup(file: Option<&Path>) -> Self {
        Self::startup_with(file, None)
    }

    /// [`startup`](Self::startup) with a settings file of the user's choice
    /// (`--config`); `None` uses the standard one.
    pub fn startup_with(file: Option<&Path>, config: Option<&Path>) -> Self {
        let mut state = Self::new(Workbook::new(), "Sheet1".to_string());
        let mut notes = state.load_settings(crate::settings::config_path(config));
        if let Some(path) = file
            && let Err(e) = state.open_in_place(path)
        {
            notes.insert(0, format!("Could not open {}: {}", path.display(), e));
        }
        let leftovers = state.leftover_recovery();
        if let Some(first) = leftovers.first() {
            let folder = first.parent().unwrap_or(first);
            notes.push(format!(
                "{} unsaved workbook{} recovered in {}",
                leftovers.len(),
                plural(leftovers.len()),
                folder.display()
            ));
        }
        if !notes.is_empty() {
            state.status_message = notes.join(" · ");
        }
        state
    }

    /// Open a file into a new state (CSV, or every sheet of an xlsx/xls/ods
    /// file) with default settings.
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::open_with(path, &AppSettings::default())
    }

    fn open_with(path: &Path, settings: &AppSettings) -> Result<Self, String> {
        let loaded = io::load(path, &settings.file_parse_rules())?;
        let sheet_name = loaded.workbook.visible_sheet_names().first().cloned().unwrap_or_else(|| "Sheet1".into());
        let mut state = Self::new(loaded.workbook, sheet_name);
        state.file_path = Some(path.to_path_buf());
        state.workbook.set_base_dir(path.parent());
        state.status_message = std::iter::once(format!("Opened {}", path.display())).chain(loaded.notes).collect::<Vec<_>>().join(" · ");
        Ok(state)
    }

    /// Replace this state with the contents of a file, keeping nothing of
    /// the old workbook (settings and clipboard stay).
    pub fn open_in_place(&mut self, path: &Path) -> Result<(), String> {
        let opened = Self::open_with(path, &self.settings)?;
        let carry = self.take_carry();
        *self = opened;
        self.restore_carry(carry);
        Ok(())
    }

    pub fn new_workbook(&mut self) {
        let carry = self.take_carry();
        *self = Self::new(Workbook::new(), "Sheet1".to_string());
        self.restore_carry(carry);
        self.status_message = "New workbook".to_string();
    }

    fn take_carry(&mut self) -> Carry {
        Carry {
            clipboard: std::mem::take(&mut self.clipboard),
            settings: self.settings.clone(),
            settings_path: self.settings_path.take(),
            settings_unsaved: self.settings_unsaved,
            backed_up: std::mem::take(&mut self.backed_up),
        }
    }

    fn restore_carry(&mut self, carry: Carry) {
        self.clipboard = carry.clipboard;
        self.settings = carry.settings;
        self.settings_path = carry.settings_path;
        self.settings_unsaved = carry.settings_unsaved;
        self.backed_up = carry.backed_up;
    }

    /// Short file name for title bars.
    pub fn file_label(&self) -> String {
        self.file_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".to_string())
    }

    // ---------------------------------------------------------------- reading

    pub fn raw_cell_text(&self, col: u32, row: u32) -> String {
        if self.formula_concealed(col, row) {
            return String::new();
        }
        let Some(sheet) = self.workbook.get_sheet(&self.sheet_name) else { return String::new() };
        let input = sheet.get_input(col, row);
        // Dates, times and percentages are edited the way they were typed.
        if let CellInput::Number(n) = input
            && let Some(code) = self.cell_format(col, row).num_fmt.as_deref()
            && let Some(text) = edit_text_for_format(*n, code)
        {
            return text;
        }
        input.edit_text_with(&self.settings.parse_rules())
    }

    pub fn cell_value(&self, col: u32, row: u32) -> Value {
        self.workbook.value(&self.sheet_name, col, row)
    }

    pub fn cell_view(&self, col: u32, row: u32) -> CellView {
        let note = self
            .workbook
            .input(&self.sheet_name, col, row)
            .as_formula()
            .and_then(|f| f.error())
            .map(|e| format!("Formula error: {}", e));
        let value = self.cell_value(col, row);
        let mut view = CellView::from_value(&value, note);
        if let Value::Number(n) = value {
            view.text = self.formatted_number(n, self.cell_format(col, row)).unwrap_or_else(|| self.settings.regional.format_number(n));
        }
        view
    }

    /// A number shown with the user's regional settings.
    pub fn format_number(&self, n: f64) -> String {
        self.settings.regional.format_number(n)
    }

    /// The text a cell shows (errors shortened, e.g. `#CIRC!`).
    pub fn cell_display(&self, col: u32, row: u32) -> String {
        self.cell_view(col, row).text
    }

    /// Largest (col, row) holding data on the current sheet.
    pub fn used_extent(&self) -> Option<(u32, u32)> {
        self.workbook.used_extent(&self.sheet_name)
    }

    fn is_filled(&self, col: u32, row: u32) -> bool {
        self.workbook
            .get_sheet(&self.sheet_name)
            .is_some_and(|s| *s.get_input(col, row) != CellInput::Empty)
    }

    // -------------------------------------------------------------- selection

    pub fn cursor(&self) -> (u32, u32) {
        (self.cursor_col, self.cursor_row)
    }

    /// Selection as ((min_col, min_row), (max_col, max_row)).
    pub fn selection(&self) -> ((u32, u32), (u32, u32)) {
        let (ac, ar) = self.cursor();
        let (ec, er) = self.sel_end;
        ((ac.min(ec), ar.min(er)), (ac.max(ec), ar.max(er)))
    }

    pub fn has_range(&self) -> bool {
        self.sel_end != self.cursor()
    }

    pub fn in_selection(&self, col: u32, row: u32) -> bool {
        let ((c0, r0), (c1, r1)) = self.selection();
        (c0..=c1).contains(&col) && (r0..=r1).contains(&row)
    }

    /// Selection clipped to cells that hold data (whole-column selections
    /// would otherwise reach row 100000).
    fn selection_clipped(&self) -> Option<((u32, u32), (u32, u32))> {
        let ((c0, r0), (c1, r1)) = self.selection();
        let (uc, ur) = self.used_extent()?;
        if c0 > uc || r0 > ur {
            return None;
        }
        Some(((c0, r0), (c1.min(uc), r1.min(ur))))
    }

    /// The selection as a reference: `B2` or `B2:D9`.
    pub fn selection_ref(&self) -> String {
        let ((c0, r0), (c1, r1)) = self.selection();
        if (c0, r0) == (c1, r1) {
            cell_name(c0, r0)
        } else {
            format!("{}:{}", cell_name(c0, r0), cell_name(c1, r1))
        }
    }

    /// Move the cursor to a cell and collapse the selection onto it.
    /// Commits a pending edit first.
    pub fn select_cell(&mut self, col: u32, row: u32) {
        if self.editing && !self.commit_edit() {
            return;
        }
        self.cursor_col = col.min(MAX_COL);
        self.cursor_row = row.min(MAX_ROW);
        self.sel_end = self.cursor();
    }

    /// Move the far corner of the selection, keeping the active cell.
    pub fn extend_to(&mut self, col: u32, row: u32) {
        if self.editing && !self.commit_edit() {
            return;
        }
        self.sel_end = (col.min(MAX_COL), row.min(MAX_ROW));
    }

    pub fn move_cursor(&mut self, d_col: i32, d_row: i32) {
        let (mut col, mut row) = self.cursor();
        // Leave a merged cell from its far side, as Excel does.
        if let Some(m) = self.merge_at(col, row) {
            col = if d_col > 0 { m.c1 } else if d_col < 0 { m.c0 } else { col };
            row = if d_row > 0 { m.r1 } else if d_row < 0 { m.r0 } else { row };
        }
        let col = col.saturating_add_signed(d_col).min(MAX_COL);
        let row = self.step_rows(row, d_row);
        // Entering one lands on its top-left cell, which holds the value.
        match self.merge_at(col, row) {
            Some(m) => self.select_cell(m.c0, m.r0),
            None => self.select_cell(col, row),
        }
    }

    pub fn extend_selection(&mut self, d_col: i32, d_row: i32) {
        let (c, r) = self.sel_end;
        let row = self.step_rows(r, d_row);
        self.extend_to(c.saturating_add_signed(d_col), row);
    }

    /// Move `d` rows from `row`, not counting hidden rows (stays put if
    /// every row that way is hidden).
    fn step_rows(&self, row: u32, d: i32) -> u32 {
        let Some(rules) = self.workbook.sheet_rules(&self.sheet_name).filter(|r| !r.filtered_rows.is_empty() || !r.hidden_rows.is_empty()) else {
            return row.saturating_add_signed(d).min(MAX_ROW);
        };
        let mut at = row;
        for _ in 0..d.unsigned_abs() {
            let mut next = at;
            loop {
                let Some(n) = (if d > 0 { next.checked_add(1).filter(|&n| n <= MAX_ROW) } else { next.checked_sub(1) }) else {
                    return at;
                };
                next = n;
                if !rules.row_hidden(next) {
                    break;
                }
            }
            at = next;
        }
        at
    }

    /// Is a row of the current sheet hidden (filtered out or hidden by hand)?
    pub fn row_hidden(&self, row: u32) -> bool {
        self.workbook.row_hidden(&self.sheet_name, row)
    }

    /// Hidden rows of the current sheet, ascending (for the grid).
    pub fn hidden_rows(&self) -> Vec<u32> {
        self.workbook.sheet_rules(&self.sheet_name).map(SheetRules::all_hidden_rows).unwrap_or_default()
    }

    pub fn select_column(&mut self, col: u32) {
        self.select_cell(col, 0);
        self.sel_end = (col.min(MAX_COL), MAX_ROW);
    }

    pub fn select_row(&mut self, row: u32) {
        self.select_cell(0, row);
        self.sel_end = (MAX_COL, row.min(MAX_ROW));
    }

    pub fn select_all(&mut self) {
        self.select_cell(0, 0);
        self.sel_end = (MAX_COL, MAX_ROW);
    }

    /// Where Ctrl+Arrow lands from `from`: the edge of the current block of
    /// data, or the start of the next block, like other spreadsheets.
    fn jump_target(&self, from: (u32, u32), d_col: i32, d_row: i32) -> (u32, u32) {
        let (max_c, max_r) = self.used_extent().unwrap_or((0, 0));
        let limit = (max_c.max(from.0), max_r.max(from.1));
        let step = |(c, r): (u32, u32)| -> Option<(u32, u32)> {
            let nc = c.checked_add_signed(d_col)?;
            let nr = r.checked_add_signed(d_row)?;
            (nc <= limit.0 && nr <= limit.1).then_some((nc, nr))
        };
        let Some(first) = step(from) else {
            return from;
        };
        let mut pos = first;
        if self.is_filled(from.0, from.1) && self.is_filled(first.0, first.1) {
            // Run to the last filled cell of this block.
            while let Some(next) = step(pos) {
                if !self.is_filled(next.0, next.1) {
                    break;
                }
                pos = next;
            }
        } else {
            // Skip blanks up to the next filled cell (or the edge of the data).
            while !self.is_filled(pos.0, pos.1) {
                match step(pos) {
                    Some(next) => pos = next,
                    None => break,
                }
            }
        }
        pos
    }

    pub fn jump(&mut self, d_col: i32, d_row: i32) {
        let (c, r) = self.jump_target(self.cursor(), d_col, d_row);
        self.select_cell(c, r);
    }

    pub fn jump_extend(&mut self, d_col: i32, d_row: i32) {
        let (c, r) = self.jump_target(self.sel_end, d_col, d_row);
        self.extend_to(c, r);
    }

    /// Go to what the user typed: a reference (`B12`, `b12`, `A1:C5`), a
    /// defined name, or a table.
    pub fn goto(&mut self, reference: &str) -> Result<(), String> {
        if let Some((sheet, b)) = self.workbook.name_target(reference.trim(), &self.sheet_name) {
            if sheet != self.sheet_name {
                self.switch_sheet(&sheet)?;
            }
            self.select_cell(b.c0, b.r0);
            self.extend_to(b.c1, b.r1);
            return Ok(());
        }
        let reference = reference.trim().to_ascii_uppercase();
        let mut parts = reference.splitn(2, ':');
        let parse = |s: &str| {
            parse_a1(s.trim().trim_start_matches('$'))
                .map(|a| (a.col, a.row))
                .ok_or_else(|| format!("Not a cell reference: {}", s.trim()))
        };
        let start = parse(parts.next().unwrap_or(""))?;
        self.select_cell(start.0, start.1);
        if let Some(end) = parts.next() {
            let end = parse(end)?;
            self.extend_to(end.0, end.1);
        }
        Ok(())
    }

    /// The name box: go to a reference or name; a new valid name is given
    /// to the selection instead, as in Excel.
    pub fn name_box_submit(&mut self, text: &str) -> Result<(), String> {
        let text = text.trim();
        if self.goto(text).is_ok() {
            return Ok(());
        }
        if validate_name(text).is_ok() {
            return self.name_selection(text);
        }
        Err(format!("'{}' is not a cell, range or name", text))
    }

    // ----------------------------------------------------------------- editing

    /// Begin editing the active cell with its current content.
    pub fn start_edit(&mut self) {
        if self.refuse_locked_cell() {
            return;
        }
        self.edit_buffer = self.raw_cell_text(self.cursor_col, self.cursor_row);
        self.editing = true;
        self.command_mode = false;
    }

    /// Begin editing the active cell, replacing its content with `text`
    /// (what happens when the user just starts typing).
    pub fn start_edit_with(&mut self, text: &str) {
        if self.refuse_locked_cell() {
            return;
        }
        self.edit_buffer = text.to_string();
        self.editing = true;
        self.command_mode = false;
    }

    /// Write the edit buffer into the active cell. Returns `false` when a
    /// validation rule refused the entry or asks for confirmation (editing
    /// then goes on; see [`AppState::pending_entry`]).
    pub fn commit_edit(&mut self) -> bool {
        if !self.editing {
            return true;
        }
        let (col, row) = self.cursor();
        let text = self.edit_buffer.clone();
        if text == self.raw_cell_text(col, row) {
            self.editing = false;
            self.edit_buffer.clear();
            return true;
        }
        // Started some other way (the formula bar): the change is dropped.
        if self.refuse_locked_cell() {
            self.editing = false;
            self.edit_buffer.clear();
            return true;
        }
        if !self.validate_entry(col, row, &text) {
            return false;
        }
        self.editing = false;
        self.edit_buffer.clear();
        self.set_cell_text(col, row, &text);
        if self.validation_alert.is_none() {
            self.status_message = format!("Updated {}", cell_name(col, row));
        }
        true
    }

    /// Commit and move by a fixed step (arrow keys while typing).
    pub fn commit_and_move(&mut self, d_col: i32, d_row: i32) {
        if self.commit_edit() {
            self.move_cursor(d_col, d_row);
        }
    }

    /// Enter (or Shift+Enter with `reverse`): commit any edit and move as the
    /// "Enter moves" setting says.
    pub fn press_enter(&mut self, reverse: bool) {
        let (dc, dr) = self.settings.enter_step(reverse);
        self.commit_and_move(dc, dr);
    }

    /// Tab (or Shift+Tab): commit any edit and move as the "Tab moves" setting says.
    pub fn press_tab(&mut self, reverse: bool) {
        let (dc, dr) = self.settings.tab_step(reverse);
        self.commit_and_move(dc, dr);
    }

    pub fn cancel_edit(&mut self) {
        if self.editing {
            self.editing = false;
            self.edit_buffer.clear();
            self.status_message = "Edit cancelled".to_string();
        }
    }

    /// Set one cell from user text (`=` starts a formula). Undoable.
    pub fn set_cell_text(&mut self, col: u32, row: u32, text: &str) {
        // A refusal is reported in the status line.
        let _ = self.store_typed(col, row, text);
    }

    /// Clear every cell in the selection. Undoable.
    pub fn clear_selection(&mut self) {
        let ((c0, r0), (c1, r1)) = self.selection();
        let cells: Vec<(u32, u32, CellInput)> = self
            .workbook
            .get_sheet(&self.sheet_name)
            .map(|s| {
                s.iter_cells()
                    .filter(|((c, r), _)| (c0..=c1).contains(c) && (r0..=r1).contains(r) && !s.rules().filtered_rows.contains(r))
                    .map(|(&(c, r), _)| (c, r, CellInput::Empty))
                    .collect()
            })
            .unwrap_or_default();
        let n = cells.len();
        if self.apply(cells).is_err() {
            return;
        }
        self.status_message = match n {
            0 => "Nothing to clear".to_string(),
            1 => "Cleared 1 cell".to_string(),
            n => format!("Cleared {} cells", n),
        };
    }

    /// Clear the active cell only.
    pub fn clear_current_cell(&mut self) {
        let (c, r) = self.cursor();
        if self.apply(vec![(c, r, CellInput::Empty)]).is_err() {
            return;
        }
        self.status_message = "Cell cleared".to_string();
    }

    /// Write a batch of cells on the current sheet as one undo step.
    fn apply(&mut self, cells: Vec<(u32, u32, CellInput)>) -> Result<(), String> {
        self.apply_with_rules(cells, None)
    }

    /// Write cells and (optionally) new rules for the current sheet as one
    /// undo step.
    /// Refused (with the reason in the status line) when protection forbids it.
    fn apply_with_rules(&mut self, cells: Vec<(u32, u32, CellInput)>, rules: Option<SheetRules>) -> Result<(), String> {
        self.apply_step(Step { cells, rules, ..Step::default() })
    }

    /// Write cells, rules, formats and layout of the current sheet as one
    /// undo step. Refused (with the reason in the status line) when
    /// protection forbids it.
    pub(crate) fn apply_step(&mut self, step: Step) -> Result<(), String> {
        let Step { cells, rules, formats, layout } = step;
        let checked = self
            .check_protection(&cells, rules.as_ref())
            .and_then(|()| self.check_look_change(&self.sheet_name, !formats.is_empty(), layout.as_ref()));
        if let Err(e) = checked {
            self.status_message = e.clone();
            return Err(e);
        }
        // Arrows and step-by-step views describe the old contents.
        self.trace = None;
        self.evaluation = None;
        let sheet_name = self.sheet_name.clone();
        let mut edit = Edit { cursor: (self.cursor_col, self.cursor_row), ..Edit::default() };
        if let Some(after) = rules {
            let before = self.workbook.sheet_rules(&sheet_name).cloned().unwrap_or_default();
            if before != after {
                if let Err(e) = self.workbook.set_sheet_rules(&sheet_name, after.clone()) {
                    self.status_message = e.clone();
                    return Err(e);
                }
                edit.rules.push(RuleChange { sheet: sheet_name.clone(), before, after });
            }
        }
        if let Some(after) = layout {
            let before = self.workbook.layout(&sheet_name).cloned().unwrap_or_default();
            if before != after {
                self.workbook.set_layout(&sheet_name, after.clone())?;
                edit.layouts.push(LayoutChange { sheet: sheet_name.clone(), before, after });
            }
        }
        if !formats.is_empty() {
            let current = self.workbook.sheet_formats(&sheet_name).cloned().unwrap_or_default();
            let mut writes = Vec::with_capacity(formats.len());
            for (key, after) in formats {
                let before = current.get(key);
                if before != after {
                    writes.push((key, after));
                    edit.formats.push(FormatChange { sheet: sheet_name.clone(), key, before, after });
                }
            }
            self.workbook.set_formats(&sheet_name, &writes)?;
        }
        let mut writes = Vec::new();
        for (col, row, after) in cells {
            let before = self.workbook.input(&sheet_name, col, row).clone();
            if before == after {
                continue;
            }
            writes.push((col, row, after.clone()));
            edit.changes.push(CellChange { sheet: sheet_name.clone(), col, row, before, after });
        }
        if let Err(e) = self.workbook.set_cells(&sheet_name, writes) {
            self.status_message = e.clone();
            return Err(e);
        }
        if !edit.is_empty() {
            self.undo_stack.push(edit);
            self.redo_stack.clear();
            self.mark_dirty();
        }
        Ok(())
    }

    // --------------------------------------------------------------- undo/redo

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Would replaying `edit` break protection added since?
    fn replay_allowed(&mut self, edit: &Edit, backwards: bool) -> bool {
        if edit.book.is_some() && (self.workbook.structure_lock().is_some() || self.workbook.sheet_names().iter().any(|s| self.workbook.get_sheet(s).is_some_and(|s| s.protection().is_some()))) {
            self.status_message = format!("Cannot {}: unprotect the sheets first", if backwards { "undo" } else { "redo" });
            return false;
        }
        let cells: Vec<(String, u32, u32, CellInput)> = edit
            .changes
            .iter()
            .map(|c| (c.sheet.clone(), c.col, c.row, if backwards { c.before.clone() } else { c.after.clone() }))
            .collect();
        let rules: Vec<(String, SheetRules)> =
            edit.rules.iter().map(|r| (r.sheet.clone(), if backwards { r.before.clone() } else { r.after.clone() })).collect();
        let looks = edit.sheets().all(|sheet| {
            let layout = edit.layouts.iter().find(|l| l.sheet == *sheet).map(|l| if backwards { &l.before } else { &l.after });
            self.check_look_change(sheet, edit.formats.iter().any(|f| f.sheet == *sheet), layout).is_ok()
        });
        let checked = self.check_replay(&cells, &rules).and_then(|()| {
            if looks { Ok(()) } else { Err("the sheet is protected against formatting".to_string()) }
        });
        match checked {
            Ok(()) => true,
            Err(e) => {
                self.status_message = format!("Cannot {}: {}", if backwards { "undo" } else { "redo" }, e);
                false
            }
        }
    }

    pub fn undo(&mut self) {
        self.cancel_edit();
        if let Some(edit) = self.undo_stack.last().cloned()
            && !self.replay_allowed(&edit, true)
        {
            return;
        }
        match self.undo_stack.pop() {
            Some(edit) => {
                self.replay(&edit, true);
                self.status_message = edit.summary("Undo");
                self.redo_stack.push(edit);
            }
            None => self.status_message = "Nothing to undo".to_string(),
        }
    }

    pub fn redo(&mut self) {
        self.cancel_edit();
        if let Some(edit) = self.redo_stack.last().cloned()
            && !self.replay_allowed(&edit, false)
        {
            return;
        }
        match self.redo_stack.pop() {
            Some(edit) => {
                self.replay(&edit, false);
                self.status_message = edit.summary("Redo");
                self.undo_stack.push(edit);
            }
            None => self.status_message = "Nothing to redo".to_string(),
        }
    }

    fn replay(&mut self, edit: &Edit, backwards: bool) {
        if let Some(book) = &edit.book {
            let mut other = book.0.borrow_mut();
            std::mem::swap(&mut self.workbook, &mut *other);
            // Caches keyed by the generation must not mistake one for the other.
            let g = self.workbook.generation().max(other.generation()) + 1;
            self.workbook.set_generation(g);
            drop(other);
            self.trace = None;
            self.evaluation = None;
            if !self.workbook.has_sheet(&self.sheet_name) {
                self.show_some_visible_sheet();
            }
            let (c, r) = edit.cursor;
            self.select_cell(c, r);
            self.mark_dirty();
            return;
        }
        // Group by sheet so each sheet recalculates once.
        type SheetCells<'a> = (&'a str, Vec<(u32, u32, CellInput)>);
        let mut by_sheet: Vec<SheetCells> = Vec::new();
        for ch in &edit.changes {
            let value = if backwards { ch.before.clone() } else { ch.after.clone() };
            match by_sheet.iter_mut().find(|(s, _)| *s == ch.sheet) {
                Some((_, cells)) => cells.push((ch.col, ch.row, value)),
                None => by_sheet.push((&ch.sheet, vec![(ch.col, ch.row, value)])),
            }
        }
        for (sheet, cells) in by_sheet {
            // A sheet deleted since the edit is skipped.
            let _ = self.workbook.set_cells(sheet, cells);
        }
        for ch in &edit.rules {
            let rules = if backwards { ch.before.clone() } else { ch.after.clone() };
            let _ = self.workbook.set_sheet_rules(&ch.sheet, rules);
        }
        for ch in &edit.layouts {
            let layout = if backwards { ch.before.clone() } else { ch.after.clone() };
            let _ = self.workbook.set_layout(&ch.sheet, layout);
        }
        let mut by_sheet: Vec<(&str, Vec<(FmtKey, u32)>)> = Vec::new();
        for ch in &edit.formats {
            let id = if backwards { ch.before } else { ch.after };
            match by_sheet.iter_mut().find(|(s, _)| *s == ch.sheet) {
                Some((_, list)) => list.push((ch.key, id)),
                None => by_sheet.push((&ch.sheet, vec![(ch.key, id)])),
            }
        }
        for (sheet, list) in by_sheet {
            let _ = self.workbook.set_formats(sheet, &list);
        }
        let touched = edit.sheets().next();
        if let Some(sheet) = touched
            && *sheet != self.sheet_name
            && self.workbook.has_sheet(sheet)
        {
            self.sheet_name = sheet.clone();
        }
        let (c, r) = edit.cursor;
        self.cursor_col = c;
        self.cursor_row = r;
        self.sel_end = (c, r);
        self.mark_dirty();
    }

    // --------------------------------------------------------------- clipboard

    /// The selection as tab-separated raw cell text (formulas kept), which
    /// pastes cleanly into other spreadsheets. Also stored internally.
    pub fn copy_selection(&mut self) -> String {
        let text = match self.selection_clipped() {
            None => String::new(),
            Some(((c0, r0), (c1, r1))) => (r0..=r1)
                .filter(|&r| !self.row_filtered(r))
                .map(|r| {
                    (c0..=c1)
                        .map(|c| {
                            // A hidden formula copies as its value.
                            let text = if self.formula_concealed(c, r) { self.cell_display(c, r) } else { self.raw_cell_text(c, r) };
                            text.replace(['\t', '\n', '\r'], " ")
                        })
                        .collect::<Vec<_>>()
                        .join("\t")
                })
                .collect::<Vec<_>>()
                .join("\n"),
        };
        self.clipboard = text.clone();
        let ((c0, r0), (c1, r1)) = self.selection();
        let n = (c1 - c0 + 1) as u64 * (r1 - r0 + 1) as u64;
        self.status_message = format!("Copied {}", if n == 1 { "1 cell".into() } else { self.selection_ref() });
        text
    }

    pub fn cut_selection(&mut self) -> String {
        let text = self.copy_selection();
        self.clear_selection();
        self.status_message = format!("Cut {}", self.selection_ref());
        text
    }

    /// Paste tab-separated text at the active cell as one undo step, and
    /// select what was pasted.
    pub fn paste_text(&mut self, text: &str) {
        let text = text.strip_suffix('\n').unwrap_or(text);
        let text = text.strip_suffix('\r').unwrap_or(text);
        if text.is_empty() {
            self.status_message = "Clipboard is empty".to_string();
            return;
        }
        let (c0, r0) = self.cursor();
        let rules = self.settings.parse_rules();
        let mut cells = Vec::new();
        let (mut max_c, mut max_r) = (c0, r0);
        for (dr, line) in text.split('\n').enumerate() {
            let line = line.strip_suffix('\r').unwrap_or(line);
            for (dc, field) in line.split('\t').enumerate() {
                let (c, r) = (c0 + dc as u32, r0 + dr as u32);
                if c > MAX_COL || r > MAX_ROW {
                    continue;
                }
                cells.push((c, r, CellInput::parse_with(field, &rules)));
                max_c = max_c.max(c);
                max_r = max_r.max(r);
            }
        }
        if self.apply(cells).is_err() {
            return;
        }
        self.sel_end = (max_c, max_r);
        self.status_message = format!("Pasted into {}", self.selection_ref());
    }

    pub fn paste_internal(&mut self) {
        let text = self.clipboard.clone();
        self.paste_text(&text);
    }

    // ------------------------------------------------------------------- stats

    /// Status-bar figures for a multi-cell selection, in Excel's order,
    /// limited to the ones switched on in the display settings.
    pub fn status_summary(&self) -> Vec<(&'static str, String)> {
        let Some(stats) = self.selection_stats().filter(|_| self.has_range()) else {
            return Vec::new();
        };
        let d = &self.settings.display;
        let mut items = Vec::new();
        if let Some(avg) = stats.average()
            && d.status_average
        {
            items.push(("Average", self.format_number(avg)));
        }
        if d.status_count {
            items.push(("Count", stats.count.to_string()));
        }
        if stats.numeric > 0 {
            if d.status_min_max {
                items.push(("Min", self.format_number(stats.min)));
                items.push(("Max", self.format_number(stats.max)));
            }
            if d.status_sum {
                items.push(("Sum", self.format_number(stats.sum)));
            }
        }
        items
    }

    pub fn selection_stats(&self) -> Option<SelectionStats> {
        let ((c0, r0), (c1, r1)) = self.selection();
        let mut stats = SelectionStats {
            count: 0,
            numeric: 0,
            sum: 0.0,
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
        };
        // Spilled values count too, as in Excel.
        for (c, r) in self.workbook.filled_cells(&self.sheet_name, Bounds { c0, r0, c1, r1 }) {
            stats.count += 1;
            if let Value::Number(n) = self.cell_value(c, r)
                && n.is_finite()
            {
                stats.numeric += 1;
                stats.sum += n;
                stats.min = stats.min.min(n);
                stats.max = stats.max.max(n);
            }
        }
        (stats.count > 0).then_some(stats)
    }

    // --------------------------------------------------------------- functions

    /// Start a formula like `=SUM(…)` that works on the selection.
    ///
    /// With a range selected the formula goes in the cell under it (or right
    /// of a single row). With one cell selected it guesses the numbers just
    /// above or left of it, like AutoSum.
    pub fn insert_function(&mut self, name: &str) {
        if self.editing {
            self.commit_edit();
        }
        let ((c0, r0), (c1, r1)) = self.selection();
        let (target, range) = if self.has_range() {
            let (c1, r1) = match self.selection_clipped() {
                Some((_, end)) => end,
                None => (c1, r1),
            };
            let range = format!("{}:{}", cell_name(c0, r0), cell_name(c1, r1));
            let target = if r0 == r1 && c1 > c0 { (c1 + 1, r0) } else { (c0, r1 + 1) };
            (target, range)
        } else {
            (self.cursor(), self.guess_range().unwrap_or_default())
        };
        self.select_cell(target.0.min(MAX_COL), target.1.min(MAX_ROW));
        self.start_edit_with(&format!("={}({})", name, range));
    }

    /// The run of numbers directly above the cursor, else directly left of it.
    fn guess_range(&self) -> Option<String> {
        let (col, row) = self.cursor();
        let is_num = |c: u32, r: u32| matches!(self.cell_value(c, r), Value::Number(_));
        if row > 0 && is_num(col, row - 1) {
            let mut top = row - 1;
            while top > 0 && is_num(col, top - 1) {
                top -= 1;
            }
            return Some(format!("{}:{}", cell_name(col, top), cell_name(col, row - 1)));
        }
        if col > 0 && is_num(col - 1, row) {
            let mut left = col - 1;
            while left > 0 && is_num(left - 1, row) {
                left -= 1;
            }
            return Some(format!("{}:{}", cell_name(left, row), cell_name(col - 1, row)));
        }
        None
    }

    // ------------------------------------------------------------------ sheets

    pub fn switch_sheet(&mut self, name: &str) -> Result<(), String> {
        if self.editing {
            self.commit_edit();
        }
        let sheet = self.workbook.get_sheet(name).ok_or_else(|| format!("Sheet '{}' does not exist", name))?;
        if !sheet.is_visible() {
            return Err(format!("Sheet '{}' is hidden: unhide it first", sheet.name()));
        }
        self.sheet_name = sheet.name().to_string();
        self.sel_end = self.cursor();
        Ok(())
    }

    /// Switch to the visible sheet `offset` tabs away (wrapping).
    pub fn cycle_sheet(&mut self, offset: i32) {
        let names = self.workbook.visible_sheet_names();
        if let Some(i) = names.iter().position(|n| *n == self.sheet_name) {
            let n = names.len() as i32;
            let next = (i as i32 + offset).rem_euclid(n) as usize;
            let _ = self.switch_sheet(&names[next]);
        }
    }

    /// Add `SheetN` with the first free N and switch to it.
    /// Add the next `SheetN` and switch to it. `None` when the workbook's
    /// structure is protected.
    pub fn add_sheet(&mut self) -> Option<String> {
        if let Err(e) = self.check_structure() {
            self.status_message = e.clone();
            self.protection_alert = Some(e);
            return None;
        }
        let name = (1..)
            .map(|i| format!("Sheet{}", i))
            .find(|n| !self.workbook.has_sheet(n))
            .expect("unbounded range");
        self.workbook.add_sheet(&name).expect("unused default sheet name");
        self.forget_book_steps();
        let _ = self.switch_sheet(&name);
        self.mark_dirty();
        self.status_message = format!("Added {}", name);
        Some(name)
    }

    pub fn rename_sheet(&mut self, old: &str, new: &str) -> Result<(), String> {
        self.check_structure()?;
        self.workbook.rename_sheet(old, new)?;
        self.forget_book_steps();
        let new = new.trim();
        if self.sheet_name == old {
            self.sheet_name = new.to_string();
        }
        for edit in self.undo_stack.iter_mut().chain(self.redo_stack.iter_mut()) {
            edit.rename_sheet(old, new);
        }
        self.mark_dirty();
        self.status_message = format!("Renamed '{}' to '{}'", old, new);
        Ok(())
    }

    pub fn delete_sheet(&mut self, name: &str) -> Result<(), String> {
        self.check_structure()?;
        self.workbook.remove_sheet(name)?;
        self.forget_book_steps();
        for stack in [&mut self.undo_stack, &mut self.redo_stack] {
            stack.retain_mut(|edit| !edit.forget_sheet(name));
        }
        if !self.workbook.has_sheet(&self.sheet_name) {
            self.show_some_visible_sheet();
        }
        self.mark_dirty();
        self.status_message = format!("Deleted sheet '{}'", name);
        Ok(())
    }

    /// After the current sheet was hidden or removed: show the first visible one.
    /// Undo steps that swap in a whole workbook would bring back sheets as
    /// they were: after sheets are added, renamed or removed, those steps
    /// (and everything before them) are forgotten.
    fn forget_book_steps(&mut self) {
        if let Some(i) = self.undo_stack.iter().rposition(|e| e.book.is_some()) {
            self.undo_stack.drain(..=i);
        }
        if self.redo_stack.iter().any(|e| e.book.is_some()) {
            self.redo_stack.clear();
        }
    }

    /// Run a change that moves cells (insert or delete rows or columns) as
    /// one undoable step.
    pub(crate) fn book_step(&mut self, what: &'static str, change: impl FnOnce(&mut Workbook) -> Result<(), String>) -> Result<(), String> {
        self.check_book_step()?;
        let before = self.workbook.clone();
        change(&mut self.workbook)?;
        self.push_book_step(what, before);
        Ok(())
    }

    fn check_book_step(&mut self) -> Result<(), String> {
        if self.editing && !self.commit_edit() {
            return Err("Finish the entry first".to_string());
        }
        if self.workbook.get_sheet(&self.sheet_name).is_some_and(|s| s.protection().is_some()) {
            let e = "The sheet is protected: unprotect it to insert or delete rows and columns".to_string();
            self.protection_alert = Some(e.clone());
            return Err(e);
        }
        Ok(())
    }

    /// Record a step that swapped the whole workbook; `before` is how it was.
    fn push_book_step(&mut self, what: &'static str, before: Workbook) {
        self.trace = None;
        self.evaluation = None;
        let weight = before.cell_total();
        let book = BookSwap(std::rc::Rc::new(RefCell::new(before)), what, weight);
        self.undo_stack.push(Edit { book: Some(book), cursor: (self.cursor_col, self.cursor_row), ..Edit::default() });
        self.redo_stack.clear();
        // Each of these steps keeps a copy of the workbook: keep a few, and
        // fewer when the workbook is big. The newest step is always kept.
        let mut kept = 0usize;
        let mut cells = 0usize;
        let mut cut = None;
        for (i, e) in self.undo_stack.iter().enumerate().rev() {
            let Some(b) = &e.book else { continue };
            if kept >= 1 && (kept >= BOOK_UNDO_LIMIT || cells + b.2 > BOOK_UNDO_CELLS) {
                cut = Some(i);
                break;
            }
            kept += 1;
            cells += b.2;
        }
        if let Some(i) = cut {
            self.undo_stack.drain(..=i);
        }
        self.mark_dirty();
        self.status_message = what.to_string();
    }

    /// Run a script on the workbook, starting on the current sheet, as one
    /// undoable step. On an error nothing changes.
    #[cfg(feature = "scripting")]
    pub fn run_script(&mut self, source: &str) -> Result<crate::script::ScriptRun, String> {
        let mut trial = self.workbook.clone();
        let done = crate::script::run(&mut trial, &self.sheet_name, source)?;
        if done.changed {
            self.check_book_step()?;
            // The old workbook becomes the undo copy: no third copy is made.
            let before = std::mem::replace(&mut self.workbook, trial);
            self.push_book_step("Ran script", before);
            if !self.workbook.has_sheet(&self.sheet_name) {
                self.show_some_visible_sheet();
            }
        }
        self.status_message = if done.changed { "Ran script".into() } else { "Script ran (no changes)".into() };
        Ok(done)
    }

    fn show_some_visible_sheet(&mut self) {
        if let Some(first) = self.workbook.visible_sheet_names().into_iter().next() {
            let _ = self.switch_sheet(&first);
        }
    }

    /// Copy a sheet (cells, tab colour; tables and sheet names too) next to
    /// it and switch to the copy.
    pub fn duplicate_sheet(&mut self, name: &str, new_name: Option<&str>) -> Result<String, String> {
        self.check_structure()?;
        let copy = self.workbook.duplicate_sheet(name, new_name)?;
        self.forget_book_steps();
        self.switch_sheet(&copy)?;
        self.mark_dirty();
        self.status_message = format!("Copied '{}' to '{}'", name, copy);
        Ok(copy)
    }

    /// Move a sheet `offset` tabs left (negative) or right.
    pub fn move_sheet_by(&mut self, name: &str, offset: i32) -> Result<(), String> {
        self.check_structure()?;
        let index = self.workbook.sheet_index(name).ok_or_else(|| format!("Sheet '{}' does not exist", name))?;
        let last = self.workbook.sheet_names().len() as i64 - 1;
        let target = (index as i64 + i64::from(offset)).clamp(0, last) as usize;
        if target != index {
            self.workbook.move_sheet(name, target)?;
        self.forget_book_steps();
            self.mark_dirty();
        }
        Ok(())
    }

    pub fn hide_sheet(&mut self, name: &str) -> Result<(), String> {
        self.check_structure()?;
        self.workbook.set_sheet_visibility(name, Visibility::Hidden)?;
        if !self.workbook.get_sheet(&self.sheet_name).is_some_and(|s| s.is_visible()) {
            self.show_some_visible_sheet();
        }
        self.mark_dirty();
        self.status_message = format!("Hid '{}' (:unhide {} brings it back)", name, name);
        Ok(())
    }

    pub fn unhide_sheet(&mut self, name: &str) -> Result<(), String> {
        self.check_structure()?;
        self.workbook.set_sheet_visibility(name, Visibility::Visible)?;
        self.switch_sheet(name)?;
        self.mark_dirty();
        self.status_message = format!("'{}' is visible again", self.sheet_name);
        Ok(())
    }

    /// Hidden sheets, for an "Unhide" menu.
    pub fn hidden_sheets(&self) -> Vec<String> {
        self.workbook
            .sheet_names()
            .into_iter()
            .filter(|n| self.workbook.get_sheet(n).is_some_and(|s| !s.is_visible()))
            .collect()
    }

    pub fn set_tab_color(&mut self, name: &str, color: Option<[u8; 3]>) -> Result<(), String> {
        self.check_structure()?;
        self.workbook.set_tab_color(name, color)?;
        self.mark_dirty();
        Ok(())
    }

    // ------------------------------------------------------- names and tables

    /// The selection as an absolute reference with its sheet, e.g. `'My Data'!$A$1:$B$5`.
    fn selection_formula(&self) -> String {
        let ((c0, r0), (c1, r1)) = self.selection();
        let abs = |c, r| format!("${}${}", col_label(c), r + 1);
        let sheet = &self.sheet_name;
        let needs_quotes = !sheet.chars().all(|c| c.is_alphanumeric() || c == '_') || parse_a1(sheet).is_some();
        let prefix = if needs_quotes { format!("'{}'", sheet.replace('\'', "''")) } else { sheet.clone() };
        if (c0, r0) == (c1, r1) {
            format!("{}!{}", prefix, abs(c0, r0))
        } else {
            format!("{}!{}:{}", prefix, abs(c0, r0), abs(c1, r1))
        }
    }

    /// Give the selected cells a workbook-wide name.
    pub fn name_selection(&mut self, name: &str) -> Result<(), String> {
        let target = self.selection_formula();
        self.define_name(name, &target)
    }

    /// Define a workbook-wide name for a reference or formula.
    pub fn define_name(&mut self, name: &str, refers_to: &str) -> Result<(), String> {
        self.workbook.define_name(name, None, refers_to, Some(&self.sheet_name))?;
        self.mark_dirty();
        let shown = self.workbook.names().into_iter().find(|n| n.name.eq_ignore_ascii_case(name) && n.scope.is_none());
        self.status_message = format!("{} = {}", name.trim(), shown.map(|n| n.refers_to).unwrap_or_default());
        Ok(())
    }

    /// Remove a name: the sheet-level one on this sheet if there is one, else the workbook one.
    pub fn delete_name(&mut self, name: &str) -> Result<(), String> {
        let local = self.workbook.names().iter().any(|n| n.scope.as_deref() == Some(&self.sheet_name) && n.name.eq_ignore_ascii_case(name));
        let scope = local.then(|| self.sheet_name.clone());
        self.workbook.delete_name(name, scope.as_deref())?;
        self.mark_dirty();
        self.status_message = format!("Removed the name {}", name);
        Ok(())
    }

    /// Make the selection a table; its first row holds the headers.
    pub fn table_from_selection(&mut self, name: &str) -> Result<(), String> {
        let ((c0, r0), (c1, r1)) = self.selection();
        let bounds = Bounds { c0, r0, c1, r1 };
        let headers_before: Vec<CellInput> = (c0..=c1).map(|c| self.workbook.input(&self.sheet_name, c, r0).clone()).collect();
        self.workbook.add_table(name, &self.sheet_name, bounds, false)?;
        let filled = (c0..=c1).zip(&headers_before).any(|(c, before)| self.workbook.input(&self.sheet_name, c, r0) != before);
        self.mark_dirty();
        self.status_message = format!(
            "Table {} ({}). Use {}[Column] in formulas{}",
            name.trim(),
            self.selection_ref(),
            name.trim(),
            if filled { "; blank or repeated headers were filled in" } else { "" }
        );
        Ok(())
    }

    pub fn remove_table(&mut self, name: &str) -> Result<(), String> {
        self.workbook.remove_table(name)?;
        self.mark_dirty();
        self.status_message = format!("{} is no longer a table (its cells are kept)", name);
        Ok(())
    }

    // ------------------------------------------------------------------- files

    /// Save in the format the file name gives (xlsx, ods, csv, tsv, json…).
    /// `None` reuses the open file's path. A save that holds the whole
    /// workbook clears the unsaved-changes flag; an export (values only, JSON,
    /// or one sheet of several in a CSV) does not.
    pub fn save(&mut self, path: Option<PathBuf>, mode: ExportMode) -> Result<PathBuf, String> {
        let target = path
            .or_else(|| self.file_path.clone())
            .ok_or_else(|| "No file name yet: give one, e.g. :w data.xlsx".to_string())?;
        let format = FileFormat::from_path(&target);
        // Overwriting a spreadsheet made elsewhere drops its formatting: say so once.
        let replaces_spreadsheet = format.is_some_and(FileFormat::keeps_workbook)
            && target.exists()
            && !self.backed_up.contains(&target);
        let backup_note = self.backup_before_overwrite(&target);
        let saved = io::save(&self.workbook, &self.sheet_name, &target, mode)?;
        let mut notes = saved.notes;
        if replaces_spreadsheet && backup_note.is_none() && self.backed_up.contains(&target) {
            notes.push("cell formatting is not kept; the previous file is in the backup folder".to_string());
        }
        if saved.complete {
            let label = self.file_label();
            self.file_path = Some(target.clone());
            self.workbook.set_base_dir(target.parent());
            self.dirty = false;
            self.dirty_since = None;
            // The work is safely in the file: the recovery copy is no longer needed.
            if let Some(dir) = self.settings.saving.recovery_dir() {
                backup::clear_recovery(&dir, &label);
            }
        } else if self.file_path.is_none() && mode == ExportMode::Raw && format.is_some_and(FileFormat::is_delimited) {
            self.file_path = Some(target.clone());
        }
        if let Some(note) = backup_note {
            self.status_message = note;
            return Ok(target);
        }
        let verb = if saved.complete { "Saved" } else { "Exported" };
        let values = if mode == ExportMode::Evaluated { " (values)" } else { "" };
        self.status_message = std::iter::once(format!("{} {}{}", verb, target.display(), values))
            .chain(notes)
            .collect::<Vec<_>>()
            .join(" · ");
        Ok(target)
    }

    /// Before `target` is overwritten for the first time this session, copy
    /// the old version to the backup folder. Returns a message on failure;
    /// a failed backup never blocks saving.
    fn backup_before_overwrite(&mut self, target: &Path) -> Option<String> {
        let saving = &self.settings.saving;
        if !saving.keep_backups || self.backed_up.contains(target) {
            return None;
        }
        let dir = saving.backup_dir()?;
        match backup::backup_file(target, &dir, saving.backups_to_keep, SystemTime::now()) {
            Ok(_) => {
                self.backed_up.insert(target.to_path_buf());
                None
            }
            Err(e) => Some(format!("Saved, but the backup failed: {}", e)),
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.dirty_since.get_or_insert_with(Instant::now);
    }

    /// Can auto-save write straight into the open file? Only a CSV/TSV
    /// holding the whole workbook. Anything else would lose sheets, or (for
    /// spreadsheet files from elsewhere) formatting the user did not agree to lose.
    fn autosave_in_place(&self) -> bool {
        self.workbook.sheet_names().len() == 1
            && self
                .file_path
                .as_deref()
                .and_then(FileFormat::from_path)
                .is_some_and(FileFormat::is_delimited)
    }

    /// How long until auto-save is due, if it is waiting on anything.
    pub fn autosave_due_in(&self, now: Instant) -> Option<Duration> {
        if !self.settings.saving.autosave || !self.dirty {
            return None;
        }
        let interval = Duration::from_secs(u64::from(self.settings.saving.autosave_interval_secs));
        let since = match (self.dirty_since, self.last_autosave) {
            (Some(d), Some(a)) => d.max(a),
            (Some(d), None) => d,
            (None, Some(a)) => a,
            (None, None) => now,
        };
        Some((since + interval).saturating_duration_since(now))
    }

    /// Call regularly (every frame or every second). When auto-save is due,
    /// saves the open CSV in place, or otherwise writes a recovery copy.
    /// Returns true when it did something.
    pub fn autosave_tick(&mut self, now: Instant) -> bool {
        if self.editing || self.autosave_due_in(now).is_none_or(|left| !left.is_zero()) {
            return false;
        }
        self.last_autosave = Some(now);
        if self.autosave_in_place() {
            let previous = self.status_message.clone();
            match self.save(None, ExportMode::Raw) {
                Ok(_) if !self.status_message.contains("backup failed") => {
                    self.status_message = format!("Auto-saved {}", self.file_label());
                }
                Ok(_) => {}
                Err(e) => self.status_message = format!("Auto-save failed: {} ({})", e, previous),
            }
            return true;
        }
        let Some(dir) = self.settings.saving.recovery_dir() else {
            return false;
        };
        match backup::write_recovery(&self.workbook, &dir, &self.file_label()) {
            Ok(folder) => self.status_message = format!("Recovery copy saved in {}", folder.display()),
            Err(e) => self.status_message = format!("Auto-save failed: {}", e),
        }
        true
    }

    /// Unsaved changes are being thrown away on purpose: remove the recovery copy.
    pub fn discard_recovery(&self) {
        if let Some(dir) = self.settings.saving.recovery_dir() {
            backup::clear_recovery(&dir, &self.file_label());
        }
    }

    /// Recovery copies left from an earlier session (for example after a crash).
    pub fn leftover_recovery(&self) -> Vec<PathBuf> {
        self.settings.saving.recovery_dir().map(|d| backup::list_recovery(&d)).unwrap_or_default()
    }

    // ---------------------------------------------------------------- settings

    /// Load settings from `path` (or keep defaults if `None`) and remember
    /// the path for saving. Returns problems found in the file.
    pub fn load_settings(&mut self, path: Option<PathBuf>) -> Vec<String> {
        let warnings = match &path {
            Some(p) => {
                let outcome = AppSettings::load_from(p);
                self.settings = outcome.settings;
                outcome.warnings
            }
            None => Vec::new(),
        };
        self.settings_path = path;
        self.settings_unsaved = false;
        warnings
    }

    pub fn settings_path(&self) -> Option<&Path> {
        self.settings_path.as_deref()
    }

    /// Replace the settings; they take effect immediately. Values out of
    /// range are adjusted; the notes say how.
    pub fn set_settings(&mut self, mut settings: AppSettings) -> Vec<String> {
        let notes = settings.sanitize();
        if settings != self.settings {
            self.settings = settings;
            self.settings_unsaved = true;
        }
        notes
    }

    /// Change one setting by name (`:set editing.enter_moves right`) and save.
    pub fn change_setting(&mut self, key: &str, value: &str) -> Result<(), String> {
        let notes = self.settings.set(key, value)?;
        self.settings_unsaved = true;
        self.save_settings()?;
        let shown = self.settings.get(key).unwrap_or_default();
        self.status_message = match notes.first() {
            Some(note) => note.clone(),
            None => format!("{} = {}", key.trim(), shown),
        };
        Ok(())
    }

    /// Write settings to disk if they changed.
    pub fn save_settings(&mut self) -> Result<(), String> {
        if !self.settings_unsaved {
            return Ok(());
        }
        if let Some(path) = &self.settings_path {
            self.settings.save_to(path)?;
        }
        self.settings_unsaved = false;
        Ok(())
    }

    /// Ask to quit; refuses while there are unsaved changes.
    pub fn request_quit(&mut self) {
        if self.dirty {
            self.status_message =
                "Unsaved changes: :w to save, :q! to quit without saving".to_string();
        } else {
            self.should_quit = true;
        }
    }

    // ---------------------------------------------------------------- commands

    pub fn process_command(&mut self, command: &str) -> Result<(), String> {
        let trimmed = command.trim();
        let mut parts = trimmed.splitn(2, ' ');
        let cmd = parts.next().unwrap_or("");
        let arg = parts.next().map(str::trim).filter(|s| !s.is_empty());

        match cmd {
            ":q" | ":quit" => self.request_quit(),
            ":q!" | ":quit!" => {
                self.discard_recovery();
                self.should_quit = true;
            }
            ":set" => match arg {
                None => {
                    self.status_message = format!("Settings: {}", AppSettings::keys().join(", "));
                }
                Some(rest) => match rest.split_once([' ', '=']) {
                    Some((key, value)) => self.change_setting(key, value.trim_start_matches(['=', ' ']))?,
                    None => {
                        let value = self.settings.get(rest).ok_or_else(|| format!("Unknown setting '{}'", rest))?;
                        self.status_message = format!("{} = {}", rest, value);
                    }
                },
            },
            ":w" | ":write" => {
                self.save(arg.map(PathBuf::from), ExportMode::Raw)?;
            }
            ":we" | ":w!" => {
                self.save(arg.map(PathBuf::from), ExportMode::Evaluated)?;
            }
            ":wq" | ":x" => {
                self.save(arg.map(PathBuf::from), ExportMode::Raw)?;
                self.should_quit = true;
            }
            ":o" | ":open" | ":e" | ":edit" => {
                let target = arg.map(PathBuf::from).ok_or_else(|| "Usage: :o path.csv".to_string())?;
                if self.dirty {
                    return Err("Unsaved changes: :w first, or :e! to discard them".to_string());
                }
                self.open_in_place(&target)?;
            }
            ":e!" => {
                let target = arg
                    .map(PathBuf::from)
                    .or_else(|| self.file_path.clone())
                    .ok_or_else(|| "Usage: :e! path.csv".to_string())?;
                self.open_in_place(&target)?;
            }
            ":s" | ":sheet" => {
                let name = arg.ok_or_else(|| "Usage: :sheet <name>".to_string())?;
                if !self.workbook.has_sheet(name) {
                    self.check_structure()?;
                    self.workbook.add_sheet(name)?;
                    self.mark_dirty();
                }
                self.switch_sheet(name)?;
                self.status_message = format!("Switched to sheet '{}'", name);
            }
            ":rename" => {
                let name = arg.ok_or_else(|| "Usage: :rename <new name>".to_string())?;
                let old = self.sheet_name.clone();
                self.rename_sheet(&old, name)?;
            }
            ":delsheet" => {
                let name = arg.map(str::to_string).unwrap_or_else(|| self.sheet_name.clone());
                self.delete_sheet(&name)?;
            }
            ":dupsheet" => {
                let current = self.sheet_name.clone();
                self.duplicate_sheet(&current, arg)?;
            }
            ":movesheet" => {
                let current = self.sheet_name.clone();
                let offset = match arg {
                    Some("left") | Some("<") => -1,
                    Some("right") | Some(">") => 1,
                    Some(n) => {
                        let pos: usize = n.parse().map_err(|_| "Usage: :movesheet left|right|<position>".to_string())?;
                        let index = self.workbook.sheet_index(&current).unwrap_or(0) as i32;
                        pos.max(1) as i32 - 1 - index
                    }
                    None => return Err("Usage: :movesheet left|right|<position>".to_string()),
                };
                self.move_sheet_by(&current, offset)?;
            }
            ":hide" => {
                let name = arg.map(str::to_string).unwrap_or_else(|| self.sheet_name.clone());
                self.hide_sheet(&name)?;
            }
            ":unhide" => match arg {
                Some(name) => self.unhide_sheet(name)?,
                None => {
                    let hidden = self.hidden_sheets();
                    self.status_message = if hidden.is_empty() {
                        "No hidden sheets".to_string()
                    } else {
                        format!("Hidden: {} (:unhide <name>)", hidden.join(", "))
                    };
                }
            },
            ":tabcolor" => {
                let color = parse_color(arg.unwrap_or("none"))?;
                let current = self.sheet_name.clone();
                self.set_tab_color(&current, color)?;
            }
            ":name" => {
                let rest = arg.ok_or_else(|| "Usage: :name <Name> [=reference] (no reference: the selection)".to_string())?;
                match rest.split_once('=') {
                    Some((name, target)) => self.define_name(name.trim(), target)?,
                    None => self.name_selection(rest)?,
                }
            }
            ":unname" => {
                let name = arg.ok_or_else(|| "Usage: :unname <Name>".to_string())?;
                self.delete_name(name)?;
            }
            ":names" => {
                let names = self.workbook.names();
                self.status_message = if names.is_empty() {
                    "No names yet (:name <Name> names the selection)".to_string()
                } else {
                    names
                        .iter()
                        .map(|n| match &n.scope {
                            Some(sheet) => format!("{} ({}) = {}", n.name, sheet, n.refers_to),
                            None => format!("{} = {}", n.name, n.refers_to),
                        })
                        .collect::<Vec<_>>()
                        .join(" · ")
                };
            }
            ":table" => {
                let name = arg.ok_or_else(|| "Usage: :table <Name> (makes the selection a table)".to_string())?;
                self.table_from_selection(name)?;
            }
            ":untable" => {
                let name = arg.ok_or_else(|| "Usage: :untable <Name>".to_string())?;
                self.remove_table(name)?;
            }
            ":tables" => {
                let tables = self.workbook.tables();
                self.status_message = if tables.is_empty() {
                    "No tables yet (:table <Name> turns the selection into one)".to_string()
                } else {
                    tables
                        .iter()
                        .map(|t| format!("{} ({}!{}:{}): {}", t.name, t.sheet, cell_name(t.bounds.c0, t.bounds.r0), cell_name(t.bounds.c1, t.bounds.r1), t.columns.join(", ")))
                        .collect::<Vec<_>>()
                        .join(" · ")
                };
            }
            ":u" | ":undo" => self.undo(),
            ":redo" => self.redo(),
            ":goto" | ":g" => {
                let target = arg.ok_or_else(|| "Usage: :goto B12".to_string())?;
                self.goto(target)?;
            }
            _ => {
                if let Some(result) = self.data_command(cmd, arg) {
                    return result;
                }
                if let Some(result) = self.review_command(cmd, arg) {
                    return result;
                }
                // `:B12` jumps straight to a cell.
                let bare = trimmed.trim_start_matches(':');
                if !bare.is_empty() && self.goto(bare).is_ok() {
                    return Ok(());
                }
                self.status_message = format!("Unknown command: {}", trimmed);
            }
        }
        Ok(())
    }
}

/// Tab colours by name or `#RRGGBB`; `none` removes the colour.
pub const TAB_COLORS: [(&str, [u8; 3]); 8] = [
    ("red", [0xE0, 0x4F, 0x4F]),
    ("orange", [0xF0, 0x8C, 0x2E]),
    ("yellow", [0xE8, 0xC5, 0x2A]),
    ("green", [0x4C, 0xA8, 0x5A]),
    ("teal", [0x2E, 0xA3, 0x9C]),
    ("blue", [0x3F, 0x7F, 0xD9]),
    ("purple", [0x8E, 0x5C, 0xC9]),
    ("gray", [0x8A, 0x8A, 0x8A]),
];

pub fn parse_color(text: &str) -> Result<Option<[u8; 3]>, String> {
    let t = text.trim().to_ascii_lowercase();
    if t.is_empty() || t == "none" {
        return Ok(None);
    }
    if let Some((_, rgb)) = TAB_COLORS.iter().find(|(n, _)| *n == t || (t == "grey" && *n == "gray")) {
        return Ok(Some(*rgb));
    }
    let hex = t.trim_start_matches('#');
    if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).expect("checked hex");
        return Ok(Some([byte(0), byte(2), byte(4)]));
    }
    let names: Vec<&str> = TAB_COLORS.iter().map(|(n, _)| *n).collect();
    Err(format!("Unknown colour '{}': use {}, #RRGGBB or none", text.trim(), names.join(", ")))
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with(cells: &[(u32, u32, &str)]) -> AppState {
        let mut wb = Workbook::new();
        for &(c, r, t) in cells {
            wb.set_cell_text("Sheet1", c, r, t).unwrap();
        }
        let mut state = AppState::new(wb, "Sheet1".to_string());
        // Never touch the real user folders from tests.
        state.settings.saving.backup_folder = scratch("safety").to_string_lossy().into_owned();
        state
    }

    /// A fresh folder for one test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("potatosheet_app_{}_{}", name, std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_cursor_movement() {
        let mut state = state_with(&[]);
        state.move_cursor(1, 0);
        assert_eq!(state.cursor(), (1, 0));
        state.move_cursor(0, 1);
        assert_eq!(state.cursor(), (1, 1));
        state.move_cursor(-5, -5);
        assert_eq!(state.cursor(), (0, 0));
    }

    #[test]
    fn test_editing() {
        let mut state = state_with(&[(0, 0, "10"), (1, 0, "20")]);
        state.move_cursor(2, 0);
        state.start_edit();
        assert!(state.editing);
        assert_eq!(state.edit_buffer, "");
        state.edit_buffer = "=A1+B1".to_string();
        state.commit_edit();
        assert!(!state.editing);
        assert_eq!(state.edit_buffer, "");
        assert_eq!(state.raw_cell_text(2, 0), "=A1+B1");
        assert_eq!(state.cell_display(2, 0), "30");
        assert!(state.dirty);
    }

    #[test]
    fn test_unchanged_commit_is_not_dirty() {
        let mut state = state_with(&[(0, 0, "10")]);
        state.start_edit();
        state.commit_edit();
        assert!(!state.dirty);
        assert!(!state.can_undo());
    }

    #[test]
    fn test_commit_and_move() {
        let mut state = state_with(&[]);
        state.start_edit_with("5");
        state.commit_and_move(0, 1);
        assert_eq!(state.raw_cell_text(0, 0), "5");
        assert_eq!(state.cursor(), (0, 1));
    }

    #[test]
    fn test_cancel_edit() {
        let mut state = state_with(&[]);
        state.start_edit();
        state.edit_buffer = "test".to_string();
        state.cancel_edit();
        assert!(!state.editing);
        assert_eq!(state.raw_cell_text(0, 0), "");
    }

    #[test]
    fn test_selection_and_range_clear() {
        let mut state = state_with(&[(0, 0, "1"), (1, 1, "2"), (3, 3, "keep")]);
        state.extend_selection(2, 2);
        assert_eq!(state.selection(), ((0, 0), (2, 2)));
        assert_eq!(state.selection_ref(), "A1:C3");
        state.clear_selection();
        assert_eq!(state.raw_cell_text(0, 0), "");
        assert_eq!(state.raw_cell_text(1, 1), "");
        assert_eq!(state.raw_cell_text(3, 3), "keep");
        state.undo();
        assert_eq!(state.raw_cell_text(0, 0), "1");
        assert_eq!(state.raw_cell_text(1, 1), "2");
    }

    fn book_steps(state: &AppState) -> usize {
        state.undo_stack.iter().filter(|e| e.book.is_some()).count()
    }

    #[test]
    fn row_undo_keeps_twelve_copies_of_a_small_book() {
        let mut state = state_with(&[(0, 0, "1")]);
        for _ in 0..15 {
            state.insert_rows().unwrap();
        }
        assert_eq!(book_steps(&state), BOOK_UNDO_LIMIT);
        for _ in 0..BOOK_UNDO_LIMIT {
            state.undo();
        }
        assert_eq!(book_steps(&state), 0);
    }

    #[test]
    fn row_undo_keeps_only_the_newest_copy_of_a_huge_book() {
        let mut state = state_with(&[(0, 0, "1")]);
        // Pretend each copy is as big as the whole budget.
        state.insert_rows().unwrap();
        for e in state.undo_stack.iter_mut() {
            if let Some(b) = &mut e.book {
                b.2 = BOOK_UNDO_CELLS;
            }
        }
        state.insert_rows().unwrap();
        state.insert_rows().unwrap();
        assert!(book_steps(&state) <= 2, "{}", book_steps(&state));
        assert!(book_steps(&state) >= 1);
        assert_eq!(state.raw_cell_text(0, 3), "1");
        state.undo();
        assert_eq!(state.raw_cell_text(0, 2), "1", "the newest step still undoes");
    }

    #[test]
    fn test_undo_redo() {
        let mut state = state_with(&[(0, 0, "1")]);
        state.set_cell_text(0, 0, "2");
        state.set_cell_text(1, 0, "=A1*10");
        assert_eq!(state.cell_display(1, 0), "20");
        state.undo();
        assert_eq!(state.raw_cell_text(1, 0), "");
        state.undo();
        assert_eq!(state.raw_cell_text(0, 0), "1");
        assert!(!state.can_undo());
        state.redo();
        state.redo();
        assert_eq!(state.cell_display(1, 0), "20");
        // A new edit drops the redo history.
        state.undo();
        state.set_cell_text(5, 5, "x");
        assert!(!state.can_redo());
    }

    #[test]
    fn test_copy_paste_tsv() {
        let mut state = state_with(&[(0, 0, "1"), (1, 0, "=A1+1"), (0, 1, "hi")]);
        state.extend_to(1, 1);
        let tsv = state.copy_selection();
        assert_eq!(tsv, "1\t=A1+1\nhi\t");
        state.select_cell(3, 3);
        state.paste_text("a\tb\r\nc\td\n");
        assert_eq!(state.raw_cell_text(3, 3), "a");
        assert_eq!(state.raw_cell_text(4, 4), "d");
        assert_eq!(state.selection(), ((3, 3), (4, 4)));
        state.undo();
        assert_eq!(state.raw_cell_text(3, 3), "");
        assert_eq!(state.raw_cell_text(4, 4), "");
    }

    #[test]
    fn test_whole_column_copy_is_clipped() {
        let mut state = state_with(&[(0, 0, "1"), (0, 2, "3")]);
        state.select_column(0);
        assert_eq!(state.copy_selection(), "1\n\n3");
    }

    #[test]
    fn test_stats() {
        let mut state = state_with(&[(0, 0, "2"), (0, 1, "4"), (0, 2, "x")]);
        state.select_column(0);
        let stats = state.selection_stats().unwrap();
        assert_eq!(stats.count, 3);
        assert_eq!(stats.numeric, 2);
        assert_eq!(stats.sum, 6.0);
        assert_eq!(stats.average(), Some(3.0));
        assert_eq!((stats.min, stats.max), (2.0, 4.0));
    }

    #[test]
    fn test_insert_function_guesses_and_uses_selection() {
        let mut state = state_with(&[(1, 0, "1"), (1, 1, "2"), (1, 2, "3")]);
        state.select_cell(1, 3);
        state.insert_function("SUM");
        assert_eq!(state.edit_buffer, "=SUM(B1:B3)");

        state.cancel_edit();
        state.select_cell(1, 0);
        state.extend_to(1, 2);
        state.insert_function("AVERAGE");
        assert_eq!(state.cursor(), (1, 3));
        assert_eq!(state.edit_buffer, "=AVERAGE(B1:B3)");
    }

    #[test]
    fn test_jump() {
        let mut state = state_with(&[(0, 0, "a"), (0, 1, "b"), (0, 2, "c"), (0, 6, "d")]);
        state.jump(0, 1);
        assert_eq!(state.cursor(), (0, 2));
        state.jump(0, 1);
        assert_eq!(state.cursor(), (0, 6));
        state.jump(0, -1);
        assert_eq!(state.cursor(), (0, 2));
    }

    #[test]
    fn test_goto() {
        let mut state = state_with(&[]);
        state.goto("c7").unwrap();
        assert_eq!(state.cursor(), (2, 6));
        state.goto("A1:B2").unwrap();
        assert_eq!(state.selection(), ((0, 0), (1, 1)));
        assert!(state.goto("nope").is_err());
    }

    #[test]
    fn test_error_display_is_short() {
        let state = state_with(&[(0, 0, "=B1"), (1, 0, "=A1")]);
        let view = state.cell_view(0, 0);
        assert_eq!(view.kind, CellKind::Error);
        assert_eq!(view.text, "#CIRC!");
        assert!(view.error.unwrap().contains("Circular"));
    }

    #[test]
    fn test_sheets() {
        let mut state = state_with(&[]);
        assert_eq!(state.add_sheet().as_deref(), Some("Sheet2"));
        assert_eq!(state.sheet_name, "Sheet2");
        state.set_cell_text(0, 0, "x");
        state.rename_sheet("Sheet2", "Data").unwrap();
        assert_eq!(state.sheet_name, "Data");
        state.undo();
        assert_eq!(state.raw_cell_text(0, 0), "");
        state.delete_sheet("Data").unwrap();
        assert_eq!(state.sheet_name, "Sheet1");
        assert!(state.delete_sheet("Sheet1").is_err());
    }

    #[test]
    fn test_process_commands() {
        let mut app = state_with(&[]);
        assert!(app.process_command(":w").is_err());
        assert!(app.process_command(":we").is_err());
        app.process_command(":sheet Sheet2").unwrap();
        assert_eq!(app.sheet_name, "Sheet2");
        app.process_command(":C5").unwrap();
        assert_eq!(app.cursor(), (2, 4));
        app.process_command(":q").unwrap();
        // Adding a sheet is an unsaved change, so a plain :q is refused.
        assert!(!app.should_quit);
        app.process_command(":q!").unwrap();
        assert!(app.should_quit);
    }

    #[test]
    fn test_save_by_file_type() {
        let dir = std::env::temp_dir().join(format!("potatosheet_app_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = state_with(&[]);
        app.set_cell_text(0, 0, "=1+1");
        assert!(app.save(Some(dir.join("out.xls")), ExportMode::Raw).is_err(), "old Excel format cannot be written");
        assert!(app.dirty);
        let path = app.save(Some(dir.join("out.csv")), ExportMode::Raw).unwrap();
        assert!(!app.dirty);
        let reopened = AppState::open(&path).unwrap();
        assert_eq!(reopened.raw_cell_text(0, 0), "=1+1");

        // Several sheets: CSV is only an export, xlsx saves everything.
        app.add_sheet();
        app.set_cell_text(0, 0, "two");
        app.save(Some(dir.join("part.csv")), ExportMode::Raw).unwrap();
        assert!(app.dirty);
        assert!(app.status_message.starts_with("Exported"));
        assert_eq!(app.file_path.as_deref(), Some(path.as_path()), "an export does not change the open file");
        let book = app.save(Some(dir.join("book.xlsx")), ExportMode::Raw).unwrap();
        assert!(!app.dirty);
        assert_eq!(app.file_path.as_deref(), Some(book.as_path()));
        let reopened = AppState::open(&book).unwrap();
        assert_eq!(reopened.workbook.sheet_names(), vec!["Sheet1", "Sheet2"]);
        assert_eq!(reopened.workbook.value("Sheet1", 0, 0), Value::Number(2.0));
        // Values-only export leaves the work unsaved.
        app.set_cell_text(1, 0, "x");
        app.save(Some(dir.join("values.ods")), ExportMode::Evaluated).unwrap();
        assert!(app.dirty);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sheet_management() {
        let mut app = state_with(&[(0, 0, "5")]);
        app.process_command(":dupsheet").unwrap();
        assert_eq!(app.sheet_name, "Sheet1 (2)");
        assert_eq!(app.raw_cell_text(0, 0), "5");
        app.process_command(":movesheet left").unwrap();
        assert_eq!(app.workbook.sheet_names(), vec!["Sheet1 (2)", "Sheet1"]);
        app.process_command(":movesheet 2").unwrap();
        assert_eq!(app.workbook.sheet_names(), vec!["Sheet1", "Sheet1 (2)"]);
        app.process_command(":tabcolor green").unwrap();
        assert_eq!(app.workbook.get_sheet("Sheet1 (2)").unwrap().tab_color(), Some([0x4C, 0xA8, 0x5A]));
        app.process_command(":tabcolor #102030").unwrap();
        assert_eq!(app.workbook.get_sheet("Sheet1 (2)").unwrap().tab_color(), Some([0x10, 0x20, 0x30]));
        assert!(app.process_command(":tabcolor mauve").is_err());

        // Hiding the current sheet moves to a visible one; hidden sheets are skipped.
        app.process_command(":hide").unwrap();
        assert_eq!(app.sheet_name, "Sheet1");
        assert_eq!(app.hidden_sheets(), vec!["Sheet1 (2)"]);
        assert!(app.switch_sheet("Sheet1 (2)").is_err());
        app.cycle_sheet(1);
        assert_eq!(app.sheet_name, "Sheet1");
        assert!(app.process_command(":hide").is_err(), "the last visible sheet stays");
        app.process_command(":unhide Sheet1 (2)").unwrap();
        assert_eq!(app.sheet_name, "Sheet1 (2)");
    }

    #[test]
    fn names_and_tables_from_the_ui() {
        let mut app = state_with(&[(0, 0, "Item"), (1, 0, "Qty"), (0, 1, "pen"), (1, 1, "2"), (0, 2, "pad"), (1, 2, "5")]);
        app.goto("B2:B3").unwrap();
        app.process_command(":name Qtys").unwrap();
        app.process_command(":name Rate = 0.5").unwrap();
        app.set_cell_text(3, 0, "=SUM(Qtys)*Rate");
        assert_eq!(app.cell_value(3, 0), Value::Number(3.5));
        assert!(app.status_message.is_empty() || !app.status_message.contains("Unknown"));

        // Go to a name; the name box defines new ones.
        app.select_cell(5, 5);
        app.goto("qtys").unwrap();
        assert_eq!(app.selection(), ((1, 1), (1, 2)));
        app.goto("A1").unwrap();
        app.name_box_submit("Header").unwrap();
        assert!(app.workbook.names().iter().any(|n| n.name == "Header" && n.refers_to == "Sheet1!$A$1"));
        assert!(app.name_box_submit("A1:B2").is_ok());
        assert!(app.name_box_submit("not a name!").is_err());

        // Tables.
        app.goto("A1:B3").unwrap();
        app.process_command(":table Stock").unwrap();
        app.set_cell_text(4, 0, "=SUM(Stock[Qty])");
        assert_eq!(app.cell_value(4, 0), Value::Number(7.0));
        app.goto("Stock").unwrap();
        assert_eq!(app.selection(), ((0, 1), (1, 2)), "a table name selects its data");
        app.process_command(":untable Stock").unwrap();
        assert_eq!(app.cell_value(4, 0), Value::Number(7.0), "converting to a range keeps results");
        assert_eq!(app.raw_cell_text(4, 0), "=SUM($B$2:$B$3)");
        app.process_command(":unname Rate").unwrap();
        assert_eq!(app.cell_value(3, 0), Value::Error(crate::formula::value::ErrorKind::Name));
    }

    #[test]
    fn enter_and_tab_follow_settings() {
        let mut app = state_with(&[]);
        app.start_edit_with("1");
        app.press_enter(false);
        assert_eq!(app.cursor(), (0, 1));
        app.press_tab(false);
        assert_eq!(app.cursor(), (1, 1));
        app.press_tab(true);
        assert_eq!(app.cursor(), (0, 1));

        app.change_setting("editing.enter_moves", "right").unwrap();
        app.change_setting("editing.tab_moves", "down").unwrap();
        app.press_enter(false);
        assert_eq!(app.cursor(), (1, 1));
        app.press_tab(false);
        assert_eq!(app.cursor(), (1, 2));

        app.change_setting("editing.enter_moves", "stay").unwrap();
        app.start_edit_with("hello");
        app.press_enter(false);
        assert_eq!(app.cursor(), (1, 2));
        assert_eq!(app.raw_cell_text(1, 2), "hello");
    }

    #[test]
    fn type_rules_follow_settings_immediately() {
        let mut app = state_with(&[]);
        app.set_cell_text(0, 0, "007");
        assert_eq!(app.cell_value(0, 0), Value::Text("007".into()));

        let mut s = app.settings.clone();
        s.editing.keep_leading_zeros = false;
        app.set_settings(s);
        app.set_cell_text(0, 1, "007");
        assert_eq!(app.cell_value(0, 1), Value::Number(7.0));
        // Existing cells are never changed by a setting.
        assert_eq!(app.cell_value(0, 0), Value::Text("007".into()));

        app.change_setting("regional.decimal_separator", ",").unwrap();
        app.set_cell_text(0, 2, "2,5");
        assert_eq!(app.cell_value(0, 2), Value::Number(2.5));
        assert_eq!(app.cell_display(0, 2), "2,5");
        assert_eq!(app.raw_cell_text(0, 2), "2,5");
        app.paste_text("1,25\t3");
        assert_eq!(app.cell_value(0, 0), Value::Number(1.25));
        assert_eq!(app.cell_value(1, 0), Value::Number(3.0));
    }

    #[test]
    fn display_uses_regional_settings() {
        let mut app = state_with(&[(0, 0, "1234567.5")]);
        assert_eq!(app.cell_display(0, 0), "1234567.5");
        app.change_setting("regional.thousands_separator", "true").unwrap();
        assert_eq!(app.cell_display(0, 0), "1,234,567.5");
        assert_eq!(app.format_number(-1000.0), "-1,000");
        // Text is never reformatted.
        app.set_cell_text(1, 0, "'1234567");
        assert_eq!(app.cell_display(1, 0), "1234567");
    }

    #[test]
    fn set_command() {
        let mut app = state_with(&[]);
        app.process_command(":set saving.autosave_interval_secs 120").unwrap();
        assert_eq!(app.settings.saving.autosave_interval_secs, 120);
        app.process_command(":set display.theme=dark").unwrap();
        assert_eq!(app.settings.display.theme, crate::settings::Theme::Dark);
        app.process_command(":set saving.autosave_interval_secs 1").unwrap();
        assert_eq!(app.settings.saving.autosave_interval_secs, 15);
        assert!(app.status_message.contains("out of range"));
        app.process_command(":set editing.enter_moves").unwrap();
        assert_eq!(app.status_message, "editing.enter_moves = \"down\"");
        assert!(app.process_command(":set editing.enter_moves sideways").is_err());
        assert!(app.process_command(":set bogus.key 1").is_err());
        app.process_command(":set").unwrap();
        assert!(app.status_message.contains("display.ui_scale"));
    }

    #[test]
    fn settings_persist_and_survive_opening_files() {
        let dir = scratch("persist");
        let settings_file = dir.join("settings.toml");
        let _ = std::fs::remove_file(&settings_file);
        let mut app = state_with(&[]);
        assert!(app.load_settings(Some(settings_file.clone())).is_empty());
        app.settings.saving.backup_folder = dir.join("safety").to_string_lossy().into_owned();
        app.change_setting("regional.currency_symbol", "IQD").unwrap();
        assert!(settings_file.exists());

        let csv = dir.join("ids.csv");
        std::fs::write(&csv, "007\n").unwrap();
        app.open_in_place(&csv).unwrap();
        assert_eq!(app.settings.regional.currency_symbol, "IQD");
        assert_eq!(app.settings_path(), Some(settings_file.as_path()));
        assert_eq!(app.cell_value(0, 0), Value::Text("007".into()));

        // Files are read with the user's rules too.
        app.change_setting("editing.keep_leading_zeros", "false").unwrap();
        app.open_in_place(&csv).unwrap();
        assert_eq!(app.cell_value(0, 0), Value::Number(7.0));

        let mut fresh = state_with(&[]);
        fresh.load_settings(Some(settings_file));
        assert_eq!(fresh.settings.regional.currency_symbol, "IQD");
        assert!(!fresh.settings.editing.keep_leading_zeros);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn autosave_saves_csv_in_place_after_the_interval() {
        let dir = scratch("autosave_csv");
        let file = dir.join("book.csv");
        let mut app = state_with(&[]);
        app.settings.saving.backup_folder = dir.join("safety").to_string_lossy().into_owned();
        app.settings.saving.keep_backups = false;
        app.save(Some(file.clone()), ExportMode::Raw).unwrap();
        let start = Instant::now();
        assert_eq!(app.autosave_due_in(start), None);

        app.set_cell_text(0, 0, "42");
        let due = app.autosave_due_in(Instant::now()).unwrap();
        assert!(due <= Duration::from_secs(60) && due > Duration::from_secs(55));
        assert!(!app.autosave_tick(Instant::now()));
        assert!(app.dirty);

        assert!(app.autosave_tick(Instant::now() + Duration::from_secs(61)));
        assert!(!app.dirty);
        assert!(app.status_message.starts_with("Auto-saved"));
        assert_eq!(std::fs::read_to_string(&file).unwrap().trim(), "42");

        // Switched off: nothing happens.
        app.settings.saving.autosave = false;
        app.set_cell_text(0, 0, "43");
        assert!(!app.autosave_tick(Instant::now() + Duration::from_secs(3600)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn autosave_writes_recovery_when_file_cannot_hold_the_workbook() {
        let dir = scratch("autosave_recovery");
        let mut app = state_with(&[]);
        app.settings.saving.backup_folder = dir.to_string_lossy().into_owned();
        app.set_cell_text(0, 0, "007");
        app.add_sheet();
        app.set_cell_text(0, 0, "=Sheet1!A1");
        let later = Instant::now() + Duration::from_secs(61);
        // Not while the user is typing.
        app.start_edit_with("x");
        assert!(!app.autosave_tick(later));
        app.cancel_edit();
        assert!(app.autosave_tick(later));
        assert!(app.dirty, "a recovery copy is not a save");
        let copies = app.leftover_recovery();
        assert_eq!(copies.len(), 1);
        assert!(copies[0].join("01 Sheet1.csv").exists());
        assert!(copies[0].join("02 Sheet2.csv").exists());
        // The next one waits a full interval again.
        assert!(!app.autosave_tick(later + Duration::from_secs(1)));

        app.process_command(":q!").unwrap();
        assert!(app.leftover_recovery().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn first_save_over_a_file_makes_one_backup() {
        let dir = scratch("backup");
        let file = dir.join("prices.csv");
        std::fs::write(&file, "old\n").unwrap();
        let mut app = state_with(&[]);
        app.settings.saving.backup_folder = dir.join("safety").to_string_lossy().into_owned();
        app.set_cell_text(0, 0, "new");
        app.save(Some(file.clone()), ExportMode::Raw).unwrap();
        app.set_cell_text(0, 0, "newer");
        app.save(None, ExportMode::Raw).unwrap();
        let backups = backup::list_backups(&file, &dir.join("safety"));
        assert_eq!(backups.len(), 1, "only the version from before this session");
        assert_eq!(std::fs::read_to_string(&backups[0]).unwrap(), "old\n");

        app.settings.saving.keep_backups = false;
        let other = dir.join("other.csv");
        std::fs::write(&other, "x\n").unwrap();
        app.save(Some(other.clone()), ExportMode::Raw).unwrap();
        assert!(backup::list_backups(&other, &dir.join("safety")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_summary_follows_settings() {
        let mut app = state_with(&[(0, 0, "1000"), (0, 1, "2000"), (0, 2, "x")]);
        assert!(app.status_summary().is_empty(), "a single cell shows nothing");
        app.extend_to(0, 2);
        assert_eq!(
            app.status_summary(),
            vec![("Average", "1500".to_string()), ("Count", "3".to_string()), ("Sum", "3000".to_string())]
        );
        let mut s = app.settings.clone();
        s.display.status_average = false;
        s.display.status_min_max = true;
        s.regional.thousands_separator = true;
        app.set_settings(s);
        assert_eq!(
            app.status_summary(),
            vec![
                ("Count", "3".to_string()),
                ("Min", "1,000".to_string()),
                ("Max", "2,000".to_string()),
                ("Sum", "3,000".to_string())
            ]
        );
    }
}

#[cfg(all(test, feature = "scripting"))]
mod script_tests {
    use super::*;

    #[test]
    fn a_script_is_one_undo_step_and_errors_change_nothing() {
        let mut st = AppState::new(Workbook::new(), "Sheet1".to_string());
        st.workbook.set_cell(&st.sheet_name.clone(), 0, 0, CellInput::Number(1.0)).unwrap();
        st.run_script("for r in 1..=3 { set_at(r, 2, r * 10); }").unwrap();
        assert_eq!(st.workbook.value(&st.sheet_name, 1, 2), crate::formula::value::Value::Number(30.0));
        assert!(st.run_script("set(\"A1\", 5); let x = undefined_thing;").is_err());
        assert_eq!(st.workbook.value(&st.sheet_name, 0, 0), crate::formula::value::Value::Number(1.0));
        st.undo();
        assert_eq!(st.workbook.value(&st.sheet_name, 1, 2), crate::formula::value::Value::Empty);
    }
}
