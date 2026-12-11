//! Windows for the Data tab: sort, remove duplicates, text to columns,
//! validation, conditional formatting, goal seek and pivot tables, plus
//! the filter and list drop-downs shown on the grid. They collect choices
//! and call `AppState`; all the work happens there.

use eframe::egui::{self, Color32, Id, Order, Pos2, RichText};
use potatosheet::app::{cell_name, col_label, filter_ticks, AppState};
use potatosheet::formula::ast::Bounds;
use potatosheet::model::address::parse_a1;
use potatosheet::model::rules::{
    CellStyle, CfRule, Compare, CondFormat, Criterion, ErrorStyle, FilterOp, Rgb, ScalePoint, TextTest, Validation,
    ValidationKind,
};
use potatosheet::tools::condfmt::preset_scale;
use potatosheet::tools::pivot::{Agg, PivotSpec, ValueField};
use potatosheet::tools::sort::{guess_header, SortKey};
use potatosheet::tools::text_columns::Split;
use potatosheet::tools::validate::limit_text;

use super::Palette;

/// Column choices for a block of data: header text when there are headers.
fn column_names(state: &AppState, b: Bounds, header: bool) -> Vec<(u32, String)> {
    (b.c0..=b.c1)
        .map(|c| {
            let h = state.workbook.value(&state.sheet_name, c, b.r0).display();
            let name = if header && !h.is_empty() { h } else { format!("Column {}", col_label(c)) };
            (c, name)
        })
        .collect()
}

fn range_text(b: Bounds) -> String {
    format!("{}:{}", cell_name(b.c0, b.r0), cell_name(b.c1, b.r1))
}

/// OK / Cancel row. Returns (ok, cancel).
pub(super) fn buttons(ui: &mut egui::Ui, pal: &Palette, ok: &str) -> (bool, bool) {
    let mut out = (false, false);
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let b = egui::Button::new(RichText::new(ok).color(pal.on_accent)).fill(pal.accent);
        out.0 = ui.add(b).clicked();
        out.1 = ui.button("Cancel").clicked();
    });
    out
}

pub(super) fn error_line(ui: &mut egui::Ui, pal: &Palette, error: &Option<String>) {
    if let Some(e) = error {
        ui.label(RichText::new(e).color(pal.error_text));
    }
}

pub(super) fn hint(ui: &mut egui::Ui, pal: &Palette, text: &str) {
    ui.label(RichText::new(text).small().color(pal.header_text));
}

fn combo<T: PartialEq + Copy>(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, value: &mut T, options: &[(T, &str)], width: f32) {
    let shown = options.iter().find(|(v, _)| v == value).map_or("", |(_, l)| *l);
    egui::ComboBox::from_id_salt(id).selected_text(shown).width(width).show_ui(ui, |ui| {
        for (v, label) in options {
            ui.selectable_value(value, *v, *label);
        }
    });
}

/// A rule limit as typed back into a text box (`"x"` → x, `A1` → =A1).
fn editable_limit(f: &str) -> String {
    let t = f.trim();
    if t.is_empty() {
        return String::new();
    }
    if let Some(inner) = t.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return inner.replace("\"\"", "\"");
    }
    if t.parse::<f64>().is_ok() { t.to_string() } else { format!("={}", t) }
}

// ===================================================================== sort

pub struct SortDialog {
    bounds: Bounds,
    header: bool,
    keys: Vec<(u32, bool)>,
    error: Option<String>,
}

impl SortDialog {
    pub fn new(state: &AppState) -> Self {
        let bounds = state.data_range();
        let header = guess_header(&state.workbook, &state.sheet_name, bounds);
        let col = state.cursor_col.clamp(bounds.c0, bounds.c1);
        SortDialog { bounds, header, keys: vec![(col, false)], error: None }
    }

    fn show(&mut self, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
        let names = column_names(state, self.bounds, self.header);
        let mut close = false;
        egui::Modal::new(Id::unique("sort_dialog")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading("Sort");
            hint(ui, pal, &format!("Range {}", range_text(self.bounds)));
            ui.checkbox(&mut self.header, "My data has headers");
            ui.add_space(4.0);
            let mut remove = None;
            let n = self.keys.len();
            for (i, (col, desc)) in self.keys.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(if i == 0 { "Sort by  " } else { "Then by" });
                    let options: Vec<(u32, &str)> = names.iter().map(|(c, n)| (*c, n.as_str())).collect();
                    combo(ui, ("sort_col", i), col, &options, 160.0);
                    combo(ui, ("sort_dir", i), desc, &[(false, "A → Z / smallest first"), (true, "Z → A / largest first")], 170.0);
                    if n > 1 && ui.small_button("✕").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                self.keys.remove(i);
            }
            if self.keys.len() < 6 && ui.button("+ Add level").clicked() {
                self.keys.push((self.bounds.c0, false));
            }
            error_line(ui, pal, &self.error);
            let (ok, cancel) = buttons(ui, pal, "Sort");
            if ok {
                let keys = self.keys.iter().map(|&(col, descending)| SortKey { col, descending }).collect();
                match state.sort_data(keys, Some(self.header)) {
                    Ok(()) => close = true,
                    Err(e) => self.error = Some(e),
                }
            }
            close |= cancel;
        });
        close
    }
}

