//! JSON tables: import and export.
//!
//! Reading accepts the shapes data usually comes in:
//! * `[{"id": "007", "qty": 2}, …]`: records; keys become the header row;
//! * `[["id", "qty"], ["007", 2]]`: rows;
//! * `{"Orders": [...], "Items": [...]}`: one sheet per key.
//!
//! JSON says what is text and what is a number, so nothing is guessed:
//! `"007"` stays text. Whole numbers too long for exact storage (over 15
//! digits) are kept as text rather than rounded.
//!
//! Writing produces records keyed by the first row (one sheet), or an
//! object of sheets.

use std::fmt::Write as _;

use crate::formula::ast::Bounds;
use crate::formula::value::{Value, SIGNIFICANT_DIGITS};
use crate::model::workbook::validate_sheet_name;
use crate::model::{CellInput, Workbook};

/// Nesting deeper than this is refused rather than risking a stack overflow.
const MAX_DEPTH: usize = 256;

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    /// The number exactly as written, so precision is never lost.
    Number(String),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

struct Parser<'a> {
    src: &'a [u8],
    text: &'a str,
    pos: usize,
}

impl Parser<'_> {
    fn error<T>(&self, what: &str) -> Result<T, String> {
        let line = self.text[..self.pos.min(self.text.len())].matches('\n').count() + 1;
        Err(format!("JSON: {} (line {})", what, line))
    }

    fn ws(&mut self) {
        while self.pos < self.src.len() && matches!(self.src[self.pos], b' ' | b'\t' | b'\n' | b'\r') {
            self.pos += 1;
        }
    }

    fn eat(&mut self, lit: &str) -> bool {
        if self.src[self.pos..].starts_with(lit.as_bytes()) {
            self.pos += lit.len();
            true
        } else {
            false
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > MAX_DEPTH {
            return self.error("nested too deeply");
        }
        self.ws();
        let Some(&b) = self.src.get(self.pos) else {
            return self.error("unexpected end");
        };
        match b {
            b'{' => {
                self.pos += 1;
                let mut fields = Vec::new();
                self.ws();
                if self.eat("}") {
                    return Ok(Json::Object(fields));
                }
                loop {
                    self.ws();
                    if self.src.get(self.pos) != Some(&b'"') {
                        return self.error("expected a quoted key");
                    }
                    let key = self.string()?;
                    self.ws();
                    if !self.eat(":") {
                        return self.error("expected ':'");
                    }
                    let v = self.value(depth + 1)?;
                    fields.push((key, v));
                    self.ws();
                    if self.eat(",") {
                        continue;
                    }
                    if self.eat("}") {
                        return Ok(Json::Object(fields));
                    }
                    return self.error("expected ',' or '}'");
                }
            }
            b'[' => {
                self.pos += 1;
                let mut items = Vec::new();
                self.ws();
                if self.eat("]") {
                    return Ok(Json::Array(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.ws();
                    if self.eat(",") {
                        continue;
                    }
                    if self.eat("]") {
                        return Ok(Json::Array(items));
                    }
                    return self.error("expected ',' or ']'");
                }
            }
            b'"' => self.string().map(Json::String),
            b't' if self.eat("true") => Ok(Json::Bool(true)),
            b'f' if self.eat("false") => Ok(Json::Bool(false)),
            b'n' if self.eat("null") => Ok(Json::Null),
            b'-' | b'0'..=b'9' => {
                let start = self.pos;
                self.pos += 1;
                while self.pos < self.src.len() && matches!(self.src[self.pos], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-') {
                    self.pos += 1;
                }
                let s = &self.text[start..self.pos];
                if s.parse::<f64>().is_err() {
                    return self.error(&format!("'{}' is not a number", s));
                }
                Ok(Json::Number(s.to_string()))
            }
            _ => self.error("unexpected character"),
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let digits = self.text.get(self.pos..self.pos + 4).unwrap_or("");
        match u32::from_str_radix(digits, 16) {
            Ok(v) if digits.len() == 4 => {
                self.pos += 4;
                Ok(v)
            }
            _ => self.error("bad \\u escape"),
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.pos += 1; // opening quote
        let mut out = String::new();
        loop {
            let start = self.pos;
            while self.pos < self.src.len() && !matches!(self.src[self.pos], b'"' | b'\\') {
                self.pos += 1;
            }
            out.push_str(&self.text[start..self.pos]);
            match self.src.get(self.pos) {
                None => return self.error("a string is never closed"),
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(out);
                }
                _ => {
                    self.pos += 1;
                    let Some(&e) = self.src.get(self.pos) else {
                        return self.error("a string is never closed");
                    };
                    self.pos += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&hi) && self.eat("\\u") {
                                let lo = self.hex4()?;
                                0x10000 + ((hi - 0xD800) << 10) + (lo.wrapping_sub(0xDC00) & 0x3FF)
                            } else {
                                hi
                            };
                            out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                        }
                        _ => return self.error("unknown escape"),
                    }
                }
            }
        }
    }
}

