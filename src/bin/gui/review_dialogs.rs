//! Windows for the Review tab: notes, protection, Evaluate Formula and
//! snapshots. They collect choices and call `AppState`; all the work
//! happens there.

use std::path::Path;

use eframe::egui::{self, Id, RichText};
use potatosheet::app::{cell_name, AppState};
use potatosheet::model::protection::Allow;

use super::data_dialogs::{buttons, error_line, hint};
use super::Palette;

// ===================================================================== note

pub struct NoteDialog {
    col: u32,
    row: u32,
    text: String,
    existed: bool,
    error: Option<String>,
    focus: bool,
}

impl NoteDialog {
    pub fn new(state: &AppState) -> Self {
        let (col, row) = state.cursor();
        let note = state.note(col, row);
        NoteDialog { col, row, existed: note.is_some(), text: note.map(|n| n.text).unwrap_or_default(), error: None, focus: true }
    }

    fn show(&mut self, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
        let mut close = false;
        egui::Modal::new(Id::unique("note_dialog")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading(if self.existed { "Edit note" } else { "New note" });
            hint(ui, pal, &format!("On {}", cell_name(self.col, self.row)));
            let edit = ui.add(egui::TextEdit::multiline(&mut self.text).desired_rows(5).desired_width(f32::INFINITY));
            if self.focus {
                edit.request_focus();
                self.focus = false;
            }
            error_line(ui, pal, &self.error);
            let (ok, cancel) = buttons(ui, pal, "Save");
            if ok {
                let result = if self.text.trim().is_empty() && !self.existed {
                    Ok(())
                } else {
                    state.set_note(self.col, self.row, &self.text)
                };
                match result {
                    Ok(()) => close = true,
                    Err(e) => self.error = Some(e),
                }
            }
            close |= cancel;
        });
        close
    }
}

// =============================================================== protection

#[derive(Default)]
pub struct ProtectDialog {
    password: String,
    confirm: String,
    allow: Allow,
    error: Option<String>,
}

impl ProtectDialog {
    pub fn new() -> Self {
        ProtectDialog::default()
    }

    fn show(&mut self, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
        let mut close = false;
        egui::Modal::new(Id::unique("protect_dialog")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading(format!("Protect '{}'", state.sheet_name));
            hint(ui, pal, "Locked cells cannot be changed while the sheet is protected. Every cell is locked unless you unlock it first (Review ▸ Unlock Cells).");
            ui.add_space(4.0);
            egui::Grid::new("protect_grid").num_columns(2).show(ui, |ui| {
                ui.label("Password (optional)");
                ui.add(egui::TextEdit::singleline(&mut self.password).password(true).desired_width(180.0));
                ui.end_row();
                ui.label("Type it again");
                ui.add(egui::TextEdit::singleline(&mut self.confirm).password(true).desired_width(180.0));
                ui.end_row();
            });
            ui.add_space(4.0);
            ui.label("Everyone may still:");
            ui.checkbox(&mut self.allow.sort, "Sort");
            ui.checkbox(&mut self.allow.auto_filter, "Use AutoFilter");
            ui.checkbox(&mut self.allow.format_cells, "Change conditional formatting");
            ui.checkbox(&mut self.allow.format_rows, "Hide and show rows");
            ui.checkbox(&mut self.allow.edit_objects, "Edit notes");
            hint(ui, pal, "Protection stops accidental changes. It is not encryption: the file can still be read.");
            error_line(ui, pal, &self.error);
            let (ok, cancel) = buttons(ui, pal, "Protect");
            if ok {
                if self.password != self.confirm {
                    self.error = Some("The passwords do not match".into());
                } else {
                    match state.protect_sheet(&self.password, self.allow) {
                        Ok(()) => close = true,
                        Err(e) => self.error = Some(e),
                    }
                }
            }
            close |= cancel;
        });
        close
    }
}

/// Protect or unprotect the workbook's structure, or unprotect the sheet.
#[derive(Clone, Copy, PartialEq)]
pub enum PasswordAction {
    UnprotectSheet,
    ProtectBook,
    UnprotectBook,
}

pub struct PasswordDialog {
    action: PasswordAction,
    password: String,
    confirm: String,
    error: Option<String>,
    focus: bool,
}

