//! Inserting and deleting rows and columns. Cells move, and everything that
//! points at them follows, as in Excel: formulas on every sheet, defined
//! names, tables, filters, validation, conditional formats, notes, cell
//! formats, sizes, merged cells and pictures. References to deleted cells
//! become `#REF!`.

use super::*;
use crate::model::layout::Picture;
use crate::model::rules::CfRule;

/// Rows or columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Rows,
    Cols,
}

/// Insert `n` rows or columns before `at` (n > 0), or delete `-n` of them
/// starting at `at` (n < 0).
#[derive(Debug, Clone, Copy)]
struct Shift {
    axis: Axis,
    at: u32,
    n: i64,
}

impl Shift {
    fn max(&self) -> u32 {
        match self.axis {
            Axis::Rows => MAX_ROW,
            Axis::Cols => MAX_COL,
        }
    }

    fn deleted(&self) -> u32 {
        (-self.n).max(0) as u32
    }

    /// Where position `v` goes; `None` if it is deleted or pushed off the sheet.
    fn pos(&self, v: u32) -> Option<u32> {
        if v < self.at {
            return Some(v);
        }
        if self.n > 0 {
            let m = i64::from(v) + self.n;
            return (m <= i64::from(self.max())).then_some(m as u32);
        }
        let d = self.deleted();
        if v < self.at + d { None } else { Some(v - d) }
    }

    /// Where the span `lo..=hi` goes; `None` if all of it is deleted.
    /// Inserting inside a span widens it; deleting part of one narrows it.
    fn span(&self, lo: u32, hi: u32) -> Option<(u32, u32)> {
        let max = self.max();
        if self.n > 0 {
            let lo2 = if lo >= self.at { i64::from(lo) + self.n } else { i64::from(lo) };
            if lo2 > i64::from(max) {
                return None;
            }
            let hi2 = if hi >= self.at { (i64::from(hi) + self.n).min(i64::from(max)) } else { i64::from(hi) };
            return Some((lo2 as u32, hi2 as u32));
        }
        let (d, end) = (self.deleted(), self.at + self.deleted());
        if lo >= self.at && hi < end {
            return None;
        }
        let lo2 = if lo < self.at { lo } else if lo >= end { lo - d } else { self.at };
        // A span reaching the edge of the sheet still does.
        let hi2 = if hi == max {
            max
        } else if hi < self.at {
            hi
        } else if hi >= end {
            hi - d
        } else {
            self.at - 1
        };
        (lo2 <= hi2).then_some((lo2, hi2))
    }

    fn cell(&self, c: u32, r: u32) -> Option<(u32, u32)> {
        match self.axis {
            Axis::Rows => self.pos(r).map(|r| (c, r)),
            Axis::Cols => self.pos(c).map(|c| (c, r)),
        }
    }

    fn bounds(&self, b: Bounds) -> Option<Bounds> {
        match self.axis {
            Axis::Rows => self.span(b.r0, b.r1).map(|(r0, r1)| Bounds { r0, r1, ..b }),
            Axis::Cols => self.span(b.c0, b.c1).map(|(c0, c1)| Bounds { c0, c1, ..b }),
        }
    }

    /// Keys along the axis of a sorted map, moved; deleted ones dropped.
    fn keys<V>(&self, map: &mut std::collections::BTreeMap<u32, V>) {
        let old = std::mem::take(map);
        map.extend(old.into_iter().filter_map(|(k, v)| self.pos(k).map(|k| (k, v))));
    }

