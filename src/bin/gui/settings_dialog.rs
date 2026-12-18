//! The Settings window. Every change takes effect at once; the file is
//! written when the window closes.

use eframe::egui::{self, Id, Order, RichText, Sense, UiKind, Vec2};
use potatosheet::app::AppState;
use potatosheet::settings::{
    AppSettings, CurrencyPosition, DateFormat, DecimalSeparator, EnterMove, GridFont, TabMove, Theme,
    CURRENCY_DECIMALS_MAX, CURRENCY_SYMBOL_MAX_CHARS,
};

use super::Palette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Display,
    Saving,
    Regional,
    Editing,
}

/// Something to do with the settings file, asked for by a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileRequest {
    /// Open it in a text editor.
    Open,
    /// Read it again after it was edited.
    Reload,
}

/// Window state that is not itself a setting.
pub struct SettingsDialog {
    /// A button asked to open or reload the settings file.
    pub file_request: Option<FileRequest>,
    section: Section,
    /// Typed currency symbol, applied once it is valid (so clearing the box
    /// to type a new one does not snap back to `$`).
    symbol: String,
    /// Typed backup folder; empty means the default folder.
    folder: String,
    /// Adjustments made to out-of-range values.
    notes: Vec<String>,
}

impl SettingsDialog {
    pub fn new(state: &AppState) -> Self {
        Self::from_settings(&state.settings)
    }

    fn from_settings(s: &AppSettings) -> Self {
        SettingsDialog {
            file_request: None,
            section: Section::Display,
            symbol: s.regional.currency_symbol.clone(),
            folder: s.saving.backup_folder.clone(),
            notes: Vec::new(),
        }
    }
}

const UI_SCALES: [f32; 7] = [0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];
const SYMBOLS: [&str; 6] = ["$", "€", "£", "IQD", "¥", "₹"];

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).weak().size(11.5));
}

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).strong().size(14.0));
    ui.add_space(2.0);
}

/// Draw the window. Returns true when it should close.
pub fn show(dialog: &mut SettingsDialog, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
    let mut s = state.settings.clone();
    let today = state.workbook.today();
    let config_path = state.settings_path().map(|p| p.display().to_string());
    let mut close = false;
    let mut reset = false;

    // A fixed size that always fits the window, at a fixed spot. egui's
    // default modal re-centres itself from last frame's size, which drifts
    // when the content is taller than the window.
    let screen = ctx.content_rect();
    let size = Vec2::new(640.0_f32.min(screen.width() - 32.0), 560.0_f32.min(screen.height() - 32.0)).max(Vec2::new(320.0, 240.0));
    let id = Id::unique("settings_dialog");
    let area = egui::Area::new(id)
        .kind(UiKind::Modal)
        .sense(Sense::hover())
        .order(Order::Foreground)
        .interactable(true)
        .fixed_pos(screen.center() - size / 2.0);
    // Room left for the section pages after the heading, notes and buttons.
    let body_height = (size.y - 140.0).max(120.0);

    let modal = egui::Modal::new(id).area(area).show(ctx, |ui| {
        ui.set_width(size.x - 32.0);
        ui.heading("Settings");
        ui.separator();
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(110.0);
                ui.spacing_mut().item_spacing.y = 6.0;
                for (section, label) in [
                    (Section::Display, "Display"),
                    (Section::Saving, "Saving & safety"),
                    (Section::Regional, "Numbers & dates"),
                    (Section::Editing, "Editing"),
                ] {
                    if ui.selectable_label(dialog.section == section, RichText::new(label).size(13.5)).clicked() {
                        dialog.section = section;
                    }
                }
            });
            // A plain separator here takes all the height left in the area,
            // which egui sizes from last frame: the window then grows every
            // frame. Give it the page's height instead.
            ui.add_sized([6.0, body_height], egui::Separator::default().vertical());
            ui.vertical(|ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("settings_page", dialog.section as u8))
                    .auto_shrink([false, false])
                    .max_height(body_height)
                    .min_scrolled_height(body_height)
                    .show(ui, |ui| match dialog.section {
                    Section::Display => display(ui, &mut s),
                    Section::Saving => saving(ui, &mut s, dialog),
                    Section::Regional => regional(ui, &mut s, dialog, today),
                    Section::Editing => editing(ui, &mut s),
                });
            });
        });

        for note in dialog.notes.iter().take(2) {
            ui.label(RichText::new(note).color(pal.error_text).size(11.5));
        }
        ui.separator();
        if let Some(path) = &config_path {
            ui.horizontal(|ui| {
                hint(ui, &format!("Saved in {}", path));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button("Reload")
                        .on_hover_text("Read the file again after editing it by hand")
                        .clicked()
                    {
                        dialog.file_request = Some(FileRequest::Reload);
                    }
                    if ui
                        .button("Edit settings file…")
                        .on_hover_text("Open the file in a text editor: colours, shortcuts and every other setting are explained in it")
                        .clicked()
                    {
                        dialog.file_request = Some(FileRequest::Open);
                    }
                });
            });
        }
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let done = egui::Button::new(RichText::new("Done").color(pal.on_accent)).fill(pal.accent);
                if ui.add(done).clicked() {
                    close = true;
                }
                if ui.button("Reset all to defaults").clicked() {
                    reset = true;
                }
            });
        });
    });

    if modal.should_close() {
        close = true;
    }
    if reset {
        s = AppSettings::default();
        let section = dialog.section;
        *dialog = SettingsDialog::from_settings(&s);
        dialog.section = section;
    }
    if s != state.settings {
        let notes = state.set_settings(s);
        if !notes.is_empty() {
            dialog.notes = notes;
        }
    }
    if close {
        state.status_message = match state.save_settings() {
            Ok(()) => "Settings saved".to_string(),
            Err(e) => format!("Settings are in use but could not be saved: {}", e),
        };
    }
    close
}

