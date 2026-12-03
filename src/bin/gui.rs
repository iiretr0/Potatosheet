//! Desktop front-end (egui). Editing logic lives in `potatosheet::app::AppState`;
//! this file draws the window and turns mouse and keyboard input into calls on it.

#[path = "gui/settings_dialog.rs"]
mod settings_dialog;
#[path = "gui/data_dialogs.rs"]
mod data_dialogs;
#[path = "gui/review_dialogs.rs"]
mod review_dialogs;
#[path = "gui/native_dialog.rs"]
mod native_dialog;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, CornerRadius, CursorIcon, Event, FontId, Id, Key,
    Layout, Modifiers, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, UiBuilder, Vec2, ViewportCommand, Visuals,
};
use eframe::egui::text::{CCursor, CCursorRange};
use potatosheet::bidi;
use potatosheet::app::{AppState, CellKind, CellView, MAX_COL, MAX_ROW, TAB_COLORS, col_label};
use potatosheet::io::{ExportMode, FileFormat};
use potatosheet::settings::{GridFont, Theme};
use settings_dialog::SettingsDialog;
use data_dialogs::{
    DataDialog, DedupeDialog, FilterPopup, FormatDialog, GoalDialog, ListPopup, PivotDialog, SortDialog,
    SplitDialog, ValidationDialog,
};
use native_dialog::{Outcome, Picker, OPEN_EXTENSIONS};
use review_dialogs::{NoteDialog, PasswordAction, PasswordDialog, ProtectDialog, ReviewDialog, SnapshotDialog};
use potatosheet::audit::diff::Change;

const LOGO_PNG_BYTES: &[u8] = include_bytes!("../../assets/potatosheet.png");

const HEADER_HEIGHT: f32 = 24.0;
const MIN_COL_WIDTH: f32 = 28.0;
const RESIZE_GRAB: f32 = 4.0;

// ------------------------------------------------------------------ theme

/// Colours taken from the potato logo: cream paper, golden skin, brown outline.
struct Palette {
    chrome_bg: Color32,
    chrome_text: Color32,
    chrome_subtle: Color32,
    toolbar_bg: Color32,
    border: Color32,
    button_bg: Color32,
    button_hover: Color32,
    accent: Color32,
    accent_strong: Color32,
    on_accent: Color32,
    header_bg: Color32,
    header_active_bg: Color32,
    header_text: Color32,
    header_active_text: Color32,
    cell_bg: Color32,
    cell_text: Color32,
    grid_line: Color32,
    selection_fill: Color32,
    error_text: Color32,
    tab_bar_bg: Color32,
    tab_inactive_bg: Color32,
    tab_active_bg: Color32,
}

fn palette(theme: Theme) -> Palette {
        match theme {
            Theme::Light => Palette {
                chrome_bg: Color32::from_rgb(247, 247, 248),
                chrome_text: Color32::from_rgb(32, 33, 36),
                chrome_subtle: Color32::from_rgb(110, 114, 120),
                toolbar_bg: Color32::from_rgb(247, 247, 248),
                border: Color32::from_rgb(222, 224, 228),
                button_bg: Color32::WHITE,
                button_hover: Color32::from_rgb(236, 238, 241),
                accent: Color32::from_rgb(232, 145, 45),
                accent_strong: Color32::from_rgb(200, 116, 24),
                on_accent: Color32::WHITE,
                header_bg: Color32::from_rgb(243, 244, 246),
                header_active_bg: Color32::from_rgb(253, 236, 214),
                header_text: Color32::from_rgb(95, 99, 104),
                header_active_text: Color32::from_rgb(32, 33, 36),
                cell_bg: Color32::WHITE,
                cell_text: Color32::from_rgb(32, 33, 36),
                grid_line: Color32::from_rgb(228, 230, 233),
                selection_fill: Color32::from_rgba_unmultiplied(232, 145, 45, 30),
                error_text: Color32::from_rgb(200, 40, 40),
                tab_bar_bg: Color32::from_rgb(243, 244, 246),
                tab_inactive_bg: Color32::from_rgb(243, 244, 246),
                tab_active_bg: Color32::WHITE,
            },
            Theme::Dark => Palette {
                chrome_bg: Color32::from_rgb(32, 33, 36),
                chrome_text: Color32::from_rgb(230, 232, 235),
                chrome_subtle: Color32::from_rgb(150, 155, 162),
                toolbar_bg: Color32::from_rgb(32, 33, 36),
                border: Color32::from_rgb(58, 60, 65),
                button_bg: Color32::from_rgb(45, 47, 51),
                button_hover: Color32::from_rgb(60, 63, 68),
                accent: Color32::from_rgb(240, 160, 70),
                accent_strong: Color32::from_rgb(255, 185, 105),
                on_accent: Color32::from_rgb(25, 25, 25),
                header_bg: Color32::from_rgb(40, 42, 46),
                header_active_bg: Color32::from_rgb(58, 61, 66),
                header_text: Color32::from_rgb(160, 165, 172),
                header_active_text: Color32::from_rgb(255, 185, 105),
                cell_bg: Color32::from_rgb(26, 27, 30),
                cell_text: Color32::from_rgb(230, 232, 235),
                grid_line: Color32::from_rgb(48, 50, 54),
                selection_fill: Color32::from_rgba_unmultiplied(240, 160, 70, 40),
                error_text: Color32::from_rgb(255, 110, 100),
                tab_bar_bg: Color32::from_rgb(40, 42, 46),
                tab_inactive_bg: Color32::from_rgb(40, 42, 46),
                tab_active_bg: Color32::from_rgb(26, 27, 30),
            },
            // Black on white with strong lines and a deep blue selection.
            Theme::HighContrast => Palette {
                chrome_bg: Color32::BLACK,
                chrome_text: Color32::WHITE,
                chrome_subtle: Color32::from_rgb(255, 221, 0),
                toolbar_bg: Color32::WHITE,
                border: Color32::BLACK,
                button_bg: Color32::WHITE,
                button_hover: Color32::from_rgb(255, 230, 0),
                accent: Color32::from_rgb(0, 60, 200),
                accent_strong: Color32::from_rgb(0, 40, 150),
                on_accent: Color32::WHITE,
                header_bg: Color32::from_rgb(228, 228, 228),
                header_active_bg: Color32::from_rgb(0, 60, 200),
                header_text: Color32::BLACK,
                header_active_text: Color32::WHITE,
                cell_bg: Color32::WHITE,
                cell_text: Color32::BLACK,
                grid_line: Color32::from_rgb(110, 110, 110),
                selection_fill: Color32::from_rgba_unmultiplied(0, 60, 200, 50),
                error_text: Color32::from_rgb(180, 0, 0),
                tab_bar_bg: Color32::from_rgb(228, 228, 228),
                tab_inactive_bg: Color32::from_rgb(205, 205, 205),
                tab_active_bg: Color32::WHITE,
            },
            // Soft cream and sepia with little blue light, for long days.
            Theme::Warm => Palette {
                chrome_bg: Color32::from_rgb(246, 239, 224),
                chrome_text: Color32::from_rgb(58, 50, 42),
                chrome_subtle: Color32::from_rgb(128, 116, 100),
                toolbar_bg: Color32::from_rgb(246, 239, 224),
                border: Color32::from_rgb(224, 212, 190),
                button_bg: Color32::from_rgb(252, 247, 236),
                button_hover: Color32::from_rgb(240, 228, 204),
                accent: Color32::from_rgb(214, 128, 48),
                accent_strong: Color32::from_rgb(176, 98, 26),
                on_accent: Color32::WHITE,
                header_bg: Color32::from_rgb(240, 231, 212),
                header_active_bg: Color32::from_rgb(246, 222, 186),
                header_text: Color32::from_rgb(110, 98, 84),
                header_active_text: Color32::from_rgb(58, 50, 42),
                cell_bg: Color32::from_rgb(252, 247, 236),
                cell_text: Color32::from_rgb(58, 50, 42),
                grid_line: Color32::from_rgb(232, 222, 202),
                selection_fill: Color32::from_rgba_unmultiplied(214, 128, 48, 36),
                error_text: Color32::from_rgb(180, 50, 30),
                tab_bar_bg: Color32::from_rgb(240, 231, 212),
                tab_inactive_bg: Color32::from_rgb(240, 231, 212),
                tab_active_bg: Color32::from_rgb(252, 247, 236),
            },
        }
}

fn apply_visuals(theme: Theme, ctx: &egui::Context, pal: &Palette) {
        let mut v = match theme {
            Theme::Dark => Visuals::dark(),
            _ => Visuals::light(),
        };
        v.panel_fill = pal.toolbar_bg;
        v.window_fill = pal.toolbar_bg;
        v.window_stroke = Stroke::new(1.0, pal.border);
        v.extreme_bg_color = pal.cell_bg;
        v.faint_bg_color = pal.header_bg;
        v.hyperlink_color = pal.accent_strong;

        let w = &mut v.widgets;
        w.noninteractive.bg_fill = pal.toolbar_bg;
        w.noninteractive.weak_bg_fill = pal.toolbar_bg;
        w.noninteractive.bg_stroke = Stroke::new(1.0, pal.border);
        w.noninteractive.fg_stroke = Stroke::new(1.0, pal.cell_text);
        w.inactive.bg_fill = pal.button_bg;
        w.inactive.weak_bg_fill = pal.button_bg;
        w.inactive.bg_stroke = Stroke::new(1.0, pal.border);
        w.inactive.fg_stroke = Stroke::new(1.0, pal.cell_text);
        w.hovered.bg_fill = pal.button_hover;
        w.hovered.weak_bg_fill = pal.button_hover;
        w.hovered.bg_stroke = Stroke::new(1.0, pal.accent);
        w.hovered.fg_stroke = Stroke::new(1.0, pal.cell_text);
        w.active.bg_fill = pal.accent;
        w.active.weak_bg_fill = pal.accent;
        w.active.bg_stroke = Stroke::new(1.0, pal.accent_strong);
        w.active.fg_stroke = Stroke::new(1.0, pal.on_accent);
        w.open.weak_bg_fill = pal.button_hover;

        v.selection.bg_fill = pal.accent.gamma_multiply(0.35);
        v.selection.stroke = Stroke::new(1.5, pal.accent);
        v.text_cursor.stroke = Stroke::new(2.0, pal.accent_strong);
        ctx.set_visuals(v);
    }

// ------------------------------------------------------------------ state

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RibbonTab {
    Home,
    Formulas,
    Data,
    Review,
    View,
}

/// Sheet, workbook generation and the invalid cells found then.
type InvalidCache = (String, u64, Vec<(u32, u32)>);

/// Maps the rows the grid shows to sheet rows, skipping hidden ones.
struct RowMap {
    hidden: Vec<u32>,
}

impl RowMap {
    /// Display position of a sheet row (a hidden row shares the next row's).
    fn disp(&self, row: u32) -> u32 {
        row - self.hidden.partition_point(|&h| h < row) as u32
    }
    /// Sheet row shown at display position `d`.
    fn sheet(&self, d: u32) -> u32 {
        let mut r = d;
        loop {
            let next = d + self.hidden.partition_point(|&h| h <= r) as u32;
            if next == r {
                return r.min(MAX_ROW);
            }
            r = next;
        }
    }
    /// Is the row just above `row` hidden (draw a marker)?
    fn gap_above(&self, row: u32) -> bool {
        row > 0 && self.hidden.binary_search(&(row - 1)).is_ok()
    }
}

/// How the current cell edit started; decides what arrow keys do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditKind {
    /// Started by typing over a cell: arrow keys commit and move.
    Enter,
    /// Started with F2 / double-click: arrow keys move the text cursor.
    Edit,
    /// Typing in the formula bar.
    Bar,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Drag {
    None,
    Cells,
    Columns,
    Rows,
    Resize { col: u32, start_width: f32, start_x: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileMode {
    Open,
    SaveAs,
    ExportValues,
}

impl FileMode {
    fn title(self) -> &'static str {
        match self {
            FileMode::Open => "Open",
            FileMode::SaveAs => "Save As",
            FileMode::ExportValues => "Export Values",
        }
    }

    /// Added to a name typed without an extension.
    fn default_extension(self) -> &'static str {
        match self {
            FileMode::ExportValues => "csv",
            _ => "xlsx",
        }
    }
}

/// A system file window that is open, and what to do with its answer.
struct Picking {
    picker: Picker,
    mode: FileMode,
    /// Run after a successful save (the action that asked to save first).
    then: Option<Pending>,
    dir: PathBuf,
    name: String,
}

/// The built-in file browser, used where the system has no file window
/// (or it failed), and to correct a choice that could not be used.
struct FileDialog {
    mode: FileMode,
    dir: PathBuf,
    name: String,
    /// The folder's entries: (name, is a folder).
    entries: Vec<(String, bool)>,
    error: Option<String>,
    then: Option<Pending>,
    focus: bool,
}

impl FileDialog {
    fn new(mode: FileMode, dir: PathBuf, name: String, then: Option<Pending>, error: Option<String>) -> Self {
        let mut d = FileDialog { mode, dir: PathBuf::new(), name, entries: Vec::new(), error: None, then, focus: true };
        if let Err(e) = d.go_to(&dir) {
            // Start somewhere that can be read.
            let _ = d.go_to(&home_dir());
            d.error = Some(e);
        }
        if error.is_some() {
            d.error = error;
        }
        d
    }

    /// Show `dir`'s contents: folders, then files this mode can use.
    fn go_to(&mut self, dir: &Path) -> Result<(), String> {
        let read = std::fs::read_dir(dir).map_err(|e| format!("Could not open folder '{}': {}", dir.display(), e))?;
        let mut entries: Vec<(String, bool)> = read
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                // Follow links, so linked folders open like folders.
                let is_dir = e.path().is_dir();
                let usable = is_dir || has_spreadsheet_extension(Path::new(&name));
                (!name.starts_with('.') && usable).then_some((name, is_dir))
            })
            .collect();
        entries.sort_by_key(|(n, is_dir)| (!is_dir, n.to_lowercase()));
        self.dir = dir.to_path_buf();
        self.entries = entries;
        self.error = None;
        Ok(())
    }
}

