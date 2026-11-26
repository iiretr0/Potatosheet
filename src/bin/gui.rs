use std::path::PathBuf;

use eframe::egui::{
    self, Align, Color32, ColorImage, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind,
    TextureHandle, TextureOptions, Vec2, Visuals,
};
use potatosheet::formula::eval::Value;
use potatosheet::io::{
    load_sheet_csv_from_file, load_spreadsheet_from_file, save_sheet_csv_to_file, ExportMode,
};
use potatosheet::sheet::Workbook;
use potatosheet::ui::AppState;

const LOGO_PNG_BYTES: &[u8] = include_bytes!("../../assets/potatosheet2.png");

const EXCEL_GREEN: Color32 = Color32::from_rgb(33, 115, 70);
const EXCEL_GREEN_DARK: Color32 = Color32::from_rgb(24, 92, 55);
const EXCEL_GREEN_LIGHT: Color32 = Color32::from_rgb(210, 236, 220);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExcelTheme {
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RibbonTab {
    Home,
    Formulas,
    View,
}

struct ExcelPalette {
    title_bg: Color32,
    ribbon_bg: Color32,
    ribbon_border: Color32,
    button_bg: Color32,
    button_hover_bg: Color32,
    formula_bg: Color32,
    header_bg: Color32,
    header_active_bg: Color32,
    header_text: Color32,
    header_active_text: Color32,
    cell_bg: Color32,
    cell_text: Color32,
    grid_line: Color32,
    tab_bar_bg: Color32,
    tab_inactive_bg: Color32,
    tab_active_bg: Color32,
    error_text: Color32,
}

impl ExcelTheme {
    fn palette(self) -> ExcelPalette {
        match self {
            ExcelTheme::Light => ExcelPalette {
                title_bg: EXCEL_GREEN,
                ribbon_bg: Color32::from_rgb(243, 242, 241),
                ribbon_border: Color32::from_rgb(214, 214, 214),
                button_bg: Color32::WHITE,
                button_hover_bg: Color32::from_rgb(232, 243, 236),
                formula_bg: Color32::WHITE,
                header_bg: Color32::from_rgb(243, 243, 243),
                header_active_bg: Color32::from_rgb(210, 236, 220),
                header_text: Color32::from_rgb(75, 75, 75),
                header_active_text: EXCEL_GREEN,
                cell_bg: Color32::WHITE,
                cell_text: Color32::from_rgb(28, 28, 28),
                grid_line: Color32::from_rgb(212, 212, 212),
                tab_bar_bg: Color32::from_rgb(238, 238, 238),
                tab_inactive_bg: Color32::from_rgb(226, 226, 226),
                tab_active_bg: Color32::WHITE,
                error_text: Color32::from_rgb(196, 43, 28),
            },
            ExcelTheme::Dark => ExcelPalette {
                title_bg: EXCEL_GREEN_DARK,
                ribbon_bg: Color32::from_rgb(43, 43, 43),
                ribbon_border: Color32::from_rgb(64, 64, 64),
                button_bg: Color32::from_rgb(56, 56, 56),
                button_hover_bg: Color32::from_rgb(42, 78, 58),
                formula_bg: Color32::from_rgb(31, 31, 31),
                header_bg: Color32::from_rgb(48, 48, 48),
                header_active_bg: Color32::from_rgb(30, 72, 49),
                header_text: Color32::from_rgb(205, 205, 205),
                header_active_text: Color32::from_rgb(105, 224, 152),
                cell_bg: Color32::from_rgb(26, 26, 26),
                cell_text: Color32::from_rgb(238, 238, 238),
                grid_line: Color32::from_rgb(58, 58, 58),
                tab_bar_bg: Color32::from_rgb(36, 36, 36),
                tab_inactive_bg: Color32::from_rgb(48, 48, 48),
                tab_active_bg: Color32::from_rgb(26, 26, 26),
                error_text: Color32::from_rgb(255, 118, 108),
            },
        }
    }

    fn apply_visuals(self, ctx: &egui::Context, pal: &ExcelPalette) {
        let mut visuals = match self {
            ExcelTheme::Light => Visuals::light(),
            ExcelTheme::Dark => Visuals::dark(),
        };

        visuals.panel_fill = pal.ribbon_bg;
        visuals.window_fill = pal.ribbon_bg;
        visuals.extreme_bg_color = pal.formula_bg;
        visuals.faint_bg_color = pal.header_bg;

        visuals.widgets.noninteractive.bg_fill = pal.ribbon_bg;
        visuals.widgets.noninteractive.weak_bg_fill = pal.ribbon_bg;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, pal.ribbon_border);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, pal.cell_text);

        visuals.widgets.inactive.bg_fill = pal.button_bg;
        visuals.widgets.inactive.weak_bg_fill = pal.button_bg;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, pal.ribbon_border);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, pal.cell_text);

        visuals.widgets.hovered.bg_fill = pal.button_hover_bg;
        visuals.widgets.hovered.weak_bg_fill = pal.button_hover_bg;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, EXCEL_GREEN);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, pal.cell_text);

        visuals.widgets.active.bg_fill = EXCEL_GREEN;
        visuals.widgets.active.weak_bg_fill = EXCEL_GREEN;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0, EXCEL_GREEN_DARK);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);

        visuals.selection.bg_fill = EXCEL_GREEN_LIGHT.linear_multiply(0.65);
        visuals.selection.stroke = Stroke::new(1.5, EXCEL_GREEN);

        ctx.set_visuals(visuals);
    }
}

