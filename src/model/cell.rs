//! What a user put in a cell.
//!
//! Data integrity rules for typed or imported text:
//! * Leading zeros are kept: `007`, `00501` stay text (IDs, ZIP codes).
//! * Digit strings longer than 15 significant digits stay text, because a
//!   double would silently change them (card numbers, long IDs).
//! * A leading apostrophe forces text: `'123` is the text `123`.
//! * Formulas are parsed once here; the syntax tree is reused on every recalculation.

use std::fmt;

use crate::formula::ast::Expr;
use crate::formula::parser::parse_formula;
use crate::formula::value::{format_general, ErrorKind, Value, SIGNIFICANT_DIGITS};

/// A formula: its text as entered (without `=`) and its parsed form.
#[derive(Clone)]
pub struct Formula {
    source: String,
    parsed: Result<Expr, String>,
}

impl Formula {
    pub fn new(source: &str) -> Self {
        let source = source.trim().to_string();
        let parsed = parse_formula(&source);
        Formula { source, parsed }
    }

    pub fn from_expr(expr: Expr) -> Self {
        Formula { source: expr.to_string(), parsed: Ok(expr) }
    }

    /// The formula text without the leading `=`.
    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn expr(&self) -> Option<&Expr> {
        self.parsed.as_ref().ok()
    }

    /// Why the formula could not be parsed, if it could not.
    pub fn error(&self) -> Option<&str> {
        self.parsed.as_ref().err().map(String::as_str)
    }

    pub(crate) fn expr_mut(&mut self) -> Option<&mut Expr> {
        self.parsed.as_mut().ok()
    }

    /// Re-print the source from the (edited) syntax tree.
    pub(crate) fn refresh_source(&mut self) {
        if let Ok(e) = &self.parsed {
            self.source = e.to_string();
        }
    }
}

impl PartialEq for Formula {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
    }
}

impl fmt::Debug for Formula {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Formula({:?})", self.source)
    }
}

/// How typed or imported text is turned into numbers and logicals.
///
/// The defaults protect data: IDs keep their leading zeros and long digit
/// strings are not rounded. Each rule can be switched off for users who want
/// Excel's stricter conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseRules {
    /// `007` stays text instead of becoming 7.
    pub leading_zeros_as_text: bool,
    /// Whole numbers longer than 15 digits stay text instead of being rounded.
    pub long_digits_as_text: bool,
    /// `TRUE` / `FALSE` become logical values.
    pub booleans: bool,
    /// Typed numbers use a decimal comma: `1,5` is one and a half.
    pub decimal_comma: bool,
}

