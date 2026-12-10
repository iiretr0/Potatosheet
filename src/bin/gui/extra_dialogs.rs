//! Find and Replace, Go To, Insert Function, Name Manager, Create Table,
//! keyboard shortcuts and About.

use eframe::egui::{self, Color32, CornerRadius, Id, Key, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use potatosheet::app::{cell_name, AppState, BorderKind};
use potatosheet::model::layout::{px_to_pt, CellFormat, Edge, HAlign, LineStyle, VAlign, NUMBER_FORMATS};
use potatosheet::formula::ast::Bounds;
use potatosheet::formula::functions;
use potatosheet::model::address::{MAX_COL, MAX_ROW};

use super::commands::keys_text;
use super::data_dialogs::{buttons, error_line, hint};
use super::{Palette, PotatoApp};

pub enum Extra {
    Cells(CellsDialog),
    Size(SizeDialog),
    Find(FindDialog),
    GoTo(GoToDialog),
    Function(FunctionDialog),
    Names(NameDialog),
    Table(TableDialog),
    Shortcuts,
    About,
}

impl Extra {
    /// Does it block the rest of the window? (Find stays open beside it.)
    pub fn is_modal(&self) -> bool {
        !matches!(self, Extra::Find(_))
    }
}

// ------------------------------------------------------------- format cells

#[derive(Clone, Copy, PartialEq, Eq)]
enum CellsTab {
    Number,
    Alignment,
    Font,
    Border,
    Fill,
}

/// Format Cells (Ctrl+1): only what is changed here is applied, so cells
/// keep the rest of their own formats.
pub struct CellsDialog {
    tab: CellsTab,
    before: CellFormat,
    draft: CellFormat,
    code: String,
    /// The active cell's value, for the number format preview.
    sample: Option<f64>,
    merge: bool,
    merged: bool,
    border_style: LineStyle,
    border_color: Option<[u8; 3]>,
    border: Option<BorderKind>,
}

impl CellsDialog {
    pub fn new(state: &AppState) -> Self {
        let f = state.format_here().clone();
        let (c, r) = state.cursor();
        let sample = match state.workbook.value(&state.sheet_name, c, r) {
            potatosheet::formula::value::Value::Number(n) => Some(n),
            _ => None,
        };
        let merged = state.merge_at(c, r).is_some();
        CellsDialog {
            tab: CellsTab::Number,
            code: f.code().to_string(),
            before: f.clone(),
            draft: f,
            sample,
            merge: merged,
            merged,
            border_style: LineStyle::Thin,
            border_color: None,
            border: None,
        }
    }
}

/// Column Width or Row Height, in Excel's units (characters and points).
pub struct SizeDialog {
    cols: bool,
    text: String,
    error: Option<String>,
    focus: bool,
}

impl SizeDialog {
    /// `px`: the current size at 100%.
    pub fn new(cols: bool, px: f32) -> Self {
        let text = if cols { format!("{:.2}", px_to_chars(px)) } else { format!("{:.2}", px_to_pt(px)) };
        let text = text.trim_end_matches('0').trim_end_matches('.').to_string();
        SizeDialog { cols, text, error: None, focus: true }
    }
}

/// Excel's column width in characters for a width in pixels.
fn px_to_chars(px: f32) -> f32 {
    if px < 12.0 { px / 12.0 } else { (px - 5.0) / 7.0 }
}

fn chars_to_px(w: f32) -> f32 {
    if w < 1.0 { (w * 12.0).round() } else { (w * 7.0 + 5.0).round() }
}

// ------------------------------------------------------------------- find

pub struct FindDialog {
    pub find: String,
    pub replace: String,
    pub replace_mode: bool,
    match_case: bool,
    whole_cell: bool,
    /// Look in formulas (raw text) instead of the values shown.
    in_formulas: bool,
    results: Option<Vec<(u32, u32, String)>>,
    message: Option<String>,
    pub focus: bool,
}

impl FindDialog {
    pub fn new(state: &AppState, replace_mode: bool) -> Self {
        // Start with the active cell's text when a single short word is there.
        let (c, r) = state.cursor();
        let here = state.cell_display(c, r);
        let find = if !state.has_range() && !here.is_empty() && here.len() <= 40 && !here.contains('\n') { here } else { String::new() };
        FindDialog {
            find,
            replace: String::new(),
            replace_mode,
            match_case: false,
            whole_cell: false,
            in_formulas: true,
            results: None,
            message: None,
            focus: true,
        }
    }

    fn looks_in_formulas(&self) -> bool {
        // Replace always works on what was typed, as in Excel.
        self.in_formulas || self.replace_mode
    }

    fn text_of(&self, state: &AppState, c: u32, r: u32) -> String {
        if self.looks_in_formulas() { state.raw_cell_text(c, r) } else { state.cell_display(c, r) }
    }

    fn is_match(&self, text: &str) -> bool {
        if self.find.is_empty() {
            return false;
        }
        match (self.whole_cell, self.match_case) {
            (true, true) => text == self.find,
            (true, false) => text.to_lowercase() == self.find.to_lowercase(),
            (false, true) => text.contains(&self.find),
            (false, false) => text.to_lowercase().contains(&self.find.to_lowercase()),
        }
    }

    /// Every match on the sheet, by rows.
    fn all(&self, state: &AppState) -> Vec<(u32, u32, String)> {
        let whole = Bounds { c0: 0, r0: 0, c1: MAX_COL, r1: MAX_ROW };
        let mut cells = state.workbook.filled_cells(&state.sheet_name, whole);
        cells.sort_by_key(|&(c, r)| (r, c));
        cells
            .into_iter()
            .filter_map(|(c, r)| {
                let text = self.text_of(state, c, r);
                self.is_match(&text).then(|| (c, r, state.cell_display(c, r)))
            })
            .collect()
    }

    fn find_next(&mut self, state: &mut AppState, backwards: bool) -> bool {
        let all = self.all(state);
        let here = state.cursor();
        let key = |&(c, r, _): &(u32, u32, String)| (r, c);
        let next = if backwards {
            all.iter().rev().find(|m| key(m) < (here.1, here.0)).or(all.last())
        } else {
            all.iter().find(|m| key(m) > (here.1, here.0)).or(all.first())
        };
        match next {
            Some(&(c, r, _)) => {
                state.select_cell(c, r);
                self.message = Some(format!("{} of {} matches", all.iter().position(|m| (m.0, m.1) == (c, r)).map_or(0, |p| p + 1), all.len()));
                true
            }
            None => {
                self.message = Some(format!("Can't find '{}' on this sheet", self.find));
                false
            }
        }
    }

    /// `text` with the search text replaced.
    fn replaced(&self, text: &str) -> String {
        if self.whole_cell {
            return self.replace.clone();
        }
        if self.match_case {
            return text.replace(&self.find, &self.replace);
        }
        let needle = self.find.to_lowercase();
        let mut out = String::new();
        let mut i = 0;
        while i < text.len() {
            let end = i + self.find.len();
            if end <= text.len() && text.is_char_boundary(end) && text[i..end].to_lowercase() == needle {
                out.push_str(&self.replace);
                i = end;
            } else {
                let ch = text[i..].chars().next().expect("inside the text");
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        out
    }

    fn replace_one(&mut self, state: &mut AppState) {
        let (c, r) = state.cursor();
        let text = state.raw_cell_text(c, r);
        if self.is_match(&text) {
            let new = self.replaced(&text);
            state.set_cell_text(c, r, &new);
        }
        self.find_next(state, false);
    }

    fn replace_all(&mut self, state: &mut AppState) {
        let cells: Vec<(u32, u32, String)> = self
            .all(state)
            .into_iter()
            .map(|(c, r, _)| {
                let raw = state.raw_cell_text(c, r);
                (c, r, self.replaced(&raw))
            })
            .collect();
        if cells.is_empty() {
            self.message = Some(format!("Can't find '{}' on this sheet", self.find));
            return;
        }
        self.message = Some(match state.set_cells_text(cells) {
            Ok(n) => format!("Replaced {} {}", n, if n == 1 { "cell" } else { "cells" }),
            Err(e) => e,
        });
    }
}

// ------------------------------------------------------------------ go to

pub struct GoToDialog {
    text: String,
    /// Defined names and tables, for the list.
    targets: Vec<(String, String)>,
    error: Option<String>,
    focus: bool,
}

impl GoToDialog {
    pub fn new(state: &AppState) -> Self {
        let mut targets: Vec<(String, String)> = state.workbook.names().into_iter().map(|n| (n.name, format!("={}", n.refers_to))).collect();
        targets.extend(state.workbook.tables().into_iter().map(|t| {
            let at = format!("{}!{}:{}", t.sheet, cell_name(t.bounds.c0, t.bounds.r0), cell_name(t.bounds.c1, t.bounds.r1));
            (t.name, at)
        }));
        GoToDialog { text: String::new(), targets, error: None, focus: true }
    }
}

// --------------------------------------------------------------- functions

pub struct FunctionDialog {
    search: String,
    category: usize,
    selected: Option<&'static str>,
    focus: bool,
}

impl FunctionDialog {
    pub fn new() -> Self {
        FunctionDialog { search: String::new(), category: 0, selected: None, focus: true }
    }
}

// ------------------------------------------------------------------ names

pub struct NameDialog {
    name: String,
    refers: String,
    error: Option<String>,
    focus_new: bool,
    selection: String,
}

impl NameDialog {
    pub fn new(state: &AppState, focus_new: bool) -> Self {
        NameDialog { name: String::new(), refers: String::new(), error: None, focus_new, selection: state.selection_ref() }
    }
}

// ------------------------------------------------------------------ table

pub struct TableDialog {
    name: String,
    range: String,
    error: Option<String>,
    focus: bool,
}

impl TableDialog {
    pub fn new(state: &AppState) -> Self {
        let taken: Vec<String> = state.workbook.tables().into_iter().map(|t| t.name.to_lowercase()).collect();
        let n = (1..).find(|n| !taken.contains(&format!("table{}", n))).unwrap_or(1);
        TableDialog { name: format!("Table{}", n), range: state.selection_ref(), error: None, focus: true }
    }
}

const SHORTCUTS: &[(&str, &[(&str, &str)])] = &[
    (
        "Files",
        &[("Ctrl+N", "New workbook"), ("Ctrl+O", "Open"), ("Ctrl+S", "Save"), ("Ctrl+Shift+S", "Save As"), ("Ctrl+,", "Options")],
    ),
    (
        "Editing",
        &[
            ("F2 / double-click", "Edit the active cell"),
            ("Enter / Tab", "Commit and move (Shift: back)"),
            ("Esc", "Cancel the edit"),
            ("Delete", "Clear the selection"),
            ("Ctrl+Z / Ctrl+Y", "Undo / redo"),
            ("Ctrl+X / C / V", "Cut, copy, paste"),
            ("Ctrl+D / Ctrl+R", "Fill down / right"),
            ("Alt+=", "AutoSum"),
            ("Ctrl+E", "Flash Fill"),
            ("Shift+F2", "Note on the active cell"),
            ("Shift+F3", "Insert Function"),
        ],
    ),
    (
        "Moving around",
        &[
            ("Arrows", "Move (Shift: extend the selection)"),
            ("Ctrl+Arrows", "Jump to the edge of the data"),
            ("Home / Ctrl+Home", "Start of the row / A1"),
            ("Page Up / Down", "One screen up or down"),
            ("Ctrl+A", "Select all"),
            ("Ctrl+G", "Go To"),
            ("Ctrl+F / Control+H", "Find / Replace"),
            ("Alt+↓", "Open a cell's drop-down list"),
        ],
    ),
    (
        "Data and view",
        &[
            ("Ctrl+T", "Create a table"),
            ("Ctrl+Shift+L", "Filter on / off"),
            ("Ctrl+F3", "Name Manager"),
            ("Control+`", "Show formulas"),
            ("Ctrl+Wheel", "Zoom the grid"),
            ("Control+F1", "Collapse the ribbon"),
            ("Alt+Q", "Search commands"),
            ("F1", "This list"),
        ],
    ),
];

// ----------------------------------------------------------------- render

impl PotatoApp {
    pub fn render_extra(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(mut extra) = self.extra.take() else { return };
        let close = match &mut extra {
            Extra::Find(d) => self.show_find(d, ctx, pal),
            Extra::Cells(d) => self.show_cells(d, ctx, pal),
            Extra::Size(d) => self.show_size(d, ctx, pal),
            Extra::GoTo(d) => self.show_goto(d, ctx, pal),
            Extra::Function(d) => self.show_function(d, ctx, pal),
            Extra::Names(d) => self.show_names(d, ctx, pal),
            Extra::Table(d) => self.show_table(d, ctx, pal),
            Extra::Shortcuts => show_shortcuts(ctx, pal, &self.shortcuts),
            Extra::About => self.show_about(ctx, pal),
        };
        // A command run from the dialog may have opened another one.
        if !close && self.extra.is_none() {
            self.extra = Some(extra);
        }
    }

    fn show_find(&mut self, d: &mut FindDialog, ctx: &egui::Context, pal: &Palette) -> bool {
        let before = self.state.cursor();
        let mut open = true;
        let mut close = false;
        egui::Window::new(if d.replace_mode { "Find and Replace" } else { "Find" })
            .id(Id::unique("find_window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(ctx.content_rect().right_top() + Vec2::new(-460.0, 150.0))
            .show(ctx, |ui| {
                ui.set_width(400.0);
                ui.horizontal(|ui| {
                    if ui.selectable_label(!d.replace_mode, "Find").clicked() {
                        d.replace_mode = false;
                    }
                    if ui.selectable_label(d.replace_mode, "Replace").clicked() {
                        d.replace_mode = true;
                        d.focus = true;
                    }
                });
                ui.separator();
                let mut go = false;
                egui::Grid::new("find_grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label("Find what:");
                    let resp = ui.add(egui::TextEdit::singleline(&mut d.find).desired_width(290.0));
                    if d.focus {
                        resp.request_focus();
                        d.focus = false;
                    }
                    if resp.changed() {
                        d.results = None;
                        d.message = None;
                    }
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        go = true;
                        resp.request_focus();
                    }
                    if resp.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                        close = true;
                    }
                    ui.end_row();
                    if d.replace_mode {
                        ui.label("Replace with:");
                        ui.add(egui::TextEdit::singleline(&mut d.replace).desired_width(290.0));
                        ui.end_row();
                    }
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut d.match_case, "Match case");
                    ui.checkbox(&mut d.whole_cell, "Match entire cell contents");
                });
                if !d.replace_mode {
                    ui.horizontal(|ui| {
                        ui.label("Look in:");
                        ui.radio_value(&mut d.in_formulas, true, "Formulas");
                        ui.radio_value(&mut d.in_formulas, false, "Values");
                    });
                }
                ui.add_space(6.0);
                let can = !d.find.is_empty();
                ui.horizontal(|ui| {
                    if d.replace_mode {
                        if ui.add_enabled(can, egui::Button::new("Replace All")).clicked() {
                            d.replace_all(&mut self.state);
                            d.results = None;
                        }
                        if ui.add_enabled(can, egui::Button::new("Replace")).clicked() {
                            d.replace_one(&mut self.state);
                        }
                    }
                    if ui.add_enabled(can, egui::Button::new("Find All")).clicked() {
                        d.results = Some(d.all(&self.state));
                        let n = d.results.as_ref().map_or(0, Vec::len);
                        d.message = Some(format!("{} {} found", n, if n == 1 { "cell" } else { "cells" }));
                    }
                    if ui.add_enabled(can, egui::Button::new("Find Previous")).clicked() {
                        d.find_next(&mut self.state, true);
                    }
                    let next = egui::Button::new(RichText::new("Find Next").color(pal.on_accent)).fill(pal.accent);
                    if ui.add_enabled(can, next).clicked() || (go && can) {
                        d.find_next(&mut self.state, false);
                    }
                });
                if let Some(m) = &d.message {
                    ui.label(RichText::new(m).small().color(pal.header_text));
                }
                if let Some(results) = &d.results
                    && !results.is_empty()
                {
                    ui.separator();
                    egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                        egui::Grid::new("find_results").striped(true).num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                            ui.label(RichText::new("Cell").strong());
                            ui.label(RichText::new("Value").strong());
                            ui.end_row();
                            for (c, r, text) in results {
                                if ui.link(cell_name(*c, *r)).clicked() {
                                    self.state.select_cell(*c, *r);
                                    self.scroll_to_cursor = true;
                                }
                                ui.add(egui::Label::new(text.as_str()).truncate());
                                ui.end_row();
                            }
                        });
                    });
                }
            });
        if self.state.cursor() != before {
            self.scroll_to_cursor = true;
        }
        !open || close
    }

    fn show_size(&mut self, d: &mut SizeDialog, ctx: &egui::Context, pal: &Palette) -> bool {
        let mut done = false;
        let mut cancel = false;
        let modal = egui::Modal::new(Id::unique("size_dialog")).show(ctx, |ui| {
            ui.set_width(280.0);
            ui.heading(if d.cols { "Column Width" } else { "Row Height" });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(if d.cols { "Column width (characters):" } else { "Row height (points):" });
                let resp = ui.add(egui::TextEdit::singleline(&mut d.text).desired_width(70.0));
                if d.focus {
                    resp.request_focus();
                    d.focus = false;
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    done = true;
                }
            });
            error_line(ui, pal, &d.error);
            ui.add_space(8.0);
            let (ok, c) = buttons(ui, pal, "OK");
            done |= ok;
            cancel = c;
        });
        if modal.should_close() || cancel {
            return true;
        }
        if done {
            let limit = if d.cols { 255.0 } else { 409.0 };
            match d.text.trim().replace(',', ".").parse::<f32>() {
                Ok(v) if (0.0..=limit).contains(&v) => {
                    let result = if d.cols {
                        let cols: Vec<u32> = self.state.selected_cols().collect();
                        let px = chars_to_px(v);
                        if px < 1.0 { self.state.hide_cols(true) } else { self.state.set_col_widths(cols, Some(px)) }
                    } else {
                        let rows: Vec<u32> = self.state.selected_rows().collect();
                        self.state.set_row_heights(rows, Some((v * 4.0 / 3.0).round().max(2.0)))
                    };
                    match result {
                        Ok(()) => return true,
                        Err(e) => d.error = Some(e),
                    }
                }
                _ => d.error = Some(format!("Type a number from 0 to {}", limit)),
            }
        }
        false
    }

    fn show_cells(&mut self, d: &mut CellsDialog, ctx: &egui::Context, pal: &Palette) -> bool {
        let mut done = false;
        let mut cancel = false;
        let modal = egui::Modal::new(Id::unique("cells_dialog")).show(ctx, |ui| {
            ui.set_width(470.0);
            ui.heading("Format Cells");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                for (tab, label) in [
                    (CellsTab::Number, "Number"),
                    (CellsTab::Alignment, "Alignment"),
                    (CellsTab::Font, "Font"),
                    (CellsTab::Border, "Border"),
                    (CellsTab::Fill, "Fill"),
                ] {
                    if ui.selectable_label(d.tab == tab, label).clicked() {
                        d.tab = tab;
                    }
                }
            });
            ui.separator();
            ui.set_min_height(270.0);
            match d.tab {
                CellsTab::Number => {
                    ui.horizontal_top(|ui| {
                        egui::Frame::new().stroke(Stroke::new(1.0, pal.border)).fill(pal.cell_bg).inner_margin(4).show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(140.0);
                                ui.label(RichText::new("Category").strong().color(pal.chrome_text));
                                for (name, code) in NUMBER_FORMATS {
                                    let on = d.code == *code;
                                    let button = egui::Button::selectable(on, *name).frame_when_inactive(false);
                                    if ui.add_sized([140.0, 20.0], button).clicked() {
                                        d.code = code.to_string();
                                    }
                                }
                            });
                        });
                        ui.vertical(|ui| {
                            ui.label("Format code (as in Excel):");
                            ui.add(egui::TextEdit::singleline(&mut d.code).desired_width(270.0).font(egui::TextStyle::Monospace));
                            ui.add_space(6.0);
                            let shown = match d.sample {
                                Some(n) if d.code.trim().eq_ignore_ascii_case("general") || d.code.trim().is_empty() => potatosheet::formula::value::Value::Number(n).display(),
                                Some(n) => potatosheet::formula::format::format_number(n, d.code.trim()),
                                None => "(the active cell holds no number)".to_string(),
                            };
                            ui.label(RichText::new("Sample").strong().color(pal.chrome_text));
                            ui.label(shown);
                            ui.add_space(6.0);
                            hint(ui, pal, "Codes: 0.00  #,##0  0%  yyyy-mm-dd  h:mm  $#,##0.00;[Red]-$#,##0.00  @ (text)");
                        });
                    });
                }
                CellsTab::Alignment => {
                    egui::Grid::new("cells_align").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                        ui.label("Horizontal:");
                        egui::ComboBox::from_id_salt("cells_h").selected_text(h_name(d.draft.h_align)).show_ui(ui, |ui| {
                            for h in [HAlign::General, HAlign::Left, HAlign::Center, HAlign::Right, HAlign::Justify] {
                                ui.selectable_value(&mut d.draft.h_align, h, h_name(h));
                            }
                        });
                        ui.end_row();
                        ui.label("Vertical:");
                        egui::ComboBox::from_id_salt("cells_v").selected_text(v_name(d.draft.v_align)).show_ui(ui, |ui| {
                            for v in [VAlign::Top, VAlign::Center, VAlign::Bottom] {
                                ui.selectable_value(&mut d.draft.v_align, v, v_name(v));
                            }
                        });
                        ui.end_row();
                        ui.label("Indent:");
                        ui.add(egui::Slider::new(&mut d.draft.indent, 0..=15));
                        ui.end_row();
                        ui.label("");
                        ui.checkbox(&mut d.draft.wrap, "Wrap text");
                        ui.end_row();
                        ui.label("");
                        ui.checkbox(&mut d.merge, "Merge cells");
                        ui.end_row();
                    });
                }
                CellsTab::Font => {
                    egui::Grid::new("cells_font").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                        ui.label("Font:");
                        let mut name = d.draft.font_name.clone().unwrap_or_else(|| "Calibri".into());
                        if ui.add(egui::TextEdit::singleline(&mut name).desired_width(180.0)).on_hover_text("Kept in the file; shown with PotatoSheet's own font").changed() {
                            d.draft.font_name = (!name.trim().is_empty() && name.trim() != "Calibri").then(|| name.trim().to_string());
                        }
                        ui.end_row();
                        ui.label("Size:");
                        let mut pts = d.draft.points();
                        egui::ComboBox::from_id_salt("cells_size").selected_text(format!("{}", pts)).show_ui(ui, |ui| {
                            for s in super::commands::FONT_SIZES {
                                ui.selectable_value(&mut pts, s, format!("{}", s));
                            }
                        });
                        let tenths = (pts * 10.0).round() as u16;
                        d.draft.font_size = (tenths != 110).then_some(tenths);
                        ui.end_row();
                        ui.label("Style:");
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut d.draft.bold, "Bold");
                            ui.checkbox(&mut d.draft.italic, "Italic");
                            ui.checkbox(&mut d.draft.underline, "Underline");
                            ui.checkbox(&mut d.draft.strike, "Strikethrough");
                        });
                        ui.end_row();
                        ui.label("Color:");
                        ui.horizontal(|ui| {
                            let mut auto = d.draft.color.is_none();
                            if ui.checkbox(&mut auto, "Automatic").changed() {
                                d.draft.color = if auto { None } else { Some([192, 0, 0]) };
                            }
                            if let Some(c) = d.draft.color.as_mut() {
                                ui.color_edit_button_srgb(c);
                            }
                        });
                        ui.end_row();
                    });
                }
                CellsTab::Border => {
                    ui.horizontal(|ui| {
                        ui.label("Line:");
                        egui::ComboBox::from_id_salt("cells_line").selected_text(line_name(d.border_style)).show_ui(ui, |ui| {
                            for l in [LineStyle::Thin, LineStyle::Medium, LineStyle::Thick, LineStyle::Dashed, LineStyle::Dotted, LineStyle::Double] {
                                ui.selectable_value(&mut d.border_style, l, line_name(l));
                            }
                        });
                        let mut auto = d.border_color.is_none();
                        if ui.checkbox(&mut auto, "Automatic colour").changed() {
                            d.border_color = if auto { None } else { Some([0, 0, 0]) };
                        }
                        if let Some(c) = d.border_color.as_mut() {
                            ui.color_edit_button_srgb(c);
                        }
                    });
                    ui.add_space(8.0);
                    ui.label("Apply to the selection:");
                    ui.horizontal_wrapped(|ui| {
                        for (k, label) in [
                            (BorderKind::None, "None"),
                            (BorderKind::Outside, "Outline"),
                            (BorderKind::Inside, "Inside"),
                            (BorderKind::All, "All"),
                            (BorderKind::Top, "Top"),
                            (BorderKind::Bottom, "Bottom"),
                            (BorderKind::Left, "Left"),
                            (BorderKind::Right, "Right"),
                        ] {
                            if ui.selectable_label(d.border == Some(k), label).clicked() {
                                d.border = Some(k);
                            }
                        }
                    });
                    hint(ui, pal, "Borders are drawn when you press OK.");
                }
                CellsTab::Fill => {
                    ui.label("Background colour:");
                    if let Some(pick) = super::ribbon::color_grid(ui, pal, "No Color") {
                        d.draft.fill = pick;
                    }
                    ui.horizontal(|ui| {
                        ui.label("Chosen:");
                        match d.draft.fill.as_mut() {
                            Some(c) => {
                                ui.color_edit_button_srgb(c);
                            }
                            None => {
                                ui.label("No colour");
                            }
                        }
                    });
                }
            }
            ui.add_space(8.0);
            let (ok, c) = buttons(ui, pal, "OK");
            done = ok;
            cancel = c;
        });
        if modal.should_close() || cancel {
            return true;
        }
        if !done {
            return false;
        }
        // Only what was changed here is applied.
        let (before, mut draft) = (d.before.clone(), d.draft.clone());
        let code = d.code.trim();
        draft.num_fmt = (!code.is_empty() && !code.eq_ignore_ascii_case("general")).then(|| code.to_string());
        let mut result = Ok(());
        if draft != before {
            result = self.state.update_format("Format cells", move |f| {
                macro_rules! take {
                    ($($field:ident),*) => {$(
                        if draft.$field != before.$field {
                            f.$field = draft.$field.clone();
                        }
                    )*};
                }
                take!(num_fmt, font_name, font_size, bold, italic, underline, strike, color, fill, h_align, v_align, wrap, indent);
            });
        }
        if result.is_ok()
            && let Some(kind) = d.border
        {
            result = self.state.set_borders(kind, Edge { style: d.border_style, color: d.border_color });
        }
        if result.is_ok() && d.merge != d.merged {
            result = if d.merge { self.state.merge_selection(false) } else { self.state.unmerge_selection() };
        }
        match result {
            Ok(()) => true,
            Err(e) => {
                self.state.status_message = e;
                true
            }
        }
    }

    fn show_goto(&mut self, d: &mut GoToDialog, ctx: &egui::Context, pal: &Palette) -> bool {
        let mut done = false;
        let mut cancel = false;
        let modal = egui::Modal::new(Id::unique("goto_dialog")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading("Go To");
            ui.add_space(4.0);
            ui.label("Go to:");
            egui::Frame::new().stroke(Stroke::new(1.0, pal.border)).fill(pal.cell_bg).inner_margin(4).show(ui, |ui| {
                egui::ScrollArea::vertical().min_scrolled_height(140.0).max_height(140.0).auto_shrink([false, false]).show(ui, |ui| {
                    if d.targets.is_empty() {
                        ui.label(RichText::new("No names or tables yet").color(pal.header_text));
                    }
                    for (name, at) in &d.targets {
                        let resp = ui.add(egui::Button::selectable(d.text == *name, format!("{}    {}", name, at)).frame_when_inactive(false));
                        if resp.clicked() {
                            d.text = name.clone();
                        }
                        if resp.double_clicked() {
                            done = true;
                        }
                    }
                });
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Reference:");
                let resp = ui.add(egui::TextEdit::singleline(&mut d.text).desired_width(f32::INFINITY).hint_text("B12, A1:C5 or a name"));
                if d.focus {
                    resp.request_focus();
                    d.focus = false;
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    done = true;
                }
            });
            error_line(ui, pal, &d.error);
            ui.add_space(8.0);
            let (ok, c) = buttons(ui, pal, "OK");
            done |= ok;
            cancel = c;
        });
        if modal.should_close() || cancel {
            return true;
        }
        if done {
            match self.state.goto(&d.text) {
                Ok(()) => {
                    self.scroll_to_cursor = true;
                    return true;
                }
                Err(e) => d.error = Some(e),
            }
        }
        false
    }

    fn show_function(&mut self, d: &mut FunctionDialog, ctx: &egui::Context, pal: &Palette) -> bool {
        let cats = functions::categories();
        let mut insert = None;
        let mut cancel = false;
        let modal = egui::Modal::new(Id::unique("function_dialog")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading("Insert Function");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Search:");
                let resp = ui.add(egui::TextEdit::singleline(&mut d.search).desired_width(f32::INFINITY).hint_text("e.g. lookup, average, date"));
                if d.focus {
                    resp.request_focus();
                    d.focus = false;
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    insert = d.selected;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Category:");
                let current = if d.category == 0 { "All" } else { cats[d.category - 1].0 };
                egui::ComboBox::from_id_salt("fn_category").selected_text(current).width(220.0).show_ui(ui, |ui| {
                    ui.selectable_value(&mut d.category, 0, "All");
                    for (k, (name, list)) in cats.iter().enumerate() {
                        ui.selectable_value(&mut d.category, k + 1, format!("{} ({})", name, list.len()));
                    }
                });
            });
            let query = d.search.trim().to_ascii_uppercase();
            let mut names: Vec<(&'static str, &'static str)> = cats
                .iter()
                .enumerate()
                .filter(|(k, _)| d.category == 0 || d.category == k + 1)
                .flat_map(|(_, (cat, list))| list.iter().map(move |n| (*n, *cat)))
                .filter(|(n, cat)| query.is_empty() || n.contains(&query) || cat.to_ascii_uppercase().contains(&query))
                .collect();
            names.sort();
            names.dedup_by_key(|(n, _)| *n);
            if d.selected.is_none_or(|s| !names.iter().any(|(n, _)| *n == s)) {
                d.selected = names.first().map(|(n, _)| *n);
            }
            ui.add_space(4.0);
            ui.label(RichText::new(format!("{} functions", names.len())).small().color(pal.header_text));
            egui::Frame::new().stroke(Stroke::new(1.0, pal.border)).fill(pal.cell_bg).inner_margin(4).show(ui, |ui| {
                egui::ScrollArea::vertical().min_scrolled_height(260.0).max_height(260.0).auto_shrink([false, false]).show(ui, |ui| {
                    for (name, cat) in &names {
                        ui.horizontal(|ui| {
                            let resp = ui.add(egui::Button::selectable(d.selected == Some(name), RichText::new(*name).monospace()).frame_when_inactive(false));
                            ui.label(RichText::new(*cat).small().color(pal.header_text));
                            if resp.clicked() {
                                d.selected = Some(name);
                            }
                            if resp.double_clicked() {
                                insert = Some(name);
                            }
                        });
                    }
                });
            });
            if let Some(s) = d.selected {
                ui.label(RichText::new(format!("{}(…)", s)).monospace().strong());
                hint(ui, pal, "Starts the formula in the active cell; type the arguments, then Enter.");
            }
            ui.add_space(8.0);
            let (ok, c) = buttons(ui, pal, "Insert");
            if ok {
                insert = d.selected;
            }
            cancel = c;
        });
        if let Some(name) = insert {
            self.insert_function_call(name);
            return true;
        }
        modal.should_close() || cancel
    }

    fn show_names(&mut self, d: &mut NameDialog, ctx: &egui::Context, pal: &Palette) -> bool {
        let mut close = false;
        let mut remove = None;
        let names = self.state.workbook.names();
        let modal = egui::Modal::new(Id::unique("name_manager")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.heading("Name Manager");
            ui.add_space(4.0);
            egui::Frame::new().stroke(Stroke::new(1.0, pal.border)).fill(pal.cell_bg).inner_margin(6).show(ui, |ui| {
                egui::ScrollArea::vertical().min_scrolled_height(160.0).max_height(160.0).auto_shrink([false, false]).show(ui, |ui| {
                    if names.is_empty() {
                        ui.label(RichText::new("No defined names yet. Add one below.").color(pal.header_text));
                    }
                    egui::Grid::new("names_grid").striped(true).num_columns(4).spacing([14.0, 4.0]).show(ui, |ui| {
                        if !names.is_empty() {
                            ui.label(RichText::new("Name").strong());
                            ui.label(RichText::new("Refers To").strong());
                            ui.label(RichText::new("Scope").strong());
                            ui.label("");
                            ui.end_row();
                        }
                        for n in &names {
                            ui.label(&n.name);
                            ui.add(egui::Label::new(RichText::new(format!("={}", n.refers_to)).monospace()).truncate());
                            ui.label(n.scope.as_deref().unwrap_or("Workbook"));
                            if ui.small_button("Delete").clicked() {
                                remove = Some(n.name.clone());
                            }
                            ui.end_row();
                        }
                    });
                });
            });
            ui.add_space(8.0);
            ui.label(RichText::new("New name").strong());
            egui::Grid::new("new_name").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Name:");
                let resp = ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(360.0).hint_text("e.g. TaxRate"));
                if d.focus_new {
                    resp.request_focus();
                    d.focus_new = false;
                }
                ui.end_row();
                ui.label("Refers to:");
                ui.add(egui::TextEdit::singleline(&mut d.refers).desired_width(360.0).hint_text(format!("blank: the selection ({})", d.selection)));
                ui.end_row();
            });
            error_line(ui, pal, &d.error);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let add = egui::Button::new(RichText::new("Add").color(pal.on_accent)).fill(pal.accent);
                if ui.add_enabled(!d.name.trim().is_empty(), add).clicked() {
                    let name = d.name.trim().to_string();
                    let refers = d.refers.trim().trim_start_matches('=').to_string();
                    let result = if refers.is_empty() { self.state.name_selection(&name) } else { self.state.define_name(&name, &refers) };
                    match result {
                        Ok(()) => {
                            d.name.clear();
                            d.refers.clear();
                            d.error = None;
                        }
                        Err(e) => d.error = Some(e),
                    }
                }
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        });
        if let Some(name) = remove
            && let Err(e) = self.state.delete_name(&name)
        {
            d.error = Some(e);
        }
        modal.should_close() || close
    }

    fn show_table(&mut self, d: &mut TableDialog, ctx: &egui::Context, pal: &Palette) -> bool {
        let mut ok = false;
        let mut cancel = false;
        let modal = egui::Modal::new(Id::unique("table_dialog")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading("Create Table");
            ui.add_space(4.0);
            ui.label(format!("Where is the data for your table?  {}", d.range));
            hint(ui, pal, "The first row holds the headers. Blank or repeated headers are filled in.");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Table name:");
                let resp = ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(f32::INFINITY));
                if d.focus {
                    resp.request_focus();
                    d.focus = false;
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    ok = true;
                }
            });
            error_line(ui, pal, &d.error);
            ui.add_space(8.0);
            let (o, c) = buttons(ui, pal, "OK");
            ok |= o;
            cancel = c;
        });
        if ok {
            match self.state.table_from_selection(d.name.trim()) {
                Ok(()) => return true,
                Err(e) => d.error = Some(e),
            }
        }
        modal.should_close() || cancel
    }

    fn show_about(&mut self, ctx: &egui::Context, pal: &Palette) -> bool {
        self.load_logo(ctx);
        let mut close = false;
        let modal = egui::Modal::new(Id::unique("about_dialog")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.vertical_centered(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(84.0), Sense::hover());
                ui.painter().rect_filled(rect, CornerRadius::same(16), Color32::from_rgb(252, 249, 242));
                if let Some(tex) = &self.logo {
                    ui.painter().image(tex.id(), rect.shrink(4.0), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                }
                ui.add_space(8.0);
                ui.label(RichText::new("PotatoSheet").size(22.0).strong().color(pal.chrome_text));
                ui.label(RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).color(pal.chrome_subtle));
                ui.add_space(8.0);
                ui.label("A spreadsheet written in Rust: real Excel and OpenDocument files, about 400 functions, SQL over your sheets, snapshots and diffs.");
                ui.add_space(6.0);
                ui.label(RichText::new("MIT licence · desktop app built with egui").small().color(pal.chrome_subtle));
                ui.add_space(10.0);
                if ui.add(egui::Button::new(RichText::new("OK").color(pal.on_accent)).fill(pal.accent).min_size(Vec2::new(90.0, 0.0))).clicked()
                    || ui.input(|i| i.key_pressed(Key::Enter))
                {
                    close = true;
                }
            });
        });
        modal.should_close() || close
    }
}

