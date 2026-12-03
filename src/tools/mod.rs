//! Data tools that work on a workbook: sort, filter, remove duplicates,
//! validation, conditional formatting, text to columns, flash fill, goal
//! seek and pivot tables.
//!
//! Tools never change the workbook themselves. They read it and return
//! what to write (cells, or new sheet rules), so the controller can apply
//! the result as one undoable step.

pub mod condfmt;
pub mod dedupe;
pub mod filter;
pub mod flash_fill;
pub mod goal_seek;
pub mod pivot;
pub mod sort;
pub mod text_columns;
pub mod validate;

use std::cmp::Ordering;

use crate::formula::ast::Bounds;
use crate::formula::eval::Outcome;
use crate::formula::value::Value;
use crate::model::address::{MAX_COL, MAX_ROW};
use crate::model::{CellInput, Workbook};

/// Cells to write: (column, row, new input).
pub type Writes = Vec<(u32, u32, CellInput)>;

/// The block of data around a cell, bounded by empty rows and columns
/// (Excel's "current region", Ctrl+A inside data). A single empty cell
/// gives just that cell.
pub fn current_region(wb: &Workbook, sheet: &str, col: u32, row: u32) -> Bounds {
    let filled = |c: u32, r: u32| !wb.value(sheet, c, r).is_empty() || !matches!(wb.input(sheet, c, r), CellInput::Empty);
    let mut b = Bounds::cell(col, row);
    let row_has = |b: &Bounds, r: u32| (b.c0.saturating_sub(1)..=(b.c1 + 1).min(MAX_COL)).any(|c| filled(c, r));
    let col_has = |b: &Bounds, c: u32| (b.r0.saturating_sub(1)..=(b.r1 + 1).min(MAX_ROW)).any(|r| filled(c, r));
    // Grow until no neighbouring row or column (diagonals included) has data.
    loop {
        let mut grew = false;
        if b.r0 > 0 && row_has(&b, b.r0 - 1) {
            b.r0 -= 1;
            grew = true;
        }
        if b.r1 < MAX_ROW && row_has(&b, b.r1 + 1) {
            b.r1 += 1;
            grew = true;
        }
        if b.c0 > 0 && col_has(&b, b.c0 - 1) {
            b.c0 -= 1;
            grew = true;
        }
        if b.c1 < MAX_COL && col_has(&b, b.c1 + 1) {
            b.c1 += 1;
            grew = true;
        }
        if !grew {
            return b;
        }
    }
}

/// `b` with the cells of `cut` taken out, as up to four rectangles.
pub fn subtract(b: Bounds, cut: Bounds) -> Vec<Bounds> {
    if cut.c0 > b.c1 || cut.c1 < b.c0 || cut.r0 > b.r1 || cut.r1 < b.r0 {
        return vec![b];
    }
    let mut out = Vec::new();
    if cut.r0 > b.r0 {
        out.push(Bounds { r1: cut.r0 - 1, ..b });
    }
    if cut.r1 < b.r1 {
        out.push(Bounds { r0: cut.r1 + 1, ..b });
    }
    let (r0, r1) = (cut.r0.max(b.r0), cut.r1.min(b.r1));
    if cut.c0 > b.c0 {
        out.push(Bounds { c0: b.c0, c1: cut.c0 - 1, r0, r1 });
    }
    if cut.c1 < b.c1 {
        out.push(Bounds { c0: cut.c1 + 1, c1: b.c1, r0, r1 });
    }
    out
}

/// Excel's sort order: numbers, then text (ignoring case unless asked),
/// then FALSE before TRUE, then errors. Blanks are handled by the caller
/// (they always go last).
pub fn compare_values(a: &Value, b: &Value, case_sensitive: bool) -> Ordering {
    fn rank(v: &Value) -> u8 {
        match v {
            Value::Number(_) => 0,
            Value::Text(_) => 1,
            Value::Bool(_) => 2,
            Value::Error(_) => 3,
            Value::Empty => 4,
        }
    }
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.total_cmp(y),
        (Value::Text(x), Value::Text(y)) => {
            let folded = x.to_lowercase().cmp(&y.to_lowercase());
            if case_sensitive && folded == Ordering::Equal {
                // Lower case first, as in Excel's case-sensitive sort.
                y.cmp(x)
            } else {
                folded
            }
        }
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        _ => rank(a).cmp(&rank(b)),
    }
}

/// A key for "same value" tests (duplicates, pivot groups): text ignores case.
pub fn value_key(v: &Value) -> String {
    match v {
        Value::Empty => String::from("e:"),
        Value::Number(n) => format!("n:{}", n),
        Value::Text(s) => format!("t:{}", s.to_lowercase()),
        Value::Bool(b) => format!("b:{}", b),
        Value::Error(e) => format!("x:{}", e.code()),
    }
}

