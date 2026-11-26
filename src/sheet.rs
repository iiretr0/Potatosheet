use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use crate::formula::eval::{eval_formula, CellProvider, Value};
use crate::formula::lexer::CellCoordToken;

#[derive(Debug, Clone, PartialEq)]
pub enum CellInput {
    Empty,
    Number(f64),
    String(String),
    Boolean(bool),
    Formula(String),
}

#[derive(Debug, Clone)]
pub struct Sheet {
    pub name: String,
    cells: HashMap<(u32, u32), CellInput>,
}

impl Sheet {
    pub fn new(name: impl Into<String>) -> Self {
        Sheet {
            name: name.into(),
            cells: HashMap::new(),
        }
    }

    pub fn set_input(&mut self, col: u32, row: u32, input: CellInput) {
        self.cells.insert((col, row), input);
    }

    pub fn set_raw_text(&mut self, col: u32, row: u32, raw: &str) {
        let trimmed = raw.trim();
        let input = if let Some(formula) = trimmed.strip_prefix('=') {
            CellInput::Formula(formula.trim().to_string())
        } else if trimmed.is_empty() {
            CellInput::Empty
        } else if trimmed.eq_ignore_ascii_case("true") {
            CellInput::Boolean(true)
        } else if trimmed.eq_ignore_ascii_case("false") {
            CellInput::Boolean(false)
        } else if let Ok(num) = trimmed.parse::<f64>() {
            CellInput::Number(num)
        } else {
            CellInput::String(raw.to_string())
        };
        self.set_input(col, row, input);
    }

    pub fn get_input(&self, col: u32, row: u32) -> &CellInput {
        self.cells.get(&(col, row)).unwrap_or(&CellInput::Empty)
    }

    pub fn clear_cell(&mut self, col: u32, row: u32) -> Option<CellInput> {
        self.cells.remove(&(col, row))
    }

    pub fn iter_cells(&self) -> impl Iterator<Item = (&(u32, u32), &CellInput)> {
        self.cells.iter()
    }
}

#[derive(Debug, Default, Clone)]
pub struct Workbook {
    sheets: HashMap<String, Sheet>,
    active_sheet: String,
    eval_cache: RefCell<HashMap<(String, u32, u32), Result<Value, String>>>,
}

impl Workbook {
    pub fn sheet_names(&self) -> Vec<String> {
    let mut names: Vec<String> = self.sheets.keys().cloned().collect();
    names.sort();
    names
}
    pub fn get_sheet(&self, name: &str) -> Option<&Sheet> {
        self.sheets.get(name)
    }

    pub fn new() -> Self {
        let mut sheets = HashMap::new();
        sheets.insert("Sheet1".to_string(), Sheet::new("Sheet1"));
        Workbook {
            sheets,
            active_sheet: "Sheet1".to_string(),
            eval_cache: RefCell::new(HashMap::new()),
        }
    }

    pub fn get_or_create_sheet(&mut self, name: &str) -> &mut Sheet {
        self.invalidate_cache();
        self.sheets
            .entry(name.to_string())
            .or_insert_with(|| Sheet::new(name))
    }

    pub fn invalidate_cache(&self) {
        self.eval_cache.borrow_mut().clear();
    }

    pub fn set_active_sheet(&mut self, name: &str) -> Result<(), String> {
        if self.sheets.contains_key(name) {
            self.active_sheet = name.to_string();
            Ok(())
        } else {
            Err(format!("Sheet '{}' does not exist", name))
        }
    }

    pub fn evaluate_cell(&self, sheet: Option<&str>, col: u32, row: u32) -> Result<Value, String> {
        let sheet_name = sheet.unwrap_or(&self.active_sheet);
        let coord = (sheet_name.to_string(), col, row);

        if let Some(cached) = self.eval_cache.borrow().get(&coord) {
            return cached.clone();
        }

        let target_sheet = self
            .sheets
            .get(sheet_name)
            .ok_or_else(|| format!("Unknown sheet: {}", sheet_name))?;

        let result = match target_sheet.get_input(col, row) {
            CellInput::Empty => Ok(Value::Empty),
            CellInput::Number(n) => Ok(Value::Number(*n)),
            CellInput::String(s) => Ok(Value::String(s.clone())),
            CellInput::Boolean(b) => Ok(Value::Boolean(*b)),
            CellInput::Formula(expr_str) => {
                let mut initial_stack = HashSet::new();
                initial_stack.insert(coord.clone());

                let evaluator = WorkbookCellProvider {
                    workbook: self,
                    current_sheet: sheet_name,
                    active_evaluation_stack: RefCell::new(initial_stack),
                };
                eval_formula(expr_str, &evaluator)
            }
        };

        self.eval_cache.borrow_mut().insert(coord, result.clone());
        result
    }