fn show_shortcuts(ctx: &egui::Context, pal: &Palette, custom: &[super::custom::Shortcut]) -> bool {
    let mut close = false;
    let modal = egui::Modal::new(Id::unique("shortcuts_dialog")).show(ctx, |ui| {
        ui.set_width(640.0);
        ui.heading("Keyboard Shortcuts");
        ui.add_space(6.0);
        egui::ScrollArea::vertical().max_height(440.0).show(ui, |ui| {
            ui.label(RichText::new("Your shortcuts").strong().size(14.0).color(pal.accent_strong));
            if custom.is_empty() {
                hint(ui, pal, "None yet. Add your own in the [shortcuts] section of the settings file (Options ▸ Edit settings file…).");
            } else {
                egui::Grid::new("custom_shortcuts").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                    for sc in custom {
                        let keys = ctx.format_shortcut(&egui::KeyboardShortcut::new(sc.mods, sc.key));
                        ui.label(RichText::new(keys).monospace().color(pal.chrome_text));
                        ui.label(sc.cmd.label());
                        ui.end_row();
                    }
                });
            }
            ui.add_space(10.0);
            ui.columns(2, |cols| {
                for (k, (section, keys)) in SHORTCUTS.iter().enumerate() {
                    let ui = &mut cols[k % 2];
                    ui.label(RichText::new(*section).strong().size(14.0).color(pal.accent_strong));
                    egui::Grid::new(("shortcut_grid", k)).num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                        for (key, what) in keys.iter() {
                            ui.label(RichText::new(keys_text(key)).monospace().color(pal.chrome_text));
                            ui.label(*what);
                            ui.end_row();
                        }
                    });
                    ui.add_space(10.0);
                }
            });
        });
        ui.add_space(6.0);
        if ui.add(egui::Button::new(RichText::new("Close").color(pal.on_accent)).fill(pal.accent)).clicked() {
            close = true;
        }
    });
    modal.should_close() || close
}

fn h_name(h: HAlign) -> &'static str {
    match h {
        HAlign::General => "General",
        HAlign::Left => "Left",
        HAlign::Center => "Center",
        HAlign::Right => "Right",
        HAlign::Justify => "Justify",
    }
}

fn v_name(v: VAlign) -> &'static str {
    match v {
        VAlign::Top => "Top",
        VAlign::Center => "Center",
        VAlign::Bottom => "Bottom",
    }
}

fn line_name(l: LineStyle) -> &'static str {
    match l {
        LineStyle::None => "None",
        LineStyle::Thin => "Thin",
        LineStyle::Medium => "Medium",
        LineStyle::Thick => "Thick",
        LineStyle::Dashed => "Dashed",
        LineStyle::Dotted => "Dotted",
        LineStyle::Double => "Double",
    }
}
