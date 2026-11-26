use std::iter::Peekable;
use std::str::Chars;

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Number(f64),
    String(String),
    Boolean(bool),
    Identifier(String),
    CellReference(CellCoordToken),
    RangeOperator,
    LeftParen,
    RightParen,
    Comma,
    Plus,
    Minus,
    Multiply,
    Divide,
    Power,
    Concatenate,
    Equal,
    NotEqual,
    LessThan,
    GreaterThan,
    LessThanOrEqual,
    GreaterThanOrEqual,
    EndOfInput,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CellCoordToken {
    pub row: u32,
    pub col: u32,
    pub absolute_row: bool,
    pub absolute_col: bool,
    pub sheet_name: Option<String>,
}

impl std::fmt::Display for CellCoordToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let row_prefix = if self.absolute_row { "$" } else { "" };
        let col_prefix = if self.absolute_col { "$" } else { "" };
        match &self.sheet_name {
            Some(sheet) => write!(
                f,
                "{}!{}{}{}{}",
                sheet,
                col_prefix,
                col_to_letters(self.col),
                row_prefix,
                self.row + 1
            ),
            None => write!(
                f,
                "{}{}{}{}",
                col_prefix,
                col_to_letters(self.col),
                row_prefix,
                self.row + 1
            ),
        }
    }
}

impl CellCoordToken {
    pub fn new(row: u32, col: u32) -> Self {
        Self {
            row,
            col,
            absolute_row: false,
            absolute_col: false,
            sheet_name: None,
        }
    }

    pub fn from_a1(a1: &str) -> Result<Self, String> {
        let mut chars = a1.chars().peekable();
        let mut absolute_row = false;
        let mut absolute_col = false;

        let mut sheet_name = None;
        if chars.peek() == Some(&'\'') {
            chars.next();
            let mut sheet_chars = Vec::new();
            while let Some(c) = chars.next() {
                if c == '\'' {
                    if chars.peek() == Some(&'\'') {
                        sheet_chars.push('\'');
                        chars.next();
                    } else {
                        break;
                    }
                } else {
                    sheet_chars.push(c);
                }
            }
            if chars.peek() != Some(&'!') {
                return Err("Sheet name must be followed by '!'. Got invalid reference.".to_string());
            }
            chars.next();
            sheet_name = Some(sheet_chars.iter().collect::<String>());
        } else if let Some(&'!') = chars.peek() {
            return Err("Sheet name must be quoted if it contains spaces or special characters.".to_string());
        } else if let Some(bang_idx) = a1.find('!') {
            let prefix = &a1[..bang_idx];
            if prefix.is_empty() {
                return Err("Sheet name cannot be empty.".to_string());
            }
            sheet_name = Some(prefix.to_string());
            chars = a1[bang_idx + 1..].chars().peekable();
        }

        if chars.peek() == Some(&'$') {
            absolute_col = true;
            chars.next();
        }

        let mut col_chars = Vec::new();
        while let Some(&c) = chars.peek() {
            if c.is_ascii_alphabetic() {
                col_chars.push(c.to_ascii_uppercase());
                chars.next();
            } else {
                break;
            }
        }

        if col_chars.is_empty() {
            return Err("Expected column reference.".to_string());
        }

        let col = col_to_index(&col_chars.iter().collect::<String>())?;

        if chars.peek() == Some(&'$') {
            absolute_row = true;
            chars.next();
        }

        let mut row_chars = Vec::new();
        while let Some(&c) = chars.peek() {
            if c.is_ascii_digit() {
                row_chars.push(c);
                chars.next();
            } else {
                break;
            }
        }

        if row_chars.is_empty() {
            return Err("Expected row reference.".to_string());
        }

        let row = row_chars
            .iter()
            .copied()
            .collect::<String>()
            .parse::<u32>()
            .map_err(|_| "Invalid row number.".to_string())?;

        Ok(Self {
            row: row.saturating_sub(1),
            col,
            absolute_row,
            absolute_col,
            sheet_name,
        })
    }
}

fn col_to_index(col: &str) -> Result<u32, String> {
    let mut result = 0u32;
    for c in col.chars() {
        let digit = (c.to_ascii_uppercase() as u32)
            .checked_sub('A' as u32 - 1)
            .ok_or_else(|| "Invalid column character.".to_string())?;
        result = result
            .checked_mul(26)
            .and_then(|v| v.checked_add(digit))
            .ok_or_else(|| "Column index overflow.".to_string())?;
    }
    Ok(result.saturating_sub(1))
}

