//! Formula text → tokens.

use crate::formula::ast::CellRef;
use crate::formula::value::ErrorKind;
use crate::model::address::{parse_a1, parse_col_ref, MAX_ROW};

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Number(f64),
    Text(String),
    Bool(bool),
    Error(ErrorKind),
    Ref(CellRef),
    /// Whole columns, e.g. `A:C` or `Sheet2!$B:$B`.
    ColRange { sheet: Option<String>, start: (u32, bool), end: (u32, bool) },
    /// Whole rows (0-based), e.g. `1:1` or `Sheet2!$3:$5`.
    RowRange { sheet: Option<String>, start: (u32, bool), end: (u32, bool) },
    /// A structured table reference such as `Sales[Amount]` or `[@Qty]`.
    Structured { table: Option<String>, spec: String },
    /// A function name (an identifier directly followed by `(`), upper-cased.
    Func(String),
    Name(String),
    LParen,
    RParen,
    Comma,
    Colon,
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    Amp,
    Percent,
    /// `{` and `}` around an array constant; `;` separates its rows.
    LBrace,
    RBrace,
    Semicolon,
    /// `@`: implicit intersection.
    At,
    /// `A1#`: a spill range.
    Spill(CellRef),
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

struct Lexer<'a> {
    src: &'a str,
    pos: usize,
}

/// Split formula text (without the leading `=`) into tokens.
pub fn tokenize(src: &str) -> Result<Vec<Token>, String> {
    let mut lx = Lexer { src, pos: 0 };
    let mut out = Vec::new();
    while let Some(tok) = lx.next_token()? {
        out.push(tok);
    }
    Ok(out)
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '.' || c == '$'
}

