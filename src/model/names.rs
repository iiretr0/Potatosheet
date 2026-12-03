//! Defined names (`TaxRate`, `Sales_2026`) and Excel tables (`Sales[Amount]`).
//!
//! Both are resolved by the workbook when a formula is stored ("binding"):
//! the formula keeps its text, and the dependency graph and evaluator see the
//! cells the name or table reference stands for.

use crate::formula::ast::Bounds;
use crate::formula::value::ErrorKind;
use crate::model::address::parse_a1;
use crate::model::cell::Formula;
use crate::model::deps::SheetId;

/// A name and what it refers to. `scope: None` is workbook-wide; a sheet
/// scope makes the name visible only to formulas on that sheet (and lets
/// several sheets each have their own `Total`).
#[derive(Debug, Clone)]
pub(crate) struct DefinedName {
    pub(crate) name: String,
    pub(crate) scope: Option<SheetId>,
    /// Refers-to formula, with every reference sheet-qualified.
    pub(crate) formula: Formula,
}

/// A defined name as shown to users.
#[derive(Debug, Clone, PartialEq)]
pub struct NameInfo {
    pub name: String,
    /// Sheet the name belongs to; `None` for workbook-wide names.
    pub scope: Option<String>,
    /// What it refers to, without the leading `=`.
    pub refers_to: String,
}

/// An Excel table: a block with a header row, named columns, and optionally
/// a totals row at the bottom.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Table {
    pub(crate) name: String,
    pub(crate) sheet: SheetId,
    /// Header row through the last row (totals included).
    pub(crate) bounds: Bounds,
    pub(crate) columns: Vec<String>,
    pub(crate) totals_row: bool,
}

/// A table as shown to users and file writers.
#[derive(Debug, Clone, PartialEq)]
pub struct TableInfo {
    pub name: String,
    pub sheet: String,
    pub bounds: Bounds,
    pub columns: Vec<String>,
    pub totals_row: bool,
}

/// Excel's naming rules: starts with a letter, `_` or `\`; then letters,
/// digits, `_`, `.` or `\`; at most 255 characters; and not something that
/// reads as a cell (`A1`, `R1C1`, `R`, `C`) or a logical value.
pub fn validate_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err("A name cannot be empty".to_string());
    };
    if name.chars().count() > 255 {
        return Err("A name can be at most 255 characters".to_string());
    }
    if !(first.is_alphabetic() || first == '_' || first == '\\') {
        return Err(format!("A name must start with a letter or underscore (not '{}')", first));
    }
    if let Some(bad) = chars.find(|c| !(c.is_alphanumeric() || matches!(c, '_' | '.' | '\\'))) {
        let shown = if bad == ' ' { "a space".to_string() } else { format!("'{}'", bad) };
        return Err(format!("A name cannot contain {} (use _ instead)", shown));
    }
    let upper = name.to_ascii_uppercase();
    let looks_r1c1 = |s: &str| {
        let Some(rest) = s.strip_prefix('R') else { return false };
        let digits_end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        let rest = &rest[digits_end..];
        rest.is_empty() || rest.strip_prefix('C').is_some_and(|d| d.chars().all(|c| c.is_ascii_digit()))
    };
    if upper == "C" || looks_r1c1(&upper) || parse_a1(name).is_some() {
        return Err(format!("'{}' looks like a cell reference and cannot be a name", name));
    }
    if upper == "TRUE" || upper == "FALSE" {
        return Err(format!("'{}' cannot be a name", name));
    }
    Ok(name.to_string())
}

/// The parts of a structured reference's specifier.
#[derive(Debug, Clone, PartialEq)]
struct Spec {
    all: bool,
    data: bool,
    headers: bool,
    totals: bool,
    this_row: bool,
    /// First and last column names, if columns were named.
    columns: Option<(String, String)>,
}

/// Remove Excel's `'` escapes from a column name: `Price '[USD']` → `Price [USD]`.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\'' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out.trim().to_string()
}

/// Split `[a],[b]:[c]` into its bracketed items and the separator before each.
fn bracket_items(s: &str) -> Result<Vec<(char, String)>, ErrorKind> {
    let mut items = Vec::new();
    let mut sep = ',';
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '[' => {
                let mut item = String::new();
                loop {
                    match chars.next() {
                        None => return Err(ErrorKind::Ref),
                        Some('\'') => {
                            item.push('\'');
                            if let Some(n) = chars.next() {
                                item.push(n);
                            }
                        }
                        Some(']') => break,
                        Some(other) => item.push(other),
                    }
                }
                items.push((sep, item));
                sep = ',';
            }
            ',' | ':' => sep = c,
            c if c.is_whitespace() => {}
            _ => return Err(ErrorKind::Ref),
        }
    }
    Ok(items)
}

