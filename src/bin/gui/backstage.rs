//! The File view ("backstage"): a full-window page with a coloured menu on
//! the left, for starting, opening, saving and exporting workbooks.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Id, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};
use potatosheet::io::FileFormat;

use super::commands::Cmd;
use super::icons::{self, Icon, Ink};
use super::recent;
use super::templates::{BLANK_COLOR, TEMPLATES};
use super::{ink, FileMode, Palette, Pending, PotatoApp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackPage {
    Home,
    New,
    Open,
    Info,
    SaveAs,
    Export,
}

/// Figures for the Info page, kept until the workbook changes.
pub struct BookStats {
    generation: u64,
    sheets: usize,
    hidden_sheets: usize,
    cells: usize,
    formulas: usize,
    names: usize,
    tables: usize,
}

/// Show `path` in the system's file manager.
pub fn reveal(path: &Path, status: &mut String) {
    let result = if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg("-R").arg(path).spawn()
    } else if cfg!(target_os = "windows") {
        std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(path.parent().unwrap_or(Path::new("."))).spawn()
    };
    if let Err(e) = result {
        *status = format!("Could not open the file's folder: {}", e);
    }
}

/// "Good morning" and so on, by the local clock where it can be read.
fn greeting() -> &'static str {
    static GREETING: OnceLock<&'static str> = OnceLock::new();
    GREETING.get_or_init(|| {
        let hour = if cfg!(unix) {
            std::process::Command::new("date")
                .arg("+%H")
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .and_then(|s| s.trim().parse::<u32>().ok())
        } else {
            None
        };
        match hour {
            Some(5..=11) => "Good morning",
            Some(12..=17) => "Good afternoon",
            Some(_) => "Good evening",
            None => "Welcome",
        }
    })
}

fn format_name(path: &Path) -> (&'static str, Color32) {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "xlsx" | "xlsm" | "xls" | "xlsb" => ("XLS", Color32::from_rgb(33, 115, 70)),
        "ods" => ("ODS", Color32::from_rgb(43, 87, 154)),
        "csv" | "tsv" | "txt" => ("CSV", Color32::from_rgb(110, 110, 110)),
        "json" => ("JSON", Color32::from_rgb(184, 94, 30)),
        _ => ("FILE", Color32::from_rgb(110, 110, 110)),
    }
}

/// A file icon with its format written on it.
fn file_badge(ui: &Ui, rect: Rect, path: &Path, pal: &Palette) {
    let (label, color) = format_name(path);
    let p = ui.painter();
    let page = Rect::from_center_size(rect.center(), Vec2::new(rect.height() * 0.78, rect.height()));
    p.rect_filled(page, CornerRadius::same(3), pal.cell_bg);
    p.rect_stroke(page, CornerRadius::same(3), Stroke::new(1.0, pal.border), StrokeKind::Inside);
    let band = Rect::from_min_max(Pos2::new(page.left() - 4.0, page.center().y - 1.0), Pos2::new(page.right() - 3.0, page.bottom() - 6.0));
    p.rect_filled(band, CornerRadius::same(2), color);
    p.text(band.center(), Align2::CENTER_CENTER, label, FontId::proportional(8.5), Color32::WHITE);
}