fn has_spreadsheet_extension(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| OPEN_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Something the user asked for that would throw away unsaved changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    New,
    Open,
    Quit,
}

struct Rename {
    sheet: String,
    text: String,
    focus: bool,
}

/// Cached horizontal layout of the grid for one frame.
struct ColLayout {
    /// `starts[c]` is the left edge of column c, `starts[n]` the right edge of the last.
    starts: Vec<f32>,
}

impl ColLayout {
    fn n(&self) -> u32 {
        (self.starts.len() - 1) as u32
    }
    fn total(&self) -> f32 {
        *self.starts.last().unwrap_or(&0.0)
    }
    fn left(&self, c: u32) -> f32 {
        self.starts[(c as usize).min(self.starts.len() - 1)]
    }
    fn right(&self, c: u32) -> f32 {
        self.starts[(c as usize + 1).min(self.starts.len() - 1)]
    }
    /// Column at content x (clamped to the grid).
    fn col_at(&self, x: f32) -> u32 {
        let i = self.starts.partition_point(|&s| s <= x);
        (i.saturating_sub(1) as u32).min(self.n().saturating_sub(1))
    }
}

struct PotatoApp {
    state: AppState,
    applied_theme: Option<Theme>,
    applied_scale: Option<f32>,
    settings_dialog: Option<SettingsDialog>,
    logo: Option<TextureHandle>,
    ribbon_tab: RibbonTab,
    default_col_width: f32,
    row_height: f32,
    /// Per-sheet custom column widths.
    col_widths: HashMap<String, HashMap<u32, f32>>,
    edit_kind: EditKind,
    focus_inline: bool,
    focus_bar: bool,
    caret_to_end: bool,
    scroll_to_cursor: bool,
    drag: Drag,
    name_box: String,
    extra_rows: u32,
    extra_cols: u32,
    page_rows: u32,
    file_dialog: Option<FileDialog>,
    picking: Option<Picking>,
    confirm: Option<Pending>,
    allow_close: bool,
    rename: Option<Rename>,
    window_title: String,
    data_dialog: Option<DataDialog>,
    filter_popup: Option<FilterPopup>,
    list_popup: Option<ListPopup>,
    circle_invalid: bool,
    /// Invalid cells for the circles, with the sheet and generation they are for.
    invalid_cache: Option<InvalidCache>,
    review_dialog: Option<ReviewDialog>,
}

fn inline_id() -> Id {
    Id::unique("potato_inline_editor")
}

fn bar_id() -> Id {
    Id::unique("potato_formula_bar")
}

fn name_box_id() -> Id {
    Id::unique("potato_name_box")
}

impl PotatoApp {
    fn new(state: AppState) -> Self {
        Self {
            state,
            applied_theme: None,
            applied_scale: None,
            settings_dialog: None,
            logo: None,
            ribbon_tab: RibbonTab::Home,
            default_col_width: 96.0,
            row_height: 24.0,
            col_widths: HashMap::new(),
            edit_kind: EditKind::Edit,
            focus_inline: false,
            focus_bar: false,
            caret_to_end: false,
            scroll_to_cursor: false,
            drag: Drag::None,
            name_box: String::new(),
            extra_rows: 0,
            extra_cols: 0,
            page_rows: 20,
            file_dialog: None,
            picking: None,
            confirm: None,
            allow_close: false,
            rename: None,
            window_title: String::new(),
            data_dialog: None,
            filter_popup: None,
            list_popup: None,
            circle_invalid: false,
            invalid_cache: None,
            review_dialog: None,
        }
    }

    fn modal_open(&self) -> bool {
        self.file_dialog.is_some()
            || self.picking.is_some()
            || self.confirm.is_some()
            || self.settings_dialog.is_some()
            || self.data_dialog.is_some()
            || self.filter_popup.is_some()
            || self.list_popup.is_some()
            || self.state.validation_alert.is_some()
            || self.state.pending_entry.is_some()
            || self.state.protection_alert.is_some()
            || self.review_dialog.as_ref().is_some_and(ReviewDialog::is_modal)
    }

    fn open_review_dialog(&mut self, make: impl FnOnce(&AppState) -> ReviewDialog) {
        if self.state.commit_edit() {
            self.review_dialog = Some(make(&self.state));
        }
    }

    fn open_data_dialog(&mut self, make: impl FnOnce(&AppState) -> DataDialog) {
        if self.state.commit_edit() {
            self.data_dialog = Some(make(&self.state));
        }
    }

    /// Run a data command and put its message (or error) in the status bar.
    fn run_data(&mut self, f: impl FnOnce(&mut AppState) -> Result<(), String>) {
        if !self.state.commit_edit() {
            return;
        }
        if let Err(e) = f(&mut self.state) {
            self.state.status_message = e;
        }
        self.scroll_to_cursor = true;
    }

    fn open_list_popup(&mut self, at: Pos2) {
        let (col, row) = self.state.cursor();
        if let Some(items) = self.state.list_choices(col, row) {
            self.list_popup = Some(ListPopup::new(col, row, at, items));
        }
    }

    fn open_settings(&mut self) {
        self.state.commit_edit();
        self.settings_dialog = Some(SettingsDialog::new(&self.state));
    }

    /// Change settings from a quick control (ribbon, title bar).
    fn update_settings(&mut self, change: impl FnOnce(&mut potatosheet::settings::AppSettings)) {
        let mut s = self.state.settings.clone();
        change(&mut s);
        self.state.set_settings(s);
        if let Err(e) = self.state.save_settings() {
            self.state.status_message = format!("Could not save settings: {}", e);
        }
    }

    /// Font for cell text, from the display settings.
    fn grid_font(&self) -> FontId {
        let d = &self.state.settings.display;
        match d.grid_font {
            GridFont::Proportional => FontId::proportional(d.grid_font_size),
            GridFont::Monospace => FontId::monospace(d.grid_font_size),
        }
    }

    /// Row height: the user's choice, but never too small for the cell text.
    fn row_h(&self) -> f32 {
        self.row_height.max((self.state.settings.display.grid_font_size * 1.45 + 5.0).round())
    }

    fn col_width(&self, col: u32) -> f32 {
        self.col_widths
            .get(&self.state.sheet_name)
            .and_then(|m| m.get(&col))
            .copied()
            .unwrap_or(self.default_col_width)
    }

    fn set_col_width(&mut self, col: u32, width: f32) {
        self.col_widths
            .entry(self.state.sheet_name.clone())
            .or_default()
            .insert(col, width.max(MIN_COL_WIDTH));
    }

    // -------------------------------------------------------------- actions

    fn begin_edit(&mut self, kind: EditKind, initial: Option<&str>) {
        match initial {
            Some(text) => self.state.start_edit_with(text),
            None => self.state.start_edit(),
        }
        // Refused (a locked cell on a protected sheet).
        if !self.state.editing {
            return;
        }
        self.edit_kind = kind;
        if kind == EditKind::Bar {
            self.focus_bar = true;
        } else {
            self.focus_inline = true;
        }
        self.caret_to_end = true;
        self.scroll_to_cursor = true;
    }

    fn end_edit_focus(&self, ctx: &egui::Context) {
        ctx.memory_mut(|m| {
            m.surrender_focus(inline_id());
            m.surrender_focus(bar_id());
        });
    }

    fn insert_function(&mut self, name: &str) {
        self.state.insert_function(name);
        self.edit_kind = EditKind::Edit;
        self.focus_inline = true;
        self.caret_to_end = true;
        self.scroll_to_cursor = true;
    }

    fn insert_template(&mut self, template: &str) {
        self.state.commit_edit();
        self.begin_edit(EditKind::Bar, Some(template));
    }

    fn request(&mut self, action: Pending, ctx: &egui::Context) {
        self.state.commit_edit();
        if self.state.dirty {
            self.confirm = Some(action);
        } else {
            self.proceed(action, ctx);
        }
    }