pub fn parse(text: &str) -> Result<Json, String> {
    let mut p = Parser { src: text.as_bytes(), text, pos: 0 };
    let v = p.value(0)?;
    p.ws();
    if p.pos != p.src.len() {
        return p.error("extra text after the data");
    }
    Ok(v)
}

/// Compact JSON text (nested values stored in a cell).
pub fn to_text(v: &Json) -> String {
    let mut out = String::new();
    write_json(v, &mut out);
    out
}

fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_json(v: &Json, out: &mut String) {
    match v {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Number(n) => out.push_str(n),
        Json::String(s) => write_string(s, out),
        Json::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Json::Object(fields) => {
            out.push('{');
            for (i, (k, item)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(k, out);
                out.push(':');
                write_json(item, out);
            }
            out.push('}');
        }
    }
}

/// A JSON value as cell input, never guessing types.
fn to_input(v: &Json) -> CellInput {
    match v {
        Json::Null => CellInput::Empty,
        Json::Bool(b) => CellInput::Bool(*b),
        Json::String(s) if s.is_empty() => CellInput::Empty,
        Json::String(s) => CellInput::Text(s.clone()),
        Json::Number(raw) => {
            let mantissa = raw.trim_start_matches('-').split(['e', 'E']).next().unwrap_or("");
            let digits = mantissa.replace('.', "");
            let significant = digits.trim_start_matches('0').trim_end_matches('0').len();
            let is_integer = !raw.contains(['.', 'e', 'E']);
            match raw.parse::<f64>() {
                Ok(n) if n.is_finite() && !(is_integer && significant > SIGNIFICANT_DIGITS) => CellInput::Number(n),
                _ => CellInput::Text(raw.clone()),
            }
        }
        nested => CellInput::Text(to_text(nested)),
    }
}

/// Cells for one sheet from records, rows, or a list of plain values.
fn table_cells(v: &Json) -> Vec<(u32, u32, CellInput)> {
    let mut cells = Vec::new();
    let items: &[Json] = match v {
        Json::Array(items) => items,
        single @ Json::Object(_) => std::slice::from_ref(single),
        other => {
            cells.push((0, 0, to_input(other)));
            return cells;
        }
    };
    let records = items.iter().any(|i| matches!(i, Json::Object(_)));
    if records {
        let mut keys: Vec<String> = Vec::new();
        for item in items {
            if let Json::Object(fields) = item {
                for (k, _) in fields {
                    if !keys.contains(k) {
                        keys.push(k.clone());
                    }
                }
            }
        }
        for (c, k) in keys.iter().enumerate() {
            cells.push((c as u32, 0, CellInput::Text(k.clone())));
        }
        for (r, item) in items.iter().enumerate() {
            let row = r as u32 + 1;
            match item {
                Json::Object(fields) => {
                    for (k, val) in fields {
                        let c = keys.iter().position(|x| x == k).unwrap_or(0);
                        cells.push((c as u32, row, to_input(val)));
                    }
                }
                other => cells.push((0, row, to_input(other))),
            }
        }
    } else {
        for (r, item) in items.iter().enumerate() {
            match item {
                Json::Array(row) => {
                    for (c, val) in row.iter().enumerate() {
                        cells.push((c as u32, r as u32, to_input(val)));
                    }
                }
                other => cells.push((0, r as u32, to_input(other))),
            }
        }
    }
    cells.retain(|(_, _, i)| *i != CellInput::Empty);
    cells
}

/// A usable sheet name from any JSON key.
fn sheet_name_for(key: &str, taken: &[String]) -> String {
    let cleaned: String = key.chars().map(|c| if ":\\/?*[]".contains(c) { '_' } else { c }).collect();
    let cleaned: String = cleaned.trim().trim_matches('\'').chars().take(28).collect();
    let base = validate_sheet_name(&cleaned).unwrap_or_else(|_| "Sheet".to_string());
    let mut name = base.clone();
    let mut n = 2;
    while taken.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
        name = format!("{} {}", base, n);
        n += 1;
    }
    name
}

/// Build a workbook from JSON text.
pub fn import(text: &str) -> Result<Workbook, String> {
    let json = parse(text.trim_start_matches('\u{FEFF}'))?;
    let mut wb = Workbook::empty();
    // An object whose values are all arrays is a set of sheets.
    if let Json::Object(fields) = &json
        && !fields.is_empty()
        && fields.iter().all(|(_, v)| matches!(v, Json::Array(_)))
    {
        let mut taken = Vec::new();
        let mut contents = Vec::new();
        for (key, v) in fields {
            let name = sheet_name_for(key, &taken);
            wb.add_sheet(&name)?;
            taken.push(name.clone());
            contents.push((name, table_cells(v)));
        }
        for (name, cells) in contents {
            wb.set_cells(&name, cells)?;
        }
        return Ok(wb);
    }
    wb.add_sheet("Sheet1")?;
    wb.set_cells("Sheet1", table_cells(&json))?;
    Ok(wb)
}

