//! Evaluates a syntax tree against cell data supplied by an [`EvalContext`].
//!
//! The evaluator knows nothing about storage. The workbook implements
//! `EvalContext`; tests use a small in-memory grid.
//!
//! Values flowing through a formula ([`Val`]) are richer than cell values:
//! a single value, an array (`{1,2;3,4}`, `SEQUENCE(5)`), a reference
//! (`A1:B9`, read only when needed), or a LAMBDA. Operators and most
//! functions work element by element on arrays, as in Excel 365, so
//! `=A1:A5*2` gives five results, which the workbook spills into the cells
//! below.

use std::cell::Cell;
use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

use crate::formula::ast::{BinOp, Bounds, CellRef, Expr, UnaryOp};
use crate::formula::functions;
use crate::formula::value::{
    coerce_text_to_number, format_general, round_significant, Array, ErrorKind, Value, SIGNIFICANT_DIGITS,
};
use crate::model::address::{MAX_COL, MAX_ROW};

/// Whether a row is shown on its sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowState {
    Visible,
    /// Hidden by an AutoFilter.
    Filtered,
    /// Hidden by the user.
    Hidden,
}

/// What a formula can read.
pub trait EvalContext {
    /// Value of one cell. `sheet: None` means the formula's own sheet. An
    /// unknown sheet gives `#REF!`.
    fn cell(&self, sheet: Option<&str>, col: u32, row: u32) -> Value;

    /// Call `visit(col, row, value)` for each non-empty cell inside `bounds`,
    /// in row-major order, until it returns `false`. Unknown sheet → `Err(#REF!)`.
    fn for_each_cell(
        &self,
        sheet: Option<&str>,
        bounds: Bounds,
        visit: &mut dyn FnMut(u32, u32, &Value) -> bool,
    ) -> Result<(), ErrorKind>;

    /// Today's date as an Excel serial number (days since 1899-12-30).
    fn today(&self) -> f64;

    /// Now, as a serial number with the time as the fraction.
    fn now(&self) -> f64 {
        self.today()
    }

    /// The cell the formula is in (column, row): for `ROW()`, `@` and `[@Col]`.
    fn origin(&self) -> (u32, u32) {
        (0, 0)
    }

    /// The last row holding data on a sheet, so whole-column references
    /// (`A:A`) are read only as far as there is data.
    /// The last column holding data on a sheet (for whole rows, `1:1`).
    fn used_cols(&self, sheet: Option<&str>) -> Result<Option<u32>, ErrorKind> {
        let mut last: Option<u32> = None;
        let all = Bounds { c0: 0, r0: 0, c1: MAX_COL, r1: MAX_ROW };
        self.for_each_cell(sheet, all, &mut |c, _, _| {
            last = Some(last.map_or(c, |l| l.max(c)));
            true
        })?;
        Ok(last)
    }

    fn used_rows(&self, sheet: Option<&str>) -> Result<Option<u32>, ErrorKind> {
        let mut last: Option<u32> = None;
        let all = Bounds { c0: 0, r0: 0, c1: MAX_COL, r1: MAX_ROW };
        self.for_each_cell(sheet, all, &mut |_, r, _| {
            last = Some(last.map_or(r, |l| l.max(r)));
            true
        })?;
        Ok(last)
    }

    /// The range a dynamic-array formula at this cell spills into (`A1#`).
    fn spill_range(&self, _sheet: Option<&str>, _col: u32, _row: u32) -> Option<Bounds> {
        None
    }

    /// A random number in [0, 1).
    fn random(&self) -> f64 {
        thread_random()
    }

    /// The formula text of a cell (with `=`), for FORMULATEXT and ISFORMULA.
    fn formula_text(&self, _sheet: Option<&str>, _col: u32, _row: u32) -> Option<String> {
        None
    }

    /// 1-based position of a sheet (`None`: the formula's sheet), for SHEET().
    fn sheet_number(&self, sheet: Option<&str>) -> Option<usize> {
        sheet.is_none().then_some(1)
    }

    fn sheet_count(&self) -> usize {
        1
    }

    /// What a defined name or table refers to, for `INDIRECT("Name")`.
    fn name_reference(&self, _name: &str) -> Option<(Option<String>, Bounds)> {
        None
    }

    /// Whether a row is shown. SUBTOTAL and AGGREGATE can leave out rows a
    /// filter hides, or every hidden row.
    fn row_state(&self, _sheet: Option<&str>, _row: u32) -> RowState {
        RowState::Visible
    }

    /// The formula of a defined name, so a LAMBDA kept in a name can be
    /// called like a function: `=MYFUNC(2)`.
    fn defined_function(&self, _name: &str) -> Option<Expr> {
        None
    }

