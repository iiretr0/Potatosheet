//! Text to Columns: split one column of text into several, by delimiters
//! or at fixed character positions. Pieces are read like typed entries
//! (numbers become numbers, unless the user's rules keep leading zeros).

use crate::formula::ast::Bounds;
use crate::model::address::MAX_COL;
use crate::model::{CellInput, ParseRules, Workbook};
use crate::tools::{check_no_partial_spill, Writes};

#[derive(Debug, Clone, PartialEq)]
pub enum Split {
    /// Split at any of these characters. `merge` treats a run of them as
    /// one; text inside `qualifier` quotes is never split.
    Delimited { delimiters: Vec<char>, merge: bool, qualifier: Option<char> },
    /// Split before these character positions (ascending, from 1).
    Fixed(Vec<usize>),
}

/// The result of [`split_column`].
#[derive(Debug, Clone, PartialEq)]
pub struct SplitResult {
    pub writes: Writes,
    /// How many columns the widest row needed.
    pub columns: usize,
    /// Cells to the right that already held data and were overwritten.
    pub overwritten: usize,
}

/// Split the cells of column `b.c0`, rows `b.r0..=b.r1`, writing the pieces
/// from column `dest` onwards (usually `b.c0` itself).
pub fn split_column(wb: &Workbook, sheet: &str, b: Bounds, how: &Split, dest: u32, rules: &ParseRules) -> Result<SplitResult, String> {
    if b.width() != 1 {
        return Err("Text to Columns works on one column at a time".into());
    }
    check_no_partial_spill(wb, sheet, b)?;
    let mut writes = Writes::new();
    let mut columns = 0;
    let mut overwritten = 0;
    for r in b.r0..=b.r1 {
        let input = wb.input(sheet, b.c0, r);
        let text = match input {
            CellInput::Empty => continue,
            CellInput::Text(s) => s.clone(),
            // Formulas and numbers are split as shown.
            _ => wb.value(sheet, b.c0, r).display(),
        };
        let pieces = match how {
            Split::Delimited { delimiters, merge, qualifier } => split_delimited(&text, delimiters, *merge, *qualifier),
            Split::Fixed(breaks) => split_fixed(&text, breaks),
        };
        columns = columns.max(pieces.len());
        for (i, piece) in pieces.iter().enumerate() {
            let c = dest + i as u32;
            if c > MAX_COL {
                return Err("The pieces would run past the last column".into());
            }
            if c != b.c0 && !matches!(wb.input(sheet, c, r), CellInput::Empty) {
                overwritten += 1;
            }
            let value = if piece.is_empty() { CellInput::Empty } else { CellInput::parse_with(piece, rules) };
            // A piece that looks like a formula stays text.
            let value = match value {
                CellInput::Formula(_) => CellInput::Text(piece.clone()),
                v => v,
            };
            writes.push((c, r, value));
        }
    }
    Ok(SplitResult { writes, columns, overwritten })
}

fn split_delimited(text: &str, delims: &[char], merge: bool, qualifier: Option<char>) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    let mut last_was_delim = false;
    while let Some(ch) = chars.next() {
        if Some(ch) == qualifier {
            if quoted && chars.peek() == Some(&ch) {
                // Doubled quote inside quotes: a literal quote.
                cur.push(ch);
                chars.next();
            } else {
                quoted = !quoted;
            }
            last_was_delim = false;
            continue;
        }
        if !quoted && delims.contains(&ch) {
            if merge && last_was_delim {
                continue;
            }
            out.push(std::mem::take(&mut cur));
            last_was_delim = true;
            continue;
        }
        cur.push(ch);
        last_was_delim = false;
    }
    out.push(cur);
    out.into_iter().map(|s| s.trim().to_string()).collect()
}

fn split_fixed(text: &str, breaks: &[usize]) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut start = 0;
    for &b in breaks {
        let end = b.min(chars.len());
        if end > start {
            out.push(chars[start..end].iter().collect::<String>().trim().to_string());
            start = end;
        } else {
            out.push(String::new());
        }
    }
    out.push(chars[start.min(chars.len())..].iter().collect::<String>().trim().to_string());
    out
}

/// Read delimiters typed as words or characters: `comma`, `tab`, `space`,
/// `semicolon`, `pipe`, or the characters themselves.
pub fn parse_delimiters(text: &str) -> Result<Vec<char>, String> {
    let mut out = Vec::new();
    for part in text.split_whitespace() {
        match part.to_ascii_lowercase().as_str() {
            "comma" => out.push(','),
            "tab" => out.push('\t'),
            "space" => out.push(' '),
            "semicolon" => out.push(';'),
            "pipe" => out.push('|'),
            "colon" => out.push(':'),
            "dash" => out.push('-'),
            "slash" => out.push('/'),
            other => out.extend(other.chars()),
        }
    }
    if out.is_empty() {
        return Err("Give at least one delimiter, e.g. comma or ;".into());
    }
    out.dedup();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formula::value::Value;
    use crate::tools::testing::*;

    #[test]
    fn delimited_and_fixed() {
        let mut wb = sheet(&[&["Smith, John, 42"], &["\"Doe, Jr\",Jane,007"], &["Solo"]]);
        let how = Split::Delimited { delimiters: vec![','], merge: false, qualifier: Some('"') };
        let s = split_column(&wb, "Sheet1", b("A1:A3"), &how, 0, &ParseRules::default()).unwrap();
        assert_eq!((s.columns, s.overwritten), (3, 0));
        apply(&mut wb, s.writes);
        assert_eq!(column(&wb, "A", 0..=2), ["Smith", "Doe, Jr", "Solo"]);
        assert_eq!(wb.value("Sheet1", 2, 0), Value::Number(42.0));
        // Leading zeros are kept as text with the default rules.
        assert_eq!(wb.value("Sheet1", 2, 1), Value::Text("007".into()));

        assert_eq!(split_delimited("a  b   c", &[' '], true, None), ["a", "b", "c"]);
        assert_eq!(split_delimited("a,,b", &[','], false, None), ["a", "", "b"]);
        assert_eq!(split_fixed("2024ABC77", &[4, 7]), ["2024", "ABC", "77"]);
        assert_eq!(split_fixed("12", &[4, 7]), ["12", "", ""]);
        assert_eq!(parse_delimiters("comma ;").unwrap(), [',', ';']);
        assert!(split_column(&wb, "Sheet1", b("A1:B2"), &how, 0, &ParseRules::default()).is_err());
    }

    #[test]
    fn reports_overwrites() {
        let wb = sheet(&[&["a-b", "old"]]);
        let how = Split::Delimited { delimiters: vec!['-'], merge: false, qualifier: None };
        let s = split_column(&wb, "Sheet1", b("A1:A1"), &how, 0, &ParseRules::default()).unwrap();
        assert_eq!(s.overwritten, 1);
    }
}