fn parse_spec(raw: &str) -> Result<Spec, ErrorKind> {
    let mut spec = Spec { all: false, data: false, headers: false, totals: false, this_row: false, columns: None };
    let mut raw = raw.trim();
    if let Some(rest) = raw.strip_prefix('@') {
        spec.this_row = true;
        raw = rest.trim();
    }
    // `Table[Col]` / `[@Col]` / `Table[#Data]`: a single unbracketed item.
    let items: Vec<(char, String)> = if raw.is_empty() {
        Vec::new()
    } else if raw.starts_with('[') {
        bracket_items(raw)?
    } else {
        vec![(',', raw.to_string())]
    };

    let mut columns: Vec<(char, String)> = Vec::new();
    for (sep, item) in items {
        let text = unescape(&item);
        match text.to_ascii_lowercase().as_str() {
            "#all" => spec.all = true,
            "#data" => spec.data = true,
            "#headers" => spec.headers = true,
            "#totals" => spec.totals = true,
            "#this row" => spec.this_row = true,
            t if t.starts_with('#') => return Err(ErrorKind::Ref),
            _ => columns.push((sep, text)),
        }
    }
    spec.columns = match columns.as_slice() {
        [] => None,
        [(_, one)] => Some((one.clone(), one.clone())),
        [(_, first), (':', last)] => Some((first.clone(), last.clone())),
        _ => return Err(ErrorKind::Ref),
    };
    Ok(spec)
}

impl Table {
    pub(crate) fn info(&self, sheet_name: &str) -> TableInfo {
        TableInfo {
            name: self.name.clone(),
            sheet: sheet_name.to_string(),
            bounds: self.bounds,
            columns: self.columns.clone(),
            totals_row: self.totals_row,
        }
    }

    /// Rows of data (between the header and any totals row).
    pub(crate) fn data_rows(&self) -> (u32, u32) {
        let last = if self.totals_row { self.bounds.r1 - 1 } else { self.bounds.r1 };
        (self.bounds.r0 + 1, last)
    }

    fn column_index(&self, name: &str) -> Option<u32> {
        self.columns.iter().position(|c| c.eq_ignore_ascii_case(name)).map(|i| i as u32)
    }

    /// The cells a structured reference such as `[#Data],[Qty]` covers.
    /// `formula_row` is the row of the formula, for `@` / `#This Row`.
    pub(crate) fn resolve(&self, raw_spec: &str, formula_row: u32) -> Result<Bounds, ErrorKind> {
        let spec = parse_spec(raw_spec)?;
        let (data_first, data_last) = self.data_rows();
        if data_last < data_first {
            return Err(ErrorKind::Ref);
        }
        let header = self.bounds.r0;
        let (r0, r1) = if spec.this_row {
            if spec.all || spec.data || spec.headers || spec.totals {
                return Err(ErrorKind::Ref);
            }
            if !(data_first..=data_last).contains(&formula_row) {
                return Err(ErrorKind::Value);
            }
            (formula_row, formula_row)
        } else {
            match (spec.all, spec.headers, spec.data, spec.totals) {
                (true, ..) => (header, self.bounds.r1),
                (false, true, true, false) => (header, data_last),
                (false, false, true, true) | (false, false, false, true) if !self.totals_row => {
                    return Err(ErrorKind::Ref);
                }
                (false, false, true, true) => (data_first, self.bounds.r1),
                (false, false, false, true) => (self.bounds.r1, self.bounds.r1),
                (false, true, false, false) => (header, header),
                (false, false, _, false) => (data_first, data_last),
                _ => return Err(ErrorKind::Ref),
            }
        };
        let (c0, c1) = match &spec.columns {
            None => (self.bounds.c0, self.bounds.c1),
            Some((first, last)) => {
                let a = self.column_index(first).ok_or(ErrorKind::Ref)?;
                let b = self.column_index(last).ok_or(ErrorKind::Ref)?;
                (self.bounds.c0 + a.min(b), self.bounds.c0 + a.max(b))
            }
        };
        Ok(Bounds { c0, r0, c1, r1 })
    }
}