    /// A table of data for SQL: a table, defined name, sheet, range
    /// (`Sheet1!A1:C9`) or file. The first row holds the column names.
    fn data_source(&self, name: &str) -> Result<Arc<Array>, String> {
        Err(format!("Unknown table '{}'", name))
    }
}

thread_local! {
    static RANDOM_STATE: Cell<u64> = Cell::new({
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
        t | 1
    });
}

/// xorshift64*: fast, good enough for spreadsheet RAND().
pub fn thread_random() -> f64 {
    RANDOM_STATE.with(|s| {
        let mut x = s.get();
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        s.set(x);
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    })
}

/// A block of cells, read lazily.
#[derive(Debug, Clone, PartialEq)]
pub struct Area {
    pub sheet: Option<String>,
    pub bounds: Bounds,
    /// `A:C`: only read as far down as the sheet has data.
    pub whole_columns: bool,
}

impl Area {
    pub fn cell(sheet: Option<String>, col: u32, row: u32) -> Area {
        Area { sheet, bounds: Bounds::cell(col, row), whole_columns: false }
    }
}

/// A LAMBDA: parameters, body, and the variables it was created with.
pub struct Lambda {
    pub params: Vec<String>,
    pub body: Expr,
    pub env: Env,
    /// The offset of the formula the LAMBDA was written in (see
    /// [`Ev::shift`]), so its references stay its own wherever it is called.
    pub shift: (i64, i64),
}

impl fmt::Debug for Lambda {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LAMBDA({}, {})", self.params.join(", "), self.body)
    }
}

/// LET and LAMBDA variables: a chain from the innermost outwards.
pub type Env = Option<Arc<Binding>>;

#[derive(Debug)]
pub struct Binding {
    /// Upper case.
    pub name: String,
    pub value: Val,
    /// A LAMBDA parameter the caller left out (for ISOMITTED).
    pub omitted: bool,
    pub parent: Env,
}

pub fn bind(env: &Env, name: &str, value: Val, omitted: bool) -> Env {
    Some(Arc::new(Binding { name: name.to_ascii_uppercase(), value, omitted, parent: env.clone() }))
}

pub fn lookup<'e>(env: &'e Env, name: &str) -> Option<&'e Binding> {
    let mut cur = env.as_deref();
    while let Some(b) = cur {
        if b.name.eq_ignore_ascii_case(name) {
            return Some(b);
        }
        cur = b.parent.as_deref();
    }
    None
}

/// A value inside a formula.
#[derive(Debug, Clone)]
pub enum Val {
    S(Value),
    A(Arc<Array>),
    R(Area),
    L(Arc<Lambda>),
}

impl Val {
    pub fn err(e: ErrorKind) -> Val {
        Val::S(Value::Error(e))
    }

    pub fn num(n: f64) -> Val {
        Val::S(number_result(Ok(n)))
    }

    pub fn array(a: Array) -> Val {
        Val::A(Arc::new(a))
    }

    /// An array result, or its error.
    pub fn from_array(a: Result<Array, ErrorKind>) -> Val {
        match a {
            Ok(a) if a.rows() == 1 && a.cols() == 1 => Val::S(a.get(0, 0).clone()),
            Ok(a) => Val::A(Arc::new(a)),
            Err(e) => Val::err(e),
        }
    }

    /// The error this value is, if it is one.
    pub fn as_error(&self) -> Option<ErrorKind> {
        match self {
            Val::S(Value::Error(e)) => Some(*e),
            _ => None,
        }
    }
}

impl From<Value> for Val {
    fn from(v: Value) -> Val {
        Val::S(v)
    }
}

/// A formula's final result: one value, or an array to spill.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Value(Value),
    Array(Arc<Array>),
}

/// LAMBDA calls may nest this deep (recursive LAMBDAs in names).
const MAX_CALL_DEPTH: u32 = 100;

/// Evaluates expressions for one formula.
pub struct Ev<'a> {
    pub ctx: &'a dyn EvalContext,
    depth: Cell<u32>,
    /// How far relative references move: a formula shared down a column is
    /// stored once and evaluated for each cell with that cell's offset.
    shift: Cell<(i64, i64)>,
}

/// Evaluate a formula as a cell shows it: an array result is kept whole
/// (to spill); a blank result shows as 0, like Excel's `=A1` on a blank.
pub fn evaluate_outcome(expr: &Expr, ctx: &dyn EvalContext) -> Outcome {
    evaluate_outcome_shifted(expr, 0, 0, ctx)
}

/// [`evaluate_outcome`] for `expr` with its relative references moved by
/// `dc` columns and `dr` rows (a shared formula in one of its cells).
pub fn evaluate_outcome_shifted(expr: &Expr, dc: i64, dr: i64, ctx: &dyn EvalContext) -> Outcome {
    let ev = Ev::new(ctx);
    ev.shift.set((dc, dr));
    let v = ev.eval(expr, &None);
    ev.outcome(v)
}

