//! Remove Duplicates: keep the first row of each set of rows that agree in
//! the chosen columns, close up the gaps, and clear the rows left over at
//! the bottom of the range.

use std::collections::HashSet;

use crate::formula::ast::Bounds;
use crate::model::{CellInput, Workbook};
use crate::tools::{check_no_partial_spill, data_rows, value_key, Writes};

/// What [`remove_duplicates`] did.
#[derive(Debug, Clone, PartialEq)]
pub struct Deduped {
    pub writes: Writes,
    pub removed: usize,
    pub kept: usize,
}

/// Compare rows of `b` on `cols` (sheet columns; all columns when empty).
/// Text is compared ignoring case, as in Excel.
pub fn remove_duplicates(wb: &Workbook, sheet: &str, b: Bounds, cols: &[u32], header: bool) -> Result<Deduped, String> {
    check_no_partial_spill(wb, sheet, b)?;
    let cols: Vec<u32> = if cols.is_empty() { (b.c0..=b.c1).collect() } else { cols.to_vec() };
    if let Some(c) = cols.iter().find(|&&c| c < b.c0 || c > b.c1) {
        return Err(format!("Column {} is outside the range", crate::model::col_label(*c)));
    }
    let rows: Vec<u32> = data_rows(b, header).collect();
    let mut seen = HashSet::new();
    let mut keep = Vec::new();
    for &r in &rows {
        let key: Vec<String> = cols.iter().map(|&c| value_key(&wb.value(sheet, c, r))).collect();
        if seen.insert(key) {
            keep.push(r);
        }
    }
    let mut writes = Writes::new();
    for (i, &from) in keep.iter().enumerate() {
        let to = rows[i];
        if from != to {
            for c in b.c0..=b.c1 {
                writes.push((c, to, wb.input(sheet, c, from).shifted(0, i64::from(to) - i64::from(from))));
            }
        }
    }
    for &r in &rows[keep.len()..] {
        for c in b.c0..=b.c1 {
            writes.push((c, r, CellInput::Empty));
        }
    }
    Ok(Deduped { writes, removed: rows.len() - keep.len(), kept: keep.len() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::testing::*;

    #[test]
    fn keeps_first_of_each() {
        let mut wb = sheet(&[
            &["Name", "City", "Amt"],
            &["Ann", "Oslo", "1"],
            &["Bob", "Rome", "2"],
            &["ann", "OSLO", "3"],
            &["Bob", "Rome", "2"],
            &["Cy", "Rome", "=C5*10"],
        ]);
        let d = remove_duplicates(&wb, "Sheet1", b("A1:C6"), &[], true).unwrap();
        assert_eq!((d.removed, d.kept), (1, 4));
        let d = remove_duplicates(&wb, "Sheet1", b("A1:C6"), &[0, 1], true).unwrap();
        assert_eq!((d.removed, d.kept), (2, 3));
        apply(&mut wb, d.writes);
        assert_eq!(column(&wb, "A", 0..=5), ["Name", "Ann", "Bob", "Cy", "", ""]);
        // The moved formula still points at the row above it.
        assert_eq!(wb.input("Sheet1", 2, 3).source_text(), "=C3*10");
        assert!(remove_duplicates(&wb, "Sheet1", b("A1:C6"), &[7], true).is_err());
    }
}