/// Column names from header texts: blanks become `Column3`, repeats get a
/// number (`Qty`, `Qty2`), as Excel does.
pub(crate) fn unique_columns(headers: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(headers.len());
    for (i, h) in headers.iter().enumerate() {
        let base = if h.trim().is_empty() { format!("Column{}", i + 1) } else { h.trim().to_string() };
        let mut candidate = base.clone();
        let mut n = 2;
        while out.iter().any(|c| c.eq_ignore_ascii_case(&candidate)) {
            candidate = format!("{}{}", base, n);
            n += 1;
        }
        out.push(candidate);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(totals: bool) -> Table {
        // Header in row 2 (index 1), columns B:D, data rows 3..=6, totals in 7 if any.
        Table {
            name: "Sales".into(),
            sheet: 0,
            bounds: Bounds { c0: 1, r0: 1, c1: 3, r1: if totals { 6 } else { 5 } },
            columns: vec!["Item".into(), "Qty".into(), "Unit Price".into()],
            totals_row: totals,
        }
    }

    fn b(c0: u32, r0: u32, c1: u32, r1: u32) -> Bounds {
        Bounds { c0, r0, c1, r1 }
    }

    #[test]
    fn names_follow_excel_rules() {
        for ok in ["TaxRate", "_total", "Sales.2026", "\\path", "Ümsatz", "ABC", "R1C1X", "XFE1"] {
            assert!(validate_name(ok).is_ok(), "{} should be valid", ok);
        }
        for bad in ["", "1abc", "Tax Rate", "A1", "xfd1048576", "R1C1", "R", "c", "rc", "R5", "TRUE", "a-b"] {
            assert!(validate_name(bad).is_err(), "{} should be rejected", bad);
        }
        assert!(validate_name("Tax Rate").unwrap_err().contains("space"));
    }

    #[test]
    fn structured_specs() {
        let t = table(false);
        assert_eq!(t.resolve("", 0), Ok(b(1, 2, 3, 5)));
        assert_eq!(t.resolve("Qty", 0), Ok(b(2, 2, 2, 5)));
        assert_eq!(t.resolve("qty", 0), Ok(b(2, 2, 2, 5)));
        assert_eq!(t.resolve("#All", 0), Ok(b(1, 1, 3, 5)));
        assert_eq!(t.resolve("#Headers", 0), Ok(b(1, 1, 3, 1)));
        assert_eq!(t.resolve("[#Headers],[Qty]", 0), Ok(b(2, 1, 2, 1)));
        assert_eq!(t.resolve("[#Headers],[#Data]", 0), Ok(b(1, 1, 3, 5)));
        assert_eq!(t.resolve("[Qty]:[Unit Price]", 0), Ok(b(2, 2, 3, 5)));
        assert_eq!(t.resolve("[Unit Price]:[Item]", 0), Ok(b(1, 2, 3, 5)));
        assert_eq!(t.resolve("@Qty", 3), Ok(b(2, 3, 2, 3)));
        assert_eq!(t.resolve("@[Unit Price]", 4), Ok(b(3, 4, 3, 4)));
        assert_eq!(t.resolve("[#This Row],[Qty]", 2), Ok(b(2, 2, 2, 2)));
        assert_eq!(t.resolve("@", 2), Ok(b(1, 2, 3, 2)));
        // Outside the data rows, "this row" has no meaning.
        assert_eq!(t.resolve("@Qty", 1), Err(ErrorKind::Value));
        assert_eq!(t.resolve("Nope", 0), Err(ErrorKind::Ref));
        assert_eq!(t.resolve("#Totals", 0), Err(ErrorKind::Ref));
        assert_eq!(t.resolve("#Bogus", 0), Err(ErrorKind::Ref));

        let t = table(true);
        assert_eq!(t.resolve("", 0), Ok(b(1, 2, 3, 5)));
        assert_eq!(t.resolve("#Totals", 0), Ok(b(1, 6, 3, 6)));
        assert_eq!(t.resolve("[#Data],[#Totals]", 0), Ok(b(1, 2, 3, 6)));
        assert_eq!(t.resolve("[#Totals],[Qty]", 0), Ok(b(2, 6, 2, 6)));
    }

    #[test]
    fn escaped_column_names() {
        let mut t = table(false);
        t.columns[2] = "Price [USD]".into();
        assert_eq!(t.resolve("Price '[USD']", 0), Ok(b(3, 2, 3, 5)));
        assert_eq!(t.resolve("[Price '[USD']]", 0), Ok(b(3, 2, 3, 5)));
    }

    #[test]
    fn header_cleanup() {
        let cols = unique_columns(&["Qty".into(), "".into(), "qty".into(), "Qty".into()]);
        assert_eq!(cols, vec!["Qty", "Column2", "qty2", "Qty3"]);
    }
}
