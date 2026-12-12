//! Data tools on the controller: sort, filter, hidden rows, remove
//! duplicates, validation, conditional formatting, text to columns, flash
//! fill, goal seek and pivot tables, each as one undoable step, plus the
//! `:` commands that reach them from the keyboard.

use std::collections::BTreeSet;

use super::{cell_name, col_label, plural, AppState};
use crate::formula::ast::Bounds;
use crate::model::address::parse_a1;
use crate::model::rules::{
    AutoFilter, CellStyle, CfRule, Compare, CondFormat, Criterion, ErrorStyle, ScalePoint, SheetRules, TextTest, Validation,
    ValidationKind,
};
use crate::model::CellInput;
use crate::tools::condfmt::{preset_scale, CellLook};
use crate::tools::pivot::{Agg, Pivot, PivotSpec, ValueField};
use crate::tools::sort::{SortKey, SortSpec};
use crate::tools::text_columns::Split;
use crate::tools::validate::Violation;
use crate::tools::{self, current_region};

/// An entry a "warning" validation rule questioned: keep it or go back?
#[derive(Debug, Clone, PartialEq)]
pub struct PendingEntry {
    pub col: u32,
    pub row: u32,
    pub text: String,
    pub violation: Violation,
}

impl AppState {
    pub(super) fn rules(&self) -> SheetRules {
        self.workbook.sheet_rules(&self.sheet_name).cloned().unwrap_or_default()
    }

    /// Rows a filter hides on the current sheet.
    pub(super) fn row_filtered(&self, row: u32) -> bool {
        self.workbook.sheet_rules(&self.sheet_name).is_some_and(|r| r.filtered_rows.contains(&row))
    }

    /// The block a data command works on: the selection, or the data
    /// around the active cell when only one cell is selected.
    pub fn data_range(&self) -> Bounds {
        let ((c0, r0), (c1, r1)) = self.selection();
        if self.has_range() {
            // Whole columns or rows stop at the data.
            let (uc, ur) = self.used_extent().unwrap_or((c0, r0));
            return Bounds { c0, r0, c1: c1.min(uc.max(c0)), r1: r1.min(ur.max(r0)) };
        }
        current_region(&self.workbook, &self.sheet_name, c0, r0)
    }

    pub(crate) fn selection_bounds(&self) -> Bounds {
        let ((c0, r0), (c1, r1)) = self.selection();
        Bounds { c0, r0, c1, r1 }
    }

    // ------------------------------------------------------------- validation

    /// Check typed text against the cell's rule. `true` lets it through.
    pub(super) fn validate_entry(&mut self, col: u32, row: u32, text: &str) -> bool {
        self.validation_alert = None;
        let rules = self.settings.parse_rules();
        let input = CellInput::parse_with(text, &rules);
        let value = match &input {
            CellInput::Formula(f) => match self.workbook.evaluate_at(&self.sheet_name, col, row, &f.source()) {
                Ok(o) => tools::first_value(&o),
                Err(_) => return true,
            },
            other => other.constant_value().unwrap_or_default(),
        };
        if self.pending_entry.as_ref().is_some_and(|p| p.col == col && p.row == row && p.text == text) {
            // The user already said to keep it.
            self.pending_entry = None;
            return true;
        }
        match tools::validate::check(&self.workbook, &self.sheet_name, col, row, &value) {
            Ok(()) => true,
            Err(v) => match v.style {
                ErrorStyle::Stop => {
                    self.status_message = format!("{}: {}", v.title, v.message);
                    self.validation_alert = Some(v);
                    false
                }
                ErrorStyle::Warning => {
                    self.status_message = format!("{}: {} Keep it? (y/n)", v.title, v.message);
                    self.pending_entry = Some(PendingEntry { col, row, text: text.to_string(), violation: v });
                    false
                }
                ErrorStyle::Information => {
                    self.status_message = format!("{}: {}", v.title, v.message);
                    self.validation_alert = Some(v);
                    true
                }
            },
        }
    }

    /// Answer a warning about an entry: keep it, or go back to editing.
    pub fn confirm_pending(&mut self, keep: bool) {
        let Some(p) = self.pending_entry.clone() else { return };
        if keep {
            self.editing = true;
            self.edit_buffer = p.text;
            // validate_entry sees the pending entry and lets it through.
            self.commit_edit();
            self.pending_entry = None;
        } else {
            self.pending_entry = None;
            self.editing = true;
            self.edit_buffer = p.text;
            self.status_message = "Entry not kept; edit it or press Esc".to_string();
        }
    }

    /// The validation rule of the active cell.
    pub fn validation_here(&self) -> Option<Validation> {
        let (c, r) = self.cursor();
        tools::validate::rule_at(self.workbook.sheet_rules(&self.sheet_name)?, c, r).cloned()
    }

    /// The drop-down items for a cell, if its rule is a list with a drop-down.
    pub fn list_choices(&self, col: u32, row: u32) -> Option<Vec<String>> {
        let rules = self.workbook.sheet_rules(&self.sheet_name)?;
        let rule = tools::validate::rule_at(rules, col, row)?;
        (rule.kind == ValidationKind::List && rule.dropdown)
            .then(|| tools::validate::list_items(&self.workbook, &self.sheet_name, rule, col, row))
    }

    /// The message a cell's rule shows when it is selected.
    pub fn input_message(&self, col: u32, row: u32) -> Option<(String, String)> {
        let rules = self.workbook.sheet_rules(&self.sheet_name)?;
        let rule = tools::validate::rule_at(rules, col, row)?;
        (!rule.input_message.is_empty()).then(|| (rule.input_title.clone(), rule.input_message.clone()))
    }

    /// Put a validation rule on the selection (replacing older rules there).
    pub fn add_validation(&mut self, mut rule: Validation) -> Result<(), String> {
        if rule.ranges.is_empty() {
            rule.ranges = vec![self.selection_bounds()];
        }
        tools::validate::check_rule(&rule)?;
        let mut rules = self.rules();
        let what = rule.kind.label();
        tools::validate::add_rule(&mut rules, rule);
        self.apply_with_rules(Vec::new(), Some(rules))?;
        self.status_message = format!("{} rule set on {}", what, self.selection_ref());
        Ok(())
    }

