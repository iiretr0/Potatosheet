//! Cell values, Excel error codes, and Excel-compatible number handling.

use std::fmt;

/// The error values a formula can produce. They are ordinary values: they
/// flow through formulas until something like `IFERROR` handles them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// `#DIV/0!`: division by zero, or AVERAGE of nothing.
    Div0,
    /// `#VALUE!`: wrong type of argument, e.g. `="abc"+1`.
    Value,
    /// `#REF!`: reference to a sheet or column that does not exist.
    Ref,
    /// `#NAME?`: unknown function or name.
    Name,
    /// `#N/A`: a lookup found nothing.
    NA,
    /// `#NUM!`: result is not a valid number (overflow, `0^0`, …).
    Num,
    /// `#CIRC!`: the cell depends on its own result.
    Circular,
    /// `#ERROR!`: the formula text could not be understood.
    Syntax,
    /// `#SPILL!`: an array result has no room to spill (cells are in the way).
    Spill,
    /// `#CALC!`: a calculation cannot produce a value, e.g. FILTER with no
    /// matches and no "if empty" value, or a LAMBDA that was never called.
    Calc,
    /// `#NULL!`: two ranges do not intersect.
    Null,
}

impl ErrorKind {
    pub const ALL: [ErrorKind; 11] = [
        ErrorKind::Div0,
        ErrorKind::Value,
        ErrorKind::Ref,
        ErrorKind::Name,
        ErrorKind::NA,
        ErrorKind::Num,
        ErrorKind::Circular,
        ErrorKind::Syntax,
        ErrorKind::Spill,
        ErrorKind::Calc,
        ErrorKind::Null,
    ];

    /// The code shown in the cell, e.g. `#DIV/0!`.
    pub fn code(self) -> &'static str {
        match self {
            ErrorKind::Div0 => "#DIV/0!",
            ErrorKind::Value => "#VALUE!",
            ErrorKind::Ref => "#REF!",
            ErrorKind::Name => "#NAME?",
            ErrorKind::NA => "#N/A",
            ErrorKind::Num => "#NUM!",
            ErrorKind::Circular => "#CIRC!",
            ErrorKind::Syntax => "#ERROR!",
            ErrorKind::Spill => "#SPILL!",
            ErrorKind::Calc => "#CALC!",
            ErrorKind::Null => "#NULL!",
        }
    }

    /// A plain-language explanation for tooltips and the status bar.
    pub fn description(self) -> &'static str {
        match self {
            ErrorKind::Div0 => "Division by zero (or an average of no numbers)",
            ErrorKind::Value => "A value has the wrong type, e.g. text where a number is needed",
            ErrorKind::Ref => "The formula refers to a sheet or cell that does not exist",
            ErrorKind::Name => "Unknown function or name",
            ErrorKind::NA => "No match was found",
            ErrorKind::Num => "The result is not a valid number",
            ErrorKind::Circular => "Circular reference: this formula depends on its own result",
            ErrorKind::Syntax => "The formula could not be understood",
            ErrorKind::Spill => "The result needs more cells, and something is in the way: clear the cells it spills into",
            ErrorKind::Calc => "The calculation has no result (for example nothing matched, or a LAMBDA was not called)",
            ErrorKind::Null => "The ranges do not intersect",
        }
    }

    /// Excel's ERROR.TYPE number.
    pub fn type_number(self) -> u8 {
        match self {
            ErrorKind::Null => 1,
            ErrorKind::Div0 => 2,
            ErrorKind::Value => 3,
            ErrorKind::Ref => 4,
            ErrorKind::Name => 5,
            ErrorKind::Num => 6,
            ErrorKind::NA => 7,
            ErrorKind::Spill => 9,
            ErrorKind::Calc => 14,
            ErrorKind::Circular => 3,
            ErrorKind::Syntax => 3,
        }
    }

    /// Errors Excel files can store; the others are written as `#VALUE!`.
    pub fn in_excel_files(self) -> bool {
        !matches!(self, ErrorKind::Circular | ErrorKind::Syntax | ErrorKind::Spill | ErrorKind::Calc)
    }

    pub fn from_code(code: &str) -> Option<ErrorKind> {
        let code = code.trim();
        Self::ALL.into_iter().find(|k| k.code().eq_ignore_ascii_case(code))
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

/// The result of evaluating a cell.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Value {
    #[default]
    Empty,
    Number(f64),
    Text(String),
    Bool(bool),
    Error(ErrorKind),
}

impl Value {
    pub fn is_empty(&self) -> bool {
        matches!(self, Value::Empty)
    }

