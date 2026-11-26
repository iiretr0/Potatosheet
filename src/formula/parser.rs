use crate::formula::lexer::{CellCoordToken, Lexer, Token};

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Number(f64),
    String(String),
    Boolean(bool),
    CellRef(CellCoordToken),
    Range(CellCoordToken, CellCoordToken),
    FunctionCall { name: String, args: Vec<Expr> },
    UnaryOp { op: UnaryOperator, expr: Box<Expr> },
    BinaryOp {
        left: Box<Expr>,
        op: BinaryOperator,
        right: Box<Expr>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UnaryOperator {
    Plus,
    Minus,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BinaryOperator {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
}

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    pub fn from_tokens(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    pub fn new(mut lexer: Lexer<'_>) -> Result<Self, String> {
        let mut tokens = Vec::new();
        loop {
            let tok = lexer.next_token()?;
            if tok == Token::EndOfInput {
                break;
            }
            tokens.push(tok);
        }
        Ok(Self { tokens, pos: 0 })
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let tok = self.tokens.get(self.pos).cloned();
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    pub fn parse(&mut self) -> Result<Expr, String> {
        if self.tokens.is_empty() {
            return Err("Empty expression".to_string());
        }
        let expr = self.parse_expr(1)?;
        if let Some(extra) = self.peek() {
            return Err(format!("Unexpected trailing token: {:?}", extra));
        }
        Ok(expr)
    }

    fn parse_expr(&mut self, min_precedence: i8) -> Result<Expr, String> {
        let mut left = self.parse_primary()?;

        loop {
            let Some(op) = self.peek_binary_op() else {
                break;
            };
            let prec = binary_precedence(op);
            if prec < min_precedence {
                break;
            }

            self.next(); // consume binary operator
            let next_min_prec = match op {
                BinaryOperator::Pow => prec, // right-associative
                _ => prec + 1,
            };
            let right = self.parse_expr(next_min_prec)?;
            left = Expr::BinaryOp {
                left: Box::new(left),
                op,
                right: Box::new(right),
            };
        }

        Ok(left)
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.next() {
            Some(Token::Number(n)) => Ok(Expr::Number(n)),
            Some(Token::String(s)) => Ok(Expr::String(s)),
            Some(Token::Boolean(b)) => Ok(Expr::Boolean(b)),
            Some(Token::CellReference(coord)) => {
                if self.peek() == Some(&Token::RangeOperator) {
                    self.next(); // consume RangeOperator
                    let end_coord = match self.next() {
                        Some(Token::CellReference(end)) => end,
                        _ => return Err("Expected cell reference after range operator".to_string()),
                    };
                    Ok(Expr::Range(coord, end_coord))
                } else {
                    Ok(Expr::CellRef(coord))
                }
            }
            Some(Token::Identifier(name)) => {
                if self.peek() == Some(&Token::LeftParen) {
                    self.next(); // consume LeftParen
                    let mut args = Vec::new();
                    if self.peek() != Some(&Token::RightParen) {
                        loop {
                            args.push(self.parse_expr(1)?);
                            if self.peek() == Some(&Token::RightParen) {
                                break;
                            }
                            if self.next() != Some(Token::Comma) {
                                return Err("Expected comma or right parenthesis".to_string());
                            }
                        }
                    }
                    if self.next() != Some(Token::RightParen) {
                        return Err("Expected closing parenthesis".to_string());
                    }
                    Ok(Expr::FunctionCall { name, args })
                } else {
                    Err(format!("Unexpected identifier: {}", name))
                }
            }
            Some(Token::LeftParen) => {
                let expr = self.parse_expr(1)?;
                if self.next() != Some(Token::RightParen) {
                    Err("Expected closing parenthesis".to_string())
                } else {
                    Ok(expr)
                }
            }
            Some(Token::Plus) => {
                let expr = self.parse_expr(unary_precedence())?;
                Ok(Expr::UnaryOp {
                    op: UnaryOperator::Plus,
                    expr: Box::new(expr),
                })
            }
            Some(Token::Minus) => {
                let expr = self.parse_expr(unary_precedence())?;
                Ok(Expr::UnaryOp {
                    op: UnaryOperator::Minus,
                    expr: Box::new(expr),
                })
            }
            Some(Token::RightParen) => Err("Unexpected closing parenthesis".to_string()),
            Some(Token::Comma) => Err("Unexpected comma".to_string()),
            Some(Token::RangeOperator) => Err("Unexpected range operator".to_string()),
            Some(other) => Err(format!("Unexpected token: {:?}", other)),
            None => Err("Unexpected end of expression".to_string()),
        }
    }

    fn peek_binary_op(&self) -> Option<BinaryOperator> {
        match self.peek()? {
            Token::Plus => Some(BinaryOperator::Add),
            Token::Minus => Some(BinaryOperator::Sub),
            Token::Multiply => Some(BinaryOperator::Mul),
            Token::Divide => Some(BinaryOperator::Div),
            Token::Power => Some(BinaryOperator::Pow),
            Token::Concatenate => Some(BinaryOperator::Concat),
            Token::Equal => Some(BinaryOperator::Eq),
            Token::NotEqual => Some(BinaryOperator::Ne),
            Token::LessThan => Some(BinaryOperator::Lt),
            Token::GreaterThan => Some(BinaryOperator::Gt),
            Token::LessThanOrEqual => Some(BinaryOperator::Le),
            Token::GreaterThanOrEqual => Some(BinaryOperator::Ge),
            _ => None,
        }
    }
}

fn binary_precedence(op: BinaryOperator) -> i8 {
    match op {
        BinaryOperator::Eq
        | BinaryOperator::Ne
        | BinaryOperator::Lt
        | BinaryOperator::Gt
        | BinaryOperator::Le
        | BinaryOperator::Ge => 1,
        BinaryOperator::Concat => 2,
        BinaryOperator::Add | BinaryOperator::Sub => 3,
        BinaryOperator::Mul | BinaryOperator::Div => 4,
        BinaryOperator::Pow => 5,
    }
}

fn unary_precedence() -> i8 {
    6
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formula::lexer::Lexer;

    fn parse(input: &str) -> Result<Expr, String> {
        let lexer = Lexer::new(input);
        let mut parser = Parser::new(lexer)?;
        parser.parse()
    }

    #[test]
    fn test_number() {
        assert_eq!(parse("42"), Ok(Expr::Number(42.0)));
    }

    #[test]
    fn test_string() {
        assert_eq!(parse("\"hello\""), Ok(Expr::String("hello".to_string())));
    }

    #[test]
    fn test_boolean() {
        assert_eq!(parse("TRUE"), Ok(Expr::Boolean(true)));
        assert_eq!(parse("FALSE"), Ok(Expr::Boolean(false)));
    }

    #[test]
    fn test_cell_ref() {
        assert_eq!(
            parse("A1"),
            Ok(Expr::CellRef(CellCoordToken::new(0, 0)))
        );
    }

    #[test]
    fn test_range() {
        assert_eq!(
            parse("A1:B10"),
            Ok(Expr::Range(
                CellCoordToken::new(0, 0),
                CellCoordToken::new(9, 1)
            ))
        );
    }

    #[test]
    fn test_function_call() {
        assert_eq!(
            parse("SUM(A1:B10, 5)"),
            Ok(Expr::FunctionCall {
                name: "SUM".to_string(),
                args: vec![
                    Expr::Range(
                        CellCoordToken::new(0, 0),
                        CellCoordToken::new(9, 1)
                    ),
                    Expr::Number(5.0)
                ]
            })
        );
    }

    #[test]
    fn test_arithmetic_precedence() {
        assert_eq!(
            parse("2 + 3 * 4"),
            Ok(Expr::BinaryOp {
                left: Box::new(Expr::Number(2.0)),
                op: BinaryOperator::Add,
                right: Box::new(Expr::BinaryOp {
                    left: Box::new(Expr::Number(3.0)),
                    op: BinaryOperator::Mul,
                    right: Box::new(Expr::Number(4.0)),
                }),
            })
        );
    }

    #[test]
    fn test_parentheses() {
        assert_eq!(
            parse("(2 + 3) * 4"),
            Ok(Expr::BinaryOp {
                left: Box::new(Expr::BinaryOp {
                    left: Box::new(Expr::Number(2.0)),
                    op: BinaryOperator::Add,
                    right: Box::new(Expr::Number(3.0)),
                }),
                op: BinaryOperator::Mul,
                right: Box::new(Expr::Number(4.0)),
            })
        );
    }

    #[test]
    fn test_unary_minus() {
        assert_eq!(
            parse("-5"),
            Ok(Expr::UnaryOp {
                op: UnaryOperator::Minus,
                expr: Box::new(Expr::Number(5.0)),
            })
        );
    }

    #[test]
    fn test_unary_plus() {
        assert_eq!(
            parse("+5"),
            Ok(Expr::UnaryOp {
                op: UnaryOperator::Plus,
                expr: Box::new(Expr::Number(5.0)),
            })
        );
    }

    #[test]
    fn test_exponentiation() {
        assert_eq!(
            parse("2^3^2"),
            Ok(Expr::BinaryOp {
                left: Box::new(Expr::Number(2.0)),
                op: BinaryOperator::Pow,
                right: Box::new(Expr::BinaryOp {
                    left: Box::new(Expr::Number(3.0)),
                    op: BinaryOperator::Pow,
                    right: Box::new(Expr::Number(2.0)),
                }),
            })
        );
    }

    #[test]
    fn test_invalid_syntax() {
        assert!(parse("2 * * 3").is_err());
        assert!(parse("2 +").is_err());
        assert!(parse("SUM(A1:B10, 5").is_err());
    }
}