    /// Remove validation from the selection.
    pub fn clear_validation(&mut self) {
        let mut rules = self.rules();
        tools::validate::remove_rules_in(&mut rules, &[self.selection_bounds()]);
        if self.apply_with_rules(Vec::new(), Some(rules)).is_err() {
            return;
        }
        self.status_message = format!("Validation cleared from {}", self.selection_ref());
    }

    /// Cells breaking their rules (for "circle invalid data").
    pub fn invalid_cells(&self) -> Vec<(u32, u32)> {
        tools::validate::invalid_cells(&self.workbook, &self.sheet_name)
    }

    // ------------------------------------------------------------------ sort

    /// Sort the data range by `keys`; `header` `None` guesses.
    pub fn sort_data(&mut self, keys: Vec<SortKey>, header: Option<bool>) -> Result<(), String> {
        self.commit_edit();
        if self.workbook.sheet_protection(&self.sheet_name).is_some_and(|p| !p.allow.sort) {
            return Err("The sheet is protected: sorting is not allowed (Review ▸ Unprotect Sheet)".into());
        }
        let bounds = self.data_range();
        let header = header.unwrap_or_else(|| tools::sort::guess_header(&self.workbook, &self.sheet_name, bounds));
        let spec = SortSpec { bounds, keys, header, case_sensitive: false };
        let writes = tools::sort::sort(&self.workbook, &self.sheet_name, &spec)?;
        // A filter over this range is reapplied to the new order.
        let rules = self.rules();
        let rules = match &rules.filter {
            Some(f) if f.bounds.c0 <= bounds.c1 && bounds.c0 <= f.bounds.c1 && f.bounds.r0 <= bounds.r1 && bounds.r0 <= f.bounds.r1 => {
                Some(rules.clone())
            }
            _ => None,
        };
        self.apply_with_rules(writes, None)?;
        if let Some(r) = rules {
            let filter = r.filter.clone().expect("checked");
            let hidden = tools::filter::hidden_rows(&self.workbook, &self.sheet_name, &filter);
            let _ = self.workbook.set_sheet_rules(&self.sheet_name, SheetRules { filtered_rows: hidden, ..r });
        }
        let b = Bounds { r0: if header { bounds.r0 + 1 } else { bounds.r0 }, ..bounds };
        self.status_message = format!("Sorted {}:{}", cell_name(b.c0, b.r0), cell_name(b.c1, b.r1));
        Ok(())
    }

    /// Sort by the active cell's column (the A→Z / Z→A buttons).
    pub fn sort_by_cursor_column(&mut self, descending: bool) -> Result<(), String> {
        let col = self.cursor_col;
        self.sort_data(vec![SortKey { col, descending }], None)
    }

    // ---------------------------------------------------------------- filter

    pub fn filter(&self) -> Option<AutoFilter> {
        self.workbook.sheet_rules(&self.sheet_name)?.filter.clone()
    }

    /// Turn the AutoFilter on (over the data range) or off.
    pub fn toggle_filter(&mut self) -> Result<(), String> {
        self.commit_edit();
        let mut rules = self.rules();
        if rules.filter.is_some() {
            rules.filter = None;
            rules.filtered_rows.clear();
            self.apply_with_rules(Vec::new(), Some(rules))?;
            self.status_message = "Filter off".to_string();
            return Ok(());
        }
        let b = self.data_range();
        if b.height() < 2 {
            return Err("Select a range with a header row and data below it".to_string());
        }
        rules.filter = Some(AutoFilter::new(b));
        self.apply_with_rules(Vec::new(), Some(rules))?;
        self.status_message = format!("Filter on {}:{}", cell_name(b.c0, b.r0), cell_name(b.c1, b.r1));
        Ok(())
    }

    /// Set (or with `None` clear) the criterion of one filter column.
    pub fn set_filter(&mut self, col: u32, criterion: Option<Criterion>) -> Result<(), String> {
        let mut rules = self.rules();
        let Some(f) = rules.filter.as_mut() else {
            return Err("Turn the filter on first (:filter)".to_string());
        };
        if col < f.bounds.c0 || col > f.bounds.c1 {
            return Err(format!("Column {} is not part of the filter", col_label(col)));
        }
        match criterion {
            Some(c) => {
                f.criteria.insert(col, c);
            }
            None => {
                f.criteria.remove(&col);
            }
        }
        let filter = f.clone();
        rules.filtered_rows = tools::filter::hidden_rows(&self.workbook, &self.sheet_name, &filter);
        let hidden = rules.filtered_rows.len();
        self.apply_with_rules(Vec::new(), Some(rules))?;
        let shown = filter.data_rows().count() - hidden;
        self.status_message = format!("{} of {} rows shown", shown, filter.data_rows().count());
        Ok(())
    }

    /// Clear every criterion (the filter stays on).
    pub fn clear_filters(&mut self) {
        let mut rules = self.rules();
        if let Some(f) = rules.filter.as_mut() {
            f.criteria.clear();
        }
        rules.filtered_rows.clear();
        if self.apply_with_rules(Vec::new(), Some(rules)).is_err() {
            return;
        }
        self.status_message = "All rows shown".to_string();
    }

    /// Filter again after the data changed.
    pub fn reapply_filter(&mut self) {
        let mut rules = self.rules();
        if let Some(f) = &rules.filter {
            rules.filtered_rows = tools::filter::hidden_rows(&self.workbook, &self.sheet_name, f);
            if self.apply_with_rules(Vec::new(), Some(rules)).is_err() {
                return;
            }
            self.status_message = "Filter reapplied".to_string();
        }
    }

