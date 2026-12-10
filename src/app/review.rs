//! Review features of [`AppState`]: notes, protection, auditing (trace
//! arrows, error origins, step-by-step evaluation, circular references),
//! and snapshots with comparisons. The work is done in `crate::audit` and
//! `crate::model::protection`; this file applies it to the open workbook.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::{cell_name, plural, AppState};
use crate::audit::diff::{self, Change, SheetStatus, WorkbookDiff};
use crate::audit::snapshot::{self, Snapshot};
use crate::audit::step::{self, Step};
use crate::audit::trace::{self, ErrorOrigin, Place, Trace};
use crate::formula::ast::Bounds;
use crate::io;
use crate::model::protection::{check_password, Allow, PasswordHash, SheetProtection, WorkbookProtection};
use crate::model::rules::{Note, SheetRules};
use crate::model::CellInput;
use crate::tools;

/// Trace arrows from one cell.
#[derive(Debug, Clone, PartialEq)]
pub struct TraceView {
    pub sheet: String,
    pub cell: (u32, u32),
    /// Levels of precedents and dependents shown.
    pub back: u32,
    pub forward: u32,
    pub trace: Trace,
}

/// A formula being evaluated step by step.
#[derive(Debug, Clone, PartialEq)]
pub struct Evaluation {
    pub sheet: String,
    pub cell: (u32, u32),
    pub steps: Vec<Step>,
    /// The step shown (0-based).
    pub pos: usize,
}

impl Evaluation {
    pub fn current(&self) -> &Step {
        &self.steps[self.pos.min(self.steps.len() - 1)]
    }

    pub fn done(&self) -> bool {
        self.pos + 1 >= self.steps.len()
    }
}

/// Changed cells of one sheet.
type ChangeMap = HashMap<(u32, u32), Change>;

/// A comparison being shown.
#[derive(Debug, Clone)]
pub struct DiffView {
    /// What the workbook was compared with ("snapshot 'Before'", a file name).
    pub against: String,
    pub diff: WorkbookDiff,
    /// The change last visited, as an index into [`DiffView::places`].
    pub pos: Option<usize>,
    /// Changed cells of one sheet, for highlighting.
    cache: RefCell<Option<(String, ChangeMap)>>,
}

impl DiffView {
    fn new(against: String, diff: WorkbookDiff) -> Self {
        DiffView { against, diff, pos: None, cache: RefCell::new(None) }
    }

    /// Every changed cell in order, as (sheet, cell, change).
    pub fn places(&self) -> Vec<(String, (u32, u32), Change)> {
        self.diff
            .sheets
            .iter()
            .filter(|s| s.status != SheetStatus::Removed)
            .flat_map(|s| s.cells.iter().map(|c| (s.name.clone(), c.at, c.kind)))
            .collect()
    }

    pub fn change_at(&self, sheet: &str, col: u32, row: u32) -> Option<Change> {
        let mut cache = self.cache.borrow_mut();
        if cache.as_ref().is_none_or(|(s, _)| s != sheet) {
            *cache = Some((sheet.to_string(), self.diff.cells_on(sheet)));
        }
        cache.as_ref().and_then(|(_, m)| m.get(&(col, row)).copied())
    }
}

fn locked_message(col: u32, row: u32) -> String {
    format!("{} is locked: the sheet is protected (Review ▸ Unprotect Sheet to change it)", cell_name(col, row))
}

impl AppState {
    // ============================================================ protection

    /// Refuse cell writes and rule changes that the sheet's protection forbids.
    pub(super) fn check_protection(&self, cells: &[(u32, u32, CellInput)], rules: Option<&SheetRules>) -> Result<(), String> {
        self.check_sheet_change(&self.sheet_name, cells.iter().map(|(c, r, input)| (*c, *r, input)), rules)
    }

    fn check_sheet_change<'a>(
        &self,
        sheet: &str,
        cells: impl Iterator<Item = (u32, u32, &'a CellInput)>,
        rules: Option<&SheetRules>,
    ) -> Result<(), String> {
        let Some(p) = self.workbook.sheet_protection(sheet) else { return Ok(()) };
        let before = self.workbook.sheet_rules(sheet).cloned().unwrap_or_default();
        for (c, r, input) in cells {
            if before.is_locked(c, r) && self.workbook.input(sheet, c, r) != input {
                return Err(locked_message(c, r));
            }
        }
        let Some(after) = rules else { return Ok(()) };
        let refused = if (before.filter != after.filter || before.filtered_rows != after.filtered_rows) && !p.allow.auto_filter {
            Some("filter")
        } else if before.hidden_rows != after.hidden_rows && !p.allow.format_rows {
            Some("hide or show rows")
        } else if before.formats != after.formats && !p.allow.format_cells {
            Some("change conditional formats")
        } else if before.notes != after.notes && !p.allow.edit_objects {
            Some("edit notes")
        } else if before.validations != after.validations {
            Some("change data validation")
        } else if before.unlocked != after.unlocked || before.hidden_formulas != after.hidden_formulas {
            Some("lock, unlock or hide cells")
        } else {
            None
        };
        match refused {
            Some(what) => Err(format!("The sheet is protected: you cannot {} (Review ▸ Unprotect Sheet)", what)),
            None => Ok(()),
        }
    }