/// Evaluate a formula to one value (the top-left one of an array result).
pub fn evaluate(expr: &Expr, ctx: &dyn EvalContext) -> Value {
    match evaluate_outcome(expr, ctx) {
        Outcome::Value(v) => v,
        Outcome::Array(a) => a.get(0, 0).clone(),
    }
}

impl<'a> Ev<'a> {
    pub fn new(ctx: &'a dyn EvalContext) -> Self {
        Ev { ctx, depth: Cell::new(0), shift: Cell::new((0, 0)) }
    }

    /// The current reference offset (for LAMBDA to capture).
    pub fn shift(&self) -> (i64, i64) {
        self.shift.get()
    }

    fn with_shift<T>(&self, shift: (i64, i64), f: impl FnOnce() -> T) -> T {
        let before = self.shift.replace(shift);
        let out = f();
        self.shift.set(before);
        out
    }

    fn cell_at(&self, r: &CellRef) -> (u32, u32) {
        let (dc, dr) = self.shift.get();
        (r.col_at(dc), r.row_at(dr))
    }

    pub fn eval(&self, expr: &Expr, env: &Env) -> Val {
        match expr {
            Expr::Number(n) => Val::S(Value::Number(*n)),
            Expr::Text(s) => Val::S(Value::Text(s.clone())),
            Expr::Bool(b) => Val::S(Value::Bool(*b)),
            Expr::Error(e) => Val::err(*e),
            Expr::Missing => Val::S(Value::Empty),
            Expr::Ref(r) => {
                let (c, row) = self.cell_at(r);
                Val::R(Area::cell(r.sheet.clone(), c, row))
            }
            Expr::Range(r) => {
                let (dc, dr) = self.shift.get();
                Val::R(Area { sheet: r.sheet.clone(), bounds: r.bounds_at(dc, dr), whole_columns: r.whole_columns })
            }
            Expr::Name(n) => match lookup(env, n) {
                Some(b) => b.value.clone(),
                // The workbook binds defined names before evaluating;
                // anything still here is unknown.
                None => Val::err(ErrorKind::Name),
            },
            Expr::Structured(_) => Val::err(ErrorKind::Ref),
            Expr::Paren(e) => self.eval(e, env),
            Expr::Unary(UnaryOp::Plus, e) => self.eval(e, env),
            Expr::Unary(UnaryOp::Neg, e) => {
                let v = self.eval(e, env);
                self.map(&v, &|x| number_result(to_number(x).map(|n| -n)))
            }
            Expr::Unary(UnaryOp::Implicit, e) => {
                let v = self.eval(e, env);
                self.implicit(v)
            }
            Expr::Percent(e) => {
                let v = self.eval(e, env);
                self.map(&v, &|x| number_result(to_number(x).map(|n| n / 100.0)))
            }
            Expr::Binary(BinOp::Range, a, b) => match (self.eval(a, env), self.eval(b, env)) {
                // `A1:INDEX(…)`: the smallest range holding both references.
                (Val::R(x), Val::R(y)) if x.sheet == y.sheet || y.sheet.is_none() || x.sheet.is_none() => {
                    let bounds = Bounds {
                        c0: x.bounds.c0.min(y.bounds.c0),
                        r0: x.bounds.r0.min(y.bounds.r0),
                        c1: x.bounds.c1.max(y.bounds.c1),
                        r1: x.bounds.r1.max(y.bounds.r1),
                    };
                    Val::R(Area { sheet: x.sheet.or(y.sheet), bounds, whole_columns: x.whole_columns && y.whole_columns })
                }
                (Val::S(Value::Error(e)), _) | (_, Val::S(Value::Error(e))) => Val::err(e),
                _ => Val::err(ErrorKind::Value),
            },
            Expr::Binary(op, a, b) => {
                let (a, b) = (self.eval(a, env), self.eval(b, env));
                let op = *op;
                self.broadcast(&[a, b], &|v| binary(op, &v[0], &v[1]))
            }
            Expr::Call(name, args) => match lookup(env, name) {
                // A LET variable holding a LAMBDA is called like a function.
                Some(Binding { value: Val::L(f), .. }) => {
                    let f = f.clone();
                    self.invoke(&f, args, env)
                }
                _ => {
                    let v = functions::call(self, name, args, env);
                    if matches!(v, Val::S(Value::Error(ErrorKind::Name)))
                        && !functions::is_builtin(name)
                        && let Some(def) = self.ctx.defined_function(name)
                    {
                        return match self.with_shift((0, 0), || self.eval(&def, &None)) {
                            Val::L(f) => self.invoke(&f, args, env),
                            Val::S(Value::Error(e)) => Val::err(e),
                            _ => Val::err(ErrorKind::Value),
                        };
                    }
                    v
                }
            },
            Expr::Invoke(callee, args) => match self.eval(callee, env) {
                Val::L(f) => self.invoke(&f, args, env),
                Val::S(Value::Error(e)) => Val::err(e),
                _ => Val::err(ErrorKind::Value),
            },
            Expr::Array(rows) => {
                let data: Vec<Value> = rows
                    .iter()
                    .flatten()
                    .map(|e| match e {
                        Expr::Number(n) => Value::Number(*n),
                        Expr::Text(s) => Value::Text(s.clone()),
                        Expr::Bool(b) => Value::Bool(*b),
                        Expr::Error(e) => Value::Error(*e),
                        _ => Value::Error(ErrorKind::Value),
                    })
                    .collect();
                let cols = rows.first().map_or(0, Vec::len);
                Val::from_array(Array::new(rows.len(), cols, data))
            }
            Expr::Spill(r) => {
                let (c, row) = self.cell_at(r);
                match self.ctx.spill_range(r.sheet.as_deref(), c, row) {
                    Some(bounds) => Val::R(Area { sheet: r.sheet.clone(), bounds, whole_columns: false }),
                    None => Val::err(ErrorKind::Ref),
                }
            }
        }
    }