fn display(ui: &mut egui::Ui, s: &mut AppSettings) {
    let d = &mut s.display;
    heading(ui, "Size of everything");
    ui.horizontal_wrapped(|ui| {
        for scale in UI_SCALES {
            let label = format!("{:.0}%", scale * 100.0);
            if ui.selectable_label((d.ui_scale - scale).abs() < 0.01, label).clicked() {
                d.ui_scale = scale;
            }
        }
    });
    hint(ui, "Also Ctrl and + / Ctrl and − at any time.");

    heading(ui, "Cell text");
    ui.add(egui::Slider::new(&mut d.grid_font_size, 8.0..=36.0).step_by(1.0).suffix(" pt"));
    ui.horizontal(|ui| {
        ui.radio_value(&mut d.grid_font, GridFont::Proportional, "Normal");
        ui.radio_value(&mut d.grid_font, GridFont::Monospace, "Fixed width (digits line up)");
    });
    ui.checkbox(&mut d.show_gridlines, "Show gridlines");

    heading(ui, "Colours");
    for theme in Theme::ALL {
        ui.radio_value(&mut d.theme, theme, theme.label());
    }

    heading(ui, "Status bar shows, for a selected range");
    ui.horizontal(|ui| {
        ui.checkbox(&mut d.status_sum, "Sum");
        ui.checkbox(&mut d.status_average, "Average");
        ui.checkbox(&mut d.status_count, "Count");
        ui.checkbox(&mut d.status_min_max, "Min and Max");
    });
}

fn saving(ui: &mut egui::Ui, s: &mut AppSettings, dialog: &mut SettingsDialog) {
    let sv = &mut s.saving;
    heading(ui, "Auto-save");
    ui.checkbox(&mut sv.autosave, "Save my work automatically");
    ui.add_enabled_ui(sv.autosave, |ui| {
        ui.horizontal(|ui| {
            ui.label("Every");
            ui.add(egui::DragValue::new(&mut sv.autosave_interval_secs).range(15..=3600).speed(5.0));
            ui.label("seconds");
            hint(ui, &format!("({})", minutes(sv.autosave_interval_secs)));
        });
    });
    hint(ui, "A CSV file is saved in place. Other work (a new workbook, an Excel file, several sheets) is kept as a recovery copy instead, so nothing is ever overwritten in a format that would lose data.");

    heading(ui, "Backups");
    ui.checkbox(&mut sv.keep_backups, "Keep the previous version when I save over a file");
    ui.add_enabled_ui(sv.keep_backups, |ui| {
        ui.horizontal(|ui| {
            ui.label("Keep the last");
            ui.add(egui::DragValue::new(&mut sv.backups_to_keep).range(1..=100));
            ui.label("versions of each file");
        });
    });

    heading(ui, "Backup and recovery folder");
    let resp = ui.add(
        egui::TextEdit::singleline(&mut dialog.folder)
            .hint_text("Default folder")
            .desired_width(f32::INFINITY),
    );
    if resp.changed() {
        sv.backup_folder = dialog.folder.trim().to_string();
    }
    if let Some(dir) = sv.backup_dir() {
        hint(ui, &format!("Backups: {}", dir.display()));
    }
    if let Some(dir) = sv.recovery_dir() {
        hint(ui, &format!("Recovery copies: {}", dir.display()));
    }
}