    fn proceed(&mut self, action: Pending, ctx: &egui::Context) {
        match action {
            Pending::New => {
                self.state.new_workbook();
                self.col_widths.clear();
            }
            Pending::Open => self.open_file_dialog(FileMode::Open),
            Pending::Quit => {
                self.allow_close = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    fn open_file_dialog(&mut self, mode: FileMode) {
        self.open_file_dialog_then(mode, None);
    }

    /// Ask where to open or save, in the system's file window. `then` runs
    /// after a successful save.
    fn open_file_dialog_then(&mut self, mode: FileMode, then: Option<Pending>) {
        let current = self.state.file_path.clone();
        // Start beside the open file, else in the home folder.
        let dir = current
            .as_deref()
            .and_then(Path::parent)
            .filter(|d| !d.as_os_str().is_empty() && d.is_dir())
            .map(Path::to_path_buf)
            .unwrap_or_else(home_dir);
        let stem = current.as_deref().and_then(Path::file_stem).map(|s| s.to_string_lossy().into_owned());
        let name = match (mode, stem) {
            (FileMode::Open, _) => String::new(),
            (FileMode::ExportValues, Some(stem)) => format!("{}-values.csv", stem),
            (FileMode::ExportValues, None) => "untitled-values.csv".to_string(),
            // A format that cannot keep the workbook is replaced by xlsx.
            (FileMode::SaveAs, Some(stem)) if self.saveable_path() => {
                current.as_deref().and_then(Path::file_name).map_or(stem, |n| n.to_string_lossy().into_owned())
            }
            (FileMode::SaveAs, Some(stem)) => format!("{}.xlsx", stem),
            (FileMode::SaveAs, None) => "untitled.xlsx".to_string(),
        };
        let kind = if mode == FileMode::Open { native_dialog::Kind::Open } else { native_dialog::Kind::Save };
        let picker = Picker::start(kind, mode.title(), &dir, &name);
        self.picking = Some(Picking { picker, mode, then, dir, name });
    }

    /// Open or save `path`, chosen in a file window. A choice that does not
    /// work opens the built-in browser there, with the reason.
    fn use_chosen_file(&mut self, mode: FileMode, mut path: PathBuf, then: Option<Pending>, ctx: &egui::Context) {
        if mode != FileMode::Open && path.extension().is_none() {
            path.set_extension(mode.default_extension());
        }
        let result = match mode {
            FileMode::Open => self.state.open_in_place(&path).map(|_| {
                self.col_widths.clear();
                self.extra_rows = 0;
                self.extra_cols = 0;
            }),
            FileMode::SaveAs => self.state.save(Some(path.clone()), ExportMode::Raw).map(|_| ()),
            FileMode::ExportValues => self.state.save(Some(path.clone()), ExportMode::Evaluated).map(|_| ()),
        };
        match result {
            Ok(()) => {
                self.file_dialog = None;
                if let Some(action) = then {
                    self.proceed(action, ctx);
                }
            }
            Err(e) => {
                let dir = path.parent().map(Path::to_path_buf).filter(|d| d.is_dir()).unwrap_or_else(home_dir);
                let name = if mode == FileMode::Open {
                    String::new()
                } else {
                    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                };
                self.file_dialog = Some(FileDialog::new(mode, dir, name, then, Some(e)));
            }
        }
    }

    fn save(&mut self) {
        self.state.commit_edit();
        if self.state.file_path.is_none() || !self.saveable_path() {
            self.open_file_dialog(FileMode::SaveAs);
        } else if let Err(e) = self.state.save(None, ExportMode::Raw) {
            self.state.status_message = e;
        }
    }

    /// Can Ctrl+S write the open file without losing anything? (Otherwise
    /// it asks where to save.)
    fn saveable_path(&self) -> bool {
        let single_sheet = self.state.workbook.sheet_names().len() == 1;
        self.state
            .file_path
            .as_deref()
            .and_then(FileFormat::from_path)
            .is_some_and(|f| f.keeps_workbook() || (f.is_delimited() && single_sheet))
            && !self.state.workbook.has_macros()
    }

    fn copy(&mut self, ctx: &egui::Context) {
        let text = self.state.copy_selection();
        ctx.copy_text(text);
    }

    fn cut(&mut self, ctx: &egui::Context) {
        let text = self.state.cut_selection();
        ctx.copy_text(text);
    }

    fn paste(&mut self, ctx: &egui::Context) {
        // Ask the platform for the clipboard; it arrives as an Event::Paste.
        ctx.send_viewport_cmd(ViewportCommand::RequestPaste);
    }

    fn autofit(&mut self, col: u32, painter: &egui::Painter) {
        let mut width: f32 = 0.0;
        let column = potatosheet::formula::ast::Bounds { c0: col, r0: 0, c1: col, r1: potatosheet::model::address::MAX_ROW };
        for (c, r) in self.state.workbook.filled_cells(&self.state.sheet_name, column) {
            let text = self.state.cell_display(c, r);
            let galley = painter.layout_no_wrap(text, self.grid_font(), Color32::WHITE);
            width = width.max(galley.size().x);
        }
        let header = painter.layout_no_wrap(col_label(col), FontId::proportional(12.5), Color32::WHITE);
        self.set_col_width(col, (width.max(header.size().x) + 16.0).max(48.0));
    }

    // ------------------------------------------------------------- keyboard

    /// Keys that work everywhere (unless a dialog is open).
    fn handle_global_shortcuts(&mut self, ctx: &egui::Context) {
        let (save_as, save, open, new, settings) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::S),
                i.consume_key(Modifiers::COMMAND, Key::S),
                i.consume_key(Modifiers::COMMAND, Key::O),
                i.consume_key(Modifiers::COMMAND, Key::N),
                i.consume_key(Modifiers::COMMAND, Key::Comma),
            )
        });
        if settings {
            self.open_settings();
            return;
        }
        if save_as {
            self.state.commit_edit();
            self.open_file_dialog(FileMode::SaveAs);
        } else if save {
            self.save();
        }
        if open {
            self.request(Pending::Open, ctx);
        }
        if new {
            self.request(Pending::New, ctx);
        }
    }

    /// Enter/Tab/Esc (and arrows in Enter mode) while a cell is being edited.
    fn handle_edit_keys(&mut self, ctx: &egui::Context) {
        if !self.state.editing {
            return;
        }
        let focused = ctx.memory(|m| m.focused());
        let ours = focused == Some(inline_id()) || focused == Some(bar_id());
        if !ours && !self.focus_inline && !self.focus_bar {
            return;
        }
        let arrows = self.edit_kind == EditKind::Enter;
        let st = &self.state.settings;
        let (enter, enter_back) = (st.enter_step(false), st.enter_step(true));
        let (tab, tab_back) = (st.tab_step(false), st.tab_step(true));
        let mut mv: Option<(i32, i32)> = None;
        let mut cancel = false;
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::NONE, Key::Escape) {
                cancel = true;
            } else if i.consume_key(Modifiers::SHIFT, Key::Enter) {
                mv = Some(enter_back);
            } else if i.consume_key(Modifiers::NONE, Key::Enter) {
                mv = Some(enter);
            } else if i.consume_key(Modifiers::SHIFT, Key::Tab) {
                mv = Some(tab_back);
            } else if i.consume_key(Modifiers::NONE, Key::Tab) {
                mv = Some(tab);
            } else if arrows {
                for (key, d) in [
                    (Key::ArrowUp, (0, -1)),
                    (Key::ArrowDown, (0, 1)),
                    (Key::ArrowLeft, (-1, 0)),
                    (Key::ArrowRight, (1, 0)),
                ] {
                    if i.consume_key(Modifiers::NONE, key) {
                        mv = Some(d);
                        break;
                    }
                }
            }
        });
        if cancel {
            self.state.cancel_edit();
            self.end_edit_focus(ctx);
        } else if let Some((dc, dr)) = mv {
            self.state.commit_and_move(dc, dr);
            if self.state.editing {
                // Refused by a validation rule: keep the editor open.
                self.focus_inline = self.edit_kind != EditKind::Bar;
                self.focus_bar = self.edit_kind == EditKind::Bar;
            } else {
                self.end_edit_focus(ctx);
            }
            self.scroll_to_cursor = true;
        }
    }

    /// Navigation, typing and clipboard while no text field has focus.
    fn handle_grid_keys(&mut self, ctx: &egui::Context) {
        if self.state.editing || ctx.egui_wants_keyboard_input() {
            return;
        }
        enum Act {
            Move(i32, i32),
            Extend(i32, i32),
            Jump(i32, i32),
            JumpExtend(i32, i32),
            Home,
            Top,
            Edit,
            Note,
            Clear,
            Collapse,
            Undo,
            Redo,
            SelectAll,
            Type(String),
            Copy,
            Cut,
            Paste(String),
        }
        type KeyBinding = (Modifiers, Key, fn(i32) -> Act);
        let page = self.page_rows.max(1) as i32;
        let st = &self.state.settings;
        let steps = [
            (Modifiers::NONE, Key::Tab, st.tab_step(false)),
            (Modifiers::SHIFT, Key::Tab, st.tab_step(true)),
            (Modifiers::NONE, Key::Enter, st.enter_step(false)),
            (Modifiers::SHIFT, Key::Enter, st.enter_step(true)),
        ];
        let mut acts = Vec::new();
        ctx.input_mut(|i| {
            let m = i.modifiers;
            let mut typed = String::new();
            for ev in &i.events {
                match ev {
                    Event::Copy => acts.push(Act::Copy),
                    Event::Cut => acts.push(Act::Cut),
                    Event::Paste(t) => acts.push(Act::Paste(t.clone())),
                    Event::Text(t) if !m.command => typed.push_str(t),
                    _ => {}
                }
            }
            if !typed.is_empty() {
                // Keep the text out of the inline editor we are about to open.
                i.events.retain(|e| !matches!(e, Event::Text(_)));
                acts.push(Act::Type(typed));
                return;
            }
            let arrows = [
                (Key::ArrowUp, 0, -1),
                (Key::ArrowDown, 0, 1),
                (Key::ArrowLeft, -1, 0),
                (Key::ArrowRight, 1, 0),
            ];
            for (key, dc, dr) in arrows {
                if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, key) {
                    acts.push(Act::JumpExtend(dc, dr));
                } else if i.consume_key(Modifiers::COMMAND, key) {
                    acts.push(Act::Jump(dc, dr));
                } else if i.consume_key(Modifiers::SHIFT, key) {
                    acts.push(Act::Extend(dc, dr));
                } else if i.consume_key(Modifiers::NONE, key) {
                    acts.push(Act::Move(dc, dr));
                }
            }
            for (mods, key, (dc, dr)) in steps {
                if i.consume_key(mods, key) {
                    acts.push(Act::Move(dc, dr));
                }
            }
            let keys: [KeyBinding; 12] = [
                (Modifiers::NONE, Key::PageDown, |p| Act::Move(0, p)),
                (Modifiers::NONE, Key::PageUp, |p| Act::Move(0, -p)),
                (Modifiers::NONE, Key::Home, |_| Act::Home),
                (Modifiers::COMMAND, Key::Home, |_| Act::Top),
                (Modifiers::NONE, Key::F2, |_| Act::Edit),
                (Modifiers::SHIFT, Key::F2, |_| Act::Note),
                (Modifiers::NONE, Key::Delete, |_| Act::Clear),
                (Modifiers::NONE, Key::Backspace, |_| Act::Clear),
                (Modifiers::NONE, Key::Escape, |_| Act::Collapse),
                (Modifiers::COMMAND, Key::Z, |_| Act::Undo),
                (Modifiers::COMMAND, Key::Y, |_| Act::Redo),
                (Modifiers::COMMAND, Key::A, |_| Act::SelectAll),
            ];
            for (mods, key, make) in keys {
                if i.consume_key(mods, key) {
                    acts.push(make(page));
                }
            }
            if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) {
                acts.push(Act::Redo);
            }
        });

        for act in acts {
            let st = &mut self.state;
            match act {
                Act::Move(dc, dr) => st.move_cursor(dc, dr),
                Act::Extend(dc, dr) => st.extend_selection(dc, dr),
                Act::Jump(dc, dr) => st.jump(dc, dr),
                Act::JumpExtend(dc, dr) => st.jump_extend(dc, dr),
                Act::Home => {
                    let r = st.cursor_row;
                    st.select_cell(0, r);
                }
                Act::Top => st.select_cell(0, 0),
                Act::Edit => self.begin_edit(EditKind::Edit, None),
                Act::Note => self.open_review_dialog(|s| ReviewDialog::Note(NoteDialog::new(s))),
                Act::Clear => st.clear_selection(),
                Act::Collapse => {
                    let (c, r) = st.cursor();
                    st.select_cell(c, r);
                }
                Act::Undo => st.undo(),
                Act::Redo => st.redo(),
                Act::SelectAll => st.select_all(),
                Act::Type(text) => self.begin_edit(EditKind::Enter, Some(&text)),
                Act::Copy => self.copy(ctx),
                Act::Cut => self.cut(ctx),
                Act::Paste(text) => self.state.paste_text(&text),
            }
            self.scroll_to_cursor = true;
        }
    }

    // ------------------------------------------------------------- chrome

    fn render_logo(&mut self, ui: &mut egui::Ui) {
        if self.logo.is_none()
            && let Ok(icon) = eframe::icon_data::from_png_bytes(LOGO_PNG_BYTES) {
                let image = ColorImage::from_rgba_unmultiplied(
                    [icon.width as usize, icon.height as usize],
                    &icon.rgba,
                );
                self.logo = Some(ui.ctx().load_texture("potatosheet_logo", image, TextureOptions::LINEAR));
            }
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::same(6), Color32::from_rgb(252, 249, 242));
        if let Some(tex) = &self.logo {
            ui.painter().image(
                tex.id(),
                rect.shrink(1.0),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
    }

    fn render_title_bar(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        egui::Frame::new()
            .fill(pal.chrome_bg)
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    self.render_logo(ui);
                    ui.add_space(4.0);
                    ui.label(RichText::new("PotatoSheet").strong().size(15.0).color(pal.chrome_text));
                    ui.label(RichText::new("·").color(pal.chrome_subtle));
                    ui.label(RichText::new(self.state.file_label()).size(13.0).color(pal.chrome_subtle));
                    if self.state.dirty {
                        ui.label(RichText::new("●").size(10.0).color(pal.accent))
                            .on_hover_text("Unsaved changes");
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let btn = egui::Button::new(RichText::new("⚙ Settings").size(12.0).color(pal.chrome_text))
                            .fill(pal.chrome_bg)
                            .stroke(Stroke::new(1.0, pal.chrome_subtle.gamma_multiply(0.5)));
                        if ui.add(btn).on_hover_text("Settings (Ctrl+,)").clicked() {
                            self.open_settings();
                        }
                    });
                });
            });
    }

    fn render_ribbon(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let ctx = ui.ctx().clone();
        egui::Frame::new()
            .fill(pal.toolbar_bg)
            .inner_margin(egui::Margin { left: 12, right: 12, top: 4, bottom: 0 })
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 18.0;
                    for (tab, label) in [
                        (RibbonTab::Home, "Home"),
                        (RibbonTab::Formulas, "Formulas"),
                        (RibbonTab::Data, "Data"),
                        (RibbonTab::Review, "Review"),
                        (RibbonTab::View, "View"),
                    ] {
                        let active = self.ribbon_tab == tab;
                        let mut text = RichText::new(label).size(13.0).color(if active {
                            pal.header_active_text
                        } else {
                            pal.header_text
                        });
                        if active {
                            text = text.strong();
                        }
                        let resp = ui.add(egui::Button::new(text).frame(false));
                        if active {
                            let bar = Rect::from_min_max(
                                Pos2::new(resp.rect.left(), resp.rect.bottom() + 1.0),
                                Pos2::new(resp.rect.right(), resp.rect.bottom() + 3.0),
                            );
                            ui.painter().rect_filled(bar, 1.0, pal.accent);
                        }
                        if resp.clicked() {
                            self.ribbon_tab = tab;
                        }
                    }
                });
            });

        egui::Frame::new()
            .fill(pal.toolbar_bg)
            .stroke(Stroke::new(1.0, pal.border))
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    match self.ribbon_tab {
                        RibbonTab::Home => self.ribbon_home(ui, &ctx),
                        RibbonTab::Formulas => self.ribbon_formulas(ui, pal),
                        RibbonTab::Data => self.ribbon_data(ui),
                        RibbonTab::Review => self.ribbon_review(ui),
                        RibbonTab::View => self.ribbon_view(ui, pal),
                    }
                });
            });
    }

    fn ribbon_home(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if ui.button("New").on_hover_text("New workbook (Ctrl+N)").clicked() {
            self.request(Pending::New, ctx);
        }
        if ui.button("Open…").on_hover_text("Open CSV or Excel file (Ctrl+O)").clicked() {
            self.request(Pending::Open, ctx);
        }
        if ui.button("Save").on_hover_text("Save (Ctrl+S)").clicked() {
            self.save();
        }
        if ui.button("Save As…").on_hover_text("Ctrl+Shift+S").clicked() {
            self.state.commit_edit();
            self.open_file_dialog(FileMode::SaveAs);
        }
        if ui.button("Export values…").on_hover_text("Save results instead of formulas").clicked() {
            self.state.commit_edit();
            self.open_file_dialog(FileMode::ExportValues);
        }
        ui.separator();
        if ui.add_enabled(self.state.can_undo(), egui::Button::new("Undo")).on_hover_text("Ctrl+Z").clicked() {
            self.state.undo();
        }
        if ui.add_enabled(self.state.can_redo(), egui::Button::new("Redo")).on_hover_text("Ctrl+Y").clicked() {
            self.state.redo();
        }
        ui.separator();
        if ui.button("Cut").on_hover_text("Ctrl+X").clicked() {
            self.cut(ctx);
        }
        if ui.button("Copy").on_hover_text("Ctrl+C").clicked() {
            self.copy(ctx);
        }
        if ui.button("Paste").on_hover_text("Ctrl+V").clicked() {
            self.paste(ctx);
        }
        if ui.button("Clear").on_hover_text("Delete").clicked() {
            self.state.clear_selection();
        }
        ui.separator();
        if ui.button("Σ AutoSum").on_hover_text("Sum the selection, or the numbers above").clicked() {
            self.insert_function("SUM");
        }
    }

    fn ribbon_formulas(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.label(RichText::new("On selection:").color(pal.header_text));
        for name in ["SUM", "AVERAGE", "COUNT", "MIN", "MAX"] {
            if ui
                .button(name)
                .on_hover_text(format!("={}(…) over the selection, or the numbers above", name))
                .clicked()
            {
                self.insert_function(name);
            }
        }
        ui.separator();
        ui.label(RichText::new("Insert:").color(pal.header_text));
        let r = self.state.selection_ref();
        let templates = [
            ("IF", format!("=IF({}>0, \"Yes\", \"No\")", r)),
            ("ROUND", format!("=ROUND({}, 2)", r)),
            ("ABS", format!("=ABS({})", r)),
            ("LEN", format!("=LEN({})", r)),
            ("UPPER", format!("=UPPER({})", r)),
            ("CONCATENATE", format!("=CONCATENATE({}, \" \", )", r)),
        ];
        for (label, tmpl) in templates {
            if ui.button(label).on_hover_text(&tmpl).clicked() {
                self.insert_template(&tmpl);
            }
        }
    }

    fn ribbon_data(&mut self, ui: &mut egui::Ui) {
        if ui.button("↑ A→Z").on_hover_text("Sort by the active column, smallest first").clicked() {
            self.run_data(|s| s.sort_by_cursor_column(false));
        }
        if ui.button("↓ Z→A").on_hover_text("Sort by the active column, largest first").clicked() {
            self.run_data(|s| s.sort_by_cursor_column(true));
        }
        if ui.button("Sort…").on_hover_text("Sort by several columns").clicked() {
            self.open_data_dialog(|s| DataDialog::Sort(SortDialog::new(s)));
        }
        ui.separator();
        let filtered = self.state.filter().is_some();
        if ui.selectable_label(filtered, "Filter").on_hover_text("Filter buttons on the header row").clicked() {
            self.run_data(|s| s.toggle_filter());
        }
        if ui.add_enabled(filtered, egui::Button::new("Clear")).on_hover_text("Show all rows again").clicked() {
            self.run_data(|s| {
                s.clear_filters();
                Ok(())
            });
        }
        if ui.add_enabled(filtered, egui::Button::new("Reapply")).on_hover_text("Filter again after the data changed").clicked() {
            self.run_data(|s| {
                s.reapply_filter();
                Ok(())
            });
        }
        ui.separator();
        if ui.button("Remove Duplicates…").clicked() {
            self.open_data_dialog(|s| DataDialog::Dedupe(DedupeDialog::new(s)));
        }
        if ui.button("Text to Columns…").clicked() {
            self.open_data_dialog(|_| DataDialog::Split(SplitDialog::new()));
        }
        if ui.button("Flash Fill").on_hover_text("Fill the active column from the examples typed in it").clicked() {
            self.run_data(|s| s.flash_fill());
        }
        ui.separator();
        ui.menu_button("Validation", |ui| {
            if ui.button("Data Validation…").clicked() {
                self.open_data_dialog(|s| DataDialog::Validation(ValidationDialog::new(s)));
                ui.close();
            }
            if ui.checkbox(&mut self.circle_invalid, "Circle invalid data").clicked() {
                self.invalid_cache = None;
                ui.close();
            }
            if ui.button("Go to next invalid cell").clicked() {
                let cells = self.state.invalid_cells();
                let here = self.state.cursor();
                let next = cells.iter().find(|&&(c, r)| (r, c) > (here.1, here.0)).or(cells.first()).copied();
                match next {
                    Some((c, r)) => {
                        self.state.select_cell(c, r);
                        self.scroll_to_cursor = true;
                    }
                    None => self.state.status_message = "No invalid data".into(),
                }
                ui.close();
            }
        });
        ui.menu_button("Conditional Formatting", |ui| {
            for (kind, label) in [
                ("value", "Highlight cells: value is…"),
                ("text", "Highlight cells: text that…"),
                ("duplicates", "Highlight duplicates…"),
                ("top", "Top / bottom rules…"),
                ("average", "Above / below average…"),
                ("blanks", "Blanks…"),
                ("errors", "Errors…"),
                ("formula", "Use a formula…"),
                ("bar", "Data bars…"),
                ("scale", "Colour scales…"),
            ] {
                if ui.button(label).clicked() {
                    self.open_data_dialog(|_| DataDialog::Format(FormatDialog::with_kind(kind)));
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("Manage rules…").clicked() {
                self.open_data_dialog(|_| DataDialog::Format(FormatDialog::new(true)));
                ui.close();
            }
            if ui.button("Clear rules from selection").clicked() {
                self.run_data(|s| {
                    s.clear_cond_formats();
                    Ok(())
                });
                ui.close();
            }
        });
        ui.separator();
        if ui.button("Goal Seek…").clicked() {
            self.open_data_dialog(|s| DataDialog::Goal(GoalDialog::new(s)));
        }
        if ui.button("PivotTable…").clicked() {
            self.open_data_dialog(|s| DataDialog::Pivot(PivotDialog::new(s)));
        }
        if !self.state.pivots.is_empty() && ui.button("Refresh pivots").clicked() {
            self.run_data(|s| s.refresh_pivots().map(|n| s.status_message = format!("Refreshed {} pivot table(s)", n)));
        }
    }

    fn ribbon_review(&mut self, ui: &mut egui::Ui) {
        let (c, r) = self.state.cursor();
        let has_note = self.state.has_note(c, r);
        if ui.button(if has_note { "Edit Note" } else { "New Note" }).on_hover_text("A note on the active cell (Shift+F2)").clicked() {
            self.open_review_dialog(|s| ReviewDialog::Note(NoteDialog::new(s)));
        }
        if ui.add_enabled(has_note, egui::Button::new("Delete Note")).clicked() {
            self.run_data(|s| s.set_note(c, r, ""));
        }
        if ui.button("Next Note").on_hover_text("Go to the next note on this sheet").clicked() {
            self.run_data(|s| s.next_note(false));
        }
        ui.separator();
        if ui.button("Trace Precedents").on_hover_text("Arrows from the cells this formula reads (again: one level further)").clicked() {
            self.run_data(|s| s.trace_precedents());
        }
        if ui.button("Trace Dependents").on_hover_text("Arrows to the formulas that read this cell (again: one level further)").clicked() {
            self.run_data(|s| s.trace_dependents());
        }
        if ui.add_enabled(self.state.trace.is_some(), egui::Button::new("Remove Arrows")).clicked() {
            self.state.clear_trace();
        }
        if ui.button("Error Origin").on_hover_text("Find the cell an error starts in, and go there").clicked() {
            self.run_data(|s| s.explain_error(true));
        }
        if ui.button("Evaluate Formula").on_hover_text("Work through the active cell's formula one step at a time").clicked() {
            if !self.state.commit_edit() {
                return;
            }
            match self.state.start_evaluation() {
                Ok(()) => self.review_dialog = Some(ReviewDialog::Evaluate),
                Err(e) => self.state.status_message = e,
            }
        }
        if ui.button("Circular References").on_hover_text("Go to the next cell on a circular reference").clicked() {
            self.run_data(|s| s.next_circular());
        }
        ui.separator();
        ui.menu_button("Protect", |ui| {
            let sheet_protected = self.state.sheet_protection().is_some();
            if !sheet_protected && ui.button("Protect Sheet…").clicked() {
                self.open_review_dialog(|_| ReviewDialog::Protect(ProtectDialog::new()));
                ui.close();
            }
            if sheet_protected && ui.button("Unprotect Sheet…").clicked() {
                if self.state.sheet_needs_password() {
                    self.open_review_dialog(|_| ReviewDialog::Password(PasswordDialog::new(PasswordAction::UnprotectSheet)));
                } else {
                    self.run_data(|s| s.unprotect_sheet(""));
                }
                ui.close();
            }
            if !self.state.workbook_protected() && ui.button("Protect Workbook…").clicked() {
                self.open_review_dialog(|_| ReviewDialog::Password(PasswordDialog::new(PasswordAction::ProtectBook)));
                ui.close();
            }
            if self.state.workbook_protected() && ui.button("Unprotect Workbook…").clicked() {
                if self.state.workbook_needs_password() {
                    self.open_review_dialog(|_| ReviewDialog::Password(PasswordDialog::new(PasswordAction::UnprotectBook)));
                } else {
                    self.run_data(|s| s.unprotect_workbook(""));
                }
                ui.close();
            }
            ui.separator();
            if ui.button("Unlock Cells").on_hover_text("The selection stays editable when the sheet is protected").clicked() {
                self.run_data(|s| s.set_locked(false));
                ui.close();
            }
            if ui.button("Lock Cells").clicked() {
                self.run_data(|s| s.set_locked(true));
                ui.close();
            }
            if ui.button("Hide Formulas").on_hover_text("The selection's formulas are not shown while the sheet is protected").clicked() {
                self.run_data(|s| s.set_formulas_hidden(true));
                ui.close();
            }
            if ui.button("Show Formulas").clicked() {
                self.run_data(|s| s.set_formulas_hidden(false));
                ui.close();
            }
        });
        ui.separator();
        if ui.button("Snapshots…").on_hover_text("Take, compare with and restore copies of the workbook").clicked() {
            self.open_review_dialog(|_| ReviewDialog::Snapshots(SnapshotDialog::new()));
        }
        if ui.button("Compare with last").on_hover_text("Show every change since the newest snapshot").clicked() {
            self.run_data(|s| s.compare_with_snapshot(""));
        }
        if self.state.diff_view.is_some() {
            if ui.button("◀").on_hover_text("Previous change").clicked() {
                self.run_data(|s| s.diff_step(-1));
            }
            if ui.button("▶").on_hover_text("Next change").clicked() {
                self.run_data(|s| s.diff_step(1));
            }
            if ui.button("Report").on_hover_text("List every change on a new sheet").clicked() {
                self.run_data(|s| s.diff_report());
            }
            if ui.button("Close").on_hover_text("Stop showing the comparison").clicked() {
                self.state.close_diff();
            }
        }
    }

    fn ribbon_view(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let mut gridlines = self.state.settings.display.show_gridlines;
        if ui.checkbox(&mut gridlines, "Gridlines").changed() {
            self.update_settings(|s| s.display.show_gridlines = gridlines);
        }
        ui.separator();
        ui.label(RichText::new("Theme:").color(pal.header_text));
        for theme in Theme::ALL {
            let label = theme.label().split(" (").next().unwrap_or("");
            if ui.selectable_label(self.state.settings.display.theme == theme, label).clicked() {
                self.update_settings(|s| s.display.theme = theme);
            }
        }
        ui.separator();
        ui.label(RichText::new("Row height").color(pal.header_text));
        ui.add(egui::Slider::new(&mut self.row_height, 18.0..=48.0).show_value(false));
        ui.label(RichText::new("Column width").color(pal.header_text));
        ui.add(egui::Slider::new(&mut self.default_col_width, 48.0..=240.0).show_value(false));
        ui.separator();
        let col = self.state.cursor_col;
        if ui
            .button(format!("Fit column {}", col_label(col)))
            .on_hover_text("Or double-click the column's right border")
            .clicked()
        {
            let painter = ui.painter().clone();
            self.autofit(col, &painter);
        }
        if ui.button("Reset widths").clicked() {
            self.col_widths.remove(&self.state.sheet_name);
        }
        ui.separator();
        if ui.button("⚙ Settings…").on_hover_text("Ctrl+,").clicked() {
            self.open_settings();
        }
    }

    fn render_formula_bar(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        egui::Frame::new()
            .fill(pal.cell_bg)
            .stroke(Stroke::new(1.0, pal.border))
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    // Name box: shows the selection, type a reference to jump.
                    let focused = ui.ctx().memory(|m| m.has_focus(name_box_id()));
                    if !focused {
                        self.name_box = self.state.selection_ref();
                    }
                    let nb = ui.add(
                        egui::TextEdit::singleline(&mut self.name_box)
                            .id(name_box_id())
                            .desired_width(90.0)
                            .font(egui::TextStyle::Monospace)
                            .align(Align2::CENTER_CENTER),
                    );
                    let nb = nb.on_hover_text(
                        "Type a cell (B12), a range (A1:C5) or a name, then Enter. A new name names the selection",
                    );
                    if nb.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        let target = self.name_box.clone();
                        match self.state.name_box_submit(&target) {
                            Ok(()) => self.scroll_to_cursor = true,
                            Err(e) => self.state.status_message = e,
                        }
                    }

                    let editing = self.state.editing;
                    if ui
                        .add_enabled(editing, egui::Button::new(RichText::new("✕").color(pal.error_text)).frame(false))
                        .on_hover_text("Cancel (Esc)")
                        .clicked()
                    {
                        self.state.cancel_edit();
                    }
                    if ui
                        .add_enabled(editing, egui::Button::new(RichText::new("✓").color(pal.accent_strong)).frame(false))
                        .on_hover_text("Enter")
                        .clicked()
                    {
                        self.state.commit_edit();
                    }
                    ui.label(RichText::new("fx").italics().strong().size(14.0).color(pal.header_text));
                    ui.separator();

                    if !self.state.editing {
                        let (c, r) = self.state.cursor();
                        self.state.edit_buffer = self.state.raw_cell_text(c, r);
                    }
                    let mut layouter = bidi_layouter(egui::TextStyle::Monospace.resolve(ui.style()));
                    let rtl = bidi::has_rtl(&self.state.edit_buffer);
                    let mut edit = egui::TextEdit::singleline(&mut self.state.edit_buffer)
                        .id(bar_id())
                        .desired_width(ui.available_width())
                        .frame(egui::Frame::NONE)
                        .font(egui::TextStyle::Monospace)
                        .hint_text("Type a value, or = to start a formula, e.g. =SUM(A1:A9)");
                    if rtl {
                        edit = edit.layouter(&mut layouter);
                    }
                    let mut out = edit.show(ui);
                    if self.focus_bar {
                        out.response.request_focus();
                        self.focus_bar = false;
                    }
                    if self.caret_to_end && self.edit_kind == EditKind::Bar {
                        let n = self.state.edit_buffer.chars().count();
                        out.state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(n))));
                        out.state.store(ui.ctx(), out.response.id);
                        self.caret_to_end = false;
                    }
                    if out.response.has_focus() && !self.state.editing {
                        self.state.editing = true;
                        self.edit_kind = EditKind::Bar;
                    }
                });
            });
    }

    // --------------------------------------------------------------- grid

    fn col_layout(&mut self) -> ColLayout {
        let used = self.state.used_extent().unwrap_or((0, 0));
        let mut far = used.0.max(self.state.cursor_col);
        if self.state.sel_end.0 < MAX_COL {
            far = far.max(self.state.sel_end.0);
        }
        let n = (far + 1 + 26 + self.extra_cols).clamp(40, MAX_COL + 1);
        let widths = self.col_widths.get(&self.state.sheet_name);
        let mut starts = Vec::with_capacity(n as usize + 1);
        let mut x = 0.0;
        starts.push(x);
        for c in 0..n {
            x += widths.and_then(|m| m.get(&c)).copied().unwrap_or(self.default_col_width);
            starts.push(x);
        }
        ColLayout { starts }
    }

    fn row_count(&self) -> u32 {
        let used = self.state.used_extent().unwrap_or((0, 0));
        let mut far = used.1.max(self.state.cursor_row);
        if self.state.sel_end.1 < MAX_ROW {
            far = far.max(self.state.sel_end.1);
        }
        (far + 1 + 100 + self.extra_rows).clamp(200, MAX_ROW + 1)
    }

    fn render_grid(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());

        let cols = self.col_layout();
        let map = RowMap { hidden: self.state.hidden_rows() };
        let n_rows = map.disp(self.row_count());
        let rh = self.row_h();
        let digits = (map.sheet(n_rows - 1) + 1).to_string().len() as f32;
        let rn_w = (16.0 + digits * 7.5).max(44.0);

        let body = Rect::from_min_max(full.min + Vec2::new(rn_w, HEADER_HEIGHT), full.max);
        let mut body_ui = ui.new_child(UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::Min)));
        let sheet_id = self.state.sheet_name.clone();
        let output = egui::ScrollArea::both()
            .id_salt(("grid", sheet_id))
            .auto_shrink([false, false])
            .show_viewport(&mut body_ui, |ui, viewport| {
                self.grid_body(ui, viewport, &cols, &map, n_rows, pal);
            });
        let offset = output.state.clamped_offset();
        let visible_rows = (body.height() / rh).floor().max(1.0) as u32;
        self.page_rows = visible_rows.saturating_sub(1).max(1);

        self.grid_headers(ui, full, body, offset, &cols, &map, n_rows, rn_w, pal);

        if !ui.input(|i| i.pointer.primary_down()) {
            self.drag = Drag::None;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn grid_body(&mut self, ui: &mut egui::Ui, viewport: Rect, cols: &ColLayout, map: &RowMap, n_rows: u32, pal: &Palette) {
        let rh = self.row_h();
        let size = Vec2::new(cols.total(), n_rows as f32 * rh);
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let origin = rect.min;
        let to_screen = |x: f32, y: f32| Pos2::new(origin.x + x, origin.y + y);
        // Takes a sheet row.
        let cell_rect = |c: u32, r: u32| {
            let d = map.disp(r);
            Rect::from_min_max(
                to_screen(cols.left(c), d as f32 * rh),
                to_screen(cols.right(c), (d + 1) as f32 * rh),
            )
        };
        let cell_at = |p: Pos2| -> (u32, u32) {
            let x = p.x - origin.x;
            let y = (p.y - origin.y).max(0.0);
            (cols.col_at(x), map.sheet(((y / rh) as u32).min(n_rows - 1)))
        };
        // Filter buttons on the header row, and the list drop-down of the active cell.
        let filter = self.state.filter();
        let button_rect = |c: u32, r: u32| {
            let cell = cell_rect(c, r);
            let side = (cell.height() - 6.0).clamp(10.0, 18.0);
            Rect::from_center_size(Pos2::new(cell.max.x - side / 2.0 - 3.0, cell.center().y), Vec2::splat(side))
        };
        let (cur_c, cur_r) = self.state.cursor();
        let list_button = (!self.state.editing && self.state.validation_here().is_some_and(|v| v.dropdown))
            .then(|| self.state.list_choices(cur_c, cur_r))
            .flatten()
            .map(|_| {
                let cell = cell_rect(cur_c, cur_r);
                Rect::from_min_size(Pos2::new(cell.max.x + 1.0, cell.min.y), Vec2::new(16.0, cell.height()))
            });
        let filter_button_at = |p: Pos2| -> Option<u32> {
            let f = filter.as_ref()?;
            (f.bounds.c0..=f.bounds.c1).find(|&c| button_rect(c, f.bounds.r0).contains(p))
        };

        // Grow the grid as the user scrolls near its end.
        if viewport.max.y > size.y - rh * 10.0 && n_rows <= MAX_ROW {
            self.extra_rows += 100;
        }
        if viewport.max.x > size.x - self.default_col_width * 3.0 && cols.n() <= MAX_COL {
            self.extra_cols += 10;
        }

        // ---- interaction
        let (shift, primary_pressed, primary_down) =
            ui.input(|i| (i.modifiers.shift, i.pointer.primary_pressed(), i.pointer.primary_down()));
        let pointer = ui.input(|i| i.pointer.interact_pos());

        let on_button = pointer.is_some_and(|p| filter_button_at(p).is_some() || list_button.is_some_and(|b| b.contains(p)));
        if resp.double_clicked() {
            if let Some(p) = pointer.filter(|_| !on_button) {
                let (c, r) = cell_at(p);
                self.state.select_cell(c, r);
                self.begin_edit(EditKind::Edit, None);
            }
        } else if primary_pressed && resp.hovered()
            && let Some(p) = pointer {
                let (c, r) = cell_at(p);
                if let Some(fc) = filter_button_at(p) {
                    if self.state.commit_edit() {
                        let below = button_rect(fc, filter.as_ref().map_or(0, |f| f.bounds.r0)).right_bottom();
                        let at = Pos2::new((below.x - 250.0).max(origin.x + viewport.min.x), below.y + 2.0);
                        self.filter_popup = FilterPopup::new(&self.state, fc, at);
                    }
                } else if let Some(b) = list_button.filter(|b| b.contains(p)) {
                    self.open_list_popup(b.left_bottom());
                } else {
                    if shift {
                        self.state.extend_to(c, r);
                    } else {
                        self.state.select_cell(c, r);
                    }
                    self.drag = Drag::Cells;
                }
            }
        if self.drag == Drag::Cells && primary_down
            && let Some(p) = pointer {
                let (c, r) = cell_at(p);
                if (c, r) != self.state.sel_end {
                    self.state.extend_to(c, r);
                    ui.scroll_to_rect(cell_rect(c, r), None);
                }
            }
        if resp.secondary_clicked()
            && let Some(p) = pointer {
                let (c, r) = cell_at(p);
                if !self.state.in_selection(c, r) {
                    self.state.select_cell(c, r);
                }
            }
        let ctx = ui.ctx().clone();
        resp.context_menu(|ui| {
            if ui.button("Cut").clicked() {
                self.cut(&ctx);
                ui.close();
            }
            if ui.button("Copy").clicked() {
                self.copy(&ctx);
                ui.close();
            }
            if ui.button("Paste").clicked() {
                self.paste(&ctx);
                ui.close();
            }
            if ui.button("Clear contents").clicked() {
                self.state.clear_selection();
                ui.close();
            }
            ui.separator();
            ui.menu_button("Sort", |ui| {
                if ui.button("Smallest to largest").clicked() {
                    self.run_data(|s| s.sort_by_cursor_column(false));
                    ui.close();
                }
                if ui.button("Largest to smallest").clicked() {
                    self.run_data(|s| s.sort_by_cursor_column(true));
                    ui.close();
                }
            });
            if ui.button("Filter by this value").clicked() {
                self.run_data(|s| {
                    let (c, r) = s.cursor();
                    let text = s.cell_display(c, r);
                    if s.filter().is_none() {
                        s.toggle_filter()?;
                    }
                    s.set_filter(c, Some(potatosheet::model::rules::Criterion::Values { shown: [text.clone()].into(), blanks: text.is_empty() }))
                });
                ui.close();
            }
            if ui.button("Validation…").clicked() {
                self.open_data_dialog(|s| DataDialog::Validation(ValidationDialog::new(s)));
                ui.close();
            }
            if ui.button("Conditional formatting…").clicked() {
                self.open_data_dialog(|_| DataDialog::Format(FormatDialog::new(false)));
                ui.close();
            }
            ui.separator();
            let (nc, nr) = self.state.cursor();
            let has_note = self.state.has_note(nc, nr);
            if ui.button(if has_note { "Edit note…" } else { "New note…" }).clicked() {
                self.open_review_dialog(|s| ReviewDialog::Note(NoteDialog::new(s)));
                ui.close();
            }
            if has_note && ui.button("Delete note").clicked() {
                self.run_data(|s| s.set_note(nc, nr, ""));
                ui.close();
            }
            ui.menu_button("Audit", |ui| {
                if ui.button("Trace precedents").clicked() {
                    self.run_data(|s| s.trace_precedents());
                    ui.close();
                }
                if ui.button("Trace dependents").clicked() {
                    self.run_data(|s| s.trace_dependents());
                    ui.close();
                }
                if ui.button("Evaluate formula").clicked() {
                    match self.state.start_evaluation() {
                        Ok(()) => self.review_dialog = Some(ReviewDialog::Evaluate),
                        Err(e) => self.state.status_message = e,
                    }
                    ui.close();
                }
                if ui.button("Where does this error start?").clicked() {
                    self.run_data(|s| s.explain_error(true));
                    ui.close();
                }
            });
            ui.separator();
            if ui.button("Σ Sum").clicked() {
                self.insert_function("SUM");
                ui.close();
            }
            if ui.button("Average").clicked() {
                self.insert_function("AVERAGE");
                ui.close();
            }
        });

        if self.scroll_to_cursor {
            let (c, r) = if self.state.sel_end.0 < MAX_COL && self.state.sel_end.1 < MAX_ROW {
                self.state.sel_end
            } else {
                self.state.cursor()
            };
            if c < cols.n() && map.disp(r) < n_rows {
                ui.scroll_to_rect(cell_rect(c, r).expand(2.0), None);
            }
            self.scroll_to_cursor = false;
        }

        // ---- painting (visible cells only)
        let painter = ui.painter().clone();
        let vis = viewport.translate(origin.to_vec2());
        painter.rect_filled(vis, 0.0, pal.cell_bg);

        let c_first = cols.col_at(viewport.min.x);
        let c_last = cols.col_at(viewport.max.x);
        let r_first = ((viewport.min.y / rh).floor().max(0.0) as u32).min(n_rows - 1);
        let r_last = ((viewport.max.y / rh).ceil() as u32).min(n_rows - 1);

        // Comparison results and traced cells.
        let trace = self.state.trace.as_ref().filter(|t| t.sheet == self.state.sheet_name).cloned();
        for d in r_first..=r_last {
            let r = map.sheet(d);
            for c in c_first..=c_last {
                let tint = match self.state.diff_at(c, r) {
                    Some(Change::Added) => Some(Color32::from_rgba_unmultiplied(60, 170, 80, 90)),
                    Some(Change::Edited) => Some(Color32::from_rgba_unmultiplied(230, 180, 40, 110)),
                    Some(Change::Removed) => Some(Color32::from_rgba_unmultiplied(210, 60, 60, 90)),
                    Some(Change::Recalculated) => Some(Color32::from_rgba_unmultiplied(90, 120, 220, 70)),
                    None => None,
                };
                if let Some(t) = tint {
                    painter.rect_filled(cell_rect(c, r), 0.0, t);
                }
            }
        }
        if let Some(t) = &trace {
            for (sheet, b, _) in &t.trace.precedents {
                if *sheet != self.state.sheet_name || b.c0 > c_last || b.c1 < c_first {
                    continue;
                }
                let area = Rect::from_min_max(cell_rect(b.c0.max(c_first), b.r0).min, cell_rect(b.c1.min(c_last), b.r1).max);
                painter.rect_filled(area, 0.0, Color32::from_rgba_unmultiplied(70, 110, 220, 40));
                painter.rect_stroke(area, 0.0, Stroke::new(1.5, Color32::from_rgb(70, 110, 220)), StrokeKind::Inside);
            }
        }

        // Conditional formats: fills and data bars under everything else.
        let mut looks = HashMap::new();
        for d in r_first..=r_last {
            let r = map.sheet(d);
            for c in c_first..=c_last {
                let Some(look) = self.state.cell_look(c, r) else { continue };
                let rect = cell_rect(c, r);
                if let Some([red, g, b]) = look.style.fill {
                    painter.rect_filled(rect, 0.0, Color32::from_rgb(red, g, b));
                }
                if let Some((frac, [red, g, b])) = look.bar {
                    let bar = Rect::from_min_size(rect.min + Vec2::new(2.0, 3.0), Vec2::new((rect.width() - 4.0) * frac, rect.height() - 6.0));
                    let color = Color32::from_rgb(red, g, b);
                    painter.rect_filled(bar, 1.0, color.gamma_multiply(0.55));
                    painter.rect_stroke(bar, 1.0, Stroke::new(1.0, color), StrokeKind::Inside);
                }
                looks.insert((c, r), look);
            }
        }

        let ((s_c0, s_r0), (s_c1, s_r1)) = self.state.selection();
        let s_c1 = s_c1.min(cols.n() - 1);
        let s_r1 = s_r1.min(map.sheet(n_rows - 1));
        let sel_rect = Rect::from_min_max(cell_rect(s_c0, s_r0).min, cell_rect(s_c1, s_r1).max);
        if self.state.has_range() {
            painter.rect_filled(sel_rect, 0.0, pal.selection_fill);
            let (cc, cr) = self.state.cursor();
            let fill = looks.get(&(cc, cr)).and_then(|l| l.style.fill).map_or(pal.cell_bg, |[r, g, b]| Color32::from_rgb(r, g, b));
            painter.rect_filled(cell_rect(cc, cr), 0.0, fill);
        }

        if self.state.settings.display.show_gridlines {
            let stroke = Stroke::new(1.0, pal.grid_line);
            for c in c_first..=c_last {
                let x = origin.x + cols.right(c) - 0.5;
                painter.line_segment([Pos2::new(x, vis.top()), Pos2::new(x, vis.bottom())], stroke);
            }
            for d in r_first..=r_last {
                let y = origin.y + (d + 1) as f32 * rh - 0.5;
                painter.line_segment([Pos2::new(vis.left(), y), Pos2::new(vis.right(), y)], stroke);
            }
        }

        let font = self.grid_font();
        let editing_inline = self.state.editing && self.edit_kind != EditKind::Bar;
        let mut hovered_error: Option<String> = None;
        let hover_cell = resp.hover_pos().map(cell_at);
        for d in r_first..=r_last {
            let r = map.sheet(d);
            let views: Vec<CellView> = (c_first..=c_last).map(|c| self.state.cell_view(c, r)).collect();
            for (i, view) in views.iter().enumerate() {
                let c = c_first + i as u32;
                if view.text.is_empty() || (editing_inline && (c, r) == self.state.cursor()) {
                    continue;
                }
                if hover_cell == Some((c, r)) {
                    hovered_error = view.error.clone();
                }
                let rect = cell_rect(c, r);
                let look = looks.get(&(c, r));
                let style = look.map(|l| l.style).unwrap_or_default();
                let color = match style.text {
                    Some([red, g, b]) => Color32::from_rgb(red, g, b),
                    None if view.kind == CellKind::Error => pal.error_text,
                    None => pal.cell_text,
                };
                let rect = match &filter {
                    // Leave room for the filter button.
                    Some(f) if f.bounds.r0 == r && (f.bounds.c0..=f.bounds.c1).contains(&c) => {
                        Rect::from_min_max(rect.min, Pos2::new(button_rect(c, r).min.x - 1.0, rect.max.y))
                    }
                    _ => rect,
                };
                // Right-to-left text (Arabic, Hebrew) in reading order.
                let shown = bidi::visual(&view.text).into_owned();
                let galley = painter.layout_no_wrap(shown.clone(), font.clone(), color);
                let pad = 6.0;
                let fits = galley.size().x + pad * 2.0 <= rect.width();
                let (text, align) = match view.kind {
                    CellKind::Number if !fits => ("###".to_string(), Align2::RIGHT_CENTER),
                    CellKind::Number => (shown, Align2::RIGHT_CENTER),
                    CellKind::Boolean | CellKind::Error => (shown, Align2::CENTER_CENTER),
                    // Text that reads from the right starts at the right edge.
                    _ if bidi::is_rtl(&view.text) => (shown, Align2::RIGHT_CENTER),
                    _ => (shown, Align2::LEFT_CENTER),
                };

                // Long text spills into empty neighbours, like other spreadsheets.
                let mut clip = rect;
                if view.kind == CellKind::Text && !fits {
                    let mut j = i + 1;
                    while j < views.len() && views[j].text.is_empty() && clip.width() < galley.size().x + pad * 2.0 {
                        clip.max.x = cell_rect(c_first + j as u32, r).max.x;
                        j += 1;
                    }
                    if clip.max.x > rect.max.x {
                        // Hide the gridlines the text runs over.
                        let spill = Rect::from_min_max(
                            Pos2::new(rect.max.x - 1.0, rect.min.y),
                            Pos2::new(clip.max.x - 1.0, rect.max.y - 1.0),
                        );
                        painter.rect_filled(spill, 0.0, style.fill.map_or(pal.cell_bg, |[r, g, b]| Color32::from_rgb(r, g, b)));
                        for k in (i + 1)..j {
                            let kc = c_first + k as u32;
                            if self.state.in_selection(kc, r) && self.state.cursor() != (kc, r) {
                                painter.rect_filled(cell_rect(kc, r).intersect(spill), 0.0, pal.selection_fill);
                            }
                        }
                    }
                }
                let pos = match align {
                    Align2::RIGHT_CENTER => Pos2::new(rect.right() - pad, rect.center().y),
                    Align2::CENTER_CENTER => rect.center(),
                    _ => Pos2::new(rect.left() + pad, rect.center().y),
                };
                let clipped = painter.with_clip_rect(clip.intersect(vis));
                if style.is_empty() {
                    clipped.text(pos, align, text, font.clone(), color);
                } else {
                    let format = egui::TextFormat {
                        font_id: font.clone(),
                        color,
                        italics: style.italic,
                        underline: if style.underline { Stroke::new(1.0, color) } else { Stroke::NONE },
                        strikethrough: if style.strike { Stroke::new(1.0, color) } else { Stroke::NONE },
                        ..Default::default()
                    };
                    let galley = painter.layout_job(egui::text::LayoutJob::single_section(text, format));
                    let at = align.anchor_size(pos, galley.size()).min;
                    if style.bold {
                        clipped.galley(at + Vec2::new(0.6, 0.0), galley.clone(), color);
                    }
                    clipped.galley(at, galley, color);
                }
            }
        }

        // Filter buttons.
        if let Some(f) = &filter
            && (r_first..=r_last).contains(&map.disp(f.bounds.r0))
            && !map.hidden.contains(&f.bounds.r0)
        {
            let hover = resp.hover_pos();
            for c in f.bounds.c0.max(c_first)..=f.bounds.c1.min(c_last) {
                let b = button_rect(c, f.bounds.r0);
                let active = f.criteria.contains_key(&c);
                let hot = hover.is_some_and(|p| b.contains(p));
                painter.rect_filled(b, 3.0, if active { pal.accent } else if hot { pal.button_hover } else { pal.button_bg });
                painter.rect_stroke(b, 3.0, Stroke::new(1.0, pal.border), StrokeKind::Inside);
                let ink = if active { pal.on_accent } else { pal.header_text };
                let m = b.center();
                let w = b.width() * 0.22;
                painter.add(egui::Shape::convex_polygon(
                    vec![Pos2::new(m.x - w, m.y - w * 0.5), Pos2::new(m.x + w, m.y - w * 0.5), Pos2::new(m.x, m.y + w * 0.7)],
                    ink,
                    Stroke::NONE,
                ));
                if hot {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
            }
        }

        // Notes: a red triangle in the top-right corner; hovering shows the note.
        let mut hovered_note = None;
        for d in r_first..=r_last {
            let r = map.sheet(d);
            for c in c_first..=c_last {
                if !self.state.has_note(c, r) {
                    continue;
                }
                let rect = cell_rect(c, r);
                let k = (rect.height() * 0.3).clamp(5.0, 8.0);
                painter.add(egui::Shape::convex_polygon(
                    vec![Pos2::new(rect.max.x - k - 1.0, rect.min.y + 1.0), Pos2::new(rect.max.x - 1.0, rect.min.y + 1.0), Pos2::new(rect.max.x - 1.0, rect.min.y + k + 1.0)],
                    Color32::from_rgb(214, 40, 40),
                    Stroke::NONE,
                ));
                if hover_cell == Some((c, r)) {
                    hovered_note = self.state.note(c, r).map(|n| (rect, n));
                }
            }
        }

        // Trace arrows: from what a formula reads, to what reads it.
        if let Some(t) = &trace {
            let target = |c: u32, r: u32| cell_rect(c, r).center();
            let blue = Color32::from_rgb(50, 90, 210);
            let draw = |from: Pos2, to: Pos2, color: Color32, off_sheet: bool| {
                if off_sheet {
                    // A small sheet icon stands for cells on another sheet.
                    let icon = Rect::from_center_size(from, Vec2::new(14.0, 11.0));
                    painter.rect_filled(icon, 1.0, pal.cell_bg);
                    painter.rect_stroke(icon, 1.0, Stroke::new(1.2, color), StrokeKind::Inside);
                    painter.line_segment([icon.left_center() + Vec2::new(3.0, -2.0), icon.right_center() + Vec2::new(-3.0, -2.0)], Stroke::new(1.0, color));
                    painter.line_segment([icon.left_center() + Vec2::new(3.0, 2.0), icon.right_center() + Vec2::new(-3.0, 2.0)], Stroke::new(1.0, color));
                    painter.line_segment([from, to], Stroke::new(1.4, color));
                } else {
                    painter.circle_filled(from, 2.8, color);
                    painter.line_segment([from, to], Stroke::new(1.4, color));
                }
                painter.arrow(to - (to - from).normalized() * 9.0, (to - from).normalized() * 9.0, Stroke::new(1.6, color));
            };
            let visible = |r: u32| !map.hidden.contains(&r);
            let here = &self.state.sheet_name;
            for a in &t.trace.arrows {
                let ((fs, b), (ts, rc, rr)) = (&a.from, &a.to);
                match (fs == here, ts == here) {
                    (true, true) => {
                        if !visible(b.r0) || !visible(*rr) {
                            continue;
                        }
                        let area = Rect::from_min_max(cell_rect(b.c0, b.r0).min, cell_rect(b.c1, b.r1).max);
                        let from = if b.area() == 1 { area.center() } else { area.left_top() + Vec2::splat(4.0) };
                        draw(from, target(*rc, *rr), blue, false);
                    }
                    // Read from another sheet: the icon sits above-left of the reader.
                    (false, true) if visible(*rr) => {
                        let to = target(*rc, *rr);
                        draw(to + Vec2::new(-40.0, -26.0), to, Color32::from_gray(90), true);
                    }
                    // Read by a formula on another sheet.
                    (true, false) if visible(b.r0) => {
                        let from = target(b.c0, b.r0);
                        draw(from, from + Vec2::new(44.0, 28.0), Color32::from_gray(90), true);
                    }
                    _ => {}
                }
            }
        }

        // Red circles around data that breaks its validation rule.
        if self.circle_invalid {
            let generation = self.state.workbook.generation();
            let stale = !matches!(&self.invalid_cache, Some((s, g, _)) if *s == self.state.sheet_name && *g == generation);
            if stale {
                self.invalid_cache = Some((self.state.sheet_name.clone(), generation, self.state.invalid_cells()));
            }
            if let Some((_, _, cells)) = &self.invalid_cache {
                for &(c, r) in cells {
                    let d = map.disp(r);
                    if (c_first..=c_last).contains(&c) && (r_first..=r_last).contains(&d) && !map.hidden.contains(&r) {
                        let rect = cell_rect(c, r);
                        painter.add(egui::Shape::ellipse_stroke(rect.center(), rect.size() / 2.0 + Vec2::new(1.0, 2.0), Stroke::new(1.6, Color32::from_rgb(220, 30, 30))));
                    }
                }
            }
        }

        // Selection outline and active cell.
        if self.state.has_range() {
            painter.rect_stroke(sel_rect, 0.0, Stroke::new(1.5, pal.accent), StrokeKind::Inside);
        }
        let (cc, cr) = self.state.cursor();
        let active = cell_rect(cc, cr);
        painter.rect_stroke(active, 0.0, Stroke::new(2.0, pal.accent), StrokeKind::Inside);
        if let Some(b) = list_button {
            painter.rect_filled(b, 2.0, pal.button_bg);
            painter.rect_stroke(b, 2.0, Stroke::new(1.0, pal.border), StrokeKind::Inside);
            painter.text(b.center(), Align2::CENTER_CENTER, "▾", FontId::proportional(12.0), pal.header_text);
            if ui.input(|i| i.modifiers.alt && i.key_pressed(Key::ArrowDown)) && !self.modal_open() {
                self.open_list_popup(b.left_bottom());
            }
        }
        // The rule's input message, beside the active cell.
        if !self.modal_open()
            && let Some((title, message)) = self.state.input_message(cc, cr)
        {
            egui::Area::new(Id::unique("input_message"))
                .order(egui::Order::Tooltip)
                .fixed_pos(active.right_bottom() + Vec2::new(4.0, 4.0))
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_max_width(260.0);
                        if !title.is_empty() {
                            ui.label(RichText::new(title).strong());
                        }
                        ui.label(message);
                    });
                });
        }

        // Inline editor over the active cell, widening to fit what is typed.
        if editing_inline {
            let text_w = painter
                .layout_no_wrap(self.state.edit_buffer.clone(), font.clone(), pal.cell_text)
                .size()
                .x;
            let mut edit_rect = active;
            edit_rect.max.x = (active.min.x + text_w + 24.0).max(active.max.x).min(vis.max.x.max(active.max.x));
            painter.rect_filled(edit_rect, 0.0, pal.cell_bg);
            painter.rect_stroke(edit_rect, 0.0, Stroke::new(2.0, pal.accent), StrokeKind::Inside);
            let mut child = ui.new_child(UiBuilder::new().max_rect(edit_rect.shrink2(Vec2::new(5.0, 2.0))));
            let mut layouter = bidi_layouter(font.clone());
            let rtl = bidi::has_rtl(&self.state.edit_buffer);
            let mut edit = egui::TextEdit::singleline(&mut self.state.edit_buffer)
                .id(inline_id())
                .frame(egui::Frame::NONE)
                .font(font.clone())
                .desired_width(edit_rect.width() - 10.0);
            if rtl {
                edit = edit.layouter(&mut layouter);
            }
            let mut out = edit.show(&mut child);
            if self.focus_inline {
                out.response.request_focus();
                self.focus_inline = false;
            }
            if self.caret_to_end {
                let n = self.state.edit_buffer.chars().count();
                out.state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(n))));
                out.state.store(ui.ctx(), out.response.id);
                self.caret_to_end = false;
            }
        }

        if let Some((rect, note)) = hovered_note.filter(|_| !self.modal_open()) {
            egui::Area::new(Id::unique("note_hover"))
                .order(egui::Order::Tooltip)
                .fixed_pos(rect.right_top() + Vec2::new(6.0, 0.0))
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).fill(Color32::from_rgb(255, 250, 205)).show(ui, |ui| {
                        ui.set_max_width(260.0);
                        if !note.author.is_empty() {
                            ui.label(RichText::new(format!("{}:", note.author)).strong().color(Color32::from_rgb(40, 40, 40)));
                        }
                        ui.label(RichText::new(&note.text).color(Color32::from_rgb(40, 40, 40)));
                    });
                });
        } else if let Some(err) = hovered_error {
            resp.on_hover_ui_at_pointer(|ui| {
                ui.label(RichText::new(err).color(pal.error_text));
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn grid_headers(
        &mut self,
        ui: &mut egui::Ui,
        full: Rect,
        body: Rect,
        offset: Vec2,
        cols: &ColLayout,
        map: &RowMap,
        n_rows: u32,
        rn_w: f32,
        pal: &Palette,
    ) {
        let rh = self.row_h();
        let col_strip = Rect::from_min_max(Pos2::new(body.min.x, full.min.y), Pos2::new(full.max.x, body.min.y));
        let row_strip = Rect::from_min_max(Pos2::new(full.min.x, body.min.y), Pos2::new(body.min.x, full.max.y));
        let corner = Rect::from_min_max(full.min, body.min);
        let col_x = |c: u32| body.min.x + cols.left(c) - offset.x;
        let col_x_end = |c: u32| body.min.x + cols.right(c) - offset.x;
        let row_y = |d: u32| body.min.y + d as f32 * rh - offset.y;

        let ((s_c0, s_r0), (s_c1, s_r1)) = self.state.selection();
        let whole_cols = s_r0 == 0 && s_r1 == MAX_ROW;
        let whole_rows = s_c0 == 0 && s_c1 == MAX_COL;
        let header_font = FontId::proportional(12.5);
        let border = Stroke::new(1.0, pal.grid_line);

        // ---- column header
        let painter = ui.painter_at(col_strip);
        painter.rect_filled(col_strip, 0.0, pal.header_bg);
        let c_first = cols.col_at(offset.x);
        let c_last = cols.col_at(offset.x + col_strip.width());
        for c in c_first..=c_last {
            let r = Rect::from_min_max(Pos2::new(col_x(c), col_strip.min.y), Pos2::new(col_x_end(c), col_strip.max.y));
            let active = (s_c0..=s_c1).contains(&c);
            if active {
                painter.rect_filled(r, 0.0, if whole_cols { pal.accent.gamma_multiply(0.45) } else { pal.header_active_bg });
                painter.rect_filled(Rect::from_min_max(Pos2::new(r.min.x, r.max.y - 2.0), r.max), 0.0, pal.accent);
            }
            painter.line_segment([r.right_top(), r.right_bottom()], border);
            painter.text(
                r.center(),
                Align2::CENTER_CENTER,
                col_label(c),
                header_font.clone(),
                if active { pal.header_active_text } else { pal.header_text },
            );
        }
        painter.line_segment([col_strip.left_bottom(), col_strip.right_bottom()], border);

        // ---- row header
        let painter = ui.painter_at(row_strip);
        painter.rect_filled(row_strip, 0.0, pal.header_bg);
        let r_first = ((offset.y / rh).floor() as u32).min(n_rows - 1);
        let r_last = (((offset.y + row_strip.height()) / rh).ceil() as u32).min(n_rows - 1);
        for d in r_first..=r_last {
            let row = map.sheet(d);
            let r = Rect::from_min_max(Pos2::new(row_strip.min.x, row_y(d)), Pos2::new(row_strip.max.x, row_y(d) + rh));
            let active = (s_r0..=s_r1).contains(&row);
            if active {
                painter.rect_filled(r, 0.0, if whole_rows { pal.accent.gamma_multiply(0.45) } else { pal.header_active_bg });
                painter.rect_filled(Rect::from_min_max(Pos2::new(r.max.x - 2.0, r.min.y), r.max), 0.0, pal.accent);
            }
            painter.line_segment([r.left_bottom(), r.right_bottom()], border);
            painter.text(
                Pos2::new(r.max.x - 8.0, r.center().y),
                Align2::RIGHT_CENTER,
                (row + 1).to_string(),
                header_font.clone(),
                if active { pal.header_active_text } else { pal.header_text },
            );
            if map.gap_above(row) {
                // Hidden rows sit here.
                painter.line_segment([r.left_top(), r.right_top()], Stroke::new(2.0, pal.accent));
            }
        }
        painter.line_segment([row_strip.right_top(), row_strip.right_bottom()], border);

        // ---- corner (select all)
        let painter = ui.painter_at(corner);
        painter.rect_filled(corner, 0.0, pal.header_bg);
        let tri = vec![
            Pos2::new(corner.max.x - 5.0, corner.min.y + 8.0),
            Pos2::new(corner.max.x - 5.0, corner.max.y - 5.0),
            Pos2::new(corner.max.x - (HEADER_HEIGHT - 13.0), corner.max.y - 5.0),
        ];
        painter.add(egui::Shape::convex_polygon(tri, pal.grid_line.gamma_multiply(2.0), Stroke::NONE));
        painter.line_segment([corner.right_top(), corner.right_bottom()], border);
        painter.line_segment([corner.left_bottom(), corner.right_bottom()], border);
        let _ = rn_w;

        // ---- interaction
        let (shift, pressed, down, pointer) = ui.input(|i| {
            (i.modifiers.shift, i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.interact_pos())
        });
        let corner_resp = ui.interact(corner, Id::unique("grid_corner"), Sense::click());
        if corner_resp.on_hover_text("Select all (Ctrl+A)").clicked() {
            self.state.select_all();
        }

        let col_resp = ui.interact(col_strip, Id::unique("grid_col_header"), Sense::click_and_drag());
        let col_under = |x: f32| cols.col_at(x - body.min.x + offset.x);
        // Is the pointer on a column's right border?
        let border_hit = |x: f32| -> Option<u32> {
            let c = col_under(x);
            if (x - col_x_end(c)).abs() <= RESIZE_GRAB {
                Some(c)
            } else if c > 0 && (x - col_x(c)).abs() <= RESIZE_GRAB {
                Some(c - 1)
            } else {
                None
            }
        };
        if let Some(p) = col_resp.hover_pos()
            && (border_hit(p.x).is_some() || matches!(self.drag, Drag::Resize { .. })) {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeColumn);
            }
        if col_resp.double_clicked() {
            if let Some(c) = pointer.and_then(|p| border_hit(p.x)) {
                let painter = ui.painter().clone();
                self.autofit(c, &painter);
            }
        } else if pressed && col_resp.hovered()
            && let Some(p) = pointer {
                if let Some(c) = border_hit(p.x) {
                    self.drag = Drag::Resize { col: c, start_width: self.col_width(c), start_x: p.x };
                } else {
                    let c = col_under(p.x);
                    if shift {
                        self.state.extend_to(c, MAX_ROW);
                    } else {
                        self.state.select_column(c);
                    }
                    self.drag = Drag::Columns;
                }
            }
        if let Some(p) = pointer.filter(|_| down) {
            match self.drag {
                Drag::Resize { col, start_width, start_x } => {
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeColumn);
                    self.set_col_width(col, start_width + (p.x - start_x));
                }
                Drag::Columns => self.state.extend_to(col_under(p.x), MAX_ROW),
                Drag::Rows => {
                    let row = map.sheet((((p.y - body.min.y + offset.y) / rh).max(0.0) as u32).min(n_rows - 1));
                    self.state.extend_to(MAX_COL, row);
                }
                _ => {}
            }
        }

        let row_resp = ui.interact(row_strip, Id::unique("grid_row_header"), Sense::click_and_drag());
        if pressed && row_resp.hovered()
            && let Some(p) = pointer {
                let row = map.sheet((((p.y - body.min.y + offset.y) / rh).max(0.0) as u32).min(n_rows - 1));
                if shift {
                    self.state.extend_to(MAX_COL, row);
                } else {
                    self.state.select_row(row);
                }
                self.drag = Drag::Rows;
            }
        if row_resp.secondary_clicked()
            && let Some(p) = pointer
        {
            let row = map.sheet((((p.y - body.min.y + offset.y) / rh).max(0.0) as u32).min(n_rows - 1));
            let ((_, r0), (_, r1)) = self.state.selection();
            if !(r0..=r1).contains(&row) {
                self.state.select_row(row);
            }
        }
        row_resp.context_menu(|ui| {
            if ui.button("Hide rows").clicked() {
                self.state.set_rows_hidden(true);
                ui.close();
            }
            if ui.button("Unhide rows").on_hover_text("Select the rows around the hidden ones first").clicked() {
                self.state.set_rows_hidden(false);
                ui.close();
            }
        });
    }

    // ------------------------------------------------------- tabs + status

    fn render_sheet_tabs(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        egui::Frame::new()
            .fill(pal.tab_bar_bg)
            .stroke(Stroke::new(1.0, pal.border))
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let names = self.state.workbook.visible_sheet_names();
                    let can_delete = names.len() > 1;
                    let hidden = self.state.hidden_sheets();
                    let last = names.len().saturating_sub(1);
                    for (index, name) in names.into_iter().enumerate() {
                        let active = name == self.state.sheet_name;

                        if let Some(rename) = self.rename.as_mut().filter(|r| r.sheet == name) {
                            let resp = ui.add(egui::TextEdit::singleline(&mut rename.text).desired_width(100.0));
                            if rename.focus {
                                resp.request_focus();
                                rename.focus = false;
                            }
                            if resp.lost_focus() {
                                let cancelled = ui.input(|i| i.key_pressed(Key::Escape));
                                let r = self.rename.take().expect("rename in progress");
                                if !cancelled {
                                    if let Err(e) = self.state.rename_sheet(&r.sheet, &r.text) {
                                        self.state.status_message = e;
                                    } else if let Some(widths) = self.col_widths.remove(&r.sheet) {
                                        self.col_widths.insert(r.text.trim().to_string(), widths);
                                    }
                                }
                            }
                            continue;
                        }

                        let text = if active {
                            RichText::new(bidi::visual(&name)).strong().color(pal.header_active_text)
                        } else {
                            RichText::new(bidi::visual(&name)).color(pal.header_text)
                        };
                        let resp = egui::Frame::new()
                            .fill(if active { pal.tab_active_bg } else { pal.tab_inactive_bg })
                            .stroke(Stroke::new(1.0, pal.border))
                            .corner_radius(CornerRadius { nw: 0, ne: 0, sw: 6, se: 6 })
                            .inner_margin(egui::Margin::symmetric(14, 4))
                            .show(ui, |ui| ui.add(egui::Label::new(text).sense(Sense::click()).selectable(false)))
                            .inner;
                        if active {
                            let bar = Rect::from_min_max(
                                Pos2::new(resp.rect.left() - 12.0, resp.rect.bottom() + 2.0),
                                Pos2::new(resp.rect.right() + 12.0, resp.rect.bottom() + 4.0),
                            );
                            ui.painter().rect_filled(bar, 1.0, pal.accent);
                        }
                        if let Some([r, g, b]) = self.state.workbook.get_sheet(&name).and_then(|s| s.tab_color()) {
                            let stripe = Rect::from_min_max(
                                Pos2::new(resp.rect.left() - 10.0, resp.rect.top() - 3.0),
                                Pos2::new(resp.rect.right() + 10.0, resp.rect.top() - 1.0),
                            );
                            ui.painter().rect_filled(stripe, 1.0, Color32::from_rgb(r, g, b));
                        }
                        let resp = resp.on_hover_text("Double-click to rename, right-click for more");
                        if resp.double_clicked() {
                            self.state.commit_edit();
                            self.rename = Some(Rename { sheet: name.clone(), text: name.clone(), focus: true });
                        } else if resp.clicked() && !active {
                            let _ = self.state.switch_sheet(&name);
                        }
                        resp.context_menu(|ui| {
                            if ui.button("Rename").clicked() {
                                self.state.commit_edit();
                                self.rename = Some(Rename { sheet: name.clone(), text: name.clone(), focus: true });
                                ui.close();
                            }
                            if ui.button("Duplicate").clicked() {
                                self.state.commit_edit();
                                if let Err(e) = self.state.duplicate_sheet(&name, None) {
                                    self.state.status_message = e;
                                }
                                ui.close();
                            }
                            ui.horizontal(|ui| {
                                if ui.add_enabled(index > 0, egui::Button::new("◀ Move")).clicked() {
                                    let _ = self.state.move_sheet_by(&name, -1);
                                }
                                if ui.add_enabled(index < last, egui::Button::new("Move ▶")).clicked() {
                                    let _ = self.state.move_sheet_by(&name, 1);
                                }
                            });
                            ui.menu_button("Tab colour", |ui| {
                                for (label, [r, g, b]) in TAB_COLORS {
                                    let item = RichText::new(format!("■ {}", label)).color(Color32::from_rgb(r, g, b));
                                    if ui.button(item).clicked() {
                                        let _ = self.state.set_tab_color(&name, Some([r, g, b]));
                                        ui.close();
                                    }
                                }
                                if ui.button("No colour").clicked() {
                                    let _ = self.state.set_tab_color(&name, None);
                                    ui.close();
                                }
                            });
                            ui.separator();
                            if ui.add_enabled(can_delete, egui::Button::new("Hide")).clicked() {
                                self.state.commit_edit();
                                if let Err(e) = self.state.hide_sheet(&name) {
                                    self.state.status_message = e;
                                }
                                ui.close();
                            }
                            if !hidden.is_empty() {
                                ui.menu_button("Unhide", |ui| {
                                    for h in &hidden {
                                        if ui.button(h).clicked() {
                                            if let Err(e) = self.state.unhide_sheet(h) {
                                                self.state.status_message = e;
                                            }
                                            ui.close();
                                        }
                                    }
                                });
                            }
                            if ui.add_enabled(can_delete, egui::Button::new("Delete")).clicked() {
                                if let Err(e) = self.state.delete_sheet(&name) {
                                    self.state.status_message = e;
                                }
                                self.col_widths.remove(&name);
                                ui.close();
                            }
                        });
                    }
                    ui.add_space(6.0);
                    if ui.button(" + ").on_hover_text("Add sheet").clicked() {
                        self.state.add_sheet();
                    }
                });
            });
    }

    fn render_status_bar(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        egui::Frame::new()
            .fill(pal.chrome_bg)
            .stroke(Stroke::new(1.0, pal.border))
            .inner_margin(egui::Margin::symmetric(10, 3))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let mode = match (self.state.editing, self.edit_kind) {
                        (false, _) => "READY",
                        (true, EditKind::Enter) => "ENTER",
                        (true, _) => "EDIT",
                    };
                    egui::Frame::new()
                        .fill(pal.accent)
                        .corner_radius(CornerRadius::same(3))
                        .inner_margin(egui::Margin::symmetric(6, 0))
                        .show(ui, |ui| {
                            ui.label(RichText::new(mode).strong().size(11.0).color(pal.on_accent));
                        });
                    ui.label(RichText::new(&self.state.status_message).size(11.5).color(pal.chrome_text));

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 16.0;
                        let (c, r) = self.state.cursor();
                        let summary = self.state.status_summary();
                        if !summary.is_empty() {
                            // Right-to-left layout: add in reverse to read left to right.
                            for (label, value) in summary.iter().rev() {
                                ui.label(
                                    RichText::new(format!("{}: {}", label, value)).size(11.5).color(pal.chrome_text),
                                );
                            }
                        } else if let Some(err) = self.state.cell_view(c, r).error {
                            ui.label(RichText::new(err).size(11.5).color(pal.chrome_subtle));
                        }
                    });
                });
            });
    }

    // ------------------------------------------------------------- dialogs

    fn render_dialogs(&mut self, ctx: &egui::Context, pal: &Palette) {
        self.render_data_windows(ctx, pal);
        self.render_review_windows(ctx, pal);
        if let Some(action) = self.confirm {
            let mut choice: Option<bool> = None; // Some(true) save, Some(false) discard
            let mut cancel = false;
            let modal = egui::Modal::new(Id::unique("confirm_unsaved")).show(ctx, |ui| {
                ui.set_width(340.0);
                ui.heading("Unsaved changes");
                ui.add_space(4.0);
                ui.label(format!("Save changes to {} first?", self.state.file_label()));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let save = egui::Button::new(RichText::new("Save").color(pal.on_accent)).fill(pal.accent);
                    if ui.add(save).clicked() {
                        choice = Some(true);
                    }
                    if ui.button("Don't save").clicked() {
                        choice = Some(false);
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
            if modal.should_close() {
                cancel = true;
            }
            match choice {
                Some(true) => {
                    self.confirm = None;
                    if self.saveable_path() && self.state.save(None, ExportMode::Raw).is_ok() {
                        self.proceed(action, ctx);
                    } else {
                        // Carry on once the file is saved.
                        self.open_file_dialog_then(FileMode::SaveAs, Some(action));
                    }
                }
                Some(false) => {
                    self.confirm = None;
                    self.state.discard_recovery();
                    self.proceed(action, ctx);
                }
                None if cancel => self.confirm = None,
                None => {}
            }
        }

        self.render_file_windows(ctx, pal);
    }

    /// The system file window (while it is open) and the built-in browser.
    fn render_file_windows(&mut self, ctx: &egui::Context, pal: &Palette) {
        if let Some(p) = &self.picking {
            match p.picker.poll() {
                None => {
                    ctx.request_repaint_after(Duration::from_millis(100));
                    let mut cancel = false;
                    egui::Modal::new(Id::unique("file_window_wait")).show(ctx, |ui| {
                        ui.set_width(320.0);
                        ui.heading(p.mode.title());
                        ui.label("Choose a file in the window that opened.");
                        ui.add_space(8.0);
                        cancel = ui.button("Cancel").clicked();
                    });
                    if cancel {
                        p.picker.cancel();
                    }
                }
                Some(outcome) => {
                    let p = self.picking.take().expect("checked above");
                    match outcome {
                        Outcome::Chosen(path) => self.use_chosen_file(p.mode, path, p.then, ctx),
                        Outcome::Cancelled => {}
                        Outcome::Unavailable => self.file_dialog = Some(FileDialog::new(p.mode, p.dir, p.name, p.then, None)),
                        Outcome::Failed(e) => self.file_dialog = Some(FileDialog::new(p.mode, p.dir, p.name, p.then, Some(e))),
                    }
                }
            }
            return;
        }

        let Some(dialog) = self.file_dialog.as_mut() else {
            return;
        };
        let mode = dialog.mode;
        let (ok_label, hint) = match mode {
            FileMode::Open => ("Open", "xlsx, xlsm, xls, xlsb, ods, csv, tsv, txt or json"),
            FileMode::SaveAs => ("Save", "xlsx or ods keep every sheet · csv or tsv keep the current sheet · json keeps values"),
            FileMode::ExportValues => ("Export", "csv, tsv, xlsx, ods or json: results instead of formulas"),
        };
        let mut submit = false;
        let mut cancel = false;
        let mut go: Option<PathBuf> = None;
        let modal = egui::Modal::new(Id::unique("file_dialog")).show(ctx, |ui| {
            ui.set_width(480.0);
            ui.heading(mode.title());
            ui.add_space(4.0);
            // Where we are.
            ui.horizontal(|ui| {
                let parent = dialog.dir.parent().map(Path::to_path_buf);
                if ui.add_enabled(parent.is_some(), egui::Button::new("⬆")).on_hover_text("Up one folder").clicked() {
                    go = parent;
                }
                if ui.button("🏠").on_hover_text("Home folder").clicked() {
                    go = Some(home_dir());
                }
                ui.add(egui::Label::new(RichText::new(dialog.dir.display().to_string()).strong()).truncate());
            });
            egui::Frame::new().stroke(Stroke::new(1.0, pal.border)).fill(pal.cell_bg).inner_margin(4).show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(260.0).min_scrolled_height(260.0).auto_shrink([false, false]).show(ui, |ui| {
                    if dialog.entries.is_empty() {
                        ui.label(RichText::new("No folders or spreadsheet files here").color(pal.header_text));
                    }
                    for (name, is_dir) in &dialog.entries {
                        let selected = !is_dir && *name == dialog.name;
                        let label = format!("{} {}", if *is_dir { "📁" } else { "📄" }, name);
                        let resp = ui.add(egui::Button::selectable(selected, label).frame_when_inactive(false));
                        if *is_dir {
                            if resp.clicked() {
                                go = Some(dialog.dir.join(name));
                            }
                        } else if resp.double_clicked() {
                            dialog.name = name.clone();
                            submit = true;
                        } else if resp.clicked() {
                            dialog.name = name.clone();
                        }
                    }
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("File name");
                let resp = ui.add(egui::TextEdit::singleline(&mut dialog.name).desired_width(f32::INFINITY).hint_text(
                    if mode == FileMode::Open { "pick a file above" } else { "name.xlsx" },
                ));
                if dialog.focus && mode != FileMode::Open {
                    resp.request_focus();
                }
                dialog.focus = false;
                if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    submit = true;
                }
            });
            ui.label(RichText::new(hint).small().color(pal.header_text));
            if mode != FileMode::Open && dialog.dir.join(dialog.name.trim()).is_file() {
                ui.label(RichText::new("A file with this name is already here: saving replaces it").small().color(pal.error_text));
            }
            if let Some(err) = &dialog.error {
                ui.label(RichText::new(err).color(pal.error_text));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let ok = egui::Button::new(RichText::new(ok_label).color(pal.on_accent)).fill(pal.accent);
                if ui.add(ok).clicked() {
                    submit = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if modal.should_close() {
            cancel = true;
        }
        if let Some(dir) = go
            && let Err(e) = dialog.go_to(&dir)
        {
            dialog.error = Some(e);
        }
        if cancel {
            self.file_dialog = None;
            return;
        }
        if submit {
            let name = dialog.name.trim();
            let path = if Path::new(name).is_absolute() { PathBuf::from(name) } else { dialog.dir.join(name) };
            if name.is_empty() {
                dialog.error = Some(if mode == FileMode::Open { "Pick a file first".into() } else { "Type a file name".into() });
            } else if path.is_dir() {
                // A folder typed or picked: open it.
                if let Err(e) = dialog.go_to(&path) {
                    dialog.error = Some(e);
                }
                dialog.name.clear();
            } else if mode == FileMode::Open && !path.is_file() {
                dialog.error = Some(format!("There is no file '{}' here", name));
            } else {
                let then = dialog.then;
                self.file_dialog = None;
                self.use_chosen_file(mode, path, then, ctx);
            }
        }
    }
}

impl PotatoApp {
    /// Data tab windows, grid drop-downs and validation messages.
    fn render_review_windows(&mut self, ctx: &egui::Context, pal: &Palette) {
        if let Some(d) = self.review_dialog.as_mut()
            && d.show(&mut self.state, ctx, pal)
        {
            self.review_dialog = None;
            self.scroll_to_cursor = true;
        }
        if let Some(msg) = self.state.protection_alert.clone() {
            let mut close = false;
            egui::Modal::new(Id::unique("protection_alert")).show(ctx, |ui| {
                ui.set_width(340.0);
                ui.heading("🔒 Protected");
                ui.label(&msg);
                ui.add_space(8.0);
                if ui.add(egui::Button::new(RichText::new("OK").color(pal.on_accent)).fill(pal.accent)).clicked()
                    || ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Escape))
                {
                    close = true;
                }
            });
            if close {
                self.state.protection_alert = None;
            }
        }
    }

    fn render_data_windows(&mut self, ctx: &egui::Context, pal: &Palette) {
        if let Some(d) = self.data_dialog.as_mut()
            && d.show(&mut self.state, ctx, pal)
        {
            self.data_dialog = None;
            self.scroll_to_cursor = true;
        }
        if let Some(p) = self.filter_popup.as_mut()
            && p.show(&mut self.state, ctx, pal)
        {
            self.filter_popup = None;
        }
        if let Some(p) = self.list_popup.as_mut()
            && p.show(&mut self.state, ctx)
        {
            self.list_popup = None;
        }
        if let Some(p) = self.state.pending_entry.clone() {
            let mut answer = None;
            egui::Modal::new(Id::unique("validation_warning")).show(ctx, |ui| {
                ui.set_width(340.0);
                ui.heading(format!("⚠ {}", p.violation.title));
                ui.label(&p.violation.message);
                ui.add_space(4.0);
                ui.label("Continue?");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(RichText::new("Yes").color(pal.on_accent)).fill(pal.accent)).clicked() {
                        answer = Some(true);
                    }
                    if ui.button("No").clicked() {
                        answer = Some(false);
                    }
                    if ui.button("Cancel").clicked() {
                        answer = None;
                        self.state.pending_entry = None;
                        self.state.cancel_edit();
                    }
                });
            });
            if let Some(keep) = answer {
                self.state.confirm_pending(keep);
                if keep {
                    self.end_edit_focus(ctx);
                    self.state.move_cursor(self.state.settings.enter_step(false).0, self.state.settings.enter_step(false).1);
                } else {
                    self.focus_inline = self.edit_kind != EditKind::Bar;
                    self.focus_bar = self.edit_kind == EditKind::Bar;
                }
            }
        } else if let Some(v) = self.state.validation_alert.clone() {
            let stop = v.style == potatosheet::model::rules::ErrorStyle::Stop;
            let mut close = None;
            egui::Modal::new(Id::unique("validation_alert")).show(ctx, |ui| {
                ui.set_width(340.0);
                ui.heading(format!("{} {}", if stop { "⛔" } else { "ℹ" }, v.title));
                ui.label(&v.message);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if stop {
                        if ui.add(egui::Button::new(RichText::new("Retry").color(pal.on_accent)).fill(pal.accent)).clicked() {
                            close = Some(true);
                        }
                        if ui.button("Cancel").clicked() {
                            close = Some(false);
                        }
                    } else if ui.button("OK").clicked() {
                        close = Some(true);
                    }
                });
            });
            match close {
                Some(true) => {
                    self.state.validation_alert = None;
                    if self.state.editing {
                        self.focus_inline = self.edit_kind != EditKind::Bar;
                        self.focus_bar = self.edit_kind == EditKind::Bar;
                    }
                }
                Some(false) => {
                    self.state.validation_alert = None;
                    self.state.cancel_edit();
                    self.end_edit_focus(ctx);
                }
                None => {}
            }
        }
    }
}