// =========================================================== remove duplicates

pub struct DedupeDialog {
    bounds: Bounds,
    header: bool,
    checked: Vec<bool>,
    error: Option<String>,
}

impl DedupeDialog {
    pub fn new(state: &AppState) -> Self {
        let bounds = state.data_range();
        let header = guess_header(&state.workbook, &state.sheet_name, bounds);
        DedupeDialog { bounds, header, checked: vec![true; bounds.width() as usize], error: None }
    }

    fn show(&mut self, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
        let names = column_names(state, self.bounds, self.header);
        let mut close = false;
        egui::Modal::new(Id::unique("dedupe_dialog")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading("Remove duplicates");
            hint(ui, pal, &format!("Rows of {} that match in the ticked columns are removed; the first stays.", range_text(self.bounds)));
            ui.checkbox(&mut self.header, "My data has headers");
            ui.horizontal(|ui| {
                if ui.small_button("Select all").clicked() {
                    self.checked.iter_mut().for_each(|c| *c = true);
                }
                if ui.small_button("Unselect all").clicked() {
                    self.checked.iter_mut().for_each(|c| *c = false);
                }
            });
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                for (i, (_, name)) in names.iter().enumerate() {
                    ui.checkbox(&mut self.checked[i], name);
                }
            });
            error_line(ui, pal, &self.error);
            let (ok, cancel) = buttons(ui, pal, "Remove duplicates");
            if ok {
                let cols: Vec<u32> = names.iter().zip(&self.checked).filter(|(_, c)| **c).map(|((col, _), _)| *col).collect();
                if cols.is_empty() {
                    self.error = Some("Tick at least one column".into());
                } else {
                    match state.remove_duplicates(cols, Some(self.header)) {
                        Ok(_) => close = true,
                        Err(e) => self.error = Some(e),
                    }
                }
            }
            close |= cancel;
        });
        close
    }
}

// =========================================================== text to columns

pub struct SplitDialog {
    fixed: bool,
    comma: bool,
    tab: bool,
    semicolon: bool,
    space: bool,
    other: String,
    merge: bool,
    breaks: String,
    error: Option<String>,
}

impl SplitDialog {
    pub fn new() -> Self {
        SplitDialog {
            fixed: false,
            comma: true,
            tab: false,
            semicolon: false,
            space: false,
            other: String::new(),
            merge: false,
            breaks: String::new(),
            error: None,
        }
    }

    fn split(&self) -> Result<Split, String> {
        if self.fixed {
            let mut breaks = Vec::new();
            for part in self.breaks.split([',', ' ']).filter(|s| !s.is_empty()) {
                breaks.push(part.trim().parse::<usize>().map_err(|_| format!("'{}' is not a position", part))?);
            }
            if breaks.is_empty() {
                return Err("Give the positions to split at, e.g. 4, 7".into());
            }
            breaks.sort_unstable();
            breaks.dedup();
            return Ok(Split::Fixed(breaks));
        }
        let mut delimiters = Vec::new();
        for (on, ch) in [(self.comma, ','), (self.tab, '\t'), (self.semicolon, ';'), (self.space, ' ')] {
            if on {
                delimiters.push(ch);
            }
        }
        delimiters.extend(self.other.chars().filter(|c| !c.is_whitespace()));
        if delimiters.is_empty() {
            return Err("Choose at least one delimiter".into());
        }
        Ok(Split::Delimited { delimiters, merge: self.merge, qualifier: Some('"') })
    }

    fn show(&mut self, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
        let mut close = false;
        egui::Modal::new(Id::unique("split_dialog")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("Text to columns");
            hint(ui, pal, &format!("Splits column {} into the columns to its right.", col_label(state.cursor_col)));
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.fixed, false, "Delimited");
                ui.radio_value(&mut self.fixed, true, "Fixed width");
            });
            if self.fixed {
                ui.horizontal(|ui| {
                    ui.label("Split before characters");
                    ui.add(egui::TextEdit::singleline(&mut self.breaks).hint_text("4, 7").desired_width(120.0));
                });
            } else {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.comma, "Comma");
                    ui.checkbox(&mut self.tab, "Tab");
                    ui.checkbox(&mut self.semicolon, "Semicolon");
                    ui.checkbox(&mut self.space, "Space");
                });
                ui.horizontal(|ui| {
                    ui.label("Other");
                    ui.add(egui::TextEdit::singleline(&mut self.other).desired_width(60.0));
                });
                ui.checkbox(&mut self.merge, "Treat consecutive delimiters as one");
                hint(ui, pal, "Text in \"quotes\" is never split.");
            }
            error_line(ui, pal, &self.error);
            let (ok, cancel) = buttons(ui, pal, "Split");
            if ok {
                match self.split().and_then(|s| state.text_to_columns(s)) {
                    Ok(()) => close = true,
                    Err(e) => self.error = Some(e),
                }
            }
            close |= cancel;
        });
        close
    }
}