    /// The values a filter button lists for `col`, and whether there are blanks.
    pub fn filter_values(&self, col: u32) -> (Vec<(String, usize)>, bool) {
        match self.filter() {
            Some(f) => tools::filter::column_values(&self.workbook, &self.sheet_name, &f, col),
            None => (Vec::new(), false),
        }
    }

    // ------------------------------------------------------------ hidden rows

    /// Hide or show the selected rows.
    pub fn set_rows_hidden(&mut self, hide: bool) {
        let ((_, r0), (_, r1)) = self.selection();
        let r1 = r1.min(self.used_extent().map_or(r0, |(_, r)| r.max(r0)));
        let mut rules = self.rules();
        for r in r0..=r1 {
            if hide {
                rules.hidden_rows.insert(r);
            } else {
                rules.hidden_rows.remove(&r);
            }
        }
        if hide {
            // Keep the cursor on a visible row.
            let below = (r1 + 1..=crate::model::MAX_ROW).find(|r| !rules.row_hidden(*r));
            if self.apply_with_rules(Vec::new(), Some(rules)).is_err() {
                return;
            }
            if let Some(r) = below {
                let c = self.cursor_col;
                self.select_cell(c, r);
            }
        } else {
            if self.apply_with_rules(Vec::new(), Some(rules)).is_err() {
                return;
            }
        }
        let n = r1 - r0 + 1;
        self.status_message = format!("{} {} row{}", if hide { "Hid" } else { "Showed" }, n, plural(n as usize));
    }

    // ------------------------------------------------------- remove duplicates

    /// Remove duplicate rows of the data range, comparing `cols` (all when
    /// empty). Returns how many rows were removed.
    pub fn remove_duplicates(&mut self, cols: Vec<u32>, header: Option<bool>) -> Result<usize, String> {
        self.commit_edit();
        let b = self.data_range();
        let header = header.unwrap_or_else(|| tools::sort::guess_header(&self.workbook, &self.sheet_name, b));
        let d = tools::dedupe::remove_duplicates(&self.workbook, &self.sheet_name, b, &cols, header)?;
        self.apply(d.writes)?;
        self.status_message = format!("{} duplicate row{} removed; {} unique row{} remain", d.removed, plural(d.removed), d.kept, plural(d.kept));
        Ok(d.removed)
    }

    // ----------------------------------------------------- conditional formats

    /// Add a conditional format over the selection (highest priority).
    pub fn add_cond_format(&mut self, mut f: CondFormat) -> Result<(), String> {
        if f.ranges.is_empty() {
            f.ranges = vec![self.data_range_or_selection()];
        }
        if let CfRule::Formula(src) | CfRule::CellValue { formula1: src, .. } = &f.rule {
            crate::formula::parser::parse_formula(src.trim().trim_start_matches('=')).map_err(|e| format!("'{}': {}", src, e))?;
        }
        let mut rules = self.rules();
        let what = f.rule.describe();
        rules.formats.insert(0, f);
        self.apply_with_rules(Vec::new(), Some(rules))?;
        self.status_message = format!("Format added: {}", what);
        Ok(())
    }

    /// Whole-column selections format only the data; a single cell its own block.
    fn data_range_or_selection(&self) -> Bounds {
        if self.has_range() { self.data_range() } else { self.selection_bounds() }
    }

    /// Conditional formats touching the selection, with their index (priority order).
    pub fn cond_formats_here(&self) -> Vec<(usize, CondFormat)> {
        let sel = self.selection_bounds();
        let Some(rules) = self.workbook.sheet_rules(&self.sheet_name) else { return Vec::new() };
        rules
            .formats
            .iter()
            .enumerate()
            .filter(|(_, f)| f.ranges.iter().any(|b| b.c0 <= sel.c1 && sel.c0 <= b.c1 && b.r0 <= sel.r1 && sel.r0 <= b.r1))
            .map(|(i, f)| (i, f.clone()))
            .collect()
    }

    pub fn remove_cond_format(&mut self, index: usize) {
        let mut rules = self.rules();
        if index < rules.formats.len() {
            rules.formats.remove(index);
            if self.apply_with_rules(Vec::new(), Some(rules)).is_err() {
                return;
            }
            self.status_message = "Format removed".to_string();
        }
    }

    /// Remove conditional formats from the selection.
    pub fn clear_cond_formats(&mut self) {
        let cut = self.selection_bounds();
        let mut rules = self.rules();
        for f in &mut rules.formats {
            f.ranges = f.ranges.iter().flat_map(|b| tools::subtract(*b, cut)).collect();
        }
        rules.formats.retain(|f| !f.ranges.is_empty());
        if self.apply_with_rules(Vec::new(), Some(rules)).is_err() {
            return;
        }
        self.status_message = format!("Formats cleared from {}", self.selection_ref());
    }

    /// How conditional formatting draws a cell of the current sheet.
    pub fn cell_look(&self, col: u32, row: u32) -> Option<CellLook> {
        self.formatter.borrow_mut().look(&self.workbook, &self.sheet_name, col, row)
    }

    // ------------------------------------------------------ text to columns

    /// Split the selected column (or the active cell's column of data).
    pub fn text_to_columns(&mut self, how: Split) -> Result<(), String> {
        self.commit_edit();
        let mut b = self.data_range();
        if !self.has_range() || b.width() > 1 {
            b = Bounds { c0: self.cursor_col, c1: self.cursor_col, ..b };
        }
        let rules = self.settings.parse_rules();
        let s = tools::text_columns::split_column(&self.workbook, &self.sheet_name, b, &how, b.c0, &rules)?;
        self.apply(s.writes)?;
        self.status_message = if s.overwritten > 0 {
            format!("Split into {} columns; {} cell{} to the right replaced (undo to restore)", s.columns, s.overwritten, plural(s.overwritten))
        } else {
            format!("Split into {} columns", s.columns)
        };
        Ok(())
    }

    // ------------------------------------------------------------ flash fill

