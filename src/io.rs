use std::fs;
use std::path::Path;

use calamine::{open_workbook_auto, Data, Reader};

use crate::sheet::{CellInput, Workbook};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ExportMode {
    Evaluated,
    Raw,
}

pub fn format_cell_input(input: &CellInput) -> String {
    match input {
        CellInput::Empty => String::new(),
        CellInput::Number(n) => {
            if n.is_finite() && n.fract() == 0.0 && n.abs() < 1e15 {
                format!("{}", *n as i64)
            } else {
                format!("{}", n)
            }
        }
        CellInput::String(s) => s.clone(),
        CellInput::Boolean(b) => {
            if *b {
                "TRUE".to_string()
            } else {
                "FALSE".to_string()
            }
        }
        CellInput::Formula(expr) => format!("={}", expr),
    }
}

pub fn parse_csv_rows(input: &str) -> Result<Vec<Vec<String>>, String> {
    let mut rows = Vec::new();
    let mut current_row = Vec::new();
    let mut current_field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                if in_quotes {
                    if chars.peek() == Some(&'"') {
                        current_field.push('"');
                        chars.next();
                    } else {
                        in_quotes = false;
                    }
                } else {
                    in_quotes = true;
                }
            }
            ',' => {
                if in_quotes {
                    current_field.push(ch);
                } else {
                    current_row.push(current_field);
                    current_field = String::new();
                }
            }
            '\n' => {
                if in_quotes {
                    current_field.push(ch);
                } else {
                    current_row.push(current_field);
                    current_field = String::new();
                    rows.push(current_row);
                    current_row = Vec::new();
                }
            }
            '\r' => {
                if in_quotes {
                    current_field.push(ch);
                } else {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    current_row.push(current_field);
                    current_field = String::new();
                    rows.push(current_row);
                    current_row = Vec::new();
                }
            }
            _ => {
                current_field.push(ch);
            }
        }
    }

    if in_quotes {
        return Err("Unterminated quote".to_string());
    }

    if !current_field.is_empty() || !current_row.is_empty() {
        current_row.push(current_field);
        rows.push(current_row);
    }

    Ok(rows)
}

fn escape_csv_field(field: &str) -> String {
    if field.is_empty() {
        return String::new();
    }

    let needs_escaping = field
        .chars()
        .any(|c| c == ',' || c == '"' || c == '\n' || c == '\r');

    if needs_escaping {
        let escaped = field.replace('"', "\"\"");
        format!("\"{}\"", escaped)
    } else {
        field.to_string()
    }
}

pub fn export_sheet_csv(
    workbook: &Workbook,
    sheet_name: &str,
    mode: ExportMode,
) -> Result<String, String> {
    let sheet = workbook
        .get_sheet(sheet_name)
        .ok_or_else(|| format!("Sheet '{}' not found", sheet_name))?;

    let mut max_col = 0;
    let mut max_row = 0;
    let mut has_data = false;

    for (coord, _) in sheet.iter_cells() {
        max_col = max_col.max(coord.0);
        max_row = max_row.max(coord.1);
        has_data = true;
    }

    if !has_data {
        return Ok(String::new());
    }

    let mut result = String::new();
    for row in 0..=max_row {
        for col in 0..=max_col {
            let cell_value = if mode == ExportMode::Evaluated {
                match workbook.evaluate_cell(Some(sheet_name), col, row) {
                    Ok(val) => Workbook::format_value(&val),
                    Err(e) => e,
                }
            } else {
                let input = sheet.get_input(col, row);
                format_cell_input(input)
            };

            result.push_str(&escape_csv_field(&cell_value));
            if col < max_col {
                result.push(',');
            }
        }
        if row < max_row {
            result.push('\n');
        }
    }

    Ok(result)
}

pub fn import_csv_to_sheet(
    workbook: &mut Workbook,
    sheet_name: &str,
    csv_text: &str,
) -> Result<(), String> {
    let rows = parse_csv_rows(csv_text)?;
    let sheet = workbook.get_or_create_sheet(sheet_name);

    for (row_idx, row) in rows.iter().enumerate() {
        for (col_idx, field) in row.iter().enumerate() {
            if !field.is_empty() {
                sheet.set_raw_text(col_idx as u32, row_idx as u32, field);
            }
        }
    }

    Ok(())
}