fn col_to_letters(col: u32) -> String {
    let mut col = col + 1;
    let mut result = String::new();
    while col > 0 {
        let remainder = (col - 1) % 26;
        result.insert(0, (remainder as u8 + b'A') as char);
        col = (col - 1) / 26;
    }
    result
}

pub struct Lexer<'a> {
    chars: Peekable<Chars<'a>>,
}

impl<'a> Lexer<'a> {
    pub fn new(input: &'a str) -> Self {
        Self {
            chars: input.chars().peekable(),
        }
    }

    fn parse_coord_after_sheet(
        &mut self,
        sheet_name: Option<String>,
        leading_dollar: bool,
    ) -> Result<CellCoordToken, String> {
        let mut absolute_col = leading_dollar;

        if !absolute_col && self.chars.peek() == Some(&'$') {
            absolute_col = true;
            self.chars.next();
        }

        let mut col_chars = Vec::new();
        while let Some(&c) = self.chars.peek() {
            if c.is_ascii_alphabetic() {
                col_chars.push(c.to_ascii_uppercase());
                self.chars.next();
            } else {
                break;
            }
        }

        if col_chars.is_empty() {
            return Err("Expected column reference.".to_string());
        }

        let col = col_to_index(&col_chars.iter().collect::<String>())?;

        let mut absolute_row = false;
        if self.chars.peek() == Some(&'$') {
            absolute_row = true;
            self.chars.next();
        }

        let mut row_chars = Vec::new();
        while let Some(&c) = self.chars.peek() {
            if c.is_ascii_digit() {
                row_chars.push(c);
                self.chars.next();
            } else {
                break;
            }
        }

        if row_chars.is_empty() {
            return Err("Expected row reference.".to_string());
        }

        let row = row_chars
            .iter()
            .copied()
            .collect::<String>()
            .parse::<u32>()
            .map_err(|_| "Invalid row number.".to_string())?;

        Ok(CellCoordToken {
            row: row.saturating_sub(1),
            col,
            absolute_row,
            absolute_col,
            sheet_name,
        })
    }