    /// Can an undo or redo step be replayed under the current protection?
    pub(super) fn check_replay(&self, changes: &[(String, u32, u32, CellInput)], rules: &[(String, SheetRules)]) -> Result<(), String> {
        let mut sheets: Vec<&str> = changes.iter().map(|c| c.0.as_str()).chain(rules.iter().map(|r| r.0.as_str())).collect();
        sheets.sort_unstable();
        sheets.dedup();
        for sheet in sheets {
            let cells = changes.iter().filter(|c| c.0 == sheet).map(|c| (c.1, c.2, &c.3));
            let r = rules.iter().find(|r| r.0 == sheet).map(|r| &r.1);
            self.check_sheet_change(sheet, cells, r)?;
        }
        Ok(())
    }

    /// Would formatting (`formats`) or a new layout break the sheet's protection?
    pub(super) fn check_look_change(&self, sheet: &str, formats: bool, layout: Option<&crate::model::SheetLayout>) -> Result<(), String> {
        let Some(p) = self.workbook.sheet_protection(sheet) else { return Ok(()) };
        let refused = |what: &str| Err(format!("The sheet is protected: you cannot {} (Review ▸ Unprotect Sheet)", what));
        if formats && !p.allow.format_cells {
            return refused("format cells");
        }
        let Some(after) = layout else { return Ok(()) };
        let before = self.workbook.layout(sheet).cloned().unwrap_or_default();
        if (before.col_widths != after.col_widths || before.default_col_width != after.default_col_width) && !p.allow.format_cells {
            return refused("change column widths");
        }
        if before.merges != after.merges && !p.allow.format_cells {
            return refused("merge or unmerge cells");
        }
        if before.row_heights != after.row_heights && !p.allow.format_rows {
            return refused("change row heights");
        }
        if before.pictures != after.pictures && !p.allow.edit_objects {
            return refused("insert, move or delete pictures");
        }
        Ok(())
    }

    pub(super) fn check_structure(&self) -> Result<(), String> {
        match self.workbook.structure_lock() {
            Some(_) => Err("The workbook's structure is protected: sheets cannot be added, removed, renamed, moved or hidden (Review ▸ Unprotect Workbook)".into()),
            None => Ok(()),
        }
    }

    /// When the active cell is locked on a protected sheet, say so and
    /// return `true`.
    pub(super) fn refuse_locked_cell(&mut self) -> bool {
        let (c, r) = self.cursor();
        if self.cell_locked(c, r) {
            let msg = locked_message(c, r);
            self.status_message = msg.clone();
            self.protection_alert = Some(msg);
            return true;
        }
        false
    }

    /// Locked on a protected sheet (cannot be edited now).
    pub fn cell_locked(&self, col: u32, row: u32) -> bool {
        self.workbook.sheet_protection(&self.sheet_name).is_some()
            && self.workbook.sheet_rules(&self.sheet_name).is_none_or(|r| r.is_locked(col, row))
    }

    /// The cell's formula is hidden by protection.
    pub fn formula_concealed(&self, col: u32, row: u32) -> bool {
        self.workbook.sheet_protection(&self.sheet_name).is_some()
            && self.workbook.sheet_rules(&self.sheet_name).is_some_and(|r| r.formula_hidden(col, row))
            && self.workbook.input(&self.sheet_name, col, row).is_formula()
    }

    pub fn sheet_protection(&self) -> Option<&SheetProtection> {
        self.workbook.sheet_protection(&self.sheet_name)
    }

    pub fn workbook_protected(&self) -> bool {
        self.workbook.structure_lock().is_some()
    }

    /// Protect the current sheet. An empty password protects without one.
    pub fn protect_sheet(&mut self, password: &str, allow: Allow) -> Result<(), String> {
        self.commit_edit();
        if self.sheet_protection().is_some() {
            return Err("The sheet is already protected".into());
        }
        let password = (!password.is_empty()).then(|| PasswordHash::new(password));
        let has_password = password.is_some();
        self.workbook.set_sheet_protection(&self.sheet_name.clone(), Some(SheetProtection { password, allow }))?;
        self.mark_dirty();
        let unlocked = self.workbook.sheet_rules(&self.sheet_name).map_or(0, |r| r.unlocked.len());
        self.status_message = format!(
            "Protected '{}'{}; {}",
            self.sheet_name,
            if has_password { " with a password" } else { "" },
            if unlocked == 0 { "every cell is locked (Unlock cells first to leave some editable)".to_string() } else { format!("{} unlocked range{} stay editable", unlocked, plural(unlocked)) }
        );
        Ok(())
    }