    /// Text shown in a cell using Excel's "General" format.
    pub fn display(&self) -> String {
        match self {
            Value::Empty => String::new(),
            Value::Number(n) => format_general(*n),
            Value::Text(s) => s.clone(),
            Value::Bool(true) => "TRUE".to_string(),
            Value::Bool(false) => "FALSE".to_string(),
            Value::Error(e) => e.code().to_string(),
        }
    }
}

/// A rectangular block of values, row by row: the result of a dynamic-array
/// formula, an array constant, or a range read as data.
#[derive(Debug, Clone, PartialEq)]
pub struct Array {
    rows: usize,
    cols: usize,
    data: Vec<Value>,
}

/// The largest array a formula may produce (cells). Bigger results are `#NUM!`.
pub const MAX_ARRAY_CELLS: usize = 5_000_000;

impl Array {
    /// `data` holds `rows * cols` values, row by row.
    pub fn new(rows: usize, cols: usize, data: Vec<Value>) -> Result<Array, ErrorKind> {
        if rows == 0 || cols == 0 {
            return Err(ErrorKind::Calc);
        }
        if rows.saturating_mul(cols) > MAX_ARRAY_CELLS {
            return Err(ErrorKind::Num);
        }
        debug_assert_eq!(data.len(), rows * cols);
        Ok(Array { rows, cols, data })
    }

    pub fn filled(rows: usize, cols: usize, value: Value) -> Result<Array, ErrorKind> {
        if rows.saturating_mul(cols) > MAX_ARRAY_CELLS {
            return Err(ErrorKind::Num);
        }
        Array::new(rows, cols, vec![value; rows * cols])
    }

    /// From rows that may differ in length: short rows are padded with `pad`.
    pub fn from_rows(rows: Vec<Vec<Value>>, pad: Value) -> Result<Array, ErrorKind> {
        let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
        let n = rows.len();
        let mut data = Vec::with_capacity(n * cols);
        for mut row in rows {
            row.resize(cols, pad.clone());
            data.extend(row);
        }
        Array::new(n, cols, data)
    }

    pub fn scalar(v: Value) -> Array {
        Array { rows: 1, cols: 1, data: vec![v] }
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn get(&self, row: usize, col: usize) -> &Value {
        &self.data[row * self.cols + col]
    }

    /// Like [`Array::get`], but out-of-range positions are `None`.
    pub fn try_get(&self, row: usize, col: usize) -> Option<&Value> {
        (row < self.rows && col < self.cols).then(|| self.get(row, col))
    }

    pub fn values(&self) -> &[Value] {
        &self.data
    }

    pub fn into_values(self) -> Vec<Value> {
        self.data
    }

    pub fn row(&self, r: usize) -> &[Value] {
        &self.data[r * self.cols..(r + 1) * self.cols]
    }

    pub fn column(&self, c: usize) -> Vec<Value> {
        (0..self.rows).map(|r| self.get(r, c).clone()).collect()
    }

    pub fn transpose(&self) -> Array {
        let mut data = Vec::with_capacity(self.data.len());
        for c in 0..self.cols {
            for r in 0..self.rows {
                data.push(self.get(r, c).clone());
            }
        }
        Array { rows: self.cols, cols: self.rows, data }
    }

    /// A rectangle of this array (bounds already checked by the caller).
    pub fn slice(&self, r0: usize, c0: usize, rows: usize, cols: usize) -> Result<Array, ErrorKind> {
        let mut data = Vec::with_capacity(rows * cols);
        for r in r0..r0 + rows {
            data.extend_from_slice(&self.row(r)[c0..c0 + cols]);
        }
        Array::new(rows, cols, data)
    }
}

/// Excel stores 15 significant digits; everything past that is binary noise.
pub const SIGNIFICANT_DIGITS: usize = 15;

/// Round to `digits` significant digits (correctly rounded via decimal formatting).
pub fn round_significant(n: f64, digits: usize) -> f64 {
    if n == 0.0 || !n.is_finite() || digits == 0 {
        return n;
    }
    format!("{:.*e}", digits - 1, n).parse().unwrap_or(n)
}

/// `n` rounded to `digits` decimal places, half away from zero, as Excel's ROUND.
///
/// The scaled value is first cut to 15 significant digits so that
/// `ROUND(2.675, 2)` is 2.68 (as in Excel) even though 2.675 is stored as
/// 2.67499999….
pub fn round_half_away(n: f64, digits: i32) -> f64 {
    if !n.is_finite() {
        return n;
    }
    let digits = digits.clamp(-15, 15);
    let factor = 10f64.powi(digits);
    let scaled = round_significant(n * factor, SIGNIFICANT_DIGITS);
    let rounded = scaled.abs().round().copysign(scaled);
    round_significant(rounded / factor, SIGNIFICANT_DIGITS)
}

/// Excel's "General" number format: up to 15 significant digits, scientific
/// notation for very large or very small magnitudes.
pub fn format_general(n: f64) -> String {
    if n == 0.0 {
        return "0".to_string();
    }
    if !n.is_finite() {
        return ErrorKind::Num.code().to_string();
    }
    let r = round_significant(n, SIGNIFICANT_DIGITS);
    let abs = r.abs();
    if !(1e-9..1e15).contains(&abs) {
        let s = format!("{:.*e}", SIGNIFICANT_DIGITS - 1, r);
        let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
        let mantissa = trim_fraction(mantissa);
        let exp: i32 = exp.parse().unwrap_or(0);
        return format!("{}E{}{:02}", mantissa, if exp < 0 { '-' } else { '+' }, exp.abs());
    }
    let magnitude = abs.log10().floor() as i32;
    let decimals = (SIGNIFICANT_DIGITS as i32 - 1 - magnitude).clamp(0, 20) as usize;
    trim_fraction(&format!("{:.*}", decimals, r)).to_string()
}

fn trim_fraction(s: &str) -> &str {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        s
    }
}