    /// Adjust the references of a formula written on `own` that point at
    /// `target`. True if any did.
    fn expr(&self, e: &mut Expr, own: &str, target: &str) -> bool {
        let hits = |sheet: &Option<String>| sheet.as_deref().unwrap_or(own).eq_ignore_ascii_case(target);
        let mut touched = false;
        e.walk_mut(&mut |x| {
            let ok = match x {
                Expr::Ref(r) | Expr::Spill(r) if hits(&r.sheet) => {
                    touched = true;
                    let v = match self.axis {
                        Axis::Rows => &mut r.row,
                        Axis::Cols => &mut r.col,
                    };
                    self.pos(*v).map(|n| *v = n).is_some()
                }
                Expr::Range(r) if hits(&r.sheet) => {
                    touched = true;
                    if (r.whole_columns && self.axis == Axis::Rows) || (r.whole_rows && self.axis == Axis::Cols) {
                        true
                    } else {
                        let (a, b) = match self.axis {
                            Axis::Rows => (r.start.row, r.end.row),
                            Axis::Cols => (r.start.col, r.end.col),
                        };
                        match self.span(a.min(b), a.max(b)) {
                            Some((lo, hi)) => {
                                let (na, nb) = if a <= b { (lo, hi) } else { (hi, lo) };
                                match self.axis {
                                    Axis::Rows => (r.start.row, r.end.row) = (na, nb),
                                    Axis::Cols => (r.start.col, r.end.col) = (na, nb),
                                }
                                true
                            }
                            None => false,
                        }
                    }
                }
                _ => true,
            };
            if !ok {
                *x = Expr::Error(ErrorKind::Ref);
            }
        });
        touched
    }

    /// Adjust the formulas inside validation and conditional-format rules.
    /// They are stored as text, written as if in the first range's top-left
    /// cell, so they move exactly like a formula typed in that cell.
    fn rule_formulas(&self, rules: &mut SheetRules, own: &str, target: &str) {
        let fix = |text: &mut String| {
            let Ok(mut e) = crate::formula::parser::parse_formula(text) else { return };
            if self.expr(&mut e, own, target) {
                let new = e.to_string();
                if new != *text {
                    *text = new;
                }
            }
        };
        for v in &mut rules.validations {
            fix(&mut v.formula1);
            fix(&mut v.formula2);
        }
        for f in &mut rules.formats {
            match &mut f.rule {
                CfRule::Formula(t) => fix(t),
                CfRule::CellValue { formula1, formula2, .. } => {
                    fix(formula1);
                    fix(formula2);
                }
                _ => {}
            }
        }
    }

    fn rules(&self, rules: &mut SheetRules) {
        let ranges = |v: &mut Vec<Bounds>| *v = v.iter().filter_map(|b| self.bounds(*b)).collect();
        if let Some(f) = rules.filter.as_mut() {
            match self.bounds(f.bounds) {
                Some(b) => {
                    f.bounds = b;
                    if self.axis == Axis::Cols {
                        self.keys(&mut f.criteria);
                    }
                }
                None => rules.filter = None,
            }
        }
        if self.axis == Axis::Rows {
            for set in [&mut rules.filtered_rows, &mut rules.hidden_rows] {
                *set = set.iter().filter_map(|&r| self.pos(r)).collect();
            }
        }
        for v in &mut rules.validations {
            ranges(&mut v.ranges);
        }
        rules.validations.retain(|v| !v.ranges.is_empty());
        for f in &mut rules.formats {
            ranges(&mut f.ranges);
        }
        rules.formats.retain(|f| !f.ranges.is_empty());
        let notes = std::mem::take(&mut rules.notes);
        rules.notes = notes.into_iter().filter_map(|((c, r), n)| self.cell(c, r).map(|k| (k, n))).collect();
        ranges(&mut rules.unlocked);
        ranges(&mut rules.hidden_formulas);
    }

    fn formats(&self, f: &mut SheetFormats) {
        let cells = std::mem::take(&mut f.cells);
        f.cells = cells.into_iter().filter_map(|((c, r), s)| self.cell(c, r).map(|k| (k, s))).collect();
        match self.axis {
            Axis::Rows => self.keys(&mut f.rows),
            Axis::Cols => self.keys(&mut f.cols),
        }
    }