    pub fn unprotect_sheet(&mut self, password: &str) -> Result<(), String> {
        let p = self.sheet_protection().ok_or("The sheet is not protected")?;
        check_password(&p.password, password)?;
        self.workbook.set_sheet_protection(&self.sheet_name.clone(), None)?;
        self.mark_dirty();
        self.status_message = format!("'{}' is no longer protected", self.sheet_name);
        Ok(())
    }

    /// Does unprotecting the sheet need a password?
    pub fn sheet_needs_password(&self) -> bool {
        self.sheet_protection().is_some_and(|p| p.password.is_some())
    }

    pub fn workbook_needs_password(&self) -> bool {
        self.workbook.structure_lock().is_some_and(|p| p.password.is_some())
    }

    pub fn protect_workbook(&mut self, password: &str) -> Result<(), String> {
        if self.workbook_protected() {
            return Err("The workbook is already protected".into());
        }
        let password = (!password.is_empty()).then(|| PasswordHash::new(password));
        self.workbook.set_structure_lock(Some(WorkbookProtection { password }));
        self.mark_dirty();
        self.status_message = "Workbook structure protected: sheets cannot be added, removed, renamed, moved or hidden".into();
        Ok(())
    }

    pub fn unprotect_workbook(&mut self, password: &str) -> Result<(), String> {
        let p = self.workbook.structure_lock().ok_or("The workbook is not protected")?;
        check_password(&p.password, password)?;
        self.workbook.set_structure_lock(None);
        self.mark_dirty();
        self.status_message = "Workbook structure is no longer protected".into();
        Ok(())
    }

    /// Lock (or unlock) the selection for when the sheet is protected.
    pub fn set_locked(&mut self, locked: bool) -> Result<(), String> {
        let sel = self.selection_area();
        let mut rules = self.rules();
        rules.unlocked = add_or_remove(&rules.unlocked, sel, !locked);
        self.apply_with_rules(Vec::new(), Some(rules))?;
        self.status_message = format!("{} {}", self.selection_ref(), if locked { "locked" } else { "unlocked: it stays editable when the sheet is protected" });
        Ok(())
    }

    /// Hide (or show) the selection's formulas while the sheet is protected.
    pub fn set_formulas_hidden(&mut self, hidden: bool) -> Result<(), String> {
        let sel = self.selection_area();
        let mut rules = self.rules();
        rules.hidden_formulas = add_or_remove(&rules.hidden_formulas, sel, hidden);
        self.apply_with_rules(Vec::new(), Some(rules))?;
        self.status_message = format!(
            "Formulas in {} {}",
            self.selection_ref(),
            if hidden { "will be hidden while the sheet is protected" } else { "are shown again" }
        );
        Ok(())
    }

    fn selection_area(&self) -> Bounds {
        let ((c0, r0), (c1, r1)) = self.selection();
        Bounds { c0, r0, c1, r1 }
    }

    // ================================================================= notes

    pub fn note(&self, col: u32, row: u32) -> Option<Note> {
        self.workbook.sheet_rules(&self.sheet_name)?.notes.get(&(col, row)).cloned()
    }

    pub fn has_note(&self, col: u32, row: u32) -> bool {
        self.workbook.sheet_rules(&self.sheet_name).is_some_and(|r| r.notes.contains_key(&(col, row)))
    }

    /// Set the note of a cell; empty text removes it. Undoable.
    pub fn set_note(&mut self, col: u32, row: u32, text: &str) -> Result<(), String> {
        let mut rules = self.rules();
        let text = text.trim_end();
        if text.is_empty() {
            if rules.notes.remove(&(col, row)).is_none() {
                return Err(format!("{} has no note", cell_name(col, row)));
            }
            self.apply_with_rules(Vec::new(), Some(rules))?;
            self.status_message = format!("Deleted the note on {}", cell_name(col, row));
        } else {
            let author = rules.notes.get(&(col, row)).map(|n| n.author.clone()).unwrap_or_default();
            rules.notes.insert((col, row), Note { text: text.to_string(), author });
            self.apply_with_rules(Vec::new(), Some(rules))?;
            self.status_message = format!("Note on {} saved", cell_name(col, row));
        }
        Ok(())
    }

    /// Notes on the current sheet, in reading order.
    pub fn notes(&self) -> Vec<((u32, u32), Note)> {
        let mut out: Vec<((u32, u32), Note)> =
            self.workbook.sheet_rules(&self.sheet_name).map(|r| r.notes.iter().map(|(k, v)| (*k, v.clone())).collect()).unwrap_or_default();
        out.sort_by_key(|((c, r), _)| (*r, *c));
        out
    }

    /// Go to the next note (after the active cell, wrapping around).
    pub fn next_note(&mut self, backwards: bool) -> Result<(), String> {
        let notes = self.notes();
        if notes.is_empty() {
            return Err("No notes on this sheet".into());
        }
        let here = (self.cursor_row, self.cursor_col);
        let key = |((c, r), _): &((u32, u32), Note)| (*r, *c);
        let target = if backwards {
            notes.iter().rev().find(|n| key(n) < here).or(notes.last())
        } else {
            notes.iter().find(|n| key(n) > here).or(notes.first())
        };
        let ((c, r), note) = target.cloned().expect("not empty");
        self.select_cell(c, r);
        self.status_message = format!("Note on {}: {}", cell_name(c, r), note.text.replace('\n', " "));
        Ok(())
    }

