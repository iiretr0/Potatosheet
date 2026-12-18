//! A small SQL engine over spreadsheet data, behind the `SQL()` function.
//!
//! Tables are 2-D arrays whose first row holds the column names; the
//! caller decides what a table name means (a sheet table, a defined name,
//! a range such as `[Sheet1!A1:C99]`, or a file such as `'orders.csv'`).
//!
//! Supported:
//! * `SELECT [DISTINCT] … FROM … [JOIN …] [WHERE …] [GROUP BY …]
//!   [HAVING …] [ORDER BY … [ASC|DESC]] [LIMIT n [OFFSET m]]`
//! * `INNER`, `LEFT`, `RIGHT`, `FULL [OUTER]` and `CROSS` joins (`ON`), and
//!   comma joins; equality joins use a hash table.
//! * `UNION [ALL]`; subqueries in `FROM`, in `IN (…)`, `EXISTS (…)` and as
//!   scalar values (not correlated with the outer query).
//! * Operators `+ - * / % ||`, comparisons, `AND OR NOT`, `LIKE` (`%`, `_`,
//!   case-insensitive), `IN`, `BETWEEN`, `IS [NOT] NULL`, `CASE`, `CAST`.
//! * Functions `UPPER LOWER LENGTH TRIM LTRIM RTRIM SUBSTR REPLACE INSTR
//!   ROUND ABS COALESCE IFNULL NULLIF IIF`, aggregates `COUNT(*)`,
//!   `COUNT([DISTINCT] x)`, `SUM AVG MIN MAX TOTAL GROUP_CONCAT`.
//!
//! NULL is a blank cell. Division is always decimal (`5/2` is 2.5), and
//! numeric text compares as a number, as a spreadsheet user expects.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use crate::formula::value::{coerce_text_to_number, format_general, round_half_away, Array, Value, MAX_ARRAY_CELLS};

type SResult<T> = Result<T, String>;

// ------------------------------------------------------------- tokens

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    /// Identifier; `true` when quoted (never a keyword).
    Ident(String, bool),
    Str(String),
    Num(f64),
    Sym(&'static str),
    End,
}

const SYMBOLS: &[&str] = &["<>", "!=", "<=", ">=", "||", "=", "<", ">", "+", "-", "*", "/", "%", "(", ")", ",", ".", ";"];

fn tokenize(src: &str) -> SResult<Vec<(Tok, usize, usize)>> {
    let chars: Vec<(usize, char)> = src.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let at = |i: usize| chars.get(i).map(|c| c.1);
    let byte = |i: usize| chars.get(i).map_or(src.len(), |c| c.0);
    while i < chars.len() {
        let c = chars[i].1;
        let start = byte(i);
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '-' && at(i + 1) == Some('-') {
            while i < chars.len() && chars[i].1 != '\n' {
                i += 1;
            }
            continue;
        }
        let quoted = |close: char, i: &mut usize| -> SResult<String> {
            let mut s = String::new();
            *i += 1;
            loop {
                match at(*i) {
                    None => return Err(format!("missing closing {}", close)),
                    Some(ch) if ch == close => {
                        if at(*i + 1) == Some(close) && close != ']' {
                            s.push(close);
                            *i += 2;
                        } else {
                            *i += 1;
                            return Ok(s);
                        }
                    }
                    Some(ch) => {
                        s.push(ch);
                        *i += 1;
                    }
                }
            }
        };
        let tok = match c {
            '\'' => Tok::Str(quoted('\'', &mut i)?),
            '"' => Tok::Ident(quoted('"', &mut i)?, true),
            '`' => Tok::Ident(quoted('`', &mut i)?, true),
            '[' => Tok::Ident(quoted(']', &mut i)?, true),
            c if c.is_ascii_digit() || (c == '.' && at(i + 1).is_some_and(|d| d.is_ascii_digit())) => {
                let s0 = i;
                while at(i).is_some_and(|d| d.is_ascii_digit() || d == '.') {
                    i += 1;
                }
                if matches!(at(i), Some('e') | Some('E'))
                    && (at(i + 1).is_some_and(|d| d.is_ascii_digit())
                        || (matches!(at(i + 1), Some('+') | Some('-')) && at(i + 2).is_some_and(|d| d.is_ascii_digit())))
                {
                    i += 2;
                    while at(i).is_some_and(|d| d.is_ascii_digit()) {
                        i += 1;
                    }
                }
                let text: String = chars[s0..i].iter().map(|c| c.1).collect();
                Tok::Num(text.parse().map_err(|_| format!("bad number {}", text))?)
            }
            c if c.is_alphabetic() || c == '_' || c == '$' => {
                let s0 = i;
                while at(i).is_some_and(|d| d.is_alphanumeric() || d == '_' || d == '$') {
                    i += 1;
                }
                Tok::Ident(chars[s0..i].iter().map(|c| c.1).collect(), false)
            }
            _ => {
                let rest = &src[start..];
                let sym = SYMBOLS.iter().find(|s| rest.starts_with(**s)).ok_or_else(|| format!("unexpected '{}'", c))?;
                i += sym.chars().count();
                Tok::Sym(sym)
            }
        };
        out.push((tok, start, byte(i)));
    }
    out.push((Tok::End, src.len(), src.len()));
    Ok(out)
}

// ------------------------------------------------------------- syntax

#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone)]
enum Ex {
    Lit(Value),
    Col(Option<String>, String),
    Neg(Box<Ex>),
    Not(Box<Ex>),
    Bin(Op, Box<Ex>, Box<Ex>),
    Like { e: Box<Ex>, pat: Box<Ex>, neg: bool },
    In { e: Box<Ex>, list: Vec<Ex>, neg: bool },
    InSub { e: Box<Ex>, q: Arc<Query>, neg: bool },
    Between { e: Box<Ex>, lo: Box<Ex>, hi: Box<Ex>, neg: bool },
    IsNull { e: Box<Ex>, neg: bool },
    Case { operand: Option<Box<Ex>>, whens: Vec<(Ex, Ex)>, other: Option<Box<Ex>> },
    Cast(Box<Ex>, String),
    Func { name: String, args: Vec<Ex>, distinct: bool, star: bool },
    Sub(Arc<Query>),
    Exists(Arc<Query>),
}

#[derive(Debug, Clone)]
enum Item {
    Expr(Ex, String),
    Star(Option<String>),
}

#[derive(Debug, Clone)]
enum TableRef {
    Named { name: String, alias: String },
    Sub { q: Arc<Query>, alias: String },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum JoinKind {
    Inner,
    Left,
    Right,
    Full,
    Cross,
}

/// `JOIN table ON condition` (no condition for CROSS JOIN).
type Join = (JoinKind, TableRef, Option<Ex>);

/// An output row's representative source row and, when grouping, its group.
type Unit = (Vec<Value>, Option<Vec<Vec<Value>>>);

#[derive(Debug, Clone)]
struct Select {
    distinct: bool,
    items: Vec<Item>,
    from: Option<(TableRef, Vec<Join>)>,
    filter: Option<Ex>,
    group: Vec<Ex>,
    having: Option<Ex>,
}

#[derive(Debug, Clone)]
struct Query {
    cores: Vec<(Select, bool)>,
    order: Vec<(Ex, bool)>,
    limit: Option<Ex>,
    offset: Option<Ex>,
}

const RESERVED: &[&str] = &[
    "SELECT", "FROM", "WHERE", "GROUP", "BY", "HAVING", "ORDER", "LIMIT", "OFFSET", "UNION", "ALL", "DISTINCT", "AS",
    "JOIN", "INNER", "LEFT", "RIGHT", "FULL", "OUTER", "CROSS", "ON", "AND", "OR", "NOT", "LIKE", "IN", "BETWEEN", "IS",
    "NULL", "CASE", "WHEN", "THEN", "ELSE", "END", "ASC", "DESC", "EXISTS", "CAST",
];

struct Parser<'s> {
    src: &'s str,
    toks: Vec<(Tok, usize, usize)>,
    pos: usize,
}

