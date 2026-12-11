//! Formula syntax tree. `Display` prints an expression back as formula text
//! (without the leading `=`), keeping the user's parentheses.

use std::fmt;

use crate::formula::value::ErrorKind;
use crate::model::address::{col_label, MAX_ROW};

/// A reference to one cell, as written in a formula.
#[derive(Debug, Clone, PartialEq)]
pub struct CellRef {
    /// Sheet name as written (`None` means the formula's own sheet).
    pub sheet: Option<String>,
    pub col: u32,
    pub row: u32,
    pub abs_col: bool,
    pub abs_row: bool,
}

/// A rectangular block of cells: `A1:B10`, or whole columns `C:E`.
#[derive(Debug, Clone, PartialEq)]
pub struct RangeRef {
    pub sheet: Option<String>,
    pub start: CellRef,
    pub end: CellRef,
    /// Written as whole columns (`A:A`); rows span the full grid.
    pub whole_columns: bool,
}

/// A structured reference as written: the table (if named) and the text
/// between the outer brackets, e.g. `Sales` and `[#Data],[Amount]`.
#[derive(Debug, Clone, PartialEq)]
pub struct StructRef {
    pub table: Option<String>,
    pub spec: String,
}

/// Inclusive cell bounds of a range, normalised so `c0 <= c1` and `r0 <= r1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Bounds {
    pub c0: u32,
    pub r0: u32,
    pub c1: u32,
    pub r1: u32,
}

impl Bounds {
    pub fn cell(col: u32, row: u32) -> Self {
        Bounds { c0: col, r0: row, c1: col, r1: row }
    }

    pub fn width(&self) -> u32 {
        self.c1 - self.c0 + 1
    }

    pub fn height(&self) -> u32 {
        self.r1 - self.r0 + 1
    }

    /// Number of cells (as u64: whole-column ranges are huge).
    pub fn area(&self) -> u64 {
        u64::from(self.width()) * u64::from(self.height())
    }

    pub fn contains(&self, col: u32, row: u32) -> bool {
        (self.c0..=self.c1).contains(&col) && (self.r0..=self.r1).contains(&row)
    }
}