    /// Fill the active cell's column from the examples typed in it.
    pub fn flash_fill(&mut self) -> Result<(), String> {
        self.commit_edit();
        let (c, r) = self.cursor();
        let region = current_region(&self.workbook, &self.sheet_name, c, r);
        let f = tools::flash_fill::flash_fill(&self.workbook, &self.sheet_name, region, c)?;
        self.apply(f.writes)?;
        self.status_message = format!("Flash Fill: {} cell{} ({})", f.filled, plural(f.filled), f.description);
        Ok(())
    }

    // ------------------------------------------------------------ goal seek

    /// Change `changing` until the formula in `set` equals `target`.
    pub fn goal_seek(&mut self, set: (u32, u32), target: f64, changing: (u32, u32)) -> Result<f64, String> {
        self.commit_edit();
        let s = tools::goal_seek::goal_seek(&self.workbook, &self.sheet_name, set, target, changing)?;
        self.apply(vec![(changing.0, changing.1, CellInput::Number(s.input))])?;
        self.status_message = format!(
            "Goal Seek: {} = {} makes {} = {}",
            cell_name(changing.0, changing.1),
            self.format_number(s.input),
            cell_name(set.0, set.1),
            self.format_number(s.result)
        );
        Ok(s.input)
    }

    // ---------------------------------------------------------------- pivot

    /// Make a pivot table from `spec` on a new sheet (or at `dest`).
    pub fn create_pivot(&mut self, spec: PivotSpec, dest: Option<(String, u32, u32)>) -> Result<String, String> {
        self.commit_edit();
        let table = tools::pivot::build(&self.workbook, &spec)?;
        let n = self.pivots.len() + 1;
        let (sheet, col, row) = match dest {
            Some(d) => d,
            None => {
                let mut k = n;
                let name = loop {
                    let candidate = format!("Pivot{}", k);
                    if !self.workbook.has_sheet(&candidate) {
                        break candidate;
                    }
                    k += 1;
                };
                self.check_structure()?;
                self.workbook.add_sheet(&name)?;
                (name, 0, 0)
            }
        };
        let (writes, bounds) = tools::pivot::place(&self.workbook, &sheet, (col, row), &table, None)?;
        let back = self.sheet_name.clone();
        self.sheet_name = sheet.clone();
        self.apply(writes)?;
        let name = format!("PivotTable{}", n);
        self.pivots.push(Pivot { name: name.clone(), spec, sheet: sheet.clone(), bounds });
        if back != sheet {
            self.select_cell(col, row);
        }
        self.status_message = format!("{} made on {}", name, sheet);
        Ok(name)
    }

    /// Rebuild every pivot table from its data. Pivots whose output was
    /// removed (or undone) are forgotten.
    pub fn refresh_pivots(&mut self) -> Result<usize, String> {
        self.commit_edit();
        let back = self.sheet_name.clone();
        let mut kept = Vec::new();
        let mut done = 0;
        for mut p in std::mem::take(&mut self.pivots) {
            let anchor = (p.bounds.c0, p.bounds.r0);
            if !self.workbook.has_sheet(&p.sheet) || matches!(self.workbook.input(&p.sheet, anchor.0, anchor.1), CellInput::Empty) && self.workbook.filled_cells(&p.sheet, p.bounds).is_empty() {
                continue;
            }
            let table = tools::pivot::build(&self.workbook, &p.spec)?;
            let (writes, bounds) = tools::pivot::place(&self.workbook, &p.sheet, anchor, &table, Some(p.bounds))?;
            self.sheet_name = p.sheet.clone();
            self.apply(writes)?;
            p.bounds = bounds;
            kept.push(p);
            done += 1;
        }
        self.pivots = kept;
        self.sheet_name = back;
        self.status_message = format!("{} pivot table{} refreshed", done, plural(done));
        Ok(done)
    }

    // -------------------------------------------------------------- commands

    /// The data `:` commands. `None` when `cmd` is not one of them.
    pub(super) fn data_command(&mut self, cmd: &str, arg: Option<&str>) -> Option<Result<(), String>> {
        Some(match cmd {
            ":sort" => self.cmd_sort(arg.unwrap_or("")),
            ":filter" => self.cmd_filter(arg),
            ":hiderows" => {
                self.set_rows_hidden(true);
                Ok(())
            }
            ":unhiderows" | ":showrows" => {
                self.set_rows_hidden(false);
                Ok(())
            }
            ":dedupe" | ":removedup" => self.cmd_columns(arg).and_then(|cols| self.remove_duplicates(cols, None).map(|_| ())),
            ":validate" | ":valid" => self.cmd_validate(arg.unwrap_or("")),
            ":invalid" => {
                let cells = self.invalid_cells();
                self.status_message = if cells.is_empty() {
                    "Every value follows its rule".to_string()
                } else {
                    let names: Vec<String> = cells.iter().take(12).map(|&(c, r)| cell_name(c, r)).collect();
                    format!("{} invalid: {}{}", cells.len(), names.join(", "), if cells.len() > 12 { ", …" } else { "" })
                };
                if let Some(&(c, r)) = cells.first() {
                    self.select_cell(c, r);
                }
                Ok(())
            }
            ":pick" => self.cmd_pick(arg),
            ":cf" => self.cmd_cond_format(arg.unwrap_or("")),
            ":t2c" | ":split" => self.cmd_split(arg.unwrap_or("comma")),
            ":flash" | ":flashfill" => self.flash_fill(),
            ":goal" | ":goalseek" => self.cmd_goal(arg.unwrap_or("")),
            ":pivot" => self.cmd_pivot(arg.unwrap_or("")),
            _ => return None,
        })
    }

    fn col_arg(&self, text: &str) -> Result<u32, String> {
        parse_a1(&format!("{}1", text.trim().trim_start_matches('$').to_ascii_uppercase()))
            .map(|a| a.col)
            .ok_or_else(|| format!("'{}' is not a column letter", text.trim()))
    }