impl Parser<'_> {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].0
    }

    fn next(&mut self) -> Tok {
        let t = self.toks[self.pos].0.clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Tok::Ident(s, false) if s.eq_ignore_ascii_case(kw))
    }

    fn kw(&mut self, kw: &str) -> bool {
        if self.is_kw(kw) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_kw(&mut self, kw: &str) -> SResult<()> {
        if self.kw(kw) { Ok(()) } else { Err(format!("expected {} near '{}'", kw, self.near())) }
    }

    fn sym(&mut self, s: &str) -> bool {
        if matches!(self.peek(), Tok::Sym(x) if *x == s) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_sym(&mut self, s: &str) -> SResult<()> {
        if self.sym(s) { Ok(()) } else { Err(format!("expected '{}' near '{}'", s, self.near())) }
    }

    fn near(&self) -> String {
        let (_, s, _) = self.toks[self.pos];
        self.src[s..].chars().take(20).collect()
    }

    /// An identifier that is not a reserved word (or any quoted one).
    fn ident(&mut self) -> SResult<String> {
        match self.peek().clone() {
            Tok::Ident(s, true) => {
                self.pos += 1;
                Ok(s)
            }
            Tok::Ident(s, false) if !RESERVED.iter().any(|r| r.eq_ignore_ascii_case(&s)) => {
                self.pos += 1;
                Ok(s)
            }
            _ => Err(format!("expected a name near '{}'", self.near())),
        }
    }

    fn query(&mut self) -> SResult<Query> {
        let mut cores = vec![(self.select()?, false)];
        while self.kw("UNION") {
            let all = self.kw("ALL");
            cores.push((self.select()?, all));
        }
        let mut order = Vec::new();
        if self.kw("ORDER") {
            self.expect_kw("BY")?;
            loop {
                let e = self.expr()?;
                let desc = if self.kw("DESC") {
                    true
                } else {
                    self.kw("ASC");
                    false
                };
                order.push((e, desc));
                if !self.sym(",") {
                    break;
                }
            }
        }
        let (mut limit, mut offset) = (None, None);
        if self.kw("LIMIT") {
            let first = self.expr()?;
            if self.sym(",") {
                // LIMIT offset, count
                offset = Some(first);
                limit = Some(self.expr()?);
            } else {
                limit = Some(first);
                if self.kw("OFFSET") {
                    offset = Some(self.expr()?);
                }
            }
        }
        Ok(Query { cores, order, limit, offset })
    }

    fn select(&mut self) -> SResult<Select> {
        if self.sym("(") {
            // A parenthesised SELECT inside a UNION.
            let q = self.select()?;
            self.expect_sym(")")?;
            return Ok(q);
        }
        self.expect_kw("SELECT")?;
        let distinct = self.kw("DISTINCT");
        if !distinct {
            self.kw("ALL");
        }
        let mut items = Vec::new();
        loop {
            if self.sym("*") {
                items.push(Item::Star(None));
            } else if matches!(self.peek(), Tok::Ident(..))
                && matches!(self.toks.get(self.pos + 1).map(|t| &t.0), Some(Tok::Sym(".")))
                && matches!(self.toks.get(self.pos + 2).map(|t| &t.0), Some(Tok::Sym("*")))
            {
                let t = self.ident()?;
                self.pos += 2;
                items.push(Item::Star(Some(t)));
            } else {
                let start = self.toks[self.pos].1;
                let e = self.expr()?;
                let end = self.toks[self.pos - 1].2;
                let alias = if self.kw("AS") {
                    Some(match self.next() {
                        Tok::Ident(s, _) | Tok::Str(s) => s,
                        _ => return Err("expected a column alias".into()),
                    })
                } else {
                    self.ident().ok()
                };
                let name = alias.unwrap_or_else(|| match &e {
                    Ex::Col(_, c) => c.clone(),
                    _ => self.src[start..end].trim().to_string(),
                });
                items.push(Item::Expr(e, name));
            }
            if !self.sym(",") {
                break;
            }
        }
        let from = if self.kw("FROM") {
            let base = self.table_ref()?;
            let mut joins = Vec::new();
            loop {
                let kind = if self.sym(",") {
                    joins.push((JoinKind::Cross, self.table_ref()?, None));
                    continue;
                } else if self.kw("CROSS") {
                    JoinKind::Cross
                } else if self.kw("INNER") {
                    JoinKind::Inner
                } else if self.kw("LEFT") {
                    self.kw("OUTER");
                    JoinKind::Left
                } else if self.kw("RIGHT") {
                    self.kw("OUTER");
                    JoinKind::Right
                } else if self.kw("FULL") {
                    self.kw("OUTER");
                    JoinKind::Full
                } else if self.is_kw("JOIN") {
                    JoinKind::Inner
                } else {
                    break;
                };
                self.expect_kw("JOIN")?;
                let t = self.table_ref()?;
                let on = if kind != JoinKind::Cross {
                    self.expect_kw("ON")?;
                    Some(self.expr()?)
                } else {
                    None
                };
                joins.push((kind, t, on));
            }
            Some((base, joins))
        } else {
            None
        };
        let filter = if self.kw("WHERE") { Some(self.expr()?) } else { None };
        let mut group = Vec::new();
        if self.kw("GROUP") {
            self.expect_kw("BY")?;
            loop {
                group.push(self.expr()?);
                if !self.sym(",") {
                    break;
                }
            }
        }
        let having = if self.kw("HAVING") { Some(self.expr()?) } else { None };
        Ok(Select { distinct, items, from, filter, group, having })
    }

    fn table_ref(&mut self) -> SResult<TableRef> {
        if self.sym("(") {
            let q = self.query()?;
            self.expect_sym(")")?;
            self.kw("AS");
            let alias = self.ident().unwrap_or_else(|_| "subquery".into());
            return Ok(TableRef::Sub { q: Arc::new(q), alias });
        }
        let name = match self.next() {
            Tok::Str(s) | Tok::Ident(s, true) => s,
            Tok::Ident(s, false) if !RESERVED.iter().any(|r| r.eq_ignore_ascii_case(&s)) => {
                // Allow `Sheet1.Table` style names and dotted file names.
                let mut s = s;
                while matches!(self.peek(), Tok::Sym(".")) && matches!(self.toks.get(self.pos + 1).map(|t| &t.0), Some(Tok::Ident(..))) {
                    self.pos += 1;
                    if let Tok::Ident(part, _) = self.next() {
                        s.push('.');
                        s.push_str(&part);
                    }
                }
                s
            }
            _ => return Err(format!("expected a table near '{}'", self.near())),
        };
        self.kw("AS");
        let alias = self.ident().unwrap_or_else(|_| default_alias(&name));
        Ok(TableRef::Named { name, alias })
    }

    fn expr(&mut self) -> SResult<Ex> {
        let mut l = self.and()?;
        while self.kw("OR") {
            l = Ex::Bin(Op::Or, Box::new(l), Box::new(self.and()?));
        }
        Ok(l)
    }

    fn and(&mut self) -> SResult<Ex> {
        let mut l = self.not()?;
        while self.kw("AND") {
            l = Ex::Bin(Op::And, Box::new(l), Box::new(self.not()?));
        }
        Ok(l)
    }

    fn not(&mut self) -> SResult<Ex> {
        if self.is_kw("NOT") && !matches!(self.toks.get(self.pos + 1).map(|t| &t.0), Some(Tok::Ident(s, false)) if s.eq_ignore_ascii_case("EXISTS")) {
            self.pos += 1;
            return Ok(Ex::Not(Box::new(self.not()?)));
        }
        self.comparison()
    }

    fn comparison(&mut self) -> SResult<Ex> {
        let l = self.add()?;
        let op = match self.peek() {
            Tok::Sym("=") => Some(Op::Eq),
            Tok::Sym("<>") | Tok::Sym("!=") => Some(Op::Ne),
            Tok::Sym("<") => Some(Op::Lt),
            Tok::Sym("<=") => Some(Op::Le),
            Tok::Sym(">") => Some(Op::Gt),
            Tok::Sym(">=") => Some(Op::Ge),
            _ => None,
        };
        if let Some(op) = op {
            self.pos += 1;
            return Ok(Ex::Bin(op, Box::new(l), Box::new(self.add()?)));
        }
        if self.kw("IS") {
            let neg = self.kw("NOT");
            self.expect_kw("NULL")?;
            return Ok(Ex::IsNull { e: Box::new(l), neg });
        }
        let neg = self.kw("NOT");
        if self.kw("LIKE") {
            return Ok(Ex::Like { e: Box::new(l), pat: Box::new(self.add()?), neg });
        }
        if self.kw("BETWEEN") {
            let lo = self.add()?;
            self.expect_kw("AND")?;
            let hi = self.add()?;
            return Ok(Ex::Between { e: Box::new(l), lo: Box::new(lo), hi: Box::new(hi), neg });
        }
        if self.kw("IN") {
            self.expect_sym("(")?;
            if self.is_kw("SELECT") {
                let q = self.query()?;
                self.expect_sym(")")?;
                return Ok(Ex::InSub { e: Box::new(l), q: Arc::new(q), neg });
            }
            let mut list = Vec::new();
            if !self.sym(")") {
                loop {
                    list.push(self.expr()?);
                    if !self.sym(",") {
                        break;
                    }
                }
                self.expect_sym(")")?;
            }
            return Ok(Ex::In { e: Box::new(l), list, neg });
        }
        if neg {
            return Err(format!("expected LIKE, IN or BETWEEN near '{}'", self.near()));
        }
        Ok(l)
    }

    fn add(&mut self) -> SResult<Ex> {
        let mut l = self.mul()?;
        loop {
            let op = if self.sym("+") {
                Op::Add
            } else if self.sym("-") {
                Op::Sub
            } else {
                return Ok(l);
            };
            l = Ex::Bin(op, Box::new(l), Box::new(self.mul()?));
        }
    }

    fn mul(&mut self) -> SResult<Ex> {
        let mut l = self.concat()?;
        loop {
            let op = if self.sym("*") {
                Op::Mul
            } else if self.sym("/") {
                Op::Div
            } else if self.sym("%") {
                Op::Mod
            } else {
                return Ok(l);
            };
            l = Ex::Bin(op, Box::new(l), Box::new(self.concat()?));
        }
    }

    fn concat(&mut self) -> SResult<Ex> {
        let mut l = self.unary()?;
        while self.sym("||") {
            l = Ex::Bin(Op::Concat, Box::new(l), Box::new(self.unary()?));
        }
        Ok(l)
    }

    fn unary(&mut self) -> SResult<Ex> {
        if self.sym("-") {
            return Ok(Ex::Neg(Box::new(self.unary()?)));
        }
        if self.sym("+") {
            return self.unary();
        }
        self.primary()
    }

    fn primary(&mut self) -> SResult<Ex> {
        match self.next() {
            Tok::Num(n) => Ok(Ex::Lit(Value::Number(n))),
            Tok::Str(s) => Ok(Ex::Lit(Value::Text(s))),
            Tok::Sym("(") => {
                if self.is_kw("SELECT") {
                    let q = self.query()?;
                    self.expect_sym(")")?;
                    return Ok(Ex::Sub(Arc::new(q)));
                }
                let e = self.expr()?;
                self.expect_sym(")")?;
                Ok(e)
            }
            Tok::Ident(s, false) if s.eq_ignore_ascii_case("NULL") => Ok(Ex::Lit(Value::Empty)),
            Tok::Ident(s, false) if s.eq_ignore_ascii_case("TRUE") => Ok(Ex::Lit(Value::Bool(true))),
            Tok::Ident(s, false) if s.eq_ignore_ascii_case("FALSE") => Ok(Ex::Lit(Value::Bool(false))),
            Tok::Ident(s, false) if s.eq_ignore_ascii_case("EXISTS") => {
                self.expect_sym("(")?;
                let q = self.query()?;
                self.expect_sym(")")?;
                Ok(Ex::Exists(Arc::new(q)))
            }
            Tok::Ident(s, false) if s.eq_ignore_ascii_case("NOT") && self.is_kw("EXISTS") => {
                let e = self.primary()?;
                Ok(Ex::Not(Box::new(e)))
            }
            Tok::Ident(s, false) if s.eq_ignore_ascii_case("CASE") => self.case(),
            Tok::Ident(s, false) if s.eq_ignore_ascii_case("CAST") => {
                self.expect_sym("(")?;
                let e = self.expr()?;
                self.expect_kw("AS")?;
                let ty = self.ident()?.to_ascii_uppercase();
                // Ignore a size such as VARCHAR(20).
                if self.sym("(") {
                    while !self.sym(")") {
                        if matches!(self.next(), Tok::End) {
                            return Err("missing )".into());
                        }
                    }
                }
                self.expect_sym(")")?;
                Ok(Ex::Cast(Box::new(e), ty))
            }
            Tok::Ident(s, quoted) => {
                if !quoted && RESERVED.iter().any(|r| r.eq_ignore_ascii_case(&s)) {
                    return Err(format!("unexpected {}", s));
                }
                if !quoted && self.sym("(") {
                    let name = s.to_ascii_uppercase();
                    if self.sym("*") {
                        self.expect_sym(")")?;
                        return Ok(Ex::Func { name, args: Vec::new(), distinct: false, star: true });
                    }
                    let distinct = self.kw("DISTINCT");
                    let mut args = Vec::new();
                    if !self.sym(")") {
                        loop {
                            args.push(self.expr()?);
                            if !self.sym(",") {
                                break;
                            }
                        }
                        self.expect_sym(")")?;
                    }
                    return Ok(Ex::Func { name, args, distinct, star: false });
                }
                if self.sym(".") {
                    let col = match self.next() {
                        Tok::Ident(c, _) => c,
                        _ => return Err("expected a column after '.'".into()),
                    };
                    return Ok(Ex::Col(Some(s), col));
                }
                Ok(Ex::Col(None, s))
            }
            t => Err(format!("unexpected {:?} near '{}'", t, self.near())),
        }
    }

    fn case(&mut self) -> SResult<Ex> {
        let operand = if self.is_kw("WHEN") { None } else { Some(Box::new(self.expr()?)) };
        let mut whens = Vec::new();
        while self.kw("WHEN") {
            let w = self.expr()?;
            self.expect_kw("THEN")?;
            whens.push((w, self.expr()?));
        }
        if whens.is_empty() {
            return Err("CASE needs WHEN".into());
        }
        let other = if self.kw("ELSE") { Some(Box::new(self.expr()?)) } else { None };
        self.expect_kw("END")?;
        Ok(Ex::Case { operand, whens, other })
    }
}

/// `Sales` → Sales, `data/orders.csv` → orders, `Sheet1!A1:C9` → Sheet1.
fn default_alias(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let base = base.split('!').next().unwrap_or(base);
    let base = match base.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric()) && ext.len() <= 5 => stem,
        _ => base,
    };
    base.trim_matches('\'').to_string()
}