    fn layout(&self, l: &mut SheetLayout) {
        match self.axis {
            Axis::Rows => self.keys(&mut l.row_heights),
            Axis::Cols => self.keys(&mut l.col_widths),
        }
        l.merges = l.merges.iter().filter_map(|b| self.bounds(*b)).filter(|b| b.area() > 1).collect();
        for p in &mut l.pictures {
            let at = |v: u32| self.pos(v).unwrap_or(self.at.min(self.max()));
            let Picture { anchor, .. } = p;
            match self.axis {
                Axis::Rows => anchor.1 = at(anchor.1),
                Axis::Cols => anchor.0 = at(anchor.0),
            }
        }
    }
}

impl Workbook {
    /// Insert `n` empty rows above row `at` of `sheet`.
    pub fn insert_rows(&mut self, sheet: &str, at: u32, n: u32) -> Result<(), String> {
        self.shift(sheet, Shift { axis: Axis::Rows, at, n: i64::from(n) })
    }

    /// Delete `n` rows of `sheet`, starting with row `at`.
    pub fn delete_rows(&mut self, sheet: &str, at: u32, n: u32) -> Result<(), String> {
        self.shift(sheet, Shift { axis: Axis::Rows, at, n: -i64::from(n) })
    }

    /// Insert `n` empty columns left of column `at` of `sheet`.
    pub fn insert_cols(&mut self, sheet: &str, at: u32, n: u32) -> Result<(), String> {
        self.shift(sheet, Shift { axis: Axis::Cols, at, n: i64::from(n) })
    }

    /// Delete `n` columns of `sheet`, starting with column `at`.
    pub fn delete_cols(&mut self, sheet: &str, at: u32, n: u32) -> Result<(), String> {
        self.shift(sheet, Shift { axis: Axis::Cols, at, n: -i64::from(n) })
    }