// ================================================================ validation

pub struct ValidationDialog {
    kind: ValidationKind,
    compare: Compare,
    first: String,
    second: String,
    allow_blank: bool,
    dropdown: bool,
    input_title: String,
    input_message: String,
    style: ErrorStyle,
    error_title: String,
    error_message: String,
    error: Option<String>,
}

impl ValidationDialog {
    pub fn new(state: &AppState) -> Self {
        match state.validation_here() {
            Some(v) => ValidationDialog {
                kind: v.kind,
                compare: v.compare,
                first: match v.kind {
                    ValidationKind::List => {
                        let t = v.formula1.trim();
                        match t.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                            Some(inner) => inner.replace("\"\"", "\""),
                            None => format!("={}", t),
                        }
                    }
                    ValidationKind::Custom => format!("={}", v.formula1),
                    _ => editable_limit(&v.formula1),
                },
                second: editable_limit(&v.formula2),
                allow_blank: v.allow_blank,
                dropdown: v.dropdown,
                input_title: v.input_title,
                input_message: v.input_message,
                style: v.error_style,
                error_title: v.error_title,
                error_message: v.error_message,
                error: None,
            },
            None => ValidationDialog {
                kind: ValidationKind::WholeNumber,
                compare: Compare::Between,
                first: String::new(),
                second: String::new(),
                allow_blank: true,
                dropdown: true,
                input_title: String::new(),
                input_message: String::new(),
                style: ErrorStyle::Stop,
                error_title: String::new(),
                error_message: String::new(),
                error: None,
            },
        }
    }

    fn rule(&self) -> Validation {
        let mut v = Validation::new(Vec::new(), self.kind);
        v.compare = self.compare;
        match self.kind {
            ValidationKind::List => {
                v.formula1 = match self.first.trim().strip_prefix('=') {
                    Some(f) => f.to_string(),
                    None => {
                        let items: Vec<&str> = self.first.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
                        Validation::list_literal(&items)
                    }
                };
            }
            ValidationKind::Custom => v.formula1 = self.first.trim().trim_start_matches('=').to_string(),
            ValidationKind::Any => {}
            _ => {
                v.formula1 = if self.first.trim().is_empty() { String::new() } else { limit_text(&self.first) };
                v.formula2 = if self.second.trim().is_empty() { String::new() } else { limit_text(&self.second) };
            }
        }
        v.allow_blank = self.allow_blank;
        v.dropdown = self.dropdown;
        v.input_title = self.input_title.clone();
        v.input_message = self.input_message.clone();
        v.error_style = self.style;
        v.error_title = self.error_title.clone();
        v.error_message = self.error_message.clone();
        v
    }

    fn show(&mut self, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
        let mut close = false;
        egui::Modal::new(Id::unique("validation_dialog")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading("Data validation");
            hint(ui, pal, &format!("For {}", state.selection_ref()));
            egui::Grid::new("validation_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Allow");
                let kinds: Vec<(ValidationKind, &str)> = ValidationKind::ALL.iter().map(|k| (*k, k.label())).collect();
                combo(ui, "val_kind", &mut self.kind, &kinds, 180.0);
                ui.end_row();
                if self.kind.uses_compare() {
                    ui.label("Data");
                    let ops: Vec<(Compare, &str)> = Compare::ALL.iter().map(|c| (*c, c.label())).collect();
                    combo(ui, "val_cmp", &mut self.compare, &ops, 180.0);
                    ui.end_row();
                    let (a, b) = match self.kind {
                        ValidationKind::Date => ("Start date", "End date"),
                        ValidationKind::Time => ("Start time", "End time"),
                        _ if self.compare.needs_two() => ("Minimum", "Maximum"),
                        _ => ("Value", ""),
                    };
                    ui.label(if self.compare.needs_two() { a } else { "Value" });
                    ui.add(egui::TextEdit::singleline(&mut self.first).hint_text("number, date or =formula").desired_width(220.0));
                    ui.end_row();
                    if self.compare.needs_two() {
                        ui.label(b);
                        ui.add(egui::TextEdit::singleline(&mut self.second).desired_width(220.0));
                        ui.end_row();
                    }
                } else if self.kind == ValidationKind::List {
                    ui.label("Source");
                    ui.add(egui::TextEdit::singleline(&mut self.first).hint_text("Yes, No, Maybe   or   =$A$1:$A$9").desired_width(220.0));
                    ui.end_row();
                } else if self.kind == ValidationKind::Custom {
                    ui.label("Formula");
                    ui.add(egui::TextEdit::singleline(&mut self.first).hint_text("=COUNTIF($A:$A,A1)=1").desired_width(220.0));
                    ui.end_row();
                }
            });
            ui.checkbox(&mut self.allow_blank, "Ignore blank");
            if self.kind == ValidationKind::List {
                ui.checkbox(&mut self.dropdown, "In-cell drop-down");
            }
            ui.collapsing("Input message", |ui| {
                ui.add(egui::TextEdit::singleline(&mut self.input_title).hint_text("Title").desired_width(300.0));
                ui.add(egui::TextEdit::multiline(&mut self.input_message).hint_text("Shown when the cell is selected").desired_rows(2).desired_width(300.0));
            });
            ui.collapsing("Error alert", |ui| {
                combo(
                    ui,
                    "val_style",
                    &mut self.style,
                    &[(ErrorStyle::Stop, "Stop — refuse the entry"), (ErrorStyle::Warning, "Warning — ask"), (ErrorStyle::Information, "Information — allow and tell")],
                    240.0,
                );
                ui.add(egui::TextEdit::singleline(&mut self.error_title).hint_text("Title").desired_width(300.0));
                ui.add(egui::TextEdit::multiline(&mut self.error_message).hint_text("Message").desired_rows(2).desired_width(300.0));
            });
            error_line(ui, pal, &self.error);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let b = egui::Button::new(RichText::new("OK").color(pal.on_accent)).fill(pal.accent);
                if ui.add(b).clicked() {
                    let result = if self.kind == ValidationKind::Any && self.input_message.is_empty() {
                        state.clear_validation();
                        Ok(())
                    } else {
                        state.add_validation(self.rule())
                    };
                    match result {
                        Ok(()) => close = true,
                        Err(e) => self.error = Some(e),
                    }
                }
                if ui.button("Clear all").on_hover_text("Remove validation from the selection").clicked() {
                    state.clear_validation();
                    close = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        close
    }
}

