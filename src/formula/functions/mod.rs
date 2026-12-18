//! Built-in functions, following Excel's argument rules:
//!
//! * Aggregates (`SUM`, `AVERAGE`, …) use only the numbers found in
//!   references and arrays; text, logicals and blanks there are skipped.
//!   Values typed directly as arguments are converted (`SUM("3", TRUE)` is 4).
//! * Errors inside the cells being added up make the result that error.
//! * `IF`, `IFERROR`, `CHOOSE` and friends evaluate only what they return.
//! * Functions of single values work element by element on arrays:
//!   `=LEN(A1:A5)` gives five lengths.
//!
//! Each category lives in its own module with a `call` (returns `None` for
//! names it does not know) and a `NAMES` list.

use std::ops::Range;
use std::sync::Arc;

use crate::formula::ast::Expr;
use crate::formula::eval::{number_result, to_bool, to_number, to_text, Area, Env, Ev, Lambda, Val};
use crate::formula::value::{Array, ErrorKind, Value};

pub(crate) mod criteria;
mod datetime;
mod engineering;
mod financial;
mod info;
mod logical;
mod lookup;
mod math;
mod pattern;
mod stats;
mod text;

pub(crate) use datetime::{parse_date_time, ymd_from_serial};

type Module = fn(&str, &Args) -> Option<Val>;

const MODULES: &[(Module, &[&str])] = &[
    (logical::call, logical::NAMES),
    (math::call, math::NAMES),
    (stats::call, stats::NAMES),
    (text::call, text::NAMES),
    (datetime::call, datetime::NAMES),
    (lookup::call, lookup::NAMES),
    (info::call, info::NAMES),
    (financial::call, financial::NAMES),
    (engineering::call, engineering::NAMES),
    (pattern::call, pattern::NAMES),
];

/// Call a built-in function by its upper-case name.
pub fn call(ev: &Ev, name: &str, args: &[Expr], env: &Env) -> Val {
    let a = Args { ev, exprs: args, env };
    // Old spellings Excel still accepts.
    let name = match name {
        "STDEV" => "STDEV.S",
        "STDEVP" => "STDEV.P",
        "VAR" => "VAR.S",
        "VARP" => "VAR.P",
        "MODE" => "MODE.SNGL",
        "RANK" => "RANK.EQ",
        "PERCENTILE" => "PERCENTILE.INC",
        "QUARTILE" => "QUARTILE.INC",
        "PERCENTRANK" => "PERCENTRANK.INC",
        "CONCATENATE" => "CONCAT",
        "CEILING.PRECISE" | "ISO.CEILING" => "CEILING.PRECISE",
        "COVAR" => "COVARIANCE.P",
        "FORECAST" => "FORECAST.LINEAR",
        "NORMDIST" => "NORM.DIST",
        "NORMINV" => "NORM.INV",
        "NORMSDIST" => "NORMSDIST",
        "NORMSINV" => "NORM.S.INV",
        "EXPONDIST" => "EXPON.DIST",
        "POISSON" => "POISSON.DIST",
        "BINOMDIST" => "BINOM.DIST",
        "LOGNORMDIST" => "LOGNORM.DIST",
        "WEIBULL" => "WEIBULL.DIST",
        "CONFIDENCE" => "CONFIDENCE.NORM",
        "GAMMADIST" => "GAMMA.DIST",
        "BETADIST" => "BETA.DIST",
        "CHIDIST" => "CHISQ.DIST.RT",
        "CHIINV" => "CHISQ.INV.RT",
        "TDIST" => "TDIST",
        "TINV" => "T.INV.2T",
        "FDIST" => "F.DIST.RT",
        "FINV" => "F.INV.RT",
        "ERF.PRECISE" => "ERF",
        "ERFC.PRECISE" => "ERFC",
        "GAMMALN.PRECISE" => "GAMMALN",
        other => other,
    };
    for (module, _) in MODULES {
        if let Some(v) = module(name, &a) {
            return v;
        }
    }
    Val::err(ErrorKind::Name)
}

/// Is this a built-in function (as opposed to a LAMBDA in a defined name)?
pub fn is_builtin(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    all_names().any(|n| n == upper)
        || matches!(
            upper.as_str(),
            "STDEV" | "STDEVP" | "VAR" | "VARP" | "MODE" | "RANK" | "PERCENTILE" | "QUARTILE" | "PERCENTRANK"
                | "CONCATENATE" | "ISO.CEILING" | "COVAR" | "FORECAST" | "NORMDIST" | "NORMINV" | "NORMSINV"
                | "EXPONDIST" | "POISSON" | "BINOMDIST" | "LOGNORMDIST" | "WEIBULL" | "CONFIDENCE" | "GAMMADIST"
                | "BETADIST" | "CHIDIST" | "CHIINV" | "TINV" | "FDIST" | "FINV" | "ERF.PRECISE" | "ERFC.PRECISE"
                | "GAMMALN.PRECISE"
        )
}