    fn shift(&mut self, sheet: &str, s: Shift) -> Result<(), String> {
        let id = self.sheet_id(sheet).ok_or_else(|| format!("Sheet '{}' does not exist", sheet))?;
        if s.n == 0 || s.at > s.max() {
            return Ok(());
        }
        let many = match s.axis {
            Axis::Rows => "rows",
            Axis::Cols => "columns",
        };
        if s.n > 0
            && let Some((mc, mr)) = self.sheets[&id].used_extent()
        {
            let far = if s.axis == Axis::Rows { mr } else { mc };
            if far >= s.at && i64::from(far) + s.n > i64::from(s.max()) {
                return Err(format!("There is data in the last {} of the sheet: inserting would push it off", many));
            }
        }
        for t in self.tables.iter().filter(|t| t.sheet == id) {
            let b = t.bounds;
            match s.axis {
                Axis::Rows if s.n < 0 => {
                    let end = s.at + s.deleted();
                    let header_gone = (s.at..end).contains(&b.r0);
                    let all_gone = s.at <= b.r0 && end > b.r1;
                    if header_gone && !all_gone {
                        return Err(format!("Table '{}': delete its header row only with the whole table", t.name));
                    }
                }
                Axis::Cols => {
                    let inside = if s.n > 0 {
                        b.c0 < s.at && s.at <= b.c1
                    } else {
                        let end = s.at + s.deleted();
                        s.at <= b.c1 && end > b.c0 && !(s.at <= b.c0 && end > b.c1)
                    };
                    if inside {
                        return Err(format!("Table '{}': inserting or deleting columns inside a table is not supported", t.name));
                    }
                }
                _ => {}
            }
        }
        let target = self.sheets[&id].name().to_string();

        // Formulas on every sheet, and defined names.
        for sh in self.sheets.values_mut() {
            let own = sh.name().to_string();
            for (_, input) in sh.formulas_mut() {
                if let CellInput::Formula(f) = input
                    && let Some(e) = f.expr()
                {
                    let mut e = e.into_owned();
                    if s.expr(&mut e, &own, &target) {
                        *f = Formula::from_expr(e);
                    }
                }
            }
        }
        for n in &mut self.names {
            if let Some(e) = n.formula.expr() {
                let mut e = e.into_owned();
                if s.expr(&mut e, "", &target) {
                    n.formula = Formula::from_expr(e);
                }
            }
        }
        // Tables on the sheet; one whose rows are all deleted goes.
        self.tables.retain_mut(|t| {
            if t.sheet != id {
                return true;
            }
            match s.bounds(t.bounds) {
                Some(b) => {
                    t.bounds = b;
                    true
                }
                None => false,
            }
        });

        // Formulas inside validation and conditional-format rules, on every sheet.
        for sh in self.sheets.values_mut() {
            let own = sh.name().to_string();
            let mut rules = sh.rules().clone();
            s.rule_formulas(&mut rules, &own, &target);
            if rules != *sh.rules() {
                sh.set_rules(rules);
            }
        }

        let sh = self.sheets.get_mut(&id).expect("sheet exists");
        let cells: Vec<((u32, u32), CellInput)> = sh.take_cells();
        for ((c, r), input) in cells {
            if let Some((c, r)) = s.cell(c, r) {
                sh.put(c, r, input);
            }
        }
        sh.compact();
        let mut rules = sh.rules().clone();
        s.rules(&mut rules);
        sh.set_rules(rules);
        s.formats(sh.formats_mut());
        let mut layout = sh.layout().clone();
        s.layout(&mut layout);
        sh.set_layout(layout);

        // Results are worked out again from the moved formulas.
        self.values.retain(|k, _| k.sheet != id);
        self.generation += 1;
        let name = self.sheets[&id].name().to_string();
        self.with_pivots(|p| p.drop_sheet(&name, &format!("{} were inserted or deleted there", many)));
        self.rebuild();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book() -> Workbook {
        let mut wb = Workbook::new();
        wb.add_sheet("Other").unwrap();
        for (c, r, t) in [(0, 0, "1"), (0, 1, "2"), (0, 2, "3"), (1, 0, "=SUM(A1:A3)"), (1, 1, "=A3*10"), (2, 0, "=$A$2")] {
            wb.set_cell_text("Sheet1", c, r, t).unwrap();
        }
        wb.set_cell_text("Other", 0, 0, "=Sheet1!A3+1").unwrap();
        wb
    }

    fn text(wb: &Workbook, sheet: &str, c: u32, r: u32) -> String {
        wb.input(sheet, c, r).source_text()
    }

    #[test]
    fn inserting_rows_moves_cells_and_references() {
        let mut wb = book();
        wb.insert_rows("Sheet1", 1, 2).unwrap();
        assert_eq!(text(&wb, "Sheet1", 0, 3), "2");
        assert_eq!(text(&wb, "Sheet1", 0, 1), "");
        assert_eq!(text(&wb, "Sheet1", 1, 0), "=SUM(A1:A5)", "a range around the new rows widens");
        assert_eq!(text(&wb, "Sheet1", 1, 3), "=A5*10");
        assert_eq!(text(&wb, "Sheet1", 2, 0), "=$A$4", "absolute references move too");
        assert_eq!(text(&wb, "Other", 0, 0), "=Sheet1!A5+1", "other sheets follow");
        assert_eq!(wb.value("Sheet1", 1, 0), Value::Number(6.0));
        assert_eq!(wb.value("Other", 0, 0), Value::Number(4.0));
    }

    #[test]
    fn rule_formulas_follow_inserted_rows() {
        use crate::model::rules::{CondFormat, Validation, ValidationKind};
        let mut wb = book();
        let mut rules = wb.sheet_rules("Sheet1").unwrap().clone();
        let mut v = Validation::new(vec![Bounds::cell(3, 4)], ValidationKind::Custom);
        v.formula1 = "$A$3>0".into();
        let mut list = Validation::new(vec![Bounds::cell(3, 5)], ValidationKind::List);
        list.formula1 = "\"Yes,No\"".into();
        rules.validations = vec![v, list];
        rules.formats = vec![CondFormat::new(vec![Bounds::cell(2, 0)], CfRule::Formula("$A1>$A$2".into()), Default::default())];
        wb.set_sheet_rules("Sheet1", rules).unwrap();

        wb.insert_rows("Sheet1", 1, 2).unwrap();
        let r = wb.sheet_rules("Sheet1").unwrap();
        assert_eq!(r.validations[0].formula1, "$A$5>0");
        assert_eq!(r.validations[1].formula1, "\"Yes,No\"", "typed lists are left alone");
        assert_eq!(r.formats[0].rule, CfRule::Formula("$A1>$A$4".into()));
        assert_eq!(r.validations[0].ranges, vec![Bounds::cell(3, 6)]);

        wb.delete_rows("Sheet1", 4, 1).unwrap();
        assert_eq!(wb.sheet_rules("Sheet1").unwrap().validations[0].formula1, "#REF!>0");
    }

    #[test]
    fn deleting_rows_gives_ref_errors() {
        let mut wb = book();
        wb.delete_rows("Sheet1", 2, 1).unwrap();
        assert_eq!(text(&wb, "Sheet1", 1, 0), "=SUM(A1:A2)", "a range loses the deleted rows");
        assert_eq!(text(&wb, "Sheet1", 1, 1), "=#REF!*10");
        assert_eq!(text(&wb, "Other", 0, 0), "=#REF!+1");
        assert_eq!(wb.value("Sheet1", 1, 0), Value::Number(3.0));
    }

    #[test]
    fn columns_names_and_layout() {
        let mut wb = book();
        wb.define_name("Top", None, "=Sheet1!$A$1:$A$3", None).unwrap();
        let mut layout = SheetLayout::default();
        layout.col_widths.insert(1, 120.0);
        layout.merges.push(Bounds { c0: 1, r0: 5, c1: 2, r1: 5 });
        wb.set_layout("Sheet1", layout).unwrap();
        let style = wb.intern_style(CellFormat { bold: true, ..CellFormat::default() });
        wb.set_formats("Sheet1", &[(FmtKey::Cell(2, 0), style), (FmtKey::Col(1), style)]).unwrap();
        wb.insert_cols("Sheet1", 0, 1).unwrap();
        assert_eq!(text(&wb, "Sheet1", 2, 0), "=SUM(B1:B3)");
        assert_eq!(wb.names()[0].refers_to, "Sheet1!$B$1:$B$3");
        let l = wb.layout("Sheet1").unwrap();
        assert_eq!(l.col_widths.get(&2), Some(&120.0));
        assert_eq!(l.merges, vec![Bounds { c0: 2, r0: 5, c1: 3, r1: 5 }]);
        assert!(wb.format_at("Sheet1", 3, 0).bold);
        assert!(wb.format_at("Sheet1", 2, 40).bold, "column format moved");
        assert!(!wb.format_at("Sheet1", 1, 40).bold);
        wb.delete_cols("Sheet1", 2, 1).unwrap();
        assert_eq!(wb.layout("Sheet1").unwrap().merges, Vec::<Bounds>::new(), "a merge of one cell is no merge");
        assert_eq!(text(&wb, "Sheet1", 2, 0), "=$B$2", "D1 moved left");
        wb.delete_cols("Sheet1", 0, 2).unwrap();
        assert_eq!(text(&wb, "Sheet1", 0, 0), "=#REF!", "every cell it read is gone");
    }

    #[test]
    fn tables_and_data_at_the_edge() {
        let mut wb = Workbook::new();
        for (c, r, t) in [(0, 0, "Item"), (0, 1, "a"), (0, 2, "b")] {
            wb.set_cell_text("Sheet1", c, r, t).unwrap();
        }
        wb.add_table("T", "Sheet1", Bounds { c0: 0, r0: 0, c1: 0, r1: 2 }, false).unwrap();
        wb.insert_rows("Sheet1", 2, 1).unwrap();
        assert_eq!(wb.tables()[0].bounds.r1, 3);
        assert!(wb.delete_rows("Sheet1", 0, 1).is_err(), "header row alone");
        wb.delete_rows("Sheet1", 0, 4).unwrap();
        assert!(wb.tables().is_empty());
        wb.set_cell_text("Sheet1", 0, MAX_ROW, "x").unwrap();
        assert!(wb.insert_rows("Sheet1", 0, 1).is_err());
    }
}