// ===================================================== conditional formatting

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FormatKind {
    CellValue,
    Text,
    TopBottom,
    Average,
    Duplicates,
    Blanks,
    Errors,
    Formula,
    Scale,
    Bar,
}

pub struct FormatDialog {
    manage: bool,
    kind: FormatKind,
    compare: Compare,
    first: String,
    second: String,
    text_test: TextTest,
    text: String,
    rank: u32,
    percent: bool,
    bottom: bool,
    above: bool,
    unique: bool,
    blanks: bool,
    formula: String,
    scale: &'static str,
    bar: Rgb,
    preset: &'static str,
    style: CellStyle,
    stop: bool,
    error: Option<String>,
}

const PRESETS: [(&str, &str); 6] = [
    ("red", "Light red fill, dark red text"),
    ("yellow", "Yellow fill, dark yellow text"),
    ("green", "Green fill, dark green text"),
    ("redfill", "Light red fill"),
    ("redtext", "Red text"),
    ("custom", "Custom format…"),
];

impl FormatDialog {
    pub fn new(manage: bool) -> Self {
        FormatDialog {
            manage,
            kind: FormatKind::CellValue,
            compare: Compare::Greater,
            first: String::new(),
            second: String::new(),
            text_test: TextTest::Contains,
            text: String::new(),
            rank: 10,
            percent: false,
            bottom: false,
            above: true,
            unique: false,
            blanks: true,
            formula: String::new(),
            scale: "gyr",
            bar: [0x63, 0x8E, 0xC6],
            preset: "red",
            style: CellStyle { fill: Some([0xFF, 0xC7, 0xCE]), text: Some([0x9C, 0x00, 0x06]), ..CellStyle::default() },
            stop: false,
            error: None,
        }
    }

    /// Start the dialog on one kind of rule (from the ribbon menu).
    pub fn with_kind(kind_name: &str) -> Self {
        let mut d = FormatDialog::new(false);
        d.kind = match kind_name {
            "text" => FormatKind::Text,
            "top" => FormatKind::TopBottom,
            "average" => FormatKind::Average,
            "duplicates" => FormatKind::Duplicates,
            "blanks" => FormatKind::Blanks,
            "errors" => FormatKind::Errors,
            "formula" => FormatKind::Formula,
            "scale" => FormatKind::Scale,
            "bar" => FormatKind::Bar,
            _ => FormatKind::CellValue,
        };
        d
    }