    // ============================================================== auditing

    fn check_formula_visible(&self, col: u32, row: u32) -> Result<(), String> {
        if self.formula_concealed(col, row) {
            return Err("The formula is hidden while the sheet is protected".into());
        }
        Ok(())
    }

    fn retrace(&mut self, back_step: u32, forward_step: u32) -> Result<(), String> {
        let (c, r) = self.cursor();
        self.check_formula_visible(c, r)?;
        let (back, forward) = match &self.trace {
            Some(t) if t.sheet == self.sheet_name && t.cell == (c, r) => (t.back + back_step, t.forward + forward_step),
            _ => (back_step, forward_step),
        };
        let trace = trace::trace(&self.workbook, &self.sheet_name, c, r, back, forward);
        let (np, nd) = (trace.precedents.len(), trace.dependents.len());
        let off_sheet = trace.precedents.iter().filter(|p| p.0 != self.sheet_name).count()
            + trace.dependents.iter().filter(|d| d.0 != self.sheet_name).count();
        self.status_message = match (back_step, np, nd) {
            (1, 0, _) => format!("{} reads no other cells", cell_name(c, r)),
            (0, _, 0) => format!("No formula reads {}", cell_name(c, r)),
            _ => format!(
                "{}: {} precedent area{} ({} level{}), {} dependent{} ({} level{}){}",
                cell_name(c, r),
                np,
                plural(np),
                back,
                plural(back as usize),
                nd,
                plural(nd),
                forward,
                plural(forward as usize),
                if off_sheet > 0 { format!("; {} on other sheets", off_sheet) } else { String::new() }
            ),
        };
        self.trace = Some(TraceView { sheet: self.sheet_name.clone(), cell: (c, r), back, forward, trace });
        Ok(())
    }

    /// Show what the active cell reads; again goes one level further.
    pub fn trace_precedents(&mut self) -> Result<(), String> {
        self.retrace(1, 0)
    }

    /// Show what reads the active cell; again goes one level further.
    pub fn trace_dependents(&mut self) -> Result<(), String> {
        self.retrace(0, 1)
    }

    pub fn clear_trace(&mut self) {
        self.trace = None;
        self.status_message = "Arrows removed".into();
    }

    /// Where the active cell's error starts.
    pub fn error_origin_here(&self) -> Option<ErrorOrigin> {
        let (c, r) = self.cursor();
        trace::error_origin(&self.workbook, &self.sheet_name, c, r)
    }

    /// Explain the active cell's error in the status line; with `go`, move
    /// to the cell it starts in.
    pub fn explain_error(&mut self, go: bool) -> Result<(), String> {
        let (c, r) = self.cursor();
        let origin = self.error_origin_here().ok_or_else(|| format!("{} shows no error", cell_name(c, r)))?;
        let text = origin.explain(&self.workbook, &self.sheet_name);
        if go {
            self.goto_place(origin.origin())?;
        }
        self.status_message = text;
        Ok(())
    }

    /// Select a cell on any sheet.
    pub fn goto_place(&mut self, (sheet, c, r): &Place) -> Result<(), String> {
        if *sheet != self.sheet_name {
            self.switch_sheet(sheet)?;
        }
        self.select_cell(*c, *r);
        Ok(())
    }

    /// Start evaluating the active cell's formula step by step.
    pub fn start_evaluation(&mut self) -> Result<(), String> {
        self.commit_edit();
        let (c, r) = self.cursor();
        self.check_formula_visible(c, r)?;
        let steps = step::steps(&self.workbook, &self.sheet_name, c, r)?;
        self.evaluation = Some(Evaluation { sheet: self.sheet_name.clone(), cell: (c, r), steps, pos: 0 });
        self.describe_step();
        Ok(())
    }

    /// Move through the steps (`delta` 1 = next).
    pub fn step_evaluation(&mut self, delta: i32) {
        if let Some(e) = self.evaluation.as_mut() {
            e.pos = (e.pos as i64 + i64::from(delta)).clamp(0, e.steps.len() as i64 - 1) as usize;
        }
        self.describe_step();
    }

    fn describe_step(&mut self) {
        let Some(e) = &self.evaluation else { return };
        let s = e.current();
        self.status_message = format!(
            "Evaluate {} step {}/{}: {}[{}]{} → {}",
            cell_name(e.cell.0, e.cell.1),
            e.pos + 1,
            e.steps.len(),
            &s.text[..s.focus.start],
            &s.text[s.focus.clone()],
            &s.text[s.focus.end..],
            s.result
        );
    }

    pub fn end_evaluation(&mut self) {
        self.evaluation = None;
    }

    pub fn circular_references(&self) -> Vec<Place> {
        self.workbook.circular_cells()
    }

