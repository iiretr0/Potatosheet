//! Sorting a range by one or more columns, as Excel's Sort dialog does.
//!
//! Rows move as a whole. Formulas in moved rows are adjusted like a copy:
//! relative references move with the row, `$` references stay. Blank keys
//! always sort last, whichever the direction. The sort is stable.

use std::cmp::Ordering;

use crate::formula::ast::Bounds;
use crate::formula::value::Value;
use crate::model::Workbook;
use crate::tools::{check_no_partial_spill, compare_values, data_rows, Writes};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortKey {
    /// Sheet column to sort by (inside the range).
    pub col: u32,
    pub descending: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SortSpec {
    pub bounds: Bounds,
    /// First key decides; later keys break ties.
    pub keys: Vec<SortKey>,
    /// The first row holds headings and stays put.
    pub header: bool,
    pub case_sensitive: bool,
}

/// Does the first row look like headings? Yes when it is all text and some
/// column below it holds something other than text (Excel's guess).
pub fn guess_header(wb: &Workbook, sheet: &str, b: Bounds) -> bool {
    if b.height() < 2 {
        return false;
    }
    let first: Vec<Value> = (b.c0..=b.c1).map(|c| wb.value(sheet, c, b.r0)).collect();
    if first.iter().any(|v| !matches!(v, Value::Text(_))) {
        return false;
    }
    (b.c0..=b.c1).any(|c| matches!(wb.value(sheet, c, b.r0 + 1), Value::Number(_) | Value::Bool(_)))
        || first.iter().zip(b.c0..=b.c1).all(|(v, c)| {
            // Text headings over text data: headings differ from everything below.
            let head = v.display().to_lowercase();
            ((b.r0 + 1)..=b.r1.min(b.r0 + 50)).all(|r| wb.value(sheet, c, r).display().to_lowercase() != head)
        }) && b.height() > 2
}

/// The cells to write to sort `spec`'s range.
pub fn sort(wb: &Workbook, sheet: &str, spec: &SortSpec) -> Result<Writes, String> {
    let b = spec.bounds;
    if spec.keys.is_empty() {
        return Err("Choose a column to sort by".to_string());
    }
    if let Some(k) = spec.keys.iter().find(|k| k.col < b.c0 || k.col > b.c1) {
        return Err(format!("Column {} is outside the range", crate::model::col_label(k.col)));
    }
    check_no_partial_spill(wb, sheet, b)?;
    let rows: Vec<u32> = data_rows(b, spec.header).collect();
    let keys: Vec<Vec<Value>> = rows.iter().map(|&r| spec.keys.iter().map(|k| wb.value(sheet, k.col, r)).collect()).collect();
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by(|&i, &j| {
        for (n, key) in spec.keys.iter().enumerate() {
            let (a, b) = (&keys[i][n], &keys[j][n]);
            let ord = match (a.is_empty(), b.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                _ => {
                    let o = compare_values(a, b, spec.case_sensitive);
                    if key.descending { o.reverse() } else { o }
                }
            };
            if ord != Ordering::Equal {
                return ord;
            }
        }
        Ordering::Equal
    });
    let mut writes = Writes::new();
    for (pos, &i) in order.iter().enumerate() {
        let (from, to) = (rows[i], rows[pos]);
        if from == to {
            continue;
        }
        for c in b.c0..=b.c1 {
            writes.push((c, to, wb.input(sheet, c, from).shifted(0, i64::from(to) - i64::from(from))));
        }
    }
    Ok(writes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::testing::*;

    fn spec(bounds: &str, keys: &[(u32, bool)], header: bool) -> SortSpec {
        SortSpec {
            bounds: b(bounds),
            keys: keys.iter().map(|&(col, descending)| SortKey { col, descending }).collect(),
            header,
            case_sensitive: false,
        }
    }

    #[test]
    fn sorts_rows_by_several_keys_keeping_headers() {
        let mut wb = sheet(&[
            &["Name", "Dept", "Pay"],
            &["Cy", "IT", "50"],
            &["Ana", "HR", "70"],
            &["Bo", "IT", "60"],
            &["Di", "", "40"],
            &["Ed", "HR", "70"],
        ]);
        assert!(guess_header(&wb, "Sheet1", b("A1:C6")));
        let w = sort(&wb, "Sheet1", &spec("A1:C6", &[(1, false), (2, true)], true)).unwrap();
        apply(&mut wb, w);
        assert_eq!(column(&wb, "A", 0..=5), ["Name", "Ana", "Ed", "Bo", "Cy", "Di"]);
        // Blank departments last even when descending.
        let w = sort(&wb, "Sheet1", &spec("A1:C6", &[(1, true)], true)).unwrap();
        apply(&mut wb, w);
        assert_eq!(column(&wb, "B", 1..=5), ["IT", "IT", "HR", "HR", ""]);
    }

    #[test]
    fn formulas_move_with_their_rows() {
        let mut wb = sheet(&[&["3", "=A1*2", "=$A$1"], &["1", "=A2*2", "=$A$1"], &["2", "=A3*2", "=$A$1"]]);
        let w = sort(&wb, "Sheet1", &spec("A1:C3", &[(0, false)], false)).unwrap();
        apply(&mut wb, w);
        assert_eq!(column(&wb, "A", 0..=2), ["1", "2", "3"]);
        assert_eq!(column(&wb, "B", 0..=2), ["2", "4", "6"]);
        assert_eq!(wb.input("Sheet1", 1, 0).source_text(), "=A1*2");
        // Absolute references stay pointed at A1 (now holding 1).
        assert_eq!(column(&wb, "C", 0..=2), ["1", "1", "1"]);
    }

    #[test]
    fn mixed_types_and_errors() {
        let mut wb = sheet(&[&["b"], &["TRUE"], &["10"], &["=1/0"], &["A"], &["2"]]);
        let w = sort(&wb, "Sheet1", &spec("A1:A6", &[(0, false)], false)).unwrap();
        apply(&mut wb, w);
        assert_eq!(column(&wb, "A", 0..=5), ["2", "10", "A", "b", "TRUE", "#DIV/0!"]);
        assert!(sort(&wb, "Sheet1", &spec("A1:A6", &[(3, false)], false)).is_err());
        let wb = sheet(&[&["=SEQUENCE(3)"]]);
        assert!(sort(&wb, "Sheet1", &spec("A2:A3", &[(0, false)], false)).is_err());
    }
}