    /// Call a LAMBDA with argument expressions evaluated in the caller's scope.
    pub fn invoke(&self, f: &Lambda, args: &[Expr], env: &Env) -> Val {
        if args.len() > f.params.len() {
            return Val::err(ErrorKind::Value);
        }
        let values: Vec<(Val, bool)> = args
            .iter()
            .map(|a| match a {
                Expr::Missing => (Val::S(Value::Empty), true),
                e => (self.eval(e, env), false),
            })
            .collect();
        self.apply(f, values)
    }

    /// Call a LAMBDA with values (for MAP, REDUCE and friends).
    pub fn call(&self, f: &Lambda, args: Vec<Val>) -> Val {
        if args.len() != f.params.len() {
            return Val::err(ErrorKind::Value);
        }
        self.apply(f, args.into_iter().map(|v| (v, false)).collect())
    }

    fn apply(&self, f: &Lambda, mut args: Vec<(Val, bool)>) -> Val {
        if self.depth.get() >= MAX_CALL_DEPTH {
            return Val::err(ErrorKind::Num);
        }
        args.resize(f.params.len(), (Val::S(Value::Empty), true));
        let mut scope = f.env.clone();
        for (name, (value, omitted)) in f.params.iter().zip(args) {
            scope = bind(&scope, name, value, omitted);
        }
        self.depth.set(self.depth.get() + 1);
        let result = self.with_shift(f.shift, || self.eval(&f.body, &scope));
        self.depth.set(self.depth.get() - 1);
        result
    }

    /// Turn a final value into what the cell shows.
    pub fn outcome(&self, v: Val) -> Outcome {
        let blank_is_zero = |v: Value| if v.is_empty() { Value::Number(0.0) } else { v };
        match v {
            Val::S(v) => Outcome::Value(blank_is_zero(v)),
            Val::L(_) => Outcome::Value(Value::Error(ErrorKind::Calc)),
            other => match self.array(&other) {
                Err(e) => Outcome::Value(Value::Error(e)),
                Ok(a) if a.len() == 1 => Outcome::Value(blank_is_zero(a.get(0, 0).clone())),
                Ok(a) => {
                    let (rows, cols) = (a.rows(), a.cols());
                    let data = Arc::unwrap_or_clone(a).into_values().into_iter().map(blank_is_zero).collect();
                    match Array::new(rows, cols, data) {
                        Ok(arr) => Outcome::Array(Arc::new(arr)),
                        Err(e) => Outcome::Value(Value::Error(e)),
                    }
                }
            },
        }
    }

    /// The part of an area that can hold data: whole columns stop at the
    /// last used row, whole rows at the last used column.
    pub fn clip(&self, a: &Area) -> Result<Bounds, ErrorKind> {
        let mut b = a.bounds;
        if a.whole_columns {
            let last = self.ctx.used_rows(a.sheet.as_deref())?.unwrap_or(0);
            b.r1 = b.r1.min(last);
        }
        if b.c0 == 0 && b.c1 == MAX_COL && b.height() > 0 {
            let last = self.ctx.used_cols(a.sheet.as_deref())?.unwrap_or(0);
            b.c1 = last;
        }
        Ok(b)
    }

