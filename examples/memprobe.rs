//! Heap use of big workbooks, counted by a wrapping allocator:
//!
//! ```text
//! cargo run --release --example memprobe 200000          # build a sheet: bytes per cell
//! cargo run --release --example memprobe 0 open:big.xlsx # open a file: live and peak heap
//! ```

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use potatosheet::model::{CellInput, Workbook};

struct Count;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static N: AtomicUsize = AtomicUsize::new(0);
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let v = LIVE.fetch_add(l.size(), Relaxed) + l.size();
        PEAK.fetch_max(v, Relaxed);
        N.fetch_add(1, Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        N.fetch_sub(1, Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static A: Count = Count;

fn mb(x: usize) -> f64 { x as f64 / 1e6 }

fn main() {
    let rows: u32 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(200_000);
    let mode = std::env::args().nth(2).unwrap_or_default();
    if let Some(path) = mode.strip_prefix("open:") {
        let t = std::time::Instant::now();
        let wb = potatosheet::io::load(std::path::Path::new(path), &potatosheet::model::ParseRules::default()).unwrap().workbook;
        println!("opened in {:.1} s: live {:.0} MB, peak {:.0} MB", t.elapsed().as_secs_f64(), mb(LIVE.load(Relaxed)), mb(PEAK.load(Relaxed)));
        drop(wb);
        return;
    }
    let mut cells = Vec::new();
    for r in 1..=rows {
        let n = r + 1;
        cells.push((0, r, CellInput::Number(f64::from(r))));
        cells.push((1, r, CellInput::Text(format!("Item {}", r % 997))));
        cells.push((2, r, CellInput::Number(f64::from(r % 113) * 1.5)));
        cells.push((3, r, CellInput::Number(f64::from(r % 17) + 1.0)));
        if mode != "const" {
            cells.push((4, r, CellInput::parse(&format!("=C{n}*D{n}"))));
            cells.push((5, r, CellInput::parse(&format!("=E{n}*$H$1"))));
            cells.push((6, r, CellInput::parse(&format!("=IF(F{n}>100,\"big\",\"small\")"))));
        }
    }
    let base = LIVE.load(Relaxed);
    let nb = N.load(Relaxed);
    println!("inputs alone: {:.0} MB in {} allocations", mb(base), nb);
    let mut wb = Workbook::new();
    PEAK.store(LIVE.load(Relaxed), Relaxed);
    wb.set_cells("Sheet1", cells).unwrap();
    let after = LIVE.load(Relaxed);
    println!("workbook live: {:.0} MB ({:.0} bytes/cell), {} allocations; peak during fill {:.0} MB",
        mb(after), after as f64 / (rows as f64 * if mode == "const" {4.0} else {7.0}), N.load(Relaxed), mb(PEAK.load(Relaxed)));
    drop(wb);
}