fn value_json(v: &Value) -> Json {
    match v {
        Value::Empty => Json::Null,
        Value::Number(n) => {
            let text = if n.fract() == 0.0 && n.abs() < 9.007e15 { format!("{}", *n as i64) } else { format!("{}", n) };
            Json::Number(text)
        }
        Value::Text(s) => Json::String(s.clone()),
        Value::Bool(b) => Json::Bool(*b),
        Value::Error(e) => Json::String(e.code().to_string()),
    }
}

/// A sheet as records keyed by its first row (calculated values).
fn sheet_records(wb: &Workbook, sheet: &str) -> Json {
    // A sheet with nothing below its header row has no records.
    let Some((max_c, max_r)) = wb.used_extent(sheet).filter(|&(_, r)| r > 0) else {
        return Json::Array(Vec::new());
    };
    let headers: Vec<String> = (0..=max_c).map(|c| wb.value(sheet, c, 0).display()).collect();
    let keys = crate::model::names::unique_columns(&headers);
    let filled = wb.get_sheet(sheet).map(|s| s.cells_in(Bounds { c0: 0, r0: 1, c1: max_c, r1: max_r })).unwrap_or_default();
    let mut records = Vec::new();
    let mut i = 0;
    for row in 1..=max_r {
        if !filled[i..].first().is_some_and(|&(_, r)| r == row) {
            continue; // skip empty rows
        }
        while i < filled.len() && filled[i].1 == row {
            i += 1;
        }
        let fields = keys.iter().enumerate().map(|(c, k)| (k.clone(), value_json(&wb.value(sheet, c as u32, row)))).collect();
        records.push(Json::Object(fields));
    }
    Json::Array(records)
}

/// The workbook as JSON: records for one sheet, an object of sheets for several.
pub fn export(wb: &Workbook) -> String {
    let sheets = wb.sheet_names();
    let json = if sheets.len() == 1 {
        sheet_records(wb, &sheets[0])
    } else {
        Json::Object(sheets.iter().map(|s| (s.clone(), sheet_records(wb, s))).collect())
    };
    to_text(&json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json() {
        let v = parse(r#" {"a": [1, -2.5e3, true, null, "x\"é😀"], "b": {}} "#).unwrap();
        assert_eq!(
            v,
            Json::Object(vec![
                (
                    "a".into(),
                    Json::Array(vec![
                        Json::Number("1".into()),
                        Json::Number("-2.5e3".into()),
                        Json::Bool(true),
                        Json::Null,
                        Json::String("x\"é😀".into()),
                    ])
                ),
                ("b".into(), Json::Object(vec![])),
            ])
        );
        assert!(parse("[1,]").is_err());
        assert!(parse("{\"a\" 1}").is_err());
        assert!(parse("[1] x").is_err());
        assert!(parse(&"[".repeat(1000)).is_err());
        assert!(parse("\"open").unwrap_err().contains("closed"));
    }

    #[test]
    fn records_import_without_guessing() {
        let wb = import(r#"[{"id":"007","qty":2,"card":12345678901234567890,"note":null},{"id":"010","extra":{"a":1}}]"#).unwrap();
        let v = |c, r| wb.value("Sheet1", c, r);
        assert_eq!(v(0, 0), Value::Text("id".into()));
        assert_eq!(v(4, 0), Value::Text("extra".into()));
        assert_eq!(v(0, 1), Value::Text("007".into()));
        assert_eq!(v(1, 1), Value::Number(2.0));
        assert_eq!(v(2, 1), Value::Text("12345678901234567890".into()), "too long for a double: kept exact");
        assert_eq!(v(3, 1), Value::Empty);
        assert_eq!(v(4, 2), Value::Text("{\"a\":1}".into()));
    }

    #[test]
    fn rows_and_sheets() {
        let wb = import(r#"{"Orders":[["id","n"],["a",1.5]],"Bad/Name":[[1]]}"#).unwrap();
        assert_eq!(wb.sheet_names(), vec!["Orders", "Bad_Name"]);
        assert_eq!(wb.value("Orders", 1, 1), Value::Number(1.5));
        let wb = import("[1, \"two\", false]").unwrap();
        assert_eq!(wb.value("Sheet1", 0, 2), Value::Bool(false));
    }

    #[test]
    fn export_round_trip() {
        let mut wb = Workbook::new();
        for (c, r, t) in [(0, 0, "id"), (1, 0, "total"), (0, 1, "007"), (1, 1, "=2*3"), (0, 3, "x"), (1, 3, "=1/0")] {
            wb.set_cell_text("Sheet1", c, r, t).unwrap();
        }
        let text = export(&wb);
        assert_eq!(text, r##"[{"id":"007","total":6},{"id":"x","total":"#DIV/0!"}]"##);
        let mut header_only = Workbook::new();
        header_only.set_cell_text("Sheet1", 0, 0, "id").unwrap();
        assert_eq!(export(&header_only), "[]");
        assert_eq!(export(&Workbook::new()), "[]");
        let back = import(&text).unwrap();
        assert_eq!(back.value("Sheet1", 0, 1), Value::Text("007".into()));
        assert_eq!(back.value("Sheet1", 1, 1), Value::Number(6.0));
    }
}