    /// Read an area into an array.
    pub fn materialize(&self, a: &Area) -> Result<Arc<Array>, ErrorKind> {
        let b = self.clip(a)?;
        let (rows, cols) = (b.height() as usize, b.width() as usize);
        if rows.saturating_mul(cols) > crate::formula::value::MAX_ARRAY_CELLS {
            return Err(ErrorKind::Num);
        }
        if rows * cols == 1 {
            return Ok(Arc::new(Array::scalar(self.ctx.cell(a.sheet.as_deref(), b.c0, b.r0))));
        }
        let mut data = vec![Value::Empty; rows * cols];
        self.ctx.for_each_cell(a.sheet.as_deref(), b, &mut |c, r, v| {
            data[(r - b.r0) as usize * cols + (c - b.c0) as usize] = v.clone();
            true
        })?;
        Ok(Arc::new(Array::new(rows, cols, data)?))
    }

    /// Any value as an array (a single value is 1×1).
    pub fn array(&self, v: &Val) -> Result<Arc<Array>, ErrorKind> {
        match v {
            Val::S(x) => Ok(Arc::new(Array::scalar(x.clone()))),
            Val::A(a) => Ok(a.clone()),
            Val::R(area) => self.materialize(area),
            Val::L(_) => Err(ErrorKind::Calc),
        }
    }

    /// One value where only one makes sense; a block of several is `#VALUE!`.
    pub fn value(&self, v: &Val) -> Value {
        match v {
            Val::S(x) => x.clone(),
            Val::R(a) if a.bounds.area() == 1 => self.ctx.cell(a.sheet.as_deref(), a.bounds.c0, a.bounds.r0),
            Val::A(arr) if arr.len() == 1 => arr.get(0, 0).clone(),
            Val::L(_) => Value::Error(ErrorKind::Calc),
            _ => Value::Error(ErrorKind::Value),
        }
    }

    /// `@`: one value from a block, the one in the formula's own row or
    /// column (or the first value of an array).
    pub fn implicit(&self, v: Val) -> Val {
        match v {
            Val::R(a) if a.bounds.area() > 1 => {
                let b = a.bounds;
                let (col, row) = self.ctx.origin();
                let pick = if b.width() == 1 && (b.r0..=b.r1).contains(&row) {
                    Some((b.c0, row))
                } else if b.height() == 1 && (b.c0..=b.c1).contains(&col) {
                    Some((col, b.r0))
                } else if b.contains(col, row) {
                    Some((col, row))
                } else {
                    None
                };
                match pick {
                    Some((c, r)) => Val::S(self.ctx.cell(a.sheet.as_deref(), c, r)),
                    None => Val::err(ErrorKind::Value),
                }
            }
            Val::A(arr) => Val::S(arr.get(0, 0).clone()),
            other => Val::S(self.value(&other)),
        }
    }

    /// Apply `f` to one value or to each element of an array.
    pub fn map(&self, v: &Val, f: &dyn Fn(&Value) -> Value) -> Val {
        self.broadcast(std::slice::from_ref(v), &|xs| f(&xs[0]))
    }

    /// Apply `f` element by element across arguments, Excel style: a
    /// single value is used everywhere, a single row is repeated down, a
    /// single column across; positions past a smaller array are `#N/A`.
    pub fn broadcast(&self, vals: &[Val], f: &dyn Fn(&[Value]) -> Value) -> Val {
        let single = |v: &Val| match v {
            Val::S(_) => true,
            Val::R(a) => a.bounds.area() == 1,
            Val::A(arr) => arr.len() == 1,
            Val::L(_) => true,
        };
        if vals.iter().all(single) {
            let xs: Vec<Value> = vals.iter().map(|v| self.value(v)).collect();
            return Val::S(f(&xs));
        }
        let mut arrays = Vec::with_capacity(vals.len());
        for v in vals {
            match self.array(v) {
                Ok(a) => arrays.push(a),
                Err(e) => return Val::err(e),
            }
        }
        let rows = arrays.iter().map(|a| a.rows()).max().unwrap_or(1);
        let cols = arrays.iter().map(|a| a.cols()).max().unwrap_or(1);
        if rows.saturating_mul(cols) > crate::formula::value::MAX_ARRAY_CELLS {
            return Val::err(ErrorKind::Num);
        }
        let mut data = Vec::with_capacity(rows * cols);
        let mut xs: Vec<Value> = Vec::with_capacity(arrays.len());
        for r in 0..rows {
            for c in 0..cols {
                xs.clear();
                let mut missing = false;
                for a in &arrays {
                    let rr = if a.rows() == 1 { 0 } else { r };
                    let cc = if a.cols() == 1 { 0 } else { c };
                    match a.try_get(rr, cc) {
                        Some(v) => xs.push(v.clone()),
                        None => missing = true,
                    }
                }
                data.push(if missing { Value::Error(ErrorKind::NA) } else { f(&xs) });
            }
        }
        Val::from_array(Array::new(rows, cols, data))
    }
}

