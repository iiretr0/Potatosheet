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
#[path = "gui/icons.rs"]
mod icons;
#[path = "gui/commands.rs"]
mod commands;
#[path = "gui/ribbon.rs"]
mod ribbon;
#[path = "gui/titlebar.rs"]
mod titlebar;
#[path = "gui/backstage.rs"]
mod backstage;
#[path = "gui/extra_dialogs.rs"]
mod extra_dialogs;
#[path = "gui/recent.rs"]
mod recent;
#[path = "gui/templates.rs"]
mod templates;
#[path = "gui/grid.rs"]
mod grid;
#[path = "gui/custom.rs"]
mod custom;
#[path = "gui/charts.rs"]
mod charts;
#[path = "gui/script_dialog.rs"]
mod script_dialog;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, CornerRadius, CursorIcon, Event, FontId, Id, Key, Layout, Modifiers, Pos2,
    Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, UiBuilder, Vec2, ViewportCommand, Visuals,
};
use eframe::egui::text::{CCursor, CCursorRange};
use potatosheet::bidi;
use potatosheet::app::{AppState, CellKind, CellView, MAX_COL, MAX_ROW, TAB_COLORS, col_label};
use potatosheet::formula::ast::Bounds;
use potatosheet::io::{ExportMode, FileFormat};
use potatosheet::settings::{GridFont, Theme};
use settings_dialog::SettingsDialog;
use data_dialogs::{DataDialog, FilterPopup, ListPopup};
use native_dialog::{Outcome, Picker, PICTURES, SPREADSHEETS};
use review_dialogs::{NoteDialog, ReviewDialog};
use potatosheet::audit::diff::Change;
use backstage::{BackPage, BookStats};
use commands::{keys_text, Cmd, ZOOM_RANGE};
use extra_dialogs::Extra;
use icons::{Icon, Ink};
use recent::Recent;
use ribbon::RibbonTab;
use titlebar::{Search, TITLE_H};

const LOGO_PNG_BYTES: &[u8] = include_bytes!("../../assets/potatosheet.png");

const HEADER_HEIGHT: f32 = 22.0;
const RESIZE_GRAB: f32 = 4.0;

// ------------------------------------------------------------------ theme

/// The app's colours. Light and Dark follow Excel's green; Warm keeps the
/// potato logo's golden orange.
struct Palette {
    chrome_bg: Color32,
    chrome_text: Color32,
    chrome_subtle: Color32,
    toolbar_bg: Color32,
    border: Color32,
    button_bg: Color32,
    button_hover: Color32,
    button_pressed: Color32,
    accent: Color32,
    accent_strong: Color32,
    on_accent: Color32,
    /// Title bar, File menu and the File tab.
    brand: Color32,
    brand_strong: Color32,
    on_brand: Color32,
    on_brand_subtle: Color32,
    ribbon_bg: Color32,
    tab_text_active: Color32,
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
    tab_active_bg: Color32,
    table_header: Color32,
    table_header_text: Color32,
    table_band: Color32,
    icon_fg: Color32,
    icon_paper: Color32,
    icon_green: Color32,
    icon_blue: Color32,
    icon_red: Color32,
    icon_amber: Color32,
}

fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn palette(theme: Theme) -> Palette {
    match theme {
        Theme::Light => Palette {
            chrome_bg: rgb(243, 243, 243),
            chrome_text: rgb(36, 36, 36),
            chrome_subtle: rgb(96, 96, 96),
            toolbar_bg: rgb(243, 243, 243),
            border: rgb(218, 218, 218),
            button_bg: Color32::WHITE,
            button_hover: rgb(234, 234, 234),
            button_pressed: rgb(214, 214, 214),
            accent: rgb(16, 124, 65),
            accent_strong: rgb(12, 100, 52),
            on_accent: Color32::WHITE,
            brand: rgb(33, 115, 70),
            brand_strong: rgb(24, 92, 55),
            on_brand: Color32::WHITE,
            on_brand_subtle: rgb(206, 232, 215),
            ribbon_bg: Color32::WHITE,
            tab_text_active: rgb(16, 124, 65),
            header_bg: rgb(245, 245, 245),
            header_active_bg: rgb(222, 222, 222),
            header_text: rgb(80, 80, 80),
            header_active_text: rgb(16, 124, 65),
            cell_bg: Color32::WHITE,
            cell_text: rgb(20, 20, 20),
            grid_line: rgb(226, 226, 226),
            selection_fill: Color32::from_rgba_unmultiplied(16, 124, 65, 26),
            error_text: rgb(200, 40, 40),
            tab_bar_bg: rgb(243, 243, 243),
            tab_active_bg: Color32::WHITE,
            table_header: rgb(33, 115, 70),
            table_header_text: Color32::WHITE,
            table_band: rgb(226, 239, 218),
            icon_fg: rgb(66, 66, 66),
            icon_paper: Color32::WHITE,
            icon_green: rgb(33, 135, 80),
            icon_blue: rgb(30, 110, 200),
            icon_red: rgb(205, 50, 50),
            icon_amber: rgb(232, 165, 40),
        },
        Theme::Dark => Palette {
            chrome_bg: rgb(32, 32, 32),
            chrome_text: rgb(232, 232, 232),
            chrome_subtle: rgb(160, 160, 160),
            toolbar_bg: rgb(32, 32, 32),
            border: rgb(62, 62, 62),
            button_bg: rgb(48, 48, 48),
            button_hover: rgb(58, 58, 58),
            button_pressed: rgb(72, 72, 72),
            accent: rgb(76, 182, 117),
            accent_strong: rgb(120, 210, 150),
            on_accent: rgb(12, 12, 12),
            brand: rgb(22, 80, 48),
            brand_strong: rgb(16, 62, 37),
            on_brand: rgb(240, 240, 240),
            on_brand_subtle: rgb(170, 205, 182),
            ribbon_bg: rgb(43, 43, 43),
            tab_text_active: rgb(120, 210, 150),
            header_bg: rgb(38, 38, 38),
            header_active_bg: rgb(58, 58, 58),
            header_text: rgb(170, 170, 170),
            header_active_text: rgb(120, 210, 150),
            cell_bg: rgb(26, 26, 26),
            cell_text: rgb(232, 232, 232),
            grid_line: rgb(52, 52, 52),
            selection_fill: Color32::from_rgba_unmultiplied(76, 182, 117, 40),
            error_text: rgb(255, 110, 100),
            tab_bar_bg: rgb(32, 32, 32),
            tab_active_bg: rgb(26, 26, 26),
            table_header: rgb(30, 100, 62),
            table_header_text: rgb(240, 240, 240),
            table_band: rgb(34, 48, 39),
            icon_fg: rgb(214, 214, 214),
            icon_paper: rgb(52, 52, 52),
            icon_green: rgb(90, 195, 130),
            icon_blue: rgb(100, 165, 240),
            icon_red: rgb(240, 100, 95),
            icon_amber: rgb(240, 185, 70),
        },
        // Black on white with strong lines and a deep blue accent.
        Theme::HighContrast => Palette {
            chrome_bg: Color32::WHITE,
            chrome_text: Color32::BLACK,
            chrome_subtle: rgb(40, 40, 40),
            toolbar_bg: Color32::WHITE,
            border: Color32::BLACK,
            button_bg: Color32::WHITE,
            button_hover: rgb(255, 230, 0),
            button_pressed: rgb(255, 200, 0),
            accent: rgb(0, 60, 200),
            accent_strong: rgb(0, 40, 150),
            on_accent: Color32::WHITE,
            brand: Color32::BLACK,
            brand_strong: rgb(50, 50, 50),
            on_brand: Color32::WHITE,
            on_brand_subtle: rgb(255, 221, 0),
            ribbon_bg: Color32::WHITE,
            tab_text_active: rgb(0, 40, 150),
            header_bg: rgb(228, 228, 228),
            header_active_bg: rgb(0, 60, 200),
            header_text: Color32::BLACK,
            header_active_text: Color32::WHITE,
            cell_bg: Color32::WHITE,
            cell_text: Color32::BLACK,
            grid_line: rgb(110, 110, 110),
            selection_fill: Color32::from_rgba_unmultiplied(0, 60, 200, 50),
            error_text: rgb(180, 0, 0),
            tab_bar_bg: rgb(228, 228, 228),
            tab_active_bg: Color32::WHITE,
            table_header: Color32::BLACK,
            table_header_text: Color32::WHITE,
            table_band: rgb(225, 225, 225),
            icon_fg: Color32::BLACK,
            icon_paper: Color32::WHITE,
            icon_green: rgb(0, 110, 40),
            icon_blue: rgb(0, 60, 200),
            icon_red: rgb(180, 0, 0),
            icon_amber: rgb(190, 120, 0),
        },
        // Soft cream and sepia with little blue light, and the potato's gold.
        Theme::Warm => Palette {
            chrome_bg: rgb(244, 236, 220),
            chrome_text: rgb(58, 50, 42),
            chrome_subtle: rgb(128, 116, 100),
            toolbar_bg: rgb(244, 236, 220),
            border: rgb(222, 208, 184),
            button_bg: rgb(252, 247, 236),
            button_hover: rgb(236, 224, 200),
            button_pressed: rgb(226, 210, 180),
            accent: rgb(206, 120, 40),
            accent_strong: rgb(170, 92, 22),
            on_accent: Color32::WHITE,
            brand: rgb(150, 86, 32),
            brand_strong: rgb(122, 68, 24),
            on_brand: rgb(255, 248, 236),
            on_brand_subtle: rgb(240, 212, 170),
            ribbon_bg: rgb(252, 247, 236),
            tab_text_active: rgb(170, 92, 22),
            header_bg: rgb(240, 231, 212),
            header_active_bg: rgb(232, 214, 182),
            header_text: rgb(110, 98, 84),
            header_active_text: rgb(150, 80, 20),
            cell_bg: rgb(252, 247, 236),
            cell_text: rgb(58, 50, 42),
            grid_line: rgb(232, 222, 202),
            selection_fill: Color32::from_rgba_unmultiplied(206, 120, 40, 36),
            error_text: rgb(180, 50, 30),
            tab_bar_bg: rgb(244, 236, 220),
            tab_active_bg: rgb(252, 247, 236),
            table_header: rgb(170, 100, 40),
            table_header_text: rgb(255, 250, 240),
            table_band: rgb(245, 230, 205),
            icon_fg: rgb(84, 72, 60),
            icon_paper: rgb(255, 251, 243),
            icon_green: rgb(70, 130, 60),
            icon_blue: rgb(60, 100, 170),
            icon_red: rgb(190, 60, 40),
            icon_amber: rgb(214, 150, 40),
        },
    }
}

