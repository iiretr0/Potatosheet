//! Scripts: automate a workbook with small programs in Rhai, a simple
//! language with Rust-like syntax. Unlike VBA macros, a script can only
//! read and change the workbook it runs on: it has no access to files, the
//! network or other programs, and it is stopped if it runs too long.
//!
//! ```text
//! // Mark every order over 1000 as "big" and total them.
//! let total = 0.0;
//! for row in 2..=last_row() {
//!     let amount = cell_at(row, 3);
//!     if amount > 1000 {
//!         set_at(row, 4, "big");
//!         total += amount;
//!     }
//! }
//! set("F1", total);
//! print(`Big orders: ${total}`);
//! ```
//!
//! Cells are named as in formulas (`B2`, `Sheet2!B2`, `'My sheet'!A1:C9`);
//! `cell_at(row, col)` counts from 1. Text starting with `=` is a formula.
//! Writes are batched: the workbook recalculates once before the next read
//! and at the end, so loops over many cells stay fast.

use std::cell::RefCell;
use std::rc::Rc;

use rhai::{Array, Dynamic, Engine, EvalAltResult, INT};

use crate::formula::ast::Bounds;
use crate::formula::value::Value;
use crate::model::address::{cell_name, MAX_COL, MAX_ROW};
use crate::model::chart::parse_area;
use crate::model::{CellInput, Workbook};

/// Longest a script may run, in Rhai operations (a few seconds).
const MAX_OPERATIONS: u64 = 300_000_000;

/// What a script printed, and whether it changed the workbook.
#[derive(Debug, Default)]
pub struct ScriptRun {
    pub printed: Vec<String>,
    pub changed: bool,
}

struct State {
    wb: Workbook,
    sheet: String,
    /// Writes not yet applied, by sheet, in order.
    pending: Vec<(String, u32, u32, CellInput)>,
    printed: Vec<String>,
    changed: bool,
}

type Shared = Rc<RefCell<State>>;
type Res<T> = Result<T, Box<EvalAltResult>>;

fn err<T>(msg: impl Into<String>) -> Res<T> {
    Err(msg.into().into())
}

impl State {
    /// Apply buffered writes (one recalculation per sheet).
    fn flush(&mut self) -> Res<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let pending = std::mem::take(&mut self.pending);
        let mut sheets: Vec<String> = Vec::new();
        for (s, ..) in &pending {
            if !sheets.contains(s) {
                sheets.push(s.clone());
            }
        }
        for s in sheets {
            let cells: Vec<(u32, u32, CellInput)> = pending.iter().filter(|p| p.0 == s).map(|(_, c, r, i)| (*c, *r, i.clone())).collect();
            self.wb.set_cells(&s, cells).map_err(|e| -> Box<EvalAltResult> { e.into() })?;
        }
        self.changed = true;
        Ok(())
    }

    /// `B2`, `Sheet2!A1:C3` → (sheet, area).
    fn reference(&self, text: &str) -> Res<(String, Bounds)> {
        let (sheet, area) = match text.rsplit_once('!') {
            Some((s, a)) => (s.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).map_or(s.to_string(), |s| s.replace("''", "'")), a),
            None => (self.sheet.clone(), text),
        };
        if !self.wb.has_sheet(&sheet) {
            return err(format!("There is no sheet named '{}'", sheet));
        }
        match parse_area(area.trim()) {
            Some(b) => Ok((sheet, b)),
            None => err(format!("'{}' is not a cell or range (such as B2 or A1:C9)", text)),
        }
    }

    fn write(&mut self, sheet: String, col: u32, row: u32, input: CellInput) {
        self.pending.push((sheet, col, row, input));
        // Keep memory bounded for huge loops.
        if self.pending.len() >= 100_000 {
            let _ = self.flush();
        }
    }
}