struct PotatoExcelApp {
    selection_anchor: (u32, u32),
    selection_end: (u32, u32),
    is_dragging: bool,
    state: AppState,
    theme: ExcelTheme,
    applied_theme: Option<ExcelTheme>,
    logo_texture: Option<TextureHandle>,
    ribbon_tab: RibbonTab,
    formula_input: String,
    last_selected: (u32, u32),
    inline_editing: bool,
    request_formula_focus: bool,
    request_inline_focus: bool,
    file_path_input: String,
    new_sheet_name: String,
    show_gridlines: bool,
    col_width: f32,
    row_height: f32,
    visible_cols: u32,
    visible_rows: u32,
}

impl PotatoExcelApp {
    fn selected_range(&self) -> ((u32, u32), (u32, u32)) {
        let (a_col, a_row) = self.selection_anchor;
        let (e_col, e_row) = self.selection_end;
        (
            (a_col.min(e_col), a_row.min(e_row)),
            (a_col.max(e_col), a_row.max(e_row)),
        )
    }

    fn has_multi_selection(&self) -> bool {
        self.selection_anchor != self.selection_end
    }

    fn set_single_selection(&mut self, col: u32, row: u32) {
        if self.inline_editing {
            self.commit_edit();
        }
        let c = col.min(9999);
        let r = row.min(9999);
        self.selection_anchor = (c, r);
        self.selection_end = (c, r);
        self.state.cursor_col = c;
        self.state.cursor_row = r;
        self.sync_selection();
    }

    fn clear_selected_range(&mut self) {
        let ((min_c, min_r), (max_c, max_r)) = self.selected_range();
        let sheet_name = self.state.sheet_name.clone();
        let mut count = 0usize;
        let sheet = self.state.workbook.get_or_create_sheet(&sheet_name);
        for r in min_r..=max_r {
            for c in min_c..=max_c {
                sheet.clear_cell(c, r);
                count += 1;
            }
        }
        self.formula_input = self
            .state
            .raw_cell_text(self.state.cursor_col, self.state.cursor_row);
        self.state.status_message = if count == 1 {
            "Cleared 1 cell".to_string()
        } else {
            format!("Cleared {} cells", count)
        };
    }

    fn selection_stats(&self) -> Option<(usize, f64, f64)> {
        let ((min_c, min_r), (max_c, max_r)) = self.selected_range();
        let mut count = 0usize;
        let mut sum = 0.0;
        for r in min_r..=max_r {
            for c in min_c..=max_c {
                if let Ok(Value::Number(n)) =
                    self.state.workbook.evaluate_cell(Some(&self.state.sheet_name), c, r)
                {
                    if n.is_finite() {
                        count += 1;
                        sum += n;
                    }
                }
            }
        }
        if count > 0 {
            Some((count, sum, sum / count as f64))
        } else {
            None
        }
    }
    fn new(workbook: Workbook, sheet_name: String) -> Self {
        let state = AppState::new(workbook, sheet_name);
        let formula_input = state.raw_cell_text(state.cursor_col, state.cursor_row);
        Self {
            selection_anchor: (0, 0),
            selection_end: (0, 0),
            is_dragging: false,
            state,
            theme: ExcelTheme::Light,
            applied_theme: None,
            logo_texture: None,
            ribbon_tab: RibbonTab::Home,
            formula_input,
            last_selected: (0, 0),
            inline_editing: false,
            request_formula_focus: false,
            request_inline_focus: false,
            file_path_input: "sheet.csv".to_string(),
            new_sheet_name: String::new(),
            show_gridlines: true,
            col_width: 96.0,
            row_height: 24.0,
            visible_cols: 26,
            visible_rows: 60,
        }
    }

