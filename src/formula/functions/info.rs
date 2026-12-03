//! Information functions: IS* tests, TYPE, N, NA, ERROR.TYPE, SHEET,
//! SHEETS, CELL and INFO.

use crate::formula::eval::{to_number, Val};
use crate::formula::functions::{done, lift, num, Args, R};
use crate::formula::value::{ErrorKind, Value};
use crate::model::address::cell_name;

pub(super) const NAMES: &[&str] = &[
    "ISBLANK", "ISERROR", "ISERR", "ISNA", "ISNUMBER", "ISTEXT", "ISNONTEXT", "ISLOGICAL", "ISEVEN", "ISODD", "ISREF",
    "ISFORMULA", "ERROR.TYPE", "NA", "TYPE", "N", "SHEET", "SHEETS", "CELL", "INFO",
];

pub(super) fn call(name: &str, a: &Args) -> Option<Val> {
    let test = |f: fn(&Value) -> bool| lift(a, 1, 1, move |s| Ok(Value::Bool(f(s.get(0)))));
    Some(match name {
        "ISBLANK" => test(|v| v.is_empty()),
        "ISERROR" => test(|v| matches!(v, Value::Error(_))),
        "ISERR" => test(|v| matches!(v, Value::Error(e) if *e != ErrorKind::NA)),
        "ISNA" => test(|v| matches!(v, Value::Error(ErrorKind::NA))),
        "ISNUMBER" => test(|v| matches!(v, Value::Number(_))),
        "ISTEXT" => test(|v| matches!(v, Value::Text(_))),
        "ISNONTEXT" => test(|v| !matches!(v, Value::Text(_))),
        "ISLOGICAL" => test(|v| matches!(v, Value::Bool(_))),
        "ISEVEN" => lift(a, 1, 1, |s| parity(s.get(0)).map(|odd| Value::Bool(!odd))),
        "ISODD" => lift(a, 1, 1, |s| parity(s.get(0)).map(Value::Bool)),
        "ISREF" => done(a.arity(1, 1).map(|_| Value::Bool(matches!(a.val(0), Val::R(_))))),
        "ISFORMULA" => done(isformula(a)),
        "ERROR.TYPE" => lift(a, 1, 1, |s| match s.get(0) {
            Value::Error(e) => num(f64::from(e.type_number())),
            _ => Err(ErrorKind::NA),
        }),
        "NA" => done(a.arity(0, 0).and(Err(ErrorKind::NA))),
        "TYPE" => done(type_fn(a)),
        "N" => lift(a, 1, 1, |s| match s.get(0) {
            Value::Number(n) => num(*n),
            Value::Bool(b) => num(f64::from(u8::from(*b))),
            Value::Error(e) => Err(*e),
            _ => num(0.0),
        }),
        "SHEET" => done(sheet(a)),
        "SHEETS" => done(sheets(a)),
        "CELL" => done(cell(a)),
        "INFO" => lift(a, 1, 1, |s| info(&s.text(0)?)),
        _ => return None,
    })
}

fn parity(v: &Value) -> R<bool> {
    match v {
        Value::Bool(_) => Err(ErrorKind::Value),
        v => Ok(to_number(v)?.trunc().rem_euclid(2.0) == 1.0),
    }
}

fn isformula(a: &Args) -> R<Value> {
    a.arity(1, 1)?;
    let area = a.area(0)?;
    Ok(Value::Bool(a.ev.ctx.formula_text(area.sheet.as_deref(), area.bounds.c0, area.bounds.r0).is_some()))
}

fn type_fn(a: &Args) -> R<Value> {
    a.arity(1, 1)?;
    let v = a.val(0);
    let code = match &v {
        Val::L(_) => 128.0,
        Val::A(x) if x.len() > 1 => 64.0,
        Val::R(area) if area.bounds.area() > 1 => 64.0,
        other => match a.ev.value(other) {
            Value::Number(_) | Value::Empty => 1.0,
            Value::Text(_) => 2.0,
            Value::Bool(_) => 4.0,
            Value::Error(_) => 16.0,
        },
    };
    num(code)
}

fn sheet(a: &Args) -> R<Value> {
    a.arity(0, 1)?;
    let ctx = a.ev.ctx;
    let n = if !a.has(0) {
        ctx.sheet_number(None)
    } else {
        match a.val(0) {
            Val::R(area) => ctx.sheet_number(area.sheet.as_deref()),
            Val::S(Value::Text(t)) => ctx.sheet_number(Some(&t)),
            Val::S(Value::Error(e)) => return Err(e),
            _ => return Err(ErrorKind::Value),
        }
    };
    n.map(|n| Value::Number(n as f64)).ok_or(ErrorKind::NA)
}

fn sheets(a: &Args) -> R<Value> {
    a.arity(0, 1)?;
    if !a.has(0) {
        return num(a.ev.ctx.sheet_count() as f64);
    }
    a.area(0)?;
    num(1.0)
}

