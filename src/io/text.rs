//! Delimited text files (CSV, TSV): encodings, delimiters, quoting.
//!
//! Reading is forgiving about where the file came from:
//! * UTF-8 with or without a byte-order mark, UTF-16 (Excel's "Unicode
//!   Text"), and Windows-1252 (older Excel "CSV" on Windows);
//! * `\n`, `\r\n` and old-Mac `\r` line endings, even mixed in one file;
//! * comma, semicolon (European Excel), tab or pipe delimiters, detected
//!   from the data, and Excel's `sep=;` hint line.

/// Characters a delimited file may be split on, most common first.
const DELIMITERS: [char; 4] = [',', ';', '\t', '|'];

/// Windows-1252 characters for bytes 0x80–0x9F (the rest match Latin-1).
const CP1252_HIGH: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž', '\u{8F}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}', 'ž', 'Ÿ',
];

/// Which encoding a file turned out to have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Windows1252,
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|&p| if little_endian { u16::from_le_bytes(p) } else { u16::from_be_bytes(p) });
    char::decode_utf16(units).map(|r| r.unwrap_or('\u{FFFD}')).collect()
}

/// Turn file bytes into text, detecting the encoding.
pub fn decode(bytes: &[u8]) -> (String, Encoding) {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return (String::from_utf8_lossy(rest).into_owned(), Encoding::Utf8Bom);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return (decode_utf16(rest, true), Encoding::Utf16Le);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return (decode_utf16(rest, false), Encoding::Utf16Be);
    }
    // UTF-16 without a mark: ASCII text has every other byte zero.
    if bytes.len() >= 4 && bytes.len().is_multiple_of(2) {
        let sample = &bytes[..bytes.len().min(512)];
        let zeros_odd = sample.iter().skip(1).step_by(2).filter(|&&b| b == 0).count();
        let zeros_even = sample.iter().step_by(2).filter(|&&b| b == 0).count();
        let half = sample.len() / 2;
        if zeros_odd * 10 >= half * 9 && zeros_even == 0 {
            return (decode_utf16(bytes, true), Encoding::Utf16Le);
        }
        if zeros_even * 10 >= half * 9 && zeros_odd == 0 {
            return (decode_utf16(bytes, false), Encoding::Utf16Be);
        }
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => (s.to_string(), Encoding::Utf8),
        Err(_) => {
            let text = bytes
                .iter()
                .map(|&b| match b {
                    0x80..=0x9F => CP1252_HIGH[usize::from(b - 0x80)],
                    _ => char::from(b),
                })
                .collect();
            (text, Encoding::Windows1252)
        }
    }
}

/// Excel's `sep=;` first line names the delimiter. Returns it and the text after that line.
pub fn take_sep_line(text: &str) -> (Option<char>, &str) {
    let line_end = text.find(['\n', '\r']).unwrap_or(text.len());
    let first = &text[..line_end];
    let Some(sep) = first.strip_prefix("sep=") else {
        return (None, text);
    };
    let mut chars = sep.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => {
            let rest = &text[line_end..];
            let rest = rest.strip_prefix("\r\n").or_else(|| rest.strip_prefix(['\n', '\r'])).unwrap_or(rest);
            (Some(c), rest)
        }
        _ => (None, text),
    }
}

/// Guess the delimiter from the first rows: the one that splits most rows
/// into the same number (above one) of fields. Ties go to `preferred`.
pub fn sniff_delimiter(text: &str, preferred: char) -> char {
    // Look at a sample, cut at a line break so quotes stay balanced as far as possible.
    let mut end = text.len().min(64 * 1024);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let sample = &text[..end];
    let sample = if end < text.len() { &sample[..sample.rfind('\n').unwrap_or(sample.len())] } else { sample };

    let mut best = (preferred, 0usize);
    let candidates = std::iter::once(preferred).chain(DELIMITERS.into_iter().filter(|&d| d != preferred));
    for delim in candidates {
        let rows = parse_loose(sample, delim, 20);
        let mut counts: Vec<usize> = rows.iter().map(Vec::len).filter(|&n| n > 1).collect();
        if counts.is_empty() {
            continue;
        }
        counts.sort_unstable();
        // Rows sharing the most common field count.
        let (mut mode_len, mut run, mut prev) = (0, 0, 0);
        for &c in &counts {
            run = if c == prev { run + 1 } else { 1 };
            prev = c;
            mode_len = mode_len.max(run);
        }
        if mode_len > best.1 {
            best = (delim, mode_len);
        }
    }
    best.0
}