/// Rows of `bounds` that hold data, given whether the first is a header.
pub(crate) fn data_rows(bounds: Bounds, header: bool) -> std::ops::RangeInclusive<u32> {
    if header { (bounds.r0 + 1)..=bounds.r1 } else { bounds.r0..=bounds.r1 }
}

/// A rule formula (validation limit, list source, conditional-format
/// formula) read at (`col`, `row`): it was written for `anchor`, so its
/// relative references move by the distance between them.
pub(crate) fn rule_formula_at(
    wb: &Workbook,
    sheet: &str,
    anchor: (u32, u32),
    col: u32,
    row: u32,
    expr: &crate::formula::ast::Expr,
    pending: Option<&Value>,
) -> Outcome {
    let moved = expr.shifted(i64::from(col) - i64::from(anchor.0), i64::from(row) - i64::from(anchor.1));
    wb.evaluate_expr_at_sheet(sheet, col, row, &moved, pending).unwrap_or(Outcome::Value(Value::Error(crate::formula::value::ErrorKind::Ref)))
}

/// The first value of a formula result.
pub(crate) fn first_value(o: &Outcome) -> Value {
    match o {
        Outcome::Value(v) => v.clone(),
        Outcome::Array(a) => a.get(0, 0).clone(),
    }
}

/// Refuse to move cells that belong to a dynamic array's spill (they are
/// not real cells, as in Excel).
pub(crate) fn check_no_partial_spill(wb: &Workbook, sheet: &str, b: Bounds) -> Result<(), String> {
    for (c, r) in wb.filled_cells(sheet, b) {
        if let Some((ac, ar)) = wb.spill_anchor(sheet, c, r)
            && (ac, ar) != (c, r)
        {
            return Err("This range contains part of a dynamic array; change the array's formula instead".to_string());
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod testing {
    use crate::model::address::parse_a1;
    use crate::model::Workbook;

    /// A workbook whose Sheet1 holds `rows` starting at A1 (typed text).
    pub fn sheet(rows: &[&[&str]]) -> Workbook {
        let mut wb = Workbook::new();
        let mut cells = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            for (c, text) in row.iter().enumerate() {
                if !text.is_empty() {
                    cells.push((c as u32, r as u32, crate::model::CellInput::parse(text)));
                }
            }
        }
        wb.set_cells("Sheet1", cells).unwrap();
        wb
    }

    pub fn apply(wb: &mut Workbook, writes: super::Writes) {
        wb.set_cells("Sheet1", writes).unwrap();
    }

    /// Displayed text of a column, top to bottom over `rows`.
    pub fn column(wb: &Workbook, col: &str, rows: std::ops::RangeInclusive<u32>) -> Vec<String> {
        let c = parse_a1(&format!("{}1", col)).unwrap().col;
        rows.map(|r| wb.value("Sheet1", c, r).display()).collect()
    }

    pub fn b(a1: &str) -> crate::formula::ast::Bounds {
        let (x, y) = a1.split_once(':').unwrap();
        let (p, q) = (parse_a1(x).unwrap(), parse_a1(y).unwrap());
        crate::formula::ast::Bounds { c0: p.col, r0: p.row, c1: q.col, r1: q.row }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn region_and_subtract() {
        let wb = sheet(&[&["a", "b", ""], &["1", "", ""], &["", "", ""], &["", "", "x"]]);
        assert_eq!(current_region(&wb, "Sheet1", 1, 1), b("A1:B2"));
        assert_eq!(current_region(&wb, "Sheet1", 2, 3), b("C4:C4"));
        assert_eq!(current_region(&wb, "Sheet1", 5, 9), b("F10:F10"));
        let pieces = subtract(b("A1:C3"), b("B2:B2"));
        assert_eq!(pieces.iter().map(Bounds::area).sum::<u64>(), 8);
        assert_eq!(subtract(b("A1:A3"), b("C1:C1")), vec![b("A1:A3")]);
        assert!(subtract(b("B2:C3"), b("A1:D4")).is_empty());
    }

    #[test]
    fn excel_sort_order() {
        let mut v = [
            Value::Bool(true),
            Value::Text("b".into()),
            Value::Number(10.0),
            Value::Error(crate::formula::value::ErrorKind::NA),
            Value::Text("A".into()),
            Value::Bool(false),
            Value::Number(-1.0),
        ];
        v.sort_by(|a, b| compare_values(a, b, false));
        let shown: Vec<String> = v.iter().map(Value::display).collect();
        assert_eq!(shown, ["-1", "10", "A", "b", "FALSE", "TRUE", "#N/A"]);
    }
}
