//! File import and export.
//!
//! [`load`] and [`save`] pick the format from the file extension:
//!
//! | Format | Read | Write |
//! |---|---|---|
//! | `.csv` `.tsv` `.txt` | any encoding, delimiter detected | current sheet |
//! | `.xlsx` `.xlsm` | ✓ | whole workbook |
//! | `.xls` `.xlsb` | ✓ | — (save as `.xlsx`) |
//! | `.ods` | ✓ | whole workbook |
//! | `.json` | ✓ | export (values) |
//!
//! Imports never reinterpret data: IDs keep their leading zeros, `3/4` and
//! `10-12` are never turned into dates, and typed files keep their types.
//! Files are written to a temporary name first and then moved into place,
//! so a failed save never leaves a half-written file.

use std::fs;
use std::path::Path;

use crate::model::{CellInput, ParseRules, Workbook};

pub mod json;
pub mod ods;
pub mod spreadsheet;
pub mod text;
pub mod xlsx;
mod xlsx_chart;
mod xlsx_keep;
mod xlsx_layout;
mod xlsx_review;
mod xlsx_rules;
mod xml;
pub mod zip;

pub use xlsx_keep::package_problems;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ExportMode {
    /// Formulas and exact numbers, so the file opens back unchanged.
    Raw,
    /// Calculated values as displayed.
    Evaluated,
}

/// File formats, by extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFormat {
    Csv,
    Tsv,
    /// `.txt`: tab-separated, like Excel's "Text (Tab delimited)".
    Text,
    Xlsx,
    Xlsm,
    Xls,
    Xlsb,
    Ods,
    Json,
    Sqlite,
}

impl FileFormat {
    pub fn from_path(path: &Path) -> Option<FileFormat> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "csv" => FileFormat::Csv,
            "tsv" | "tab" => FileFormat::Tsv,
            "txt" => FileFormat::Text,
            "xlsx" => FileFormat::Xlsx,
            "xlsm" => FileFormat::Xlsm,
            "xls" | "xla" => FileFormat::Xls,
            "xlsb" => FileFormat::Xlsb,
            "ods" => FileFormat::Ods,
            "json" => FileFormat::Json,
            "sqlite" | "sqlite3" | "db" => FileFormat::Sqlite,
            _ => return None,
        })
    }

    /// Text formats hold one sheet of values and formulas as text.
    pub fn is_delimited(self) -> bool {
        matches!(self, FileFormat::Csv | FileFormat::Tsv | FileFormat::Text)
    }

    fn delimiter(self) -> char {
        if self == FileFormat::Csv { ',' } else { '\t' }
    }

    /// Holds every sheet with its formulas, so saving to it loses no cells.
    pub fn keeps_workbook(self) -> bool {
        matches!(self, FileFormat::Xlsx | FileFormat::Xlsm | FileFormat::Ods)
    }
}

/// A loaded workbook, with notes about anything that was adjusted or left out.
#[derive(Debug)]
pub struct Loaded {
    pub workbook: Workbook,
    pub notes: Vec<String>,
}

/// What a save did.
#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    /// The file holds all of the workbook (every sheet, formulas included).
    /// When false, it was an export and the workbook still has unsaved work.
    pub complete: bool,
    pub notes: Vec<String>,
}

/// Text to show when editing a cell (see [`CellInput::edit_text`]).
pub fn format_cell_input(input: &CellInput) -> String {
    input.edit_text()
}

/// Comma-separated text into rows of fields.
pub fn parse_csv_rows(input: &str) -> Result<Vec<Vec<String>>, String> {
    text::parse(input, ',')
}

/// A sheet as delimited text.
pub fn export_sheet_delimited(workbook: &Workbook, sheet_name: &str, mode: ExportMode, delim: char) -> Result<String, String> {
    let sheet = workbook
        .get_sheet(sheet_name)
        .ok_or_else(|| format!("Sheet '{}' not found", sheet_name))?;
    let Some((max_col, max_row)) = workbook.used_extent(sheet_name) else {
        return Ok(String::new());
    };
    let mut result = String::new();
    for row in 0..=max_row {
        for col in 0..=max_col {
            let text = match mode {
                ExportMode::Raw => sheet.get_input(col, row).source_text(),
                ExportMode::Evaluated => workbook.value(sheet_name, col, row).display(),
            };
            if !text.is_empty() {
                result.push_str(&text::escape_field(&text, delim));
            }
            if col < max_col {
                result.push(delim);
            }
        }
        if row < max_row {
            result.push('\n');
        }
    }
    Ok(result)
}

pub fn export_sheet_csv(workbook: &Workbook, sheet_name: &str, mode: ExportMode) -> Result<String, String> {
    export_sheet_delimited(workbook, sheet_name, mode, ',')
}

/// Read CSV text into a sheet (created if needed), recalculating once.
pub fn import_csv_to_sheet(workbook: &mut Workbook, sheet_name: &str, csv_text: &str) -> Result<(), String> {
    import_csv_to_sheet_with(workbook, sheet_name, csv_text, &ParseRules::default()).map(|_| ())
}

/// [`import_csv_to_sheet`] with the user's type-conversion rules. The
/// delimiter is detected (comma unless the data says otherwise).
pub fn import_csv_to_sheet_with(
    workbook: &mut Workbook,
    sheet_name: &str,
    csv_text: &str,
    rules: &ParseRules,
) -> Result<char, String> {
    import_delimited(workbook, sheet_name, csv_text, ',', rules)
}

/// Read delimited text; returns the delimiter used.
fn import_delimited(workbook: &mut Workbook, sheet_name: &str, text: &str, preferred: char, rules: &ParseRules) -> Result<char, String> {
    let (sep, body) = text::take_sep_line(text);
    let delim = sep.unwrap_or_else(|| text::sniff_delimiter(body, preferred));
    // A decimal comma can only be meant when commas do not separate columns.
    let rules = ParseRules { decimal_comma: rules.decimal_comma && delim != ',', ..*rules };
    if text::has_unclosed_quote(body) {
        return Err("A quoted field is never closed (a \" is missing)".to_string());
    }
    workbook.ensure_sheet(sheet_name)?;
    // Rows are read as they are stored, so a big file never holds every
    // field as text next to the cells made from them.
    let cells = text::rows(body, delim).enumerate().flat_map(|(r, row)| {
        row.into_iter()
            .enumerate()
            .filter(|(_, field)| !field.is_empty())
            .map(move |(c, field)| (c as u32, r as u32, CellInput::parse_with(&field, &rules)))
            .collect::<Vec<_>>()
    });
    workbook.set_cells(sheet_name, cells)?;
    Ok(delim)
}

