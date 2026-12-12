//! Timings for big workbooks: `cargo run --release --example bench [rows]`.
//!
//! Builds a sheet of `rows` rows (an id, a text label, two numbers and three
//! formulas per row, plus column totals), then times filling it, editing one
//! input that many formulas depend on, saving it as xlsx, and opening it.

use std::time::Instant;

use potatosheet::io::{load, save, ExportMode};
use potatosheet::model::{CellInput, ParseRules, Workbook};

fn main() {
    let rows: u32 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(100_000);
    let mut wb = Workbook::new();
    let t = Instant::now();
    let mut cells = Vec::with_capacity(rows as usize * 7);
    cells.push((7, 0, CellInput::Number(1.07)));
    for r in 1..=rows {
        let n = r + 1;
        cells.push((0, r, CellInput::Number(f64::from(r))));
        cells.push((1, r, CellInput::Text(format!("Item {}", r % 997))));
        cells.push((2, r, CellInput::Number(f64::from(r % 113) * 1.5)));
        cells.push((3, r, CellInput::Number(f64::from(r % 17) + 1.0)));
        cells.push((4, r, CellInput::parse(&format!("=C{n}*D{n}"))));
        cells.push((5, r, CellInput::parse(&format!("=E{n}*$H$1"))));
        cells.push((6, r, CellInput::parse(&format!("=IF(F{n}>100,\"big\",\"small\")"))));
    }
    let last = rows + 1;
    cells.push((8, 0, CellInput::parse(&format!("=SUM(F2:F{last})"))));
    cells.push((9, 0, CellInput::parse(&format!("=COUNTIF(G2:G{last},\"big\")"))));
    cells.push((10, 0, CellInput::parse(&format!("=SUMIFS(E2:E{last},B2:B{last},\"Item 5\")"))));
    cells.push((11, 0, CellInput::parse(&format!("=VLOOKUP({},A2:F{last},6,FALSE)", rows / 2))));
    wb.set_cells("Sheet1", cells).unwrap();
    println!("fill + calculate {:>8} rows: {:>8.0} ms", rows, t.elapsed().as_secs_f64() * 1000.0);

    let t = Instant::now();
    wb.set_cell("Sheet1", 7, 0, CellInput::Number(1.1)).unwrap();
    println!("edit H1 ({} dependents):  {:>8.0} ms", rows * 2, t.elapsed().as_secs_f64() * 1000.0);

    let t = Instant::now();
    wb.set_cell("Sheet1", 2, 5, CellInput::Number(99.0)).unwrap();
    println!("edit one input cell:        {:>8.1} ms", t.elapsed().as_secs_f64() * 1000.0);

    if let Some(path) = std::env::var_os("BENCH_SAVE") {
        save(&wb, "Sheet1", std::path::Path::new(&path), ExportMode::Raw).unwrap();
        return;
    }
    if std::env::var_os("BENCH_EDITS").is_some() {
        let t = Instant::now();
        for k in 0..200 {
            wb.set_cell("Sheet1", 2, 5 + k, CellInput::Number(f64::from(k))).unwrap();
        }
        println!("200 single edits:           {:>8.0} ms", t.elapsed().as_secs_f64() * 1000.0);
        return;
    }

    let dir = std::env::temp_dir().join(format!("potatosheet-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("bench.xlsx");
    let t = Instant::now();
    save(&wb, "Sheet1", &path, ExportMode::Raw).unwrap();
    let size = std::fs::metadata(&path).unwrap().len();
    println!("save xlsx ({:.1} MB):        {:>8.0} ms", size as f64 / 1e6, t.elapsed().as_secs_f64() * 1000.0);

    let t = Instant::now();
    let back = load(&path, &ParseRules::default()).unwrap().workbook;
    println!("open xlsx:                  {:>8.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    assert_eq!(back.value("Sheet1", 8, 0), wb.value("Sheet1", 8, 0));
    let _ = std::fs::remove_dir_all(&dir);
}
