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

impl CellRef {
    /// The column after moving `dc` columns (unchanged when absolute; kept
    /// in the grid).
    #[inline]
    pub fn col_at(&self, dc: i64) -> u32 {
        shift_coord(self.col, self.abs_col, dc, crate::model::address::MAX_COL).unwrap_or(self.col)
    }

    #[inline]
    pub fn row_at(&self, dr: i64) -> u32 {
        shift_coord(self.row, self.abs_row, dr, MAX_ROW).unwrap_or(self.row)
    }
}

/// A rectangular block of cells: `A1:B10`, or whole columns `C:E`.
#[derive(Debug, Clone, PartialEq)]
pub struct RangeRef {
    pub sheet: Option<String>,
    pub start: CellRef,
    pub end: CellRef,
    /// Written as whole columns (`A:A`); rows span the full grid.
    pub whole_columns: bool,
    /// Written as whole rows (`1:1`); columns span the full grid (and are
    /// absolute, so they never move).
    pub whole_rows: bool,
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
    /// [`bounds`](Self::bounds) with relative parts moved by `dc` columns
    /// and `dr` rows (whole columns keep spanning every row).
    #[inline]
    pub fn bounds_at(&self, dc: i64, dr: i64) -> Bounds {
        if dc == 0 && dr == 0 {
            return self.bounds();
        }
        let (c0, c1) = (self.start.col_at(dc), self.end.col_at(dc));
        if self.whole_columns {
            return Bounds { c0: c0.min(c1), r0: 0, c1: c0.max(c1), r1: MAX_ROW };
        }
        let (r0, r1) = (self.start.row_at(dr), self.end.row_at(dr));
        Bounds { c0: c0.min(c1), r0: r0.min(r1), c1: c0.max(c1), r1: r0.max(r1) }
    }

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
    /// `:` between two references where one is computed, as in `A1:INDEX(…)`.
    Range,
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
            BinOp::Range => ":",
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

    /// True if this expression is `template.shifted(dc, dr)` with nothing
    /// pushed off the grid, worked out without building the moved copy.
    /// Formulas filled down a column are found this way and stored once.
    pub fn same_as_shifted(&self, template: &Expr, dc: i64, dr: i64) -> bool {
        fn cell(a: &CellRef, t: &CellRef, dc: i64, dr: i64, rows: bool) -> bool {
            a.sheet == t.sheet
                && a.abs_col == t.abs_col
                && a.abs_row == t.abs_row
                && shift_coord(t.col, t.abs_col, dc, crate::model::address::MAX_COL) == Some(a.col)
                && if rows { shift_coord(t.row, t.abs_row, dr, MAX_ROW) == Some(a.row) } else { a.row == t.row }
        }
        fn all(a: &[Expr], t: &[Expr], dc: i64, dr: i64) -> bool {
            a.len() == t.len() && a.iter().zip(t).all(|(x, y)| x.same_as_shifted(y, dc, dr))
        }
        match (self, template) {
            (Expr::Number(a), Expr::Number(b)) => a.to_bits() == b.to_bits(),
            (Expr::Text(a), Expr::Text(b)) => a == b,
            (Expr::Bool(a), Expr::Bool(b)) => a == b,
            (Expr::Error(a), Expr::Error(b)) => a == b,
            (Expr::Missing, Expr::Missing) => true,
            (Expr::Ref(a), Expr::Ref(b)) | (Expr::Spill(a), Expr::Spill(b)) => cell(a, b, dc, dr, true),
            (Expr::Range(a), Expr::Range(b)) => {
                a.sheet == b.sheet
                    && a.whole_columns == b.whole_columns
                    && a.whole_rows == b.whole_rows
                    && cell(&a.start, &b.start, dc, dr, !b.whole_columns)
                    && cell(&a.end, &b.end, dc, dr, !b.whole_columns)
            }
            (Expr::Name(a), Expr::Name(b)) => a == b,
            (Expr::Structured(a), Expr::Structured(b)) => a == b,
            (Expr::Paren(a), Expr::Paren(b)) | (Expr::Percent(a), Expr::Percent(b)) => a.same_as_shifted(b, dc, dr),
            (Expr::Unary(o, a), Expr::Unary(p, b)) => o == p && a.same_as_shifted(b, dc, dr),
            (Expr::Binary(o, a1, a2), Expr::Binary(p, b1, b2)) => o == p && a1.same_as_shifted(b1, dc, dr) && a2.same_as_shifted(b2, dc, dr),
            (Expr::Call(n, a), Expr::Call(m, b)) => n == m && all(a, b, dc, dr),
            (Expr::Array(a), Expr::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| all(x, y, dc, dr)),
            (Expr::Invoke(f, a), Expr::Invoke(g, b)) => f.same_as_shifted(g, dc, dr) && all(a, b, dc, dr),
            _ => false,
        }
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
    let is_plain = |s: &str| s.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') && s.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.');
    // A sheet in another workbook: `[1]Prices`, written unquoted like Excel
    // when the sheet name itself needs no quotes.
    let plain = match sheet.strip_prefix('[').and_then(|s| s.split_once(']')) {
        Some((book, name)) => !book.contains(['\'', '[']) && is_plain(name),
        None => is_plain(sheet),
    };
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
        if self.whole_rows {
            let row = |r: &CellRef| format!("{}{}", if r.abs_row { "$" } else { "" }, r.row + 1);
            return write!(f, "{}:{}", row(&self.start), row(&self.end));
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

/// A column or row number moved by `by`, unless it is absolute (`$`).
/// `None` when it would leave the grid.
#[inline]
pub fn shift_coord(at: u32, absolute: bool, by: i64, max: u32) -> Option<u32> {
    if absolute || by == 0 {
        return Some(at);
    }
    let n = i64::from(at) + by;
    (0..=i64::from(max)).contains(&n).then_some(n as u32)
}