impl eframe::App for PotatoApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        palette(self.state.settings.display.theme).toolbar_bg.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let theme = self.state.settings.display.theme;
        let pal = palette(theme);
        if self.applied_theme != Some(theme) {
            apply_visuals(theme, &ctx, &pal);
            self.applied_theme = Some(theme);
        }
        self.sync_ui_scale(&ctx);

        // Auto-save, and wake up in time for the next one even if idle.
        let now = Instant::now();
        self.state.autosave_tick(now);
        if let Some(left) = self.state.autosave_due_in(now) {
            ctx.request_repaint_after(left.max(Duration::from_secs(1)));
        }

        if ctx.input(|i| i.viewport().close_requested())
            && let Err(e) = self.state.save_settings()
        {
            eprintln!("Could not save settings: {}", e);
        }

        // Ask before closing with unsaved changes.
        if ctx.input(|i| i.viewport().close_requested()) && self.state.dirty && !self.allow_close {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.state.commit_edit();
            self.confirm = Some(Pending::Quit);
        }

        let title = format!(
            "{}{} — PotatoSheet",
            if self.state.dirty { "● " } else { "" },
            self.state.file_label()
        );
        if title != self.window_title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }

        if !self.modal_open() {
            self.handle_global_shortcuts(&ctx);
            self.handle_edit_keys(&ctx);
            self.handle_grid_keys(&ctx);
        }

        egui::Panel::top("top_chrome").frame(egui::Frame::new().fill(pal.toolbar_bg)).show(ui, |ui| {
            self.render_title_bar(ui, &pal);
            self.render_ribbon(ui, &pal);
            self.render_formula_bar(ui, &pal);
        });
        egui::Panel::bottom("bottom_chrome").frame(egui::Frame::new().fill(pal.tab_bar_bg)).show(ui, |ui| {
            self.render_sheet_tabs(ui, &pal);
            self.render_status_bar(ui, &pal);
        });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.cell_bg))
            .show(ui, |ui| {
                self.render_grid(ui, &pal);
            });

        self.render_dialogs(&ctx, &pal);
        if let Some(dialog) = self.settings_dialog.as_mut()
            && settings_dialog::show(dialog, &mut self.state, &ctx, &pal)
        {
            self.settings_dialog = None;
        }
    }
}