// ------------------------------------------------------------- values

fn is_null(v: &Value) -> bool {
    matches!(v, Value::Empty)
}

fn num_of(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => Some(*n),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::Text(t) => Some(coerce_text_to_number(t).unwrap_or(0.0)),
        _ => None,
    }
}

fn text_of(v: &Value) -> String {
    match v {
        Value::Number(n) => format_general(*n),
        Value::Text(t) => t.clone(),
        Value::Bool(b) => (if *b { "TRUE" } else { "FALSE" }).into(),
        Value::Error(e) => e.code().into(),
        Value::Empty => String::new(),
    }
}

/// Three-valued truth: `None` is unknown (NULL).
fn truth(v: &Value) -> Option<bool> {
    match v {
        Value::Empty => None,
        Value::Bool(b) => Some(*b),
        Value::Number(n) => Some(*n != 0.0),
        Value::Text(t) => Some(coerce_text_to_number(t).is_some_and(|n| n != 0.0)),
        Value::Error(_) => Some(false),
    }
}

fn from_truth(t: Option<bool>) -> Value {
    t.map_or(Value::Empty, Value::Bool)
}

fn type_rank(v: &Value) -> u8 {
    match v {
        Value::Empty => 0,
        Value::Number(_) | Value::Bool(_) => 1,
        Value::Text(_) => 2,
        Value::Error(_) => 3,
    }
}

