//! Cell-level comparison of two workbooks.
//!
//! Rows are aligned the way text diffs align lines, so inserting a row
//! shows as one inserted row rather than every row below it changing.
//! Formulas are compared in relative form (`=A5` in row 10 and `=A6` in
//! row 11 are the same formula), so formulas that only moved with their
//! rows do not count as edits. A cell whose content is the same but whose
//! result differs is reported as recalculated.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::formula::ast::{CellRef, Expr};
use crate::model::address::cell_name;
use crate::model::{CellInput, Workbook};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Change {
    Added,
    Removed,
    /// The content changed.
    Edited,
    /// Same content, different result.
    Recalculated,
}

impl Change {
    pub fn label(self) -> &'static str {
        match self {
            Change::Added => "added",
            Change::Removed => "removed",
            Change::Edited => "changed",
            Change::Recalculated => "new result",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CellDiff {
    pub kind: Change,
    /// Where the cell is in the newer workbook (for removed cells: where
    /// their row was, as near as the newer sheet allows).
    pub at: (u32, u32),
    /// Where it was in the older workbook, when it existed there.
    pub old: Option<(u32, u32)>,
    pub before: String,
    pub after: String,
    pub before_value: String,
    pub after_value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetStatus {
    Same,
    Added,
    Removed,
    Renamed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SheetDiff {
    /// Name in the newer workbook (the older one for removed sheets).
    pub name: String,
    pub old_name: Option<String>,
    pub status: SheetStatus,
    /// Rows of the newer sheet that are new.
    pub rows_inserted: Vec<u32>,
    /// Rows of the older sheet that are gone.
    pub rows_deleted: Vec<u32>,
    pub cells: Vec<CellDiff>,
    /// Other changes: notes, rules, protection.
    pub other: Vec<String>,
}

impl SheetDiff {
    pub fn is_empty(&self) -> bool {
        self.status == SheetStatus::Same && self.cells.is_empty() && self.other.is_empty() && self.rows_inserted.is_empty() && self.rows_deleted.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WorkbookDiff {
    pub sheets: Vec<SheetDiff>,
    /// Defined names added, removed or changed.
    pub names: Vec<String>,
    /// More cells changed than are listed.
    pub truncated: bool,
}

/// Most cells listed per comparison.
pub const MAX_CELLS: usize = 20_000;
/// Row alignment compares every row with every row up to this many pairs;
/// beyond it, rows past the common start and end are paired in order.
const MAX_ALIGN: usize = 4_000_000;

impl WorkbookDiff {
    pub fn is_empty(&self) -> bool {
        self.names.is_empty() && self.sheets.iter().all(SheetDiff::is_empty)
    }

    pub fn cell_count(&self) -> usize {
        self.sheets.iter().map(|s| s.cells.len()).sum()
    }

    /// One line for a status bar.
    pub fn summary(&self) -> String {
        if self.is_empty() {
            return "No differences".into();
        }
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for s in &self.sheets {
            for c in &s.cells {
                *counts.entry(c.kind.label()).or_default() += 1;
            }
        }
        let mut parts: Vec<String> = counts.iter().map(|(k, n)| format!("{} {}", n, k)).collect();
        let ins: usize = self.sheets.iter().map(|s| s.rows_inserted.len()).sum();
        let del: usize = self.sheets.iter().map(|s| s.rows_deleted.len()).sum();
        if ins > 0 {
            parts.push(format!("{} row{} inserted", ins, if ins == 1 { "" } else { "s" }));
        }
        if del > 0 {
            parts.push(format!("{} row{} deleted", del, if del == 1 { "" } else { "s" }));
        }
        for s in &self.sheets {
            match s.status {
                SheetStatus::Added => parts.push(format!("sheet '{}' added", s.name)),
                SheetStatus::Removed => parts.push(format!("sheet '{}' removed", s.name)),
                SheetStatus::Renamed => parts.push(format!("'{}' renamed to '{}'", s.old_name.as_deref().unwrap_or(""), s.name)),
                SheetStatus::Same => {}
            }
        }
        let other: usize = self.sheets.iter().map(|s| s.other.len()).sum::<usize>() + self.names.len();
        if other > 0 {
            parts.push(format!("{} other change{}", other, if other == 1 { "" } else { "s" }));
        }
        let mut text = parts.join(", ");
        if self.truncated {
            text.push_str(" (list cut short)");
        }
        text
    }

    /// Changed cells of one sheet of the newer workbook, for highlighting.
    pub fn cells_on(&self, sheet: &str) -> HashMap<(u32, u32), Change> {
        let mut out = HashMap::new();
        for s in self.sheets.iter().filter(|s| s.name == sheet && s.status != SheetStatus::Removed) {
            for c in &s.cells {
                // A removed cell must not hide a change at the same place.
                out.entry(c.at).and_modify(|k| if c.kind != Change::Removed { *k = c.kind }).or_insert(c.kind);
            }
        }
        out
    }

    /// Rows: one per change, for a report sheet.
    pub fn report_rows(&self) -> Vec<[String; 6]> {
        let mut rows = vec![["Sheet", "Cell", "Change", "Before", "After", "Was in"].map(String::from)];
        for s in &self.sheets {
            match s.status {
                SheetStatus::Added | SheetStatus::Removed | SheetStatus::Renamed => rows.push([
                    s.name.clone(),
                    String::new(),
                    match s.status {
                        SheetStatus::Added => "sheet added",
                        SheetStatus::Removed => "sheet removed",
                        _ => "sheet renamed",
                    }
                    .into(),
                    s.old_name.clone().unwrap_or_default(),
                    String::new(),
                    String::new(),
                ]),
                SheetStatus::Same => {}
            }
            for r in &s.rows_inserted {
                rows.push([s.name.clone(), format!("row {}", r + 1), "row inserted".into(), String::new(), String::new(), String::new()]);
            }
            for r in &s.rows_deleted {
                rows.push([s.name.clone(), String::new(), "row deleted".into(), String::new(), String::new(), format!("row {}", r + 1)]);
            }
            for c in &s.cells {
                let (before, after) = match c.kind {
                    Change::Recalculated => (c.before_value.clone(), c.after_value.clone()),
                    _ => (c.before.clone(), c.after.clone()),
                };
                let was = match c.old {
                    Some(o) if o != c.at => cell_name(o.0, o.1),
                    _ => String::new(),
                };
                let cell = if c.kind == Change::Removed { String::new() } else { cell_name(c.at.0, c.at.1) };
                rows.push([s.name.clone(), cell, c.kind.label().into(), before, after, if c.kind == Change::Removed { c.old.map(|o| cell_name(o.0, o.1)).unwrap_or_default() } else { was }]);
            }
            for o in &s.other {
                rows.push([s.name.clone(), String::new(), o.clone(), String::new(), String::new(), String::new()]);
            }
        }
        for n in &self.names {
            rows.push([String::new(), String::new(), n.clone(), String::new(), String::new(), String::new()]);
        }
        rows
    }
}

/// A formula with relative references written as offsets from its cell.
fn relative_text(expr: &Expr, col: u32, row: u32) -> String {
    let off = |r: &CellRef| -> String {
        let c = if r.abs_col { format!("C{}", r.col) } else { format!("C[{}]", i64::from(r.col) - i64::from(col)) };
        let rr = if r.abs_row { format!("R{}", r.row) } else { format!("R[{}]", i64::from(r.row) - i64::from(row)) };
        let sheet = r.sheet.as_ref().map(|s| format!("{}!", s)).unwrap_or_default();
        format!("{}{}{}", sheet, rr, c)
    };
    let mut e = expr.clone();
    e.walk_mut(&mut |node| {
        let replaced = match node {
            Expr::Ref(r) => Some(off(r)),
            Expr::Range(r) if !r.whole_columns => Some(format!("{}{}:{}", r.sheet.as_ref().map(|s| format!("{}!", s)).unwrap_or_default(), off(&r.start), off(&r.end))),
            Expr::Spill(r) => Some(format!("{}#", off(r))),
            _ => None,
        };
        if let Some(text) = replaced {
            *node = Expr::Name(text);
        }
    });
    e.to_string()
}

/// What a cell holds, comparable across positions.
fn signature(input: &CellInput, col: u32, row: u32) -> String {
    match input.as_formula() {
        Some(f) => match f.expr() {
            Some(e) => format!("={}", relative_text(&e, col, row)),
            None => format!("={}", f.source()),
        },
        None => input.source_text(),
    }
}

struct Side<'a> {
    wb: &'a Workbook,
    sheet: &'a str,
    /// Row → filled columns.
    rows: BTreeMap<u32, Vec<u32>>,
    max_row: Option<u32>,
}

impl<'a> Side<'a> {
    fn new(wb: &'a Workbook, sheet: &'a str) -> Self {
        let mut rows: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        if let Some(s) = wb.get_sheet(sheet) {
            for (&(c, r), input) in s.iter_cells() {
                if !matches!(input, CellInput::Empty) {
                    rows.entry(r).or_default().push(c);
                }
            }
        }
        for cols in rows.values_mut() {
            cols.sort_unstable();
        }
        let max_row = rows.keys().next_back().copied();
        Side { wb, sheet, rows, max_row }
    }

    fn row_signature(&self, r: u32) -> String {
        let Some(cols) = self.rows.get(&r) else { return String::new() };
        cols.iter().map(|&c| format!("{}\u{1f}{}", c, signature(self.wb.input(self.sheet, c, r), c, r))).collect::<Vec<_>>().join("\u{1e}")
    }

    fn len(&self) -> usize {
        self.max_row.map_or(0, |m| m as usize + 1)
    }
}

/// Pairs of (old row, new row) that hold the same content, in order.
fn align(old: &[String], new: &[String]) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    let mut start = 0;
    while start < old.len() && start < new.len() && old[start] == new[start] {
        pairs.push((start, start));
        start += 1;
    }
    let (mut oe, mut ne) = (old.len(), new.len());
    let mut tail = Vec::new();
    while oe > start && ne > start && old[oe - 1] == new[ne - 1] {
        oe -= 1;
        ne -= 1;
        tail.push((oe, ne));
    }
    let (a, b) = (&old[start..oe], &new[start..ne]);
    if !a.is_empty() && !b.is_empty() && a.len() * b.len() <= MAX_ALIGN {
        // Longest common subsequence.
        let w = b.len() + 1;
        let mut t = vec![0u32; (a.len() + 1) * w];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                t[i * w + j] = if a[i] == b[j] { t[(i + 1) * w + j + 1] + 1 } else { t[(i + 1) * w + j].max(t[i * w + j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < a.len() && j < b.len() {
            if a[i] == b[j] {
                pairs.push((start + i, start + j));
                i += 1;
                j += 1;
            } else if t[(i + 1) * w + j] >= t[i * w + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    pairs.extend(tail.into_iter().rev());
    pairs
}

fn compare_sheets(old: &Side, new: &Side, out: &mut SheetDiff, budget: &mut usize) {
    let old_sigs: Vec<String> = (0..old.len() as u32).map(|r| old.row_signature(r)).collect();
    let new_sigs: Vec<String> = (0..new.len() as u32).map(|r| new.row_signature(r)).collect();
    let matched = align(&old_sigs, &new_sigs);
    // Walk the gaps between matched rows: pair rows in order (edited rows),
    // the rest are inserted or deleted.
    let mut row_pairs: Vec<(Option<u32>, Option<u32>)> = Vec::new();
    let (mut oi, mut ni) = (0usize, 0usize);
    for &(mo, mn) in matched.iter().chain(std::iter::once(&(old_sigs.len(), new_sigs.len()))) {
        let gap_old: Vec<usize> = (oi..mo).collect();
        let gap_new: Vec<usize> = (ni..mn).collect();
        for k in 0..gap_old.len().max(gap_new.len()) {
            row_pairs.push((gap_old.get(k).map(|&r| r as u32), gap_new.get(k).map(|&r| r as u32)));
        }
        if mo < old_sigs.len() {
            row_pairs.push((Some(mo as u32), Some(mn as u32)));
        }
        oi = mo + 1;
        ni = mn + 1;
    }
    let mut last_new_row = 0;
    for (o, n) in row_pairs {
        let blank = |side: &Side, r: Option<u32>| r.is_none_or(|r| !side.rows.contains_key(&r));
        match (o, n) {
            (Some(o), None) if !blank(old, Some(o)) => out.rows_deleted.push(o),
            (None, Some(n)) if !blank(new, Some(n)) => out.rows_inserted.push(n),
            _ => {}
        }
        if let Some(n) = n {
            last_new_row = n;
        }
        let empty = Vec::new();
        let old_cols = o.and_then(|r| old.rows.get(&r)).unwrap_or(&empty);
        let new_cols = n.and_then(|r| new.rows.get(&r)).unwrap_or(&empty);
        let cols: BTreeSet<u32> = old_cols.iter().chain(new_cols).copied().collect();
        for c in cols {
            if *budget == 0 {
                return;
            }
            let oi = o.map(|r| old.wb.input(old.sheet, c, r)).filter(|i| !matches!(i, CellInput::Empty));
            let ni = n.map(|r| new.wb.input(new.sheet, c, r)).filter(|i| !matches!(i, CellInput::Empty));
            let ov = o.map(|r| old.wb.value(old.sheet, c, r).display()).unwrap_or_default();
            let nv = n.map(|r| new.wb.value(new.sheet, c, r).display()).unwrap_or_default();
            let kind = match (oi, ni) {
                (None, None) => continue,
                (None, Some(_)) => Change::Added,
                (Some(_), None) => Change::Removed,
                (Some(a), Some(b)) => {
                    let (o, n) = (o.expect("old row"), n.expect("new row"));
                    if signature(a, c, o) != signature(b, c, n) {
                        Change::Edited
                    } else if ov != nv {
                        Change::Recalculated
                    } else {
                        continue;
                    }
                }
            };
            *budget -= 1;
            out.cells.push(CellDiff {
                kind,
                at: (c, n.unwrap_or(last_new_row)),
                old: o.map(|r| (c, r)).filter(|_| oi.is_some()),
                before: oi.map(|i| i.source_text()).unwrap_or_default(),
                after: ni.map(|i| i.source_text()).unwrap_or_default(),
                before_value: ov,
                after_value: nv,
            });
        }
    }
}

/// Notes, rules and protection.
fn compare_other(old: &Workbook, old_name: &str, new: &Workbook, new_name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let empty = Default::default();
    let a = old.sheet_rules(old_name).unwrap_or(&empty);
    let b = new.sheet_rules(new_name).unwrap_or(&empty);
    let cells: BTreeSet<(u32, u32)> = a.notes.keys().chain(b.notes.keys()).copied().collect();
    for (c, r) in cells {
        match (a.notes.get(&(c, r)), b.notes.get(&(c, r))) {
            (None, Some(n)) => out.push(format!("note on {} added: {}", cell_name(c, r), n.text)),
            (Some(_), None) => out.push(format!("note on {} removed", cell_name(c, r))),
            (Some(x), Some(y)) if x != y => out.push(format!("note on {} changed: {}", cell_name(c, r), y.text)),
            _ => {}
        }
    }
    if a.filter != b.filter {
        out.push("filter changed".into());
    }
    if a.hidden_rows != b.hidden_rows {
        out.push("hidden rows changed".into());
    }
    if a.validations != b.validations {
        out.push(format!("validation rules changed ({} → {})", a.validations.len(), b.validations.len()));
    }
    if a.formats != b.formats {
        out.push(format!("conditional formats changed ({} → {})", a.formats.len(), b.formats.len()));
    }
    if a.unlocked != b.unlocked || a.hidden_formulas != b.hidden_formulas {
        out.push("locked or hidden cells changed".into());
    }
    match (old.sheet_protection(old_name).is_some(), new.sheet_protection(new_name).is_some()) {
        (false, true) => out.push("sheet protected".into()),
        (true, false) => out.push("sheet unprotected".into()),
        _ => {}
    }
    out
}

/// How much of `a`'s content `b` also has, 0–1 (for spotting renames).
fn similarity(old: &Side, new: &Side) -> f64 {
    let set = |s: &Side| -> BTreeSet<String> { (0..s.len() as u32).map(|r| s.row_signature(r)).filter(|x| !x.is_empty()).collect() };
    let (a, b) = (set(old), set(new));
    // Empty sheets say nothing about each other.
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    a.intersection(&b).count() as f64 / a.len().max(b.len()) as f64
}

/// Compare `old` with `new`.
pub fn diff(old: &Workbook, new: &Workbook) -> WorkbookDiff {
    let mut out = WorkbookDiff::default();
    let mut budget = MAX_CELLS;
    let old_names = old.sheet_names();
    let new_names = new.sheet_names();
    let mut unmatched_old: Vec<String> = old_names.iter().filter(|n| !new.has_sheet(n)).cloned().collect();
    for name in &new_names {
        let (old_name, status) = if old.has_sheet(name) {
            (Some(name.clone()), SheetStatus::Same)
        } else {
            // A sheet that is gone with much the same content: renamed.
            let new_side = Side::new(new, name);
            let best = unmatched_old
                .iter()
                .map(|o| (o.clone(), similarity(&Side::new(old, o), &new_side)))
                .filter(|(_, s)| *s >= 0.6)
                .max_by(|x, y| x.1.total_cmp(&y.1));
            match best {
                Some((o, _)) => {
                    unmatched_old.retain(|x| *x != o);
                    (Some(o), SheetStatus::Renamed)
                }
                None => (None, SheetStatus::Added),
            }
        };
        let mut sd = SheetDiff {
            name: name.clone(),
            old_name: (status == SheetStatus::Renamed).then(|| old_name.clone()).flatten(),
            status,
            rows_inserted: Vec::new(),
            rows_deleted: Vec::new(),
            cells: Vec::new(),
            other: Vec::new(),
        };
        if let Some(o) = &old_name {
            compare_sheets(&Side::new(old, o), &Side::new(new, name), &mut sd, &mut budget);
            sd.other = compare_other(old, o, new, name);
        }
        if !sd.is_empty() {
            out.sheets.push(sd);
        }
    }
    for name in unmatched_old {
        out.sheets.push(SheetDiff {
            name,
            old_name: None,
            status: SheetStatus::Removed,
            rows_inserted: Vec::new(),
            rows_deleted: Vec::new(),
            cells: Vec::new(),
            other: Vec::new(),
        });
    }
    out.truncated = budget == 0;
    // Names.
    let key = |n: &crate::model::NameInfo| (n.name.to_ascii_lowercase(), n.scope.clone());
    let a: BTreeMap<_, _> = old.names().into_iter().map(|n| (key(&n), n)).collect();
    let b: BTreeMap<_, _> = new.names().into_iter().map(|n| (key(&n), n)).collect();
    for (k, n) in &b {
        match a.get(k) {
            None => out.names.push(format!("name {} added (={})", n.name, n.refers_to)),
            Some(o) if o.refers_to != n.refers_to => out.names.push(format!("name {} changed: ={} → ={}", n.name, o.refers_to, n.refers_to)),
            _ => {}
        }
    }
    for (k, n) in &a {
        if !b.contains_key(k) {
            out.names.push(format!("name {} removed", n.name));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::testing::sheet;

    #[test]
    fn edits_and_recalculations() {
        let old = sheet(&[&["Item", "Qty"], &["pear", "5"], &["kiwi", "7"], &["Total", "=SUM(B2:B3)"]]);
        let mut new = old.clone();
        new.set_cell_text("Sheet1", 1, 1, "6").unwrap();
        new.set_cell_text("Sheet1", 2, 0, "Note").unwrap();
        let d = diff(&old, &new);
        let cells = &d.sheets[0].cells;
        assert_eq!(cells.len(), 3, "{:?}", cells);
        assert!(cells.iter().any(|c| c.kind == Change::Added && c.at == (2, 0)));
        assert!(cells.iter().any(|c| c.kind == Change::Edited && c.at == (1, 1) && c.before == "5" && c.after == "6"));
        assert!(cells.iter().any(|c| c.kind == Change::Recalculated && c.at == (1, 3) && c.before_value == "12" && c.after_value == "13"));
        assert_eq!(d.summary(), "1 added, 1 changed, 1 new result");
        assert!(diff(&old, &old).is_empty());
    }

    #[test]
    fn inserted_rows_are_not_everything_changing() {
        let old = sheet(&[&["a", "1"], &["b", "2"], &["c", "3"], &["sum", "=SUM(B1:B3)"], &["x", "=B4*2"]]);
        // Insert a row after "a": formulas below move and shift.
        let new = sheet(&[&["a", "1"], &["new", "9"], &["b", "2"], &["c", "3"], &["sum", "=SUM(B1:B4)"], &["x", "=B5*2"]]);
        let d = diff(&old, &new);
        let s = &d.sheets[0];
        assert_eq!(s.rows_inserted, vec![1]);
        assert!(s.rows_deleted.is_empty());
        // The SUM range grew: that is an edit. x moved with its row: not an edit, but a new result.
        let kinds: Vec<(Change, (u32, u32))> = s.cells.iter().map(|c| (c.kind, c.at)).collect();
        assert!(kinds.contains(&(Change::Edited, (1, 4))), "{:?}", kinds);
        assert!(kinds.contains(&(Change::Recalculated, (1, 5))), "{:?}", kinds);
        assert!(!kinds.iter().any(|(_, at)| at.1 == 2 || at.1 == 3), "moved rows are unchanged: {:?}", kinds);
        let rows = d.report_rows();
        assert_eq!(rows[0][0], "Sheet");
        assert!(rows.iter().any(|r| r[2] == "row inserted" && r[1] == "row 2"));
    }

    #[test]
    fn sheets_and_names() {
        let mut old = sheet(&[&["a", "1"], &["b", "2"], &["c", "3"]]);
        old.add_sheet("Gone").unwrap();
        old.define_name("Rate", None, "=0.1", None).unwrap();
        let mut new = old.clone();
        new.rename_sheet("Sheet1", "Data").unwrap();
        new.remove_sheet("Gone").unwrap();
        new.add_sheet("Fresh").unwrap();
        new.define_name("Rate", None, "=0.2", None).unwrap();
        let d = diff(&old, &new);
        let status: Vec<(&str, SheetStatus)> = d.sheets.iter().map(|s| (s.name.as_str(), s.status)).collect();
        assert!(status.contains(&("Data", SheetStatus::Renamed)), "{:?}", status);
        assert!(status.contains(&("Fresh", SheetStatus::Added)));
        assert!(status.contains(&("Gone", SheetStatus::Removed)));
        assert_eq!(d.names, vec!["name Rate changed: =0.1 → =0.2"]);
        assert_eq!(relative_text(&crate::formula::parser::parse_formula("A5+$B$2+SUM(C1:C3)").unwrap(), 0, 9), "R[-5]C[0]+R1C1+SUM(R[-9]C[2]:R[-7]C[2])");
    }
}
