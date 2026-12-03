//! Pivot tables: group a block of data by row and column fields and
//! summarise value fields, laid out as cells (Excel's tabular form).
//!
//! The result is written as plain values. The definition is kept with the
//! workbook so the table can be refreshed after the data changes.

use std::collections::{BTreeSet, HashMap};

use crate::formula::ast::Bounds;
use crate::formula::value::Value;
use crate::model::address::{MAX_COL, MAX_ROW};
use crate::model::{CellInput, Workbook};
use crate::tools::{compare_values, value_key, Writes};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agg {
    Sum,
    Count,
    CountNumbers,
    Average,
    Min,
    Max,
    Product,
    StdDev,
    Var,
    CountDistinct,
}

impl Agg {
    pub const ALL: [Agg; 10] = [
        Agg::Sum,
        Agg::Count,
        Agg::CountNumbers,
        Agg::Average,
        Agg::Min,
        Agg::Max,
        Agg::Product,
        Agg::StdDev,
        Agg::Var,
        Agg::CountDistinct,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Agg::Sum => "Sum",
            Agg::Count => "Count",
            Agg::CountNumbers => "Count Numbers",
            Agg::Average => "Average",
            Agg::Min => "Min",
            Agg::Max => "Max",
            Agg::Product => "Product",
            Agg::StdDev => "StdDev",
            Agg::Var => "Var",
            Agg::CountDistinct => "Distinct Count",
        }
    }

    pub fn parse(s: &str) -> Option<Agg> {
        Some(match s.trim().to_ascii_lowercase().replace([' ', '_', '-'], "").as_str() {
            "sum" => Agg::Sum,
            "count" => Agg::Count,
            "countnumbers" | "countnums" | "countn" => Agg::CountNumbers,
            "average" | "avg" | "mean" => Agg::Average,
            "min" => Agg::Min,
            "max" => Agg::Max,
            "product" => Agg::Product,
            "stddev" | "stdev" | "sd" => Agg::StdDev,
            "var" | "variance" => Agg::Var,
            "distinct" | "countdistinct" | "distinctcount" | "unique" => Agg::CountDistinct,
            _ => return None,
        })
    }

    fn apply(self, values: &[&Value]) -> Value {
        let nums: Vec<f64> = values.iter().filter_map(|v| if let Value::Number(n) = v { Some(*n) } else { None }).collect();
        let num = |x: f64| Value::Number(x);
        match self {
            Agg::Count => num(values.iter().filter(|v| !v.is_empty()).count() as f64),
            Agg::CountNumbers => num(nums.len() as f64),
            Agg::CountDistinct => {
                let set: BTreeSet<String> = values.iter().filter(|v| !v.is_empty()).map(|v| value_key(v)).collect();
                num(set.len() as f64)
            }
            _ if nums.is_empty() => Value::Empty,
            Agg::Sum => num(crate::formula::functions::sum_of(&nums)),
            Agg::Average => num(crate::formula::functions::sum_of(&nums) / nums.len() as f64),
            Agg::Min => num(nums.iter().copied().fold(f64::INFINITY, f64::min)),
            Agg::Max => num(nums.iter().copied().fold(f64::NEG_INFINITY, f64::max)),
            Agg::Product => num(nums.iter().product()),
            Agg::StdDev | Agg::Var => {
                if nums.len() < 2 {
                    return Value::Error(crate::formula::value::ErrorKind::Div0);
                }
                let mean = nums.iter().sum::<f64>() / nums.len() as f64;
                let var = nums.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (nums.len() - 1) as f64;
                num(if self == Agg::Var { var } else { var.sqrt() })
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValueField {
    /// Sheet column of the source.
    pub col: u32,
    pub agg: Agg,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PivotSpec {
    pub source_sheet: String,
    /// Header row (`r0`) and data rows.
    pub source: Bounds,
    pub rows: Vec<u32>,
    pub columns: Vec<u32>,
    pub values: Vec<ValueField>,
    /// Only rows whose shown value in the column is one of these (ignoring case).
    pub filters: Vec<(u32, BTreeSet<String>)>,
    pub grand_totals: bool,
}

/// A pivot table placed in the workbook.
#[derive(Debug, Clone, PartialEq)]
pub struct Pivot {
    pub name: String,
    pub spec: PivotSpec,
    pub sheet: String,
    /// Where the output currently is.
    pub bounds: Bounds,
}

/// A group label (the first value seen) and its key.
#[derive(Debug, Clone)]
struct Group {
    labels: Vec<Value>,
}

/// Build the table as rows of values.
/// Row-group and column-group labels of one pivot cell.
type GroupKey = (Vec<String>, Vec<String>);

pub fn build(wb: &Workbook, spec: &PivotSpec) -> Result<Vec<Vec<Value>>, String> {
    let src = spec.source;
    if src.height() < 2 {
        return Err("The source needs a header row and at least one row of data".into());
    }
    if spec.values.is_empty() {
        return Err("Choose at least one field to summarise".into());
    }
    let all_cols = spec.rows.iter().chain(&spec.columns).chain(spec.values.iter().map(|v| &v.col)).chain(spec.filters.iter().map(|f| &f.0));
    for &c in all_cols {
        if c < src.c0 || c > src.c1 {
            return Err(format!("Column {} is outside the source data", crate::model::col_label(c)));
        }
    }
    let sheet = spec.source_sheet.as_str();
    if !wb.has_sheet(sheet) {
        return Err(format!("Sheet '{}' does not exist", sheet));
    }
    let header = |c: u32| -> String {
        let h = wb.value(sheet, c, src.r0).display();
        if h.is_empty() { crate::model::col_label(c) } else { h }
    };

    // Rows that pass the filters.
    let rows: Vec<u32> = ((src.r0 + 1)..=src.r1)
        .filter(|&r| {
            spec.filters.iter().all(|(c, allowed)| {
                let shown = wb.value(sheet, *c, r).display().to_lowercase();
                allowed.iter().any(|a| a.to_lowercase() == shown)
            })
        })
        .filter(|&r| (src.c0..=src.c1).any(|c| !wb.value(sheet, c, r).is_empty()))
        .collect();

    // Group keys for rows and columns.
    let key_of = |r: u32, cols: &[u32]| -> Vec<String> { cols.iter().map(|&c| value_key(&wb.value(sheet, c, r))).collect() };
    let mut row_groups: HashMap<Vec<String>, Group> = HashMap::new();
    let mut col_groups: HashMap<Vec<String>, Group> = HashMap::new();
    // (row key, col key) → value field → source values.
    let mut cells: HashMap<GroupKey, Vec<Vec<Value>>> = HashMap::new();
    for &r in &rows {
        let rk = key_of(r, &spec.rows);
        let ck = key_of(r, &spec.columns);
        row_groups.entry(rk.clone()).or_insert_with(|| Group { labels: spec.rows.iter().map(|&c| wb.value(sheet, c, r)).collect() });
        col_groups.entry(ck.clone()).or_insert_with(|| Group { labels: spec.columns.iter().map(|&c| wb.value(sheet, c, r)).collect() });
        let slot = cells.entry((rk, ck)).or_insert_with(|| vec![Vec::new(); spec.values.len()]);
        for (i, vf) in spec.values.iter().enumerate() {
            slot[i].push(wb.value(sheet, vf.col, r));
        }
    }
    let sorted = |groups: HashMap<Vec<String>, Group>| -> Vec<(Vec<String>, Group)> {
        let mut v: Vec<(Vec<String>, Group)> = groups.into_iter().collect();
        v.sort_by(|a, b| {
            for (x, y) in a.1.labels.iter().zip(&b.1.labels) {
                // Blanks last, as in Excel.
                let o = match (x.is_empty(), y.is_empty()) {
                    (true, false) => std::cmp::Ordering::Greater,
                    (false, true) => std::cmp::Ordering::Less,
                    _ => compare_values(x, y, false),
                };
                if o.is_ne() {
                    return o;
                }
            }
            std::cmp::Ordering::Equal
        });
        v
    };
    let row_list = sorted(row_groups);
    let col_list = sorted(col_groups);
    let label = |v: &Value| if v.is_empty() { Value::Text("(blank)".into()) } else { v.clone() };
    let value_names: Vec<String> = spec.values.iter().map(|v| format!("{} of {}", v.agg.label(), header(v.col))).collect();

    let n_labels = spec.rows.len().max(1);
    let has_cols = !spec.columns.is_empty();
    let mut out: Vec<Vec<Value>> = Vec::new();
    // Headers.
    if has_cols {
        let mut top = vec![Value::Empty; n_labels];
        top[0] = Value::Text(spec.columns.iter().map(|&c| header(c)).collect::<Vec<_>>().join(" / "));
        for (_, g) in &col_list {
            let name = g.labels.iter().map(|v| label(v).display()).collect::<Vec<_>>().join(" / ");
            for _ in &spec.values {
                top.push(Value::Text(name.clone()));
            }
        }
        if spec.grand_totals {
            for _ in &spec.values {
                top.push(Value::Text("Grand Total".into()));
            }
        }
        out.push(top);
    }
    let mut head: Vec<Value> = if spec.rows.is_empty() {
        vec![Value::Empty]
    } else {
        spec.rows.iter().map(|&c| Value::Text(header(c))).collect()
    };
    let blocks = col_list.len() + usize::from(has_cols && spec.grand_totals);
    for _ in 0..blocks {
        head.extend(value_names.iter().map(|n| Value::Text(n.clone())));
    }
    out.push(head);

    // Body: one row per row group (or a single row with no row fields).
    let agg_over = |rk: Option<&Vec<String>>, ck: Option<&Vec<String>>, i: usize| -> Value {
        let mut vals: Vec<&Value> = Vec::new();
        for ((r, c), slot) in &cells {
            if rk.is_none_or(|k| k == r) && ck.is_none_or(|k| k == c) {
                vals.extend(slot[i].iter());
            }
        }
        spec.values[i].agg.apply(&vals)
    };
    let body_row = |rk: Option<&Vec<String>>, labels: Vec<Value>| -> Vec<Value> {
        let mut row = labels;
        for (ck, _) in &col_list {
            for i in 0..spec.values.len() {
                row.push(agg_over(rk, Some(ck), i));
            }
        }
        if has_cols && spec.grand_totals {
            for i in 0..spec.values.len() {
                row.push(agg_over(rk, None, i));
            }
        }
        row
    };
    if spec.rows.is_empty() {
        out.push(body_row(None, vec![Value::Text("Total".into())]));
    } else {
        for (rk, g) in &row_list {
            out.push(body_row(Some(rk), g.labels.iter().map(label).collect()));
        }
        if spec.grand_totals {
            let mut labels = vec![Value::Empty; n_labels];
            labels[0] = Value::Text("Grand Total".into());
            out.push(body_row(None, labels));
        }
    }
    Ok(out)
}

/// Writes that put `table` at (`col`, `row`) on `sheet`, clearing the
/// previous output `old` (a refresh). Refuses to overwrite other data.
pub fn place(wb: &Workbook, sheet: &str, (col, row): (u32, u32), table: &[Vec<Value>], old: Option<Bounds>) -> Result<(Writes, Bounds), String> {
    let height = table.len() as u32;
    let width = table.iter().map(Vec::len).max().unwrap_or(0) as u32;
    if height == 0 || width == 0 {
        return Err("The pivot table is empty".into());
    }
    if u64::from(col) + u64::from(width) - 1 > u64::from(MAX_COL) || u64::from(row) + u64::from(height) - 1 > u64::from(MAX_ROW) {
        return Err("The pivot table does not fit there".into());
    }
    let b = Bounds { c0: col, r0: row, c1: col + width - 1, r1: row + height - 1 };
    let ours = |c: u32, r: u32| old.is_some_and(|o| o.contains(c, r));
    if wb.filled_cells(sheet, b).iter().any(|&(c, r)| !ours(c, r)) {
        return Err("The pivot table would overwrite data; choose an empty place".into());
    }
    let mut writes = Writes::new();
    if let Some(o) = old {
        for (c, r) in wb.filled_cells(sheet, o) {
            if !b.contains(c, r) {
                writes.push((c, r, CellInput::Empty));
            }
        }
    }
    for (i, line) in table.iter().enumerate() {
        for j in 0..width as usize {
            let v = line.get(j).cloned().unwrap_or_default();
            let input = match v {
                Value::Empty => CellInput::Empty,
                Value::Number(n) => CellInput::Number(n),
                Value::Bool(x) => CellInput::Bool(x),
                Value::Text(s) => CellInput::Text(s),
                Value::Error(e) => CellInput::from_error(e),
            };
            writes.push((col + j as u32, row + i as u32, input));
        }
    }
    Ok((writes, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::testing::*;

    fn data() -> Workbook {
        sheet(&[
            &["Region", "Rep", "Product", "Sales"],
            &["North", "Ann", "Tea", "100"],
            &["South", "Bob", "Tea", "50"],
            &["North", "Ann", "Coffee", "30"],
            &["North", "Cy", "Tea", "20"],
            &["South", "Bob", "Coffee", "80"],
            &["", "Di", "Tea", "5"],
        ])
    }

    fn spec(rows: &[u32], columns: &[u32], values: &[(u32, Agg)]) -> PivotSpec {
        PivotSpec {
            source_sheet: "Sheet1".into(),
            source: b("A1:D7"),
            rows: rows.to_vec(),
            columns: columns.to_vec(),
            values: values.iter().map(|&(col, agg)| ValueField { col, agg }).collect(),
            filters: Vec::new(),
            grand_totals: true,
        }
    }

    fn shown(t: &[Vec<Value>]) -> Vec<Vec<String>> {
        t.iter().map(|r| r.iter().map(Value::display).collect()).collect()
    }

    #[test]
    fn rows_only() {
        let t = build(&data(), &spec(&[0], &[], &[(3, Agg::Sum), (3, Agg::Count)])).unwrap();
        assert_eq!(
            shown(&t),
            [
                vec!["Region", "Sum of Sales", "Count of Sales"],
                vec!["North", "150", "3"],
                vec!["South", "130", "2"],
                vec!["(blank)", "5", "1"],
                vec!["Grand Total", "285", "6"],
            ]
        );
    }

    #[test]
    fn rows_and_columns_with_filter() {
        let mut s = spec(&[0], &[2], &[(3, Agg::Sum)]);
        s.filters.push((0, ["north".to_string(), "South".to_string()].into()));
        let t = build(&data(), &s).unwrap();
        assert_eq!(
            shown(&t),
            [
                vec!["Product", "Coffee", "Tea", "Grand Total"],
                vec!["Region", "Sum of Sales", "Sum of Sales", "Sum of Sales"],
                vec!["North", "30", "120", "150"],
                vec!["South", "80", "50", "130"],
                vec!["Grand Total", "110", "170", "280"],
            ]
        );
        let t = build(&data(), &spec(&[], &[], &[(1, Agg::CountDistinct), (3, Agg::Average)])).unwrap();
        assert_eq!(shown(&t), [vec!["", "Distinct Count of Rep", "Average of Sales"], vec!["Total", "4", "47.5"]]);
        assert!(build(&data(), &spec(&[0], &[], &[])).is_err());
        assert!(build(&data(), &spec(&[9], &[], &[(3, Agg::Sum)])).is_err());
    }

    #[test]
    fn placing_and_refreshing() {
        let mut wb = data();
        let s = spec(&[0], &[], &[(3, Agg::Sum)]);
        let t = build(&wb, &s).unwrap();
        assert!(place(&wb, "Sheet1", (2, 0), &t, None).is_err(), "would overwrite data");
        let (w, bounds) = place(&wb, "Sheet1", (6, 0), &t, None).unwrap();
        apply(&mut wb, w);
        assert_eq!(bounds, b("G1:H5"));
        // Refresh after a change: the old output is replaced in place.
        wb.set_cell_text("Sheet1", 3, 1, "1000").unwrap();
        let t = build(&wb, &s).unwrap();
        let (w, _) = place(&wb, "Sheet1", (6, 0), &t, Some(bounds)).unwrap();
        apply(&mut wb, w);
        assert_eq!(wb.value("Sheet1", 7, 1), Value::Number(1050.0));
    }
}