/// Order of two non-NULL values (numeric text compares as a number).
fn cmp(a: &Value, b: &Value) -> Ordering {
    let as_num = |v: &Value| match v {
        Value::Number(n) => Some(*n),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::Text(t) => coerce_text_to_number(t),
        _ => None,
    };
    match (a, b) {
        (Value::Text(x), Value::Text(y)) => x.cmp(y),
        _ => match (as_num(a), as_num(b)) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            _ => type_rank(a).cmp(&type_rank(b)).then_with(|| text_of(a).cmp(&text_of(b))),
        },
    }
}

/// Sort order: NULLs first, then by value.
fn sort_cmp(a: &Value, b: &Value) -> Ordering {
    match (is_null(a), is_null(b)) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => cmp(a, b),
    }
}

/// A hashable key for grouping and DISTINCT.
fn key_of(v: &Value) -> String {
    match v {
        Value::Empty => "\u{0}".into(),
        Value::Number(n) => format!("n{}", format_general(*n)),
        Value::Bool(b) => format!("n{}", u8::from(*b)),
        Value::Text(t) => match coerce_text_to_number(t) {
            Some(n) => format!("n{}", format_general(n)),
            None => format!("t{}", t),
        },
        Value::Error(e) => format!("e{}", e.code()),
    }
}

fn row_key(vals: &[Value]) -> String {
    vals.iter().map(key_of).collect::<Vec<_>>().join("\u{1}")
}

fn like(text: &str, pat: &str) -> bool {
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let p: Vec<char> = pat.to_lowercase().chars().collect();
    // Iterative wildcard matching with backtracking on the last '%'.
    let (mut ti, mut pi) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '_' || p[pi] == t[ti]) {
            ti += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == '%' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '%')
}

// ------------------------------------------------------------- execution

/// Rows with named columns (`table alias`, `column`).
#[derive(Debug, Clone, Default)]
struct Relation {
    cols: Vec<(String, String)>,
    rows: Vec<Vec<Value>>,
}

/// Where a SQL query finds its tables.
pub type Tables<'a> = dyn Fn(&str) -> Result<Arc<Array>, String> + 'a;

struct Engine<'a> {
    tables: &'a Tables<'a>,
    subqueries: RefCell<HashMap<*const Query, Arc<Relation>>>,
    loaded: RefCell<HashMap<String, Arc<Array>>>,
}

/// One row being evaluated, and its group when aggregating.
struct Scope<'r> {
    cols: &'r [(String, String)],
    row: &'r [Value],
    group: Option<&'r [Vec<Value>]>,
}

fn is_aggregate(name: &str) -> bool {
    matches!(name, "COUNT" | "SUM" | "AVG" | "MIN" | "MAX" | "TOTAL" | "GROUP_CONCAT")
}

fn has_aggregate(e: &Ex) -> bool {
    match e {
        Ex::Func { name, args, .. } => is_aggregate(name) || args.iter().any(has_aggregate),
        Ex::Neg(x) | Ex::Not(x) | Ex::Cast(x, _) => has_aggregate(x),
        Ex::Bin(_, a, b) => has_aggregate(a) || has_aggregate(b),
        Ex::Like { e, pat, .. } => has_aggregate(e) || has_aggregate(pat),
        Ex::In { e, list, .. } => has_aggregate(e) || list.iter().any(has_aggregate),
        Ex::InSub { e, .. } => has_aggregate(e),
        Ex::Between { e, lo, hi, .. } => has_aggregate(e) || has_aggregate(lo) || has_aggregate(hi),
        Ex::IsNull { e, .. } => has_aggregate(e),
        Ex::Case { operand, whens, other } => {
            operand.as_deref().is_some_and(has_aggregate)
                || whens.iter().any(|(a, b)| has_aggregate(a) || has_aggregate(b))
                || other.as_deref().is_some_and(has_aggregate)
        }
        _ => false,
    }
}

fn resolve(cols: &[(String, String)], table: Option<&str>, name: &str) -> SResult<usize> {
    let mut found = None;
    for (i, (t, c)) in cols.iter().enumerate() {
        if c.eq_ignore_ascii_case(name) && table.is_none_or(|tb| tb.eq_ignore_ascii_case(t)) {
            if found.is_some() {
                return Err(format!("ambiguous column name: {}", name));
            }
            found = Some(i);
        }
    }
    found.ok_or_else(|| match table {
        Some(t) => format!("no such column: {}.{}", t, name),
        None => format!("no such column: {}", name),
    })
}

