//! Logical functions, LET and LAMBDA, and the LAMBDA helpers (MAP, REDUCE…).

use std::sync::Arc;

use crate::formula::ast::Expr;
use crate::formula::eval::{bind, compare, lookup, to_bool, Lambda, Val};
use crate::formula::functions::{arr, done, done_val, each_value, lift, Args, R};
use crate::formula::value::{Array, ErrorKind, Value};
use crate::model::address::parse_a1;

pub(super) const NAMES: &[&str] = &[
    "IF", "IFS", "IFERROR", "IFNA", "AND", "OR", "XOR", "NOT", "TRUE", "FALSE", "SWITCH", "CHOOSE", "LET", "LAMBDA",
    "ISOMITTED", "MAP", "REDUCE", "SCAN", "BYROW", "BYCOL", "MAKEARRAY",
];

pub(super) fn call(name: &str, a: &Args) -> Option<Val> {
    Some(match name {
        "IF" => if_fn(a),
        "IFS" => ifs(a),
        "IFERROR" => if_error(a, |_| true),
        "IFNA" => if_error(a, |e| e == ErrorKind::NA),
        "AND" => done(logic(a, |acc, b| acc && b, true)),
        "OR" => done(logic(a, |acc, b| acc || b, false)),
        "XOR" => done(logic(a, |acc, b| acc ^ b, false)),
        "NOT" => lift(a, 1, 1, |s| Ok(Value::Bool(!to_bool(s.get(0))?))),
        "TRUE" => done(a.arity(0, 0).map(|_| Value::Bool(true))),
        "FALSE" => done(a.arity(0, 0).map(|_| Value::Bool(false))),
        "SWITCH" => switch(a),
        "CHOOSE" => choose(a),
        "LET" => done_val(let_fn(a)),
        "LAMBDA" => done_val(lambda(a)),
        "ISOMITTED" => done(is_omitted(a)),
        "MAP" => done_val(map(a)),
        "REDUCE" => done_val(reduce(a, false)),
        "SCAN" => done_val(reduce(a, true)),
        "BYROW" => done_val(by_line(a, true)),
        "BYCOL" => done_val(by_line(a, false)),
        "MAKEARRAY" => done_val(make_array(a)),
        _ => return None,
    })
}

/// Is a value one value (not a block of several)?
fn is_single(v: &Val) -> bool {
    match v {
        Val::S(_) | Val::L(_) => true,
        Val::R(area) => area.bounds.area() == 1,
        Val::A(arr) => arr.len() == 1,
    }
}

fn if_fn(a: &Args) -> Val {
    if let Err(e) = a.arity(1, 3) {
        return Val::err(e);
    }
    let cond = a.val(0);
    let branch = |i: usize, truth: bool| -> Val {
        match a.exprs.get(i) {
            None => Val::S(Value::Bool(truth)),
            Some(Expr::Missing) => Val::S(Value::Number(0.0)),
            Some(_) => a.val(i),
        }
    };
    if is_single(&cond) {
        return match to_bool(&a.ev.value(&cond)) {
            Ok(true) => branch(1, true),
            Ok(false) => branch(2, false),
            Err(e) => Val::err(e),
        };
    }
    // An array of conditions: pick element by element.
    let (yes, no) = (branch(1, true), branch(2, false));
    a.ev.broadcast(&[cond, yes, no], &|v| match to_bool(&v[0]) {
        Ok(true) => v[1].clone(),
        Ok(false) => v[2].clone(),
        Err(e) => Value::Error(e),
    })
}

fn ifs(a: &Args) -> Val {
    if a.len() < 2 || !a.len().is_multiple_of(2) {
        return Val::err(ErrorKind::Value);
    }
    let mut conds = Vec::new();
    for k in (0..a.len()).step_by(2) {
        let c = a.val(k);
        if is_single(&c) && conds.is_empty() {
            match to_bool(&a.ev.value(&c)) {
                Ok(true) => return a.val(k + 1),
                Ok(false) => continue,
                Err(e) => return Val::err(e),
            }
        }
        conds.push((c, a.val(k + 1)));
    }
    if conds.is_empty() {
        return Val::err(ErrorKind::NA);
    }
    // Some condition is an array: choose per element.
    let vals: Vec<Val> = conds.into_iter().flat_map(|(c, v)| [c, v]).collect();
    a.ev.broadcast(&vals, &|v| {
        for pair in v.chunks(2) {
            match to_bool(&pair[0]) {
                Ok(true) => return pair[1].clone(),
                Ok(false) => {}
                Err(e) => return Value::Error(e),
            }
        }
        Value::Error(ErrorKind::NA)
    })
}