impl PasswordDialog {
    pub fn new(action: PasswordAction) -> Self {
        PasswordDialog { action, password: String::new(), confirm: String::new(), error: None, focus: true }
    }

    fn show(&mut self, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
        let mut close = false;
        let (title, note, ok_label) = match self.action {
            PasswordAction::UnprotectSheet => (format!("Unprotect '{}'", state.sheet_name), "Type the sheet's password.", "Unprotect"),
            PasswordAction::ProtectBook => (
                "Protect workbook structure".to_string(),
                "Sheets cannot be added, deleted, renamed, moved, hidden or shown while the structure is protected. The password is optional.",
                "Protect",
            ),
            PasswordAction::UnprotectBook => ("Unprotect workbook".to_string(), "Type the workbook's password.", "Unprotect"),
        };
        let confirming = self.action == PasswordAction::ProtectBook;
        egui::Modal::new(Id::unique("password_dialog")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading(title);
            hint(ui, pal, note);
            ui.add_space(4.0);
            let first = ui.add(egui::TextEdit::singleline(&mut self.password).password(true).hint_text("Password").desired_width(f32::INFINITY));
            if self.focus {
                first.request_focus();
                self.focus = false;
            }
            let mut submit = first.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !confirming;
            if confirming {
                let again = ui.add(egui::TextEdit::singleline(&mut self.confirm).password(true).hint_text("Type it again").desired_width(f32::INFINITY));
                submit |= again.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            }
            error_line(ui, pal, &self.error);
            let (ok, cancel) = buttons(ui, pal, ok_label);
            if ok || submit {
                let result = match self.action {
                    PasswordAction::UnprotectSheet => state.unprotect_sheet(&self.password),
                    PasswordAction::UnprotectBook => state.unprotect_workbook(&self.password),
                    PasswordAction::ProtectBook if self.password != self.confirm => Err("The passwords do not match".into()),
                    PasswordAction::ProtectBook => state.protect_workbook(&self.password),
                };
                match result {
                    Ok(()) => close = true,
                    Err(e) => self.error = Some(e),
                }
            }
            close |= cancel;
        });
        close
    }
}

// ========================================================= evaluate formula

/// Evaluate Formula: the state lives in `AppState::evaluation`.
fn show_evaluation(state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
    let Some(e) = state.evaluation.clone() else { return true };
    let mut close = false;
    egui::Window::new("Evaluate Formula")
        .id(Id::unique("evaluate_window"))
        .collapsible(false)
        .resizable(true)
        .default_width(520.0)
        .show(ctx, |ui| {
            hint(ui, pal, &format!("{}!{}", e.sheet, cell_name(e.cell.0, e.cell.1)));
            let step = e.current();
            egui::Frame::new().fill(pal.cell_bg).stroke(egui::Stroke::new(1.0, pal.border)).inner_margin(8).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let mono = egui::TextStyle::Monospace.resolve(ui.style());
                let mut job = egui::text::LayoutJob::default();
                let plain = egui::TextFormat { font_id: mono.clone(), color: pal.cell_text, ..Default::default() };
                let focus = egui::TextFormat {
                    font_id: mono,
                    color: pal.on_accent,
                    background: pal.accent,
                    underline: egui::Stroke::new(1.0, pal.accent_strong),
                    ..Default::default()
                };
                job.append("=", 0.0, plain.clone());
                job.append(&step.text[..step.focus.start], 0.0, plain.clone());
                job.append(&step.text[step.focus.clone()], 0.0, focus);
                job.append(&step.text[step.focus.end..], 0.0, plain);
                job.wrap.max_width = ui.available_width();
                ui.label(job);
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("The highlighted part gives");
                ui.label(RichText::new(&step.result).strong().monospace());
            });
            hint(ui, pal, &format!("Step {} of {}", e.pos + 1, e.steps.len()));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(e.pos > 0, egui::Button::new("◀ Back")).clicked() {
                    state.step_evaluation(-1);
                }
                let next = egui::Button::new(RichText::new(if e.done() { "Restart" } else { "Evaluate ▶" }).color(pal.on_accent)).fill(pal.accent);
                if ui.add(next).clicked() {
                    if e.done() {
                        state.step_evaluation(-(e.steps.len() as i32));
                    } else {
                        state.step_evaluation(1);
                    }
                }
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        });
    if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        state.end_evaluation();
        return true;
    }
    false
}

// ================================================================ snapshots