/// Wrap an f64 result, turning NaN/infinity into `#NUM!`.
pub(crate) fn number_result(n: Result<f64, ErrorKind>) -> Value {
    match n {
        Ok(n) if n.is_finite() => Value::Number(if n == 0.0 { 0.0 } else { n }),
        Ok(_) => Value::Error(ErrorKind::Num),
        Err(e) => Value::Error(e),
    }
}

/// Coerce for arithmetic: blank → 0, TRUE → 1, numeric text → number.
pub(crate) fn to_number(v: &Value) -> Result<f64, ErrorKind> {
    match v {
        Value::Number(n) => Ok(*n),
        Value::Empty => Ok(0.0),
        Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Value::Text(s) => coerce_text_to_number(s).ok_or(ErrorKind::Value),
        Value::Error(e) => Err(*e),
    }
}

/// Coerce for text operations: numbers use the General format.
pub(crate) fn to_text(v: &Value) -> Result<String, ErrorKind> {
    match v {
        Value::Number(n) => Ok(format_general(*n)),
        Value::Text(s) => Ok(s.clone()),
        Value::Bool(true) => Ok("TRUE".to_string()),
        Value::Bool(false) => Ok("FALSE".to_string()),
        Value::Empty => Ok(String::new()),
        Value::Error(e) => Err(*e),
    }
}

/// Coerce for conditions: numbers are TRUE unless 0, text must say TRUE/FALSE.
pub(crate) fn to_bool(v: &Value) -> Result<bool, ErrorKind> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::Number(n) => Ok(*n != 0.0),
        Value::Empty => Ok(false),
        Value::Text(s) if s.eq_ignore_ascii_case("TRUE") => Ok(true),
        Value::Text(s) if s.eq_ignore_ascii_case("FALSE") => Ok(false),
        Value::Text(_) => Err(ErrorKind::Value),
        Value::Error(e) => Err(*e),
    }
}

/// Numbers are compared at Excel's 15-digit precision, so `0.1+0.2=0.3` is TRUE.
pub(crate) fn numbers_equal(a: f64, b: f64) -> bool {
    // Equal numbers, or numbers too far apart to agree in 15 significant
    // digits, need no rounding (which formats them, and is slow).
    if a == b {
        return true;
    }
    if (a - b).abs() > 1e-13 * a.abs().max(b.abs()) {
        return false;
    }
    round_significant(a, SIGNIFICANT_DIGITS) == round_significant(b, SIGNIFICANT_DIGITS)
}

fn type_rank(v: &Value) -> u8 {
    match v {
        Value::Number(_) | Value::Empty => 0,
        Value::Text(_) => 1,
        Value::Bool(_) => 2,
        Value::Error(_) => 3,
    }
}

/// Excel ordering for comparison operators: numbers < text < logicals; text
/// is case-insensitive; a blank equals 0, "" or FALSE depending on the other side.
pub(crate) fn compare(a: &Value, b: &Value) -> Result<Ordering, ErrorKind> {
    if let Value::Error(e) = a {
        return Err(*e);
    }
    if let Value::Error(e) = b {
        return Err(*e);
    }
    let blank_like = |other: &Value| match other {
        Value::Text(_) => Value::Text(String::new()),
        Value::Bool(_) => Value::Bool(false),
        _ => Value::Number(0.0),
    };
    let a = if a.is_empty() { blank_like(b) } else { a.clone() };
    let b = if b.is_empty() { blank_like(&a) } else { b.clone() };
    let (ra, rb) = (type_rank(&a), type_rank(&b));
    if ra != rb {
        return Ok(ra.cmp(&rb));
    }
    Ok(match (&a, &b) {
        (Value::Number(x), Value::Number(y)) => {
            if numbers_equal(*x, *y) {
                Ordering::Equal
            } else {
                x.partial_cmp(y).unwrap_or(Ordering::Equal)
            }
        }
        (Value::Text(x), Value::Text(y)) => compare_text(x, y),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        _ => Ordering::Equal,
    })
}

/// Case-insensitive text order.
pub(crate) fn compare_text(a: &str, b: &str) -> Ordering {
    a.chars().flat_map(char::to_lowercase).cmp(b.chars().flat_map(char::to_lowercase))
}

/// Excel sets an addition or subtraction result to exactly 0 when it is
/// smaller than the rounding noise of its operands, so `=0.1+0.2-0.3` is 0.
fn snap_to_zero(result: f64, a: f64, b: f64) -> f64 {
    let scale = a.abs().max(b.abs());
    if result != 0.0 && result.abs() < scale * 1e-15 { 0.0 } else { result }
}