/// Every built-in function name, for autocomplete and documentation.
pub fn all_names() -> impl Iterator<Item = &'static str> {
    MODULES.iter().flat_map(|(_, names)| names.iter().copied())
}

/// Built-in function names by category, in Excel's Function Library order
/// where the categories match.
pub fn categories() -> [(&'static str, &'static [&'static str]); 10] {
    [
        ("Financial", financial::NAMES),
        ("Logical", logical::NAMES),
        ("Text", text::NAMES),
        ("Date & Time", datetime::NAMES),
        ("Lookup & Reference", lookup::NAMES),
        ("Math & Trig", math::NAMES),
        ("Statistical", stats::NAMES),
        ("Engineering", engineering::NAMES),
        ("Information", info::NAMES),
        ("Patterns & Regex", pattern::NAMES),
    ]
}

pub(crate) type R<T> = Result<T, ErrorKind>;

/// A function's arguments, evaluated on demand.
pub(crate) struct Args<'a> {
    pub ev: &'a Ev<'a>,
    pub exprs: &'a [Expr],
    pub env: &'a Env,
}

impl Args<'_> {
    pub fn len(&self) -> usize {
        self.exprs.len()
    }

    pub fn arity(&self, min: usize, max: usize) -> R<()> {
        if (min..=max).contains(&self.exprs.len()) { Ok(()) } else { Err(ErrorKind::Value) }
    }

    /// The argument is there and not left empty (`F(1,,3)`).
    pub fn has(&self, i: usize) -> bool {
        self.exprs.get(i).is_some_and(|e| !matches!(e, Expr::Missing))
    }

    pub fn val(&self, i: usize) -> Val {
        match self.exprs.get(i) {
            Some(e) => self.ev.eval(e, self.env),
            None => Val::S(Value::Empty),
        }
    }

    /// One value (a block of several is `#VALUE!`).
    pub fn value(&self, i: usize) -> Value {
        self.ev.value(&self.val(i))
    }

    pub fn num(&self, i: usize) -> R<f64> {
        to_number(&self.value(i))
    }

    pub fn num_or(&self, i: usize, default: f64) -> R<f64> {
        if self.has(i) { self.num(i) } else { Ok(default) }
    }

    pub fn text(&self, i: usize) -> R<String> {
        to_text(&self.value(i))
    }

    pub fn bool_or(&self, i: usize, default: bool) -> R<bool> {
        if self.has(i) { to_bool(&self.value(i)) } else { Ok(default) }
    }

    /// The argument as an array. A single error value is returned as `Err`.
    pub fn array(&self, i: usize) -> R<Arc<Array>> {
        let v = self.val(i);
        if let Some(e) = v.as_error() {
            return Err(e);
        }
        self.ev.array(&v)
    }

    /// A reference argument (`A1:B9`).
    pub fn area(&self, i: usize) -> R<Area> {
        match self.val(i) {
            Val::R(a) => Ok(a),
            Val::S(Value::Error(e)) => Err(e),
            _ => Err(ErrorKind::Value),
        }
    }

    pub fn lambda(&self, i: usize) -> R<Arc<Lambda>> {
        match self.val(i) {
            Val::L(f) => Ok(f),
            Val::S(Value::Error(e)) => Err(e),
            _ => Err(ErrorKind::Value),
        }
    }
}

/// The values of one call of a lifted function (single values only).
pub(crate) struct S<'a> {
    pub v: &'a [Value],
}

impl S<'_> {
    pub fn has(&self, i: usize) -> bool {
        i < self.v.len()
    }

    pub fn get(&self, i: usize) -> &Value {
        static EMPTY: Value = Value::Empty;
        self.v.get(i).unwrap_or(&EMPTY)
    }

    pub fn num(&self, i: usize) -> R<f64> {
        to_number(self.get(i))
    }

    pub fn num_or(&self, i: usize, d: f64) -> R<f64> {
        if self.has(i) { self.num(i) } else { Ok(d) }
    }

    /// Whole number (truncated), as Excel truncates counts and positions.
    pub fn int(&self, i: usize) -> R<i64> {
        let n = self.num(i)?;
        if n.abs() > 9.007e15 {
            return Err(ErrorKind::Num);
        }
        Ok(n.trunc() as i64)
    }

    pub fn int_or(&self, i: usize, d: i64) -> R<i64> {
        if self.has(i) { self.int(i) } else { Ok(d) }
    }

    pub fn text(&self, i: usize) -> R<String> {
        to_text(self.get(i))
    }

    pub fn text_or(&self, i: usize, d: &str) -> R<String> {
        if self.has(i) { self.text(i) } else { Ok(d.to_string()) }
    }

    pub fn bool_or(&self, i: usize, d: bool) -> R<bool> {
        if self.has(i) { to_bool(self.get(i)) } else { Ok(d) }
    }
}

