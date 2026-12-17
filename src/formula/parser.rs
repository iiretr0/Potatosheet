//! Tokens → syntax tree, with Excel's operator precedence.
//!
//! From tightest to loosest: `:` (range), unary `-`/`+`, `%`, `^`, `*` `/`,
//! `+` `-`, `&`, comparisons. Like Excel, `^` is left-associative
//! (`2^3^2` = 64) and negation binds tighter than `^` (`-2^2` = 4).

use crate::formula::ast::{BinOp, CellRef, Expr, RangeRef, StructRef, UnaryOp};
use crate::formula::lexer::{tokenize, Token};
use crate::model::address::MAX_COL;

/// Parse formula text (without the leading `=`).
pub fn parse_formula(src: &str) -> Result<Expr, String> {
    let tokens = tokenize(src)?;
    if tokens.is_empty() {
        return Err("The formula is empty".to_string());
    }
    let mut p = Parser { tokens, pos: 0 };
    let expr = p.expr(0)?;
    match p.peek() {
        None => Ok(expr),
        Some(Token::RParen) => Err("There is a ')' without a matching '('".to_string()),
        Some(t) => Err(format!("Unexpected {} after a complete expression", describe(t))),
    }
}

const UNARY_BP: u8 = 11;
const PERCENT_BP: u8 = 13;

/// (left, right) binding power of an infix operator.
fn infix_bp(op: BinOp) -> (u8, u8) {
    match op {
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => (1, 2),
        BinOp::Concat => (3, 4),
        BinOp::Add | BinOp::Sub => (5, 6),
        BinOp::Mul | BinOp::Div => (7, 8),
        BinOp::Pow => (9, 10),
        // Binds tighter than everything else, as in Excel: `A1:INDEX(…)+1`.
        BinOp::Range => (15, 16),
    }
}