#[derive(Default)]
pub struct SnapshotDialog {
    name: String,
    path: String,
    /// Index of a snapshot waiting for "really restore?".
    confirm_restore: Option<usize>,
    error: Option<String>,
}

impl SnapshotDialog {
    pub fn new() -> Self {
        SnapshotDialog::default()
    }

    fn show(&mut self, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
        let mut close = false;
        let snaps = state.snapshots();
        egui::Modal::new(Id::unique("snapshot_dialog")).show(ctx, |ui| {
            ui.set_width(480.0);
            ui.heading("Snapshots");
            hint(ui, pal, "A snapshot is a copy of the whole workbook as it is now, kept beside your backups. Compare with one to see every change since.");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.name).hint_text("Name (optional)").desired_width(260.0));
                if ui.button("📷 Take snapshot").clicked() {
                    match state.take_snapshot(&self.name) {
                        Ok(_) => self.name.clear(),
                        Err(e) => self.error = Some(e),
                    }
                }
            });
            ui.add_space(6.0);
            if snaps.is_empty() {
                hint(ui, pal, "No snapshots of this workbook yet.");
            }
            let mut action: Option<(usize, &str)> = None;
            egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                egui::Grid::new("snapshot_grid").num_columns(3).striped(true).show(ui, |ui| {
                    for (i, s) in snaps.iter().enumerate().rev() {
                        ui.label(RichText::new(&s.name).strong());
                        ui.label(RichText::new(&s.taken).color(pal.header_text));
                        ui.horizontal(|ui| {
                            if ui.button("Compare").on_hover_text("Show what changed since this snapshot").clicked() {
                                action = Some((i, "compare"));
                            }
                            if self.confirm_restore == Some(i) {
                                let b = egui::Button::new(RichText::new("Really restore").color(pal.on_accent)).fill(pal.accent);
                                if ui.add(b).on_hover_text("The workbook as it is now is kept as a snapshot first").clicked() {
                                    action = Some((i, "restore"));
                                }
                            } else if ui.button("Restore").clicked() {
                                self.confirm_restore = Some(i);
                            }
                            if ui.small_button("🗑").on_hover_text("Delete this snapshot").clicked() {
                                action = Some((i, "delete"));
                            }
                        });
                        ui.end_row();
                    }
                });
            });
            if let Some((i, what)) = action {
                // Snapshots are found by their number, counted from 1.
                let query = (i + 1).to_string();
                let result = match what {
                    "compare" => state.compare_with_snapshot(&query),
                    "restore" => state.restore_snapshot(&query),
                    _ => state.delete_snapshot(&query),
                };
                match result {
                    Ok(()) if what != "delete" => close = true,
                    Ok(()) => self.confirm_restore = None,
                    Err(e) => self.error = Some(e),
                }
            }
            ui.separator();
            ui.label("Or compare with another file:");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.path).hint_text("/path/to/older.xlsx").desired_width(340.0));
                if ui.add_enabled(!self.path.trim().is_empty(), egui::Button::new("Compare")).clicked() {
                    match state.compare_with_file(Path::new(self.path.trim())) {
                        Ok(()) => close = true,
                        Err(e) => self.error = Some(e),
                    }
                }
            });
            error_line(ui, pal, &self.error);
            ui.add_space(6.0);
            if ui.button("Close").clicked() {
                close = true;
            }
        });
        close
    }
}

// ================================================================= dispatch

pub enum ReviewDialog {
    Note(NoteDialog),
    Protect(ProtectDialog),
    Password(PasswordDialog),
    Evaluate,
    Snapshots(SnapshotDialog),
}

impl ReviewDialog {
    /// Draw the open window. Returns `true` when it should close.
    pub fn show(&mut self, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
        match self {
            ReviewDialog::Note(d) => d.show(state, ctx, pal),
            ReviewDialog::Protect(d) => d.show(state, ctx, pal),
            ReviewDialog::Password(d) => d.show(state, ctx, pal),
            ReviewDialog::Evaluate => show_evaluation(state, ctx, pal),
            ReviewDialog::Snapshots(d) => d.show(state, ctx, pal),
        }
    }

    /// Blocks the grid (everything but Evaluate Formula, which can stay
    /// open beside it).
    pub fn is_modal(&self) -> bool {
        !matches!(self, ReviewDialog::Evaluate)
    }
}