    pub fn evaluate_cell_a1(&self, sheet: Option<&str>, a1: &str) -> Result<Value, String> {
        let coord = CellCoordToken::from_a1(a1)
            .map_err(|_| format!("Invalid cell reference: {}", a1))?;
        self.evaluate_cell(sheet.or(coord.sheet_name.as_deref()), coord.col, coord.row)
    }

    pub fn format_value(val: &Value) -> String {
        match val {
            Value::Number(n) => {
                if n.is_finite() && n.fract() == 0.0 && n.abs() < 1e15 {
                    format!("{}", *n as i64)
                } else {
                    format!("{}", n)
                }
            }
            Value::String(s) => s.clone(),
            Value::Boolean(b) => {
                if *b {
                    "TRUE".to_string()
                } else {
                    "FALSE".to_string()
                }
            }
            Value::Empty => String::new(),
            Value::Error(e) => e.clone(),
        }
    }
}

struct WorkbookCellProvider<'a> {
    workbook: &'a Workbook,
    current_sheet: &'a str,
    active_evaluation_stack: RefCell<HashSet<(String, u32, u32)>>,
}

impl<'a> CellProvider for WorkbookCellProvider<'a> {
    fn get_cell(&self, sheet: Option<&str>, col: u32, row: u32) -> Result<Value, String> {
        let sheet_name = sheet.unwrap_or(self.current_sheet);
        let target_sheet = self
            .workbook
            .sheets
            .get(sheet_name)
            .ok_or_else(|| format!("Unknown sheet: {}", sheet_name))?;

        let coord = (sheet_name.to_string(), col, row);
        if let Some(cached) = self.workbook.eval_cache.borrow().get(&coord) {
            return cached.clone();
        }

        {
            let mut stack = self.active_evaluation_stack.borrow_mut();
            if !stack.insert(coord.clone()) {
                return Err("Circular reference detected".to_string());
            }
        }

        let result = match target_sheet.get_input(col, row) {
            CellInput::Empty => Ok(Value::Empty),
            CellInput::Number(n) => Ok(Value::Number(*n)),
            CellInput::String(s) => Ok(Value::String(s.clone())),
            CellInput::Boolean(b) => Ok(Value::Boolean(*b)),
            CellInput::Formula(expr_str) => {
                let nested_evaluator = WorkbookCellProvider {
                    workbook: self.workbook,
                    current_sheet: sheet_name,
                    active_evaluation_stack: RefCell::new(
                        self.active_evaluation_stack.borrow().clone(),
                    ),
                };
                eval_formula(expr_str, &nested_evaluator)
            }
        };

        self.active_evaluation_stack.borrow_mut().remove(&coord);
        self.workbook
            .eval_cache
            .borrow_mut()
            .insert(coord, result.clone());
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_set_raw_text() {
        let mut sheet = Sheet::new("Test");
        sheet.set_raw_text(0, 0, "42");
        assert_eq!(sheet.get_input(0, 0), &CellInput::Number(42.0));

        sheet.set_raw_text(0, 1, "true");
        assert_eq!(sheet.get_input(0, 1), &CellInput::Boolean(true));

        sheet.set_raw_text(0, 2, "hello");
        assert_eq!(sheet.get_input(0, 2), &CellInput::String("hello".to_string()));

        sheet.set_raw_text(0, 3, "=A1 + B1");
        assert_eq!(sheet.get_input(0, 3), &CellInput::Formula("A1 + B1".to_string()));
    }

    #[test]
    fn test_evaluate_simple_formula() {
        let mut workbook = Workbook::new();
        let sheet = workbook.get_or_create_sheet("Sheet1");
        sheet.set_raw_text(0, 0, "10");
        sheet.set_raw_text(1, 0, "20");
        sheet.set_raw_text(2, 0, "=A1 + B1");
        let result = workbook.evaluate_cell(None, 2, 0);
        assert_eq!(result, Ok(Value::Number(30.0)));
    }

    #[test]
    fn test_evaluate_range() {
        let mut workbook = Workbook::new();
        let sheet = workbook.get_or_create_sheet("Sheet1");
        sheet.set_raw_text(0, 0, "10");
        sheet.set_raw_text(0, 1, "20");
        sheet.set_raw_text(0, 2, "30");
        sheet.set_raw_text(1, 0, "=SUM(A1:A3)");
        let result = workbook.evaluate_cell(None, 1, 0);
        assert_eq!(result, Ok(Value::Number(60.0)));
    }

    #[test]
    fn test_cross_sheet_reference() {
        let mut workbook = Workbook::new();
        workbook.get_or_create_sheet("Sheet1").set_raw_text(0, 0, "5");
        workbook.get_or_create_sheet("Sheet2").set_raw_text(0, 0, "=Sheet1!A1 * 2");
        let result = workbook.evaluate_cell(Some("Sheet2"), 0, 0);
        assert_eq!(result, Ok(Value::Number(10.0)));
    }

    #[test]
    fn test_circular_reference() {
        let mut workbook = Workbook::new();
        let sheet = workbook.get_or_create_sheet("Sheet1");
        sheet.set_raw_text(0, 0, "=B1 + 1");
        sheet.set_raw_text(1, 0, "=A1 + 1");
        let result = workbook.evaluate_cell(None, 0, 0);
        assert!(result.is_err());
    }

    #[test]
    fn test_clear_cell() {
        let mut sheet = Sheet::new("Test");
        sheet.set_raw_text(0, 0, "42");
        assert_eq!(sheet.get_input(0, 0), &CellInput::Number(42.0));
        let cleared = sheet.clear_cell(0, 0);
        assert_eq!(cleared, Some(CellInput::Number(42.0)));
        assert_eq!(sheet.get_input(0, 0), &CellInput::Empty);
    }

    #[test]
    fn test_evaluate_cell_a1() {
        let mut workbook = Workbook::new();
        let sheet = workbook.get_or_create_sheet("Sheet1");
        sheet.set_raw_text(0, 0, "10");
        sheet.set_raw_text(1, 0, "20");
        sheet.set_raw_text(2, 0, "=A1 + B1");
        let result = workbook.evaluate_cell_a1(None, "C1");
        assert_eq!(result, Ok(Value::Number(30.0)));
    }

    #[test]
    fn test_format_value() {
        assert_eq!(Workbook::format_value(&Value::Number(42.0)), "42");
        assert_eq!(Workbook::format_value(&Value::Number(42.5)), "42.5");
        assert_eq!(Workbook::format_value(&Value::String("hello".to_string())), "hello");
        assert_eq!(Workbook::format_value(&Value::Boolean(true)), "TRUE");
        assert_eq!(Workbook::format_value(&Value::Boolean(false)), "FALSE");
        assert_eq!(Workbook::format_value(&Value::Empty), "");
        assert_eq!(Workbook::format_value(&Value::Error("#DIV/0!".to_string())), "#DIV/0!");
    }

    #[test]
    fn test_eval_cache_and_invalidation() {
        let mut workbook = Workbook::new();
        {
            let sheet = workbook.get_or_create_sheet("Sheet1");
            sheet.set_raw_text(0, 0, "10");
            sheet.set_raw_text(1, 0, "20");
            sheet.set_raw_text(2, 0, "=A1 + B1");
        }

        assert!(workbook.eval_cache.borrow().is_empty());
        assert_eq!(workbook.evaluate_cell(None, 2, 0), Ok(Value::Number(30.0)));
        assert!(workbook.eval_cache.borrow().contains_key(&("Sheet1".to_string(), 2, 0)));

        // Updating an upstream cell via get_or_create_sheet invalidates the cache
        workbook.get_or_create_sheet("Sheet1").set_raw_text(0, 0, "50");
        assert!(workbook.eval_cache.borrow().is_empty());
        assert_eq!(workbook.evaluate_cell(None, 2, 0), Ok(Value::Number(70.0)));
    }
}