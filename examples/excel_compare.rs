//! Checks PotatoSheet's formula results against Microsoft Excel's.
//!
//! `cargo run --release --example excel_compare build <formulas.txt> <out.xlsx>`
//! writes a workbook with a `Data` sheet and a `Tests` sheet: one formula per
//! line of the text file (lines starting with `#` are skipped).
//! Open it in Excel, recalculate everything and save it under a new name, then
//! `cargo run --release --example excel_compare compare <formulas.txt> <excel-saved.xlsx>`
//! prints every formula whose Excel result differs from PotatoSheet's.

use calamine::{open_workbook_auto, Data, Reader};
use potatosheet::formula::value::Value;
use potatosheet::io::{save, ExportMode};
use potatosheet::model::{CellInput, Workbook};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [mode, list, file] = &args[..] else {
        eprintln!("usage: excel_compare build|compare <formulas.txt> <file.xlsx>");
        std::process::exit(2);
    };
    let formulas: Vec<String> = std::fs::read_to_string(list)
        .unwrap()
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with('='))
        .map(String::from)
        .collect();
    let wb = build(&formulas);
    match mode.as_str() {
        "build" => {
            save(&wb, "Tests", std::path::Path::new(file), ExportMode::Raw).unwrap();
            println!("wrote {} formulas to {file}", formulas.len());
        }
        "compare" => compare(&wb, &formulas, file),
        _ => panic!("mode must be build or compare"),
    }
}

fn build(formulas: &[String]) -> Workbook {
    let mut wb = Workbook::new();
    wb.rename_sheet("Sheet1", "Data").unwrap();
    wb.add_sheet("Tests").unwrap();
    let n = |x: f64| CellInput::Number(x);
    let t = |s: &str| CellInput::Text(s.into());
    let a = [3.0, 1.0, 4.0, 1.0, 5.0, 9.0, 2.0, 6.0, 5.0, 3.0];
    let b = ["apple", "Banana", "cherry", "apple", "date", "Elder", "fig", "grape", "apple", "kiwi"];
    let c = [2.5, -1.0, 0.0, 7.0, 3.25, 10.0, 8.0, -4.0, 6.0, 1.0];
    let d = [n(1.0), t("x"), CellInput::Bool(true), CellInput::Empty, n(5.0), t("7"), n(0.0), CellInput::Bool(false), n(3.0), n(2.0)];
    let e = [45292.0, 45323.0, 45352.0, 45383.0, 45413.0, 45444.0, 45474.0, 45505.0, 45536.0, 45566.0];
    let g = [2.1, 3.9, 6.2, 8.1, 9.8, 12.2, 13.9, 16.1, 18.0, 20.2];
    let h = [-1000.0, 300.0, 400.0, 500.0, 200.0];
    let i = ["a1b2", " padded   text ", "Hello World", "x-y-z", "MiXeD cAsE"];
    let j = [45300.0, 45310.0, 45350.0];
    let mut cells = Vec::new();
    for (r, d) in d.into_iter().enumerate() {
        let r32 = r as u32;
        cells.push((0, r32, n(a[r])));
        cells.push((1, r32, t(b[r])));
        cells.push((2, r32, n(c[r])));
        cells.push((3, r32, d));
        cells.push((4, r32, n(e[r])));
        cells.push((5, r32, n(r as f64 + 1.0)));
        cells.push((6, r32, n(g[r])));
        if r < 5 {
            cells.push((7, r32, n(h[r])));
            cells.push((8, r32, t(i[r])));
            cells.push((10, r32, n(r as f64 * 2.0)));
        }
        if r < 3 {
            cells.push((9, r32, n(j[r])));
        }
    }
    // An error inside a range, for AGGREGATE's "ignore errors".
    cells.push((10, 2, CellInput::formula("1/0")));
    wb.set_cells("Data", cells).unwrap();
    let tests: Vec<_> = formulas
        .iter()
        .enumerate()
        .flat_map(|(r, f)| [(0, r as u32, CellInput::Text(f[1..].to_string())), (1, r as u32, CellInput::formula(&f[1..]))])
        .collect();
    wb.set_cells("Tests", tests).unwrap();
    wb
}

fn compare(wb: &Workbook, formulas: &[String], file: &str) {
    let mut book = open_workbook_auto(file).unwrap();
    let range = book.worksheet_range("Tests").unwrap();
    let (mut same, mut differ) = (0, 0);
    for (r, f) in formulas.iter().enumerate() {
        let ours = wb.value("Tests", 1, r as u32);
        let theirs = range.get_value((r as u32, 1)).cloned().unwrap_or(Data::Empty);
        if agree(&ours, &theirs) {
            same += 1;
        } else {
            differ += 1;
            println!("{f:<60} potatosheet: {:<28} excel: {}", show(&ours), show_data(&theirs));
        }
    }
    println!("\n{same} agree, {differ} differ");
}

fn agree(ours: &Value, theirs: &Data) -> bool {
    let num = |x: f64, y: f64| x == y || (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1e-300);
    match (ours, theirs) {
        (Value::Number(x), Data::Float(y)) => num(*x, *y),
        (Value::Number(x), Data::Int(y)) => num(*x, *y as f64),
        (Value::Number(x), Data::DateTime(y)) => num(*x, y.as_f64()),
        (Value::Text(x), Data::String(y)) => x == y,
        (Value::Text(x), Data::Empty) | (Value::Empty, Data::String(x)) => x.is_empty(),
        (Value::Bool(x), Data::Bool(y)) => x == y,
        (Value::Error(_), Data::Error(_)) => show(ours) == show_data(theirs),
        (Value::Empty, Data::Empty) => true,
        _ => false,
    }
}

fn show(v: &Value) -> String {
    match v {
        Value::Text(s) => format!("{s:?}"),
        Value::Number(x) => format!("{x}"),
        other => other.display(),
    }
}

fn show_data(d: &Data) -> String {
    match d {
        Data::String(s) => format!("{s:?}"),
        Data::DateTime(x) => format!("{}", x.as_f64()),
        other => other.to_string(),
    }
}