    fn cell_arg(&self, text: &str) -> Result<(u32, u32), String> {
        parse_a1(&text.trim().replace('$', "").to_ascii_uppercase()).map(|a| (a.col, a.row)).ok_or_else(|| format!("'{}' is not a cell", text.trim()))
    }

    fn cmd_columns(&self, arg: Option<&str>) -> Result<Vec<u32>, String> {
        arg.map_or(Ok(Vec::new()), |a| a.split([',', ' ']).filter(|s| !s.is_empty()).map(|s| self.col_arg(s)).collect())
    }

    /// `:sort` (active column), `:sort desc`, `:sort B desc, A`.
    fn cmd_sort(&mut self, arg: &str) -> Result<(), String> {
        let mut keys = Vec::new();
        for part in arg.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let mut words = part.split_whitespace();
            let first = words.next().unwrap_or("");
            let (col, dir) = match first.to_ascii_lowercase().as_str() {
                "asc" | "desc" => (self.cursor_col, Some(first)),
                _ => (self.col_arg(first)?, words.next()),
            };
            let descending = match dir.map(str::to_ascii_lowercase).as_deref() {
                None | Some("asc") | Some("a-z") => false,
                Some("desc") | Some("z-a") => true,
                Some(other) => return Err(format!("'{}': use asc or desc", other)),
            };
            keys.push(SortKey { col, descending });
        }
        if keys.is_empty() {
            keys.push(SortKey { col: self.cursor_col, descending: false });
        }
        self.sort_data(keys, None)
    }

    /// `:filter` toggles; `:filter B >100`, `:filter B` (clear column),
    /// `:filter clear`, `:filter reapply`, `:filter off`.
    fn cmd_filter(&mut self, arg: Option<&str>) -> Result<(), String> {
        let Some(arg) = arg else { return self.toggle_filter() };
        match arg.to_ascii_lowercase().as_str() {
            "on" if self.filter().is_none() => return self.toggle_filter(),
            "on" => return Ok(()),
            "off" if self.filter().is_some() => return self.toggle_filter(),
            "off" => return Ok(()),
            "clear" => {
                self.clear_filters();
                return Ok(());
            }
            "reapply" => {
                self.reapply_filter();
                return Ok(());
            }
            _ => {}
        }
        if self.filter().is_none() {
            self.toggle_filter()?;
        }
        let (col, rest) = arg.split_once(' ').unwrap_or((arg, ""));
        let col = self.col_arg(col)?;
        let crit = if rest.trim().is_empty() { None } else { Some(tools::filter::parse_criterion(rest)?) };
        self.set_filter(col, crit)
    }

    /// `:validate list a,b,c` · `:validate list =$A$1:$A$5` · `:validate whole between 1 10`
    /// · `:validate decimal > 0` · `:validate date >= 2024-01-01` · `:validate length <= 20`
    /// · `:validate custom =A1>0` · `:validate off`. Add `!warning` or `!info`
    /// to only warn, and `"message"` for the error text.
    fn cmd_validate(&mut self, arg: &str) -> Result<(), String> {
        let mut text = arg.trim().to_string();
        if text.is_empty() {
            self.status_message = match self.validation_here() {
                Some(v) => format!("{} rule: {} {} {}", v.kind.label(), v.compare.label(), v.formula1, v.formula2),
                None => "No rule here. :validate list a,b · whole between 1 10 · date >= 2024-01-01 · off".to_string(),
            };
            return Ok(());
        }
        if text.eq_ignore_ascii_case("off") || text.eq_ignore_ascii_case("clear") {
            self.clear_validation();
            return Ok(());
        }
        // A quoted message at the end.
        let mut message = String::new();
        if text.ends_with('"')
            && let Some(start) = text[..text.len() - 1].rfind('"')
        {
            message = text[start + 1..text.len() - 1].to_string();
            text.truncate(start);
        }
        let mut style = ErrorStyle::Stop;
        for (flag, s) in [("!warning", ErrorStyle::Warning), ("!warn", ErrorStyle::Warning), ("!info", ErrorStyle::Information)] {
            if let Some(pos) = text.to_ascii_lowercase().find(flag) {
                style = s;
                text.replace_range(pos..pos + flag.len(), "");
            }
        }
        let text = text.trim();
        let (kind_word, rest) = text.split_once(' ').unwrap_or((text, ""));
        let kind = ValidationKind::parse(kind_word).ok_or_else(|| format!("'{}': use list, whole, decimal, date, time, length or custom", kind_word))?;
        let mut rule = Validation::new(Vec::new(), kind);
        rule.error_style = style;
        rule.error_message = message;
        let rest = rest.trim();
        match kind {
            ValidationKind::List => {
                rule.formula1 = match rest.strip_prefix('=') {
                    Some(f) => f.to_string(),
                    None => {
                        let items: Vec<&str> = rest.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
                        Validation::list_literal(&items)
                    }
                };
            }
            ValidationKind::Custom => rule.formula1 = rest.trim_start_matches('=').to_string(),
            ValidationKind::Any => {}
            _ => {
                let mut words: Vec<&str> = rest.split_whitespace().collect();
                if words.len() >= 2 && words[0].eq_ignore_ascii_case("not") {
                    words.remove(0);
                    words[0] = "notbetween";
                }
                let op = words.first().and_then(|w| Compare::parse(w)).ok_or("Give a comparison: between, >, >=, <, <=, = or <>")?;
                rule.compare = op;
                let limits: Vec<&str> = words[1..].iter().copied().filter(|w| !w.eq_ignore_ascii_case("and")).collect();
                let need = if op.needs_two() { 2 } else { 1 };
                if limits.len() < need {
                    return Err(format!("Give {} limit{}", need, if need == 2 { "s" } else { "" }));
                }
                rule.formula1 = tools::validate::limit_text(limits[0]);
                if need == 2 {
                    rule.formula2 = tools::validate::limit_text(limits[1]);
                }
            }
        }
        self.add_validation(rule)
    }

    /// `:pick` lists the drop-down values; `:pick 2` or `:pick Red` enters one.
    fn cmd_pick(&mut self, arg: Option<&str>) -> Result<(), String> {
        let (c, r) = self.cursor();
        let items = self.list_choices(c, r).ok_or("This cell has no list")?;
        let Some(arg) = arg else {
            let shown: Vec<String> = items.iter().enumerate().map(|(i, s)| format!("{} {}", i + 1, s)).collect();
            self.status_message = format!("Choices: {} (:pick <number>)", shown.join(" · "));
            return Ok(());
        };
        let choice = match arg.parse::<usize>() {
            Ok(n) if n >= 1 && n <= items.len() => items[n - 1].clone(),
            _ => items.iter().find(|s| s.eq_ignore_ascii_case(arg)).cloned().ok_or_else(|| format!("'{}' is not in the list", arg))?,
        };
        self.set_cell_text(c, r, &choice);
        self.status_message = format!("{} = {}", cell_name(c, r), choice);
        Ok(())
    }

    /// `:cf >100 red` · `:cf between 1 10 green` · `:cf contains abc` ·
    /// `:cf top 10` · `:cf top 10% green` · `:cf above` · `:cf dup` ·
    /// `:cf unique` · `:cf blanks` · `:cf errors` · `:cf =$B1>100 bold` ·
    /// `:cf scale gyr` · `:cf bar [#RRGGBB]` · `:cf clear` · `:cf list`.
    /// The last word may name a style: red, yellow, green, bold, redtext, redfill.
    fn cmd_cond_format(&mut self, arg: &str) -> Result<(), String> {
        let text = arg.trim();
        match text.to_ascii_lowercase().as_str() {
            "clear" | "off" => {
                self.clear_cond_formats();
                return Ok(());
            }
            "" | "list" => {
                let here = self.cond_formats_here();
                self.status_message = if here.is_empty() {
                    "No conditional formats here".to_string()
                } else {
                    here.iter().map(|(i, f)| format!("{}. {}", i + 1, f.rule.describe())).collect::<Vec<_>>().join(" · ")
                };
                return Ok(());
            }
            _ => {}
        }
        if let Some(n) = text.strip_prefix("remove ").and_then(|n| n.trim().parse::<usize>().ok()) {
            self.remove_cond_format(n.saturating_sub(1));
            return Ok(());
        }
        let mut words: Vec<&str> = text.split_whitespace().collect();
        let mut style = CellStyle::preset("red").expect("preset");
        if words.len() > 1
            && let Some(s) = CellStyle::preset(words[words.len() - 1])
        {
            style = s;
            words.pop();
        }
        let first = words[0].to_ascii_lowercase();
        let rest = words[1..].join(" ");
        let rule = match first.as_str() {
            "top" | "bottom" => {
                let n = rest.trim();
                let (num, percent) = match n.strip_suffix('%') {
                    Some(x) => (x, true),
                    None => (if n.is_empty() { "10" } else { n }, false),
                };
                let rank: u32 = num.trim().parse().map_err(|_| format!("'{}' is not a count", num))?;
                CfRule::Top { rank, percent, bottom: first == "bottom" }
            }
            "above" => CfRule::Average { above: true, equal: false, std_dev: 0 },
            "below" => CfRule::Average { above: false, equal: false, std_dev: 0 },
            "dup" | "dups" | "duplicates" => CfRule::Duplicates { unique: false },
            "unique" => CfRule::Duplicates { unique: true },
            "blanks" => CfRule::Blanks(true),
            "nonblanks" => CfRule::Blanks(false),
            "errors" => CfRule::Errors(true),
            "contains" => CfRule::Text { test: TextTest::Contains, text: rest },
            "notcontains" => CfRule::Text { test: TextTest::NotContains, text: rest },
            "begins" => CfRule::Text { test: TextTest::BeginsWith, text: rest },
            "ends" => CfRule::Text { test: TextTest::EndsWith, text: rest },
            "scale" => {
                let stops = preset_scale(if rest.is_empty() { "gyr" } else { &rest }).ok_or("Scales: gyr, ryg, wg, wr")?;
                CfRule::ColorScale(stops)
            }
            "bar" => {
                let color = super::parse_color(if rest.is_empty() { "#638EC6" } else { &rest })?.unwrap_or([0x63, 0x8E, 0xC6]);
                CfRule::DataBar { color, min: ScalePoint::Min, max: ScalePoint::Max }
            }
            f if f.starts_with('=') => CfRule::Formula(words.join(" ").trim_start_matches('=').to_string()),
            "between" | "notbetween" => {
                let lim: Vec<&str> = words[1..].iter().copied().filter(|w| !w.eq_ignore_ascii_case("and")).collect();
                if lim.len() < 2 {
                    return Err("Give two limits".to_string());
                }
                let compare = if first == "between" { Compare::Between } else { Compare::NotBetween };
                CfRule::CellValue { compare, formula1: tools::validate::limit_text(lim[0]), formula2: tools::validate::limit_text(lim[1]) }
            }
            _ => {
                // >100, >= 5, <>x, =Done
                let joined = words.join(" ");
                let (sym, limit) = ["<>", ">=", "<=", ">", "<", "="]
                    .iter()
                    .find_map(|s| joined.strip_prefix(s).map(|rest| (*s, rest.trim())))
                    .ok_or_else(|| format!("Unknown rule '{}' (try >100, top 10, dup, contains x, =formula, scale, bar)", joined))?;
                CfRule::CellValue { compare: Compare::parse(sym).expect("symbol"), formula1: tools::validate::limit_text(limit), formula2: String::new() }
            }
        };
        let style = if rule.is_graded() { CellStyle::default() } else { style };
        self.add_cond_format(CondFormat::new(Vec::new(), rule, style))
    }

    /// `:t2c comma` · `:t2c ; space` · `:t2c fixed 4,7`.
    fn cmd_split(&mut self, arg: &str) -> Result<(), String> {
        let how = match arg.trim().strip_prefix("fixed") {
            Some(rest) => {
                let breaks: Result<Vec<usize>, _> = rest.split([',', ' ']).filter(|s| !s.is_empty()).map(str::parse).collect();
                let mut breaks = breaks.map_err(|_| "Give positions, e.g. :t2c fixed 4,7".to_string())?;
                breaks.sort_unstable();
                breaks.dedup();
                Split::Fixed(breaks)
            }
            None => Split::Delimited { delimiters: tools::text_columns::parse_delimiters(arg)?, merge: arg.contains("space"), qualifier: Some('"') },
        };
        self.text_to_columns(how)
    }

    /// `:goal B5 1000 B1` — set B5 to 1000 by changing B1.
    fn cmd_goal(&mut self, arg: &str) -> Result<(), String> {
        let words: Vec<&str> = arg.split_whitespace().filter(|w| !matches!(w.to_ascii_lowercase().as_str(), "to" | "by" | "changing")).collect();
        if words.len() != 3 {
            return Err("Usage: :goal <formula cell> <target> <cell to change>, e.g. :goal B5 1000 B1".to_string());
        }
        let set = self.cell_arg(words[0])?;
        let target: f64 = words[1].parse().map_err(|_| format!("'{}' is not a number", words[1]))?;
        let changing = self.cell_arg(words[2])?;
        self.goal_seek(set, target, changing).map(|_| ())
    }

    /// `:pivot rows=A cols=B values=sum:D,count:D [filter=A:North|South] [at=A20] [nototals]`
    /// on the data range; `:pivot refresh`.
    fn cmd_pivot(&mut self, arg: &str) -> Result<(), String> {
        if arg.trim().eq_ignore_ascii_case("refresh") {
            return self.refresh_pivots().map(|_| ());
        }
        let source = self.data_range();
        let mut spec = PivotSpec {
            source_sheet: self.sheet_name.clone(),
            source,
            rows: Vec::new(),
            columns: Vec::new(),
            values: Vec::new(),
            filters: Vec::new(),
            grand_totals: true,
        };
        let mut dest = None;
        for part in arg.split_whitespace() {
            let (key, val) = part.split_once('=').unwrap_or((part, ""));
            match key.to_ascii_lowercase().as_str() {
                "rows" | "row" => spec.rows = self.cmd_columns(Some(val))?,
                "cols" | "columns" | "col" => spec.columns = self.cmd_columns(Some(val))?,
                "values" | "vals" | "value" => {
                    for item in val.split(',').filter(|s| !s.is_empty()) {
                        let (agg, col) = item.split_once(':').unwrap_or(("sum", item));
                        let agg = Agg::parse(agg).ok_or_else(|| format!("'{}': use sum, count, average, min, max, distinct…", agg))?;
                        spec.values.push(ValueField { col: self.col_arg(col)?, agg });
                    }
                }
                "filter" => {
                    let (col, allowed) = val.split_once(':').ok_or("filter=<column>:<value>|<value>")?;
                    let allowed: BTreeSet<String> = allowed.split('|').map(str::to_string).collect();
                    spec.filters.push((self.col_arg(col)?, allowed));
                }
                "at" => {
                    let (sheet, cell) = match val.rsplit_once('!') {
                        Some((s, c)) => (s.trim_matches('\'').to_string(), c),
                        None => (self.sheet_name.clone(), val),
                    };
                    let (c, r) = self.cell_arg(cell)?;
                    dest = Some((sheet, c, r));
                }
                "nototals" => spec.grand_totals = false,
                _ => return Err(format!("Unknown pivot part '{}'", part)),
            }
        }
        if spec.values.is_empty() {
            return Err("Usage: :pivot rows=A cols=B values=sum:D (on the data range)".to_string());
        }
        self.create_pivot(spec, dest).map(|_| ())
    }
}