    pub fn next_token(&mut self) -> Result<Token, String> {
        loop {
            match self.chars.next() {
                Some(c) => {
                    return match c {
                        '0'..='9' => {
                            let mut num_str = c.to_string();
                            while let Some(&next_char) = self.chars.peek() {
                                if next_char.is_ascii_digit() || next_char == '.' {
                                    num_str.push(next_char);
                                    self.chars.next();
                                } else {
                                    break;
                                }
                            }
                            Ok(Token::Number(
                                num_str.parse::<f64>().map_err(|_| "Invalid number.".to_string())?,
                            ))
                        }
                        '"' => {
                            let mut string_content = String::new();
                            while let Some(next_char) = self.chars.next() {
                                if next_char == '"' {
                                    if self.chars.peek() == Some(&'"') {
                                        string_content.push('"');
                                        self.chars.next();
                                    } else {
                                        break;
                                    }
                                } else {
                                    string_content.push(next_char);
                                }
                            }
                            Ok(Token::String(string_content))
                        }
                        '\'' => {
                            let start_pos = self.chars.clone();
                            let mut sheet_chars = Vec::new();
                            while let Some(ch) = self.chars.next() {
                                if ch == '\'' {
                                    if self.chars.peek() == Some(&'\'') {
                                        sheet_chars.push('\'');
                                        self.chars.next();
                                    } else {
                                        break;
                                    }
                                } else {
                                    sheet_chars.push(ch);
                                }
                            }

                            if self.chars.peek() == Some(&'!') {
                                self.chars.next();
                                let sheet_name = sheet_chars.iter().collect::<String>();
                                let coord = self.parse_coord_after_sheet(Some(sheet_name), false)?;
                                Ok(Token::CellReference(coord))
                            } else {
                                self.chars = start_pos;
                                let mut string_content = String::new();
                                while let Some(next_char) = self.chars.next() {
                                    if next_char == '\'' {
                                        if self.chars.peek() == Some(&'\'') {
                                            string_content.push('\'');
                                            self.chars.next();
                                        } else {
                                            break;
                                        }
                                    } else {
                                        string_content.push(next_char);
                                    }
                                }
                                Ok(Token::String(string_content))
                            }
                        }
                        '$' => {
                            let coord = self.parse_coord_after_sheet(None, true)?;
                            Ok(Token::CellReference(coord))
                        }
                        'A'..='Z' | 'a'..='z' | '_' => {
                            let mut identifier = c.to_string();
                            while let Some(&next_char) = self.chars.peek() {
                                if next_char.is_ascii_alphanumeric() || next_char == '_' {
                                    identifier.push(next_char);
                                    self.chars.next();
                                } else {
                                    break;
                                }
                            }

                            if self.chars.peek() == Some(&'!') {
                                self.chars.next(); // consume '!'
                                let coord = self.parse_coord_after_sheet(Some(identifier), false)?;
                                return Ok(Token::CellReference(coord));
                            }

                            if self.chars.peek() == Some(&'$')
                                && identifier.chars().all(|ch| ch.is_ascii_alphabetic())
                            {
                                let col = col_to_index(&identifier.to_ascii_uppercase())?;
                                self.chars.next(); // consume '$'
                                let mut row_chars = Vec::new();
                                while let Some(&next_c) = self.chars.peek() {
                                    if next_c.is_ascii_digit() {
                                        row_chars.push(next_c);
                                        self.chars.next();
                                    } else {
                                        break;
                                    }
                                }
                                if row_chars.is_empty() {
                                    return Err("Expected row reference.".to_string());
                                }
                                let row = row_chars
                                    .iter()
                                    .copied()
                                    .collect::<String>()
                                    .parse::<u32>()
                                    .map_err(|_| "Invalid row number.".to_string())?;
                                return Ok(Token::CellReference(CellCoordToken {
                                    row: row.saturating_sub(1),
                                    col,
                                    absolute_row: true,
                                    absolute_col: false,
                                    sheet_name: None,
                                }));
                            }

                            if let Ok(coord) = CellCoordToken::from_a1(&identifier) {
                                Ok(Token::CellReference(coord))
                            } else {
                                match identifier.to_lowercase().as_str() {
                                    "true" => Ok(Token::Boolean(true)),
                                    "false" => Ok(Token::Boolean(false)),
                                    _ => Ok(Token::Identifier(identifier)),
                                }
                            }
                        }
                        ':' => Ok(Token::RangeOperator),
                        '(' => Ok(Token::LeftParen),
                        ')' => Ok(Token::RightParen),
                        ',' => Ok(Token::Comma),
                        '+' => Ok(Token::Plus),
                        '-' => Ok(Token::Minus),
                        '*' => Ok(Token::Multiply),
                        '/' => Ok(Token::Divide),
                        '^' => Ok(Token::Power),
                        '&' => Ok(Token::Concatenate),
                        '=' => Ok(Token::Equal),
                        '<' => {
                            if self.chars.peek() == Some(&'=') {
                                self.chars.next();
                                Ok(Token::LessThanOrEqual)
                            } else if self.chars.peek() == Some(&'>') {
                                self.chars.next();
                                Ok(Token::NotEqual)
                            } else {
                                Ok(Token::LessThan)
                            }
                        }
                        '>' => {
                            if self.chars.peek() == Some(&'=') {
                                self.chars.next();
                                Ok(Token::GreaterThanOrEqual)
                            } else {
                                Ok(Token::GreaterThan)
                            }
                        }
                        ' ' | '\t' | '\n' | '\r' => continue,
                        _ => Err(format!("Unexpected character: {}", c)),
                    }
                }
                None => return Ok(Token::EndOfInput),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_numbers() {
        let mut lexer = Lexer::new("123.45");
        assert_eq!(lexer.next_token().unwrap(), Token::Number(123.45));
        assert_eq!(lexer.next_token().unwrap(), Token::EndOfInput);
    }

    #[test]
    fn test_strings() {
        let mut lexer = Lexer::new("\"Hello World\"");
        assert_eq!(lexer.next_token().unwrap(), Token::String("Hello World".to_string()));
        assert_eq!(lexer.next_token().unwrap(), Token::EndOfInput);
    }

    #[test]
    fn test_boolean_literals() {
        let mut lexer = Lexer::new("TRUE FALSE");
        assert_eq!(lexer.next_token().unwrap(), Token::Boolean(true));
        assert_eq!(lexer.next_token().unwrap(), Token::Boolean(false));
        assert_eq!(lexer.next_token().unwrap(), Token::EndOfInput);
    }

    #[test]
    fn test_identifiers() {
        let mut lexer = Lexer::new("SUM");
        assert_eq!(lexer.next_token().unwrap(), Token::Identifier("SUM".to_string()));
        assert_eq!(lexer.next_token().unwrap(), Token::EndOfInput);
    }

    #[test]
    fn test_cell_references() {
        let mut lexer = Lexer::new("A1");
        assert_eq!(lexer.next_token().unwrap(), Token::CellReference(CellCoordToken::new(0, 0)));
        assert_eq!(lexer.next_token().unwrap(), Token::EndOfInput);
    }

    #[test]
    fn test_absolute_references() {
        let mut lexer = Lexer::new("$A$1");
        assert_eq!(
            lexer.next_token().unwrap(),
            Token::CellReference(CellCoordToken {
                row: 0,
                col: 0,
                absolute_row: true,
                absolute_col: true,
                sheet_name: None,
            })
        );
        assert_eq!(lexer.next_token().unwrap(), Token::EndOfInput);
    }

    #[test]
    fn test_mixed_references() {
        let mut lexer = Lexer::new("A$1");
        assert_eq!(
            lexer.next_token().unwrap(),
            Token::CellReference(CellCoordToken {
                row: 0,
                col: 0,
                absolute_row: true,
                absolute_col: false,
                sheet_name: None,
            })
        );
        assert_eq!(lexer.next_token().unwrap(), Token::EndOfInput);
    }

    #[test]
    fn test_ranges() {
        let mut lexer = Lexer::new("A1:B10");
        assert_eq!(
            lexer.next_token().unwrap(),
            Token::CellReference(CellCoordToken {
                row: 0,
                col: 0,
                absolute_row: false,
                absolute_col: false,
                sheet_name: None,
            })
        );
        assert_eq!(lexer.next_token().unwrap(), Token::RangeOperator);
        assert_eq!(
            lexer.next_token().unwrap(),
            Token::CellReference(CellCoordToken {
                row: 9,
                col: 1,
                absolute_row: false,
                absolute_col: false,
                sheet_name: None,
            })
        );
        assert_eq!(lexer.next_token().unwrap(), Token::EndOfInput);
    }

    #[test]
    fn test_sheet_references() {
        let mut lexer = Lexer::new("Sheet1!A1");
        let token = lexer.next_token().unwrap();
        match token {
            Token::CellReference(coord) => {
                assert_eq!(coord.row, 0);
                assert_eq!(coord.col, 0);
                assert_eq!(coord.sheet_name, Some("Sheet1".to_string()));
            }
            _ => panic!("Expected CellReference token"),
        }
        assert_eq!(lexer.next_token().unwrap(), Token::EndOfInput);
    }

    #[test]
    fn test_quoted_sheet_references() {
        let mut lexer = Lexer::new("'My Sheet'!Z20");
        let token = lexer.next_token().unwrap();
        match token {
            Token::CellReference(coord) => {
                assert_eq!(coord.row, 19);
                assert_eq!(coord.col, 25);
                assert_eq!(coord.sheet_name, Some("My Sheet".to_string()));
            }
            _ => panic!("Expected CellReference token"),
        }
        assert_eq!(lexer.next_token().unwrap(), Token::EndOfInput);
    }

    #[test]
    fn test_multi_letter_columns() {
        let mut lexer = Lexer::new("AA20");
        let token = lexer.next_token().unwrap();
        match token {
            Token::CellReference(coord) => {
                assert_eq!(coord.row, 19);
                assert_eq!(coord.col, 26);
            }
            _ => panic!("Expected CellReference token"),
        }
        assert_eq!(lexer.next_token().unwrap(), Token::EndOfInput);
    }

    #[test]
    fn test_absolute_column() {
        let mut lexer = Lexer::new("$AA20");
        let token = lexer.next_token().unwrap();
        match token {
            Token::CellReference(coord) => {
                assert_eq!(coord.row, 19);
                assert_eq!(coord.col, 26);
                assert_eq!(coord.absolute_col, true);
                assert_eq!(coord.absolute_row, false);
            }
            _ => panic!("Expected CellReference token"),
        }
        assert_eq!(lexer.next_token().unwrap(), Token::EndOfInput);
    }

    #[test]
    fn test_absolute_row() {
        let mut lexer = Lexer::new("AA$20");
        let token = lexer.next_token().unwrap();
        match token {
            Token::CellReference(coord) => {
                assert_eq!(coord.row, 19);
                assert_eq!(coord.col, 26);
                assert_eq!(coord.absolute_col, false);
                assert_eq!(coord.absolute_row, true);
            }
            _ => panic!("Expected CellReference token"),
        }
        assert_eq!(lexer.next_token().unwrap(), Token::EndOfInput);
    }
}