fn if_error(a: &Args, catches: fn(ErrorKind) -> bool) -> Val {
    if let Err(e) = a.arity(2, 2) {
        return Val::err(e);
    }
    let v = a.val(0);
    if is_single(&v) {
        return match a.ev.value(&v) {
            Value::Error(e) if catches(e) => match a.val(1) {
                Val::S(Value::Empty) => Val::S(Value::Number(0.0)),
                other => other,
            },
            // A blank cell gives 0, as in Excel.
            Value::Empty => Val::S(Value::Number(0.0)),
            other => Val::S(other),
        };
    }
    let fallback = a.val(1);
    a.ev.broadcast(&[v, fallback], &|v| match &v[0] {
        Value::Error(e) if catches(*e) => v[1].clone(),
        other => other.clone(),
    })
}

/// AND/OR/XOR: logicals and numbers count; text in references is skipped.
fn logic(a: &Args, combine: fn(bool, bool) -> bool, start: bool) -> R<Value> {
    a.arity(1, 255)?;
    let mut seen = false;
    let mut acc = start;
    each_value(a, 0..a.len(), &mut |v, from_block| {
        let b = match v {
            Value::Text(_) if from_block => return Ok(()),
            other => to_bool(other)?,
        };
        seen = true;
        acc = combine(acc, b);
        Ok(())
    })?;
    if !seen {
        return Err(ErrorKind::Value);
    }
    Ok(Value::Bool(acc))
}

fn switch(a: &Args) -> Val {
    if a.len() < 3 {
        return Val::err(ErrorKind::Value);
    }
    let subject = a.value(0);
    if let Value::Error(e) = subject {
        return Val::err(e);
    }
    let pairs = (a.len() - 1) / 2;
    for k in 0..pairs {
        let candidate = a.value(1 + 2 * k);
        if matches!(compare(&subject, &candidate), Ok(std::cmp::Ordering::Equal))
            && std::mem::discriminant(&subject) == std::mem::discriminant(&candidate)
        {
            return a.val(2 + 2 * k);
        }
    }
    if a.len().is_multiple_of(2) { a.val(a.len() - 1) } else { Val::err(ErrorKind::NA) }
}

fn choose(a: &Args) -> Val {
    if a.len() < 2 {
        return Val::err(ErrorKind::Value);
    }
    let index = a.val(0);
    let pick = |v: &Value| -> R<usize> {
        let i = crate::formula::eval::to_number(v)?.trunc();
        if i < 1.0 || i >= a.len() as f64 {
            return Err(ErrorKind::Value);
        }
        Ok(i as usize)
    };
    if is_single(&index) {
        return match pick(&a.ev.value(&index)) {
            Ok(i) => a.val(i),
            Err(e) => Val::err(e),
        };
    }
    let choices: Vec<Val> = (1..a.len()).map(|i| a.val(i)).collect();
    let mut vals = vec![index];
    vals.extend(choices);
    a.ev.broadcast(&vals, &|v| match pick(&v[0]) {
        Ok(i) => v[i].clone(),
        Err(e) => Value::Error(e),
    })
}

/// A LET or LAMBDA parameter: a plain name, not a cell address.
fn param_name(e: Option<&Expr>) -> R<String> {
    match e {
        // Cell addresses are read as references, so a name here is never one.
        Some(Expr::Name(n)) if parse_a1(n).is_none() => Ok(n.to_ascii_uppercase()),
        _ => Err(ErrorKind::Value),
    }
}