pub fn save_sheet_csv_to_file(
    workbook: &Workbook,
    sheet_name: &str,
    path: impl AsRef<Path>,
    mode: ExportMode,
) -> Result<(), String> {
    let csv_content = export_sheet_csv(workbook, sheet_name, mode)?;
    fs::write(path.as_ref(), csv_content).map_err(|e| format!("Failed to write to file: {}", e))
}

pub fn load_sheet_csv_from_file(
    workbook: &mut Workbook,
    sheet_name: &str,
    path: impl AsRef<Path>,
) -> Result<(), String> {
    let content = fs::read_to_string(path.as_ref())
        .map_err(|e| format!("Failed to read file: {}", e))?;
    import_csv_to_sheet(workbook, sheet_name, &content)
}

pub fn load_spreadsheet_from_file(
    workbook: &mut Workbook,
    sheet_name: &str,
    path: &Path,
) -> Result<(), String> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if ext == "csv" {
        return load_sheet_csv_from_file(workbook, sheet_name, path);
    }

    let mut excel = open_workbook_auto(path)
        .map_err(|e| format!("Failed to open '{}': {}", path.display(), e))?;

    let target_sheet = if excel.sheet_names().iter().any(|n| n == sheet_name) {
        sheet_name.to_string()
    } else if let Some(first) = excel.sheet_names().first().cloned() {
        first
    } else {
        return Err(format!("No sheets found in '{}'", path.display()));
    };

    let range = excel
        .worksheet_range(&target_sheet)
        .map_err(|e| format!("Failed to read sheet '{}': {}", target_sheet, e))?;

    let sheet = workbook.get_or_create_sheet(&target_sheet);
    for (row_idx, row) in range.rows().enumerate() {
        for (col_idx, cell) in row.iter().enumerate() {
            let text = match cell {
                Data::Empty => continue,
                Data::String(s) => s.clone(),
                Data::Float(f) => f.to_string(),
                Data::Int(i) => i.to_string(),
                Data::Bool(b) => b.to_string(),
                Data::Error(err) => format!("{:?}", err),
                Data::DateTime(dt) => dt.to_string(),
                Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
            };
            if !text.is_empty() {
                sheet.set_raw_text(col_idx as u32, row_idx as u32, &text);
            }
        }
    }

    let _ = workbook.set_active_sheet(&target_sheet);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_csv_rows() {
        let input = "a,b,c\n1,2,3\n";
        let result = parse_csv_rows(input).unwrap();
        assert_eq!(
            result,
            vec![
                vec!["a".to_string(), "b".to_string(), "c".to_string()],
                vec!["1".to_string(), "2".to_string(), "3".to_string()]
            ]
        );

        let input = "\"a,b\",\"c\"\n\"d\",\"e,f\"\n";
        let result = parse_csv_rows(input).unwrap();
        assert_eq!(
            result,
            vec![
                vec!["a,b".to_string(), "c".to_string()],
                vec!["d".to_string(), "e,f".to_string()]
            ]
        );

        let input = "\"a\"\"b\",\"c\"\n";
        let result = parse_csv_rows(input).unwrap();
        assert_eq!(result, vec![vec!["a\"b".to_string(), "c".to_string()]]);

        let input = "a,b,c\r\n1,2,3\n";
        let result = parse_csv_rows(input).unwrap();
        assert_eq!(
            result,
            vec![
                vec!["a".to_string(), "b".to_string(), "c".to_string()],
                vec!["1".to_string(), "2".to_string(), "3".to_string()]
            ]
        );

        let input = "\"a,b,c\n";
        assert!(parse_csv_rows(input).is_err());
    }

    #[test]
    fn test_escape_csv_field() {
        assert_eq!(escape_csv_field(""), "");
        assert_eq!(escape_csv_field("hello"), "hello");
        assert_eq!(escape_csv_field("a,b"), "\"a,b\"");
        assert_eq!(escape_csv_field("a\"b"), "\"a\"\"b\"");
        assert_eq!(escape_csv_field("a\nb"), "\"a\nb\"");
        assert_eq!(escape_csv_field("a\rb"), "\"a\rb\"");
    }

    #[test]
    fn test_format_cell_input() {
        assert_eq!(format_cell_input(&CellInput::Empty), "");
        assert_eq!(format_cell_input(&CellInput::Number(42.0)), "42");
        assert_eq!(format_cell_input(&CellInput::Number(42.5)), "42.5");
        assert_eq!(
            format_cell_input(&CellInput::String("hello".to_string())),
            "hello"
        );
        assert_eq!(format_cell_input(&CellInput::Boolean(true)), "TRUE");
        assert_eq!(format_cell_input(&CellInput::Boolean(false)), "FALSE");
        assert_eq!(
            format_cell_input(&CellInput::Formula("A1+B1".to_string())),
            "=A1+B1"
        );
    }

    #[test]
    fn test_import_csv_to_sheet() {
        let mut workbook = Workbook::new();
        let csv = "1,2,3\n4,5,6\n";
        import_csv_to_sheet(&mut workbook, "Sheet1", csv).unwrap();

        let sheet = workbook.get_sheet("Sheet1").unwrap();
        assert_eq!(sheet.get_input(0, 0), &CellInput::Number(1.0));
        assert_eq!(sheet.get_input(1, 0), &CellInput::Number(2.0));
        assert_eq!(sheet.get_input(2, 0), &CellInput::Number(3.0));
        assert_eq!(sheet.get_input(0, 1), &CellInput::Number(4.0));
        assert_eq!(sheet.get_input(1, 1), &CellInput::Number(5.0));
        assert_eq!(sheet.get_input(2, 1), &CellInput::Number(6.0));
    }

    #[test]
    fn test_export_sheet_csv() {
        let mut workbook = Workbook::new();
        let sheet = workbook.get_or_create_sheet("Sheet1");
        sheet.set_raw_text(0, 0, "1");
        sheet.set_raw_text(1, 0, "2");
        sheet.set_raw_text(2, 0, "hello");
        sheet.set_raw_text(0, 1, "=A1+B1");

        let raw_csv = export_sheet_csv(&workbook, "Sheet1", ExportMode::Raw).unwrap();
        assert_eq!(raw_csv, "1,2,hello\n=A1+B1,,");

        let eval_csv = export_sheet_csv(&workbook, "Sheet1", ExportMode::Evaluated).unwrap();
        assert_eq!(eval_csv, "1,2,hello\n3,,");
    }

    #[test]
    fn test_save_and_load_sheet_csv_file() {
        let mut workbook = Workbook::new();
        let sheet = workbook.get_or_create_sheet("Sheet1");
        sheet.set_raw_text(0, 0, "10");
        sheet.set_raw_text(1, 0, "20");
        sheet.set_raw_text(2, 0, "=A1+B1");

        let file_path = std::env::temp_dir().join("potatosheet_roundtrip_test.csv");
        save_sheet_csv_to_file(&workbook, "Sheet1", &file_path, ExportMode::Raw).unwrap();

        let mut loaded = Workbook::new();
        load_sheet_csv_from_file(&mut loaded, "Sheet1", &file_path).unwrap();

        assert_eq!(
            loaded.get_sheet("Sheet1").unwrap().get_input(2, 0),
            &CellInput::Formula("A1+B1".to_string())
        );
        assert_eq!(
            loaded.evaluate_cell(Some("Sheet1"), 2, 0),
            Ok(crate::formula::eval::Value::Number(30.0))
        );

        let _ = fs::remove_file(file_path);
    }

    #[test]
    fn test_error_handling() {
        let workbook = Workbook::new();
        assert!(export_sheet_csv(&workbook, "NonExistent", ExportMode::Raw).is_err());

        let mut workbook = Workbook::new();
        assert!(import_csv_to_sheet(&mut workbook, "Sheet1", "\"unclosed quote\n").is_err());
    }
}