    fn ensure_logo_texture(&mut self, ctx: &egui::Context) {
        if self.logo_texture.is_none() {
            if let Ok(icon) = eframe::icon_data::from_png_bytes(LOGO_PNG_BYTES) {
                let image = ColorImage::from_rgba_unmultiplied(
                    [icon.width as usize, icon.height as usize],
                    &icon.rgba,
                );
                self.logo_texture = Some(ctx.load_texture(
                    "potatosheet_logo",
                    image,
                    TextureOptions::LINEAR,
                ));
            }
        }
    }

    fn sync_selection(&mut self) {
        let current = (self.state.cursor_col, self.state.cursor_row);
        if current != self.last_selected {
            self.last_selected = current;
            self.inline_editing = false;
            self.formula_input = self.state.raw_cell_text(current.0, current.1);
        }
    }

    fn select_cell(&mut self, col: u32, row: u32) {
        if self.inline_editing {
            self.commit_edit();
        }
        self.state.cursor_col = col.min(9999);
        self.state.cursor_row = row.min(9999);
        self.sync_selection();
    }

    fn start_inline_edit(&mut self, initial_char: Option<char>) {
        self.inline_editing = true;
        self.request_inline_focus = true;
        if let Some(ch) = initial_char {
            self.formula_input = ch.to_string();
        } else {
            self.formula_input = self
                .state
                .raw_cell_text(self.state.cursor_col, self.state.cursor_row);
        }
    }

    fn commit_edit(&mut self) {
        let col = self.state.cursor_col;
        let row = self.state.cursor_row;
        let sheet = self.state.workbook.get_or_create_sheet(&self.state.sheet_name);
        if self.formula_input.trim().is_empty() {
            sheet.clear_cell(col, row);
        } else {
            sheet.set_raw_text(col, row, &self.formula_input);
        }
        self.inline_editing = false;
        self.formula_input = self.state.raw_cell_text(col, row);
        self.state.status_message = "Ready".to_string();
    }

    fn cancel_edit(&mut self) {
        self.inline_editing = false;
        self.formula_input = self
            .state
            .raw_cell_text(self.state.cursor_col, self.state.cursor_row);
        self.state.status_message = "Edit cancelled".to_string();
    }

    fn insert_formula_template(&mut self, template: &str) {
        self.formula_input = template.to_string();
        self.inline_editing = false;
        self.request_formula_focus = true;
    }