pub fn save_sheet_csv_to_file(
    workbook: &Workbook,
    sheet_name: &str,
    path: impl AsRef<Path>,
    mode: ExportMode,
) -> Result<(), String> {
    let csv_content = export_sheet_csv(workbook, sheet_name, mode)?;
    write_atomic(path.as_ref(), &text::encode_for_excel(&csv_content))
}

pub fn load_sheet_csv_from_file(workbook: &mut Workbook, sheet_name: &str, path: impl AsRef<Path>) -> Result<(), String> {
    load_sheet_csv_from_file_with(workbook, sheet_name, path, &ParseRules::default())
}

pub fn load_sheet_csv_from_file_with(
    workbook: &mut Workbook,
    sheet_name: &str,
    path: impl AsRef<Path>,
    rules: &ParseRules,
) -> Result<(), String> {
    let bytes = fs::read(path.as_ref()).map_err(|e| format!("Could not read the file: {}", e))?;
    let (content, _) = text::decode(&bytes);
    import_csv_to_sheet_with(workbook, sheet_name, &content, rules).map(|_| ())
}

/// Load a whole file into a fresh workbook (see the module docs).
pub fn load_workbook_from_file(path: &Path) -> Result<Workbook, String> {
    load_workbook_from_file_with(path, &ParseRules::default())
}

/// [`load_workbook_from_file`] with the user's rules for text files.
/// Typed files (xlsx/xls/ods/json) keep their own types and ignore `rules`.
pub fn load_workbook_from_file_with(path: &Path, rules: &ParseRules) -> Result<Workbook, String> {
    load(path, rules).map(|l| l.workbook)
}

/// Load any supported file.
pub fn load(path: &Path, rules: &ParseRules) -> Result<Loaded, String> {
    let format = FileFormat::from_path(path);
    match format {
        Some(FileFormat::Xlsx | FileFormat::Xlsm | FileFormat::Xls | FileFormat::Xlsb | FileFormat::Ods) => {
            let (workbook, notes) = spreadsheet::load(path)?;
            Ok(Loaded { workbook, notes })
        }
        Some(FileFormat::Json) => {
            let bytes = fs::read(path).map_err(|e| format!("Could not read '{}': {}", path.display(), e))?;
            let (content, _) = text::decode(&bytes);
            Ok(Loaded { workbook: json::import(&content)?, notes: Vec::new() })
        }
        Some(FileFormat::Sqlite) => Err(sqlite_unavailable()),
        // CSV, TSV, TXT and unknown extensions are read as delimited text.
        _ => {
            let bytes = fs::read(path).map_err(|e| format!("Could not read '{}': {}", path.display(), e))?;
            let (content, encoding) = text::decode(&bytes);
            let preferred = format.map_or(',', FileFormat::delimiter);
            let mut workbook = Workbook::new();
            let delim = import_delimited(&mut workbook, "Sheet1", &content, preferred, rules)?;
            let mut notes = Vec::new();
            match encoding {
                text::Encoding::Windows1252 => notes.push("Read as Windows (ANSI) text".to_string()),
                text::Encoding::Utf16Le | text::Encoding::Utf16Be => notes.push("Read as Unicode (UTF-16) text".to_string()),
                _ => {}
            }
            if delim != preferred {
                let shown = match delim {
                    '\t' => "tabs".to_string(),
                    ';' => "semicolons".to_string(),
                    other => format!("'{}'", other),
                };
                notes.push(format!("Columns are separated by {}", shown));
            }
            Ok(Loaded { workbook, notes })
        }
    }
}

fn sqlite_unavailable() -> String {
    "SQLite files need an extra component that is not installed in this build".to_string()
}

/// Write `bytes` next to `path` under a temporary name, then move it into
/// place: the old file stays intact if anything fails.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let tmp = path.with_file_name(format!(".{}.saving", name));
    fs::write(&tmp, bytes).map_err(|e| format!("Could not write {}: {}", path.display(), e))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Could not save {}: {}", path.display(), e)
    })
}