/// A function of single values, applied element by element when any
/// argument is an array or a block of cells.
pub(crate) fn lift(a: &Args, min: usize, max: usize, f: impl Fn(&S) -> R<Value>) -> Val {
    if let Err(e) = a.arity(min, max) {
        return Val::err(e);
    }
    let vals: Vec<Val> = (0..a.len()).map(|i| a.val(i)).collect();
    a.ev.broadcast(&vals, &|xs| f(&S { v: xs }).unwrap_or_else(Value::Error))
}

/// A number result (NaN and infinity become `#NUM!`).
pub(crate) fn num(n: f64) -> R<Value> {
    match number_result(Ok(n)) {
        Value::Error(e) => Err(e),
        v => Ok(v),
    }
}

/// Visit each value an aggregate sees: every non-empty cell of a reference,
/// every element of an array (`from_block = true`), or a single typed
/// value. Arguments left empty are skipped.
pub(crate) fn each_value(a: &Args, range: Range<usize>, f: &mut dyn FnMut(&Value, bool) -> R<()>) -> R<()> {
    for i in range {
        if !a.has(i) {
            continue;
        }
        match a.val(i) {
            Val::R(area) => {
                let b = a.ev.clip(&area)?;
                let mut failure = None;
                a.ev.ctx.for_each_cell(area.sheet.as_deref(), b, &mut |_, _, v| match f(v, true) {
                    Ok(()) => true,
                    Err(e) => {
                        failure = Some(e);
                        false
                    }
                })?;
                if let Some(e) = failure {
                    return Err(e);
                }
            }
            Val::A(arr) => {
                for v in arr.values() {
                    if !v.is_empty() {
                        f(v, true)?;
                    }
                }
            }
            Val::S(v) => f(&v, false)?,
            Val::L(_) => return Err(ErrorKind::Calc),
        }
    }
    Ok(())
}

/// The numbers an aggregate such as SUM uses.
pub(crate) fn numbers(a: &Args, range: Range<usize>) -> R<Vec<f64>> {
    let mut out = Vec::new();
    each_value(a, range, &mut |v, from_block| {
        match v {
            Value::Number(n) => out.push(*n),
            Value::Error(e) => return Err(*e),
            _ if from_block => {}
            other => out.push(to_number(other)?),
        }
        Ok(())
    })?;
    Ok(out)
}

/// The values the "A" variants (AVERAGEA, MAXA, …) use: text counts as 0
/// and logicals as 1 or 0, in references too.
pub(crate) fn numbers_a(a: &Args, range: Range<usize>) -> R<Vec<f64>> {
    let mut out = Vec::new();
    each_value(a, range, &mut |v, from_block| {
        match v {
            Value::Number(n) => out.push(*n),
            Value::Bool(b) => out.push(f64::from(u8::from(*b))),
            Value::Text(_) if from_block => out.push(0.0),
            Value::Error(e) => return Err(*e),
            other => out.push(to_number(other)?),
        }
        Ok(())
    })?;
    Ok(out)
}

/// The numbers of one array argument, in order, skipping non-numbers
/// (for paired statistics, positions matter: see [`paired`]).
pub(crate) fn array_numbers(arr: &Array) -> R<Vec<f64>> {
    let mut out = Vec::new();
    for v in arr.values() {
        match v {
            Value::Number(n) => out.push(*n),
            Value::Error(e) => return Err(*e),
            _ => {}
        }
    }
    Ok(out)
}

/// Pairs (x, y) where both are numbers, from two blocks of the same size.
pub(crate) fn paired(a: &Args, ix: usize, iy: usize) -> R<Vec<(f64, f64)>> {
    let x = a.array(ix)?;
    let y = a.array(iy)?;
    if x.len() != y.len() {
        return Err(ErrorKind::NA);
    }
    let mut out = Vec::new();
    for (vx, vy) in x.values().iter().zip(y.values()) {
        match (vx, vy) {
            (Value::Error(e), _) | (_, Value::Error(e)) => return Err(*e),
            (Value::Number(p), Value::Number(q)) => out.push((*p, *q)),
            _ => {}
        }
    }
    Ok(out)
}