impl Engine<'_> {
    fn table(&self, name: &str, alias: &str) -> SResult<Relation> {
        let key = name.to_lowercase();
        let cached = self.loaded.borrow().get(&key).cloned();
        let arr = match cached {
            Some(a) => a,
            None => {
                let a = (self.tables)(name)?;
                self.loaded.borrow_mut().insert(key, a.clone());
                a
            }
        };
        if arr.rows() == 0 {
            return Err(format!("table '{}' is empty", name));
        }
        let mut seen: HashMap<String, usize> = HashMap::new();
        let cols = arr
            .row(0)
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let mut n = text_of(v).trim().to_string();
                if n.is_empty() {
                    n = format!("column{}", i + 1);
                }
                // Repeated headers get a suffix: name, name_2, …
                let count = seen.entry(n.to_lowercase()).or_insert(0);
                *count += 1;
                if *count > 1 {
                    n = format!("{}_{}", n, count);
                }
                (alias.to_string(), n)
            })
            .collect();
        let rows = (1..arr.rows()).map(|r| arr.row(r).to_vec()).collect();
        Ok(Relation { cols, rows })
    }

    fn source(&self, t: &TableRef) -> SResult<Relation> {
        match t {
            TableRef::Named { name, alias } => self.table(name, alias),
            TableRef::Sub { q, alias } => {
                let r = self.run(q)?;
                Ok(Relation { cols: r.cols.iter().map(|(_, c)| (alias.clone(), c.clone())).collect(), rows: r.rows.clone() })
            }
        }
    }

    fn sub(&self, q: &Arc<Query>) -> SResult<Arc<Relation>> {
        let key = Arc::as_ptr(q);
        if let Some(r) = self.subqueries.borrow().get(&key) {
            return Ok(r.clone());
        }
        let r = Arc::new(self.run(q)?);
        self.subqueries.borrow_mut().insert(key, r.clone());
        Ok(r)
    }

    fn eval(&self, e: &Ex, s: &Scope) -> SResult<Value> {
        Ok(match e {
            Ex::Lit(v) => v.clone(),
            Ex::Col(t, c) => s.row[resolve(s.cols, t.as_deref(), c)?].clone(),
            Ex::Neg(x) => match self.eval(x, s)? {
                Value::Empty => Value::Empty,
                v => Value::Number(-num_of(&v).unwrap_or(0.0)),
            },
            Ex::Not(x) => from_truth(truth(&self.eval(x, s)?).map(|b| !b)),
            Ex::Bin(Op::And, a, b) => {
                let x = truth(&self.eval(a, s)?);
                if x == Some(false) {
                    return Ok(Value::Bool(false));
                }
                let y = truth(&self.eval(b, s)?);
                from_truth(match (x, y) {
                    (_, Some(false)) => Some(false),
                    (Some(true), Some(true)) => Some(true),
                    _ => None,
                })
            }
            Ex::Bin(Op::Or, a, b) => {
                let x = truth(&self.eval(a, s)?);
                if x == Some(true) {
                    return Ok(Value::Bool(true));
                }
                let y = truth(&self.eval(b, s)?);
                from_truth(match (x, y) {
                    (_, Some(true)) => Some(true),
                    (Some(false), Some(false)) => Some(false),
                    _ => None,
                })
            }
            Ex::Bin(op, a, b) => {
                let (x, y) = (self.eval(a, s)?, self.eval(b, s)?);
                binary(*op, &x, &y)
            }
            Ex::Like { e, pat, neg } => {
                let (x, p) = (self.eval(e, s)?, self.eval(pat, s)?);
                if is_null(&x) || is_null(&p) {
                    Value::Empty
                } else {
                    Value::Bool(like(&text_of(&x), &text_of(&p)) != *neg)
                }
            }
            Ex::In { e, list, neg } => {
                let x = self.eval(e, s)?;
                let mut vals = Vec::with_capacity(list.len());
                for l in list {
                    vals.push(self.eval(l, s)?);
                }
                in_list(&x, &vals, *neg)
            }
            Ex::InSub { e, q, neg } => {
                let x = self.eval(e, s)?;
                let r = self.sub(q)?;
                if r.cols.len() != 1 {
                    return Err("IN subquery must return one column".into());
                }
                let vals: Vec<Value> = r.rows.iter().map(|row| row[0].clone()).collect();
                in_list(&x, &vals, *neg)
            }
            Ex::Between { e, lo, hi, neg } => {
                let (x, l, h) = (self.eval(e, s)?, self.eval(lo, s)?, self.eval(hi, s)?);
                if is_null(&x) || is_null(&l) || is_null(&h) {
                    Value::Empty
                } else {
                    let inside = cmp(&x, &l) != Ordering::Less && cmp(&x, &h) != Ordering::Greater;
                    Value::Bool(inside != *neg)
                }
            }
            Ex::IsNull { e, neg } => Value::Bool(is_null(&self.eval(e, s)?) != *neg),
            Ex::Case { operand, whens, other } => {
                let base = match operand {
                    Some(o) => Some(self.eval(o, s)?),
                    None => None,
                };
                for (w, then) in whens {
                    let wv = self.eval(w, s)?;
                    let hit = match &base {
                        Some(b) => !is_null(b) && !is_null(&wv) && cmp(b, &wv) == Ordering::Equal,
                        None => truth(&wv) == Some(true),
                    };
                    if hit {
                        return self.eval(then, s);
                    }
                }
                match other {
                    Some(o) => self.eval(o, s)?,
                    None => Value::Empty,
                }
            }
            Ex::Cast(x, ty) => {
                let v = self.eval(x, s)?;
                if is_null(&v) {
                    return Ok(Value::Empty);
                }
                match ty.as_str() {
                    "INT" | "INTEGER" | "BIGINT" => Value::Number(num_of(&v).unwrap_or(0.0).trunc()),
                    "REAL" | "FLOAT" | "DOUBLE" | "NUMERIC" | "DECIMAL" | "NUMBER" => Value::Number(num_of(&v).unwrap_or(0.0)),
                    "TEXT" | "VARCHAR" | "CHAR" | "STRING" => Value::Text(text_of(&v)),
                    other => return Err(format!("unknown type {}", other)),
                }
            }
            Ex::Sub(q) => {
                let r = self.sub(q)?;
                r.rows.first().and_then(|row| row.first()).cloned().unwrap_or(Value::Empty)
            }
            Ex::Exists(q) => Value::Bool(!self.sub(q)?.rows.is_empty()),
            Ex::Func { name, args, distinct, star } => {
                if is_aggregate(name) {
                    return self.aggregate(name, args, *distinct, *star, s);
                }
                let mut vals = Vec::with_capacity(args.len());
                for a in args {
                    vals.push(self.eval(a, s)?);
                }
                scalar(name, &vals)?
            }
        })
    }

    fn aggregate(&self, name: &str, args: &[Ex], distinct: bool, star: bool, s: &Scope) -> SResult<Value> {
        let group = s.group.ok_or_else(|| format!("{}() is not allowed here", name))?;
        if star {
            return if name == "COUNT" { Ok(Value::Number(group.len() as f64)) } else { Err(format!("{}(*) is not valid", name)) };
        }
        let arg = args.first().ok_or_else(|| format!("{}() needs an argument", name))?;
        let mut vals = Vec::with_capacity(group.len());
        let mut seen = std::collections::HashSet::new();
        for row in group {
            let v = self.eval(arg, &Scope { cols: s.cols, row, group: None })?;
            if is_null(&v) {
                continue;
            }
            if distinct && !seen.insert(key_of(&v)) {
                continue;
            }
            vals.push(v);
        }
        let nums = || vals.iter().filter_map(num_of).collect::<Vec<f64>>();
        Ok(match name {
            "COUNT" => Value::Number(vals.len() as f64),
            "SUM" if vals.is_empty() => Value::Empty,
            "SUM" | "TOTAL" => Value::Number(crate::formula::functions::sum_of(&nums())),
            "AVG" if vals.is_empty() => Value::Empty,
            "AVG" => Value::Number(crate::formula::functions::sum_of(&nums()) / vals.len() as f64),
            "MIN" => vals.iter().min_by(|a, b| cmp(a, b)).cloned().unwrap_or(Value::Empty),
            "MAX" => vals.iter().max_by(|a, b| cmp(a, b)).cloned().unwrap_or(Value::Empty),
            "GROUP_CONCAT" => {
                if vals.is_empty() {
                    return Ok(Value::Empty);
                }
                let sep = match args.get(1) {
                    Some(e) => text_of(&self.eval(e, s)?),
                    None => ",".into(),
                };
                Value::Text(vals.iter().map(text_of).collect::<Vec<_>>().join(&sep))
            }
            _ => unreachable!("aggregate list"),
        })
    }

    /// Rows of the FROM clause joined together.
    fn from(&self, sel: &Select) -> SResult<Relation> {
        let Some((base, joins)) = &sel.from else {
            // SELECT without FROM: one empty row.
            return Ok(Relation { cols: Vec::new(), rows: vec![Vec::new()] });
        };
        let mut rel = self.source(base)?;
        for (kind, t, on) in joins {
            let right = self.source(t)?;
            rel = self.join(rel, right, *kind, on.as_ref())?;
        }
        Ok(rel)
    }

    fn join(&self, left: Relation, right: Relation, kind: JoinKind, on: Option<&Ex>) -> SResult<Relation> {
        let mut cols = left.cols.clone();
        cols.extend(right.cols.iter().cloned());
        let (lw, rw) = (left.cols.len(), right.cols.len());
        let mut rows = Vec::new();
        let mut right_used = vec![false; right.rows.len()];
        let combine = |l: &[Value], r: &[Value]| -> Vec<Value> {
            let mut row = Vec::with_capacity(lw + rw);
            row.extend_from_slice(l);
            row.extend_from_slice(r);
            row
        };
        let limit = MAX_ARRAY_CELLS / (lw + rw).max(1);
        // Equality joins (`a.x = b.y`) go through a hash table.
        let equi = on.and_then(|e| match e {
            Ex::Bin(Op::Eq, a, b) => match (a.as_ref(), b.as_ref()) {
                (Ex::Col(ta, ca), Ex::Col(tb, cb)) => {
                    let l = resolve(&left.cols, ta.as_deref(), ca).ok();
                    let r = resolve(&right.cols, tb.as_deref(), cb).ok();
                    let l2 = resolve(&left.cols, tb.as_deref(), cb).ok();
                    let r2 = resolve(&right.cols, ta.as_deref(), ca).ok();
                    l.zip(r).or(l2.zip(r2))
                }
                _ => None,
            },
            _ => None,
        });
        let mut index: HashMap<String, Vec<usize>> = HashMap::new();
        if let Some((_, rc)) = equi {
            for (j, r) in right.rows.iter().enumerate() {
                if !is_null(&r[rc]) {
                    index.entry(key_of(&r[rc])).or_default().push(j);
                }
            }
        }
        for l in &left.rows {
            let mut matched = false;
            let candidates: Box<dyn Iterator<Item = usize>> = match equi {
                Some((lc, _)) if kind != JoinKind::Cross => {
                    Box::new(index.get(&key_of(&l[lc])).filter(|_| !is_null(&l[lc])).cloned().unwrap_or_default().into_iter())
                }
                _ => Box::new(0..right.rows.len()),
            };
            for j in candidates {
                let r = &right.rows[j];
                let row = combine(l, r);
                let ok = match (kind, on) {
                    (JoinKind::Cross, _) | (_, None) => true,
                    (_, Some(_)) if equi.is_some() => true,
                    (_, Some(cond)) => truth(&self.eval(cond, &Scope { cols: &cols, row: &row, group: None })?) == Some(true),
                };
                if ok {
                    matched = true;
                    right_used[j] = true;
                    rows.push(row);
                    if rows.len() > limit {
                        return Err("join result is too large".into());
                    }
                }
            }
            if !matched && matches!(kind, JoinKind::Left | JoinKind::Full) {
                rows.push(combine(l, &vec![Value::Empty; rw]));
            }
        }
        if matches!(kind, JoinKind::Right | JoinKind::Full) {
            for (j, r) in right.rows.iter().enumerate() {
                if !right_used[j] {
                    rows.push(combine(&vec![Value::Empty; lw], r));
                }
            }
        }
        Ok(Relation { cols, rows })
    }

    /// Run one SELECT; also returns sort keys for the query's ORDER BY.
    fn select(&self, sel: &Select, order: &[(Ex, bool)]) -> SResult<(Relation, Vec<Vec<Value>>)> {
        let src = self.from(sel)?;
        let mut rows = Vec::new();
        for row in src.rows {
            let keep = match &sel.filter {
                Some(f) => truth(&self.eval(f, &Scope { cols: &src.cols, row: &row, group: None })?) == Some(true),
                None => true,
            };
            if keep {
                rows.push(row);
            }
        }
        // Output columns.
        let mut out_cols = Vec::new();
        let mut exprs: Vec<Ex> = Vec::new();
        for item in &sel.items {
            match item {
                Item::Star(t) => {
                    let mut any = false;
                    for (tb, c) in &src.cols {
                        if t.as_deref().is_none_or(|t| t.eq_ignore_ascii_case(tb)) {
                            out_cols.push((String::new(), c.clone()));
                            exprs.push(Ex::Col(Some(tb.clone()), c.clone()));
                            any = true;
                        }
                    }
                    if !any && t.is_some() {
                        return Err(format!("no such table: {}", t.as_deref().unwrap_or_default()));
                    }
                }
                Item::Expr(e, name) => {
                    out_cols.push((String::new(), name.clone()));
                    exprs.push(e.clone());
                }
            }
        }
        // GROUP BY may name a result column (`GROUP BY size`).
        let group_exprs: Vec<Ex> = sel
            .group
            .iter()
            .map(|g| match g {
                Ex::Col(None, name) if resolve(&src.cols, None, name).is_err() => sel
                    .items
                    .iter()
                    .find_map(|it| match it {
                        Item::Expr(e, alias) if alias.eq_ignore_ascii_case(name) => Some(e.clone()),
                        _ => None,
                    })
                    .unwrap_or_else(|| g.clone()),
                Ex::Lit(Value::Number(k)) if *k >= 1.0 && (*k as usize) <= exprs.len() => exprs[*k as usize - 1].clone(),
                other => other.clone(),
            })
            .collect();
        let grouped = !sel.group.is_empty()
            || exprs.iter().any(has_aggregate)
            || sel.having.as_ref().is_some_and(has_aggregate)
            || order.iter().any(|(e, _)| has_aggregate(e));
        // Each output row: (representative source row, its group).
        let units: Vec<Unit> = if grouped {
            let mut order_of_groups: Vec<String> = Vec::new();
            let mut groups: HashMap<String, Vec<Vec<Value>>> = HashMap::new();
            for row in rows {
                let mut key = Vec::with_capacity(sel.group.len());
                for g in &group_exprs {
                    key.push(self.eval(g, &Scope { cols: &src.cols, row: &row, group: None })?);
                }
                let k = row_key(&key);
                if !groups.contains_key(&k) {
                    order_of_groups.push(k.clone());
                }
                groups.entry(k).or_default().push(row);
            }
            if order_of_groups.is_empty() && sel.group.is_empty() {
                // Aggregates over no rows still give one row (COUNT = 0).
                vec![(vec![Value::Empty; src.cols.len()], Some(Vec::new()))]
            } else {
                order_of_groups
                    .into_iter()
                    .map(|k| {
                        let g = groups.remove(&k).unwrap_or_default();
                        (g.first().cloned().unwrap_or_default(), Some(g))
                    })
                    .collect()
            }
        } else {
            rows.into_iter().map(|r| (r, None)).collect()
        };
        let mut out_rows = Vec::with_capacity(units.len());
        let mut keys = Vec::with_capacity(units.len());
        for (row, group) in &units {
            let scope = Scope { cols: &src.cols, row, group: group.as_deref() };
            if let Some(h) = &sel.having
                && truth(&self.eval(h, &scope)?) != Some(true)
            {
                continue;
            }
            let mut out = Vec::with_capacity(exprs.len());
            for e in &exprs {
                out.push(self.eval(e, &scope)?);
            }
            let mut k = Vec::with_capacity(order.len());
            for (e, _) in order {
                k.push(self.order_key(e, &out, &out_cols, Some(&scope))?);
            }
            out_rows.push(out);
            keys.push(k);
            if out_rows.len().saturating_mul(exprs.len().max(1)) > MAX_ARRAY_CELLS {
                return Err("result is too large".into());
            }
        }
        if sel.distinct {
            let mut seen = std::collections::HashSet::new();
            let mut r2 = Vec::new();
            let mut k2 = Vec::new();
            for (r, k) in out_rows.into_iter().zip(keys) {
                if seen.insert(row_key(&r)) {
                    r2.push(r);
                    k2.push(k);
                }
            }
            out_rows = r2;
            keys = k2;
        }
        Ok((Relation { cols: out_cols, rows: out_rows }, keys))
    }

    /// An ORDER BY key: a column number, an output column name, or an
    /// expression over the source row.
    fn order_key(&self, e: &Ex, out: &[Value], out_cols: &[(String, String)], scope: Option<&Scope>) -> SResult<Value> {
        match e {
            Ex::Lit(Value::Number(n)) => {
                let i = *n as usize;
                if *n < 1.0 || i > out.len() {
                    return Err(format!("ORDER BY column {} is out of range", n));
                }
                Ok(out[i - 1].clone())
            }
            Ex::Col(None, name) => match out_cols.iter().position(|(_, c)| c.eq_ignore_ascii_case(name)) {
                Some(i) => Ok(out[i].clone()),
                None => match scope {
                    Some(s) => self.eval(e, s),
                    None => Err(format!("no such column: {}", name)),
                },
            },
            _ => match scope {
                Some(s) => self.eval(e, s),
                None => Err("ORDER BY of a UNION must name a result column".into()),
            },
        }
    }

    fn run(&self, q: &Query) -> SResult<Relation> {
        let single = q.cores.len() == 1;
        let mut result: Option<Relation> = None;
        let mut keys: Vec<Vec<Value>> = Vec::new();
        for (sel, all) in &q.cores {
            let (rel, k) = self.select(sel, if single { &q.order } else { &[] })?;
            match &mut result {
                None => {
                    keys = k;
                    result = Some(rel);
                }
                Some(acc) => {
                    if acc.cols.len() != rel.cols.len() {
                        return Err("UNION parts have different numbers of columns".into());
                    }
                    acc.rows.extend(rel.rows);
                    if !all {
                        let mut seen = std::collections::HashSet::new();
                        acc.rows.retain(|r| seen.insert(row_key(r)));
                    }
                }
            }
        }
        let mut rel = result.unwrap_or_default();
        if !q.order.is_empty() {
            if !single {
                keys = rel
                    .rows
                    .iter()
                    .map(|r| q.order.iter().map(|(e, _)| self.order_key(e, r, &rel.cols, None)).collect::<SResult<Vec<_>>>())
                    .collect::<SResult<_>>()?;
            }
            let mut idx: Vec<usize> = (0..rel.rows.len()).collect();
            idx.sort_by(|&a, &b| {
                for (i, (_, desc)) in q.order.iter().enumerate() {
                    let o = sort_cmp(&keys[a][i], &keys[b][i]);
                    let o = if *desc { o.reverse() } else { o };
                    if o != Ordering::Equal {
                        return o;
                    }
                }
                Ordering::Equal
            });
            let mut rows: Vec<Option<Vec<Value>>> = rel.rows.into_iter().map(Some).collect();
            rel.rows = idx.into_iter().map(|i| rows[i].take().unwrap_or_default()).collect();
        }
        let constant = |e: &Option<Ex>| -> SResult<Option<usize>> {
            match e {
                None => Ok(None),
                Some(e) => {
                    let v = self.eval(e, &Scope { cols: &[], row: &[], group: None })?;
                    let n = num_of(&v).ok_or("LIMIT and OFFSET need numbers")?;
                    Ok(Some(if n < 0.0 { usize::MAX } else { n as usize }))
                }
            }
        };
        let offset = constant(&q.offset)?.unwrap_or(0);
        if let Some(limit) = constant(&q.limit)? {
            rel.rows = rel.rows.into_iter().skip(offset).take(limit).collect();
        } else if offset > 0 {
            rel.rows = rel.rows.into_iter().skip(offset).collect();
        }
        Ok(rel)
    }
}