fn cell(a: &Args) -> R<Value> {
    a.arity(1, 2)?;
    let what = a.text(0)?.to_ascii_lowercase();
    let (sheet, col, row) = if a.has(1) {
        let area = a.area(1)?;
        (area.sheet, area.bounds.c0, area.bounds.r0)
    } else {
        let (c, r) = a.ev.ctx.origin();
        (None, c, r)
    };
    let value = a.ev.ctx.cell(sheet.as_deref(), col, row);
    Ok(match what.as_str() {
        "address" => {
            let name = cell_name(col, row);
            let digits = name.find(|c: char| c.is_ascii_digit()).unwrap_or(name.len());
            Value::Text(format!("${}${}", &name[..digits], &name[digits..]))
        }
        "col" => Value::Number(f64::from(col) + 1.0),
        "row" => Value::Number(f64::from(row) + 1.0),
        "contents" => value,
        "type" => Value::Text(
            match value {
                Value::Empty => "b",
                Value::Text(_) => "l",
                _ => "v",
            }
            .to_string(),
        ),
        "format" => Value::Text("G".into()),
        "prefix" => Value::Text(String::new()),
        "protect" => Value::Number(1.0),
        "parentheses" => Value::Number(0.0),
        "color" => Value::Number(0.0),
        "width" => Value::Number(10.0),
        "filename" => Value::Text(sheet.unwrap_or_default()),
        _ => return Err(ErrorKind::Value),
    })
}

fn info(what: &str) -> R<Value> {
    Ok(match what.to_ascii_lowercase().as_str() {
        "system" => Value::Text(if cfg!(target_os = "macos") { "mac" } else { "pcdos" }.into()),
        "osversion" => Value::Text(std::env::consts::OS.into()),
        "release" => Value::Text(env!("CARGO_PKG_VERSION").into()),
        "recalc" => Value::Text("Automatic".into()),
        "numfile" => Value::Number(1.0),
        "origin" => Value::Text("$A:$A$1".into()),
        "directory" => Value::Text(String::new()),
        _ => return Err(ErrorKind::Value),
    })
}

#[cfg(test)]
mod tests {
    use crate::formula::functions::testing::*;

    #[test]
    fn tests_and_types() {
        let g = Grid::with(&[("A1", n(1.0)), ("A2", t("x")), ("A3", err(ErrorKind::NA)), ("A4", err(ErrorKind::Div0))]);
        assert_eq!(g.eval("ISBLANK(B1)"), b(true));
        assert_eq!(g.eval("ISBLANK(A1)"), b(false));
        assert_eq!(g.eval("ISNUMBER(A1)"), b(true));
        assert_eq!(g.eval("ISTEXT(A2)"), b(true));
        assert_eq!(g.eval("ISNONTEXT(B1)"), b(true));
        assert_eq!(g.eval("ISNA(A3)"), b(true));
        assert_eq!(g.eval("ISERR(A3)"), b(false));
        assert_eq!(g.eval("ISERR(A4)"), b(true));
        assert_eq!(g.eval("ISERROR(A4)"), b(true));
        assert_eq!(g.eval("ISLOGICAL(TRUE)"), b(true));
        assert_eq!(g.eval("ISEVEN(-2.5)"), b(true));
        assert_eq!(g.eval("ISODD(3)"), b(true));
        assert_eq!(g.eval("ISODD(TRUE)"), err(ErrorKind::Value));
        assert_eq!(g.eval("ISREF(A1)"), b(true));
        assert_eq!(g.eval("ISREF(1)"), b(false));
        assert_eq!(g.eval_rows("ISNUMBER(A1:A2)"), vec![vec![b(true)], vec![b(false)]]);
        assert_eq!(g.eval("ERROR.TYPE(A4)"), n(2.0));
        assert_eq!(g.eval("ERROR.TYPE(1)"), err(ErrorKind::NA));
        assert_eq!(g.eval("NA()"), err(ErrorKind::NA));
        assert_eq!(g.eval("TYPE(A2)"), n(2.0));
        assert_eq!(g.eval("TYPE({1,2})"), n(64.0));
        assert_eq!(g.eval("TYPE(A4)"), n(16.0));
        assert_eq!(g.eval("N(TRUE)"), n(1.0));
        assert_eq!(g.eval("N(\"7\")"), n(0.0));
        assert_eq!(g.eval("SHEET()"), n(1.0));
        assert_eq!(g.eval("SHEETS()"), n(1.0));
        assert_eq!(g.eval("CELL(\"address\", B7)"), t("$B$7"));
        assert_eq!(g.eval("CELL(\"type\", A2)"), t("l"));
        assert_eq!(g.eval("CELL(\"contents\", A1)"), n(1.0));
        assert_eq!(g.eval("INFO(\"recalc\")"), t("Automatic"));
    }
}