impl PotatoApp {
    /// Keep egui's zoom and the "size of everything" setting in step, both
    /// ways: a settings change zooms, and Ctrl +/− zooming is remembered.
    fn sync_ui_scale(&mut self, ctx: &egui::Context) {
        let wanted = self.state.settings.display.ui_scale;
        if self.applied_scale != Some(wanted) {
            ctx.set_zoom_factor(wanted);
            self.applied_scale = Some(wanted);
            return;
        }
        let actual = ctx.zoom_factor();
        if (actual - wanted).abs() > 0.001 {
            self.update_settings(|s| s.display.ui_scale = actual);
            let clamped = self.state.settings.display.ui_scale;
            if (clamped - actual).abs() > 0.001 {
                ctx.set_zoom_factor(clamped);
            }
            self.applied_scale = Some(clamped);
        }
    }
}

fn main() -> eframe::Result<()> {
    let file = std::env::args().nth(1).map(PathBuf::from);
    let state = AppState::startup(file.as_deref());

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("PotatoSheet")
        .with_inner_size([1180.0, 760.0])
        .with_min_inner_size([640.0, 400.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(LOGO_PNG_BYTES) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native("PotatoSheet", options, Box::new(|_cc| Ok(Box::new(PotatoApp::new(state)))))
}

/// A `TextEdit` layouter that shows right-to-left text (Arabic, Hebrew) in
/// reading order; egui on its own lays the words out left to right.
fn bidi_layouter(font: FontId) -> impl FnMut(&egui::Ui, &dyn egui::TextBuffer, f32) -> std::sync::Arc<egui::Galley> {
    move |ui, buf, _wrap_width| {
        let color = ui.visuals().override_text_color.unwrap_or_else(|| ui.visuals().widgets.inactive.text_color());
        let mut job = egui::text::LayoutJob::simple_singleline(bidi::visual(buf.as_str()).into_owned(), font.clone(), color);
        job.keep_trailing_whitespace = true;
        ui.fonts_mut(|f| f.layout_job(job))
    }
}