fn describe(t: &Token) -> String {
    match t {
        Token::Number(n) => format!("number {}", n),
        Token::Text(s) => format!("text \"{}\"", s),
        Token::Bool(b) => (if *b { "TRUE" } else { "FALSE" }).to_string(),
        Token::Error(e) => e.code().to_string(),
        Token::Ref(r) => format!("reference {}", r),
        Token::ColRange { .. } => "column range".to_string(),
        Token::RowRange { .. } => "row range".to_string(),
        Token::Func(n) => format!("function {}", n),
        Token::Name(n) => format!("name '{}'", n),
        Token::Structured { .. } => "table reference".to_string(),
        Token::LParen => "'('".into(),
        Token::RParen => "')'".into(),
        Token::Comma => "','".into(),
        Token::Colon => "':'".into(),
        Token::Plus => "'+'".into(),
        Token::Minus => "'-'".into(),
        Token::Star => "'*'".into(),
        Token::Slash => "'/'".into(),
        Token::Caret => "'^'".into(),
        Token::Amp => "'&'".into(),
        Token::Percent => "'%'".into(),
        Token::Eq => "'='".into(),
        Token::Ne => "'<>'".into(),
        Token::Lt => "'<'".into(),
        Token::Le => "'<='".into(),
        Token::Gt => "'>'".into(),
        Token::Ge => "'>='".into(),
        Token::LBrace => "'{'".into(),
        Token::RBrace => "'}'".into(),
        Token::Semicolon => "';'".into(),
        Token::At => "'@'".into(),
        Token::Spill(r) => format!("spill range {}#", r),
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let t = self.tokens.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn infix_op(&self) -> Option<BinOp> {
        Some(match self.peek()? {
            Token::Plus => BinOp::Add,
            Token::Minus => BinOp::Sub,
            Token::Star => BinOp::Mul,
            Token::Slash => BinOp::Div,
            Token::Caret => BinOp::Pow,
            Token::Amp => BinOp::Concat,
            Token::Eq => BinOp::Eq,
            Token::Ne => BinOp::Ne,
            Token::Lt => BinOp::Lt,
            Token::Le => BinOp::Le,
            Token::Gt => BinOp::Gt,
            Token::Ge => BinOp::Ge,
            Token::Colon => BinOp::Range,
            _ => return None,
        })
    }

    fn expr(&mut self, min_bp: u8) -> Result<Expr, String> {
        let mut lhs = self.prefix()?;
        loop {
            if self.peek() == Some(&Token::Percent) {
                if PERCENT_BP < min_bp {
                    break;
                }
                self.next();
                lhs = Expr::Percent(Box::new(lhs));
                continue;
            }
            let Some(op) = self.infix_op() else {
                break;
            };
            let (l_bp, r_bp) = infix_bp(op);
            if l_bp < min_bp {
                break;
            }
            self.next();
            let rhs = self.expr(r_bp)?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    /// A primary expression, then any calls on its result: `LAMBDA(x,x)(1)`.
    fn prefix(&mut self) -> Result<Expr, String> {
        let mut e = self.primary()?;
        while matches!(e, Expr::Call(..) | Expr::Paren(_) | Expr::Invoke(..)) && self.peek() == Some(&Token::LParen) {
            self.next();
            let args = self.args("(…)")?;
            e = Expr::Invoke(Box::new(e), args);
        }
        Ok(e)
    }

    fn primary(&mut self) -> Result<Expr, String> {
        let Some(tok) = self.next() else {
            return Err("The formula ends too early".to_string());
        };
        Ok(match tok {
            Token::Number(n) => Expr::Number(n),
            Token::Text(s) => Expr::Text(s),
            Token::Bool(b) => Expr::Bool(b),
            Token::Error(e) => Expr::Error(e),
            Token::Minus => Expr::Unary(UnaryOp::Neg, Box::new(self.expr(UNARY_BP)?)),
            Token::Plus => Expr::Unary(UnaryOp::Plus, Box::new(self.expr(UNARY_BP)?)),
            Token::At => Expr::Unary(UnaryOp::Implicit, Box::new(self.expr(UNARY_BP)?)),
            Token::LBrace => self.array_constant()?,
            Token::Spill(r) => Expr::Spill(r),
            Token::LParen => {
                let inner = self.expr(0)?;
                if self.next() != Some(Token::RParen) {
                    return Err("A '(' is missing its closing ')'".to_string());
                }
                Expr::Paren(Box::new(inner))
            }
            Token::Ref(start) => {
                // `A1:B2` is read here; `A1:INDEX(…)` is the range operator.
                if self.peek() == Some(&Token::Colon) && matches!(self.tokens.get(self.pos + 1), Some(Token::Ref(_))) {
                    self.next();
                    match self.next() {
                        Some(Token::Ref(end)) => range(start, end)?,
                        _ => return Err(format!("Expected a cell after '{}:'", start)),
                    }
                } else if self.peek() == Some(&Token::Colon)
                    && matches!(self.tokens.get(self.pos + 1), Some(Token::Number(_) | Token::Text(_) | Token::Bool(_) | Token::Error(_)))
                {
                    return Err(format!("Expected a cell after '{}:'", start));
                } else {
                    Expr::Ref(start)
                }
            }
            Token::ColRange { sheet, start, end } => Expr::range(RangeRef {
                sheet: sheet.clone(),
                start: CellRef { sheet: None, col: start.0, row: 0, abs_col: start.1, abs_row: false },
                end: CellRef { sheet: None, col: end.0, row: 0, abs_col: end.1, abs_row: false },
                whole_columns: true,
                whole_rows: false,
            }),
            Token::RowRange { sheet, start, end } => Expr::range(RangeRef {
                sheet: sheet.clone(),
                start: CellRef { sheet: None, col: 0, row: start.0, abs_col: true, abs_row: start.1 },
                end: CellRef { sheet: None, col: MAX_COL, row: end.0, abs_col: true, abs_row: end.1 },
                whole_columns: false,
                whole_rows: true,
            }),
            Token::Func(name) => {
                if self.next() != Some(Token::LParen) {
                    return Err(format!("Expected '(' after {}", name));
                }
                let args = self.args(&name)?;
                Expr::Call(name, args)
            }
            Token::Name(n) => Expr::Name(n),
            Token::Structured { table, spec } => Expr::structured(StructRef { table, spec }),
            other => return Err(format!("Unexpected {}", describe(&other))),
        })
    }

    /// `{1,2;3,4}` after the `{`: constants only, every row the same length.
    fn array_constant(&mut self) -> Result<Expr, String> {
        let mut rows = vec![Vec::new()];
        loop {
            let negative = self.peek() == Some(&Token::Minus);
            if negative {
                self.next();
            }
            let item = match self.next() {
                Some(Token::Number(n)) => Expr::Number(if negative { -n } else { n }),
                Some(Token::Text(s)) if !negative => Expr::Text(s),
                Some(Token::Bool(b)) if !negative => Expr::Bool(b),
                Some(Token::Error(e)) if !negative => Expr::Error(e),
                _ => return Err("An array constant { } can only hold numbers, text, TRUE/FALSE and errors".to_string()),
            };
            rows.last_mut().expect("a row").push(item);
            match self.next() {
                Some(Token::Comma) => {}
                Some(Token::Semicolon) => rows.push(Vec::new()),
                Some(Token::RBrace) => break,
                _ => return Err("An array constant is missing its closing '}'".to_string()),
            }
        }
        if rows.iter().any(|r| r.len() != rows[0].len()) {
            return Err("Every row of an array constant needs the same number of values".to_string());
        }
        Ok(Expr::Array(rows))
    }

    /// Arguments after `NAME(`, through the closing `)`. Empty slots are `Missing`.
    fn args(&mut self, name: &str) -> Result<Vec<Expr>, String> {
        let mut args = Vec::new();
        if self.peek() == Some(&Token::RParen) {
            self.next();
            return Ok(args);
        }
        loop {
            if matches!(self.peek(), Some(Token::Comma) | Some(Token::RParen)) {
                args.push(Expr::Missing);
            } else {
                args.push(self.expr(0)?);
            }
            match self.next() {
                Some(Token::Comma) => continue,
                Some(Token::RParen) => return Ok(args),
                None => return Err(format!("{}( is missing its closing ')'", name)),
                Some(t) => return Err(format!("Expected ',' or ')' in {}(), found {}", name, describe(&t))),
            }
        }
    }
}

/// Build `start:end`. The sheet comes from `start`; `end` may repeat it.
fn range(mut start: CellRef, mut end: CellRef) -> Result<Expr, String> {
    let sheet = start.sheet.take();
    if let Some(end_sheet) = end.sheet.take()
        && sheet.as_deref().is_none_or(|s| !s.eq_ignore_ascii_case(&end_sheet)) {
            return Err("A range must stay on one sheet".to_string());
        }
    Ok(Expr::range(RangeRef { sheet, start, end, whole_columns: false, whole_rows: false }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parse and print back, to check structure via explicit grouping.
    fn shape(src: &str) -> String {
        fn go(e: &Expr) -> String {
            match e {
                Expr::Binary(op, a, b) => format!("({}{}{})", go(a), op.symbol(), go(b)),
                Expr::Unary(UnaryOp::Neg, a) => format!("(-{})", go(a)),
                Expr::Percent(a) => format!("({}%)", go(a)),
                Expr::Paren(a) => go(a),
                other => other.to_string(),
            }
        }
        go(&parse_formula(src).unwrap())
    }

    #[test]
    fn precedence_matches_excel() {
        assert_eq!(shape("1+2*3"), "(1+(2*3))");
        assert_eq!(shape("-2^2"), "((-2)^2)");
        assert_eq!(shape("2^3^2"), "((2^3)^2)");
        assert_eq!(shape("2^-1"), "(2^(-1))");
        assert_eq!(shape("50%^2"), "((50%)^2)");
        assert_eq!(shape("1+2&3"), "((1+2)&3)");
        assert_eq!(shape("A1+1>B1*2"), "((A1+1)>(B1*2))");
        assert_eq!(shape("(1+2)*3"), "((1+2)*3)");
    }

    #[test]
    fn calls_ranges_and_printing() {
        let src = "SUM($A$1:B10,'My Sheet'!C3,D:D)/COUNT(A1:A9)";
        assert_eq!(parse_formula(src).unwrap().to_string(), src);
        assert_eq!(parse_formula("if(a1>0,\"yes\",)").unwrap().to_string(), "IF(A1>0,\"yes\",)");
        assert_eq!(parse_formula("TODAY()").unwrap(), Expr::Call("TODAY".into(), vec![]));
        assert_eq!(parse_formula("Data!A1:Data!B2").unwrap().to_string(), "Data!A1:B2");
        for src in [
            "SUM(A1:INDEX(A:A,COUNTA(A:A)))",
            "SUM(INDEX(A1:A3,2):A3)",
            "SUM(Sales[Amount])*Rate",
            "Sales[[#Headers],[Qty]]",
            "[@Qty]*2",
            "COUNTA(Sales)",
            "{1,2;3,-4}",
            "{\"a\",TRUE,#N/A}",
            "SUM(A1#)",
            "@A1:A9",
            "LAMBDA(x,x*2)(5)",
            "LET(f,LAMBDA(a,b,a+b),F(1,2))",
        ] {
            assert_eq!(parse_formula(src).unwrap().to_string(), src);
        }
    }

    #[test]
    fn helpful_errors() {
        assert!(parse_formula("").is_err());
        assert!(parse_formula("SUM(1,2").unwrap_err().contains("closing"));
        assert!(parse_formula("(1+2").unwrap_err().contains("closing"));
        assert!(parse_formula("1+2)").unwrap_err().contains("matching"));
        assert!(parse_formula("1+").is_err());
        assert!(parse_formula("A1:5").is_err());
        assert!(parse_formula("Sheet1!A1:Sheet2!B2").is_err());
        assert!(parse_formula("1 2").is_err());
        assert!(parse_formula("{1,2;3}").unwrap_err().contains("same number"));
        assert!(parse_formula("{A1}").is_err());
        assert!(parse_formula("{1,2").is_err());
    }
}