/// Colours for drawing icons with this palette.
fn ink(pal: &Palette) -> Ink {
    Ink { fg: pal.icon_fg, paper: pal.icon_paper, green: pal.icon_green, blue: pal.icon_blue, red: pal.icon_red, amber: pal.icon_amber }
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

/// Sheet, workbook generation and the invalid cells found then.
type InvalidCache = (String, u64, Vec<(u32, u32)>);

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
    /// Dragging a column's right border: its width at 100% when the drag
    /// started, and where the pointer was.
    ColSize { col: u32, start: f32, from: f32 },
    /// Dragging a row's bottom border.
    RowSize { row: u32, start: f32, from: f32 },
    /// Dragging the fill handle at the selection's corner.
    Fill { source: Bounds },
    /// Moving a picture, or resizing it from its corner handle.
    Picture { index: usize, from: Pos2, resize: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileMode {
    Open,
    SaveAs,
    ExportValues,
    /// Put a picture on the sheet.
    Picture,
}

impl FileMode {
    fn title(self) -> &'static str {
        match self {
            FileMode::Open => "Open",
            FileMode::SaveAs => "Save As",
            FileMode::ExportValues => "Export Values",
            FileMode::Picture => "Insert Picture",
        }
    }

    /// Does it read a file (rather than write one)?
    fn opens(self) -> bool {
        matches!(self, FileMode::Open | FileMode::Picture)
    }

    fn filter(self) -> native_dialog::Filter {
        if self == FileMode::Picture { PICTURES } else { SPREADSHEETS }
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
                let usable = is_dir || has_extension(Path::new(&name), self.mode.filter().1);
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

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| extensions.contains(&e.to_ascii_lowercase().as_str()))
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Something the user asked for that would throw away unsaved changes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pending {
    New,
    Open,
    /// Open this file (from the recent list).
    OpenPath(PathBuf),
    /// A new workbook from `templates::TEMPLATES[i]`.
    Template(usize),
    Quit,
}

struct Rename {
    sheet: String,
    text: String,
    focus: bool,
}

struct PotatoApp {
    state: AppState,
    /// The theme, colours and animation setting the style was made from.
    applied_look: Option<custom::LookKey>,
    /// The user's own shortcuts from the settings file.
    shortcuts: Vec<custom::Shortcut>,
    applied_scale: Option<f32>,
    settings_dialog: Option<SettingsDialog>,
    logo: Option<TextureHandle>,
    ribbon_tab: RibbonTab,
    default_col_width: f32,
    row_height: f32,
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
    frame: titlebar::Frame,
    /// The File view, when open.
    backstage: Option<BackPage>,
    book_stats: Option<BookStats>,
    recent: Recent,
    search: Search,
    extra: Option<Extra>,
    /// Grid zoom (1.0 = 100%).
    zoom: f32,
    show_formulas: bool,
    show_headings: bool,
    show_formula_bar: bool,
    formula_bar_tall: bool,
    ribbon_collapsed: bool,
    /// A sheet waiting for "Delete this sheet?" to be answered.
    confirm_delete: Option<String>,
    /// Size of the grid's cell area last frame (for Zoom to Selection).
    grid_size: Vec2,
    /// Where a fill-handle drag would fill to.
    fill_target: Option<Bounds>,
    /// The selected picture (an index into the sheet's pictures).
    picture_sel: Option<usize>,
    /// A picture being moved or resized, as it would be.
    picture_preview: Option<(usize, potatosheet::model::Picture)>,
    /// The right-click menu is for the picture, not the cells.
    picture_menu: bool,
    /// What each chart on screen plots, by the address of its spec, with
    /// the workbook generation it was read at.
    chart_cache: HashMap<usize, (u64, std::rc::Rc<Vec<potatosheet::model::chart::SeriesData>>)>,
    /// Decoded pictures, by the address of their bytes (kept alive here).
    textures: HashMap<usize, (std::sync::Arc<[u8]>, Option<TextureHandle>)>,
    /// A column or row being resized, as it would be.
    size_preview: Option<grid::Resize>,
    /// Format Painter: the style to paint onto the next selection.
    format_painter: Option<u32>,
    /// The colours the Font Color and Fill Color buttons apply.
    font_color_pick: [u8; 3],
    fill_pick: [u8; 3],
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
            applied_look: None,
            shortcuts: Vec::new(),
            applied_scale: None,
            settings_dialog: None,
            logo: None,
            ribbon_tab: RibbonTab::Home,
            default_col_width: grid::DEFAULT_COL_WIDTH,
            row_height: grid::DEFAULT_ROW_HEIGHT,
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
            frame: titlebar::Frame::pick(),
            backstage: None,
            book_stats: None,
            recent: Recent::default(),
            search: Search::default(),
            extra: None,
            zoom: 1.0,
            show_formulas: false,
            show_headings: true,
            show_formula_bar: true,
            formula_bar_tall: false,
            ribbon_collapsed: false,
            confirm_delete: None,
            grid_size: Vec2::ZERO,
            fill_target: None,
            picture_sel: None,
            picture_preview: None,
            picture_menu: false,
            textures: HashMap::new(),
            chart_cache: HashMap::new(),
            size_preview: None,
            format_painter: None,
            font_color_pick: [255, 0, 0],
            fill_pick: [255, 255, 0],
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
            || self.extra.as_ref().is_some_and(Extra::is_modal)
            || self.confirm_delete.is_some()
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
        let size = d.grid_font_size * self.zoom;
        match d.grid_font {
            GridFont::Proportional => FontId::proportional(size),
            GridFont::Monospace => FontId::monospace(size),
        }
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
                self.picture_sel = None;
            }
            Pending::Open => self.open_file_dialog(FileMode::Open),
            Pending::OpenPath(path) => self.use_chosen_file(FileMode::Open, path, None, ctx),
            Pending::Template(i) => {
                if let Some(t) = templates::TEMPLATES.get(i) {
                    match t.apply(&mut self.state) {
                        Ok(()) => {
                            self.picture_sel = None;
                            self.extra_rows = 0;
                            self.extra_cols = 0;
                            self.scroll_to_cursor = true;
                            self.widen_to_fit(ctx);
                        }
                        Err(e) => self.state.status_message = e,
                    }
                }
            }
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
            (FileMode::Open | FileMode::Picture, _) => String::new(),
            (FileMode::ExportValues, Some(stem)) => format!("{}-values.csv", stem),
            (FileMode::ExportValues, None) => "untitled-values.csv".to_string(),
            // A format that cannot keep the workbook is replaced by xlsx.
            (FileMode::SaveAs, Some(stem)) if self.saveable_path() => {
                current.as_deref().and_then(Path::file_name).map_or(stem, |n| n.to_string_lossy().into_owned())
            }
            (FileMode::SaveAs, Some(stem)) => format!("{}.xlsx", stem),
            (FileMode::SaveAs, None) => "untitled.xlsx".to_string(),
        };
        self.start_picker(mode, then, dir, name);
    }

    fn start_picker(&mut self, mode: FileMode, then: Option<Pending>, dir: PathBuf, name: String) {
        let kind = if mode.opens() { native_dialog::Kind::Open } else { native_dialog::Kind::Save };
        let picker = Picker::start(kind, mode.title(), &dir, &name, mode.filter());
        self.picking = Some(Picking { picker, mode, then, dir, name });
    }

    /// Save As / Export with the name's extension chosen (File › Save As).
    fn open_save_dialog_with(&mut self, mode: FileMode, ext: &str) {
        let current = self.state.file_path.clone();
        let dir = current
            .as_deref()
            .and_then(Path::parent)
            .filter(|d| !d.as_os_str().is_empty() && d.is_dir())
            .map(Path::to_path_buf)
            .unwrap_or_else(home_dir);
        let stem = current.as_deref().and_then(Path::file_stem).map_or("untitled".to_string(), |s| s.to_string_lossy().into_owned());
        let name = if mode == FileMode::ExportValues { format!("{}-values.{}", stem, ext) } else { format!("{}.{}", stem, ext) };
        self.start_picker(mode, None, dir, name);
    }

    /// Open or save `path`, chosen in a file window. A choice that does not
    /// work opens the built-in browser there, with the reason.
    fn use_chosen_file(&mut self, mode: FileMode, mut path: PathBuf, then: Option<Pending>, ctx: &egui::Context) {
        if !mode.opens() && path.extension().is_none() {
            path.set_extension(mode.default_extension());
        }
        let result = match mode {
            FileMode::Open => self.state.open_in_place(&path).map(|_| {
                self.extra_rows = 0;
                self.extra_cols = 0;
                self.picture_sel = None;
            }),
            FileMode::Picture => self.insert_picture_file(&path),
            FileMode::SaveAs => self.state.save(Some(path.clone()), ExportMode::Raw).map(|_| ()),
            FileMode::ExportValues => self.state.save(Some(path.clone()), ExportMode::Evaluated).map(|_| ()),
        };
        match result {
            Ok(()) => {
                self.file_dialog = None;
                if matches!(mode, FileMode::Open | FileMode::SaveAs) {
                    self.recent.add(&path);
                }
                if let Some(action) = then {
                    self.proceed(action, ctx);
                }
            }
            Err(e) => {
                let dir = path.parent().map(Path::to_path_buf).filter(|d| d.is_dir()).unwrap_or_else(home_dir);
                let name = if mode.opens() {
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
        } else {
            match self.state.save(None, ExportMode::Raw) {
                Ok(path) => self.recent.add(&path),
                Err(e) => self.state.status_message = e,
            }
        }
    }

    /// Can Ctrl+S write the open file without losing anything? (Otherwise
    /// it asks where to save.)
    fn saveable_path(&self) -> bool {
        let wb = &self.state.workbook;
        let single_sheet = wb.sheet_names().len() == 1;
        self.state.file_path.as_deref().and_then(FileFormat::from_path).is_some_and(|f| {
            let keeps_macros = !wb.has_macros() || (wb.macros_kept() && f == FileFormat::Xlsm);
            (f.keeps_workbook() || (f.is_delimited() && single_sheet)) && keeps_macros
        })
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

    // ------------------------------------------------------------- keyboard

    /// Keys that work everywhere (unless a dialog is open).
    fn handle_global_shortcuts(&mut self, ctx: &egui::Context) {
        let ctrl = Modifiers::CTRL;
        let cmd = Modifiers::COMMAND;
        let shift = Modifiers::SHIFT;
        let mut run: Vec<Cmd> = Vec::new();
        let mut search = false;
        let typing = self.state.editing || ctx.egui_wants_keyboard_input();
        let custom = self.shortcuts.clone();
        ctx.input_mut(|i| {
            // The user's own shortcuts first, so they win over built-in ones.
            for sc in custom.iter().filter(|sc| !typing || sc.works_while_typing()) {
                if take_key(i, sc.mods, sc.key) {
                    run.push(sc.cmd);
                    if sc.mods.alt {
                        // Alt+letter also types a character on macOS.
                        i.events.retain(|e| !matches!(e, Event::Text(_)));
                    }
                }
            }
            let bindings: [(Modifiers, Key, Cmd); 18] = [
                (cmd | shift, Key::S, Cmd::SaveAs),
                (cmd, Key::S, Cmd::Save),
                (cmd, Key::O, Cmd::Open),
                (cmd, Key::N, Cmd::New),
                (cmd, Key::Comma, Cmd::Options),
                (Modifiers::NONE, Key::F1, Cmd::Shortcuts),
                (ctrl, Key::F1, Cmd::ToggleRibbon),
                (cmd, Key::F, Cmd::Find),
                (ctrl, Key::H, Cmd::Replace),
                (cmd, Key::G, Cmd::GoTo),
                (Modifiers::NONE, Key::F5, Cmd::GoTo),
                (shift, Key::F3, Cmd::InsertFunction),
                (cmd, Key::F3, Cmd::NameManager),
                (shift, Key::F11, Cmd::InsertSheet),
                (Modifiers::ALT, Key::F1, Cmd::InsertChart),
                (ctrl, Key::Backtick, Cmd::ShowFormulas),
                (cmd, Key::T, Cmd::CreateTable),
                (cmd | shift, Key::L, Cmd::Filter),
            ];
            for (mods, key, c) in bindings {
                if take_key(i, mods, key) {
                    run.push(c);
                }
            }
            if take_key(i, Modifiers::ALT, Key::Q) {
                search = true;
                // Option+Q also types a character on macOS.
                i.events.retain(|e| !matches!(e, Event::Text(_)));
            }
        });
        if search {
            self.search.focus = true;
        }
        for c in run {
            if self.backstage.is_some() && !matches!(c, Cmd::Save | Cmd::SaveAs | Cmd::Open | Cmd::New | Cmd::Options) {
                continue;
            }
            self.run(c, ctx);
        }
    }

    /// Grid-only keys from Excel: fill, Flash Fill and AutoSum.
    fn handle_grid_shortcuts(&mut self, ctx: &egui::Context) {
        if self.state.editing || ctx.egui_wants_keyboard_input() {
            return;
        }
        let mut run: Vec<Cmd> = Vec::new();
        let picture = self.picture_sel.is_some();
        let painting = self.format_painter.is_some();
        let ((c0, r0), (c1, r1)) = self.state.selection();
        let whole_cols = r0 == 0 && r1 == MAX_ROW && !(c0 == 0 && c1 == MAX_COL);
        let (insert, delete) = if whole_cols { (Cmd::InsertCols, Cmd::DeleteCols) } else { (Cmd::InsertRows, Cmd::DeleteRows) };
        let mut cancel_painter = false;
        ctx.input_mut(|i| {
            // A selected picture takes Delete and Esc before the cells do.
            if picture {
                if take_key(i, Modifiers::NONE, Key::Delete) || take_key(i, Modifiers::NONE, Key::Backspace) {
                    run.push(Cmd::DeletePicture);
                }
                if take_key(i, Modifiers::NONE, Key::Escape) {
                    self.picture_sel = None;
                }
            }
            if painting && take_key(i, Modifiers::NONE, Key::Escape) {
                cancel_painter = true;
            }
            let cs = Modifiers::COMMAND | Modifiers::SHIFT;
            for (mods, key, c) in [
                (Modifiers::COMMAND, Key::D, Cmd::FillDown),
                (Modifiers::COMMAND, Key::R, Cmd::FillRight),
                (Modifiers::COMMAND, Key::E, Cmd::FlashFill),
                (Modifiers::COMMAND, Key::B, Cmd::Bold),
                (Modifiers::COMMAND, Key::I, Cmd::Italic),
                (Modifiers::COMMAND, Key::U, Cmd::Underline),
                (Modifiers::COMMAND, Key::Num5, Cmd::Strike),
                (Modifiers::COMMAND, Key::Num1, Cmd::FormatCells),
                (cs, Key::Num4, Cmd::Currency),
                (cs, Key::Num5, Cmd::Percent),
                (cs, Key::Num1, Cmd::Comma),
                (cs, Key::Equals, insert),
                (cs, Key::Plus, insert),
                (Modifiers::COMMAND, Key::Minus, delete),
            ] {
                if take_key(i, mods, key) {
                    run.push(c);
                }
            }
            if take_key(i, Modifiers::ALT, Key::Equals) {
                run.push(Cmd::AutoSum);
                // Option+= also types a character on macOS.
                i.events.retain(|e| !matches!(e, Event::Text(_)));
            }
        });
        if cancel_painter {
            self.format_painter = None;
            self.state.status_message.clear();
        }
        for c in run {
            self.run(c, ctx);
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
                if take_key(i, mods, key) {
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
                if take_key(i, mods, key) {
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

    fn load_logo(&mut self, ctx: &egui::Context) {
        if self.logo.is_none()
            && let Ok(icon) = eframe::icon_data::from_png_bytes(LOGO_PNG_BYTES)
        {
            let image = ColorImage::from_rgba_unmultiplied([icon.width as usize, icon.height as usize], &icon.rgba);
            self.logo = Some(ctx.load_texture("potatosheet_logo", image, TextureOptions::LINEAR));
        }
    }

    fn render_formula_bar(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let ctx = ui.ctx().clone();
        egui::Frame::new()
            .fill(pal.chrome_bg)
            .inner_margin(egui::Margin { left: 8, right: 8, top: 0, bottom: 6 })
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let row_h = 26.0;
                    // ---- name box: shows the selection; type a reference to jump.
                    let (nb_rect, _) = ui.allocate_exact_size(Vec2::new(124.0, row_h), Sense::hover());
                    ui.painter().rect_filled(nb_rect, CornerRadius::same(4), pal.cell_bg);
                    ui.painter().rect_stroke(nb_rect, CornerRadius::same(4), Stroke::new(1.0, pal.border), StrokeKind::Inside);
                    let focused = ui.ctx().memory(|m| m.has_focus(name_box_id()));
                    if !focused {
                        self.name_box = self.state.selection_ref();
                    }
                    let text_rect = Rect::from_min_max(nb_rect.min + Vec2::new(6.0, 3.0), Pos2::new(nb_rect.right() - 22.0, nb_rect.bottom() - 3.0));
                    // A child UI, so the row's layout carries on after the whole box.
                    let mut nb_ui = ui.new_child(UiBuilder::new().max_rect(text_rect));
                    let nb = nb_ui.add_sized(
                        text_rect.size(),
                        egui::TextEdit::singleline(&mut self.name_box)
                            .id(name_box_id())
                            .frame(egui::Frame::NONE)
                            .font(FontId::proportional(13.0))
                            .align(Align2::LEFT_CENTER),
                    );
                    let nb = nb.on_hover_text("Name Box: type a cell (B12), a range (A1:C5) or a name, then Enter. A new name names the selection");
                    if nb.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        let target = self.name_box.clone();
                        match self.state.name_box_submit(&target) {
                            Ok(()) => self.scroll_to_cursor = true,
                            Err(e) => self.state.status_message = e,
                        }
                    }
                    let drop = Rect::from_min_max(Pos2::new(nb_rect.right() - 20.0, nb_rect.top() + 1.0), nb_rect.max - Vec2::new(1.0, 1.0));
                    let drop_resp = ui.interact(drop, Id::unique("name_box_drop"), Sense::click());
                    if drop_resp.hovered() {
                        ui.painter().rect_filled(drop, CornerRadius::same(3), pal.button_hover);
                    }
                    icons::paint(ui.painter(), Rect::from_center_size(drop.center(), Vec2::splat(10.0)), Icon::ChevronDown, ink(pal));
                    let drop_resp = drop_resp.on_hover_text("Defined names and tables");
                    egui::Popup::menu(&drop_resp).show(|ui| {
                        let names = self.state.workbook.names();
                        let tables = self.state.workbook.tables();
                        if names.is_empty() && tables.is_empty() {
                            ribbon::menu_row(ui, pal, Icon::Blank, "No names or tables yet", "", false, None);
                        }
                        for n in names {
                            if ribbon::menu_row(ui, pal, Icon::Names, &n.name, "", true, None).on_hover_text(format!("={}", n.refers_to)).clicked() {
                                ui.close();
                                if self.state.commit_edit() && self.state.goto(&n.name).is_ok() {
                                    self.scroll_to_cursor = true;
                                }
                            }
                        }
                        for t in tables {
                            if ribbon::menu_row(ui, pal, Icon::Table, &t.name, "", true, None).clicked() {
                                ui.close();
                                if self.state.commit_edit() && self.state.goto(&t.name).is_ok() {
                                    self.scroll_to_cursor = true;
                                }
                            }
                        }
                    });

                    // ---- three dots, then cancel / enter / insert function
                    let (dots, _) = ui.allocate_exact_size(Vec2::new(10.0, row_h), Sense::hover());
                    for k in -1..=1 {
                        ui.painter().circle_filled(dots.center() + Vec2::new(0.0, k as f32 * 4.0), 1.1, pal.chrome_subtle);
                    }
                    let editing = self.state.editing;
                    let small = |ui: &mut egui::Ui, icon: Icon, enabled: bool, tip: &str| -> bool {
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(24.0, row_h), if enabled { Sense::click() } else { Sense::hover() });
                        if enabled && resp.hovered() {
                            ui.painter().rect_filled(rect, CornerRadius::same(4), pal.button_hover);
                        }
                        let k = if enabled { ink(pal) } else { ink(pal).faded(0.35) };
                        icons::paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(14.0)), icon, k);
                        resp.on_hover_text(tip).clicked()
                    };
                    if small(ui, Icon::Cross, editing, "Cancel (Esc)") {
                        self.state.cancel_edit();
                        self.end_edit_focus(&ctx);
                    }
                    if small(ui, Icon::Check, editing, "Enter") {
                        self.state.commit_edit();
                        self.end_edit_focus(&ctx);
                    }
                    let fx = format!("Insert Function ({})", keys_text("Shift+F3"));
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(28.0, row_h), Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(rect, CornerRadius::same(4), pal.button_hover);
                    }
                    let fx_font = egui::FontId::new(15.0, egui::FontFamily::Proportional);
                    ui.painter().text(rect.center(), Align2::CENTER_CENTER, "fx", fx_font.clone(), pal.chrome_text);
                    ui.painter().text(rect.center() + Vec2::new(0.4, 0.0), Align2::CENTER_CENTER, "fx", fx_font, pal.chrome_text);
                    if resp.on_hover_text(fx).clicked() {
                        self.run(Cmd::InsertFunction, &ctx);
                    }

                    // ---- the formula box
                    let tall = self.formula_bar_tall;
                    let h = if tall { 84.0 } else { row_h };
                    let (box_rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
                    ui.painter().rect_filled(box_rect, CornerRadius::same(4), pal.cell_bg);
                    let bar_focused = ui.ctx().memory(|m| m.has_focus(bar_id()));
                    let stroke = if bar_focused { Stroke::new(1.5, pal.accent) } else { Stroke::new(1.0, pal.border) };
                    ui.painter().rect_stroke(box_rect, CornerRadius::same(4), stroke, StrokeKind::Inside);
                    let expand = Rect::from_min_size(Pos2::new(box_rect.right() - 24.0, box_rect.top() + 1.0), Vec2::new(23.0, row_h - 2.0));
                    let expand_resp = ui.interact(expand, Id::unique("formula_bar_expand"), Sense::click());
                    if expand_resp.hovered() {
                        ui.painter().rect_filled(expand, CornerRadius::same(3), pal.button_hover);
                    }
                    icons::paint(ui.painter(), Rect::from_center_size(expand.center(), Vec2::splat(11.0)), if tall { Icon::Collapse } else { Icon::ChevronDown }, ink(pal));
                    if expand_resp.on_hover_text(if tall { "Collapse the formula bar" } else { "Expand the formula bar" }).clicked() {
                        self.formula_bar_tall = !tall;
                    }

                    if !self.state.editing {
                        let (c, r) = self.state.cursor();
                        self.state.edit_buffer = self.state.raw_cell_text(c, r);
                    }
                    let font = FontId::monospace(13.0);
                    let mut layouter = bidi_layouter(font.clone());
                    let rtl = bidi::has_rtl(&self.state.edit_buffer);
                    let text_rect = Rect::from_min_max(box_rect.min + Vec2::new(8.0, 4.0), Pos2::new(expand.left() - 4.0, box_rect.bottom() - 4.0));
                    let edit = if tall {
                        egui::TextEdit::multiline(&mut self.state.edit_buffer).desired_rows(4)
                    } else {
                        egui::TextEdit::singleline(&mut self.state.edit_buffer)
                    };
                    let mut edit = edit
                        .id(bar_id())
                        .desired_width(text_rect.width())
                        .frame(egui::Frame::NONE)
                        .font(font)
                        .hint_text("Type a value, or = to start a formula, e.g. =SUM(A1:A9)");
                    if rtl && !tall {
                        edit = edit.layouter(&mut layouter);
                    }
                    let mut child = ui.new_child(UiBuilder::new().max_rect(text_rect));
                    let mut out = edit.show(&mut child);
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
                        // Editing in the bar starts an edit of the active cell.
                        let text = self.state.edit_buffer.clone();
                        self.state.start_edit_with(&text);
                        if self.state.editing {
                            self.edit_kind = EditKind::Bar;
                        } else {
                            ui.ctx().memory_mut(|m| m.surrender_focus(bar_id()));
                        }
                    }
                });
            });
    }

    // ------------------------------------------------------- tabs + status

    fn render_sheet_tabs(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let ctx = ui.ctx().clone();
        egui::Frame::new()
            .fill(pal.tab_bar_bg)
            .stroke(Stroke::new(1.0, pal.border))
            .inner_margin(egui::Margin { left: 6, right: 8, top: 0, bottom: 0 })
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let tab_h = 30.0;
                    // Previous / next sheet.
                    for (icon, step, tip) in [(Icon::ChevronLeft, -1, "Previous sheet"), (Icon::ChevronRight, 1, "Next sheet")] {
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(24.0, tab_h), Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(rect.shrink2(Vec2::new(0.0, 4.0)), CornerRadius::same(4), pal.button_hover);
                        }
                        icons::paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(12.0)), icon, ink(pal));
                        if resp.on_hover_text(tip).clicked() && self.state.commit_edit() {
                            self.state.cycle_sheet(step);
                        }
                    }
                    ui.add_space(6.0);

                    let names = self.state.workbook.visible_sheet_names();
                    let can_delete = names.len() > 1;
                    let hidden = self.state.hidden_sheets();
                    let last = names.len().saturating_sub(1);
                    let room = (ui.available_width() - 40.0).max(80.0);
                    let mut drawn: Vec<(String, Rect, bool)> = Vec::new();
                    egui::ScrollArea::horizontal()
                        .id_salt("sheet_tabs")
                        .max_width(room)
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                for (index, name) in names.iter().enumerate() {
                                    let active = *name == self.state.sheet_name;
                                    if let Some(rename) = self.rename.as_mut().filter(|r| r.sheet == *name) {
                                        let resp = ui.add_sized(
                                            Vec2::new(120.0, tab_h - 6.0),
                                            egui::TextEdit::singleline(&mut rename.text),
                                        );
                                        if rename.focus {
                                            resp.request_focus();
                                            rename.focus = false;
                                        }
                                        if resp.lost_focus() {
                                            let cancelled = ui.input(|i| i.key_pressed(Key::Escape));
                                            let r = self.rename.take().expect("rename in progress");
                                            if !cancelled
                                                && let Err(e) = self.state.rename_sheet(&r.sheet, &r.text)
                                            {
                                                self.state.status_message = e;
                                            }
                                        }
                                        continue;
                                    }
                                    let shown = bidi::visual(name).into_owned();
                                    let font = FontId::proportional(13.0);
                                    let tw = ui.painter().layout_no_wrap(shown.clone(), font.clone(), pal.chrome_text).size().x;
                                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(tw + 30.0, tab_h), Sense::click_and_drag());
                                    let p = ui.painter();
                                    let color = self.state.workbook.get_sheet(name).and_then(|s| s.tab_color()).map(|[r, g, b]| Color32::from_rgb(r, g, b));
                                    if active {
                                        let body = Rect::from_min_max(rect.min, Pos2::new(rect.max.x, rect.max.y - 1.0));
                                        p.rect_filled(body, CornerRadius { nw: 0, ne: 0, sw: 4, se: 4 }, pal.tab_active_bg);
                                        p.line_segment([body.left_top(), body.left_bottom()], Stroke::new(1.0, pal.border));
                                        p.line_segment([body.right_top(), body.right_bottom()], Stroke::new(1.0, pal.border));
                                        let bar = Rect::from_center_size(Pos2::new(rect.center().x, rect.bottom() - 5.0), Vec2::new(tw + 4.0, 3.0));
                                        p.rect_filled(bar, CornerRadius::same(2), color.unwrap_or(pal.accent));
                                        p.text(rect.center() - Vec2::new(0.0, 1.0), Align2::CENTER_CENTER, &shown, font.clone(), pal.tab_text_active);
                                        p.text(rect.center() + Vec2::new(0.4, -1.0), Align2::CENTER_CENTER, &shown, font, pal.tab_text_active);
                                    } else {
                                        if resp.hovered() {
                                            p.rect_filled(rect.shrink2(Vec2::new(1.0, 3.0)), CornerRadius::same(4), pal.button_hover);
                                        }
                                        if let Some(c) = color {
                                            let bar = Rect::from_min_max(Pos2::new(rect.left() + 4.0, rect.bottom() - 4.0), Pos2::new(rect.right() - 4.0, rect.bottom() - 1.0));
                                            p.rect_filled(bar, CornerRadius::same(1), c);
                                        }
                                        p.text(rect.center() - Vec2::new(0.0, 1.0), Align2::CENTER_CENTER, &shown, font, pal.chrome_text);
                                        let next_active = names.get(index + 1).is_some_and(|n| *n == self.state.sheet_name);
                                        if index < last && !next_active {
                                            p.line_segment(
                                                [Pos2::new(rect.right(), rect.top() + 8.0), Pos2::new(rect.right(), rect.bottom() - 8.0)],
                                                Stroke::new(1.0, pal.border),
                                            );
                                        }
                                    }
                                    let resp = resp.on_hover_text("Click to open · double-click to rename · drag to move · right-click for more");
                                    drawn.push((name.clone(), rect, resp.dragged()));
                                    if resp.double_clicked() {
                                        self.state.commit_edit();
                                        self.rename = Some(Rename { sheet: name.clone(), text: name.clone(), focus: true });
                                    } else if (resp.clicked() || resp.drag_started()) && !active && self.state.commit_edit() {
                                        let _ = self.state.switch_sheet(name);
                                    }
                                    resp.context_menu(|ui| {
                                        if ribbon::menu_row(ui, pal, Icon::Sheet, "Insert Sheet", "", true, None).clicked() {
                                            ui.close();
                                            self.run(Cmd::InsertSheet, &ctx);
                                        }
                                        if ribbon::menu_row(ui, pal, Icon::Delete, "Delete", "", can_delete, None).clicked() {
                                            ui.close();
                                            self.state.commit_edit();
                                            self.confirm_delete = Some(name.clone());
                                        }
                                        if ribbon::menu_row(ui, pal, Icon::Rename, "Rename", "", true, None).clicked() {
                                            ui.close();
                                            self.state.commit_edit();
                                            self.rename = Some(Rename { sheet: name.clone(), text: name.clone(), focus: true });
                                        }
                                        if ribbon::menu_row(ui, pal, Icon::SheetDuplicate, "Duplicate", "", true, None).clicked() {
                                            ui.close();
                                            self.state.commit_edit();
                                            if let Err(e) = self.state.duplicate_sheet(name, None) {
                                                self.state.status_message = e;
                                            }
                                        }
                                        if ribbon::menu_row(ui, pal, Icon::ChevronLeft, "Move Left", "", index > 0, None).clicked() {
                                            ui.close();
                                            let _ = self.state.move_sheet_by(name, -1);
                                        }
                                        if ribbon::menu_row(ui, pal, Icon::ChevronRight, "Move Right", "", index < last, None).clicked() {
                                            ui.close();
                                            let _ = self.state.move_sheet_by(name, 1);
                                        }
                                        ui.menu_button("      Tab Color", |ui| {
                                            ui.horizontal_wrapped(|ui| {
                                                ui.set_max_width(200.0);
                                                for (label, [r, g, b]) in TAB_COLORS {
                                                    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                                                    ui.painter().rect_filled(rect.shrink(2.0), CornerRadius::same(3), Color32::from_rgb(r, g, b));
                                                    if resp.hovered() {
                                                        ui.painter().rect_stroke(rect, CornerRadius::same(3), Stroke::new(1.5, pal.chrome_text), StrokeKind::Inside);
                                                    }
                                                    if resp.on_hover_text(label).clicked() {
                                                        let _ = self.state.set_tab_color(name, Some([r, g, b]));
                                                        ui.close();
                                                    }
                                                }
                                            });
                                            if ribbon::menu_row(ui, pal, Icon::Cross, "No Color", "", true, None).clicked() {
                                                let _ = self.state.set_tab_color(name, None);
                                                ui.close();
                                            }
                                        });
                                        ui.separator();
                                        if ribbon::menu_row(ui, pal, Icon::HideRows, "Hide", "", can_delete, None).clicked() {
                                            ui.close();
                                            self.state.commit_edit();
                                            if let Err(e) = self.state.hide_sheet(name) {
                                                self.state.status_message = e;
                                            }
                                        }
                                        ui.add_enabled_ui(!hidden.is_empty(), |ui| {
                                            ui.menu_button("      Unhide", |ui| {
                                                for h in &hidden {
                                                    if ui.button(h).clicked() {
                                                        if let Err(e) = self.state.unhide_sheet(h) {
                                                            self.state.status_message = e;
                                                        }
                                                        ui.close();
                                                    }
                                                }
                                            });
                                        });
                                        let protected = self.state.sheet_protection().is_some() && active;
                                        let label = if protected { "Unprotect Sheet…" } else { "Protect Sheet…" };
                                        if ribbon::menu_row(ui, pal, Icon::Lock, label, "", active, None).clicked() {
                                            ui.close();
                                            self.run(Cmd::ProtectSheet, &ctx);
                                        }
                                    });
                                }
                            });
                        });
                    // Drag a tab past its neighbour to move it.
                    if let Some(k) = drawn.iter().position(|(_, _, dragging)| *dragging)
                        && let Some(p) = ui.input(|i| i.pointer.interact_pos())
                    {
                        let name = drawn[k].0.clone();
                        if k > 0 && p.x < drawn[k - 1].1.center().x {
                            let _ = self.state.move_sheet_by(&name, -1);
                        } else if k + 1 < drawn.len() && p.x > drawn[k + 1].1.center().x {
                            let _ = self.state.move_sheet_by(&name, 1);
                        }
                    }
                    ui.add_space(6.0);
                    // New sheet: a plus in a circle.
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(28.0, tab_h), Sense::click());
                    let c = rect.center();
                    if resp.hovered() {
                        ui.painter().circle_filled(c, 11.0, pal.button_hover);
                    }
                    ui.painter().circle_stroke(c, 9.0, Stroke::new(1.2, pal.chrome_subtle));
                    icons::paint(ui.painter(), Rect::from_center_size(c, Vec2::splat(12.0)), Icon::Plus, Ink::mono(pal.chrome_subtle, pal.tab_bar_bg));
                    if resp.on_hover_text(format!("New sheet ({})", keys_text("Shift+F11"))).clicked() {
                        self.run(Cmd::InsertSheet, &ctx);
                    }
                });
            });
    }

    fn render_status_bar(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let ctx = ui.ctx().clone();
        egui::Frame::new()
            .fill(pal.chrome_bg)
            .inner_margin(egui::Margin { left: 10, right: 10, top: 2, bottom: 2 })
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.set_min_height(22.0);
                    let small = |t: &str| RichText::new(t).size(12.0);
                    let mode = match (self.state.editing, self.edit_kind) {
                        (false, _) => "Ready",
                        (true, EditKind::Enter) => "Enter",
                        (true, _) => "Edit",
                    };
                    ui.label(small(mode).color(pal.chrome_text));
                    if self.state.sheet_protection().is_some() {
                        ui.add_space(6.0);
                        icons::icon_label(ui, Icon::Lock, 13.0, ink(pal));
                        ui.label(small("Protected").color(pal.chrome_subtle));
                    }
                    if self.state.filter().is_some() {
                        ui.add_space(6.0);
                        icons::icon_label(ui, Icon::Filter, 13.0, ink(pal));
                        ui.label(small("Filter mode").color(pal.chrome_subtle));
                    }
                    if self.state.diff_view.is_some() {
                        ui.add_space(6.0);
                        icons::icon_label(ui, Icon::Compare, 13.0, ink(pal));
                        ui.label(small("Comparing").color(pal.chrome_subtle));
                    }
                    ui.add_space(12.0);
                    let status_w = (ui.available_width() - 520.0).max(60.0);
                    ui.allocate_ui(Vec2::new(status_w, 20.0), |ui| {
                        ui.add(egui::Label::new(small(&self.state.status_message).color(pal.chrome_subtle)).truncate());
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        // ---- zoom: − slider + and the percentage
                        let pct = format!("{:.0}%", self.zoom * 100.0);
                        let resp = ui.add(egui::Button::new(small(&pct).color(pal.chrome_text)).frame(false).min_size(Vec2::new(42.0, 0.0)));
                        let resp = resp.on_hover_text("Zoom level");
                        egui::Popup::menu(&resp).show(|ui| self.zoom_menu(ui, pal));
                        let zoom_button = |ui: &mut egui::Ui, icon: Icon, tip: &str| -> bool {
                            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(rect, CornerRadius::same(3), pal.button_hover);
                            }
                            icons::paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(11.0)), icon, Ink::mono(pal.chrome_text, pal.chrome_bg));
                            resp.on_hover_text(tip).clicked()
                        };
                        if zoom_button(ui, Icon::Plus, "Zoom In") {
                            self.run(Cmd::ZoomIn, &ctx);
                        }
                        self.zoom_slider(ui, pal);
                        if zoom_button(ui, Icon::Minimize, "Zoom Out") {
                            self.run(Cmd::ZoomOut, &ctx);
                        }
                        ui.add_space(12.0);

                        // ---- figures for the selection; right-click to choose them
                        let (c, r) = self.state.cursor();
                        let summary = self.state.status_summary();
                        let figures = ui.scope(|ui| {
                            ui.spacing_mut().item_spacing.x = 18.0;
                            if !summary.is_empty() {
                                // Right-to-left layout: add in reverse to read left to right.
                                for (label, value) in summary.iter().rev() {
                                    ui.label(small(&format!("{}: {}", label, value)).color(pal.chrome_text));
                                }
                            } else if let Some(err) = self.state.cell_view(c, r).error {
                                ui.label(small(&err).color(pal.chrome_subtle));
                            }
                        });
                        let area = ui.interact(figures.response.rect.expand(4.0), Id::unique("status_figures"), Sense::click());
                        area.context_menu(|ui| {
                            ui.label(RichText::new("Customize Status Bar").strong());
                            let d = self.state.settings.display.clone();
                            for (label, on, set) in [
                                ("Sum", d.status_sum, 0),
                                ("Average", d.status_average, 1),
                                ("Count", d.status_count, 2),
                                ("Minimum and Maximum", d.status_min_max, 3),
                            ] {
                                if ribbon::menu_row(ui, pal, Icon::Blank, label, "", true, Some(on)).clicked() {
                                    self.update_settings(|s| match set {
                                        0 => s.display.status_sum = !on,
                                        1 => s.display.status_average = !on,
                                        2 => s.display.status_count = !on,
                                        _ => s.display.status_min_max = !on,
                                    });
                                }
                            }
                        });
                    });
                });
            });
    }

    /// Excel's zoom slider: 25%–100% on the left half, 100%–400% on the right.
    fn zoom_slider(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(110.0, 20.0), Sense::click_and_drag());
        let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width() - 10.0, 2.0));
        let to_t = |z: f32| if z <= 1.0 { (z - ZOOM_RANGE.0) / (1.0 - ZOOM_RANGE.0) * 0.5 } else { 0.5 + (z - 1.0) / (ZOOM_RANGE.1 - 1.0) * 0.5 };
        let to_z = |t: f32| if t <= 0.5 { ZOOM_RANGE.0 + t / 0.5 * (1.0 - ZOOM_RANGE.0) } else { 1.0 + (t - 0.5) / 0.5 * (ZOOM_RANGE.1 - 1.0) };
        if (resp.dragged() || resp.clicked())
            && let Some(p) = resp.interact_pointer_pos()
        {
            let t = ((p.x - track.left()) / track.width()).clamp(0.0, 1.0);
            // Snap to 100% near the middle.
            let z = if (t - 0.5).abs() < 0.03 { 1.0 } else { (to_z(t) * 20.0).round() / 20.0 };
            self.zoom = z.clamp(ZOOM_RANGE.0, ZOOM_RANGE.1);
        }
        let p = ui.painter();
        p.rect_filled(track, 0.0, pal.chrome_subtle.gamma_multiply(0.6));
        p.line_segment([Pos2::new(track.center().x, track.top() - 4.0), Pos2::new(track.center().x, track.bottom() + 4.0)], Stroke::new(1.0, pal.chrome_subtle));
        let x = track.left() + to_t(self.zoom) * track.width();
        let knob = Rect::from_center_size(Pos2::new(x, track.center().y), Vec2::new(4.0, 12.0));
        p.rect_filled(knob, CornerRadius::same(1), if resp.hovered() || resp.dragged() { pal.accent } else { pal.chrome_text });
        resp.on_hover_text("Zoom (Ctrl + mouse wheel works too)");
    }

    // ------------------------------------------------------------- dialogs

    fn render_dialogs(&mut self, ctx: &egui::Context, pal: &Palette) {
        self.render_data_windows(ctx, pal);
        self.render_review_windows(ctx, pal);
        if let Some(action) = self.confirm.clone() {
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
            FileMode::Picture => ("Insert", "png, jpg, gif or bmp"),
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
                        ui.label(RichText::new("No folders or files of this kind here").color(pal.header_text));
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
                    if mode.opens() { "pick a file above" } else { "name.xlsx" },
                ));
                if dialog.focus && !mode.opens() {
                    resp.request_focus();
                }
                dialog.focus = false;
                if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    submit = true;
                }
            });
            ui.label(RichText::new(hint).small().color(pal.header_text));
            if !mode.opens() && dialog.dir.join(dialog.name.trim()).is_file() {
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
                dialog.error = Some(if mode.opens() { "Pick a file first".into() } else { "Type a file name".into() });
            } else if path.is_dir() {
                // A folder typed or picked: open it.
                if let Err(e) = dialog.go_to(&path) {
                    dialog.error = Some(e);
                }
                dialog.name.clear();
            } else if mode.opens() && !path.is_file() {
                dialog.error = Some(format!("There is no file '{}' here", name));
            } else {
                let then = dialog.then.take();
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
        custom::palette_for(&self.state.settings).toolbar_bg.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let theme = self.state.settings.display.theme;
        let pal = custom::palette_for(&self.state.settings);
        let look = custom::LookKey::of(&self.state.settings);
        if self.applied_look.as_ref() != Some(&look) {
            apply_visuals(theme, &ctx, &pal);
            let animate = self.state.settings.performance.animations;
            ctx.global_style_mut(|style| {
                style.animation_time = if animate { 1.0 / 12.0 } else { 0.0 };
                style.scroll_animation =
                    if animate { egui::style::ScrollAnimation::default() } else { egui::style::ScrollAnimation::none() };
            });
            self.applied_look = Some(look);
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
            if self.backstage.is_none() {
                self.handle_grid_shortcuts(&ctx);
                self.handle_edit_keys(&ctx);
                self.handle_grid_keys(&ctx);
            }
        }

        egui::Panel::top("title_bar")
            .frame(egui::Frame::new().fill(pal.brand))
            .exact_size(TITLE_H)
            .resizable(false)
            .show_separator_line(false)
            .show(ui, |ui| self.render_title_bar(ui, &pal));
        if self.backstage.is_some() {
            self.render_backstage(&ctx, ui, &pal);
        } else {
            egui::Panel::top("top_chrome").frame(egui::Frame::new().fill(pal.chrome_bg)).show_separator_line(false).show(ui, |ui| {
                self.render_ribbon(ui, &pal);
                if self.show_formula_bar {
                    self.render_formula_bar(ui, &pal);
                }
            });
            egui::Panel::bottom("bottom_chrome").frame(egui::Frame::new().fill(pal.tab_bar_bg)).show_separator_line(false).show(ui, |ui| {
                self.render_sheet_tabs(ui, &pal);
                self.render_status_bar(ui, &pal);
            });
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(pal.cell_bg))
                .show(ui, |ui| {
                    self.render_grid(ui, &pal);
                });
        }

        self.render_dialogs(&ctx, &pal);
        self.render_extra(&ctx, &pal);
        self.render_delete_confirm(&ctx, &pal);
        if let Some(dialog) = self.settings_dialog.as_mut() {
            let close = settings_dialog::show(dialog, &mut self.state, &ctx, &pal);
            match dialog.file_request.take() {
                Some(settings_dialog::FileRequest::Open) => self.open_settings_file(),
                Some(settings_dialog::FileRequest::Reload) => {
                    self.reload_settings();
                    if let Some(d) = self.settings_dialog.as_mut() {
                        *d = SettingsDialog::new(&self.state);
                    }
                }
                None => {}
            }
            if close {
                self.settings_dialog = None;
            }
        }
        self.window_edges(&ctx, &pal);
    }
}