/// Parse text the way Excel coerces it to a number in arithmetic:
/// `" 12 "`, `"1,234.5"`, `"$5"`, `"50%"`, `"1e3"`. Returns `None` for anything else.
pub fn coerce_text_to_number(text: &str) -> Option<f64> {
    let t = text.trim();
    let (t, percent) = match t.strip_suffix('%') {
        Some(rest) => (rest.trim_end(), true),
        None => (t, false),
    };
    let (negative, t) = match t.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let t = t.strip_prefix('$').unwrap_or(t);
    let cleaned: String = if t.contains(',') { t.chars().filter(|&c| c != ',').collect() } else { t.to_string() };
    let first = cleaned.chars().next()?;
    if !(first.is_ascii_digit() || first == '.') {
        return None;
    }
    let mut n: f64 = cleaned.parse().ok().filter(|n: &f64| n.is_finite())?;
    if negative {
        n = -n;
    }
    if percent {
        n /= 100.0;
    }
    Some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn general_format_hides_binary_noise() {
        assert_eq!(format_general(0.1 + 0.2), "0.3");
        assert_eq!(format_general(1.0 - 0.9), "0.1");
        assert_eq!(format_general(42.0), "42");
        assert_eq!(format_general(-0.0), "0");
        assert_eq!(format_general(1234567.891), "1234567.891");
        assert_eq!(format_general(1.0 / 3.0), "0.333333333333333");
        assert_eq!(format_general(2.0 / 3.0), "0.666666666666667");
        assert_eq!(format_general(1e15), "1E+15");
        assert_eq!(format_general(123456789012345678.0), "1.23456789012346E+17");
        assert_eq!(format_general(0.000000000123), "1.23E-10");
        assert_eq!(format_general(-12.5), "-12.5");
    }

    #[test]
    fn excel_rounding() {
        assert_eq!(round_half_away(2.675, 2), 2.68);
        assert_eq!(round_half_away(1.005, 2), 1.01);
        assert_eq!(round_half_away(2.5, 0), 3.0);
        assert_eq!(round_half_away(-2.5, 0), -3.0);
        assert_eq!(round_half_away(1234.5678, -2), 1200.0);
        assert_eq!(round_half_away(0.285, 2), 0.29);
    }

    #[test]
    fn text_coercion() {
        assert_eq!(coerce_text_to_number(" 12 "), Some(12.0));
        assert_eq!(coerce_text_to_number("1,234.5"), Some(1234.5));
        assert_eq!(coerce_text_to_number("$5"), Some(5.0));
        assert_eq!(coerce_text_to_number("-$5"), Some(-5.0));
        assert_eq!(coerce_text_to_number("50%"), Some(0.5));
        assert_eq!(coerce_text_to_number("1e3"), Some(1000.0));
        assert_eq!(coerce_text_to_number("abc"), None);
        assert_eq!(coerce_text_to_number("inf"), None);
        assert_eq!(coerce_text_to_number("NaN"), None);
        assert_eq!(coerce_text_to_number(""), None);
    }

    #[test]
    fn error_codes_round_trip() {
        for kind in ErrorKind::ALL {
            assert_eq!(ErrorKind::from_code(kind.code()), Some(kind));
        }
        assert_eq!(ErrorKind::from_code("#n/a"), Some(ErrorKind::NA));
    }
}