fn let_fn(a: &Args) -> R<Val> {
    if a.len() < 3 || a.len().is_multiple_of(2) {
        return Err(ErrorKind::Value);
    }
    let mut env = a.env.clone();
    for k in (0..a.len() - 1).step_by(2) {
        let name = param_name(a.exprs.get(k))?;
        let value = a.ev.eval(&a.exprs[k + 1], &env);
        env = bind(&env, &name, value, false);
    }
    Ok(a.ev.eval(&a.exprs[a.len() - 1], &env))
}

fn lambda(a: &Args) -> R<Val> {
    if a.is_empty_call() {
        return Err(ErrorKind::Value);
    }
    let n = a.len() - 1;
    let mut params = Vec::with_capacity(n);
    for i in 0..n {
        let p = param_name(a.exprs.get(i))?;
        if params.contains(&p) {
            return Err(ErrorKind::Value);
        }
        params.push(p);
    }
    Ok(Val::L(Arc::new(Lambda { params, body: a.exprs[n].clone(), env: a.env.clone(), shift: a.ev.shift() })))
}

impl Args<'_> {
    fn is_empty_call(&self) -> bool {
        self.exprs.is_empty()
    }
}

fn is_omitted(a: &Args) -> R<Value> {
    a.arity(1, 1)?;
    match &a.exprs[0] {
        Expr::Name(n) => Ok(Value::Bool(lookup(a.env, n).is_some_and(|b| b.omitted))),
        _ => Ok(Value::Bool(false)),
    }
}

/// A LAMBDA's result where one value is needed (MAP, MAKEARRAY…).
fn one(ev: &crate::formula::eval::Ev, v: Val) -> Value {
    match &v {
        Val::A(arr) if arr.len() > 1 => Value::Error(ErrorKind::Calc),
        Val::R(area) if area.bounds.area() > 1 => Value::Error(ErrorKind::Calc),
        _ => {
            let x = ev.value(&v);
            if x.is_empty() { Value::Number(0.0) } else { x }
        }
    }
}

fn map(a: &Args) -> R<Val> {
    if a.len() < 2 {
        return Err(ErrorKind::Value);
    }
    let f = a.lambda(a.len() - 1)?;
    let arrays: Vec<Arc<Array>> = (0..a.len() - 1).map(|i| a.array(i)).collect::<R<_>>()?;
    if f.params.len() != arrays.len() {
        return Err(ErrorKind::Value);
    }
    let rows = arrays.iter().map(|x| x.rows()).max().unwrap_or(1);
    let cols = arrays.iter().map(|x| x.cols()).max().unwrap_or(1);
    let mut out = Vec::with_capacity(rows * cols);
    for r in 0..rows {
        for c in 0..cols {
            let mut args = Vec::with_capacity(arrays.len());
            for x in &arrays {
                let rr = if x.rows() == 1 { 0 } else { r };
                let cc = if x.cols() == 1 { 0 } else { c };
                args.push(Val::S(x.try_get(rr, cc).cloned().unwrap_or(Value::Error(ErrorKind::NA))));
            }
            out.push(one(a.ev, a.ev.call(&f, args)));
        }
    }
    Ok(arr(rows, cols, out))
}

fn reduce(a: &Args, keep_steps: bool) -> R<Val> {
    a.arity(2, 3)?;
    let (init, data, f) = if a.len() == 3 { (a.val(0), a.array(1)?, a.lambda(2)?) } else { (Val::S(Value::Empty), a.array(0)?, a.lambda(1)?) };
    if f.params.len() != 2 {
        return Err(ErrorKind::Value);
    }
    let mut acc = init;
    let mut steps = Vec::new();
    for v in data.values() {
        acc = a.ev.call(&f, vec![acc, Val::S(v.clone())]);
        if keep_steps {
            steps.push(one(a.ev, acc.clone()));
        }
    }
    if keep_steps {
        return Ok(arr(data.rows(), data.cols(), steps));
    }
    Ok(acc)
}