pub(crate) fn binary(op: BinOp, a: &Value, b: &Value) -> Value {
    let num = |f: fn(f64, f64) -> Result<f64, ErrorKind>| {
        let x = match to_number(a) {
            Ok(x) => x,
            Err(e) => return Value::Error(e),
        };
        let y = match to_number(b) {
            Ok(y) => y,
            Err(e) => return Value::Error(e),
        };
        number_result(f(x, y))
    };
    let cmp = |test: fn(Ordering) -> bool| match compare(a, b) {
        Ok(o) => Value::Bool(test(o)),
        Err(e) => Value::Error(e),
    };
    match op {
        BinOp::Add => num(|x, y| Ok(snap_to_zero(x + y, x, y))),
        BinOp::Sub => num(|x, y| Ok(snap_to_zero(x - y, x, y))),
        BinOp::Mul => num(|x, y| Ok(x * y)),
        BinOp::Div => num(|x, y| if y == 0.0 { Err(ErrorKind::Div0) } else { Ok(x / y) }),
        BinOp::Pow => num(power),
        BinOp::Concat => match (to_text(a), to_text(b)) {
            (Ok(x), Ok(y)) => Value::Text(x + y.as_str()),
            (Err(e), _) | (_, Err(e)) => Value::Error(e),
        },
        BinOp::Eq => cmp(|o| o == Ordering::Equal),
        BinOp::Ne => cmp(|o| o != Ordering::Equal),
        BinOp::Lt => cmp(|o| o == Ordering::Less),
        BinOp::Le => cmp(|o| o != Ordering::Greater),
        BinOp::Gt => cmp(|o| o == Ordering::Greater),
        BinOp::Ge => cmp(|o| o != Ordering::Less),
        BinOp::Range => Value::Error(ErrorKind::Value),
    }
}

/// `x^y` with Excel's special cases.
pub(crate) fn power(x: f64, y: f64) -> Result<f64, ErrorKind> {
    if x == 0.0 && y == 0.0 {
        Err(ErrorKind::Num)
    } else if x == 0.0 && y < 0.0 {
        Err(ErrorKind::Div0)
    } else if x < 0.0 && y.fract() != 0.0 {
        // Odd roots of negatives are real: (-8)^(1/3) = -2.
        let inv = 1.0 / y;
        if inv.fract() == 0.0 && (inv as i64) % 2 != 0 {
            Ok(-(-x).powf(y))
        } else {
            Err(ErrorKind::Num)
        }
    } else {
        Ok(x.powf(y))
    }
}

/// A small in-memory sheet for evaluator tests.
#[cfg(test)]
pub(crate) mod test_grid {
    use std::collections::BTreeMap;

    use super::*;
    use crate::formula::parser::parse_formula;
    use crate::model::address::parse_a1;

    #[derive(Default)]
    pub struct Grid {
        /// Keyed by (row, col) so iteration is row-major.
        cells: BTreeMap<(u32, u32), Value>,
        pub other: BTreeMap<(u32, u32), Value>,
        /// Rows that are filtered out or hidden.
        pub rows: BTreeMap<u32, RowState>,
    }

    impl Grid {
        pub fn with(cells: &[(&str, Value)]) -> Self {
            let mut g = Grid::default();
            for (a1, v) in cells {
                let a = parse_a1(a1).expect("valid A1");
                g.cells.insert((a.row, a.col), v.clone());
            }
            g
        }

        pub fn eval(&self, src: &str) -> Value {
            match parse_formula(src) {
                Ok(e) => evaluate(&e, self),
                Err(msg) => panic!("parse error in {src}: {msg}"),
            }
        }

        /// All values of a result, row by row (a single value is one row of one).
        pub fn eval_rows(&self, src: &str) -> Vec<Vec<Value>> {
            let e = parse_formula(src).unwrap_or_else(|msg| panic!("parse error in {src}: {msg}"));
            match evaluate_outcome(&e, self) {
                Outcome::Value(v) => vec![vec![v]],
                Outcome::Array(a) => (0..a.rows()).map(|r| a.row(r).to_vec()).collect(),
            }
        }

        fn sheet(&self, sheet: Option<&str>) -> Result<&BTreeMap<(u32, u32), Value>, ErrorKind> {
            match sheet {
                None => Ok(&self.cells),
                Some(s) if s.eq_ignore_ascii_case("Other") => Ok(&self.other),
                Some(_) => Err(ErrorKind::Ref),
            }
        }
    }

    impl EvalContext for Grid {
        fn row_state(&self, sheet: Option<&str>, row: u32) -> RowState {
            match sheet {
                None => self.rows.get(&row).copied().unwrap_or(RowState::Visible),
                Some(_) => RowState::Visible,
            }
        }

        fn cell(&self, sheet: Option<&str>, col: u32, row: u32) -> Value {
            match self.sheet(sheet) {
                Ok(cells) => cells.get(&(row, col)).cloned().unwrap_or_default(),
                Err(e) => Value::Error(e),
            }
        }