fn in_list(x: &Value, vals: &[Value], neg: bool) -> Value {
    if is_null(x) {
        return Value::Empty;
    }
    let found = vals.iter().any(|v| !is_null(v) && cmp(x, v) == Ordering::Equal);
    if !found && vals.iter().any(is_null) {
        return Value::Empty;
    }
    Value::Bool(found != neg)
}

fn binary(op: Op, x: &Value, y: &Value) -> Value {
    if is_null(x) || is_null(y) {
        return Value::Empty;
    }
    let (a, b) = (num_of(x).unwrap_or(0.0), num_of(y).unwrap_or(0.0));
    match op {
        Op::Add => Value::Number(a + b),
        Op::Sub => Value::Number(a - b),
        Op::Mul => Value::Number(a * b),
        Op::Div if b == 0.0 => Value::Empty,
        Op::Div => Value::Number(a / b),
        Op::Mod if b == 0.0 => Value::Empty,
        Op::Mod => Value::Number(a % b),
        Op::Concat => Value::Text(text_of(x) + text_of(y).as_str()),
        Op::Eq => Value::Bool(cmp(x, y) == Ordering::Equal),
        Op::Ne => Value::Bool(cmp(x, y) != Ordering::Equal),
        Op::Lt => Value::Bool(cmp(x, y) == Ordering::Less),
        Op::Le => Value::Bool(cmp(x, y) != Ordering::Greater),
        Op::Gt => Value::Bool(cmp(x, y) == Ordering::Greater),
        Op::Ge => Value::Bool(cmp(x, y) != Ordering::Less),
        Op::And | Op::Or => unreachable!("handled lazily"),
    }
}