/// Parse up to `max_rows`, accepting a cut-off quote at the end of a sample.
fn parse_loose(text: &str, delim: char, max_rows: usize) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let _ = parse_into(text, delim, &mut rows, max_rows);
    rows
}

/// Split delimited text into rows of fields. Quotes (`"`) protect
/// delimiters and line breaks; `""` inside quotes is a quote.
pub fn parse(text: &str, delim: char) -> Result<Vec<Vec<String>>, String> {
    let mut rows = Vec::new();
    parse_into(text, delim, &mut rows, usize::MAX)?;
    Ok(rows)
}

/// True when a quote is opened and never closed, which [`parse`] reports as
/// an error. Quotes toggle, and `""` inside quotes toggles twice, so an odd
/// number of quote characters is exactly the unclosed case.
pub fn has_unclosed_quote(text: &str) -> bool {
    text.bytes().filter(|&b| b == b'"').count() % 2 == 1
}

/// The rows of delimited text one at a time, split exactly as [`parse`]
/// does, so a big file never holds every field in memory at once. An
/// unclosed quote ends the rows early; check [`has_unclosed_quote`] first.
pub fn rows(text: &str, delim: char) -> impl Iterator<Item = Vec<String>> + '_ {
    let mut chars = text.chars().peekable();
    let mut done = false;
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        let mut row = Vec::new();
        let mut field = String::new();
        let mut in_quotes = false;
        while let Some(ch) = chars.next() {
            if in_quotes {
                if ch == '"' {
                    if chars.peek() == Some(&'"') {
                        field.push('"');
                        chars.next();
                    } else {
                        in_quotes = false;
                    }
                } else {
                    field.push(ch);
                }
                continue;
            }
            match ch {
                '"' => in_quotes = true,
                c if c == delim => row.push(std::mem::take(&mut field)),
                '\n' | '\r' => {
                    if ch == '\r' && chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    row.push(field);
                    return Some(row);
                }
                c => field.push(c),
            }
        }
        done = true;
        if in_quotes || (field.is_empty() && row.is_empty()) {
            return None;
        }
        row.push(field);
        Some(row)
    })
}