impl Lexer<'_> {
    fn rest(&self) -> &str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += c.len_utf8();
            true
        } else {
            false
        }
    }

    fn take_while(&mut self, pred: impl Fn(char) -> bool) -> &str {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if !pred(c) {
                break;
            }
            self.pos += c.len_utf8();
        }
        &self.src[start..self.pos]
    }

    fn next_token(&mut self) -> Result<Option<Token>, String> {
        self.take_while(char::is_whitespace);
        let Some(c) = self.peek() else {
            return Ok(None);
        };
        if matches!(c, '0'..='9' | '$')
            && let Some((start, end)) = self.row_range()
        {
            return Ok(Some(Token::RowRange { sheet: None, start, end }));
        }
        let tok = match c {
            '0'..='9' => self.number()?,
            '.' if self.rest()[1..].starts_with(|d: char| d.is_ascii_digit()) => self.number()?,
            '"' => self.string()?,
            '#' => self.error_literal()?,
            '\'' => {
                let sheet = self.quoted_sheet()?;
                self.after_sheet(sheet)?
            }
            c if c.is_alphabetic() || c == '_' || c == '$' || c == '\\' => self.word()?,
            '[' => {
                let spec = self.bracketed()?;
                // `[1]Prices!B2`: a sheet in another workbook (Excel numbers
                // the linked workbooks).
                let save = self.pos;
                let name = self.take_while(is_word_char).to_string();
                if !name.is_empty() && self.eat('!') {
                    self.after_sheet(format!("[{}]{}", spec, name))?
                } else {
                    self.pos = save;
                    Token::Structured { table: None, spec }
                }
            }
            _ => {
                self.bump();
                match c {
                    '(' => Token::LParen,
                    ')' => Token::RParen,
                    ',' => Token::Comma,
                    ':' => Token::Colon,
                    '+' => Token::Plus,
                    '-' => Token::Minus,
                    '*' => Token::Star,
                    '/' => Token::Slash,
                    '^' => Token::Caret,
                    '&' => Token::Amp,
                    '%' => Token::Percent,
                    '{' => Token::LBrace,
                    '}' => Token::RBrace,
                    ';' => Token::Semicolon,
                    '@' => Token::At,
                    '=' => Token::Eq,
                    '<' if self.eat('>') => Token::Ne,
                    '<' if self.eat('=') => Token::Le,
                    '<' => Token::Lt,
                    '>' if self.eat('=') => Token::Ge,
                    '>' => Token::Gt,
                    other => return Err(format!("Unexpected character '{}'", other)),
                }
            }
        };
        Ok(Some(tok))
    }

    fn number(&mut self) -> Result<Token, String> {
        let start = self.pos;
        self.take_while(|c| c.is_ascii_digit());
        if self.eat('.') {
            self.take_while(|c| c.is_ascii_digit());
        }
        // Exponent only if digits follow: `1E5`, `2.5e-3`.
        let rest = self.rest();
        if rest.starts_with(['e', 'E']) {
            let after = &rest[1..];
            let after = after.strip_prefix(['+', '-']).unwrap_or(after);
            if after.starts_with(|c: char| c.is_ascii_digit()) {
                self.pos += rest.len() - after.len();
                self.take_while(|c| c.is_ascii_digit());
            }
        }
        let text = &self.src[start..self.pos];
        if self.peek() == Some('.') {
            return Err(format!("Invalid number '{}.'", text));
        }
        text.parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(Token::Number)
            .ok_or_else(|| format!("Invalid number '{}'", text))
    }

    fn string(&mut self) -> Result<Token, String> {
        self.bump(); // opening quote
        let mut s = String::new();
        loop {
            match self.bump() {
                None => return Err("Text is missing its closing quote (\")".to_string()),
                Some('"') if self.eat('"') => s.push('"'),
                Some('"') => return Ok(Token::Text(s)),
                Some(c) => s.push(c),
            }
        }
    }

    fn error_literal(&mut self) -> Result<Token, String> {
        let rest = self.rest();
        for kind in ErrorKind::ALL {
            let code = kind.code();
            if rest.len() >= code.len() && rest[..code.len()].eq_ignore_ascii_case(code) {
                self.pos += code.len();
                return Ok(Token::Error(kind));
            }
        }
        Err(format!("Unknown error value '{}'", rest.split(|c: char| c.is_whitespace() || c == ',' || c == ')').next().unwrap_or("#")))
    }

    fn quoted_sheet(&mut self) -> Result<String, String> {
        self.bump(); // opening quote
        let mut s = String::new();
        loop {
            match self.bump() {
                None => return Err("Sheet name is missing its closing quote (')".to_string()),
                Some('\'') if self.eat('\'') => s.push('\''),
                Some('\'') => break,
                Some(c) => s.push(c),
            }
        }
        if !self.eat('!') {
            return Err(format!("Expected '!' after sheet name '{}'", s));
        }
        Ok(s)
    }

    /// `1:3` or `$2:$2` (rows, 0-based, and whether each is absolute), if
    /// the reader is on one; otherwise nothing is read.
    fn row_range(&mut self) -> Option<((u32, bool), (u32, bool))> {
        let save = self.pos;
        let row = |lx: &mut Self| -> Option<(u32, bool)> {
            let abs = lx.eat('$');
            let digits = lx.take_while(|c| c.is_ascii_digit());
            let n: u32 = digits.parse().ok()?;
            (1..=MAX_ROW + 1).contains(&n).then(|| (n - 1, abs))
        };
        let found = (|| {
            let start = row(self)?;
            if !self.eat(':') {
                return None;
            }
            let end = row(self)?;
            // `1:2.5` or `2:3A` are not rows.
            if self.peek().is_some_and(|c| is_word_char(c) || c == '(') {
                return None;
            }
            Some((start, end))
        })();
        if found.is_none() {
            self.pos = save;
        }
        found
    }

    /// A reference following `Sheet!`.
    fn after_sheet(&mut self, sheet: String) -> Result<Token, String> {
        if let Some((start, end)) = self.row_range() {
            return Ok(Token::RowRange { sheet: Some(sheet), start, end });
        }
        let word = self.take_while(|c| c.is_ascii_alphanumeric() || c == '$').to_string();
        if let Some(a) = parse_a1(&word) {
            let r = CellRef { sheet: Some(sheet), col: a.col, row: a.row, abs_col: a.abs_col, abs_row: a.abs_row };
            return Ok(self.maybe_spill(r));
        }
        if let Some(start) = parse_col_ref(&word)
            && let Some(end) = self.col_range_end() {
                return Ok(Token::ColRange { sheet: Some(sheet), start, end });
            }
        Err(format!("Invalid reference '{}!{}'", sheet, word))
    }

    /// After a column like `A`, try to read `:B`. Restores position on failure.
    fn col_range_end(&mut self) -> Option<(u32, bool)> {
        let save = self.pos;
        if self.eat(':') {
            let word = self.take_while(|c| c.is_ascii_alphabetic() || c == '$').to_string();
            let next_is_digit = self.peek().is_some_and(|c| c.is_ascii_digit());
            if !next_is_digit
                && let Some(end) = parse_col_ref(&word) {
                    return Some(end);
                }
        }
        self.pos = save;
        None
    }

    /// The text between `[` and its matching `]` (the reader is on the `[`).
    /// Inside, `'` escapes the next character, as in Excel's column names.
    fn bracketed(&mut self) -> Result<String, String> {
        self.bump(); // [
        let start = self.pos;
        let mut depth = 1;
        while let Some(c) = self.bump() {
            match c {
                '\'' => {
                    self.bump();
                }
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(self.src[start..self.pos - 1].to_string());
                    }
                }
                _ => {}
            }
        }
        Err("A table reference is missing its closing ']'".to_string())
    }

    fn word(&mut self) -> Result<Token, String> {
        let word = self.take_while(|c| is_word_char(c) || c == '\\').to_string();
        if self.eat('!') {
            return self.after_sheet(word);
        }
        if self.peek() == Some('[') && !word.contains('$') {
            let spec = self.bracketed()?;
            return Ok(Token::Structured { table: Some(word), spec });
        }
        // `LOG10(` is a function even though LOG10 is also a valid cell.
        if self.peek() == Some('(') && !word.contains('$') {
            // Excel files mark newer functions as `_xlfn.CONCAT`.
            let mut name = word.to_ascii_uppercase();
            while let Some(rest) = name.strip_prefix("_XLFN.").or_else(|| name.strip_prefix("_XLWS.")) {
                name = rest.to_string();
            }
            return Ok(Token::Func(name));
        }
        if let Some(a) = parse_a1(&word) {
            let r = CellRef { sheet: None, col: a.col, row: a.row, abs_col: a.abs_col, abs_row: a.abs_row };
            return Ok(self.maybe_spill(r));
        }
        if let Some(start) = parse_col_ref(&word)
            && let Some(end) = self.col_range_end() {
                return Ok(Token::ColRange { sheet: None, start, end });
            }
        if word.eq_ignore_ascii_case("TRUE") {
            return Ok(Token::Bool(true));
        }
        if word.eq_ignore_ascii_case("FALSE") {
            return Ok(Token::Bool(false));
        }
        if word.contains('$') {
            return Err(format!("Invalid reference '{}'", word));
        }
        // Excel files mark LAMBDA and LET parameters as `_xlpm.x`.
        let word = match word.get(..6) {
            Some(p) if p.eq_ignore_ascii_case("_xlpm.") && word.len() > 6 => word[6..].to_string(),
            _ => word,
        };
        Ok(Token::Name(word))
    }

    /// `A1#` is the spill range of A1; a plain `A1` is a cell.
    fn maybe_spill(&mut self, r: CellRef) -> Token {
        if self.peek() == Some('#') {
            self.bump();
            Token::Spill(r)
        } else {
            Token::Ref(r)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(col: u32, row: u32) -> Token {
        Token::Ref(CellRef { sheet: None, col, row, abs_col: false, abs_row: false })
    }

    #[test]
    fn numbers() {
        assert_eq!(tokenize("1.5e3").unwrap(), vec![Token::Number(1500.0)]);
        assert_eq!(tokenize(".5").unwrap(), vec![Token::Number(0.5)]);
        assert_eq!(tokenize("2E-2").unwrap(), vec![Token::Number(0.02)]);
        assert!(tokenize("1.2.3").is_err());
        // `1E` with no digits is a number followed by a name, which the parser rejects.
        assert_eq!(tokenize("1E").unwrap(), vec![Token::Number(1.0), Token::Name("E".into())]);
    }

    #[test]
    fn references_and_functions() {
        assert_eq!(tokenize("A1:B2").unwrap(), vec![r(0, 0), Token::Colon, r(1, 1)]);
        assert_eq!(tokenize("log10(A1)").unwrap()[0], Token::Func("LOG10".into()));
        assert_eq!(tokenize("_xlfn.CONCAT(A1)").unwrap()[0], Token::Func("CONCAT".into()));
        assert_eq!(tokenize("_xlfn._xlws.FILTER(A1)").unwrap()[0], Token::Func("FILTER".into()));
        assert_eq!(tokenize("LOG10").unwrap(), vec![r(8508, 9)]);
        assert_eq!(
            tokenize("$A$1").unwrap(),
            vec![Token::Ref(CellRef { sheet: None, col: 0, row: 0, abs_col: true, abs_row: true })]
        );
        assert_eq!(
            tokenize("'My Sheet'!B3").unwrap(),
            vec![Token::Ref(CellRef { sheet: Some("My Sheet".into()), col: 1, row: 2, abs_col: false, abs_row: false })]
        );
        assert_eq!(
            tokenize("Data!A:C").unwrap(),
            vec![Token::ColRange { sheet: Some("Data".into()), start: (0, false), end: (2, false) }]
        );
        assert_eq!(
            tokenize("SUM(B:B)").unwrap()[2],
            Token::ColRange { sheet: None, start: (1, false), end: (1, false) }
        );
    }

    #[test]
    fn operators_strings_errors() {
        assert_eq!(
            tokenize("a<>b<=c>=d").unwrap().iter().filter(|t| matches!(t, Token::Ne | Token::Le | Token::Ge)).count(),
            3
        );
        assert_eq!(tokenize("\"say \"\"hi\"\"\"").unwrap(), vec![Token::Text("say \"hi\"".into())]);
        assert!(tokenize("\"open").is_err());
        assert_eq!(tokenize("#n/a").unwrap(), vec![Token::Error(ErrorKind::NA)]);
        assert_eq!(tokenize("50%").unwrap(), vec![Token::Number(50.0), Token::Percent]);
        assert_eq!(tokenize("true").unwrap(), vec![Token::Bool(true)]);
        assert_eq!(tokenize("@A1").unwrap()[0], Token::At);
        assert_eq!(tokenize("{1;2}").unwrap()[2], Token::Semicolon);
        assert_eq!(tokenize("A1#").unwrap(), vec![Token::Spill(CellRef { sheet: None, col: 0, row: 0, abs_col: false, abs_row: false })]);
        assert_eq!(tokenize("_xlpm.x").unwrap(), vec![Token::Name("x".into())]);
        assert!(tokenize("A1 ! 2").is_err());
    }

    #[test]
    fn structured_references() {
        assert_eq!(
            tokenize("Sales[Amount]").unwrap(),
            vec![Token::Structured { table: Some("Sales".into()), spec: "Amount".into() }]
        );
        assert_eq!(
            tokenize("SUM(Sales[[#Data],[Unit Price]])").unwrap()[2],
            Token::Structured { table: Some("Sales".into()), spec: "[#Data],[Unit Price]".into() }
        );
        assert_eq!(tokenize("[@Qty]*2").unwrap()[0], Token::Structured { table: None, spec: "@Qty".into() });
        assert_eq!(
            tokenize("T[Price '[USD']]").unwrap(),
            vec![Token::Structured { table: Some("T".into()), spec: "Price '[USD']".into() }]
        );
        assert!(tokenize("T[open").is_err());
    }
}
