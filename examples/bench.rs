//! Timings for big workbooks: `cargo run --release --example bench [rows]`.
//!
//! Builds a sheet of `rows` rows (an id, a text label, two numbers and three
//! formulas per row, plus column totals), then times filling it, editing one
//! input that many formulas depend on, saving it as xlsx, and opening it.
//! Then two more sheets (mostly text, and fully styled) are saved and opened
//! twice each: the first run is cold, the second warm (files cached, heap
//! reused).

use std::time::Instant;

use potatosheet::io::{load, save, ExportMode};
use potatosheet::model::{CellFormat, CellInput, FmtKey, ParseRules, Workbook};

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
    drop((back, wb));

    // Text-heavy: many different strings, some long, some needing escapes.
    let mut wb = Workbook::new();
    let mut cells = Vec::with_capacity(rows as usize * 5);
    for r in 0..rows {
        cells.push((0, r, CellInput::Text(format!("Customer {} <{}> & co", r, r % 5003))));
        cells.push((1, r, CellInput::Text(format!("Line {} of a longer description that repeats {}", r, r % 101))));
        cells.push((2, r, CellInput::Text(format!("SKU-{:07}", r.wrapping_mul(2654435761) % 10_000_000))));
        cells.push((3, r, CellInput::Text(["north", "south", "east", "west"][(r % 4) as usize].to_string())));
        cells.push((4, r, CellInput::Number(f64::from(r) / 7.0)));
    }
    wb.set_cells("Sheet1", cells).unwrap();
    io_case("text-heavy", &wb, &dir);
    drop(wb);

    // Styled: every cell has one of a few formats.
    let mut wb = Workbook::new();
    let styles = [
        wb.intern_style(CellFormat { bold: true, ..CellFormat::default() }),
        wb.intern_style(CellFormat { num_fmt: Some("#,##0.00".into()), ..CellFormat::default() }),
        wb.intern_style(CellFormat { italic: true, fill: Some([255, 240, 200]), ..CellFormat::default() }),
    ];
    let mut cells = Vec::with_capacity(rows as usize * 4);
    let mut formats = Vec::with_capacity(rows as usize * 4);
    for r in 0..rows {
        for c in 0..4u32 {
            cells.push((c, r, CellInput::Number(f64::from(r * 4 + c))));
            formats.push((FmtKey::Cell(c, r), styles[((r + c) % 3) as usize]));
        }
    }
    wb.set_cells("Sheet1", cells).unwrap();
    wb.set_formats("Sheet1", &formats).unwrap();
    io_case("styled", &wb, &dir);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Saves and opens `wb` twice: cold, then warm.
fn io_case(name: &str, wb: &Workbook, dir: &std::path::Path) {
    let path = dir.join(format!("{name}.xlsx"));
    for run in ["cold", "warm"] {
        let t = Instant::now();
        save(wb, "Sheet1", &path, ExportMode::Raw).unwrap();
        let save_ms = t.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        let back = load(&path, &ParseRules::default()).unwrap().workbook;
        let open_ms = t.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(back.value("Sheet1", 0, 3), wb.value("Sheet1", 0, 3));
        println!("{name:<11} {run}: save {save_ms:>5.0} ms ({:.1} MB), open {open_ms:>5.0} ms", std::fs::metadata(&path).unwrap().len() as f64 / 1e6);
    }
}