    /// Go to the first circular reference after the active cell.
    pub fn next_circular(&mut self) -> Result<(), String> {
        let cells = self.circular_references();
        if cells.is_empty() {
            return Err("No circular references".into());
        }
        let here = (self.sheet_name.clone(), self.cursor_col, self.cursor_row);
        let i = cells.iter().position(|p| *p == here).map_or(0, |i| (i + 1) % cells.len());
        let target = cells[i].clone();
        self.goto_place(&target)?;
        let names: Vec<String> = cells.iter().take(8).map(|(s, c, r)| format!("{}!{}", s, cell_name(*c, *r))).collect();
        self.status_message = format!("{} cell{} on circular references: {}{}", cells.len(), plural(cells.len()), names.join(", "), if cells.len() > 8 { ", …" } else { "" });
        Ok(())
    }

    // ============================================================= snapshots

    fn snapshot_dir(&self) -> Result<PathBuf, String> {
        let base = self.settings.saving.snapshot_dir().ok_or("No folder for snapshots (set a backup folder in Settings)")?;
        Ok(snapshot::folder(&base, self.file_path.as_deref()))
    }

    /// This workbook's snapshots, oldest first.
    pub fn snapshots(&self) -> Vec<Snapshot> {
        self.snapshot_dir().map(|d| snapshot::list(&d)).unwrap_or_default()
    }

    pub fn take_snapshot(&mut self, name: &str) -> Result<Snapshot, String> {
        self.commit_edit();
        let s = snapshot::take(&self.workbook, &self.sheet_name, &self.snapshot_dir()?, name, SystemTime::now())?;
        self.status_message = format!("Snapshot '{}' taken", s.name);
        Ok(s)
    }

    fn find_snapshot(&self, query: &str) -> Result<Snapshot, String> {
        let all = self.snapshots();
        if all.is_empty() {
            return Err("No snapshots yet (take one with :snap or Review ▸ Take Snapshot)".into());
        }
        snapshot::find(&all, query).cloned().ok_or_else(|| format!("No snapshot '{}' (:snaps lists them)", query))
    }

    fn show_diff(&mut self, against: String, old: &crate::model::Workbook) {
        let d = diff::diff(old, &self.workbook);
        self.status_message = format!("Compared with {}: {}", against, d.summary());
        self.diff_view = Some(DiffView::new(against, d));
    }

    /// Compare the workbook as it is now with a snapshot (`""`: the newest).
    pub fn compare_with_snapshot(&mut self, query: &str) -> Result<(), String> {
        self.commit_edit();
        let s = self.find_snapshot(query)?;
        let old = snapshot::open(&s)?;
        self.show_diff(format!("snapshot '{}' ({})", s.name, s.taken), &old);
        Ok(())
    }

    /// Compare the workbook as it is now with a file (any format that opens).
    pub fn compare_with_file(&mut self, path: &Path) -> Result<(), String> {
        self.commit_edit();
        let old = io::load(path, &self.settings.file_parse_rules())?.workbook;
        let label = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        self.show_diff(label, &old);
        Ok(())
    }

    /// Replace the workbook with a snapshot. A snapshot of the current state
    /// is taken first, so this can be reversed.
    pub fn restore_snapshot(&mut self, query: &str) -> Result<(), String> {
        self.commit_edit();
        self.check_structure()?;
        if self.workbook.sheet_names().iter().any(|s| self.workbook.sheet_protection(s).is_some()) {
            return Err("Unprotect the protected sheets before restoring a snapshot".into());
        }
        let s = self.find_snapshot(query)?;
        let restored = snapshot::open(&s)?;
        let safety = self.take_snapshot(&format!("Before restoring {}", s.name))?;
        self.workbook = restored;
        self.workbook.set_base_dir(self.file_path.as_deref().and_then(Path::parent));
        if !self.workbook.has_sheet(&self.sheet_name) {
            self.sheet_name = self.workbook.visible_sheet_names().first().cloned().unwrap_or_else(|| "Sheet1".into());
        }
        let (c, r) = self.cursor();
        self.select_cell(c, r);
        // Undo steps refer to the old contents.
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.pivots.clear();
        self.trace = None;
        self.evaluation = None;
        self.diff_view = None;
        self.mark_dirty();
        self.status_message = format!("Restored snapshot '{}' (the previous state is snapshot '{}')", s.name, safety.name);
        Ok(())
    }

    pub fn delete_snapshot(&mut self, query: &str) -> Result<(), String> {
        let s = self.find_snapshot(query)?;
        snapshot::delete(&s)?;
        self.status_message = format!("Deleted snapshot '{}'", s.name);
        Ok(())
    }

    /// The change shown at a cell of the current sheet, while comparing.
    pub fn diff_at(&self, col: u32, row: u32) -> Option<Change> {
        self.diff_view.as_ref()?.change_at(&self.sheet_name, col, row)
    }