impl PotatoApp {
    /// "Delete this sheet?" (it cannot be undone, as in Excel).
    fn render_delete_confirm(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(name) = self.confirm_delete.clone() else { return };
        let mut answer = None;
        let modal = egui::Modal::new(Id::unique("confirm_delete_sheet")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading("Delete sheet");
            ui.add_space(4.0);
            let cells = self.state.workbook.get_sheet(&name).map_or(0, |s| s.cell_count());
            if cells > 0 {
                ui.label(format!("'{}' holds {} cells with data. Deleting it can't be undone.", name, cells));
            } else {
                ui.label(format!("Delete the empty sheet '{}'? This can't be undone.", name));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let del = egui::Button::new(RichText::new("Delete").color(Color32::WHITE)).fill(Color32::from_rgb(196, 43, 28));
                if ui.add(del).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    answer = Some(false);
                }
            });
        });
        if modal.should_close() {
            answer = Some(false);
        }
        let _ = pal;
        match answer {
            Some(true) => {
                self.confirm_delete = None;
                match self.state.delete_sheet(&name) {
                    Ok(()) => self.picture_sel = None,
                    Err(e) => self.state.status_message = e,
                }
            }
            Some(false) => self.confirm_delete = None,
            None => {}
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

#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;
potatosheet::mimalloc_commit_lazily!();

fn main() -> eframe::Result<()> {
    use potatosheet::cli::{Action, Cli};
    let cli = match Cli::parse(std::env::args().skip(1)) {
        Ok(cli) => cli,
        Err(e) => {
            eprintln!("{}", e);
            std::process::exit(2);
        }
    };
    match cli.action {
        Action::Run => {}
        Action::Help => {
            print!("{}", Cli::help("gui", "an open source, lightweight spreadsheet app built fully in Rust"));
            return Ok(());
        }
        Action::Version => {
            println!("PotatoSheet {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Action::PrintDefaultConfig => {
            print!("{}", potatosheet::settings::AppSettings::default().to_toml_string());
            return Ok(());
        }
    }
    let state = AppState::startup_with(cli.file.as_deref(), cli.config.as_deref());
    let mut app = PotatoApp::new(state);
    app.apply_view_settings();
    app.load_shortcuts();
    let vsync = app.state.settings.performance.vsync;
    app.recent = Recent::load(app.state.settings_path());
    if let Some(path) = app.state.file_path.clone() {
        app.recent.add(&path);
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("PotatoSheet")
        .with_inner_size([1280.0, 820.0])
        .with_min_inner_size([720.0, 460.0]);
    viewport = match app.frame {
        // Our green title bar runs under the window's own buttons.
        titlebar::Frame::MacUnified => viewport.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false),
        titlebar::Frame::Custom => viewport.with_decorations(false),
        titlebar::Frame::Native => viewport,
    };
    if let Ok(icon) = eframe::icon_data::from_png_bytes(LOGO_PNG_BYTES) {
        viewport = viewport.with_icon(icon);
    }
    let mut options = eframe::NativeOptions { viewport, ..Default::default() };
    options.glow_options.vsync = vsync;
    eframe::run_native("PotatoSheet", options, Box::new(|_cc| Ok(Box::new(app))))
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

/// Consume a key press with exactly these modifiers. (egui's own
/// `consume_key` also accepts extra Shift or Alt, so plain F2 would
/// swallow Shift+F2.)
fn take_key(i: &mut egui::InputState, mods: Modifiers, key: Key) -> bool {
    let mut hit = false;
    i.events.retain(|e| {
        let m = matches!(e, Event::Key { key: k, modifiers: em, pressed: true, .. } if *k == key && em.matches_exact(mods));
        hit |= m;
        !m
    });
    hit
}
