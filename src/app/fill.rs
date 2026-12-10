//! Fill, batch replace and workbooks from templates.
//!
//! Fill copies cells along a row or column the way Excel's fill handle and
//! Ctrl+D / Ctrl+R do: formulas have their relative references moved, and
//! two or more evenly spaced numbers continue as a series.

use super::{AppState, MAX_COL, MAX_ROW};
use crate::formula::ast::Bounds;
use crate::model::{CellInput, Workbook};

/// One sheet of a template: `(column, row, text)` cells.
pub type TemplateCells = Vec<(u32, u32, String)>;

/// Which way Ctrl+D / Ctrl+R copy. (The fill handle can be dragged every
/// way: see [`AppState::fill_range`].)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillDir {
    Down,
    Right,
}

/// The step of an evenly spaced run of two or more numbers.
fn series_step(src: &[CellInput]) -> Option<f64> {
    if src.len() < 2 {
        return None;
    }
    let nums: Vec<f64> = src
        .iter()
        .map(|c| match c {
            CellInput::Number(n) => Some(*n),
            _ => None,
        })
        .collect::<Option<_>>()?;
    let step = nums[1] - nums[0];
    let even = nums.windows(2).all(|w| {
        let d = w[1] - w[0];
        (d - step).abs() <= 1e-9 * step.abs().max(1.0)
    });
    even.then_some(step)
}

/// `first + step * k`, without the float noise of e.g. 0.1 * 3.
fn series_value(first: f64, step: f64, k: i64) -> f64 {
    let v = first + step * k as f64;
    if v.abs() < 1e12 { (v * 1e9).round() / 1e9 } else { v }
}

impl AppState {
    /// Fill `target` from `source`. `target` must contain `source` and reach
    /// past it on one side only (down, up, right or left), as when dragging
    /// the fill handle. One undo step; the target ends up selected.
    pub fn fill_range(&mut self, source: Bounds, target: Bounds) -> Result<(), String> {
        let vertical = target.c0 == source.c0 && target.c1 == source.c1;
        let horizontal = target.r0 == source.r0 && target.r1 == source.r1;
        let contains = target.c0 <= source.c0 && target.c1 >= source.c1 && target.r0 <= source.r0 && target.r1 >= source.r1;
        if !contains || !(vertical || horizontal) {
            return Err("Fill reaches past the selection in one direction only".to_string());
        }
        if source == target {
            return Ok(());
        }
        let Some(sheet) = self.workbook.get_sheet(&self.sheet_name) else {
            return Err(format!("Sheet '{}' does not exist", self.sheet_name));
        };
        let mut cells = Vec::new();
        if vertical {
            let n = (source.r1 - source.r0 + 1) as i64;
            for c in source.c0..=source.c1 {
                let src: Vec<CellInput> = (source.r0..=source.r1).map(|r| sheet.get_input(c, r).clone()).collect();
                let step = series_step(&src);
                for r in target.r0..=target.r1 {
                    if (source.r0..=source.r1).contains(&r) || self.row_filtered(r) {
                        continue;
                    }
                    let off = r as i64 - source.r0 as i64;
                    let idx = off.rem_euclid(n);
                    let input = match (step, &src[0]) {
                        (Some(step), CellInput::Number(first)) => CellInput::Number(series_value(*first, step, off)),
                        _ => src[idx as usize].shifted(0, off - idx),
                    };
                    cells.push((c, r, input));
                }
            }
        } else {
            let n = (source.c1 - source.c0 + 1) as i64;
            for r in source.r0..=source.r1 {
                if self.row_filtered(r) {
                    continue;
                }
                let src: Vec<CellInput> = (source.c0..=source.c1).map(|c| sheet.get_input(c, r).clone()).collect();
                let step = series_step(&src);
                for c in target.c0..=target.c1 {
                    if (source.c0..=source.c1).contains(&c) {
                        continue;
                    }
                    let off = c as i64 - source.c0 as i64;
                    let idx = off.rem_euclid(n);
                    let input = match (step, &src[0]) {
                        (Some(step), CellInput::Number(first)) => CellInput::Number(series_value(*first, step, off)),
                        _ => src[idx as usize].shifted(off - idx, 0),
                    };
                    cells.push((c, r, input));
                }
            }
        }
        self.apply(cells)?;
        self.cursor_col = target.c0;
        self.cursor_row = target.r0;
        self.sel_end = (target.c1, target.r1);
        self.status_message = format!("Filled {}", self.selection_ref());
        Ok(())
    }