    /// Go to the next (or previous) changed cell.
    pub fn diff_step(&mut self, delta: i32) -> Result<(), String> {
        let view = self.diff_view.as_ref().ok_or("Nothing is being compared (:diff starts a comparison)")?;
        let places = view.places();
        if places.is_empty() {
            return Err(format!("No changed cells ({})", view.diff.summary()));
        }
        let n = places.len() as i64;
        let pos = match view.pos {
            None if delta < 0 => n - 1,
            None => 0,
            Some(p) => (p as i64 + i64::from(delta)).rem_euclid(n),
        } as usize;
        let (sheet, (c, r), kind) = places[pos].clone();
        let entry = view
            .diff
            .sheets
            .iter()
            .filter(|s| s.name == sheet)
            .flat_map(|s| s.cells.iter())
            .find(|x| x.at == (c, r) && x.kind == kind)
            .cloned();
        self.goto_place(&(sheet, c, r))?;
        if let Some(v) = self.diff_view.as_mut() {
            v.pos = Some(pos);
        }
        if let Some(e) = entry {
            let (before, after) = match kind {
                Change::Recalculated => (e.before_value, e.after_value),
                _ => (e.before, e.after),
            };
            self.status_message = format!("Change {}/{}: {} {}: {} → {}", pos + 1, n, cell_name(c, r), kind.label(), quote(&before), quote(&after));
        }
        Ok(())
    }

    /// Write the comparison to a new sheet.
    pub fn diff_report(&mut self) -> Result<(), String> {
        self.check_structure()?;
        let rows = self.diff_view.as_ref().ok_or("Nothing is being compared (:diff starts a comparison)")?.diff.report_rows();
        let name = (1..).map(|i| if i == 1 { "Changes".to_string() } else { format!("Changes {}", i) }).find(|n| !self.workbook.has_sheet(n)).expect("unbounded");
        self.workbook.add_sheet(&name)?;
        self.switch_sheet(&name)?;
        let cells: Vec<(u32, u32, CellInput)> = rows
            .iter()
            .enumerate()
            .flat_map(|(r, row)| row.iter().enumerate().filter(|(_, t)| !t.is_empty()).map(move |(c, t)| (c as u32, r as u32, CellInput::Text(t.clone()))))
            .collect();
        self.apply(cells)?;
        self.select_cell(0, 0);
        self.status_message = format!("Wrote {} change{} to sheet '{}'", rows.len() - 1, plural(rows.len() - 1), name);
        Ok(())
    }

    pub fn close_diff(&mut self) {
        self.diff_view = None;
        self.status_message = "Comparison closed".into();
    }

    // ============================================================== commands

    pub(super) fn review_command(&mut self, cmd: &str, arg: Option<&str>) -> Option<Result<(), String>> {
        Some(match cmd {
            ":note" => {
                let (c, r) = self.cursor();
                match arg {
                    None => {
                        self.status_message = match self.note(c, r) {
                            Some(n) => format!("Note on {}: {}", cell_name(c, r), n.text.replace('\n', " ")),
                            None => format!("{} has no note (:note <text> adds one)", cell_name(c, r)),
                        };
                        Ok(())
                    }
                    Some("off" | "delete" | "-") => self.set_note(c, r, ""),
                    // `\n` typed in a command starts a new line.
                    Some(text) => self.set_note(c, r, &text.replace("\\n", "\n")),
                }
            }
            ":notes" => self.next_note(arg == Some("prev")),
            ":protect" => {
                let mut allow = Allow::default();
                let mut password = Vec::new();
                for word in arg.unwrap_or("").split(' ').filter(|w| !w.is_empty()) {
                    match word.strip_prefix("allow=") {
                        Some(list) => {
                            for item in list.split(',') {
                                match item.trim().to_ascii_lowercase().as_str() {
                                    "sort" => allow.sort = true,
                                    "filter" | "autofilter" => allow.auto_filter = true,
                                    "format" | "formats" | "cf" => allow.format_cells = true,
                                    "rows" | "hide" => allow.format_rows = true,
                                    "notes" | "comments" | "objects" => allow.edit_objects = true,
                                    other => return Some(Err(format!("Unknown permission '{}' (sort, filter, format, rows, notes)", other))),
                                }
                            }
                        }
                        None => password.push(word),
                    }
                }
                self.protect_sheet(&password.join(" "), allow)
            }
            ":unprotect" => self.unprotect_sheet(arg.unwrap_or("")),
            ":protectbook" => self.protect_workbook(arg.unwrap_or("")),
            ":unprotectbook" => self.unprotect_workbook(arg.unwrap_or("")),
            ":lock" => self.set_locked(true),
            ":unlock" => self.set_locked(false),
            ":hideformula" => self.set_formulas_hidden(true),
            ":showformula" => self.set_formulas_hidden(false),
            ":trace" => match arg {
                None | Some("pre" | "precedents") => self.trace_precedents(),
                Some("dep" | "dependents") => self.trace_dependents(),
                Some("off") => {
                    self.clear_trace();
                    Ok(())
                }
                Some(other) => Err(format!("Usage: :trace [dep|off] (not '{}')", other)),
            },
            ":why" => self.explain_error(arg == Some("go")),
            ":eval" => match arg {
                None | Some("next") if self.evaluation.as_ref().is_some_and(|e| e.cell == self.cursor() && e.sheet == self.sheet_name) => {
                    self.step_evaluation(1);
                    Ok(())
                }
                Some("prev") => {
                    self.step_evaluation(-1);
                    Ok(())
                }
                Some("off") => {
                    self.end_evaluation();
                    Ok(())
                }
                None | Some("next") => self.start_evaluation(),
                Some(other) => Err(format!("Usage: :eval [next|prev|off] (not '{}')", other)),
            },
            ":circ" => self.next_circular(),
            ":snap" => self.take_snapshot(arg.unwrap_or("")).map(|_| ()),
            ":snaps" => {
                let all = self.snapshots();
                self.status_message = if all.is_empty() {
                    "No snapshots yet (:snap [name] takes one)".into()
                } else {
                    all.iter().enumerate().map(|(i, s)| format!("{}. {} ({})", i + 1, s.name, s.taken)).collect::<Vec<_>>().join(" · ")
                };
                Ok(())
            }
            ":restore" => self.restore_snapshot(arg.unwrap_or("")),
            ":delsnap" => match arg {
                Some(q) => self.delete_snapshot(q),
                None => Err("Usage: :delsnap <name or number>".into()),
            },
            ":diff" => match arg {
                Some("next") => self.diff_step(1),
                Some("prev") => self.diff_step(-1),
                Some("report") => self.diff_report(),
                Some("off") => {
                    self.close_diff();
                    Ok(())
                }
                Some(target) if Path::new(target).extension().is_some() && Path::new(target).is_file() => self.compare_with_file(Path::new(target)),
                other => self.compare_with_snapshot(other.unwrap_or("")),
            },
            _ => return None,
        })
    }
}