/// A picture of a spreadsheet for a New tile.
fn thumbnail(ui: &Ui, rect: Rect, color: [u8; 3], blank: bool, pal: &Palette) {
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(4), Color32::WHITE);
    let line = Color32::from_rgb(222, 224, 228);
    let (cols, rows) = (5, 8);
    let cw = rect.width() / cols as f32;
    let rh = rect.height() / rows as f32;
    let accent = Color32::from_rgb(color[0], color[1], color[2]);
    if !blank {
        p.rect_filled(Rect::from_min_size(rect.min, Vec2::new(rect.width(), rh)), CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 }, accent);
        for r in 1..rows {
            if r % 2 == 0 {
                p.rect_filled(Rect::from_min_size(rect.min + Vec2::new(0.0, r as f32 * rh), Vec2::new(rect.width(), rh)), 0.0, accent.gamma_multiply(0.12));
            }
            for c in 0..cols {
                let len = ((r * 7 + c * 3) % 5) as f32 * 0.12 + 0.35;
                let bar = Rect::from_min_size(
                    rect.min + Vec2::new(c as f32 * cw + 4.0, r as f32 * rh + rh * 0.38),
                    Vec2::new((cw - 8.0) * len, rh * 0.26),
                );
                p.rect_filled(bar, CornerRadius::same(1), Color32::from_gray(if c == 0 { 120 } else { 175 }));
            }
        }
        for c in 0..cols {
            let bar = Rect::from_min_size(rect.min + Vec2::new(c as f32 * cw + 4.0, rh * 0.36), Vec2::new((cw - 8.0) * 0.6, rh * 0.3));
            p.rect_filled(bar, CornerRadius::same(1), Color32::from_white_alpha(220));
        }
    }
    for c in 1..cols {
        let x = rect.left() + c as f32 * cw;
        p.line_segment([Pos2::new(x, rect.top() + if blank { 0.0 } else { rh }), Pos2::new(x, rect.bottom())], Stroke::new(1.0, line));
    }
    for r in 1..rows {
        let y = rect.top() + r as f32 * rh;
        p.line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)], Stroke::new(1.0, line));
    }
    if blank {
        let a1 = Rect::from_min_size(rect.min + Vec2::new(0.0, 0.0), Vec2::new(cw, rh));
        p.rect_stroke(a1, 0.0, Stroke::new(2.0, accent), StrokeKind::Inside);
    }
    p.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, pal.border), StrokeKind::Outside);
}

impl PotatoApp {
    fn book_stats(&mut self) -> &BookStats {
        let generation = self.state.workbook.generation();
        if self.book_stats.as_ref().is_none_or(|s| s.generation != generation) {
            let wb = &self.state.workbook;
            let names = wb.sheet_names();
            let (mut cells, mut formulas) = (0, 0);
            for n in &names {
                if let Some(s) = wb.get_sheet(n) {
                    cells += s.cell_count();
                    formulas += s.iter_cells().filter(|(_, c)| c.is_formula()).count();
                }
            }
            self.book_stats = Some(BookStats {
                generation,
                sheets: names.len(),
                hidden_sheets: self.state.hidden_sheets().len(),
                cells,
                formulas,
                names: wb.names().len(),
                tables: wb.tables().len(),
            });
        }
        self.book_stats.as_ref().expect("filled above")
    }