/// Values shown in the filter list for a column, for front-ends: what to
/// show and whether it is currently ticked.
pub fn filter_ticks(filter: &AutoFilter, col: u32, values: &[(String, usize)], blanks: bool) -> (Vec<(String, bool)>, Option<bool>) {
    let ticked = |s: &str| match filter.criteria.get(&col) {
        Some(Criterion::Values { shown, .. }) => shown.iter().any(|x| x.eq_ignore_ascii_case(s)),
        Some(_) => true,
        None => true,
    };
    let list = values.iter().map(|(s, _)| (s.clone(), ticked(s))).collect();
    let blank = blanks.then(|| match filter.criteria.get(&col) {
        Some(Criterion::Values { blanks, .. }) => *blanks,
        _ => true,
    });
    (list, blank)
}

#[cfg(test)]
mod tests {
    use crate::app::AppState;
    use crate::formula::value::Value;
    use crate::model::rules::ErrorStyle;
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
        AppState::new(wb, "Sheet1".to_string())
    }

    fn cmd(s: &mut AppState, c: &str) {
        s.process_command(c).unwrap_or_else(|e| panic!("{}: {}", c, e));
    }

    fn shown(s: &AppState, col: u32, rows: std::ops::RangeInclusive<u32>) -> Vec<String> {
        rows.map(|r| s.cell_display(col, r)).collect()
    }

    fn sales() -> AppState {
        state(&[
            &["Item", "Qty", "Where"],
            &["pear", "50", "south"],
            &["apple", "5", "north"],
            &["kiwi", "7", "south"],
            &["plum", "12", "north"],
        ])
    }

    #[test]
    fn sort_filter_and_undo() {
        let mut s = sales();
        s.select_cell(0, 2);
        cmd(&mut s, ":sort");
        assert_eq!(shown(&s, 0, 0..=4), ["Item", "apple", "kiwi", "pear", "plum"]);
        cmd(&mut s, ":sort B desc");
        assert_eq!(shown(&s, 1, 1..=4), ["50", "12", "7", "5"]);
        s.undo();
        assert_eq!(shown(&s, 0, 1..=4), ["apple", "kiwi", "pear", "plum"]);

        cmd(&mut s, ":filter C north");
        assert!(s.filter().is_some());
        assert_eq!(s.hidden_rows(), [2, 3]);
        // The cursor steps over filtered rows.
        s.select_cell(0, 1);
        s.move_cursor(0, 1);
        assert_eq!(s.cursor(), (0, 4));
        // Copy takes visible rows only.
        s.select_cell(0, 1);
        s.extend_to(0, 4);
        assert_eq!(s.copy_selection(), "apple\nplum");
        // Undo brings the rows back, redo hides them again.
        s.undo();
        assert!(s.hidden_rows().is_empty());
        s.redo();
        assert_eq!(s.hidden_rows(), [2, 3]);
        cmd(&mut s, ":filter clear");
        assert!(s.hidden_rows().is_empty());
        cmd(&mut s, ":filter off");
        assert!(s.filter().is_none());
    }

    #[test]
    fn subtotal_follows_filters() {
        let mut s = sales();
        s.set_cell_text(4, 0, "=SUBTOTAL(9,B2:B5)");
        s.set_cell_text(4, 1, "=SUBTOTAL(109,B2:B5)");
        assert_eq!(s.cell_value(4, 0), Value::Number(74.0));
        s.select_cell(0, 0);
        cmd(&mut s, ":filter B >10");
        assert_eq!(s.cell_value(4, 0), Value::Number(62.0));
        s.undo();
        assert_eq!(s.cell_value(4, 0), Value::Number(74.0));
        s.select_cell(0, 1);
        cmd(&mut s, ":hiderows");
        assert_eq!(s.cell_value(4, 0), Value::Number(74.0), "SUBTOTAL 9 keeps rows hidden by hand");
        assert_eq!(s.cell_value(4, 1), Value::Number(24.0));
        s.select_cell(0, 1);
        cmd(&mut s, ":unhiderows");
        assert_eq!(s.cell_value(4, 1), Value::Number(74.0));
    }

    #[test]
    fn validation_on_entry() {
        let mut s = state(&[]);
        s.select_cell(0, 0);
        s.extend_to(0, 9);
        cmd(&mut s, ":validate whole between 1 10");
        s.select_cell(0, 2);
        s.start_edit_with("50");
        assert!(!s.commit_edit(), "refused");
        assert!(s.editing && s.validation_alert.is_some());
        assert_eq!(s.cell_value(0, 2), Value::Empty);
        s.edit_buffer = "5".into();
        assert!(s.commit_edit());
        assert_eq!(s.cell_value(0, 2), Value::Number(5.0));
        // Moving away with a bad entry stays put.
        s.start_edit_with("0");
        s.press_enter(false);
        assert_eq!(s.cursor(), (0, 2));
        s.cancel_edit();

        // A warning asks; keeping it stores the value.
        s.select_cell(1, 0);
        cmd(&mut s, ":validate list Red,Green !warning \"Pick a colour\"");
        s.start_edit_with("Blue");
        assert!(!s.commit_edit());
        let p = s.pending_entry.clone().unwrap();
        assert_eq!((p.violation.style, p.violation.message.as_str()), (ErrorStyle::Warning, "Pick a colour"));
        s.confirm_pending(true);
        assert_eq!(s.cell_value(1, 0), Value::Text("Blue".into()));
        assert!(!s.editing);
        assert_eq!(s.list_choices(1, 0).unwrap(), ["Red", "Green"]);
        cmd(&mut s, ":pick 2");
        assert_eq!(s.cell_value(1, 0), Value::Text("Green".into()));
        // Invalid data is found; clearing the rule ends it.
        s.set_cell_text(0, 5, "99");
        cmd(&mut s, ":invalid");
        assert_eq!(s.cursor(), (0, 5));
        s.select_cell(0, 0);
        s.extend_to(0, 9);
        cmd(&mut s, ":validate off");
        assert!(s.invalid_cells().is_empty());
    }

    #[test]
    fn formats_tools_and_pivots() {
        let mut s = sales();
        s.select_cell(1, 1);
        s.extend_to(1, 4);
        cmd(&mut s, ":cf >10 green");
        assert!(s.cell_look(1, 1).is_some());
        assert!(s.cell_look(1, 2).is_none());
        cmd(&mut s, ":cf bar");
        assert!(s.cell_look(1, 2).unwrap().bar.is_some());
        cmd(&mut s, ":cf clear");
        assert!(s.cell_look(1, 1).is_none());

        // Duplicates.
        let mut d = state(&[&["a", "1"], &["b", "2"], &["a", "1"]]);
        cmd(&mut d, ":dedupe");
        assert_eq!(shown(&d, 0, 0..=2), ["a", "b", ""]);

        // Text to columns and flash fill.
        let mut t = state(&[&["Ada Lovelace", ""], &["Alan Turing", ""]]);
        t.select_cell(0, 0);
        cmd(&mut t, ":t2c space");
        assert_eq!(shown(&t, 1, 0..=1), ["Lovelace", "Turing"]);
        let mut f = state(&[&["Ada Lovelace", "A. Lovelace"], &["Alan Turing", ""]]);
        f.select_cell(1, 0);
        cmd(&mut f, ":flash");
        assert_eq!(f.cell_display(1, 1), "A. Turing");

        // Goal seek.
        let mut g = state(&[&["2", "=A1*5"]]);
        cmd(&mut g, ":goal B1 35 A1");
        assert_eq!(g.cell_value(0, 0), Value::Number(7.0));

        // Pivot on a new sheet, then refresh.
        s.select_cell(0, 0);
        cmd(&mut s, ":pivot rows=C values=sum:B");
        assert_eq!(s.sheet_name, "Pivot1");
        assert_eq!(s.cell_display(1, 1), "17");
        s.switch_sheet("Sheet1").unwrap();
        s.set_cell_text(1, 2, "100");
        cmd(&mut s, ":pivot refresh");
        assert_eq!(s.workbook.value("Pivot1", 1, 1), Value::Number(112.0));
    }
}