    /// Ctrl+D (down) / Ctrl+R (right): copy the first row (column) of the
    /// selection over the rest of it; with one row (column) selected, copy
    /// the one above (left of) it.
    pub fn fill_selection(&mut self, dir: FillDir) -> Result<(), String> {
        self.commit_edit();
        let ((c0, r0), (c1, r1)) = self.selection();
        // Whole rows or columns stop at the data.
        let (uc, ur) = self.used_extent().unwrap_or((c0, r0));
        let c1 = if c1 == MAX_COL { c1.min(uc.max(c0)) } else { c1 };
        let r1 = if r1 == MAX_ROW { r1.min(ur.max(r0)) } else { r1 };
        let (source, target) = match dir {
            FillDir::Down if r0 == r1 => {
                if r0 == 0 {
                    return Err("There is no row above to fill down from".to_string());
                }
                (Bounds { c0, r0: r0 - 1, c1, r1: r0 - 1 }, Bounds { c0, r0: r0 - 1, c1, r1 })
            }
            FillDir::Down => (Bounds { c0, r0, c1, r1: r0 }, Bounds { c0, r0, c1, r1 }),
            FillDir::Right if c0 == c1 => {
                if c0 == 0 {
                    return Err("There is no column to the left to fill right from".to_string());
                }
                (Bounds { c0: c0 - 1, r0, c1: c0 - 1, r1 }, Bounds { c0: c0 - 1, r0, c1, r1 })
            }
            FillDir::Right => (Bounds { c0, r0, c1: c0, r1 }, Bounds { c0, r0, c1, r1 }),
        };
        // The source is one row or column, so this copies and never
        // continues a series, as Ctrl+D does.
        self.fill_range(source, target)?;
        // Keep the user's own selection, as Excel does.
        self.cursor_col = c0;
        self.cursor_row = r0;
        self.sel_end = (c1, r1);
        Ok(())
    }

    /// Excel's "current region": the block of filled cells around the
    /// cursor, bounded by empty rows and columns (diagonals connect).
    pub fn current_region(&self) -> Bounds {
        let filled = |c: u32, r: u32| {
            self.workbook
                .get_sheet(&self.sheet_name)
                .is_some_and(|s| !matches!(s.get_input(c, r), CellInput::Empty))
        };
        let (c, r) = self.cursor();
        let mut b = Bounds { c0: c, r0: r, c1: c, r1: r };
        loop {
            let (lo_c, hi_c) = (b.c0.saturating_sub(1), (b.c1 + 1).min(MAX_COL));
            let (lo_r, hi_r) = (b.r0.saturating_sub(1), (b.r1 + 1).min(MAX_ROW));
            let row_has = |r: u32| (lo_c..=hi_c).any(|c| filled(c, r));
            let col_has = |c: u32| (lo_r..=hi_r).any(|r| filled(c, r));
            let mut grew = false;
            if b.r0 > 0 && row_has(b.r0 - 1) {
                b.r0 -= 1;
                grew = true;
            }
            if b.r1 < MAX_ROW && row_has(b.r1 + 1) {
                b.r1 += 1;
                grew = true;
            }
            if b.c0 > 0 && col_has(b.c0 - 1) {
                b.c0 -= 1;
                grew = true;
            }
            if b.c1 < MAX_COL && col_has(b.c1 + 1) {
                b.c1 += 1;
                grew = true;
            }
            if !grew {
                return b;
            }
        }
    }

    /// Select the current region, unless a range is already selected.
    pub fn select_current_region(&mut self) {
        if self.has_range() {
            return;
        }
        let b = self.current_region();
        self.cursor_col = b.c0;
        self.cursor_row = b.r0;
        self.sel_end = (b.c1, b.r1);
    }