fn scalar(name: &str, v: &[Value]) -> SResult<Value> {
    let arity = |min: usize, max: usize| {
        if (min..=max).contains(&v.len()) { Ok(()) } else { Err(format!("wrong number of arguments to {}()", name)) }
    };
    let text = |i: usize| text_of(&v[i]);
    let null_in = |n: usize| v.iter().take(n).any(is_null);
    Ok(match name {
        "UPPER" | "LOWER" | "LENGTH" | "LEN" | "TRIM" | "LTRIM" | "RTRIM" | "ABS" => {
            arity(1, 1)?;
            if null_in(1) {
                return Ok(Value::Empty);
            }
            match name {
                "UPPER" => Value::Text(text(0).to_uppercase()),
                "LOWER" => Value::Text(text(0).to_lowercase()),
                "LENGTH" | "LEN" => Value::Number(text(0).chars().count() as f64),
                "TRIM" => Value::Text(text(0).trim().to_string()),
                "LTRIM" => Value::Text(text(0).trim_start().to_string()),
                "RTRIM" => Value::Text(text(0).trim_end().to_string()),
                _ => Value::Number(num_of(&v[0]).unwrap_or(0.0).abs()),
            }
        }
        "SUBSTR" | "SUBSTRING" => {
            arity(2, 3)?;
            if null_in(v.len()) {
                return Ok(Value::Empty);
            }
            let chars: Vec<char> = text(0).chars().collect();
            let start = num_of(&v[1]).unwrap_or(1.0) as i64;
            let start = if start < 0 { (chars.len() as i64 + start).max(0) } else { (start - 1).max(0) } as usize;
            let len = if v.len() == 3 { num_of(&v[2]).unwrap_or(0.0).max(0.0) as usize } else { usize::MAX };
            Value::Text(chars.iter().skip(start).take(len).collect())
        }
        "REPLACE" => {
            arity(3, 3)?;
            if null_in(3) {
                return Ok(Value::Empty);
            }
            let from = text(1);
            if from.is_empty() { Value::Text(text(0)) } else { Value::Text(text(0).replace(&from, &text(2))) }
        }
        "INSTR" => {
            arity(2, 2)?;
            if null_in(2) {
                return Ok(Value::Empty);
            }
            let (h, n) = (text(0), text(1));
            Value::Number(h.find(&n).map_or(0, |b| h[..b].chars().count() + 1) as f64)
        }
        "ROUND" => {
            arity(1, 2)?;
            if null_in(v.len()) {
                return Ok(Value::Empty);
            }
            let d = v.get(1).and_then(num_of).unwrap_or(0.0) as i32;
            Value::Number(round_half_away(num_of(&v[0]).unwrap_or(0.0), d))
        }
        "COALESCE" | "IFNULL" => {
            if name == "IFNULL" {
                arity(2, 2)?;
            } else if v.is_empty() {
                return Err("COALESCE() needs arguments".into());
            }
            v.iter().find(|x| !is_null(x)).cloned().unwrap_or(Value::Empty)
        }
        "NULLIF" => {
            arity(2, 2)?;
            if !is_null(&v[0]) && !is_null(&v[1]) && cmp(&v[0], &v[1]) == Ordering::Equal { Value::Empty } else { v[0].clone() }
        }
        "IIF" => {
            arity(3, 3)?;
            if truth(&v[0]) == Some(true) { v[1].clone() } else { v[2].clone() }
        }
        other => return Err(format!("no such function: {}", other)),
    })
}