    fn rule(&self) -> Result<CfRule, String> {
        Ok(match self.kind {
            FormatKind::CellValue => {
                if self.first.trim().is_empty() || (self.compare.needs_two() && self.second.trim().is_empty()) {
                    return Err("Give the value to compare with".into());
                }
                CfRule::CellValue {
                    compare: self.compare,
                    formula1: limit_text(&self.first),
                    formula2: if self.compare.needs_two() { limit_text(&self.second) } else { String::new() },
                }
            }
            FormatKind::Text => CfRule::Text { test: self.text_test, text: self.text.clone() },
            FormatKind::TopBottom => CfRule::Top { rank: self.rank.max(1), percent: self.percent, bottom: self.bottom },
            FormatKind::Average => CfRule::Average { above: self.above, equal: false, std_dev: 0 },
            FormatKind::Duplicates => CfRule::Duplicates { unique: self.unique },
            FormatKind::Blanks => CfRule::Blanks(self.blanks),
            FormatKind::Errors => CfRule::Errors(true),
            FormatKind::Formula => {
                let f = self.formula.trim().trim_start_matches('=');
                if f.is_empty() {
                    return Err("Give a formula, e.g. =$B2>100".into());
                }
                CfRule::Formula(f.to_string())
            }
            FormatKind::Scale => CfRule::ColorScale(preset_scale(self.scale).expect("known scale")),
            FormatKind::Bar => CfRule::DataBar { color: self.bar, min: ScalePoint::Min, max: ScalePoint::Max },
        })
    }

    fn show(&mut self, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
        let mut close = false;
        egui::Modal::new(Id::unique("format_dialog")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading("Conditional formatting");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.manage, false, "New rule");
                ui.selectable_value(&mut self.manage, true, "Rules here");
            });
            ui.separator();
            if self.manage {
                close = self.manage_ui(ui, state, pal);
                return;
            }
            hint(ui, pal, &format!("For {}", state.selection_ref()));
            let kinds = [
                (FormatKind::CellValue, "Cell value is…"),
                (FormatKind::Text, "Text that…"),
                (FormatKind::TopBottom, "Top / bottom items"),
                (FormatKind::Average, "Above / below average"),
                (FormatKind::Duplicates, "Duplicate / unique values"),
                (FormatKind::Blanks, "Blank / non-blank cells"),
                (FormatKind::Errors, "Cells with errors"),
                (FormatKind::Formula, "Use a formula"),
                (FormatKind::Scale, "Colour scale"),
                (FormatKind::Bar, "Data bar"),
            ];
            combo(ui, "cf_kind", &mut self.kind, &kinds, 240.0);
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| match self.kind {
                FormatKind::CellValue => {
                    let ops: Vec<(Compare, &str)> = Compare::ALL.iter().map(|c| (*c, c.label())).collect();
                    combo(ui, "cf_cmp", &mut self.compare, &ops, 170.0);
                    ui.add(egui::TextEdit::singleline(&mut self.first).desired_width(90.0));
                    if self.compare.needs_two() {
                        ui.label("and");
                        ui.add(egui::TextEdit::singleline(&mut self.second).desired_width(90.0));
                    }
                }
                FormatKind::Text => {
                    combo(
                        ui,
                        "cf_text",
                        &mut self.text_test,
                        &[(TextTest::Contains, "contains"), (TextTest::NotContains, "does not contain"), (TextTest::BeginsWith, "begins with"), (TextTest::EndsWith, "ends with")],
                        150.0,
                    );
                    ui.add(egui::TextEdit::singleline(&mut self.text).desired_width(160.0));
                }
                FormatKind::TopBottom => {
                    combo(ui, "cf_tb", &mut self.bottom, &[(false, "Top"), (true, "Bottom")], 80.0);
                    ui.add(egui::DragValue::new(&mut self.rank).range(1..=1000));
                    ui.checkbox(&mut self.percent, "%");
                }
                FormatKind::Average => combo(ui, "cf_avg", &mut self.above, &[(true, "Above average"), (false, "Below average")], 160.0),
                FormatKind::Duplicates => combo(ui, "cf_dup", &mut self.unique, &[(false, "Duplicate values"), (true, "Unique values")], 160.0),
                FormatKind::Blanks => combo(ui, "cf_blank", &mut self.blanks, &[(true, "Blank cells"), (false, "Cells with data")], 160.0),
                FormatKind::Errors => {
                    ui.label("Cells showing #DIV/0!, #N/A and other errors");
                }
                FormatKind::Formula => {
                    ui.add(egui::TextEdit::singleline(&mut self.formula).hint_text("=$B2>100  (written for the first cell)").desired_width(300.0));
                }
                FormatKind::Scale => combo(
                    ui,
                    "cf_scale",
                    &mut self.scale,
                    &[("gyr", "Red → yellow → green"), ("ryg", "Green → yellow → red"), ("wg", "White → green"), ("wr", "White → red")],
                    200.0,
                ),
                FormatKind::Bar => {
                    ui.label("Bar colour");
                    ui.color_edit_button_srgb(&mut self.bar);
                }
            });
            if !matches!(self.kind, FormatKind::Scale | FormatKind::Bar) {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Format with");
                    let before = self.preset;
                    combo(ui, "cf_preset", &mut self.preset, &PRESETS, 230.0);
                    if self.preset != before && self.preset != "custom" {
                        self.style = CellStyle::preset(self.preset).unwrap_or_default();
                    }
                });
                if self.preset == "custom" {
                    style_editor(ui, &mut self.style);
                }
                ui.checkbox(&mut self.stop, "Stop if true (skip rules below this one)");
            }
            error_line(ui, pal, &self.error);
            let (ok, cancel) = buttons(ui, pal, "Add rule");
            if ok {
                let style = if matches!(self.kind, FormatKind::Scale | FormatKind::Bar) { CellStyle::default() } else { self.style };
                match self.rule().and_then(|rule| {
                    let mut f = CondFormat::new(Vec::new(), rule, style);
                    f.stop_if_true = self.stop;
                    state.add_cond_format(f)
                }) {
                    Ok(()) => close = true,
                    Err(e) => self.error = Some(e),
                }
            }
            close |= cancel;
        });
        close
    }

    fn manage_ui(&mut self, ui: &mut egui::Ui, state: &mut AppState, pal: &Palette) -> bool {
        let here = state.cond_formats_here();
        if here.is_empty() {
            hint(ui, pal, "No rules touch the selection.");
        }
        let mut remove = None;
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            for (i, f) in &here {
                ui.horizontal(|ui| {
                    let (fill, text) = (f.style.fill.unwrap_or([255, 255, 255]), f.style.text.unwrap_or([30, 30, 30]));
                    let sample = RichText::new(" AaBb ")
                        .background_color(Color32::from_rgb(fill[0], fill[1], fill[2]))
                        .color(Color32::from_rgb(text[0], text[1], text[2]));
                    ui.label(if f.rule.is_graded() { RichText::new(" ▤ ") } else { sample });
                    let ranges: Vec<String> = f.ranges.iter().map(|b| range_text(*b)).collect();
                    ui.label(format!("{}  ·  {}", f.rule.describe(), ranges.join(", ")));
                    if ui.small_button("Delete").clicked() {
                        remove = Some(*i);
                    }
                });
            }
        });
        if let Some(i) = remove {
            state.remove_cond_format(i);
        }
        ui.add_space(8.0);
        let mut close = false;
        ui.horizontal(|ui| {
            if ui.button("Clear rules from selection").clicked() {
                state.clear_cond_formats();
            }
            if ui.button("Close").clicked() {
                close = true;
            }
        });
        close
    }
}