    pub fn render_backstage(&mut self, ctx: &egui::Context, root: &mut Ui, pal: &Palette) {
        let page = self.backstage.unwrap_or(BackPage::Home);
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !self.modal_open() {
            self.backstage = None;
            return;
        }
        egui::Panel::left("backstage_nav")
            .exact_size(220.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(pal.brand).inner_margin(egui::Margin { left: 0, right: 0, top: 14, bottom: 14 }))
            .show(root, |ui| self.backstage_nav(ui, pal, page));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.ribbon_bg).inner_margin(egui::Margin { left: 44, right: 36, top: 28, bottom: 20 }))
            .show(root, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match page {
                    BackPage::Home => self.page_home(ui, pal),
                    BackPage::New => self.page_new(ui, pal),
                    BackPage::Open => self.page_open(ui, pal),
                    BackPage::Info => self.page_info(ui, pal),
                    BackPage::SaveAs => self.page_save_as(ui, pal, FileMode::SaveAs),
                    BackPage::Export => self.page_save_as(ui, pal, FileMode::ExportValues),
                });
            });
    }

    fn backstage_nav(&mut self, ui: &mut Ui, pal: &Palette, page: BackPage) {
        let ctx = ui.ctx().clone();
        let mono = Ink::mono(pal.on_brand, pal.brand);
        let row = |ui: &mut Ui, icon: Icon, label: &str, selected: bool| -> egui::Response {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::click());
            if selected {
                ui.painter().rect_filled(rect, 0.0, pal.brand_strong);
                ui.painter().rect_filled(Rect::from_min_size(rect.min, Vec2::new(4.0, rect.height())), 0.0, pal.on_brand);
            } else if resp.hovered() {
                ui.painter().rect_filled(rect, 0.0, pal.on_brand.gamma_multiply(0.1));
            }
            icons::paint(ui.painter(), Rect::from_center_size(Pos2::new(rect.left() + 30.0, rect.center().y), Vec2::splat(18.0)), icon, mono);
            ui.painter().text(Pos2::new(rect.left() + 52.0, rect.center().y), Align2::LEFT_CENTER, label, FontId::proportional(14.0), pal.on_brand);
            resp
        };
        // Back to the workbook.
        let (rect, back) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 46.0), Sense::click());
        let circle = Pos2::new(rect.left() + 30.0, rect.center().y);
        if back.hovered() {
            ui.painter().circle_filled(circle, 17.0, pal.on_brand.gamma_multiply(0.15));
        }
        icons::paint(ui.painter(), Rect::from_center_size(circle, Vec2::splat(26.0)), Icon::Back, mono);
        if back.on_hover_text("Back to the workbook (Esc)").clicked() {
            self.backstage = None;
            return;
        }
        ui.add_space(8.0);
        for (p, icon, label) in [(BackPage::Home, Icon::Home, "Home"), (BackPage::New, Icon::New, "New"), (BackPage::Open, Icon::Open, "Open")] {
            if row(ui, icon, label, page == p).clicked() {
                self.backstage = Some(p);
            }
        }
        ui.add_space(6.0);
        let sep = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover()).0;
        ui.painter().line_segment([sep.left_center() + Vec2::new(20.0, 0.0), sep.right_center() - Vec2::new(20.0, 0.0)], Stroke::new(1.0, pal.on_brand.gamma_multiply(0.3)));
        ui.add_space(6.0);
        if row(ui, Icon::Info, "Info", page == BackPage::Info).clicked() {
            self.backstage = Some(BackPage::Info);
        }
        if row(ui, Icon::Save, "Save", false).clicked() {
            self.backstage = None;
            self.run(Cmd::Save, &ctx);
        }
        if row(ui, Icon::SaveAs, "Save As", page == BackPage::SaveAs).clicked() {
            self.backstage = Some(BackPage::SaveAs);
        }
        if row(ui, Icon::Export, "Export", page == BackPage::Export).clicked() {
            self.backstage = Some(BackPage::Export);
        }
        if row(ui, Icon::Close, "Close", false).clicked() {
            self.backstage = None;
            self.run(Cmd::CloseBook, &ctx);
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            if row(ui, Icon::Options, "Options", false).clicked() {
                self.backstage = None;
                self.run(Cmd::Options, &ctx);
            }
            if row(ui, Icon::Help, "About", false).clicked() {
                self.backstage = None;
                self.run(Cmd::About, &ctx);
            }
        });
    }

    fn heading(ui: &mut Ui, pal: &Palette, text: &str) {
        ui.label(RichText::new(text).size(28.0).color(pal.chrome_text));
        ui.add_space(14.0);
    }

    fn section(ui: &mut Ui, pal: &Palette, text: &str) {
        ui.add_space(10.0);
        ui.label(RichText::new(text).size(16.0).strong().color(pal.chrome_text));
        ui.add_space(6.0);
    }

    /// The New tiles: blank, then the templates (`all`: every template).
    fn new_tiles(&mut self, ui: &mut Ui, pal: &Palette, large: bool) {
        let ctx = ui.ctx().clone();
        let size = if large { Vec2::new(176.0, 128.0) } else { Vec2::new(150.0, 104.0) };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(18.0, 18.0);
            let tile = |ui: &mut Ui, name: &str, blurb: &str, color: [u8; 3], blank: bool| -> bool {
                let h = size.y + if large { 48.0 } else { 30.0 };
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(size.x, h), Sense::click());
                let thumb = Rect::from_min_size(rect.min, size);
                if resp.hovered() {
                    ui.painter().rect_filled(rect.expand(6.0), CornerRadius::same(8), pal.button_hover);
                }
                thumbnail(ui, thumb, color, blank, pal);
                ui.painter().text(Pos2::new(rect.left(), thumb.bottom() + 14.0), Align2::LEFT_CENTER, name, FontId::proportional(13.0), pal.chrome_text);
                if large {
                    let clip = ui.painter().with_clip_rect(rect);
                    clip.text(Pos2::new(rect.left(), thumb.bottom() + 33.0), Align2::LEFT_CENTER, blurb, FontId::proportional(11.0), pal.chrome_subtle);
                }
                resp.on_hover_text(blurb).clicked()
            };
            if tile(ui, "Blank workbook", "An empty workbook", BLANK_COLOR, true) {
                self.backstage = None;
                self.request(Pending::New, &ctx);
            }
            for (k, t) in TEMPLATES.iter().enumerate() {
                if tile(ui, t.name, t.blurb, t.color, false) {
                    self.backstage = None;
                    self.request(Pending::Template(k), &ctx);
                }
            }
        });
    }

    /// The recent-file list; `limit` rows at most.
    fn recent_list(&mut self, ui: &mut Ui, pal: &Palette, limit: usize) {
        let ctx = ui.ctx().clone();
        let files: Vec<PathBuf> = self.recent.list().iter().take(limit).cloned().collect();
        if files.is_empty() {
            ui.label(RichText::new("Files you open and save will show up here.").color(pal.chrome_subtle));
            return;
        }
        // Header.
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
        let cols = [rect.left() + 52.0, rect.left() + rect.width() * 0.62];
        ui.painter().text(Pos2::new(cols[0], rect.center().y), Align2::LEFT_CENTER, "Name", FontId::proportional(11.5), pal.chrome_subtle);
        ui.painter().text(Pos2::new(cols[1], rect.center().y), Align2::LEFT_CENTER, "Date modified", FontId::proportional(11.5), pal.chrome_subtle);
        ui.painter().line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, pal.border));
        for path in files {
            let meta = std::fs::metadata(&path).ok();
            let exists = meta.is_some();
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 46.0), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(rect, CornerRadius::same(4), pal.button_hover);
            }
            file_badge(ui, Rect::from_center_size(Pos2::new(rect.left() + 24.0, rect.center().y), Vec2::new(26.0, 28.0)), &path, pal);
            let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
            let folder = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
            let color = if exists { pal.chrome_text } else { pal.chrome_subtle };
            let clip = ui.painter().with_clip_rect(Rect::from_min_max(rect.min, Pos2::new(cols[1] - 12.0, rect.max.y)));
            clip.text(Pos2::new(cols[0], rect.center().y - 8.0), Align2::LEFT_CENTER, &name, FontId::proportional(13.5), color);
            let sub = if exists { folder } else { format!("Not found: {}", folder) };
            clip.text(Pos2::new(cols[0], rect.center().y + 9.0), Align2::LEFT_CENTER, sub, FontId::proportional(11.0), pal.chrome_subtle);
            let when = meta.and_then(|m| m.modified().ok()).map(recent::ago).unwrap_or_default();
            ui.painter().text(Pos2::new(cols[1], rect.center().y), Align2::LEFT_CENTER, when, FontId::proportional(12.0), pal.chrome_subtle);
            let resp = resp.on_hover_text(path.display().to_string());
            if resp.clicked() && exists {
                self.backstage = None;
                self.request(Pending::OpenPath(path.clone()), &ctx);
            } else if resp.clicked() {
                self.state.status_message = format!("{} is no longer there", path.display());
            }
            resp.context_menu(|ui| {
                if ui.add_enabled(exists, egui::Button::new("Open")).clicked() {
                    self.backstage = None;
                    self.request(Pending::OpenPath(path.clone()), &ctx);
                    ui.close();
                }
                if ui.add_enabled(exists, egui::Button::new("Open file location")).clicked() {
                    reveal(&path, &mut self.state.status_message);
                    ui.close();
                }
                if ui.button("Copy path").clicked() {
                    ctx.copy_text(path.display().to_string());
                    ui.close();
                }
                ui.separator();
                if ui.button("Remove from list").clicked() {
                    self.recent.remove(&path);
                    ui.close();
                }
            });
        }
    }

    fn page_home(&mut self, ui: &mut Ui, pal: &Palette) {
        Self::heading(ui, pal, greeting());
        Self::section(ui, pal, "New");
        self.new_tiles(ui, pal, false);
        ui.add_space(6.0);
        if ui.link(RichText::new("More templates →").color(pal.accent_strong)).clicked() {
            self.backstage = Some(BackPage::New);
        }
        ui.add_space(10.0);
        Self::section(ui, pal, "Recent");
        self.recent_list(ui, pal, 8);
        if self.recent.list().len() > 8 && ui.link(RichText::new("More workbooks →").color(pal.accent_strong)).clicked() {
            self.backstage = Some(BackPage::Open);
        }
    }

    fn page_new(&mut self, ui: &mut Ui, pal: &Palette) {
        Self::heading(ui, pal, "New");
        self.new_tiles(ui, pal, true);
    }

    fn page_open(&mut self, ui: &mut Ui, pal: &Palette) {
        let ctx = ui.ctx().clone();
        Self::heading(ui, pal, "Open");
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width().min(520.0), 56.0), Sense::click());
        ui.painter().rect_filled(rect, CornerRadius::same(6), if resp.hovered() { pal.button_hover } else { pal.chrome_bg });
        ui.painter().rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0, pal.border), StrokeKind::Inside);
        icons::paint(ui.painter(), Rect::from_center_size(Pos2::new(rect.left() + 30.0, rect.center().y), Vec2::splat(28.0)), Icon::Open, ink(pal));
        ui.painter().text(Pos2::new(rect.left() + 58.0, rect.center().y - 8.0), Align2::LEFT_CENTER, "Browse", FontId::proportional(15.0), pal.chrome_text);
        ui.painter().text(
            Pos2::new(rect.left() + 58.0, rect.center().y + 10.0),
            Align2::LEFT_CENTER,
            "xlsx, xlsm, xls, xlsb, ods, csv, tsv, txt or json",
            FontId::proportional(11.5),
            pal.chrome_subtle,
        );
        if resp.clicked() {
            self.backstage = None;
            self.run(Cmd::Open, &ctx);
        }
        Self::section(ui, pal, "Recent");
        self.recent_list(ui, pal, usize::MAX);
    }

    fn card(ui: &mut Ui, pal: &Palette, icon: Icon, title: &str, text: &str, add: impl FnOnce(&mut Ui)) {
        egui::Frame::new()
            .fill(pal.ribbon_bg)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(14)
            .show(ui, |ui| {
                ui.set_width(ui.available_width().min(520.0));
                ui.horizontal_top(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
                    ui.painter().rect_filled(rect, CornerRadius::same(6), pal.chrome_bg);
                    icons::paint(ui.painter(), rect.shrink(9.0), icon, ink(pal));
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(title).strong().size(14.0).color(pal.chrome_text));
                        ui.label(RichText::new(text).color(pal.chrome_subtle));
                        ui.add_space(4.0);
                        add(ui);
                    });
                });
            });
        ui.add_space(10.0);
    }

    fn page_info(&mut self, ui: &mut Ui, pal: &Palette) {
        let ctx = ui.ctx().clone();
        Self::heading(ui, pal, "Info");
        ui.label(RichText::new(self.state.file_label()).size(18.0).color(pal.chrome_text));
        let path = self.state.file_path.clone();
        match &path {
            Some(p) => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(p.display().to_string()).color(pal.chrome_subtle));
                });
                ui.horizontal(|ui| {
                    if ui.add_enabled(p.exists(), egui::Button::new("Open File Location")).clicked() {
                        reveal(p, &mut self.state.status_message);
                    }
                    if ui.button("Copy Path").clicked() {
                        ctx.copy_text(p.display().to_string());
                    }
                });
            }
            None => {
                ui.label(RichText::new("This workbook has not been saved yet.").color(pal.chrome_subtle));
            }
        }
        ui.add_space(16.0);
        let wide = ui.available_width() > 860.0;
        let left = |app: &mut Self, ui: &mut Ui| {
            let book = app.state.workbook_protected();
            let sheet = app.state.sheet_protection().is_some();
            let text = match (book, sheet) {
                (false, false) => "Anyone can change any part of this workbook.".to_string(),
                (true, false) => "Sheets cannot be added, removed, renamed or moved.".to_string(),
                (false, true) => format!("The sheet '{}' is protected against changes.", app.state.sheet_name),
                (true, true) => format!("The structure and the sheet '{}' are protected.", app.state.sheet_name),
            };
            Self::card(ui, pal, Icon::Shield, "Protect Workbook", &text, |ui| {
                ui.horizontal(|ui| {
                    if ui.button(if book { "Unprotect Workbook…" } else { "Protect Workbook…" }).clicked() {
                        app.backstage = None;
                        app.run(Cmd::ProtectWorkbook, &ctx);
                    }
                    if ui.button(if sheet { "Unprotect Sheet…" } else { "Protect Current Sheet…" }).clicked() {
                        app.backstage = None;
                        app.run(Cmd::ProtectSheet, &ctx);
                    }
                });
            });
            let snaps = app.state.snapshots().len();
            let text = match snaps {
                0 => "No snapshots yet. Take one to compare with later.".to_string(),
                1 => "1 snapshot saved.".to_string(),
                n => format!("{} snapshots saved.", n),
            };
            Self::card(ui, pal, Icon::Snapshot, "Version History", &text, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Manage Snapshots…").clicked() {
                        app.backstage = None;
                        app.run(Cmd::Snapshots, &ctx);
                    }
                    if ui.add_enabled(snaps > 0, egui::Button::new("Compare with Latest")).clicked() {
                        app.backstage = None;
                        app.run(Cmd::CompareLast, &ctx);
                    }
                });
            });
            let s = &app.state.settings.saving;
            let text = if s.autosave {
                format!("A recovery copy is kept every {} seconds while there are unsaved changes.", s.autosave_interval_secs)
            } else {
                "AutoSave is off: unsaved work is lost if the app closes unexpectedly.".to_string()
            };
            Self::card(ui, pal, Icon::Recent, "Manage Workbook", &text, |ui| {
                if ui.button("Saving Options…").clicked() {
                    app.backstage = None;
                    app.run(Cmd::Options, &ctx);
                }
            });
            if app.state.workbook.has_macros() {
                let text = if app.state.workbook.macros_kept() {
                    "This workbook has macros. They are never run here, and are kept when you save as .xlsm."
                } else {
                    "This workbook has macros. They are never run, and are not kept when saving."
                };
                Self::card(ui, pal, Icon::ErrorCheck, "Macros", text, |_| {});
            }
        };
        let right = |app: &mut Self, ui: &mut Ui| {
            ui.label(RichText::new("Properties").size(16.0).strong().color(pal.chrome_text));
            ui.add_space(6.0);
            let meta = path.as_ref().and_then(|p| std::fs::metadata(p).ok());
            let format = path.as_deref().and_then(FileFormat::from_path).map(|_| {
                path.as_ref().and_then(|p| p.extension()).map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_default()
            });
            let stats = app.book_stats();
            let mut rows: Vec<(&str, String)> = vec![
                ("Size", meta.as_ref().map_or("—".into(), |m| recent::size(m.len()))),
                ("Format", format.unwrap_or_else(|| "—".into())),
                ("Sheets", if stats.hidden_sheets > 0 { format!("{} ({} hidden)", stats.sheets, stats.hidden_sheets) } else { stats.sheets.to_string() }),
                ("Cells with data", stats.cells.to_string()),
                ("Formulas", stats.formulas.to_string()),
                ("Defined names", stats.names.to_string()),
                ("Tables", stats.tables.to_string()),
            ];
            if let Some(m) = &meta {
                if let Ok(t) = m.modified() {
                    rows.push(("Last modified", recent::ago(t)));
                }
                if let Ok(t) = m.created() {
                    rows.push(("Created", recent::date(t)));
                }
            }
            egui::Grid::new("info_props").num_columns(2).spacing([24.0, 8.0]).show(ui, |ui| {
                for (k, v) in rows {
                    ui.label(RichText::new(k).color(pal.chrome_subtle));
                    ui.label(RichText::new(v).color(pal.chrome_text));
                    ui.end_row();
                }
            });
        };
        if wide {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(540.0);
                    left(self, ui);
                });
                ui.add_space(30.0);
                ui.vertical(|ui| right(self, ui));
            });
        } else {
            left(self, ui);
            ui.add_space(10.0);
            right(self, ui);
        }
    }

    fn page_save_as(&mut self, ui: &mut Ui, pal: &Palette, mode: FileMode) {
        let export = mode == FileMode::ExportValues;
        Self::heading(ui, pal, if export { "Export" } else { "Save As" });
        let location = self.state.file_path.as_ref().and_then(|p| p.parent()).map_or_else(|| super::home_dir().display().to_string(), |p| p.display().to_string());
        ui.label(RichText::new(format!("Starts in: {}", location)).color(pal.chrome_subtle));
        ui.add_space(4.0);
        if export {
            ui.label(RichText::new("Exports hold each cell's result instead of its formula, for sharing with people and tools that only need the numbers.").color(pal.chrome_subtle));
        }
        ui.add_space(12.0);
        let formats: &[(&str, &str, &str)] = if export {
            &[
                ("csv", "CSV values (.csv)", "The current sheet's results, comma-separated."),
                ("xlsx", "Excel values (.xlsx)", "Every sheet, with results instead of formulas."),
                ("ods", "OpenDocument values (.ods)", "Every sheet, with results instead of formulas."),
                ("tsv", "Tab-separated values (.tsv)", "The current sheet's results, tab-separated."),
                ("json", "JSON values (.json)", "Every sheet's results as JSON."),
            ]
        } else {
            &[
                ("xlsx", "Excel Workbook (.xlsx)", "Keeps every sheet, formula, name, table, filter, rule, note and protection."),
                ("ods", "OpenDocument Spreadsheet (.ods)", "For LibreOffice and other OpenDocument apps."),
                ("csv", "CSV UTF-8 (.csv)", "The current sheet only, comma-separated."),
                ("tsv", "Text, tab-separated (.tsv)", "The current sheet only, tab-separated."),
                ("json", "JSON (.json)", "Every sheet's values as JSON."),
            ]
        };
        for &(ext, name, text) in formats {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width().min(620.0), 54.0), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(rect, CornerRadius::same(6), pal.button_hover);
            }
            let fake = PathBuf::from(format!("x.{}", ext));
            file_badge(ui, Rect::from_center_size(Pos2::new(rect.left() + 26.0, rect.center().y), Vec2::new(28.0, 32.0)), &fake, pal);
            ui.painter().text(Pos2::new(rect.left() + 56.0, rect.center().y - 9.0), Align2::LEFT_CENTER, name, FontId::proportional(14.0), pal.chrome_text);
            ui.painter().text(Pos2::new(rect.left() + 56.0, rect.center().y + 10.0), Align2::LEFT_CENTER, text, FontId::proportional(11.5), pal.chrome_subtle);
            if resp.clicked() {
                self.backstage = None;
                self.state.commit_edit();
                self.open_save_dialog_with(mode, ext);
            }
        }
        let _ = Id::unique("save_as_page");
    }
}
