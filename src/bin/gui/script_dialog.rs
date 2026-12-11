//! The Run Script window: write a short Rhai script, run it on the
//! workbook (one undoable step) and see what it printed.

use std::cell::RefCell;

use eframe::egui::{self, FontId, Id, RichText};
use potatosheet::app::AppState;

use super::data_dialogs::{error_line, hint};
use super::Palette;

const EXAMPLE: &str = r#"// Scripts read and change cells. Examples:
//   cell("B2")  cell_at(row, col)  range("A1:C9")  formula("D2")
//   set("B2", 10)  set("C1", "=SUM(A:A)")  set_at(row, col, "text")
//   last_row()  last_col()  sheets()  use_sheet("Data")  add_sheet("Report")
//   print(...) shows text below.

let total = 0.0;
for row in 1..=last_row() {
    let v = cell_at(row, 1);
    if type_of(v) == "i64" || type_of(v) == "f64" {
        total += v;
    }
}
print(`Column A adds up to ${total}`);
"#;

thread_local! {
    /// The last script written, so reopening the window brings it back.
    static LAST: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub struct ScriptDialog {
    source: String,
    output: Vec<String>,
    error: Option<String>,
}

impl ScriptDialog {
    pub fn new() -> Self {
        let source = LAST.with(|l| l.borrow().clone()).unwrap_or_else(|| EXAMPLE.to_string());
        ScriptDialog { source, output: Vec::new(), error: None }
    }

    #[cfg(feature = "scripting")]
    fn run(&mut self, state: &mut AppState) {
        match state.run_script(&self.source) {
            Ok(done) => {
                self.error = None;
                self.output = done.printed;
                if self.output.is_empty() {
                    self.output.push(if done.changed { "Done. Undo puts everything back.".into() } else { "Done (nothing changed).".into() });
                }
            }
            Err(e) => {
                self.output.clear();
                self.error = Some(e);
            }
        }
    }

    #[cfg(not(feature = "scripting"))]
    fn run(&mut self, _: &mut AppState) {
        self.error = Some("This copy of PotatoSheet was built without scripts".into());
    }

    pub fn show(&mut self, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
        let mut close = false;
        egui::Modal::new(Id::unique("script_dialog")).show(ctx, |ui| {
            ui.set_width(620.0);
            ui.heading("Run Script");
            hint(ui, pal, "Rhai scripts change only this workbook: no files, network or programs. A run is one step you can undo.");
            ui.add_space(4.0);
            egui::ScrollArea::vertical().id_salt("script_source").max_height(320.0).show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.source)
                        .font(FontId::monospace(13.0))
                        .code_editor()
                        .desired_rows(16)
                        .desired_width(f32::INFINITY),
                );
            });
            ui.add_space(4.0);
            if !self.output.is_empty() {
                egui::ScrollArea::vertical().id_salt("script_output").max_height(120.0).show(ui, |ui| {
                    for line in &self.output {
                        ui.label(RichText::new(line).monospace().color(pal.header_text));
                    }
                });
            }
            error_line(ui, pal, &self.error);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Run").on_hover_text("Ctrl+Enter").clicked() || ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter)) {
                    self.run(state);
                }
                if ui.button("Example").clicked() {
                    self.source = EXAMPLE.to_string();
                }
                if ui.button("Close").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
            });
        });
        if close {
            LAST.with(|l| *l.borrow_mut() = Some(self.source.clone()));
        }
        close
    }
}
