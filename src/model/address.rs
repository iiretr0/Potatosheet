//! Cell coordinates: A1 notation, column letters and grid limits.
//!
//! Columns and rows are 0-based internally: `A1` is `(col 0, row 0)`.

/// Last column index, as in Excel (column `XFD`).
pub const MAX_COL: u32 = 16_383;
/// Last row index, as in Excel (row 1,048,576).
pub const MAX_ROW: u32 = 1_048_575;

/// Column index to letters: 0 → `A`, 25 → `Z`, 26 → `AA`.
pub fn col_label(col: u32) -> String {
    let mut out = Vec::with_capacity(3);
    let mut n = col + 1;
    while n > 0 {
        let rem = (n - 1) % 26;
        out.push(b'A' + rem as u8);
        n = (n - 1) / 26;
    }
    out.reverse();
    String::from_utf8(out).expect("ASCII letters")
}

/// A1-style name of a cell: `cell_name(1, 11)` is `B12`.
pub fn cell_name(col: u32, row: u32) -> String {
    format!("{}{}", col_label(col), row + 1)
}

/// Letters to column index (case-insensitive). `None` if empty, not letters,
/// or past `XFD`.
pub fn col_from_letters(letters: &str) -> Option<u32> {
    if letters.is_empty() || letters.len() > 3 {
        return None;
    }
    let mut n: u32 = 0;
    for b in letters.bytes() {
        if !b.is_ascii_alphabetic() {
            return None;
        }
        n = n * 26 + u32::from(b.to_ascii_uppercase() - b'A' + 1);
    }
    let col = n - 1;
    (col <= MAX_COL).then_some(col)
}

/// A parsed single-cell reference such as `B7`, `$B7` or `$B$7`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct A1 {
    pub col: u32,
    pub row: u32,
    pub abs_col: bool,
    pub abs_row: bool,
}

/// Parse a cell reference without a sheet name. Rejects rows with leading
/// zeros (`A01`) and anything outside the grid, like Excel.
pub fn parse_a1(text: &str) -> Option<A1> {
    let bytes = text.as_bytes();
    let mut i = 0;
    let abs_col = bytes.first() == Some(&b'$');
    if abs_col {
        i += 1;
    }
    let col_start = i;
    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
        i += 1;
    }
    let col = col_from_letters(&text[col_start..i])?;
    let abs_row = bytes.get(i) == Some(&b'$');
    if abs_row {
        i += 1;
    }
    let digits = &text[i..];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) || digits.starts_with('0') {
        return None;
    }
    let row: u32 = digits.parse().ok()?;
    if row == 0 || row - 1 > MAX_ROW {
        return None;
    }
    Some(A1 { col, row: row - 1, abs_col, abs_row })
}

/// Parse a column-only reference such as `C` or `$C` (used in `C:C`).
pub fn parse_col_ref(text: &str) -> Option<(u32, bool)> {
    match text.strip_prefix('$') {
        Some(rest) => col_from_letters(rest).map(|c| (c, true)),
        None => col_from_letters(text).map(|c| (c, false)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(col_label(0), "A");
        assert_eq!(col_label(25), "Z");
        assert_eq!(col_label(26), "AA");
        assert_eq!(col_label(701), "ZZ");
        assert_eq!(col_label(MAX_COL), "XFD");
        assert_eq!(cell_name(1, 11), "B12");
    }

    #[test]
    fn letters_round_trip() {
        for c in [0, 1, 25, 26, 27, 701, 702, MAX_COL] {
            assert_eq!(col_from_letters(&col_label(c)), Some(c));
        }
        assert_eq!(col_from_letters("xfe"), None);
        assert_eq!(col_from_letters("A1"), None);
        assert_eq!(col_from_letters(""), None);
    }

    #[test]
    fn a1_parsing() {
        assert_eq!(parse_a1("B7"), Some(A1 { col: 1, row: 6, abs_col: false, abs_row: false }));
        assert_eq!(parse_a1("$b$7"), Some(A1 { col: 1, row: 6, abs_col: true, abs_row: true }));
        assert_eq!(parse_a1("A$1").map(|a| (a.abs_col, a.abs_row)), Some((false, true)));
        assert_eq!(parse_a1("A0"), None);
        assert_eq!(parse_a1("A01"), None);
        assert_eq!(parse_a1("A1048577"), None);
        // A real cell (column LOG); the lexer tells `LOG10(` apart by the parenthesis.
        assert!(parse_a1("LOG10").is_some());
        assert_eq!(parse_a1("1A"), None);
    }
}