fn style_editor(ui: &mut egui::Ui, style: &mut CellStyle) {
    ui.horizontal(|ui| {
        let mut has_fill = style.fill.is_some();
        if ui.checkbox(&mut has_fill, "Fill").changed() {
            style.fill = has_fill.then_some([0xFF, 0xEB, 0x9C]);
        }
        if let Some(c) = style.fill.as_mut() {
            ui.color_edit_button_srgb(c);
        }
        let mut has_text = style.text.is_some();
        if ui.checkbox(&mut has_text, "Text").changed() {
            style.text = has_text.then_some([0x9C, 0x00, 0x06]);
        }
        if let Some(c) = style.text.as_mut() {
            ui.color_edit_button_srgb(c);
        }
    });
    ui.horizontal(|ui| {
        ui.checkbox(&mut style.bold, "Bold");
        ui.checkbox(&mut style.italic, "Italic");
        ui.checkbox(&mut style.underline, "Underline");
        ui.checkbox(&mut style.strike, "Strikethrough");
    });
}

// ================================================================ goal seek

pub struct GoalDialog {
    set: String,
    target: String,
    change: String,
    error: Option<String>,
}

impl GoalDialog {
    pub fn new(state: &AppState) -> Self {
        let (c, r) = state.cursor();
        GoalDialog { set: cell_name(c, r), target: String::new(), change: String::new(), error: None }
    }

    fn show(&mut self, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
        let mut close = false;
        egui::Modal::new(Id::unique("goal_dialog")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading("Goal Seek");
            egui::Grid::new("goal_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Set cell");
                ui.add(egui::TextEdit::singleline(&mut self.set).desired_width(120.0));
                ui.end_row();
                ui.label("To value");
                ui.add(egui::TextEdit::singleline(&mut self.target).desired_width(120.0));
                ui.end_row();
                ui.label("By changing cell");
                ui.add(egui::TextEdit::singleline(&mut self.change).desired_width(120.0));
                ui.end_row();
            });
            error_line(ui, pal, &self.error);
            let (ok, cancel) = buttons(ui, pal, "Seek");
            if ok {
                let cell = |t: &str| parse_a1(&t.trim().replace('$', "").to_ascii_uppercase()).map(|a| (a.col, a.row)).ok_or_else(|| format!("'{}' is not a cell", t.trim()));
                let result = (|| {
                    let set = cell(&self.set)?;
                    let change = cell(&self.change)?;
                    let target: f64 = self.target.trim().parse().map_err(|_| "The target must be a number".to_string())?;
                    state.goal_seek(set, target, change)
                })();
                match result {
                    Ok(_) => close = true,
                    Err(e) => self.error = Some(e),
                }
            }
            close |= cancel;
        });
        close
    }
}

// ==================================================================== pivot

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    None,
    Row,
    Column,
    Value(Agg),
}