/// Save the workbook in the format the extension names. `active_sheet` is
/// the sheet written to one-sheet formats and shown first in others.
pub fn save(workbook: &Workbook, active_sheet: &str, path: &Path, mode: ExportMode) -> Result<Saved, String> {
    let format = FileFormat::from_path(path).ok_or_else(|| {
        format!(
            "PotatoSheet cannot tell the file type of '{}': end the name with .xlsx, .ods, .csv, .tsv or .json",
            path.display()
        )
    })?;
    let mut notes = Vec::new();
    let sheet_count = workbook.sheet_names().len();
    if let Some(k) = workbook.kept_package() {
        let excel = matches!(format, FileFormat::Xlsx | FileFormat::Xlsm);
        if excel {
            notes.extend(k.pivots.dropped.iter().cloned());
        } else if !k.pivots.is_empty() {
            notes.push("Pivot tables are kept in .xlsx files only (the cells they show are saved)".to_string());
        }
    }
    let bytes = match format {
        FileFormat::Csv | FileFormat::Tsv | FileFormat::Text => {
            if sheet_count > 1 {
                notes.push(format!("This file type holds one sheet: saved '{}' only", active_sheet));
            }
            let content = export_sheet_delimited(workbook, active_sheet, mode, format.delimiter())?;
            text::encode_for_excel(&content)
        }
        FileFormat::Xlsx => {
            if workbook.macros_kept() {
                notes.push("Macros are kept only in .xlsm files: this copy has none".to_string());
            }
            xlsx::write(workbook, active_sheet, mode, false)?
        }
        FileFormat::Xlsm => {
            if workbook.has_macros() && !workbook.macros_kept() {
                return Err("This workbook has macros, which PotatoSheet cannot keep. Save it as .xlsx \
                            (your data and formulas are kept; the original file is untouched)"
                    .to_string());
            }
            xlsx::write(workbook, active_sheet, mode, true)?
        }
        FileFormat::Xls | FileFormat::Xlsb => {
            return Err("PotatoSheet can open this older Excel format but not write it. \
                        Save as .xlsx instead: Excel opens it the same way"
                .to_string());
        }
        FileFormat::Ods => {
            if !workbook.tables().is_empty() {
                notes.push("OpenDocument has no Excel tables: table formulas were saved as plain ranges".to_string());
            }
            let names = workbook.sheet_names();
            let has_notes = names.iter().any(|n| workbook.sheet_rules(n).is_some_and(|r| !r.notes.is_empty()));
            let protected = workbook.structure_lock().is_some() || names.iter().any(|n| workbook.sheet_protection(n).is_some());
            match (has_notes, protected) {
                (true, true) => notes.push("Notes and protection are kept in .xlsx only, not in this OpenDocument file".to_string()),
                (true, false) => notes.push("Notes are kept in .xlsx only, not in this OpenDocument file".to_string()),
                (false, true) => notes.push("Protection is kept in .xlsx only, not in this OpenDocument file".to_string()),
                (false, false) => {}
            }
            ods::write(workbook, mode)?
        }
        FileFormat::Json => {
            notes.push("JSON holds values only: formulas were saved as their results".to_string());
            json::export(workbook).into_bytes()
        }
        FileFormat::Sqlite => return Err(sqlite_unavailable()),
    };
    write_atomic(path, &bytes)?;
    let complete = mode == ExportMode::Raw
        && (format.keeps_workbook() || (format.is_delimited() && sheet_count == 1));
    Ok(Saved { complete, notes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formula::value::Value;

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
    fn test_import_csv_keeps_ids_as_text() {
        let mut workbook = Workbook::new();
        import_csv_to_sheet(&mut workbook, "Sheet1", "1,2.5,007\n4111111111111111,TRUE,=A1+B1\n").unwrap();
        let sheet = workbook.get_sheet("Sheet1").unwrap();
        assert_eq!(sheet.get_input(0, 0), &CellInput::Number(1.0));
        assert_eq!(sheet.get_input(1, 0), &CellInput::Number(2.5));
        assert_eq!(sheet.get_input(2, 0), &CellInput::Text("007".into()));
        assert_eq!(sheet.get_input(0, 1), &CellInput::Text("4111111111111111".into()));
        assert_eq!(sheet.get_input(1, 1), &CellInput::Bool(true));
        assert_eq!(workbook.value("Sheet1", 2, 1), Value::Number(3.5));
    }

    #[test]
    fn test_export_sheet_csv() {
        let mut workbook = Workbook::new();
        for (c, r, t) in [(0, 0, "1"), (1, 0, "2"), (2, 0, "a,b"), (0, 1, "=A1+B1"), (1, 1, "007")] {
            workbook.set_cell_text("Sheet1", c, r, t).unwrap();
        }
        let raw_csv = export_sheet_csv(&workbook, "Sheet1", ExportMode::Raw).unwrap();
        assert_eq!(raw_csv, "1,2,\"a,b\"\n=A1+B1,007,");
        let eval_csv = export_sheet_csv(&workbook, "Sheet1", ExportMode::Evaluated).unwrap();
        assert_eq!(eval_csv, "1,2,\"a,b\"\n3,007,");
    }

    #[test]
    fn test_csv_round_trip_is_lossless() {
        let mut workbook = Workbook::new();
        let tricky = 0.1 + 0.2;
        workbook.set_cell("Sheet1", 0, 0, CellInput::Number(tricky)).unwrap();
        for (c, r, t) in [(1, 0, "=A1*3"), (2, 0, "00123"), (3, 0, "say \"hi\", ok")] {
            workbook.set_cell_text("Sheet1", c, r, t).unwrap();
        }

        let path = std::env::temp_dir().join(format!("potatosheet_roundtrip_{}.csv", std::process::id()));
        save_sheet_csv_to_file(&workbook, "Sheet1", &path, ExportMode::Raw).unwrap();
        let loaded = load_workbook_from_file(&path).unwrap();
        let _ = fs::remove_file(&path);

        for c in 0..4 {
            assert_eq!(loaded.input("Sheet1", c, 0), workbook.input("Sheet1", c, 0), "column {}", c);
        }
        assert_eq!(loaded.value("Sheet1", 0, 0), Value::Number(tricky));
    }

    #[test]
    fn test_error_handling() {
        let workbook = Workbook::new();
        assert!(export_sheet_csv(&workbook, "NonExistent", ExportMode::Raw).is_err());
        let mut workbook = Workbook::new();
        assert!(import_csv_to_sheet(&mut workbook, "Sheet1", "\"unclosed quote\n").is_err());
    }

    /// `tests/fixtures/interop.xlsx` is written by `make_interop_xlsx.py` next
    /// to it, so its contents are known exactly.
    #[test]
    fn test_xlsx_import_fidelity() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/interop.xlsx");
        let wb = load_workbook_from_file(&path).unwrap();
        assert_eq!(wb.sheet_names(), vec!["Data", "Summary"]);

        // Text cells stay text even when they look like numbers.
        assert_eq!(wb.input("Data", 0, 0), &CellInput::Text("007".into()));
        assert_eq!(wb.input("Data", 1, 0), &CellInput::Text("123".into()));
        // Numbers are bit-exact.
        assert_eq!(wb.input("Data", 0, 1), &CellInput::Number(0.1));
        assert_eq!(wb.input("Data", 0, 2), &CellInput::Number(0.30000000000000004));
        assert_eq!(wb.input("Data", 0, 3), &CellInput::Number(123456789.123));
        // Formulas keep their text and are recalculated.
        assert_eq!(wb.input("Data", 0, 4).source_text(), "=SUM(A2:A4)");
        assert_eq!(wb.value("Data", 0, 4), Value::Number(0.1 + 0.30000000000000004 + 123456789.123));
        assert_eq!(wb.input("Data", 1, 1), &CellInput::Bool(true));
        // Cross-sheet formula and the _xlfn. prefix of newer functions.
        assert_eq!(wb.value("Summary", 0, 0), Value::Number(0.1 * 2.0));
        assert_eq!(wb.value("Summary", 0, 1), Value::Text("007-123".into()));
        // Rules, read from the compressed parts directly.
        use crate::model::rules::{CellStyle, CfRule, Compare, ValidationKind};
        let rules = wb.sheet_rules("Data").unwrap();
        assert_eq!(rules.filter.as_ref().map(|f| f.bounds), Some(Bounds { c0: 0, r0: 0, c1: 1, r1: 4 }));
        assert!(wb.row_hidden("Data", 3));
        assert_eq!(rules.formats[0].rule, CfRule::CellValue { compare: Compare::Less, formula1: "1".into(), formula2: String::new() });
        assert_eq!(rules.formats[0].style, CellStyle::preset("red").unwrap());
        assert_eq!((rules.validations[0].kind, rules.validations[0].formula1.as_str()), (ValidationKind::List, "\"Yes,No\""));
    }

    use crate::formula::ast::Bounds;
    use crate::formula::value::ErrorKind;
    use crate::model::Visibility;

    /// Every part of a zip file (xlsx, ods) as one text, for searching.
    /// Text files come back as they are.
    fn unzipped(path: &std::path::Path) -> String {
        let bytes = fs::read(path).unwrap();
        let Ok(zip) = zip::ZipReader::new(&bytes) else { return String::from_utf8_lossy(&bytes).into_owned() };
        zip.names().map(|n| zip.read_text(n).unwrap().unwrap_or_default()).collect::<Vec<_>>().join("\n")
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("potatosheet_io_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A workbook exercising everything the writers must keep.
    fn showcase() -> Workbook {
        let mut wb = Workbook::new();
        wb.add_sheet("Data & Notes").unwrap();
        wb.add_sheet("Secret").unwrap();
        let s1 = |wb: &mut Workbook, c, r, t: &str| wb.set_cell_text("Sheet1", c, r, t).unwrap();
        s1(&mut wb, 0, 0, "007");
        wb.set_cell("Sheet1", 1, 0, CellInput::Number(0.1 + 0.2)).unwrap();
        s1(&mut wb, 2, 0, "TRUE");
        s1(&mut wb, 3, 0, "a<b & \"c\"  spaced");
        wb.set_cell("Sheet1", 4, 0, CellInput::Number(1e300)).unwrap();
        wb.set_cell("Sheet1", 5, 0, CellInput::Text("bell\u{7} and _x0041_".into())).unwrap();
        s1(&mut wb, 0, 1, "=SUM(B1,2)");
        s1(&mut wb, 1, 1, "=CONCAT(A1,\"-\",'Data & Notes'!A1)");
        s1(&mut wb, 2, 1, "=1/0");
        s1(&mut wb, 3, 1, "=IF(C1,\"yes\",\"no\")");
        s1(&mut wb, 4, 1, "=SUM(");
        wb.set_cell_text("Data & Notes", 0, 0, "x").unwrap();
        wb.set_cell_text("Secret", 0, 0, "42").unwrap();
        wb.set_sheet_visibility("Secret", Visibility::Hidden).unwrap();
        wb.set_tab_color("Sheet1", Some([255, 0, 0])).unwrap();
        // A table with a this-row formula column, and a formula using it.
        for (c, r, t) in [(0, 4, "Item"), (1, 4, "Qty"), (2, 4, "Double"), (0, 5, "pen"), (1, 5, "2"), (0, 6, "pad"), (1, 6, "5")] {
            s1(&mut wb, c, r, t);
        }
        wb.add_table("Sales", "Sheet1", Bounds { c0: 0, r0: 4, c1: 2, r1: 6 }, false).unwrap();
        s1(&mut wb, 2, 5, "=[@Qty]*2");
        s1(&mut wb, 2, 6, "=Sales[@Qty]*2");
        s1(&mut wb, 0, 8, "=SUM(Sales[Qty])*Rate");
        wb.define_name("Rate", None, "=Secret!$A$1", None).unwrap();
        wb.define_name("Half", None, "=0.5", None).unwrap();
        s1(&mut wb, 1, 8, "=Half*4");
        wb
    }

    fn check_common(back: &Workbook, original: &Workbook) {
        assert_eq!(back.sheet_names(), vec!["Sheet1", "Data & Notes", "Secret"]);
        assert_eq!(back.get_sheet("Secret").unwrap().visibility(), Visibility::Hidden);
        let v = |c, r| back.value("Sheet1", c, r);
        assert_eq!(back.input("Sheet1", 0, 0), &CellInput::Text("007".into()));
        assert_eq!(back.input("Sheet1", 1, 0), &CellInput::Number(0.1 + 0.2), "bit-exact");
        assert_eq!(v(2, 0), Value::Bool(true));
        assert_eq!(v(3, 0), Value::Text("a<b & \"c\"  spaced".into()), "spaces and markup characters kept");
        assert_eq!(v(4, 0), Value::Number(1e300));
        assert_eq!(v(0, 1), Value::Number(0.1 + 0.2 + 2.0));
        assert_eq!(v(1, 1), Value::Text("007-x".into()));
        assert_eq!(v(2, 1), Value::Error(ErrorKind::Div0));
        assert_eq!(v(3, 1), Value::Text("yes".into()));
        // A formula that did not parse is kept as its text.
        assert_eq!(v(4, 1), Value::Text("=SUM(".into()));
        assert_eq!(back.value("Secret", 0, 0), Value::Number(42.0));
        // Names work after the trip.
        assert_eq!(v(0, 8), original.value("Sheet1", 0, 8));
        assert_eq!(v(0, 8), Value::Number(7.0 * 42.0));
        assert_eq!(v(1, 8), Value::Number(2.0));
        assert!(back.names().iter().any(|n| n.name == "Rate"));
        // Table formulas give the same results.
        assert_eq!(v(2, 5), Value::Number(4.0));
        assert_eq!(v(2, 6), Value::Number(10.0));
    }

    /// Writes sample files for checking in other programs:
    /// `POTATOSHEET_SAMPLES=dir cargo test write_samples -- --ignored`.
    #[test]
    #[ignore]
    fn write_samples() {
        let dir = std::env::var("POTATOSHEET_SAMPLES").expect("set POTATOSHEET_SAMPLES");
        let wb = showcase();
        for ext in ["xlsx", "xlsm", "ods", "json", "csv"] {
            save(&wb, "Sheet1", &Path::new(&dir).join(format!("sample.{}", ext)), ExportMode::Raw).unwrap();
        }
    }

    #[test]
    fn formatting_and_layout_round_trip_through_xlsx() {
        use crate::model::layout::{Borders, Edge, FmtKey, HAlign, LineStyle};
        use crate::model::{CellFormat, Picture};
        let dir = scratch("xlsx_look");
        let mut wb = Workbook::new();
        wb.set_cell("Sheet1", 0, 0, CellInput::Number(45366.0)).unwrap();
        wb.set_cell("Sheet1", 1, 0, CellInput::Number(0.256)).unwrap();
        wb.set_cell_text("Sheet1", 0, 2, "Title").unwrap();
        let date = wb.intern_style(CellFormat { num_fmt: Some("yyyy-mm-dd".into()), ..CellFormat::default() });
        let pct = wb.intern_style(CellFormat {
            num_fmt: Some("0.0%".into()),
            bold: true,
            italic: true,
            color: Some([192, 0, 0]),
            fill: Some([255, 242, 204]),
            font_size: Some(140),
            font_name: Some("Arial".into()),
            ..CellFormat::default()
        });
        let boxed = wb.intern_style(CellFormat {
            borders: Borders { top: Edge::THIN, bottom: Edge { style: LineStyle::Thick, color: Some([0, 0, 255]) }, ..Borders::default() },
            h_align: HAlign::Center,
            wrap: true,
            ..CellFormat::default()
        });
        let column = wb.intern_style(CellFormat { num_fmt: Some("#,##0.00".into()), ..CellFormat::default() });
        wb.set_formats(
            "Sheet1",
            &[(FmtKey::Cell(0, 0), date), (FmtKey::Cell(1, 0), pct), (FmtKey::Cell(4, 4), boxed), (FmtKey::Col(3), column), (FmtKey::Row(9), boxed)],
        )
        .unwrap();
        let png = {
            let mut v = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
            v.extend_from_slice(&64u32.to_be_bytes());
            v.extend_from_slice(&48u32.to_be_bytes());
            v.extend_from_slice(&[8, 6, 0, 0, 0]);
            v
        };
        let mut layout = crate::model::SheetLayout::default();
        layout.col_widths.insert(0, 120.0);
        layout.col_widths.insert(5, 0.0);
        layout.row_heights.insert(2, 40.0);
        layout.merges.push(Bounds { c0: 0, r0: 2, c1: 3, r1: 2 });
        layout.freeze = Some((1, 1));
        let mut pic = Picture::from_bytes("Logo", png, (2, 3), 500.0).unwrap();
        pic.offset = (5.0, 2.0);
        layout.pictures.push(pic);
        wb.set_layout("Sheet1", layout.clone()).unwrap();

        let path = dir.join("look.xlsx");
        save(&wb, "Sheet1", &path, ExportMode::Raw).unwrap();
        let back = load(&path, &ParseRules::default()).unwrap();
        assert!(back.notes.is_empty(), "{:?}", back.notes);
        let back = back.workbook;
        assert_eq!(back.value("Sheet1", 0, 0), Value::Number(45366.0), "dates stay numbers");
        assert_eq!(back.format_at("Sheet1", 0, 0).num_fmt.as_deref(), Some("yyyy-mm-dd"));
        assert_eq!(back.format_at("Sheet1", 1, 0), wb.styles().get(pct));
        assert_eq!(back.format_at("Sheet1", 4, 4), wb.styles().get(boxed), "formatted empty cell");
        assert_eq!(back.format_at("Sheet1", 3, 500).num_fmt.as_deref(), Some("#,##0.00"), "column format");
        assert_eq!(back.format_at("Sheet1", 7, 9), wb.styles().get(boxed), "row format");
        assert_eq!(back.layout("Sheet1"), Some(&layout));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn xlsx_round_trip_through_calamine() {
        let dir = scratch("xlsx");
        let original = showcase();
        let path = dir.join("book.xlsx");
        let saved = save(&original, "Sheet1", &path, ExportMode::Raw).unwrap();
        assert!(saved.complete);
        assert_eq!(package_problems(&fs::read(&path).unwrap()), Vec::<String>::new());
        let raw = unzipped(&path);
        assert!(raw.contains("<tabColor rgb=\"FFFF0000\"/>"));
        assert!(raw.contains("_xlfn.CONCAT("), "newer functions carry their prefix");
        assert!(raw.contains("Sales[[#This Row],[Qty]]*2"), "[@Qty] is stored in file form");
        assert!(raw.contains("bell_x0007_ and _x005F_x0041_"));

        let back = load(&path, &ParseRules::default()).unwrap();
        assert!(back.notes.is_empty(), "{:?}", back.notes);
        let back = back.workbook;
        check_common(&back, &original);
        assert_eq!(back.get_sheet("Sheet1").unwrap().tab_color(), Some([255, 0, 0]), "tab colours come back");
        // Formulas keep their Excel text; control characters come back.
        assert_eq!(back.input("Sheet1", 1, 1).source_text(), "=CONCAT(A1,\"-\",'Data & Notes'!A1)");
        assert_eq!(back.value("Sheet1", 5, 0), Value::Text("bell\u{7} and _x0041_".into()));
        // The table comes back with its columns, and table formulas stay table formulas.
        let tables = back.tables();
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].columns, vec!["Item", "Qty", "Double"]);
        assert_eq!(tables[0].bounds, Bounds { c0: 0, r0: 4, c1: 2, r1: 6 });
        assert_eq!(back.input("Sheet1", 0, 8).source_text(), "=SUM(Sales[Qty])*Rate");
        assert!(!dir.join(".book.xlsx.saving").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ods_round_trip_through_calamine() {
        let dir = scratch("ods");
        let original = showcase();
        let path = dir.join("book.ods");
        let saved = save(&original, "Sheet1", &path, ExportMode::Raw).unwrap();
        assert!(saved.complete);
        assert!(saved.notes.iter().any(|n| n.contains("tables")));
        let bytes = fs::read(&path).unwrap();
        assert_eq!(&bytes[30..38], b"mimetype");
        assert_eq!(&bytes[38..84], b"application/vnd.oasis.opendocument.spreadsheet", "stored, not compressed");
        let raw = unzipped(&path);
        assert!(raw.contains("table:formula=\"of:=SUM([.B1];2)\""));
        assert!(raw.contains("tableooo:tab-color=\"#FF0000\""));

        let back = load(&path, &ParseRules::default()).unwrap().workbook;
        check_common(&back, &original);
        // OpenFormula is translated back to Excel syntax.
        assert_eq!(back.input("Sheet1", 0, 1).source_text(), "=SUM(B1,2)");
        assert_eq!(back.input("Sheet1", 1, 1).source_text(), "=CONCAT(A1,\"-\",'Data & Notes'!A1)");
        let _ = fs::remove_dir_all(&dir);
    }

    fn spilling_book() -> Workbook {
        let mut wb = Workbook::new();
        wb.set_cell_text("Sheet1", 0, 0, "=SEQUENCE(3,2)").unwrap();
        wb.set_cell_text("Sheet1", 3, 0, "=SUM(A1#)").unwrap();
        wb.set_cell_text("Sheet1", 4, 0, "=LET(x,5,LAMBDA(y,x+y)(1))").unwrap();
        wb
    }

    #[test]
    fn dynamic_arrays_round_trip_through_xlsx() {
        let dir = scratch("spill_xlsx");
        let path = dir.join("spill.xlsx");
        save(&spilling_book(), "Sheet1", &path, ExportMode::Raw).unwrap();
        let raw = unzipped(&path);
        assert!(raw.contains("<c r=\"A1\" cm=\"1\"><f t=\"array\" ref=\"A1:B3\">_xlfn.SEQUENCE(3,2)</f>"), "anchor is a dynamic array");
        assert!(raw.contains("XLDAPR"), "metadata part present");
        assert!(raw.contains("<c r=\"B3\"><v>6</v></c>"), "spilled values are stored for other programs");
        assert!(raw.contains("SUM(A1:B3)"), "A1# is written as the range it covers");
        assert!(raw.contains("_xlfn.LET(_xlpm.x,5,_xlfn.LAMBDA(_xlpm.y,_xlpm.x+_xlpm.y)(1))"));

        let back = load(&path, &ParseRules::default()).unwrap().workbook;
        // The saved copies of spilled values are dropped; the formula spills again.
        assert_eq!(back.input("Sheet1", 1, 2), &CellInput::Empty);
        assert_eq!(back.value("Sheet1", 1, 2), Value::Number(6.0));
        assert_eq!(back.spill_range("Sheet1", 0, 0), Some(Bounds { c0: 0, r0: 0, c1: 1, r1: 2 }));
        assert_eq!(back.value("Sheet1", 3, 0), Value::Number(21.0));
        assert_eq!(back.input("Sheet1", 4, 0).source_text(), "=LET(x,5,LAMBDA(y,x+y)(1))");
        assert_eq!(back.value("Sheet1", 4, 0), Value::Number(6.0));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sheet_rules_round_trip_through_xlsx() {
        use crate::model::rules::*;
        let mut wb = Workbook::new();
        let rows = [["Item", "Qty"], ["pear", "50"], ["apple", "5"], ["kiwi", "7"]];
        for (r, row) in rows.iter().enumerate() {
            for (c, t) in row.iter().enumerate() {
                wb.set_cell_text("Sheet1", c as u32, r as u32, t).unwrap();
            }
        }
        let b = |c0, r0, c1, r1| Bounds { c0, r0, c1, r1 };
        let mut rules = SheetRules::default();
        let mut filter = AutoFilter::new(b(0, 0, 1, 3));
        filter.criteria.insert(1, Criterion::Custom { first: (FilterOp::Greater, "6".into()), second: None });
        filter.criteria.insert(0, Criterion::Values { shown: ["pear".to_string(), "kiwi".to_string()].into(), blanks: false });
        rules.filter = Some(filter);
        rules.filtered_rows.insert(2);
        rules.hidden_rows.insert(9);
        let mut v = Validation::new(vec![b(1, 1, 1, 3)], ValidationKind::WholeNumber);
        v.compare = Compare::GreaterOrEqual;
        v.formula1 = "STDEV.S(B2:B4)".into();
        v.error_style = ErrorStyle::Warning;
        v.error_message = "Too <small> & \"low\"".into();
        let mut list = Validation::new(vec![b(2, 0, 2, 9), b(4, 0, 4, 0)], ValidationKind::List);
        list.formula1 = Validation::list_literal(&["a", "b"]);
        list.dropdown = false;
        rules.validations = vec![v, list];
        let red = CellStyle::preset("red").unwrap();
        let mut top = CondFormat::new(vec![b(1, 1, 1, 3)], CfRule::Top { rank: 1, percent: false, bottom: true }, CellStyle { bold: true, ..red });
        top.stop_if_true = true;
        rules.formats = vec![
            top,
            CondFormat::new(vec![b(0, 1, 0, 3)], CfRule::Text { test: TextTest::BeginsWith, text: "p\"q".into() }, red),
            CondFormat::new(vec![b(1, 1, 1, 3)], CfRule::ColorScale(crate::tools::condfmt::preset_scale("gyr").unwrap()), CellStyle::default()),
            CondFormat::new(vec![b(1, 1, 1, 3)], CfRule::DataBar { color: [1, 2, 3], min: ScalePoint::Number(0.0), max: ScalePoint::Max }, CellStyle::default()),
            CondFormat::new(vec![b(0, 1, 1, 3)], CfRule::Formula("$B2>COUNT($B$2:$B$4)".into()), CellStyle { italic: true, ..CellStyle::default() }),
            CondFormat::new(vec![b(1, 1, 1, 3)], CfRule::Average { above: false, equal: true, std_dev: 0 }, red),
            CondFormat::new(vec![b(1, 1, 1, 3)], CfRule::CellValue { compare: Compare::Between, formula1: "1".into(), formula2: "6".into() }, red),
        ];
        wb.set_sheet_rules("Sheet1", rules.clone()).unwrap();

        let dir = scratch("rules_xlsx");
        let path = dir.join("rules.xlsx");
        save(&wb, "Sheet1", &path, ExportMode::Raw).unwrap();
        let raw = unzipped(&path);
        assert!(raw.contains("<row r=\"3\" hidden=\"1\">"), "filtered row with cells");
        assert!(raw.contains("<row r=\"10\" hidden=\"1\"/>"), "hidden row without cells");
        assert!(raw.contains("_xlfn.STDEV.S"));
        assert!(raw.contains("_xlnm._FilterDatabase"));
        assert!(raw.contains("<dxfs count=\"3\">"), "shared styles are written once");

        let loaded = load(&path, &ParseRules::default()).unwrap();
        assert!(loaded.notes.is_empty(), "{:?}", loaded.notes);
        let back = loaded.workbook.sheet_rules("Sheet1").unwrap().clone();
        assert_eq!(back, rules);
        assert!(loaded.workbook.row_hidden("Sheet1", 2));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn notes_and_protection_round_trip_through_xlsx() {
        use crate::model::protection::*;
        use crate::model::rules::*;
        let mut wb = Workbook::new();
        wb.set_cell_text("Sheet1", 0, 0, "Price").unwrap();
        wb.set_cell_text("Sheet1", 1, 0, "4").unwrap();
        wb.set_cell_text("Sheet1", 1, 1, "=B1*2").unwrap();
        wb.add_sheet("Other").unwrap();
        wb.add_table_with_columns("T", "Other", Bounds { c0: 0, r0: 0, c1: 0, r1: 1 }, vec!["Col".into()], false).unwrap();
        let b = |c0, r0, c1, r1| Bounds { c0, r0, c1, r1 };
        let mut rules = SheetRules::default();
        rules.notes.insert((0, 0), Note { text: "Gross price\nin <EUR> & \"cents\"".into(), author: String::new() });
        rules.notes.insert((3, 7), Note { text: "Empty cell".into(), author: "Ann".into() });
        rules.unlocked = vec![b(1, 0, 1, 0), b(4, 0, 5, 20)];
        rules.hidden_formulas = vec![b(1, 1, 1, 1)];
        wb.set_sheet_rules("Sheet1", rules.clone()).unwrap();
        let other = SheetRules { notes: [((0, 1), Note { text: "beside a table".into(), author: String::new() })].into(), ..SheetRules::default() };
        wb.set_sheet_rules("Other", other.clone()).unwrap();
        let protection = SheetProtection {
            password: Some(PasswordHash::with_salt("pw", vec![9; 16], 1000)),
            allow: Allow { sort: true, auto_filter: true, ..Allow::default() },
        };
        wb.set_sheet_protection("Sheet1", Some(protection.clone())).unwrap();
        let lock = WorkbookProtection { password: Some(PasswordHash::Legacy(legacy_hash("book"))) };
        wb.set_structure_lock(Some(lock.clone()));

        let dir = scratch("review_xlsx");
        let path = dir.join("review.xlsx");
        save(&wb, "Sheet1", &path, ExportMode::Raw).unwrap();
        let raw = unzipped(&path);
        assert!(raw.contains("<c r=\"B1\" s=\"1\">"), "unlocked cell format");
        assert!(raw.contains("<c r=\"B2\" s=\"2\">"), "hidden formula format");
        assert!(raw.contains("<legacyDrawing r:id=\"rId3\"/><tableParts"), "drawing before tables");
        assert!(raw.contains("Target=\"../comments2.xml\""));
        assert!(raw.contains("<workbookProtection workbookPassword="));

        let loaded = load(&path, &ParseRules::default()).unwrap();
        assert!(loaded.notes.is_empty(), "{:?}", loaded.notes);
        let w = &loaded.workbook;
        assert_eq!(w.sheet_rules("Sheet1").unwrap(), &rules);
        assert_eq!(w.sheet_rules("Other").unwrap(), &other);
        assert_eq!(w.sheet_protection("Sheet1"), Some(&protection));
        assert_eq!(w.sheet_protection("Other"), None);
        assert_eq!(w.structure_lock(), Some(&lock));
        assert!(lock.password.unwrap().verify("book").unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dynamic_arrays_in_ods_and_text_exports() {
        let dir = scratch("spill_ods");
        let path = dir.join("spill.ods");
        save(&spilling_book(), "Sheet1", &path, ExportMode::Raw).unwrap();
        let raw = unzipped(&path);
        assert!(raw.contains("table:number-matrix-columns-spanned=\"2\" table:number-matrix-rows-spanned=\"3\""));
        assert!(raw.contains("SUM([.A1:.B3])"));
        let back = load(&path, &ParseRules::default()).unwrap().workbook;
        assert_eq!(back.value("Sheet1", 1, 2), Value::Number(6.0));
        assert_eq!(back.value("Sheet1", 3, 0), Value::Number(21.0));

        let csv = export_sheet_delimited(&spilling_book(), "Sheet1", ExportMode::Evaluated, ',').unwrap();
        assert_eq!(csv, "1,2,,21,6\n3,4,,,\n5,6,,,");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn values_only_export() {
        let dir = scratch("values");
        let original = showcase();
        let path = dir.join("values.xlsx");
        let saved = save(&original, "Sheet1", &path, ExportMode::Evaluated).unwrap();
        assert!(!saved.complete, "an export does not count as saving the workbook");
        let back = load_workbook_from_file(&path).unwrap();
        assert_eq!(back.input("Sheet1", 0, 1), &CellInput::Number(0.1 + 0.2 + 2.0));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn formats_that_cannot_be_written() {
        let dir = scratch("refuse");
        let mut wb = Workbook::new();
        assert!(save(&wb, "Sheet1", &dir.join("old.xls"), ExportMode::Raw).unwrap_err().contains(".xlsx"));
        assert!(save(&wb, "Sheet1", &dir.join("data.bin"), ExportMode::Raw).is_err());
        assert!(save(&wb, "Sheet1", &dir.join("data.sqlite"), ExportMode::Raw).is_err());
        // Macro-enabled files save fine, unless macros would be lost.
        assert!(save(&wb, "Sheet1", &dir.join("ok.xlsm"), ExportMode::Raw).unwrap().complete);
        wb.set_has_macros(true);
        let err = save(&wb, "Sheet1", &dir.join("macro.xlsm"), ExportMode::Raw).unwrap_err();
        assert!(err.contains("macros"));
        assert!(!dir.join("macro.xlsm").exists(), "nothing written");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delimited_saves() {
        let dir = scratch("delimited");
        let mut wb = showcase();
        let saved = save(&wb, "Sheet1", &dir.join("one.tsv"), ExportMode::Raw).unwrap();
        assert!(!saved.complete, "several sheets do not fit in a TSV");
        assert!(saved.notes[0].contains("one sheet"));
        wb.remove_sheet("Data & Notes").unwrap();
        wb.set_sheet_visibility("Secret", Visibility::Visible).unwrap();
        wb.remove_sheet("Secret").unwrap();
        let path = dir.join("only.tsv");
        assert!(save(&wb, "Sheet1", &path, ExportMode::Raw).unwrap().complete);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("007\t0.30000000000000004\tTRUE\t\"a<b & \"\"c\"\"  spaced\""));
        let back = load_workbook_from_file(&path).unwrap();
        assert_eq!(back.input("Sheet1", 1, 0), &CellInput::Number(0.1 + 0.2));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn json_files() {
        let dir = scratch("json");
        let path = dir.join("orders.json");
        fs::write(&path, "\u{FEFF}[{\"id\":\"00123\",\"qty\":3}]").unwrap();
        let wb = load_workbook_from_file(&path).unwrap();
        assert_eq!(wb.value("Sheet1", 0, 1), Value::Text("00123".into()));
        let out = dir.join("out.json");
        assert!(!save(&wb, "Sheet1", &out, ExportMode::Raw).unwrap().complete);
        assert_eq!(fs::read_to_string(&out).unwrap(), "[{\"id\":\"00123\",\"qty\":3}]");
        let _ = fs::remove_dir_all(&dir);
    }

    /// The "Excel mangling" cases: none of these may change.
    #[test]
    fn smart_import_never_mangles() {
        let dir = scratch("mangle");
        let path = dir.join("export.csv");
        // A European Excel export: BOM, sep line, semicolons, CRLF mixed with LF.
        let content = "\u{FEFF}sep=;\r\nid;size;part;gene;price;phone;card\r\n00123;10-12;3/4;SEPT2;1,5;+44 20 7946 0958;4111111111111111\n007;1/2;MAR1;1-1;2,25;0612345678;12345678901234567";
        fs::write(&path, content).unwrap();
        let comma = ParseRules { decimal_comma: true, ..ParseRules::default() };
        let loaded = load(&path, &comma).unwrap();
        let wb = &loaded.workbook;
        let t = |c, r| wb.input("Sheet1", c, r).clone();
        assert_eq!(t(0, 0), CellInput::Text("id".into()), "the sep= line is not data");
        for (c, r, expected) in [
            (0, 1, "00123"), (1, 1, "10-12"), (2, 1, "3/4"), (3, 1, "SEPT2"), (5, 1, "+44 20 7946 0958"),
            (6, 1, "4111111111111111"), (0, 2, "007"), (1, 2, "1/2"), (2, 2, "MAR1"), (3, 2, "1-1"),
            (5, 2, "0612345678"), (6, 2, "12345678901234567"),
        ] {
            assert_eq!(t(c, r), CellInput::Text(expected.into()), "{} must stay as typed", expected);
        }
        // Decimal commas are numbers when the file uses semicolons and the user wants commas.
        assert_eq!(t(4, 1), CellInput::Number(1.5));
        assert_eq!(t(4, 2), CellInput::Number(2.25));

        // The same file, comma-delimited, never reads "1,5" as a number.
        let path2 = dir.join("comma.csv");
        fs::write(&path2, "a,\"1,5\"\r\n").unwrap();
        let wb2 = load_workbook_from_file_with(&path2, &comma).unwrap();
        assert_eq!(wb2.input("Sheet1", 1, 0), &CellInput::Text("1,5".into()));

        // Windows-1252 from old Excel, with a note.
        let path3 = dir.join("ansi.csv");
        fs::write(&path3, b"name,city\nJos\xE9,M\xFCnchen\n").unwrap();
        let loaded = load(&path3, &ParseRules::default()).unwrap();
        assert_eq!(loaded.workbook.value("Sheet1", 1, 1), Value::Text("München".into()));
        assert!(loaded.notes.iter().any(|n| n.contains("Windows")));

        // UTF-16 tab-separated ("Unicode Text" from Excel).
        let path4 = dir.join("unicode.txt");
        let bytes: Vec<u8> = [0xFF, 0xFE].into_iter().chain("id\tname\r\n0042\tZoë".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        fs::write(&path4, bytes).unwrap();
        let wb4 = load_workbook_from_file(&path4).unwrap();
        assert_eq!(wb4.input("Sheet1", 0, 1), &CellInput::Text("0042".into()));
        assert_eq!(wb4.value("Sheet1", 1, 1), Value::Text("Zoë".into()));

        // Non-ASCII CSV gets a BOM so Excel reads it correctly.
        let out = dir.join("out.csv");
        save(&loaded.workbook, "Sheet1", &out, ExportMode::Raw).unwrap();
        assert_eq!(&fs::read(&out).unwrap()[..3], &[0xEF, 0xBB, 0xBF]);
        let _ = fs::remove_dir_all(&dir);
    }
}