fn parse_into(text: &str, delim: char, rows: &mut Vec<Vec<String>>, max_rows: usize) -> Result<(), String> {
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if rows.len() >= max_rows {
            return Ok(());
        }
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        match ch {
            '"' => in_quotes = true,
            c if c == delim => row.push(std::mem::take(&mut field)),
            '\n' | '\r' => {
                if ch == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }
    if in_quotes {
        return Err("A quoted field is never closed (a \" is missing)".to_string());
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    Ok(())
}

/// Quote a field if it holds the delimiter, a quote, a line break, or
/// leading/trailing spaces (which some programs would otherwise trim).
pub fn escape_field(field: &str, delim: char) -> String {
    let needs = field.chars().any(|c| c == delim || c == '"' || c == '\n' || c == '\r')
        || field.starts_with(' ')
        || field.ends_with(' ');
    if needs { format!("\"{}\"", field.replace('"', "\"\"")) } else { field.to_string() }
}

/// Bytes for a text file. Text with non-ASCII characters gets a UTF-8
/// byte-order mark, without which Excel reads it in the wrong encoding.
pub fn encode_for_excel(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 3);
    if !text.is_ascii() {
        out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    out.extend_from_slice(text.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn streamed_rows_match_parse() {
        for text in ["a,b\n1,2\n", "a,\"x,\"\"y\"\"\nz\"\r\n,\n\r\nlast", "", "\n", ",", "a,b\r\n\r\nc,d,e", "x\"y\"z,w\n1"] {
            for delim in [',', ';'] {
                let streamed: Vec<_> = super::rows(text, delim).collect();
                assert_eq!(streamed, super::parse(text, delim).unwrap(), "{text:?}");
            }
        }
        assert!(super::has_unclosed_quote("a,\"b"));
        assert!(super::parse("a,\"b", ',').is_err());
        assert!(!super::has_unclosed_quote("a,\"b\"\"c\"\n"));
    }

    use super::*;

    #[test]
    fn encodings() {
        assert_eq!(decode(b"\xEF\xBB\xBFid\n007"), ("id\n007".to_string(), Encoding::Utf8Bom));
        assert_eq!(decode("café".as_bytes()), ("café".to_string(), Encoding::Utf8));
        // Windows-1252: é is 0xE9, € is 0x80, curly quotes 0x93/0x94.
        assert_eq!(decode(b"caf\xE9 \x80 \x93x\x94"), ("café € “x”".to_string(), Encoding::Windows1252));
        let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain("a\tb€".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(decode(&utf16), ("a\tb€".to_string(), Encoding::Utf16Le));
        let no_bom: Vec<u8> = "id\tname\n1\tx".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(decode(&no_bom).1, Encoding::Utf16Le);
        let be: Vec<u8> = [0xFE, 0xFF].into_iter().chain("é".encode_utf16().flat_map(u16::to_be_bytes)).collect();
        assert_eq!(decode(&be).0, "é");
    }

    #[test]
    fn line_endings_mixed() {
        let rows = parse("a,b\r\nc,d\re,f\ng,\"h\r\ni\"", ',').unwrap();
        assert_eq!(rows, vec![vec!["a", "b"], vec!["c", "d"], vec!["e", "f"], vec!["g", "h\r\ni"]]);
        assert!(parse("\"open", ',').is_err());
    }

    #[test]
    fn delimiter_detection() {
        assert_eq!(sniff_delimiter("a;b;c\n1;2,5;3\n4;5;6", ','), ';');
        assert_eq!(sniff_delimiter("a,b,c\n1,2,3", '\t'), ',');
        assert_eq!(sniff_delimiter("a\tb\n1\t2", ','), '\t');
        assert_eq!(sniff_delimiter("name|qty\npen|2", ','), '|');
        // Commas inside quotes do not count.
        assert_eq!(sniff_delimiter("\"a,b\";c\n\"d,e\";f", ','), ';');
        // One column: keep the default.
        assert_eq!(sniff_delimiter("just\none\ncolumn", ','), ',');
        assert_eq!(sniff_delimiter("", ';'), ';');
    }

    #[test]
    fn sep_line() {
        assert_eq!(take_sep_line("sep=;\r\na;b"), (Some(';'), "a;b"));
        assert_eq!(take_sep_line("sep=\t\nx"), (Some('\t'), "x"));
        assert_eq!(take_sep_line("a,b"), (None, "a,b"));
        assert_eq!(take_sep_line("sep=ab\nx"), (None, "sep=ab\nx"));
    }

    #[test]
    fn writing() {
        assert_eq!(escape_field("plain", ','), "plain");
        assert_eq!(escape_field("a,b", ','), "\"a,b\"");
        assert_eq!(escape_field("a,b", '\t'), "a,b");
        assert_eq!(escape_field("a\tb", '\t'), "\"a\tb\"");
        assert_eq!(escape_field(" lead", ','), "\" lead\"");
        assert_eq!(encode_for_excel("abc"), b"abc");
        assert_eq!(&encode_for_excel("é")[..3], &[0xEF, 0xBB, 0xBF]);
    }
}