/// Neumaier (compensated) summation: sums of many decimals stay exact,
/// e.g. ten times 0.1 is exactly 1.
#[derive(Default)]
pub(crate) struct Sum {
    total: f64,
    compensation: f64,
    pub count: usize,
}

impl Sum {
    pub fn add(&mut self, x: f64) {
        let t = self.total + x;
        if self.total.abs() >= x.abs() {
            self.compensation += (self.total - t) + x;
        } else {
            self.compensation += (x - t) + self.total;
        }
        self.total = t;
        self.count += 1;
    }

    pub fn value(&self) -> f64 {
        self.total + self.compensation
    }

    pub fn of(xs: &[f64]) -> f64 {
        let mut s = Sum::default();
        xs.iter().for_each(|&x| s.add(x));
        s.value()
    }
}

/// Compensated sum of a list (for code outside this module).
pub(crate) fn sum_of(xs: &[f64]) -> f64 {
    Sum::of(xs)
}

/// Result of a whole-array computation.
pub(crate) fn arr(rows: usize, cols: usize, data: Vec<Value>) -> Val {
    Val::from_array(Array::new(rows, cols, data))
}

/// A column of values as an array result.
pub(crate) fn column(values: Vec<Value>) -> Val {
    let n = values.len();
    if n == 0 {
        return Val::err(ErrorKind::Calc);
    }
    arr(n, 1, values)
}

/// Unwrap a result into a value.
pub(crate) fn done(r: R<Value>) -> Val {
    Val::S(r.unwrap_or_else(Value::Error))
}

/// Unwrap a result that is already a `Val`.
pub(crate) fn done_val(r: R<Val>) -> Val {
    r.unwrap_or_else(Val::err)
}

#[cfg(test)]
pub(crate) mod testing {
    pub use crate::formula::eval::test_grid::Grid;
    pub use crate::formula::value::{ErrorKind, Value};

    pub fn n(x: f64) -> Value {
        Value::Number(x)
    }
    pub fn t(s: &str) -> Value {
        Value::Text(s.to_string())
    }
    pub fn b(x: bool) -> Value {
        Value::Bool(x)
    }
    pub fn err(e: ErrorKind) -> Value {
        Value::Error(e)
    }

    /// Compare to a value published with about 6 significant digits.
    #[track_caller]
    pub fn close6(v: Value, expected: f64) {
        match v {
            Value::Number(x) => {
                let tol = 1e-6 * expected.abs().max(1e-3);
                assert!((x - expected).abs() <= tol, "got {}, expected {}", x, expected);
            }
            other => panic!("expected {}, got {:?}", expected, other),
        }
    }

    /// Compare numbers to 9 significant digits (statistics and finance).
    #[track_caller]
    pub fn close(v: Value, expected: f64) {
        match v {
            Value::Number(x) => {
                let tol = 1e-9 * expected.abs().max(1.0);
                assert!((x - expected).abs() <= tol, "got {}, expected {}", x, expected);
            }
            other => panic!("expected {}, got {:?}", expected, other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;

    use super::*;

    #[test]
    fn every_listed_name_is_dispatched() {
        let g = Grid::default();
        let mut seen = std::collections::HashSet::new();
        for name in all_names() {
            assert!(seen.insert(name), "{} is listed twice", name);
            // With no arguments a function gives its arity error or a
            // value, never #NAME? (which would mean it is not wired up).
            let v = g.eval(&format!("{}()", name));
            assert_ne!(v, err(ErrorKind::Name), "{} is listed but not dispatched", name);
            assert!(is_builtin(name));
        }
        assert!(all_names().count() > 380, "catalogue has {} functions", all_names().count());
        assert!(!is_builtin("MYFUNC"));
    }

    #[test]
    fn broadcasting() {
        let g = Grid::default();
        assert_eq!(g.eval_rows("{1,2,3}*2"), vec![vec![n(2.0), n(4.0), n(6.0)]]);
        assert_eq!(g.eval_rows("{1;2}+{10,20}"), vec![vec![n(11.0), n(21.0)], vec![n(12.0), n(22.0)]]);
        assert_eq!(g.eval_rows("{1,2,3}+{1,2}"), vec![vec![n(2.0), n(4.0), err(ErrorKind::NA)]]);
        assert_eq!(g.eval_rows("LEN({\"a\",\"bcd\"})"), vec![vec![n(1.0), n(3.0)]]);
        assert_eq!(g.eval_rows("-{1;-2}"), vec![vec![n(-1.0)], vec![n(2.0)]]);
    }
}