pub struct PivotDialog {
    bounds: Bounds,
    roles: Vec<Role>,
    totals: bool,
    new_sheet: bool,
    dest: String,
    error: Option<String>,
}

impl PivotDialog {
    pub fn new(state: &AppState) -> Self {
        let bounds = state.data_range();
        PivotDialog { bounds, roles: vec![Role::None; bounds.width() as usize], totals: true, new_sheet: true, dest: String::new(), error: None }
    }

    fn show(&mut self, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
        let names = column_names(state, self.bounds, true);
        let mut close = false;
        egui::Modal::new(Id::unique("pivot_dialog")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading("PivotTable");
            hint(ui, pal, &format!("From {} (first row = field names)", range_text(self.bounds)));
            let mut roles: Vec<(Role, String)> = vec![(Role::None, "—".into()), (Role::Row, "Rows".into()), (Role::Column, "Columns".into())];
            roles.extend(Agg::ALL.iter().map(|a| (Role::Value(*a), format!("Values: {}", a.label()))));
            let options: Vec<(Role, &str)> = roles.iter().map(|(r, l)| (*r, l.as_str())).collect();
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                egui::Grid::new("pivot_grid").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                    for (i, (_, name)) in names.iter().enumerate() {
                        ui.label(name);
                        combo(ui, ("pivot_role", i), &mut self.roles[i], &options, 180.0);
                        ui.end_row();
                    }
                });
            });
            ui.checkbox(&mut self.totals, "Grand totals");
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.new_sheet, true, "New sheet");
                ui.radio_value(&mut self.new_sheet, false, "This sheet at");
                ui.add_enabled(!self.new_sheet, egui::TextEdit::singleline(&mut self.dest).hint_text("H1").desired_width(70.0));
            });
            error_line(ui, pal, &self.error);
            let (ok, cancel) = buttons(ui, pal, "Create");
            if ok {
                let mut spec = PivotSpec {
                    source_sheet: state.sheet_name.clone(),
                    source: self.bounds,
                    rows: Vec::new(),
                    columns: Vec::new(),
                    values: Vec::new(),
                    filters: Vec::new(),
                    grand_totals: self.totals,
                };
                for ((col, _), role) in names.iter().zip(&self.roles) {
                    match role {
                        Role::None => {}
                        Role::Row => spec.rows.push(*col),
                        Role::Column => spec.columns.push(*col),
                        Role::Value(agg) => spec.values.push(ValueField { col: *col, agg: *agg }),
                    }
                }
                let dest = if self.new_sheet {
                    Ok(None)
                } else {
                    parse_a1(&self.dest.trim().to_ascii_uppercase())
                        .map(|a| Some((state.sheet_name.clone(), a.col, a.row)))
                        .ok_or_else(|| "Give a cell for the table, e.g. H1".to_string())
                };
                match dest.and_then(|d| state.create_pivot(spec, d)) {
                    Ok(_) => close = true,
                    Err(e) => self.error = Some(e),
                }
            }
            close |= cancel;
        });
        close
    }
}

// =========================================================== dialog switch

pub enum DataDialog {
    Sort(SortDialog),
    Dedupe(DedupeDialog),
    Split(SplitDialog),
    Validation(ValidationDialog),
    Format(FormatDialog),
    Goal(GoalDialog),
    Pivot(PivotDialog),
    Chart(super::charts::ChartDialog),
    Script(super::script_dialog::ScriptDialog),
}

impl DataDialog {
    /// Draw the open window. Returns `true` when it should close.
    pub fn show(&mut self, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
        match self {
            DataDialog::Sort(d) => d.show(state, ctx, pal),
            DataDialog::Dedupe(d) => d.show(state, ctx, pal),
            DataDialog::Split(d) => d.show(state, ctx, pal),
            DataDialog::Validation(d) => d.show(state, ctx, pal),
            DataDialog::Format(d) => d.show(state, ctx, pal),
            DataDialog::Goal(d) => d.show(state, ctx, pal),
            DataDialog::Pivot(d) => d.show(state, ctx, pal),
            DataDialog::Chart(d) => d.show(state, ctx, pal),
            DataDialog::Script(d) => d.show(state, ctx, pal),
        }
    }
}

// ======================================================= grid drop-downs

/// The menu under a filter button.
pub struct FilterPopup {
    pub col: u32,
    pub at: Pos2,
    values: Vec<(String, bool)>,
    blanks: Option<bool>,
    search: String,
    op: FilterOp,
    text: String,
    error: Option<String>,
    /// Drawn at least once: the click that opened it is not a click outside.
    shown: bool,
}

impl FilterPopup {
    pub fn new(state: &AppState, col: u32, at: Pos2) -> Option<Self> {
        let filter = state.filter()?;
        let (values, blanks) = state.filter_values(col);
        let (values, blanks) = filter_ticks(&filter, col, &values, blanks);
        let (op, text) = match filter.criteria.get(&col) {
            Some(Criterion::Custom { first, .. }) => first.clone(),
            _ => (FilterOp::Contains, String::new()),
        };
        Some(FilterPopup { col, at, values, blanks, search: String::new(), op, text, error: None, shown: false })
    }