    fn handle_grid_keyboard(&mut self, ui: &egui::Ui) {
        if self.inline_editing || ui.ctx().egui_wants_keyboard_input() {
            return;
        }

        let mut d_col = 0i32;
        let mut d_row = 0i32;
        let mut start_edit = false;
        let mut clear_cell = false;
        let mut typed_char: Option<char> = None;

        ui.input(|i| {
            if i.key_pressed(egui::Key::ArrowLeft) {
                d_col -= 1;
            }
            if i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::Tab) {
                d_col += 1;
            }
            if i.key_pressed(egui::Key::ArrowUp) {
                d_row -= 1;
            }
            if i.key_pressed(egui::Key::ArrowDown) {
                d_row += 1;
            }
            if i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::F2) {
                start_edit = true;
            }
            if i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace) {
                clear_cell = true;
            }
            for event in &i.events {
                if let egui::Event::Text(text) = event {
                    if let Some(ch) = text.chars().next() {
                        if !ch.is_control() {
                            typed_char = Some(ch);
                        }
                    }
                }
            }
        });

        if d_col != 0 || d_row != 0 {
            let next_col = self.state.cursor_col.saturating_add_signed(d_col);
            let next_row = self.state.cursor_row.saturating_add_signed(d_row);
            self.select_cell(next_col, next_row);
        } else if clear_cell {
            self.state.clear_current_cell();
            self.formula_input.clear();
        } else if let Some(ch) = typed_char {
            self.start_inline_edit(Some(ch));
        } else if start_edit {
            self.start_inline_edit(None);
        }
    }

    fn render_top_logo(&mut self, ui: &mut egui::Ui) {
        self.ensure_logo_texture(ui.ctx());
        if let Some(tex) = &self.logo_texture {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, CornerRadius::same(5), Color32::from_rgb(252, 249, 242));
            painter.image(
                tex.id(),
                rect.shrink(2.0),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
            ui.painter()
                .rect_filled(rect, CornerRadius::same(5), Color32::WHITE);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "P",
                FontId::proportional(13.0),
                EXCEL_GREEN,
            );
        }
    }

    fn render_title_and_ribbon(&mut self, ui: &mut egui::Ui, pal: &ExcelPalette) {
        egui::Frame::new()
            .fill(pal.title_bg)
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    self.render_top_logo(ui);
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new("PotatoSheet")
                            .strong()
                            .size(15.0)
                            .color(Color32::WHITE),
                    );
                    ui.label(
                        egui::RichText::new(format!("—  {}", self.file_path_input))
                            .size(13.0)
                            .color(Color32::from_rgb(225, 243, 232)),
                    );

                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let theme_label = match self.theme {
                            ExcelTheme::Light => "Dark Mode",
                            ExcelTheme::Dark => "Light Mode",
                        };
                        if ui.button(theme_label).clicked() {
                            self.theme = match self.theme {
                                ExcelTheme::Light => ExcelTheme::Dark,
                                ExcelTheme::Dark => ExcelTheme::Light,
                            };
                        }
                    });
                });
            });

        egui::Frame::new()
            .fill(pal.ribbon_bg)
            .inner_margin(egui::Margin::symmetric(12, 5))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    for (tab, label) in [
                        (RibbonTab::Home, "Home"),
                        (RibbonTab::Formulas, "Formulas"),
                        (RibbonTab::View, "View"),
                    ] {
                        let is_active = self.ribbon_tab == tab;
                        let text = egui::RichText::new(label)
                            .size(13.5)
                            .color(if is_active {
                                pal.header_active_text
                            } else {
                                pal.header_text
                            });
                        let text = if is_active { text.strong() } else { text };
                        let resp = ui.add(egui::Button::new(text).frame(false));
                        if is_active {
                            let underline = Rect::from_min_max(
                                Pos2::new(resp.rect.left(), resp.rect.bottom() + 2.0),
                                Pos2::new(resp.rect.right(), resp.rect.bottom() + 4.0),
                            );
                            ui.painter().rect_filled(underline, 0.0, EXCEL_GREEN);
                        }
                        if resp.clicked() {
                            self.ribbon_tab = tab;
                        }
                    }
                });
            });

        egui::Frame::new()
            .fill(pal.ribbon_bg)
            .stroke(Stroke::new(1.0, pal.ribbon_border))
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    match self.ribbon_tab {
                        RibbonTab::Home => {
                            ui.label(egui::RichText::new("File:").color(pal.header_text));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.file_path_input)
                                    .desired_width(140.0),
                            );
                            if ui.button("Open CSV").clicked() {
                                let path = PathBuf::from(self.file_path_input.trim());
                                match load_sheet_csv_from_file(
                                    &mut self.state.workbook,
                                    &self.state.sheet_name,
                                    &path,
                                ) {
                                    Ok(()) => {
                                        self.state.file_path = Some(path.clone());
                                        self.formula_input = self.state.raw_cell_text(
                                            self.state.cursor_col,
                                            self.state.cursor_row,
                                        );
                                        self.state.status_message =
                                            format!("Opened {}", path.display());
                                    }
                                    Err(err) => self.state.status_message = err,
                                }
                            }
                            if ui.button("Save Raw").clicked() {
                                let path = PathBuf::from(self.file_path_input.trim());
                                match save_sheet_csv_to_file(
                                    &self.state.workbook,
                                    &self.state.sheet_name,
                                    &path,
                                    ExportMode::Raw,
                                ) {
                                    Ok(()) => {
                                        self.state.file_path = Some(path.clone());
                                        self.state.status_message =
                                            format!("Saved {} (Raw)", path.display());
                                    }
                                    Err(err) => self.state.status_message = err,
                                }
                            }
                            if ui.button("Save Evaluated").clicked() {
                                let path = PathBuf::from(self.file_path_input.trim());
                                match save_sheet_csv_to_file(
                                    &self.state.workbook,
                                    &self.state.sheet_name,
                                    &path,
                                    ExportMode::Evaluated,
                                ) {
                                    Ok(()) => {
                                        self.state.file_path = Some(path.clone());
                                        self.state.status_message =
                                            format!("Saved {} (Evaluated)", path.display());
                                    }
                                    Err(err) => self.state.status_message = err,
                                }
                            }

                            ui.separator();

                            if ui.button("Clear Cell").clicked() {
                                self.state.clear_current_cell();
                                self.formula_input.clear();
                            }
                            if ui.button("AutoSum (Σ)").clicked() {
                                let col_str = col_label(self.state.cursor_col);
                                let end_row = self.state.cursor_row.max(1);
                                self.insert_formula_template(&format!(
                                    "=SUM({}1:{}{})",
                                    col_str, col_str, end_row
                                ));
                            }
                        }
                        RibbonTab::Formulas => {
                            ui.label(
                                egui::RichText::new("Insert Function:").color(pal.header_text),
                            );
                            for (label, tmpl) in [
                                ("SUM", "=SUM(A1:A10)"),
                                ("AVERAGE", "=AVERAGE(A1:A10)"),
                                ("COUNT", "=COUNT(A1:A10)"),
                                ("MIN", "=MIN(A1:A10)"),
                                ("MAX", "=MAX(A1:A10)"),
                                ("IF", "=IF(A1>0, \"Yes\", \"No\")"),
                                ("ROUND", "=ROUND(A1, 2)"),
                                ("CONCATENATE", "=CONCATENATE(A1, \" \", B1)"),
                            ] {
                                if ui.button(label).clicked() {
                                    self.insert_formula_template(tmpl);
                                }
                            }
                        }
                        RibbonTab::View => {
                            ui.checkbox(&mut self.show_gridlines, "Show Gridlines");
                            ui.separator();
                            ui.label(
                                egui::RichText::new("Column Width:").color(pal.header_text),
                            );
                            ui.add(egui::Slider::new(&mut self.col_width, 60.0..=180.0));
                            ui.separator();
                            ui.label(egui::RichText::new("Columns:").color(pal.header_text));
                            ui.add(egui::DragValue::new(&mut self.visible_cols).range(10..=100));
                            ui.label(egui::RichText::new("Rows:").color(pal.header_text));
                            ui.add(egui::DragValue::new(&mut self.visible_rows).range(20..=250));
                        }
                    }
                });
            });
    }

    fn render_formula_bar(&mut self, ui: &mut egui::Ui, pal: &ExcelPalette) {
        egui::Frame::new()
            .fill(pal.formula_bg)
            .stroke(Stroke::new(1.0, pal.ribbon_border))
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let coord = format!(
                        "{}{}",
                        col_label(self.state.cursor_col),
                        self.state.cursor_row + 1
                    );
                    egui::Frame::new()
                        .fill(pal.header_bg)
                        .stroke(Stroke::new(1.0, pal.grid_line))
                        .inner_margin(egui::Margin::symmetric(10, 3))
                        .show(ui, |ui| {
                            ui.set_min_width(54.0);
                            ui.label(
                                egui::RichText::new(coord)
                                    .strong()
                                    .monospace()
                                    .color(pal.cell_text),
                            );
                        });

                    if ui
                        .add_enabled(
                            self.inline_editing,
                            egui::Button::new(egui::RichText::new("✕").color(pal.error_text))
                                .frame(false),
                        )
                        .clicked()
                    {
                        self.cancel_edit();
                    }
                    if ui
                        .add(
                            egui::Button::new(egui::RichText::new("✓").color(EXCEL_GREEN))
                                .frame(false),
                        )
                        .clicked()
                    {
                        self.commit_edit();
                    }

                    ui.label(
                        egui::RichText::new("fx")
                            .italics()
                            .strong()
                            .size(14.0)
                            .color(pal.header_text),
                    );
                    ui.separator();

                    let available = ui.available_width();
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.formula_input)
                            .desired_width(available)
                            .frame(egui::Frame::NONE)
                            .hint_text("Enter value or formula (e.g. =SUM(A1:B2))"),
                    );

                    if self.request_formula_focus {
                        resp.request_focus();
                        self.request_formula_focus = false;
                    }

                    if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        self.cancel_edit();
                        resp.surrender_focus();
                    }
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        self.commit_edit();
                    }
                });
            });
    }

    fn render_grid(&mut self, ui: &mut egui::Ui, pal: &ExcelPalette) {
        let row_num_width = 46.0;
        let header_height = 24.0;
        let col_width = self.col_width;
        let row_height = self.row_height;
        let visible_cols = self.visible_cols;
        let visible_rows = self.visible_rows;

        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;

                ui.horizontal(|ui| {
                    let (corner_rect, _) = ui.allocate_exact_size(
                        Vec2::new(row_num_width, header_height),
                        Sense::hover(),
                    );
                    let painter = ui.painter_at(corner_rect);
                    painter.rect_filled(corner_rect, 0.0, pal.header_bg);
                    painter.rect_stroke(
                        corner_rect,
                        0.0,
                        Stroke::new(1.0, pal.grid_line),
                        StrokeKind::Inside,
                    );

                    for col in 0..visible_cols {
                        let is_active_col = col == self.state.cursor_col;
                        let (rect, resp) = ui.allocate_exact_size(
                            Vec2::new(col_width, header_height),
                            Sense::click(),
                        );
                        if resp.clicked() {
                            self.select_cell(col, 0);
                        }
                        let painter = ui.painter_at(rect);
                        painter.rect_filled(
                            rect,
                            0.0,
                            if is_active_col {
                                pal.header_active_bg
                            } else {
                                pal.header_bg
                            },
                        );
                        painter.rect_stroke(
                            rect,
                            0.0,
                            Stroke::new(1.0, pal.grid_line),
                            StrokeKind::Inside,
                        );
                        if is_active_col {
                            let bottom_bar = Rect::from_min_max(
                                Pos2::new(rect.left(), rect.bottom() - 2.0),
                                rect.max,
                            );
                            painter.rect_filled(bottom_bar, 0.0, EXCEL_GREEN);
                        }
                        painter.text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            col_label(col),
                            FontId::proportional(12.5),
                            if is_active_col {
                                pal.header_active_text
                            } else {
                                pal.header_text
                            },
                        );
                    }
                });

                for row in 0..visible_rows {
                    let is_active_row = row == self.state.cursor_row;
                    ui.horizontal(|ui| {
                        let (row_rect, row_resp) = ui.allocate_exact_size(
                            Vec2::new(row_num_width, row_height),
                            Sense::click(),
                        );
                        if row_resp.clicked() {
                            self.select_cell(0, row);
                        }
                        let painter = ui.painter_at(row_rect);
                        painter.rect_filled(
                            row_rect,
                            0.0,
                            if is_active_row {
                                pal.header_active_bg
                            } else {
                                pal.header_bg
                            },
                        );
                        painter.rect_stroke(
                            row_rect,
                            0.0,
                            Stroke::new(1.0, pal.grid_line),
                            StrokeKind::Inside,
                        );
                        if is_active_row {
                            let right_bar = Rect::from_min_max(
                                Pos2::new(row_rect.right() - 2.0, row_rect.top()),
                                row_rect.max,
                            );
                            painter.rect_filled(right_bar, 0.0, EXCEL_GREEN);
                        }
                        painter.text(
                            row_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            (row + 1).to_string(),
                            FontId::proportional(12.0),
                            if is_active_row {
                                pal.header_active_text
                            } else {
                                pal.header_text
                            },
                        );

                        let ((min_c, min_r), (max_c, max_r)) = self.selected_range();

                        for col in 0..visible_cols {
                            let is_selected =
                                col == self.state.cursor_col && row == self.state.cursor_row;
                            let in_range =
                                col >= min_c && col <= max_c && row >= min_r && row <= max_r;

                            if is_selected && self.inline_editing {
                                let (edit_rect, _) = ui.allocate_exact_size(
                                    Vec2::new(col_width, row_height),
                                    Sense::hover(),
                                );
                                ui.painter().rect_filled(edit_rect, 0.0, pal.cell_bg);
                                ui.painter().rect_stroke(
                                    edit_rect,
                                    0.0,
                                    Stroke::new(2.0, EXCEL_GREEN),
                                    StrokeKind::Inside,
                                );

                                let mut child_ui = ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(edit_rect.shrink2(Vec2::new(4.0, 2.0))),
                                );
                                let edit_resp = child_ui.add(
                                    egui::TextEdit::singleline(&mut self.formula_input)
                                        .frame(egui::Frame::NONE)
                                        .desired_width(col_width - 8.0),
                                );
                                if self.request_inline_focus {
                                    edit_resp.request_focus();
                                    self.request_inline_focus = false;
                                }
                                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                    self.cancel_edit();
                                } else if edit_resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                {
                                    self.commit_edit();
                                }
                                continue;
                            }

                            let (cell_rect, resp) = ui.allocate_exact_size(
                                Vec2::new(col_width, row_height),
                                Sense::click_and_drag(),
                            );
                            if resp.double_clicked() {
                                self.select_cell(col, row);
                                self.start_inline_edit(None);
                            } else if resp.clicked() || resp.drag_started() {
                                self.select_cell(col, row);
                                self.is_dragging = true;
                            }
                            if self.is_dragging && resp.hovered() {
                                self.selection_end = (col, row);
                                self.state.cursor_col = col;
                                self.state.cursor_row = row;
                            }

                            let eval_res = self.state.workbook.evaluate_cell(
                                Some(&self.state.sheet_name),
                                col,
                                row,
                            );

                            let (display, align, text_color) = match &eval_res {
                                Ok(Value::Number(_)) => (
                                    self.state.cell_display(col, row),
                                    egui::Align2::RIGHT_CENTER,
                                    pal.cell_text,
                                ),
                                Ok(Value::Boolean(_)) => (
                                    self.state.cell_display(col, row),
                                    egui::Align2::CENTER_CENTER,
                                    pal.cell_text,
                                ),
                                Ok(Value::Empty) => (
                                    String::new(),
                                    egui::Align2::LEFT_CENTER,
                                    pal.cell_text,
                                ),
                                Ok(_) => (
                                    self.state.cell_display(col, row),
                                    egui::Align2::LEFT_CENTER,
                                    pal.cell_text,
                                ),
                                Err(_) => (
                                    self.state.cell_display(col, row),
                                    egui::Align2::LEFT_CENTER,
                                    pal.error_text,
                                ),
                            };

                            let painter = ui.painter_at(cell_rect);
                            painter.rect_filled(cell_rect, 0.0, pal.cell_bg);

                            if in_range && !is_selected {
                                painter.rect_filled(
                                    cell_rect,
                                    0.0,
                                    EXCEL_GREEN_LIGHT.linear_multiply(0.35),
                                );
                            }

                            if self.show_gridlines {
                                painter.rect_stroke(
                                    cell_rect,
                                    0.0,
                                    Stroke::new(1.0, pal.grid_line),
                                    StrokeKind::Inside,
                                );
                            }

                            if !display.is_empty() {
                                let text_pos = match align {
                                    egui::Align2::RIGHT_CENTER => {
                                        Pos2::new(cell_rect.right() - 6.0, cell_rect.center().y)
                                    }
                                    egui::Align2::CENTER_CENTER => cell_rect.center(),
                                    _ => Pos2::new(cell_rect.left() + 6.0, cell_rect.center().y),
                                };
                                painter.text(
                                    text_pos,
                                    align,
                                    display,
                                    FontId::proportional(13.0),
                                    text_color,
                                );
                            }

                            if in_range {
                                let edge = Stroke::new(1.5, EXCEL_GREEN);
                                if row == min_r {
                                    painter.line_segment(
                                        [cell_rect.left_top(), cell_rect.right_top()],
                                        edge,
                                    );
                                }
                                if row == max_r {
                                    painter.line_segment(
                                        [cell_rect.left_bottom(), cell_rect.right_bottom()],
                                        edge,
                                    );
                                }
                                if col == min_c {
                                    painter.line_segment(
                                        [cell_rect.left_top(), cell_rect.left_bottom()],
                                        edge,
                                    );
                                }
                                if col == max_c {
                                    painter.line_segment(
                                        [cell_rect.right_top(), cell_rect.right_bottom()],
                                        edge,
                                    );
                                }
                            }

                            if is_selected {
                                painter.rect_stroke(
                                    cell_rect,
                                    0.0,
                                    Stroke::new(2.0, EXCEL_GREEN),
                                    StrokeKind::Inside,
                                );
                            }

                            if col == max_c && row == max_r {
                                let handle = Rect::from_center_size(
                                    Pos2::new(cell_rect.right() - 2.0, cell_rect.bottom() - 2.0),
                                    Vec2::splat(6.0),
                                );
                                painter.rect_filled(handle, 0.0, EXCEL_GREEN);
                                painter.rect_stroke(
                                    handle,
                                    0.0,
                                    Stroke::new(1.0, Color32::WHITE),
                                    StrokeKind::Outside,
                                );
                            }
                        }
                    });
                }
            });
        if !ui.input(|i| i.pointer.primary_down()) {
            self.is_dragging = false;
        }
    }

    fn render_sheet_tabs_and_status(&mut self, ui: &mut egui::Ui, pal: &ExcelPalette) {
        egui::Frame::new()
            .fill(pal.tab_bar_bg)
            .stroke(Stroke::new(1.0, pal.ribbon_border))
            .inner_margin(egui::Margin::symmetric(8, 3))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let sheet_names = self.state.workbook.sheet_names();
                    for name in sheet_names {
                        let is_active = name == self.state.sheet_name;
                        let fill = if is_active {
                            pal.tab_active_bg
                        } else {
                            pal.tab_inactive_bg
                        };
                        let text = if is_active {
                            egui::RichText::new(&name).strong().color(pal.header_active_text)
                        } else {
                            egui::RichText::new(&name).color(pal.header_text)
                        };

                        let resp = egui::Frame::new()
                            .fill(fill)
                            .stroke(Stroke::new(1.0, pal.grid_line))
                            .inner_margin(egui::Margin::symmetric(12, 3))
                            .show(ui, |ui| ui.add(egui::Label::new(text).sense(Sense::click())))
                            .inner;

                        if is_active {
                            let bar = Rect::from_min_max(
                                Pos2::new(resp.rect.left() - 10.0, resp.rect.bottom() + 1.0),
                                Pos2::new(resp.rect.right() + 10.0, resp.rect.bottom() + 3.0),
                            );
                            ui.painter().rect_filled(bar, 0.0, EXCEL_GREEN);
                        }

                        if resp.clicked() && !is_active {
                            if self.state.workbook.set_active_sheet(&name).is_ok() {
                                self.state.sheet_name = name;
                                self.inline_editing = false;
                                self.formula_input = self
                                    .state
                                    .raw_cell_text(self.state.cursor_col, self.state.cursor_row);
                            }
                        }
                    }

                    ui.add_space(6.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_sheet_name)
                            .desired_width(90.0)
                            .hint_text("New sheet"),
                    );
                    if ui.button("⊕").on_hover_text("Add Sheet").clicked()
                        && !self.new_sheet_name.trim().is_empty()
                    {
                        let name = self.new_sheet_name.trim().to_string();
                        let _ = self.state.workbook.get_or_create_sheet(&name);
                        if self.state.workbook.set_active_sheet(&name).is_ok() {
                            self.state.sheet_name = name;
                            self.inline_editing = false;
                            self.formula_input = self
                                .state
                                .raw_cell_text(self.state.cursor_col, self.state.cursor_row);
                        }
                        self.new_sheet_name.clear();
                    }
                });
            });

        egui::Frame::new()
            .fill(pal.title_bg)
            .inner_margin(egui::Margin::symmetric(10, 3))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let mode = if self.inline_editing {
                        "EDIT"
                    } else {
                        "READY"
                    };
                    ui.label(
                        egui::RichText::new(mode)
                            .strong()
                            .size(11.5)
                            .color(Color32::WHITE),
                    );
                    ui.label(
                        egui::RichText::new(format!("|  {}", self.state.status_message))
                            .size(11.5)
                            .color(EXCEL_GREEN_LIGHT),
                    );

                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let cell_val = self
                            .state
                            .cell_display(self.state.cursor_col, self.state.cursor_row);
                        let summary = if cell_val.is_empty() {
                            "100%".to_string()
                        } else {
                            format!("Value: {}   |   100%", cell_val)
                        };
                        ui.label(
                            egui::RichText::new(summary)
                                .size(11.5)
                                .color(Color32::WHITE),
                        );
                    });
                });
            });
    }
}