impl Default for ParseRules {
    fn default() -> Self {
        ParseRules { leading_zeros_as_text: true, long_digits_as_text: true, booleans: true, decimal_comma: false }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum CellInput {
    #[default]
    Empty,
    Number(f64),
    Text(String),
    Bool(bool),
    Formula(Box<Formula>),
}

impl CellInput {
    pub fn formula(source: &str) -> CellInput {
        CellInput::Formula(Box::new(Formula::new(source)))
    }

    /// Interpret what a user typed, with the default (data-safe) rules.
    pub fn parse(raw: &str) -> CellInput {
        CellInput::parse_with(raw, &ParseRules::default())
    }

    /// Interpret what a user typed. A leading `'` always forces text and
    /// `=` always starts a formula; numbers and logicals follow `rules`.
    pub fn parse_with(raw: &str, rules: &ParseRules) -> CellInput {
        if let Some(text) = raw.strip_prefix('\'') {
            return if text.is_empty() { CellInput::Empty } else { CellInput::Text(text.to_string()) };
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return CellInput::Empty;
        }
        if let Some(src) = trimmed.strip_prefix('=')
            && !src.trim().is_empty()
        {
            return CellInput::formula(src);
        }
        if rules.booleans {
            if trimmed.eq_ignore_ascii_case("TRUE") {
                return CellInput::Bool(true);
            }
            if trimmed.eq_ignore_ascii_case("FALSE") {
                return CellInput::Bool(false);
            }
        }
        match parse_number_literal(trimmed, rules) {
            Some(n) => CellInput::Number(n),
            None => CellInput::Text(raw.to_string()),
        }
    }

    /// This input moved by `dc` columns and `dr` rows: formulas have their
    /// relative references moved along (see [`Expr::shifted`]).
    pub fn shifted(&self, dc: i64, dr: i64) -> CellInput {
        match self {
            CellInput::Formula(f) if dc != 0 || dr != 0 => match f.expr() {
                Some(e) => CellInput::Formula(Box::new(Formula::from_expr(e.shifted(dc, dr)))),
                None => self.clone(),
            },
            other => other.clone(),
        }
    }

    pub fn is_formula(&self) -> bool {
        matches!(self, CellInput::Formula(_))
    }

    pub fn as_formula(&self) -> Option<&Formula> {
        match self {
            CellInput::Formula(f) => Some(f),
            _ => None,
        }
    }

    /// Text for the edit box. Text that would otherwise be read back as a
    /// number, logical or formula gets a leading apostrophe.
    pub fn edit_text(&self) -> String {
        self.edit_text_with(&ParseRules::default())
    }

    /// [`edit_text`](Self::edit_text) for the given rules: with a decimal
    /// comma, numbers are shown as `1,5`.
    pub fn edit_text_with(&self, rules: &ParseRules) -> String {
        match self {
            CellInput::Number(n) if rules.decimal_comma => format_general(*n).replace('.', ","),
            CellInput::Text(s) => {
                let reparsed = CellInput::parse_with(s, rules);
                if s.starts_with('\'') || reparsed != CellInput::Text(s.clone()) {
                    format!("'{}", s)
                } else {
                    s.clone()
                }
            }
            CellInput::Number(n) => format_general(*n),
            other => other.source_text(),
        }
    }

    /// Exact text for files: numbers keep full precision.
    pub fn source_text(&self) -> String {
        match self {
            CellInput::Empty => String::new(),
            CellInput::Number(n) => number_text(*n),
            CellInput::Text(s) => s.clone(),
            CellInput::Bool(true) => "TRUE".to_string(),
            CellInput::Bool(false) => "FALSE".to_string(),
            CellInput::Formula(f) => format!("={}", f.source()),
        }
    }

    /// The value of a non-formula cell.
    pub fn constant_value(&self) -> Option<Value> {
        Some(match self {
            CellInput::Empty => Value::Empty,
            CellInput::Number(n) => Value::Number(*n),
            CellInput::Text(s) => Value::Text(s.clone()),
            CellInput::Bool(b) => Value::Bool(*b),
            CellInput::Formula(_) => return None,
        })
    }

    /// Store an imported error code such as `#N/A` as a formula that yields it.
    pub fn from_error(kind: ErrorKind) -> CellInput {
        CellInput::formula(kind.code())
    }
}

/// A plain number as typed: `42`, `-3.5`, `1e6`, `.5` (or `1,5` with a
/// decimal comma). Rejects words like `inf`, and, depending on `rules`,
/// leading zeros and integers longer than 15 digits.
fn parse_number_literal(t: &str, rules: &ParseRules) -> Option<f64> {
    let converted;
    let t = if rules.decimal_comma && t.contains(',') {
        if t.matches(',').count() > 1 || t.contains('.') {
            return None;
        }
        converted = t.replace(',', ".");
        converted.as_str()
    } else {
        t
    };
    let unsigned = t.strip_prefix(['+', '-']).unwrap_or(t);
    let first = unsigned.chars().next()?;
    if !(first.is_ascii_digit() || first == '.') {
        return None;
    }
    if !unsigned.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-')) {
        return None;
    }
    let mantissa = unsigned.split(['e', 'E']).next().unwrap_or("");
    let int_part = mantissa.split('.').next().unwrap_or("");
    if rules.leading_zeros_as_text && int_part.len() > 1 && int_part.starts_with('0') {
        return None;
    }
    // Whole numbers with more than 15 significant digits are identifiers
    // (card numbers, account numbers) that a double would corrupt. Decimals
    // and exponents are real numbers: `0.30000000000000004` must read back
    // exactly as written by the CSV exporter.
    let is_integer_literal = !mantissa.contains('.') && mantissa.len() == unsigned.len();
    if rules.long_digits_as_text && is_integer_literal && int_part.trim_end_matches('0').len() > SIGNIFICANT_DIGITS {
        return None;
    }
    t.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// A number as short text that reads back as exactly the same number:
/// plain digits normally, scientific notation (`1e300`) when plain digits
/// would be very long.
pub fn number_text(n: f64) -> String {
    let plain = format!("{}", n);
    if plain.len() <= 20 { plain } else { format!("{:e}", n) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_types() {
        assert_eq!(CellInput::parse("42"), CellInput::Number(42.0));
        assert_eq!(CellInput::parse(" -3.5 "), CellInput::Number(-3.5));
        assert_eq!(CellInput::parse("1e3"), CellInput::Number(1000.0));
        assert_eq!(CellInput::parse("0.5"), CellInput::Number(0.5));
        assert_eq!(CellInput::parse("0"), CellInput::Number(0.0));
        assert_eq!(CellInput::parse("true"), CellInput::Bool(true));
        assert_eq!(CellInput::parse("hello"), CellInput::Text("hello".into()));
        assert_eq!(CellInput::parse("   "), CellInput::Empty);
        assert!(CellInput::parse("=A1+1").is_formula());
        assert_eq!(CellInput::parse("="), CellInput::Text("=".into()));
        assert_eq!(CellInput::parse("inf"), CellInput::Text("inf".into()));
        assert_eq!(CellInput::parse("NaN"), CellInput::Text("NaN".into()));
    }

    #[test]
    fn keeps_leading_zeros_and_long_ids_as_text() {
        assert_eq!(CellInput::parse("007"), CellInput::Text("007".into()));
        assert_eq!(CellInput::parse("00501"), CellInput::Text("00501".into()));
        assert_eq!(CellInput::parse("4111111111111111"), CellInput::Text("4111111111111111".into()));
        assert_eq!(CellInput::parse("123456789012345"), CellInput::Number(123456789012345.0));
        assert_eq!(CellInput::parse("1000000000000000000"), CellInput::Number(1e18));
        assert_eq!(CellInput::parse("0.30000000000000004"), CellInput::Number(0.1 + 0.2));
        assert_eq!(CellInput::parse("1.2345678901234567e3"), CellInput::Number(1234.5678901234567));
        assert_eq!(CellInput::parse("'123"), CellInput::Text("123".into()));
        assert_eq!(CellInput::parse("'=A1"), CellInput::Text("=A1".into()));
    }

    #[test]
    fn rules_can_be_relaxed() {
        let excel_like = ParseRules { leading_zeros_as_text: false, long_digits_as_text: false, booleans: false, decimal_comma: false };
        assert_eq!(CellInput::parse_with("007", &excel_like), CellInput::Number(7.0));
        assert_eq!(CellInput::parse_with("4111111111111111", &excel_like), CellInput::Number(4111111111111111.0));
        assert_eq!(CellInput::parse_with("TRUE", &excel_like), CellInput::Text("TRUE".into()));
        // A leading apostrophe and formulas are never affected.
        assert_eq!(CellInput::parse_with("'007", &excel_like), CellInput::Text("007".into()));
        assert!(CellInput::parse_with("=1", &excel_like).is_formula());
    }

    #[test]
    fn decimal_comma() {
        let comma = ParseRules { decimal_comma: true, ..ParseRules::default() };
        assert_eq!(CellInput::parse_with("1,5", &comma), CellInput::Number(1.5));
        assert_eq!(CellInput::parse_with("-0,25", &comma), CellInput::Number(-0.25));
        assert_eq!(CellInput::parse_with("1.5", &comma), CellInput::Number(1.5));
        assert_eq!(CellInput::parse_with("1,2,3", &comma), CellInput::Text("1,2,3".into()));
        assert_eq!(CellInput::Number(1.5).edit_text_with(&comma), "1,5");
        // Without the setting a comma is just text.
        assert_eq!(CellInput::parse("1,5"), CellInput::Text("1,5".into()));
        // Text that would read back as a number keeps its apostrophe.
        assert_eq!(CellInput::Text("1,5".into()).edit_text_with(&comma), "'1,5");
    }

    #[test]
    fn edit_text_round_trips() {
        for raw in ["007", "'123", "'TRUE", "'=A1", "hello", "42", "=SUM(A1:A3)", "TRUE"] {
            let input = CellInput::parse(raw);
            assert_eq!(CellInput::parse(&input.edit_text()), input, "{}", raw);
        }
        assert_eq!(CellInput::Text("123".into()).edit_text(), "'123");
        assert_eq!(CellInput::Number(0.1 + 0.2).edit_text(), "0.3");
    }

    #[test]
    fn source_text_is_lossless() {
        let n = 0.1 + 0.2;
        assert_eq!(CellInput::Number(n).source_text().parse::<f64>().unwrap(), n);
        for n in [1e300, -2.5e-300, 123456789012345680000.0, f64::MAX, f64::MIN_POSITIVE, 42.0] {
            let text = CellInput::Number(n).source_text();
            assert!(text.len() <= 24, "{}", text);
            assert_eq!(CellInput::parse(&text), CellInput::Number(n), "{}", text);
        }
        assert_eq!(CellInput::formula("sum(a1:a2)").source_text(), "=sum(a1:a2)");
    }

    #[test]
    fn formula_parse_errors_are_kept() {
        let f = Formula::new("SUM(1,");
        assert!(f.expr().is_none());
        assert!(f.error().is_some());
        assert_eq!(f.source(), "SUM(1,");
    }
}