    /// Draw the menu. Returns `true` when it should close.
    pub fn show(&mut self, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
        let mut close = false;
        let area = egui::Area::new(Id::unique("filter_popup")).order(Order::Foreground).fixed_pos(self.at).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(250.0);
                if ui.button("↑ Sort A → Z").clicked() {
                    close = true;
                    let _ = state.sort_data(vec![SortKey { col: self.col, descending: false }], Some(true));
                }
                if ui.button("↓ Sort Z → A").clicked() {
                    close = true;
                    let _ = state.sort_data(vec![SortKey { col: self.col, descending: true }], Some(true));
                }
                ui.separator();
                if ui.button(format!("Clear filter from column {}", col_label(self.col))).clicked() {
                    close = true;
                    let _ = state.set_filter(self.col, None);
                }
                ui.collapsing("Condition", |ui| {
                    ui.horizontal(|ui| {
                        let ops: Vec<(FilterOp, &str)> = FilterOp::ALL.iter().map(|o| (*o, o.label())).collect();
                        combo(ui, "flt_op", &mut self.op, &ops, 120.0);
                        ui.add(egui::TextEdit::singleline(&mut self.text).desired_width(80.0));
                    });
                    ui.horizontal(|ui| {
                        if ui.small_button("Apply").clicked() {
                            close = true;
                            let c = Criterion::Custom { first: (self.op, self.text.clone()), second: None };
                            if let Err(e) = state.set_filter(self.col, Some(c)) {
                                self.error = Some(e);
                                close = false;
                            }
                        }
                        for (label, crit) in [
                            ("Top 10", Criterion::Top { count: 10.0, percent: false, bottom: false }),
                            ("Above avg", Criterion::Average { above: true }),
                        ] {
                            if ui.small_button(label).clicked() {
                                close = true;
                                let _ = state.set_filter(self.col, Some(crit));
                            }
                        }
                    });
                });
                ui.separator();
                ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search").desired_width(f32::INFINITY));
                let needle = self.search.to_lowercase();
                let all = self.values.iter().all(|(_, t)| *t) && self.blanks.unwrap_or(true);
                let mut select_all = all;
                if ui.checkbox(&mut select_all, "(Select all)").changed() {
                    self.values.iter_mut().for_each(|(_, t)| *t = select_all);
                    if let Some(b) = self.blanks.as_mut() {
                        *b = select_all;
                    }
                }
                egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                    for (text, ticked) in self.values.iter_mut().filter(|(t, _)| needle.is_empty() || t.to_lowercase().contains(&needle)).take(500) {
                        ui.checkbox(ticked, text.as_str());
                    }
                    if let Some(b) = self.blanks.as_mut() {
                        ui.checkbox(b, "(Blanks)");
                    }
                });
                if let Some(e) = &self.error {
                    ui.label(RichText::new(e).color(pal.error_text));
                }
                ui.horizontal(|ui| {
                    let ok = egui::Button::new(RichText::new("OK").color(pal.on_accent)).fill(pal.accent);
                    if ui.add(ok).clicked() {
                        close = true;
                        let everything = self.values.iter().all(|(_, t)| *t) && self.blanks.unwrap_or(true);
                        let crit = (!everything).then(|| Criterion::Values {
                            shown: self.values.iter().filter(|(_, t)| *t).map(|(s, _)| s.clone()).collect(),
                            blanks: self.blanks.unwrap_or(false),
                        });
                        let _ = state.set_filter(self.col, crit);
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
        });
        // A click elsewhere closes it.
        let clicked_outside =
            self.shown && ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer() && !ctx.any_popup_open();
        self.shown = true;
        close || clicked_outside || ctx.input(|i| i.key_pressed(egui::Key::Escape))
    }
}

/// The drop-down of a list validation rule.
pub struct ListPopup {
    col: u32,
    row: u32,
    at: Pos2,
    items: Vec<String>,
    shown: bool,
}

impl ListPopup {
    pub fn new(col: u32, row: u32, at: Pos2, items: Vec<String>) -> Self {
        ListPopup { col, row, at, items, shown: false }
    }

    /// Draw the list. Returns `true` when it should close.
    pub fn show(&mut self, state: &mut AppState, ctx: &egui::Context) -> bool {
        let mut close = false;
        let area = egui::Area::new(Id::unique("list_popup")).order(Order::Foreground).fixed_pos(self.at).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_min_width(140.0);
                egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                    for item in &self.items {
                        if ui.selectable_label(false, item).clicked() {
                            state.select_cell(self.col, self.row);
                            state.set_cell_text(self.col, self.row, item);
                            close = true;
                        }
                    }
                });
            });
        });
        let clicked_outside = self.shown && ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer();
        self.shown = true;
        close || clicked_outside || ctx.input(|i| i.key_pressed(egui::Key::Escape))
    }
}