impl eframe::App for PotatoExcelApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let pal = self.theme.palette();
        if self.applied_theme != Some(self.theme) {
            self.theme.apply_visuals(ui.ctx(), &pal);
            self.applied_theme = Some(self.theme);
        }

        self.sync_selection();
        self.handle_grid_keyboard(ui);

        egui::Panel::top("excel_top_chrome")
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                self.render_title_and_ribbon(ui, &pal);
                self.render_formula_bar(ui, &pal);
            });

        egui::Panel::bottom("excel_bottom_chrome")
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                self.render_sheet_tabs_and_status(ui, &pal);
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.cell_bg))
            .show(ui, |ui| {
                self.render_grid(ui, &pal);
            });
    }
}

fn col_label(col: u32) -> String {
    let mut out = String::new();
    let mut n = col + 1;
    while n > 0 {
        let rem = (n - 1) % 26;
        out.insert(0, (b'A' + rem as u8) as char);
        n = (n - 1) / 26;
    }
    out
}

fn main() -> eframe::Result<()> {
    let icon_data = eframe::icon_data::from_png_bytes(LOGO_PNG_BYTES).ok();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("PotatoSheet")
        .with_inner_size([1180.0, 760.0]);
    if let Some(ref icon) = icon_data {
        viewport = viewport.with_icon(icon.clone());
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "PotatoSheet",
        options,
        Box::new(|_cc| {
            Ok(Box::new(PotatoExcelApp::new(
                Workbook::new(),
                "Sheet1".to_string(),
            )))
        }),
    )
}