//! Sparse cell storage for one sheet. Only filled cells take memory.
//!
//! A `Sheet` is read-only outside the model: every change goes through
//! [`Workbook`](super::workbook::Workbook) so the dependency graph and the
//! calculated values always stay in step.

use crate::model::fasthash::FastMap as HashMap;

use crate::formula::ast::Bounds;
use crate::model::cell::CellInput;
use crate::model::layout::{SheetFormats, SheetLayout};
use crate::model::protection::SheetProtection;
use crate::model::rules::SheetRules;

static EMPTY: CellInput = CellInput::Empty;

/// Whether a sheet's tab is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Visibility {
    #[default]
    Visible,
    /// Hidden, and can be unhidden from the menu.
    Hidden,
    /// Hidden by a macro or program; Excel only shows it again through VBA.
    VeryHidden,
}

#[derive(Debug, Clone)]
pub struct Sheet {
    name: String,
    cells: HashMap<(u32, u32), CellInput>,
    visibility: Visibility,
    /// Tab colour as RGB.
    tab_color: Option<[u8; 3]>,
    /// Filter, hidden rows, validation, conditional formats and notes.
    rules: SheetRules,
    /// Set while the sheet is protected.
    protection: Option<SheetProtection>,
    /// Cell formats, as ids into the workbook's style table.
    formats: SheetFormats,
    /// Column widths, row heights, merged cells, frozen panes, pictures.
    layout: SheetLayout,
}

impl Sheet {
    pub(crate) fn new(name: impl Into<String>) -> Self {
        Sheet {
            name: name.into(),
            cells: HashMap::default(),
            visibility: Visibility::Visible,
            tab_color: None,
            rules: SheetRules::default(),
            protection: None,
            formats: SheetFormats::default(),
            layout: SheetLayout::default(),
        }
    }

    pub fn visibility(&self) -> Visibility {
        self.visibility
    }

    pub fn is_visible(&self) -> bool {
        self.visibility == Visibility::Visible
    }

    pub(crate) fn set_visibility(&mut self, visibility: Visibility) {
        self.visibility = visibility;
    }

    pub fn tab_color(&self) -> Option<[u8; 3]> {
        self.tab_color
    }

    pub(crate) fn set_tab_color(&mut self, color: Option<[u8; 3]>) {
        self.tab_color = color;
    }

    pub fn rules(&self) -> &SheetRules {
        &self.rules
    }

    pub(crate) fn set_rules(&mut self, rules: SheetRules) {
        self.rules = rules;
    }

    pub fn protection(&self) -> Option<&SheetProtection> {
        self.protection.as_ref()
    }

    pub(crate) fn set_protection(&mut self, protection: Option<SheetProtection>) {
        self.protection = protection;
    }

    pub fn formats(&self) -> &SheetFormats {
        &self.formats
    }

    pub(crate) fn formats_mut(&mut self) -> &mut SheetFormats {
        &mut self.formats
    }

    pub fn layout(&self) -> &SheetLayout {
        &self.layout
    }

    pub(crate) fn set_layout(&mut self, layout: SheetLayout) {
        self.layout = layout;
    }