impl RangeRef {
    pub fn bounds(&self) -> Bounds {
        if self.whole_columns {
            return Bounds {
                c0: self.start.col.min(self.end.col),
                r0: 0,
                c1: self.start.col.max(self.end.col),
                r1: MAX_ROW,
            };
        }
        Bounds {
            c0: self.start.col.min(self.end.col),
            r0: self.start.row.min(self.end.row),
            c1: self.start.col.max(self.end.col),
            r1: self.start.row.max(self.end.row),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Plus,
    /// `@`: implicit intersection, one value from a range or array.
    Implicit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Pow => "^",
            BinOp::Concat => "&",
            BinOp::Eq => "=",
            BinOp::Ne => "<>",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Number(f64),
    Text(String),
    Bool(bool),
    Error(ErrorKind),
    /// An argument left out, as in `IF(A1,,2)`.
    Missing,
    Ref(CellRef),
    /// Boxed: ranges are rarer than numbers and operators, and keeping them
    /// inline would make every node as big as a range.
    Range(Box<RangeRef>),
    /// A defined name or a bare table name. The workbook replaces it with
    /// what it refers to before evaluation; an unknown name is `#NAME?`.
    Name(String),
    /// A structured table reference: `Sales[Amount]`, `Sales[[#Headers],[Qty]]`,
    /// or `[@Qty]` inside a table. Resolved by the workbook like a name.
    Structured(Box<StructRef>),
    /// Parentheses written by the user, kept so printing is faithful.
    Paren(Box<Expr>),
    Unary(UnaryOp, Box<Expr>),
    /// Postfix `%`.
    Percent(Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    /// Function call; the name is stored in upper case.
    Call(String, Vec<Expr>),
    /// An array constant `{1,2;3,4}`: rows of constants.
    Array(Vec<Vec<Expr>>),
    /// Calling a computed function, e.g. `LAMBDA(x,x*2)(5)`, or a LAMBDA
    /// held in a defined name or a LET variable.
    Invoke(Box<Expr>, Vec<Expr>),
    /// `A1#`: the whole range a dynamic-array formula in A1 spills into.
    Spill(CellRef),
}

impl Expr {
    pub fn range(r: RangeRef) -> Expr {
        Expr::Range(Box::new(r))
    }

    pub fn structured(r: StructRef) -> Expr {
        Expr::Structured(Box::new(r))
    }
}

impl Expr {
    /// Visit this expression and every sub-expression.
    pub fn walk(&self, f: &mut dyn FnMut(&Expr)) {
        f(self);
        match self {
            Expr::Paren(e) | Expr::Unary(_, e) | Expr::Percent(e) => e.walk(f),
            Expr::Binary(_, a, b) => {
                a.walk(f);
                b.walk(f);
            }
            Expr::Call(_, args) => args.iter().for_each(|a| a.walk(f)),
            Expr::Array(rows) => rows.iter().flatten().for_each(|a| a.walk(f)),
            Expr::Invoke(callee, args) => {
                callee.walk(f);
                args.iter().for_each(|a| a.walk(f));
            }
            _ => {}
        }
    }

    /// Mutable version of [`Expr::walk`].
    pub fn walk_mut(&mut self, f: &mut dyn FnMut(&mut Expr)) {
        f(self);
        match self {
            Expr::Paren(e) | Expr::Unary(_, e) | Expr::Percent(e) => e.walk_mut(f),
            Expr::Binary(_, a, b) => {
                a.walk_mut(f);
                b.walk_mut(f);
            }
            Expr::Call(_, args) => args.iter_mut().for_each(|a| a.walk_mut(f)),
            Expr::Array(rows) => rows.iter_mut().flatten().for_each(|a| a.walk_mut(f)),
            Expr::Invoke(callee, args) => {
                callee.walk_mut(f);
                args.iter_mut().for_each(|a| a.walk_mut(f));
            }
            _ => {}
        }
    }

    /// The formula as it reads after moving `dc` columns and `dr` rows (a
    /// copy or a sort): relative references move with it, `$` parts stay.
    /// References pushed off the grid become `#REF!`.
    pub fn shifted(&self, dc: i64, dr: i64) -> Expr {
        let mut out = self.clone();
        if dc == 0 && dr == 0 {
            return out;
        }
        fn move_ref(r: &mut CellRef, dc: i64, dr: i64, rows: bool) -> bool {
            if !r.abs_col {
                let c = i64::from(r.col) + dc;
                if !(0..=i64::from(crate::model::address::MAX_COL)).contains(&c) {
                    return false;
                }
                r.col = c as u32;
            }
            if rows && !r.abs_row {
                let n = i64::from(r.row) + dr;
                if !(0..=i64::from(MAX_ROW)).contains(&n) {
                    return false;
                }
                r.row = n as u32;
            }
            true
        }
        out.walk_mut(&mut |e| {
            let ok = match e {
                Expr::Ref(r) | Expr::Spill(r) => move_ref(r, dc, dr, true),
                Expr::Range(r) => {
                    let rows = !r.whole_columns;
                    move_ref(&mut r.start, dc, dr, rows) && move_ref(&mut r.end, dc, dr, rows)
                }
                _ => true,
            };
            if !ok {
                *e = Expr::Error(ErrorKind::Ref);
            }
        });
        out
    }

    /// True if the expression's result can change without any cell it
    /// names changing: the clock, random numbers, references built from
    /// text, and SQL queries (which name their tables inside the query).
    pub fn is_volatile(&self) -> bool {
        const VOLATILE: &[&str] =
            &["TODAY", "NOW", "RAND", "RANDBETWEEN", "RANDARRAY", "OFFSET", "INDIRECT", "INFO", "CELL", "SQL"];
        let mut volatile = false;
        self.walk(&mut |e| {
            if let Expr::Call(name, _) = e {
                volatile |= VOLATILE.contains(&name.as_str());
            }
        });
        volatile
    }
}

/// Sheet names need quotes unless they are plain identifiers.
fn write_sheet(f: &mut fmt::Formatter<'_>, sheet: &str) -> fmt::Result {
    let plain = sheet.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && sheet.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.');
    if plain {
        write!(f, "{}!", sheet)
    } else {
        write!(f, "'{}'!", sheet.replace('\'', "''"))
    }
}

fn write_cell(f: &mut fmt::Formatter<'_>, r: &CellRef) -> fmt::Result {
    write!(
        f,
        "{}{}{}{}",
        if r.abs_col { "$" } else { "" },
        col_label(r.col),
        if r.abs_row { "$" } else { "" },
        r.row + 1
    )
}

impl fmt::Display for CellRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(sheet) = &self.sheet {
            write_sheet(f, sheet)?;
        }
        write_cell(f, self)
    }
}

impl fmt::Display for RangeRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(sheet) = &self.sheet {
            write_sheet(f, sheet)?;
        }
        if self.whole_columns {
            let col = |r: &CellRef| format!("{}{}", if r.abs_col { "$" } else { "" }, col_label(r.col));
            return write!(f, "{}:{}", col(&self.start), col(&self.end));
        }
        write_cell(f, &self.start)?;
        f.write_str(":")?;
        write_cell(f, &self.end)
    }
}

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Expr::Number(n) => {
                // Shortest text that reads back as exactly the same number.
                let s = format!("{}", n);
                if s.len() > 17 { write!(f, "{:E}", n) } else { f.write_str(&s) }
            }
            Expr::Text(s) => write!(f, "\"{}\"", s.replace('"', "\"\"")),
            Expr::Bool(true) => f.write_str("TRUE"),
            Expr::Bool(false) => f.write_str("FALSE"),
            Expr::Error(e) => f.write_str(e.code()),
            Expr::Missing => Ok(()),
            Expr::Ref(r) => write!(f, "{}", r),
            Expr::Range(r) => write!(f, "{}", r),
            Expr::Name(n) => f.write_str(n),
            Expr::Structured(r) => write!(f, "{}[{}]", r.table.as_deref().unwrap_or(""), r.spec),
            Expr::Paren(e) => write!(f, "({})", e),
            Expr::Unary(UnaryOp::Neg, e) => write!(f, "-{}", e),
            Expr::Unary(UnaryOp::Plus, e) => write!(f, "+{}", e),
            Expr::Unary(UnaryOp::Implicit, e) => write!(f, "@{}", e),
            Expr::Percent(e) => write!(f, "{}%", e),
            Expr::Binary(op, a, b) => write!(f, "{}{}{}", a, op.symbol(), b),
            Expr::Call(name, args) => {
                f.write_str(name)?;
                write_args(f, args)
            }
            Expr::Invoke(callee, args) => {
                write!(f, "{}", callee)?;
                write_args(f, args)
            }
            Expr::Array(rows) => {
                f.write_str("{")?;
                for (i, row) in rows.iter().enumerate() {
                    if i > 0 {
                        f.write_str(";")?;
                    }
                    for (j, e) in row.iter().enumerate() {
                        if j > 0 {
                            f.write_str(",")?;
                        }
                        write!(f, "{}", e)?;
                    }
                }
                f.write_str("}")
            }
            Expr::Spill(r) => write!(f, "{}#", r),
        }
    }
}

fn write_args(f: &mut fmt::Formatter<'_>, args: &[Expr]) -> fmt::Result {
    f.write_str("(")?;
    for (i, a) in args.iter().enumerate() {
        if i > 0 {
            f.write_str(",")?;
        }
        write!(f, "{}", a)?;
    }
    f.write_str(")")
}