fn quote(s: &str) -> String {
    if s.is_empty() { "(empty)".into() } else { format!("\"{}\"", s) }
}

/// `ranges` with `area` added (`add`) or cut out.
fn add_or_remove(ranges: &[Bounds], area: Bounds, add: bool) -> Vec<Bounds> {
    let mut out: Vec<Bounds> = ranges.iter().flat_map(|b| tools::subtract(*b, area)).collect();
    if add {
        out.push(area);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formula::value::Value;
    use crate::model::Workbook;

    fn state(rows: &[&[&str]]) -> AppState {
        let mut wb = Workbook::new();
        for (r, row) in rows.iter().enumerate() {
            for (c, text) in row.iter().enumerate() {
                if !text.is_empty() {
                    wb.set_cell_text("Sheet1", c as u32, r as u32, text).unwrap();
                }
            }
        }
        let mut s = AppState::new(wb, "Sheet1".to_string());
        let dir = std::env::temp_dir().join(format!("potatosheet_review_{}_{}", std::process::id(), rows.len()));
        let _ = std::fs::remove_dir_all(&dir);
        s.settings.saving.backup_folder = dir.to_string_lossy().into_owned();
        s
    }

    fn cmd(s: &mut AppState, c: &str) {
        s.process_command(c).unwrap_or_else(|e| panic!("{}: {}", c, e));
    }

    #[test]
    fn notes_are_undoable() {
        let mut s = state(&[&["a"]]);
        cmd(&mut s, ":note Check this\\nwith the team");
        assert_eq!(s.note(0, 0).unwrap().text, "Check this\nwith the team");
        s.select_cell(3, 5);
        s.set_note(3, 5, "second").unwrap();
        s.select_cell(0, 0);
        cmd(&mut s, ":notes");
        assert_eq!(s.cursor(), (3, 5));
        s.undo();
        assert!(!s.has_note(3, 5));
        s.select_cell(0, 0);
        cmd(&mut s, ":note off");
        assert!(s.note(0, 0).is_none());
        assert!(s.set_note(0, 0, "").is_err());
    }

    #[test]
    fn protection_locks_cells_and_structure() {
        let mut s = state(&[&["1", "=A1*2", "3"]]);
        s.select_cell(2, 0);
        cmd(&mut s, ":unlock");
        s.select_cell(1, 0);
        cmd(&mut s, ":hideformula");
        cmd(&mut s, ":protect allow=sort");
        // Locked cells refuse edits; unlocked ones take them.
        s.select_cell(0, 0);
        s.start_edit_with("5");
        assert!(!s.editing && s.protection_alert.is_some());
        s.set_cell_text(0, 0, "5");
        assert_eq!(s.cell_value(0, 0), Value::Number(1.0));
        s.set_cell_text(2, 0, "9");
        assert_eq!(s.cell_value(2, 0), Value::Number(9.0));
        // Hidden formulas show nothing and copy as values.
        assert_eq!(s.raw_cell_text(1, 0), "");
        s.select_cell(1, 0);
        assert_eq!(s.copy_selection(), "2");
        assert!(s.start_evaluation().is_err());
        // Rules need permission; notes are not allowed here.
        assert!(s.set_note(2, 0, "x").is_err());
        assert!(s.process_command(":cf >1 red").is_err());
        // Undo cannot reach past protection into locked cells.
        s.unprotect_sheet("").unwrap();
        s.set_cell_text(0, 0, "7");
        cmd(&mut s, ":protect");
        s.undo();
        assert_eq!(s.cell_value(0, 0), Value::Number(7.0), "undo refused");
        // Passwords.
        cmd(&mut s, ":unprotect");
        cmd(&mut s, ":protect pass word");
        assert!(s.sheet_needs_password());
        assert!(s.unprotect_sheet("wrong").is_err());
        cmd(&mut s, ":unprotect pass word");
        assert!(s.sheet_protection().is_none());
        // Workbook structure.
        cmd(&mut s, ":protectbook");
        assert!(s.add_sheet().is_none());
        assert!(s.rename_sheet("Sheet1", "X").is_err());
        assert!(s.process_command(":sheet New").is_err());
        cmd(&mut s, ":unprotectbook");
        assert!(s.add_sheet().is_some());
    }

    #[test]
    fn auditing_commands() {
        let mut s = state(&[&["0", "=10/A1", "=B1+1", "=C1*2"]]);
        s.select_cell(3, 0);
        cmd(&mut s, ":why");
        assert!(s.status_message.starts_with("#DIV/0! comes from B1"), "{}", s.status_message);
        cmd(&mut s, ":why go");
        assert_eq!(s.cursor(), (1, 0));
        s.select_cell(2, 0);
        cmd(&mut s, ":trace");
        cmd(&mut s, ":trace");
        let t = s.trace.clone().unwrap();
        assert_eq!((t.back, t.forward), (2, 0));
        assert_eq!(t.trace.precedents.len(), 2);
        cmd(&mut s, ":trace dep");
        assert_eq!(s.trace.as_ref().unwrap().trace.dependents, vec![("Sheet1".to_string(), 3, 0, 1)]);
        cmd(&mut s, ":trace off");
        assert!(s.trace.is_none());
        cmd(&mut s, ":eval");
        assert!(s.status_message.contains("step 1/2: [B1]+1 → #DIV/0!"), "{}", s.status_message);
        cmd(&mut s, ":eval");
        assert!(s.evaluation.as_ref().unwrap().done());
        assert!(s.status_message.ends_with("→ #DIV/0!"), "{}", s.status_message);
        // Editing ends the step-through.
        s.set_cell_text(0, 0, "5");
        assert!(s.evaluation.is_none());
        // Circular references.
        s.set_cell_text(5, 0, "=G1");
        s.set_cell_text(6, 0, "=F1");
        s.set_cell_text(7, 0, "=G1+1");
        cmd(&mut s, ":circ");
        assert_eq!(s.circular_references().len(), 2, "H1 only reads the loop");
        assert_eq!(s.cursor(), (5, 0));
    }

    #[test]
    fn snapshots_compare_and_restore() {
        let mut s = state(&[&["Item", "Qty"], &["pear", "5"], &["kiwi", "7"], &["", "=SUM(B2:B3)"]]);
        cmd(&mut s, ":snap before");
        s.set_cell_text(1, 1, "6");
        s.set_note(0, 1, "checked").unwrap();
        cmd(&mut s, ":diff");
        let v = s.diff_view.as_ref().unwrap();
        assert!(v.against.starts_with("snapshot 'before'"));
        assert_eq!(s.diff_at(1, 1), Some(Change::Edited));
        assert_eq!(s.diff_at(1, 3), Some(Change::Recalculated));
        assert!(s.status_message.contains("1 changed, 1 new result, 1 other change"), "{}", s.status_message);
        s.select_cell(0, 0);
        cmd(&mut s, ":diff next");
        assert_eq!(s.cursor(), (1, 1));
        assert!(s.status_message.contains("\"5\" → \"6\""), "{}", s.status_message);
        cmd(&mut s, ":diff report");
        assert_eq!(s.sheet_name, "Changes");
        assert_eq!(s.cell_display(2, 1), "changed");
        s.switch_sheet("Sheet1").unwrap();
        cmd(&mut s, ":restore before");
        assert_eq!(s.cell_value(1, 1), Value::Number(5.0));
        assert!(!s.workbook.has_sheet("Changes"));
        let names: Vec<String> = s.snapshots().iter().map(|x| x.name.clone()).collect();
        assert_eq!(names, vec!["before", "Before restoring before"]);
        cmd(&mut s, ":restore last");
        assert_eq!(s.cell_value(1, 1), Value::Number(6.0));
        assert_eq!(s.note(0, 1).unwrap().text, "checked", "notes survive snapshots");
        cmd(&mut s, ":delsnap 1");
        assert_eq!(s.snapshots().len(), 2);
        let _ = std::fs::remove_dir_all(&s.settings.saving.backup_folder);
    }
}