/// The result of a query: column names and rows (NULL is `Value::Empty`).
#[derive(Debug, Clone, PartialEq)]
pub struct ResultSet {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

/// Run a query. `tables` turns a table name from the query into data.
pub fn query(sql: &str, tables: &Tables) -> Result<ResultSet, String> {
    let toks = tokenize(sql)?;
    let mut p = Parser { src: sql, toks, pos: 0 };
    let q = p.query()?;
    p.sym(";");
    if !matches!(p.peek(), Tok::End) {
        return Err(format!("unexpected text near '{}'", p.near()));
    }
    let engine = Engine { tables, subqueries: RefCell::new(HashMap::new()), loaded: RefCell::new(HashMap::new()) };
    let rel = engine.run(&q)?;
    Ok(ResultSet { columns: rel.cols.into_iter().map(|(_, c)| c).collect(), rows: rel.rows })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(x: f64) -> Value {
        Value::Number(x)
    }
    fn t(s: &str) -> Value {
        Value::Text(s.to_string())
    }

    fn table(rows: Vec<Vec<Value>>) -> Arc<Array> {
        Arc::new(Array::from_rows(rows, Value::Empty).expect("table"))
    }

    fn db(name: &str) -> Result<Arc<Array>, String> {
        match name.to_lowercase().as_str() {
            "orders" => Ok(table(vec![
                vec![t("id"), t("customer"), t("amount")],
                vec![n(1.0), t("ann"), n(10.0)],
                vec![n(2.0), t("bob"), n(25.0)],
                vec![n(3.0), t("ann"), n(5.0)],
                vec![n(4.0), t("cy"), n(40.0)],
                vec![n(5.0), t("dee"), Value::Empty],
            ])),
            "people.csv" | "people" => Ok(table(vec![
                vec![t("name"), t("city")],
                vec![t("ann"), t("Oslo")],
                vec![t("bob"), t("Rome")],
                vec![t("eve"), t("Lima")],
            ])),
            other => Err(format!("Unknown table '{}'", other)),
        }
    }

    fn q(sql: &str) -> ResultSet {
        query(sql, &db).unwrap_or_else(|e| panic!("{}: {}", sql, e))
    }

    #[test]
    fn select_where_order_limit() {
        let r = q("SELECT customer, amount FROM orders WHERE amount > 8 ORDER BY amount DESC LIMIT 2");
        assert_eq!(r.columns, vec!["customer", "amount"]);
        assert_eq!(r.rows, vec![vec![t("cy"), n(40.0)], vec![t("bob"), n(25.0)]]);
        let r = q("select * from Orders where customer like 'A%' and amount between 1 and 9");
        assert_eq!(r.rows, vec![vec![n(3.0), t("ann"), n(5.0)]]);
        let r = q("SELECT id FROM orders WHERE amount IS NULL");
        assert_eq!(r.rows, vec![vec![n(5.0)]]);
        let r = q("SELECT id, amount * 2 AS twice FROM orders ORDER BY twice LIMIT 1 OFFSET 1");
        assert_eq!(r.columns, vec!["id", "twice"]);
        assert_eq!(r.rows, vec![vec![n(3.0), n(10.0)]]);
        let r = q("SELECT DISTINCT customer FROM orders WHERE customer IN ('ann', 'bob') ORDER BY 1");
        assert_eq!(r.rows, vec![vec![t("ann")], vec![t("bob")]]);
        let r = q("SELECT 1 + 2 AS three, 'a' || 'b', 5 / 2, UPPER('x'), COALESCE(NULL, 7)");
        assert_eq!(r.rows, vec![vec![n(3.0), t("ab"), n(2.5), t("X"), n(7.0)]]);
        assert_eq!(r.columns[1], "'a' || 'b'");
    }

    #[test]
    fn grouping() {
        let r = q("SELECT customer, COUNT(*) AS n, SUM(amount) AS total FROM orders GROUP BY customer HAVING COUNT(*) >= 1 ORDER BY total DESC");
        assert_eq!(r.rows[0], vec![t("cy"), n(1.0), n(40.0)]);
        assert_eq!(r.rows[1], vec![t("bob"), n(1.0), n(25.0)]);
        assert_eq!(r.rows[2], vec![t("ann"), n(2.0), n(15.0)]);
        assert_eq!(r.rows[3], vec![t("dee"), n(1.0), Value::Empty]);
        let r = q("SELECT COUNT(*), COUNT(amount), AVG(amount), MIN(amount), MAX(customer), COUNT(DISTINCT customer) FROM orders");
        assert_eq!(r.rows, vec![vec![n(5.0), n(4.0), n(20.0), n(5.0), t("dee"), n(4.0)]]);
        let r = q("SELECT COUNT(*), SUM(amount) FROM orders WHERE id > 100");
        assert_eq!(r.rows, vec![vec![n(0.0), Value::Empty]]);
        let r = q("SELECT GROUP_CONCAT(id, '-') FROM orders WHERE customer = 'ann'");
        assert_eq!(r.rows, vec![vec![t("1-3")]]);
        let r = q("SELECT CASE WHEN amount >= 20 THEN 'big' ELSE 'small' END AS size, COUNT(*) FROM orders WHERE amount IS NOT NULL GROUP BY size ORDER BY size");
        assert_eq!(r.rows, vec![vec![t("big"), n(2.0)], vec![t("small"), n(2.0)]]);
    }

    #[test]
    fn joins() {
        let r = q("SELECT o.id, p.city FROM orders o JOIN 'people.csv' p ON o.customer = p.name ORDER BY o.id");
        assert_eq!(r.rows, vec![vec![n(1.0), t("Oslo")], vec![n(2.0), t("Rome")], vec![n(3.0), t("Oslo")]]);
        let r = q("SELECT o.id, p.city FROM orders o LEFT JOIN people p ON o.customer = p.name WHERE p.city IS NULL ORDER BY 1");
        assert_eq!(r.rows, vec![vec![n(4.0), Value::Empty], vec![n(5.0), Value::Empty]]);
        let r = q("SELECT p.name FROM orders o RIGHT JOIN people p ON o.customer = p.name WHERE o.id IS NULL");
        assert_eq!(r.rows, vec![vec![t("eve")]]);
        let r = q("SELECT COUNT(*) FROM orders o FULL OUTER JOIN people p ON o.customer = p.name");
        assert_eq!(r.rows, vec![vec![n(6.0)]]);
        let r = q("SELECT COUNT(*) FROM orders, people");
        assert_eq!(r.rows, vec![vec![n(15.0)]]);
        let r = q("SELECT o.id FROM orders o JOIN people p ON o.customer = p.name AND p.city <> 'Oslo'");
        assert_eq!(r.rows, vec![vec![n(2.0)]]);
        let r = q("SELECT people.* FROM people WHERE name = 'eve'");
        assert_eq!(r.rows, vec![vec![t("eve"), t("Lima")]]);
    }

    #[test]
    fn subqueries_and_unions() {
        let r = q("SELECT name FROM people WHERE name IN (SELECT customer FROM orders WHERE amount > 20)");
        assert_eq!(r.rows, vec![vec![t("bob")]]);
        let r = q("SELECT name FROM people WHERE name NOT IN (SELECT customer FROM orders)");
        assert_eq!(r.rows, vec![vec![t("eve")]]);
        let r = q("SELECT id FROM orders WHERE amount = (SELECT MAX(amount) FROM orders)");
        assert_eq!(r.rows, vec![vec![n(4.0)]]);
        let r = q("SELECT c, total FROM (SELECT customer AS c, SUM(amount) AS total FROM orders GROUP BY customer) t WHERE total > 20 ORDER BY c");
        assert_eq!(r.rows, vec![vec![t("bob"), n(25.0)], vec![t("cy"), n(40.0)]]);
        let r = q("SELECT name FROM people UNION SELECT customer FROM orders ORDER BY 1");
        assert_eq!(r.rows.len(), 5);
        let r = q("SELECT customer FROM orders UNION ALL SELECT name FROM people");
        assert_eq!(r.rows.len(), 8);
        let r = q("SELECT 1 WHERE EXISTS (SELECT 1 FROM people WHERE city = 'Lima')");
        assert_eq!(r.rows, vec![vec![n(1.0)]]);
    }

    #[test]
    fn errors() {
        for (sql, msg) in [
            ("SELECT nope FROM orders", "no such column"),
            ("SELECT * FROM missing", "Unknown table"),
            ("SELECT id FROM orders o JOIN orders p ON o.id = p.id", "ambiguous"),
            ("SELECT FROM orders", "unexpected"),
            ("SELECT id FROM orders WHERE SUM(amount) > 1", "not allowed"),
            ("SELECT 'x", "missing closing"),
            ("SELECT 1 UNION SELECT 1, 2", "different numbers"),
        ] {
            let e = query(sql, &db).expect_err(sql);
            assert!(e.contains(msg), "{} gave {}", sql, e);
        }
    }

    #[test]
    fn helpers() {
        assert!(like("Hello", "h%o"));
        assert!(like("Hello", "_ello"));
        assert!(!like("Hello", "h_o"));
        assert!(like("", "%"));
        assert_eq!(default_alias("data/orders.csv"), "orders");
        assert_eq!(default_alias("Sheet1!A1:C9"), "Sheet1");
        assert_eq!(default_alias("Sales"), "Sales");
    }
}