fn minutes(secs: u32) -> String {
    match (secs / 60, secs % 60) {
        (0, s) => format!("{} s", s),
        (1, 0) => "1 minute".to_string(),
        (m, 0) => format!("{} minutes", m),
        (m, s) => format!("{} min {} s", m, s),
    }
}

fn regional(ui: &mut egui::Ui, s: &mut AppSettings, dialog: &mut SettingsDialog, today: f64) {
    let r = &mut s.regional;
    heading(ui, "Decimal separator");
    ui.horizontal(|ui| {
        ui.radio_value(&mut r.decimal_separator, DecimalSeparator::Dot, "Point: 1234.5");
        ui.radio_value(&mut r.decimal_separator, DecimalSeparator::Comma, "Comma: 1234,5");
    });
    ui.checkbox(&mut r.thousands_separator, "Group thousands (1,234,567)");

    heading(ui, "Currency");
    ui.horizontal(|ui| {
        let resp = ui.add(egui::TextEdit::singleline(&mut dialog.symbol).desired_width(60.0).char_limit(CURRENCY_SYMBOL_MAX_CHARS));
        let typed = dialog.symbol.trim();
        if resp.changed() && !typed.is_empty() {
            r.currency_symbol = typed.to_string();
        }
        for symbol in SYMBOLS {
            if ui.selectable_label(r.currency_symbol == symbol, symbol).clicked() {
                r.currency_symbol = symbol.to_string();
                dialog.symbol = symbol.to_string();
            }
        }
    });
    ui.horizontal(|ui| {
        ui.radio_value(&mut r.currency_position, CurrencyPosition::Before, "Before the amount");
        ui.radio_value(&mut r.currency_position, CurrencyPosition::After, "After the amount");
    });
    ui.horizontal(|ui| {
        ui.label("Decimal places");
        ui.add(egui::DragValue::new(&mut r.currency_decimals).range(0..=CURRENCY_DECIMALS_MAX));
    });

    heading(ui, "Dates");
    ui.horizontal(|ui| {
        for format in DateFormat::ALL {
            ui.radio_value(&mut r.date_format, format, format.label());
        }
    });

    heading(ui, "Preview");
    egui::Grid::new("regional_preview").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
        ui.label("Number");
        ui.monospace(r.format_number(1234567.891));
        ui.end_row();
        ui.label("Money");
        ui.monospace(r.format_currency(1234567.891));
        ui.end_row();
        ui.label("Today");
        ui.monospace(r.format_date(today).unwrap_or_default());
        ui.end_row();
    });
}

fn editing(ui: &mut egui::Ui, s: &mut AppSettings) {
    let e = &mut s.editing;
    heading(ui, "After pressing Enter, move");
    ui.horizontal(|ui| {
        ui.radio_value(&mut e.enter_moves, EnterMove::Down, "Down");
        ui.radio_value(&mut e.enter_moves, EnterMove::Right, "Right");
        ui.radio_value(&mut e.enter_moves, EnterMove::Stay, "Stay in the cell");
    });
    heading(ui, "After pressing Tab, move");
    ui.horizontal(|ui| {
        ui.radio_value(&mut e.tab_moves, TabMove::Right, "Right");
        ui.radio_value(&mut e.tab_moves, TabMove::Down, "Down");
    });
    hint(ui, "Holding Shift moves the opposite way.");

    heading(ui, "When I type or open a CSV file");
    ui.checkbox(&mut e.keep_leading_zeros, "Keep leading zeros (007, phone numbers, postcodes)");
    ui.checkbox(&mut e.keep_long_numbers_as_text, "Keep long numbers exact (card and account numbers over 15 digits)");
    ui.checkbox(&mut e.recognize_true_false, "Treat TRUE and FALSE as yes/no values");
    hint(ui, "These apply to new typing and files opened from now on. Cells already in the sheet are never changed. Start with ' to always keep exactly what you type.");
}