    pub fn row_hidden(&self, row: u32) -> bool {
        self.rules.row_hidden(row)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn set_name(&mut self, name: String) {
        self.name = name;
    }

    /// The cell's input, or `Empty`.
    pub fn get_input(&self, col: u32, row: u32) -> &CellInput {
        self.cells.get(&(col, row)).unwrap_or(&EMPTY)
    }

    pub fn get(&self, col: u32, row: u32) -> Option<&CellInput> {
        self.cells.get(&(col, row))
    }

    /// Filled cells in no particular order.
    pub fn iter_cells(&self) -> impl Iterator<Item = (&(u32, u32), &CellInput)> {
        self.cells.iter()
    }

    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    /// Largest (col, row) that holds data, or `None` if the sheet is empty.
    pub fn used_extent(&self) -> Option<(u32, u32)> {
        self.cells.keys().fold(None, |acc, &(c, r)| match acc {
            None => Some((c, r)),
            Some((mc, mr)) => Some((mc.max(c), mr.max(r))),
        })
    }

    /// Filled cells inside `b`, sorted row by row. Picks whichever is cheaper:
    /// probing every position, or filtering the filled cells.
    pub fn cells_in(&self, b: Bounds) -> Vec<(u32, u32)> {
        if b.area() <= self.cells.len() as u64 {
            let mut out = Vec::new();
            for r in b.r0..=b.r1 {
                for c in b.c0..=b.c1 {
                    if self.cells.contains_key(&(c, r)) {
                        out.push((c, r));
                    }
                }
            }
            out
        } else {
            let mut out: Vec<(u32, u32)> = self.cells.keys().copied().filter(|&(c, r)| b.contains(c, r)).collect();
            out.sort_unstable_by_key(|&(c, r)| (r, c));
            out
        }
    }

    /// Store `input`; an `Empty` input removes the cell. Returns the old input.
    pub(crate) fn put(&mut self, col: u32, row: u32, mut input: CellInput) -> CellInput {
        let old = if input == CellInput::Empty {
            self.cells.remove(&(col, row))
        } else {
            self.share(col, row, &mut input);
            self.cells.insert((col, row), input)
        };
        old.unwrap_or_default()
    }

    /// Share a formula's syntax tree with the cell above or to the left when
    /// it is the same formula filled along (see [`Formula`](crate::model::Formula)).
    fn share(&mut self, col: u32, row: u32, input: &mut CellInput) {
        let CellInput::Formula(f) = input else { return };
        if f.is_shared() {
            return;
        }
        for (dc, dr) in [(0u32, 1u32), (1, 0)] {
            let (Some(c), Some(r)) = (col.checked_sub(dc), row.checked_sub(dr)) else { continue };
            if let Some(CellInput::Formula(prev)) = self.cells.get_mut(&(c, r))
                && f.share_with(prev, i64::from(dc), i64::from(dr))
            {
                return;
            }
        }
    }

    /// Share formulas again after cells moved (rows or columns inserted or
    /// deleted, a sort): moving gives every formula its own copy.
    pub(crate) fn reshare(&mut self) {
        let mut keys: Vec<(u32, u32)> = self.cells.iter().filter(|(_, c)| matches!(c, CellInput::Formula(f) if !f.is_shared())).map(|(k, _)| *k).collect();
        keys.sort_unstable();
        for (col, row) in keys {
            if let Some(mut input) = self.cells.remove(&(col, row)) {
                self.share(col, row, &mut input);
                self.cells.insert((col, row), input);
            }
        }
    }

    /// Every cell, leaving the sheet empty.
    pub(crate) fn take_cells(&mut self) -> Vec<((u32, u32), CellInput)> {
        std::mem::take(&mut self.cells).into_iter().collect()
    }

    pub(crate) fn formulas_mut(&mut self) -> impl Iterator<Item = (&(u32, u32), &mut CellInput)> {
        self.cells.iter_mut().filter(|(_, c)| c.is_formula())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_storage() {
        let mut s = Sheet::new("T");
        assert_eq!(s.used_extent(), None);
        s.put(3, 1, CellInput::Number(1.0));
        s.put(0, 7, CellInput::Text("x".into()));
        assert_eq!(s.used_extent(), Some((3, 7)));
        assert_eq!(s.cell_count(), 2);
        assert_eq!(s.put(3, 1, CellInput::Empty), CellInput::Number(1.0));
        assert_eq!(s.cell_count(), 1);
        assert_eq!(s.get_input(3, 1), &CellInput::Empty);
    }

    #[test]
    fn cells_in_is_row_major_both_ways() {
        let mut s = Sheet::new("T");
        for (c, r) in [(1, 2), (0, 2), (5, 0), (1, 0)] {
            s.put(c, r, CellInput::Number(1.0));
        }
        let expect = vec![(1, 0), (5, 0), (0, 2), (1, 2)];
        // Large bounds: filter + sort path.
        assert_eq!(s.cells_in(Bounds { c0: 0, r0: 0, c1: 100, r1: 100 }), expect);
        // Small bounds: probe path.
        assert_eq!(s.cells_in(Bounds { c0: 0, r0: 2, c1: 1, r1: 2 }), vec![(0, 2), (1, 2)]);
    }
}