    /// Set many cells from user text as one undo step (Replace All).
    pub fn set_cells_text(&mut self, cells: Vec<(u32, u32, String)>) -> Result<usize, String> {
        let rules = self.settings.parse_rules();
        let n = cells.len();
        let inputs = cells.into_iter().map(|(c, r, t)| (c, r, CellInput::parse_with(&t, &rules))).collect();
        self.apply(inputs)?;
        Ok(n)
    }

    /// Start a new, unsaved workbook filled from a template: sheets of
    /// `(column, row, text)` cells, where text starting with `=` is a formula.
    /// Nothing to undo: it is a fresh workbook.
    pub fn new_from_template(&mut self, name: &str, sheets: &[(&str, TemplateCells)]) -> Result<(), String> {
        let rules = self.settings.parse_rules();
        let mut wb = Workbook::new();
        let mut first = None;
        for (i, (sheet, cells)) in sheets.iter().enumerate() {
            if i == 0 {
                wb.rename_sheet("Sheet1", sheet)?;
                first = Some(sheet.to_string());
            } else {
                wb.add_sheet(sheet)?;
            }
            wb.set_cells(sheet, cells.iter().map(|(c, r, t)| (*c, *r, CellInput::parse_with(t, &rules))))?;
        }
        let carry = self.take_carry();
        *self = Self::new(wb, first.unwrap_or_else(|| "Sheet1".to_string()));
        self.restore_carry(carry);
        self.mark_dirty();
        self.status_message = format!("New workbook from the {} template", name);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with(cells: &[(u32, u32, &str)]) -> AppState {
        let mut wb = Workbook::new();
        for &(c, r, t) in cells {
            wb.set_cell_text("Sheet1", c, r, t).unwrap();
        }
        AppState::new(wb, "Sheet1".to_string())
    }

    fn b(c0: u32, r0: u32, c1: u32, r1: u32) -> Bounds {
        Bounds { c0, r0, c1, r1 }
    }

    #[test]
    fn fill_down_moves_relative_references() {
        let mut s = state_with(&[(0, 0, "1"), (0, 1, "2"), (0, 2, "3"), (1, 0, "=A1*2")]);
        s.fill_range(b(1, 0, 1, 0), b(1, 0, 1, 2)).unwrap();
        assert_eq!(s.raw_cell_text(1, 1), "=A2*2");
        assert_eq!(s.raw_cell_text(1, 2), "=A3*2");
        assert_eq!(s.cell_display(1, 2), "6");
        assert_eq!(s.selection(), ((1, 0), (1, 2)));
        // One undo step takes it all back.
        s.undo();
        assert_eq!(s.raw_cell_text(1, 1), "");
        assert_eq!(s.raw_cell_text(1, 2), "");
    }

    #[test]
    fn fill_keeps_absolute_references() {
        let mut s = state_with(&[(0, 0, "=$C$1+B1")]);
        s.fill_range(b(0, 0, 0, 0), b(0, 0, 0, 1)).unwrap();
        assert_eq!(s.raw_cell_text(0, 1), "=$C$1+B2");
    }

    #[test]
    fn two_numbers_continue_as_a_series() {
        let mut s = state_with(&[(0, 0, "1"), (0, 1, "3")]);
        s.fill_range(b(0, 0, 0, 1), b(0, 0, 0, 4)).unwrap();
        assert_eq!(s.cell_display(0, 4), "9");
        let mut s = state_with(&[(0, 0, "0.1"), (1, 0, "0.2")]);
        s.fill_range(b(0, 0, 1, 0), b(0, 0, 3, 0)).unwrap();
        assert_eq!(s.cell_display(2, 0), "0.3");
        assert_eq!(s.cell_display(3, 0), "0.4");
    }

    #[test]
    fn one_number_or_text_is_copied() {
        let mut s = state_with(&[(0, 0, "5"), (1, 0, "x"), (1, 1, "y")]);
        s.fill_range(b(0, 0, 0, 0), b(0, 0, 0, 2)).unwrap();
        assert_eq!(s.cell_display(0, 2), "5");
        s.fill_range(b(1, 0, 1, 1), b(1, 0, 1, 4)).unwrap();
        assert_eq!(s.cell_display(1, 2), "x");
        assert_eq!(s.cell_display(1, 3), "y");
        assert_eq!(s.cell_display(1, 4), "x");
    }

    #[test]
    fn fill_upwards_and_leftwards() {
        let mut s = state_with(&[(2, 2, "=B2"), (2, 3, "2"), (2, 4, "4")]);
        s.fill_range(b(2, 2, 2, 2), b(2, 0, 2, 2)).unwrap();
        assert_eq!(s.raw_cell_text(2, 1), "=B1");
        s.fill_range(b(2, 3, 2, 4), b(2, 1, 2, 4)).unwrap();
        // Series runs backwards: 2, 4 → 0 above.
        assert_eq!(s.cell_display(2, 2), "0");
        let mut s = state_with(&[(3, 0, "=E1")]);
        s.fill_range(b(3, 0, 3, 0), b(1, 0, 3, 0)).unwrap();
        assert_eq!(s.raw_cell_text(1, 0), "=C1");
    }

    #[test]
    fn fill_rejects_odd_shapes() {
        let mut s = state_with(&[(0, 0, "1")]);
        assert!(s.fill_range(b(0, 0, 0, 0), b(0, 0, 1, 1)).is_err());
        assert!(s.fill_range(b(1, 1, 1, 1), b(0, 0, 0, 3)).is_err());
    }

    #[test]
    fn ctrl_d_and_ctrl_r() {
        let mut s = state_with(&[(0, 0, "=B1+1"), (1, 0, "7")]);
        s.select_cell(0, 0);
        s.extend_to(0, 3);
        s.fill_selection(FillDir::Down).unwrap();
        assert_eq!(s.raw_cell_text(0, 3), "=B4+1");
        assert_eq!(s.selection(), ((0, 0), (0, 3)));
        // One cell: copy from the cell above.
        s.select_cell(1, 1);
        s.fill_selection(FillDir::Down).unwrap();
        assert_eq!(s.cell_display(1, 1), "7");
        s.select_cell(2, 0);
        s.fill_selection(FillDir::Right).unwrap();
        assert_eq!(s.cell_display(2, 0), "7");
        s.select_cell(0, 0);
        assert!(s.fill_selection(FillDir::Right).is_err());
    }

    #[test]
    fn replace_all_is_one_undo_step() {
        let mut s = state_with(&[(0, 0, "cat"), (0, 1, "cat food")]);
        s.set_cells_text(vec![(0, 0, "dog".into()), (0, 1, "dog food".into())]).unwrap();
        assert_eq!(s.cell_display(0, 1), "dog food");
        s.undo();
        assert_eq!(s.cell_display(0, 0), "cat");
        assert_eq!(s.cell_display(0, 1), "cat food");
    }

    #[test]
    fn template_workbook() {
        let mut s = state_with(&[(0, 0, "old")]);
        s.new_from_template(
            "test",
            &[("Budget", vec![(0, 0, "Item".into()), (1, 1, "4".into()), (1, 2, "=B2*2".into())]), ("Notes", vec![])],
        )
        .unwrap();
        assert_eq!(s.sheet_name, "Budget");
        assert_eq!(s.cell_display(1, 2), "8");
        assert_eq!(s.workbook.sheet_names(), vec!["Budget".to_string(), "Notes".to_string()]);
        assert!(s.dirty);
        assert!(!s.can_undo());
        assert!(s.file_path.is_none());
    }

    #[test]
    fn current_region_stops_at_blank_rows_and_columns() {
        let mut s = state_with(&[(0, 0, "x"), (1, 0, "a"), (0, 1, "1"), (1, 1, "2"), (2, 2, "diag"), (5, 0, "far"), (0, 4, "below")]);
        s.select_cell(0, 1);
        let b = s.current_region();
        assert_eq!((b.c0, b.r0, b.c1, b.r1), (0, 0, 2, 2));
        s.select_current_region();
        assert_eq!(s.selection(), ((0, 0), (2, 2)));
    }
}