        fn for_each_cell(
            &self,
            sheet: Option<&str>,
            b: Bounds,
            visit: &mut dyn FnMut(u32, u32, &Value) -> bool,
        ) -> Result<(), ErrorKind> {
            for (&(row, col), v) in self.sheet(sheet)?.range((b.r0, 0)..=(b.r1, u32::MAX)) {
                if b.contains(col, row) && !v.is_empty() && !visit(col, row, v) {
                    break;
                }
            }
            Ok(())
        }

        fn today(&self) -> f64 {
            46000.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_grid::Grid;
    use super::*;

    fn n(x: f64) -> Value {
        Value::Number(x)
    }
    fn t(s: &str) -> Value {
        Value::Text(s.to_string())
    }
    fn err(e: ErrorKind) -> Value {
        Value::Error(e)
    }

    #[test]
    fn arithmetic_and_precedence() {
        let g = Grid::default();
        assert_eq!(g.eval("1+2*3"), n(7.0));
        assert_eq!(g.eval("(1+2)*3"), n(9.0));
        assert_eq!(g.eval("-2^2"), n(4.0));
        assert_eq!(g.eval("2^3^2"), n(64.0));
        assert_eq!(g.eval("10%"), n(0.1));
        assert_eq!(g.eval("200*15%"), n(30.0));
        assert_eq!(g.eval("1E3/4"), n(250.0));
    }

    #[test]
    fn floating_point_matches_excel() {
        let g = Grid::default();
        assert_eq!(g.eval("0.1+0.2=0.3"), Value::Bool(true));
        assert_eq!(g.eval("0.1+0.2-0.3"), n(0.0));
        assert_eq!(g.eval("1-0.9-0.1"), n(0.0));
        // Real differences are kept.
        assert_eq!(g.eval("1-0.999"), n(1.0 - 0.999));
        assert_eq!(g.eval("0.1+0.2"), n(0.1 + 0.2));
    }

    #[test]
    fn errors_are_values() {
        let g = Grid::with(&[("A1", n(0.0)), ("A2", t("abc"))]);
        assert_eq!(g.eval("1/A1"), err(ErrorKind::Div0));
        assert_eq!(g.eval("A2+1"), err(ErrorKind::Value));
        assert_eq!(g.eval("(1/A1)&\"x\""), err(ErrorKind::Div0));
        assert_eq!(g.eval("NOPE(1)"), err(ErrorKind::Name));
        assert_eq!(g.eval("foo+1"), err(ErrorKind::Name));
        assert_eq!(g.eval("Missing!A1"), err(ErrorKind::Ref));
        assert_eq!(g.eval("0^0"), err(ErrorKind::Num));
        assert_eq!(g.eval("10^400"), err(ErrorKind::Num));
        // A range on its own spills; the top-left value comes first.
        assert_eq!(g.eval("A1:A2"), n(0.0));
        assert_eq!(g.eval_rows("A1:A2"), vec![vec![n(0.0)], vec![t("abc")]]);
        assert_eq!(g.eval("@A1:A2"), n(0.0));
        assert_eq!(g.eval("@B5:C6"), err(ErrorKind::Value));
        assert_eq!(g.eval("#N/A"), err(ErrorKind::NA));
    }

    #[test]
    fn coercion_rules() {
        let g = Grid::with(&[("A1", t(" 12 ")), ("A2", Value::Bool(true))]);
        assert_eq!(g.eval("A1*2"), n(24.0));
        assert_eq!(g.eval("A2+1"), n(2.0));
        assert_eq!(g.eval("B9+1"), n(1.0));
        assert_eq!(g.eval("B9"), n(0.0));
        assert_eq!(g.eval("\"Total: \"&1/4"), t("Total: 0.25"));
        assert_eq!(g.eval("\"a\"&TRUE"), t("aTRUE"));
    }

    #[test]
    fn comparisons() {
        let g = Grid::default();
        assert_eq!(g.eval("\"abc\"=\"ABC\""), Value::Bool(true));
        assert_eq!(g.eval("\"b\">\"A\""), Value::Bool(true));
        assert_eq!(g.eval("1<\"a\""), Value::Bool(true)); // numbers sort before text
        assert_eq!(g.eval("\"z\"<TRUE"), Value::Bool(true)); // text before logicals
        assert_eq!(g.eval("\"1\"=1"), Value::Bool(false));
        assert_eq!(g.eval("B9=0"), Value::Bool(true));
        assert_eq!(g.eval("B9=\"\""), Value::Bool(true));
        assert_eq!(g.eval("B9=FALSE"), Value::Bool(true));
        assert_eq!(g.eval("2<>2"), Value::Bool(false));
    }

    #[test]
    fn other_sheet() {
        let mut g = Grid::default();
        g.other.insert((0, 0), n(5.0));
        assert_eq!(g.eval("Other!A1*2"), n(10.0));
        assert_eq!(g.eval("SUM(Other!A1:B5)"), n(5.0));
    }
}