fn by_line(a: &Args, rows: bool) -> R<Val> {
    a.arity(2, 2)?;
    let data = a.array(0)?;
    let f = a.lambda(1)?;
    if f.params.len() != 1 {
        return Err(ErrorKind::Value);
    }
    let n = if rows { data.rows() } else { data.cols() };
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let line = if rows { data.slice(i, 0, 1, data.cols())? } else { data.slice(0, i, data.rows(), 1)? };
        out.push(one(a.ev, a.ev.call(&f, vec![Val::A(Arc::new(line))])));
    }
    Ok(if rows { arr(n, 1, out) } else { arr(1, n, out) })
}

fn make_array(a: &Args) -> R<Val> {
    a.arity(3, 3)?;
    let rows = a.num(0)?.trunc();
    let cols = a.num(1)?.trunc();
    if rows < 1.0 || cols < 1.0 {
        return Err(ErrorKind::Value);
    }
    if rows * cols > crate::formula::value::MAX_ARRAY_CELLS as f64 {
        return Err(ErrorKind::Num);
    }
    let f = a.lambda(2)?;
    if f.params.len() != 2 {
        return Err(ErrorKind::Value);
    }
    let (rows, cols) = (rows as usize, cols as usize);
    let mut out = Vec::with_capacity(rows * cols);
    for r in 1..=rows {
        for c in 1..=cols {
            out.push(one(a.ev, a.ev.call(&f, vec![Val::num(r as f64), Val::num(c as f64)])));
        }
    }
    Ok(arr(rows, cols, out))
}

#[cfg(test)]
mod tests {
    use crate::formula::functions::testing::*;

    #[test]
    fn if_is_lazy_and_lifts() {
        let g = Grid::with(&[("A1", n(0.0)), ("A2", n(5.0))]);
        assert_eq!(g.eval("IF(A1=0, \"zero\", 1/A1)"), t("zero"));
        assert_eq!(g.eval("IF(A1<>0, 1/A1, 0)"), n(0.0));
        assert_eq!(g.eval("IF(FALSE, 1)"), b(false));
        assert_eq!(g.eval("IF(TRUE,,1)"), n(0.0));
        assert_eq!(g.eval("IF(\"maybe\", 1, 2)"), err(ErrorKind::Value));
        assert_eq!(g.eval_rows("IF(A1:A2>1, \"big\", \"small\")"), vec![vec![t("small")], vec![t("big")]]);
    }

    #[test]
    fn errors_and_choices() {
        let g = Grid::with(&[("A1", n(0.0))]);
        assert_eq!(g.eval("IFERROR(1/A1, \"n/a\")"), t("n/a"));
        assert_eq!(g.eval("IFERROR(B5, 1)"), n(0.0));
        assert_eq!(g.eval("IFNA(1/A1, 1)"), err(ErrorKind::Div0));
        assert_eq!(g.eval("IFNA(#N/A, 1)"), n(1.0));
        assert_eq!(g.eval_rows("IFERROR(1/{1,0}, -1)"), vec![vec![n(1.0), n(-1.0)]]);
        assert_eq!(g.eval("IFS(A1>1, \"a\", A1=0, \"b\")"), t("b"));
        assert_eq!(g.eval("IFS(A1>1, \"a\")"), err(ErrorKind::NA));
        assert_eq!(g.eval("SWITCH(2, 1, \"one\", 2, \"two\", \"other\")"), t("two"));
        assert_eq!(g.eval("SWITCH(9, 1, \"one\", \"other\")"), t("other"));
        assert_eq!(g.eval("SWITCH(9, 1, \"one\")"), err(ErrorKind::NA));
        assert_eq!(g.eval("CHOOSE(2, \"a\", \"b\", 1/0)"), t("b"));
        assert_eq!(g.eval("CHOOSE(4, \"a\", \"b\")"), err(ErrorKind::Value));
        assert_eq!(g.eval("XOR(TRUE, TRUE, TRUE)"), b(true));
        assert_eq!(g.eval("AND(1, \"x\")"), err(ErrorKind::Value));
    }