fn to_dynamic(v: Value) -> Dynamic {
    match v {
        Value::Empty => Dynamic::UNIT,
        Value::Number(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => Dynamic::from(n as INT),
        Value::Number(n) => Dynamic::from(n),
        Value::Text(s) => Dynamic::from(s),
        Value::Bool(b) => Dynamic::from(b),
        Value::Error(e) => Dynamic::from(e.code().to_string()),
    }
}

fn to_input(v: &Dynamic) -> Res<CellInput> {
    if v.is_unit() {
        Ok(CellInput::Empty)
    } else if let Ok(i) = v.as_int() {
        Ok(CellInput::Number(i as f64))
    } else if let Ok(f) = v.as_float() {
        Ok(CellInput::Number(f))
    } else if let Ok(b) = v.as_bool() {
        Ok(CellInput::Bool(b))
    } else if v.is_string() {
        let s = v.clone().into_string().unwrap_or_default();
        Ok(if s.starts_with('=') { CellInput::parse(&s) } else if s.is_empty() { CellInput::Empty } else { CellInput::Text(s) })
    } else {
        err(format!("A cell cannot hold a {}", v.type_name()))
    }
}

fn row_col(row: INT, col: INT) -> Res<(u32, u32)> {
    if row < 1 || col < 1 || row > INT::from(MAX_ROW) + 1 || col > INT::from(MAX_COL) + 1 {
        return err(format!("Row {} column {} is outside the sheet (both count from 1)", row, col));
    }
    Ok(((col - 1) as u32, (row - 1) as u32))
}

fn register(engine: &mut Engine, state: &Shared) {
    let s = state.clone();
    engine.register_fn("cell", move |r: &str| -> Res<Dynamic> {
        let mut st = s.borrow_mut();
        st.flush()?;
        let (sheet, b) = st.reference(r)?;
        Ok(to_dynamic(st.wb.value(&sheet, b.c0, b.r0)))
    });
    let s = state.clone();
    engine.register_fn("cell_at", move |row: INT, col: INT| -> Res<Dynamic> {
        let (c, r) = row_col(row, col)?;
        let mut st = s.borrow_mut();
        st.flush()?;
        let sheet = st.sheet.clone();
        Ok(to_dynamic(st.wb.value(&sheet, c, r)))
    });
    let s = state.clone();
    engine.register_fn("formula", move |r: &str| -> Res<String> {
        let mut st = s.borrow_mut();
        st.flush()?;
        let (sheet, b) = st.reference(r)?;
        Ok(st.wb.input(&sheet, b.c0, b.r0).source_text())
    });
    let s = state.clone();
    engine.register_fn("set", move |r: &str, v: Dynamic| -> Res<()> {
        let input = to_input(&v)?;
        let mut st = s.borrow_mut();
        let (sheet, b) = st.reference(r)?;
        for row in b.r0..=b.r1 {
            for col in b.c0..=b.c1 {
                st.write(sheet.clone(), col, row, input.clone());
            }
        }
        Ok(())
    });
    let s = state.clone();
    engine.register_fn("set_at", move |row: INT, col: INT, v: Dynamic| -> Res<()> {
        let (c, r) = row_col(row, col)?;
        let input = to_input(&v)?;
        let mut st = s.borrow_mut();
        let sheet = st.sheet.clone();
        st.write(sheet, c, r, input);
        Ok(())
    });
    let s = state.clone();
    engine.register_fn("clear", move |r: &str| -> Res<()> {
        let mut st = s.borrow_mut();
        let (sheet, b) = st.reference(r)?;
        for row in b.r0..=b.r1 {
            for col in b.c0..=b.c1 {
                st.write(sheet.clone(), col, row, CellInput::Empty);
            }
        }
        Ok(())
    });
    let s = state.clone();
    engine.register_fn("range", move |r: &str| -> Res<Array> {
        let mut st = s.borrow_mut();
        st.flush()?;
        let (sheet, b) = st.reference(r)?;
        if b.area() > 5_000_000 {
            return err("That range is too big to read at once: read it in parts");
        }
        Ok((b.r0..=b.r1)
            .map(|row| Dynamic::from((b.c0..=b.c1).map(|col| to_dynamic(st.wb.value(&sheet, col, row))).collect::<Array>()))
            .collect())
    });
    let s = state.clone();
    engine.register_fn("set_range", move |r: &str, rows: Array| -> Res<()> {
        let mut st = s.borrow_mut();
        let (sheet, b) = st.reference(r)?;
        for (dr, row) in rows.iter().enumerate() {
            let cells: Array = if row.is_array() { row.clone().into_array().unwrap_or_default() } else { vec![row.clone()] };
            for (dc, v) in cells.iter().enumerate() {
                let input = to_input(v)?;
                st.write(sheet.clone(), b.c0 + dc as u32, b.r0 + dr as u32, input);
            }
        }
        Ok(())
    });
    let s = state.clone();
    engine.register_fn("last_row", move || -> Res<INT> {
        let mut st = s.borrow_mut();
        st.flush()?;
        Ok(st.wb.used_extent(&st.sheet).map_or(0, |(_, r)| INT::from(r) + 1))
    });
    let s = state.clone();
    engine.register_fn("last_col", move || -> Res<INT> {
        let mut st = s.borrow_mut();
        st.flush()?;
        Ok(st.wb.used_extent(&st.sheet).map_or(0, |(c, _)| INT::from(c) + 1))
    });
    engine.register_fn("address", |row: INT, col: INT| -> Res<String> {
        let (c, r) = row_col(row, col)?;
        Ok(cell_name(c, r))
    });
    let s = state.clone();
    engine.register_fn("sheet", move || s.borrow().sheet.clone());
    let s = state.clone();
    engine.register_fn("sheets", move || -> Array { s.borrow().wb.sheet_names().into_iter().map(Dynamic::from).collect() });
    let s = state.clone();
    engine.register_fn("use_sheet", move |name: &str| -> Res<()> {
        let mut st = s.borrow_mut();
        match st.wb.sheet_names().into_iter().find(|n| n.eq_ignore_ascii_case(name)) {
            Some(n) => {
                st.sheet = n;
                Ok(())
            }
            None => err(format!("There is no sheet named '{}'", name)),
        }
    });
    let s = state.clone();
    engine.register_fn("add_sheet", move |name: &str| -> Res<()> {
        let mut st = s.borrow_mut();
        st.flush()?;
        st.wb.add_sheet(name).map_err(|e| -> Box<EvalAltResult> { e.into() })?;
        st.changed = true;
        Ok(())
    });
    let s = state.clone();
    engine.register_fn("rename_sheet", move |old: &str, new: &str| -> Res<()> {
        let mut st = s.borrow_mut();
        st.flush()?;
        st.wb.rename_sheet(old, new).map_err(|e| -> Box<EvalAltResult> { e.into() })?;
        if st.sheet.eq_ignore_ascii_case(old) {
            st.sheet = new.to_string();
        }
        st.changed = true;
        Ok(())
    });
}

/// Run `source` on `wb`, starting on sheet `sheet`. On an error the
/// workbook may be partly changed: run on a copy to be able to drop it.
pub fn run(wb: &mut Workbook, sheet: &str, source: &str) -> Result<ScriptRun, String> {
    let state: Shared = Rc::new(RefCell::new(State {
        wb: std::mem::take(wb),
        sheet: sheet.to_string(),
        pending: Vec::new(),
        printed: Vec::new(),
        changed: false,
    }));
    let mut engine = Engine::new();
    engine.set_max_operations(MAX_OPERATIONS);
    engine.set_max_string_size(16 << 20);
    engine.set_max_array_size(5_000_000);
    engine.set_max_map_size(1_000_000);
    engine.set_max_call_levels(64);
    let s = state.clone();
    engine.on_print(move |text| s.borrow_mut().printed.push(text.to_string()));
    let s = state.clone();
    engine.on_debug(move |text, _, pos| s.borrow_mut().printed.push(format!("{} {}", pos, text)));
    register(&mut engine, &state);
    let result = engine.run(source).map_err(|e| {
        let text = e.to_string();
        if text.contains("Too many operations") {
            "The script ran too long and was stopped (is there a loop that never ends?)".to_string()
        } else {
            text
        }
    });
    let flushed = state.borrow_mut().flush().map_err(|e| e.to_string());
    drop(engine);
    let state = Rc::try_unwrap(state).map_err(|_| "The script is still running").map(RefCell::into_inner);
    let state = match state {
        Ok(s) => s,
        Err(e) => return Err(e.to_string()),
    };
    *wb = state.wb;
    result?;
    flushed?;
    Ok(ScriptRun { printed: state.printed, changed: state.changed })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn orders() -> Workbook {
        let mut wb = Workbook::new();
        let rows = [["Order", "Customer", "Amount"], ["1", "Ann", "500"], ["2", "Bo", "1500"], ["3", "Cy", "2500"]];
        for (r, row) in rows.iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                wb.set_cell("Sheet1", c as u32, r as u32, CellInput::parse(v)).unwrap();
            }
        }
        wb
    }

    #[test]
    fn reads_writes_and_prints() {
        let mut wb = orders();
        let script = r#"
            let total = 0;
            for row in 2..=last_row() {
                let amount = cell_at(row, 3);
                if amount > 1000 {
                    set_at(row, 4, "big");
                    total += amount;
                }
            }
            set("F1", total);
            set("F2", "=SUM(C2:C4)");
            print(`Big orders: ${total}, all: ${cell("F2")}`);
            set("G1:G2", 7.5);
            set_range("A6", [[1, "x", true], [()]]);
        "#;
        let run = run(&mut wb, "Sheet1", script).unwrap();
        assert!(run.changed);
        assert_eq!(run.printed, vec!["Big orders: 4000, all: 4500"]);
        assert_eq!(wb.value("Sheet1", 3, 2), Value::Text("big".into()));
        assert_eq!(wb.value("Sheet1", 3, 1), Value::Empty);
        assert_eq!(wb.value("Sheet1", 5, 0), Value::Number(4000.0));
        assert_eq!(wb.input("Sheet1", 5, 1).source_text(), "=SUM(C2:C4)");
        assert_eq!(wb.value("Sheet1", 6, 1), Value::Number(7.5));
        assert_eq!(wb.value("Sheet1", 2, 5), Value::Bool(true));
    }

    #[test]
    fn sheets_and_errors() {
        let mut wb = orders();
        let out = run(&mut wb, "Sheet1", r#"add_sheet("Report"); use_sheet("Report"); set("A1", sheets().len()); rename_sheet("Sheet1", "Data"); print(cell("Data!C4"));"#).unwrap();
        assert_eq!(out.printed, vec!["2500"]);
        assert_eq!(wb.value("Report", 0, 0), Value::Number(2.0));
        assert!(wb.has_sheet("Data"));

        let e = run(&mut wb, "Data", r#"set("Nowhere!A1", 1);"#).unwrap_err();
        assert!(e.contains("no sheet named 'Nowhere'"), "{}", e);
        let e = run(&mut wb, "Data", "let x = ;").unwrap_err();
        assert!(e.contains("line 1"), "{}", e);
        let e = run(&mut wb, "Data", "loop { }").unwrap_err();
        assert!(e.contains("ran too long"), "{}", e);
        assert!(wb.has_sheet("Data"), "the workbook comes back after an error");
        // The example in the desktop app's script window runs.
        let example = include_str!("bin/gui/script_dialog.rs");
        let example = &example[example.find("r#\"").unwrap() + 3..example.find("\"#;").unwrap()];
        let mut wb = orders();
        assert_eq!(run(&mut wb, "Sheet1", example).unwrap().printed, vec!["Column A adds up to 6.0"]);
        // No way out of the sandbox.
        assert!(run(&mut wb, "Data", r#"import "std/fs" as fs;"#).is_err());
    }
}