    #[test]
    fn let_and_lambda() {
        let g = Grid::with(&[("A1", n(4.0))]);
        assert_eq!(g.eval("LET(x, A1*2, y, x+1, x*y)"), n(72.0));
        assert_eq!(g.eval("LET(x, 1, LET(x, 2, x)+x)"), n(3.0));
        assert_eq!(g.eval("LAMBDA(x, y, x^y)(2, 10)"), n(1024.0));
        assert_eq!(g.eval("LET(sq, LAMBDA(v, v*v), sq(3)+sq(A1))"), n(25.0));
        // Closures keep the variables they were made with.
        assert_eq!(g.eval("LET(k, 10, f, LAMBDA(v, v+k), k, 99, f(1))"), n(11.0));
        assert_eq!(g.eval("LAMBDA(x, x)"), err(ErrorKind::Calc));
        assert_eq!(g.eval("LAMBDA(x, IF(ISOMITTED(x), \"none\", x))()"), t("none"));
        assert_eq!(g.eval("LAMBDA(x, x)(1, 2)"), err(ErrorKind::Value));
        assert_eq!(g.eval("LET(A1, 1, 2)"), err(ErrorKind::Value), "a cell address is not a name");
        assert_eq!(g.eval("LAMBDA(x, x, 1)"), err(ErrorKind::Value), "duplicate parameter");
    }

    #[test]
    fn lambda_helpers() {
        let g = Grid::with(&[("A1", n(1.0)), ("A2", n(2.0)), ("B1", n(3.0)), ("B2", n(4.0))]);
        assert_eq!(g.eval_rows("MAP(A1:B2, LAMBDA(v, v*10))"), vec![vec![n(10.0), n(30.0)], vec![n(20.0), n(40.0)]]);
        assert_eq!(g.eval_rows("MAP(A1:A2, B1:B2, LAMBDA(x, y, x+y))"), vec![vec![n(4.0)], vec![n(6.0)]]);
        assert_eq!(g.eval("REDUCE(0, A1:B2, LAMBDA(acc, v, acc+v))"), n(10.0));
        assert_eq!(g.eval_rows("SCAN(0, {1,2,3}, LAMBDA(acc, v, acc+v))"), vec![vec![n(1.0), n(3.0), n(6.0)]]);
        assert_eq!(g.eval_rows("BYROW(A1:B2, LAMBDA(r, SUM(r)))"), vec![vec![n(4.0)], vec![n(6.0)]]);
        assert_eq!(g.eval_rows("BYCOL(A1:B2, LAMBDA(c, MAX(c)))"), vec![vec![n(2.0), n(4.0)]]);
        assert_eq!(g.eval_rows("MAKEARRAY(2, 2, LAMBDA(r, c, r*c))"), vec![vec![n(1.0), n(2.0)], vec![n(2.0), n(4.0)]]);
        assert_eq!(g.eval("MAKEARRAY(0, 2, LAMBDA(r, c, 1))"), err(ErrorKind::Value));
        assert_eq!(g.eval("BYROW(A1:B2, LAMBDA(r, r))"), err(ErrorKind::Calc));
    }

    #[test]
    fn deep_recursion_is_stopped() {
        let g = Grid::default();
        // A LAMBDA cannot name itself inside LET, but nesting still has a limit.
        let mut src = "1".to_string();
        for _ in 0..150 {
            src = format!("LAMBDA(x, x+{})(1)", src);
        }
        assert_eq!(g.eval(&src), err(ErrorKind::Num));
    }

    #[test]
    fn and_or_not() {
        let g = Grid::with(&[("A1", b(true)), ("A2", t("text")), ("A3", n(0.0))]);
        assert_eq!(g.eval("AND(A1:A2)"), b(true));
        assert_eq!(g.eval("AND(A1:A3)"), b(false));
        assert_eq!(g.eval("OR(A3, 1>0)"), b(true));
        assert_eq!(g.eval("AND(A2)"), err(ErrorKind::Value));
        assert_eq!(g.eval("NOT(A3)"), b(true));
        assert_eq!(g.eval("XOR(TRUE, TRUE, TRUE)"), b(true));
        assert_eq!(g.eval("IF(\"maybe\", 1, 2)"), err(ErrorKind::Value));
        assert_eq!(g.eval("IFERROR(1)"), err(ErrorKind::Value));
    }
}
