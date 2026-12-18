//! Lookup and reference functions, and the dynamic-array shapers
//! (FILTER, SORT, UNIQUE, TAKE, VSTACK, …).

use std::cmp::Ordering;
use std::sync::Arc;

use crate::formula::ast::{Bounds, Expr};
use crate::formula::eval::{compare_text, numbers_equal, to_bool, to_number, Area, Val};
use crate::formula::functions::criteria::{has_wildcards, wildcard_match};
use crate::formula::functions::{arr, done, done_val, Args, R};
use crate::formula::parser::parse_formula;
use crate::formula::value::{Array, ErrorKind, Value, MAX_ARRAY_CELLS};
use crate::model::address::{col_label, MAX_COL, MAX_ROW};

pub(super) const NAMES: &[&str] = &[
    "VLOOKUP", "HLOOKUP", "LOOKUP", "MATCH", "XLOOKUP", "XMATCH", "INDEX", "OFFSET", "INDIRECT", "ROW", "ROWS",
    "COLUMN", "COLUMNS", "ADDRESS", "TRANSPOSE", "FILTER", "SORT", "SORTBY", "UNIQUE", "TAKE", "DROP", "CHOOSEROWS",
    "CHOOSECOLS", "VSTACK", "HSTACK", "TOCOL", "TOROW", "WRAPROWS", "WRAPCOLS", "EXPAND", "HYPERLINK", "FORMULATEXT",
    "AREAS",
];

pub(super) fn call(name: &str, a: &Args) -> Option<Val> {
    Some(match name {
        "VLOOKUP" => done_val(vhlookup(a, true)),
        "HLOOKUP" => done_val(vhlookup(a, false)),
        "LOOKUP" => done_val(lookup(a)),
        "MATCH" => done_val(match_fn(a)),
        "XLOOKUP" => done_val(xlookup(a)),
        "XMATCH" => done_val(xmatch(a)),
        "INDEX" => done_val(index(a)),
        "OFFSET" => done_val(offset(a)),
        "INDIRECT" => done_val(indirect(a)),
        "ROW" => done_val(row_col(a, true)),
        "COLUMN" => done_val(row_col(a, false)),
        "ROWS" => done(dims(a, true)),
        "COLUMNS" => done(dims(a, false)),
        "ADDRESS" => done(address(a)),
        "TRANSPOSE" => done_val(a.arity(1, 1).and_then(|_| Ok(Val::array(a.array(0)?.transpose())))),
        "FILTER" => done_val(filter(a)),
        "SORT" => done_val(sort(a)),
        "SORTBY" => done_val(sortby(a)),
        "UNIQUE" => done_val(unique(a)),
        "TAKE" => done_val(take_drop(a, true)),
        "DROP" => done_val(take_drop(a, false)),
        "CHOOSEROWS" => done_val(choose(a, true)),
        "CHOOSECOLS" => done_val(choose(a, false)),
        "VSTACK" => done_val(stack(a, true)),
        "HSTACK" => done_val(stack(a, false)),
        "TOCOL" => done_val(to_line(a, true)),
        "TOROW" => done_val(to_line(a, false)),
        "WRAPROWS" => done_val(wrap(a, true)),
        "WRAPCOLS" => done_val(wrap(a, false)),
        "EXPAND" => done_val(expand(a)),
        "HYPERLINK" => done_val(a.arity(1, 2).map(|_| if a.has(1) { a.val(1) } else { a.val(0) })),
        "FORMULATEXT" => done(formulatext(a)),
        "AREAS" => done(a.arity(1, 1).and_then(|_| a.area(0).map(|_| Value::Number(1.0)))),
        _ => return None,
    })
}

// ------------------------------------------------------------- matching

/// Order of value types in lookups and sorting: numbers, text, logicals,
/// errors, then blanks.
fn type_rank(v: &Value) -> u8 {
    match v {
        Value::Number(_) => 0,
        Value::Text(_) => 1,
        Value::Bool(_) => 2,
        Value::Error(_) => 3,
        Value::Empty => 4,
    }
}

/// Compare two values for sorting and approximate lookup.
pub(crate) fn order(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            if numbers_equal(*x, *y) {
                Ordering::Equal
            } else {
                x.total_cmp(y)
            }
        }
        (Value::Text(x), Value::Text(y)) => compare_text(x, y),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Error(x), Value::Error(y)) => x.type_number().cmp(&y.type_number()),
        _ => type_rank(a).cmp(&type_rank(b)),
    }
}

/// Lookup equality: text ignores case; an empty needle matches an empty cell.
fn same(needle: &Value, v: &Value, wildcards: bool) -> bool {
    match (needle, v) {
        (Value::Text(p), Value::Text(t)) if wildcards && has_wildcards(p) => wildcard_match(p, t),
        (Value::Empty, Value::Empty) => true,
        (Value::Empty, Value::Text(t)) | (Value::Text(t), Value::Empty) => t.is_empty(),
        _ => type_rank(needle) == type_rank(v) && order(needle, v) == Ordering::Equal,
    }
}

fn find_exact(needle: &Value, values: &[Value], wildcards: bool, reverse: bool) -> Option<usize> {
    if reverse {
        values.iter().rposition(|v| same(needle, v, wildcards))
    } else {
        values.iter().position(|v| same(needle, v, wildcards))
    }
}

/// Binary search for the last position whose value is ≤ the needle (for
/// ascending data), or ≥ (descending). Values of another type are skipped
/// over, as Excel does.
fn find_sorted(needle: &Value, values: &[Value], descending: bool) -> Option<usize> {
    let cmp = |v: &Value| {
        let o = order(v, needle);
        if descending { o.reverse() } else { o }
    };
    // First index where cmp(v) == Greater.
    let (mut lo, mut hi) = (0usize, values.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        if cmp(&values[mid]) == Ordering::Greater {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    (0..lo).rev().find(|&i| type_rank(&values[i]) == type_rank(needle))
}

/// Exact match or the next smaller (`-1`) / next larger (`1`) value,
/// scanning in order (data need not be sorted).
fn find_nearest(needle: &Value, values: &[Value], mode: i64, reverse: bool) -> Option<usize> {
    if let Some(i) = find_exact(needle, values, false, reverse) {
        return Some(i);
    }
    let mut best: Option<usize> = None;
    let idx: Box<dyn Iterator<Item = usize>> = if reverse { Box::new((0..values.len()).rev()) } else { Box::new(0..values.len()) };
    for i in idx {
        let v = &values[i];
        if type_rank(v) != type_rank(needle) {
            continue;
        }
        let o = order(v, needle);
        let fits = if mode < 0 { o == Ordering::Less } else { o == Ordering::Greater };
        if fits && best.is_none_or(|b| {
            let ob = order(v, &values[b]);
            if mode < 0 { ob == Ordering::Greater } else { ob == Ordering::Less }
        }) {
            best = Some(i);
        }
    }
    best
}

/// XMATCH / XLOOKUP search.
fn xfind(needle: &Value, values: &[Value], match_mode: i64, search_mode: i64) -> R<Option<usize>> {
    if !matches!(match_mode, -1..=2) || !matches!(search_mode, -2 | -1 | 1 | 2) {
        return Err(ErrorKind::Value);
    }
    let reverse = search_mode == -1;
    Ok(match (match_mode, search_mode) {
        (0, 2) | (0, -2) => find_sorted(needle, values, search_mode == -2).filter(|&i| same(needle, &values[i], false)),
        (-1, 2) => find_sorted(needle, values, false),
        (1, 2) => {
            let i = find_sorted(needle, values, false);
            match i {
                Some(i) if same(needle, &values[i], false) => Some(i),
                Some(i) => (i + 1 < values.len()).then_some(i + 1),
                None => (!values.is_empty()).then_some(0),
            }
        }
        (0, _) => find_exact(needle, values, false, reverse),
        (2, _) => find_exact(needle, values, true, reverse),
        (m, _) => find_nearest(needle, values, m, reverse),
    })
}

/// The values of a one-row or one-column array, and whether it is a row.
fn vector(x: &Array) -> R<(Vec<Value>, bool)> {
    if x.cols() == 1 {
        Ok((x.column(0), false))
    } else if x.rows() == 1 {
        Ok((x.row(0).to_vec(), true))
    } else {
        Err(ErrorKind::NA)
    }
}

/// Apply a lookup to each element when the lookup value is an array.
fn per_needle(a: &Args, needle: Val, f: &dyn Fn(&Value) -> R<Value>) -> Val {
    a.ev.map(&needle, &|v| match v {
        Value::Error(e) => Value::Error(*e),
        v => f(v).unwrap_or_else(Value::Error),
    })
}

// ------------------------------------------------------------- lookups

fn vhlookup(a: &Args, vertical: bool) -> R<Val> {
    a.arity(3, 4)?;
    // A table on the sheet is read one column (or row) of keys at a time,
    // plus the cell found: a lookup over a million rows stays cheap.
    enum Table {
        Cells(Option<String>, Bounds),
        Values(Arc<Array>),
    }
    let table = match a.val(1) {
        Val::R(area) => Table::Cells(area.sheet.clone(), a.ev.clip(&area)?),
        other => Table::Values(a.ev.array(&other)?),
    };
    let (keys, width) = match &table {
        Table::Values(t) => (if vertical { t.column(0) } else { t.row(0).to_vec() }, if vertical { t.cols() } else { t.rows() }),
        Table::Cells(sheet, b) => {
            let key_bounds = if vertical { Bounds { c1: b.c0, ..*b } } else { Bounds { r1: b.r0, ..*b } };
            let keys = a.ev.materialize(&Area { sheet: sheet.clone(), bounds: key_bounds, whole_columns: false })?;
            (if vertical { keys.column(0) } else { keys.row(0).to_vec() }, if vertical { b.width() as usize } else { b.height() as usize })
        }
    };
    let get = |i: usize, k: usize| -> Value {
        let (r, c) = if vertical { (i, k) } else { (k, i) };
        match &table {
            Table::Values(t) => t.get(r, c).clone(),
            Table::Cells(sheet, b) => a.ev.ctx.cell(sheet.as_deref(), b.c0 + c as u32, b.r0 + r as u32),
        }
    };
    let approx = a.bool_or(3, true)?;
    let needle = a.val(0);
    let idx = a.val(2);
    let find = |needle: &Value, k: f64| -> R<Value> {
        let k = k.trunc();
        if k < 1.0 {
            return Err(ErrorKind::Value);
        }
        let k = k as usize - 1;
        if k >= width {
            return Err(ErrorKind::Ref);
        }
        let hit = if approx { find_sorted(needle, &keys, false) } else { find_exact(needle, &keys, true, false) };
        let i = hit.ok_or(ErrorKind::NA)?;
        Ok(get(i, k))
    };
    Ok(a.ev.broadcast(&[needle, idx], &|xs| match (&xs[0], to_number(&xs[1])) {
        (Value::Error(e), _) => Value::Error(*e),
        (_, Err(e)) => Value::Error(e),
        (v, Ok(k)) => find(v, k).unwrap_or_else(Value::Error),
    }))
}

fn lookup(a: &Args) -> R<Val> {
    a.arity(2, 3)?;
    let x = a.array(1)?;
    let (keys, results): (Vec<Value>, Vec<Value>) = if a.has(2) {
        let (k, _) = vector(&x)?;
        let (r, _) = vector(&*a.array(2)?)?;
        (k, r)
    } else if x.cols() > x.rows() {
        (x.row(0).to_vec(), x.row(x.rows() - 1).to_vec())
    } else {
        (x.column(0), x.column(x.cols() - 1))
    };
    Ok(per_needle(a, a.val(0), &|needle| {
        let i = find_sorted(needle, &keys, false).ok_or(ErrorKind::NA)?;
        results.get(i).cloned().ok_or(ErrorKind::NA)
    }))
}

fn match_fn(a: &Args) -> R<Val> {
    a.arity(2, 3)?;
    let (values, _) = vector(&*a.array(1)?)?;
    let kind = a.num_or(2, 1.0)?;
    Ok(per_needle(a, a.val(0), &|needle| {
        let i = if kind == 0.0 {
            find_exact(needle, &values, true, false)
        } else {
            find_sorted(needle, &values, kind < 0.0)
        };
        i.map(|i| Value::Number((i + 1) as f64)).ok_or(ErrorKind::NA)
    }))
}

fn xmatch(a: &Args) -> R<Val> {
    a.arity(2, 4)?;
    let (values, _) = vector(&*a.array(1)?)?;
    let mm = a.num_or(2, 0.0)?.trunc() as i64;
    let sm = a.num_or(3, 1.0)?.trunc() as i64;
    Ok(per_needle(a, a.val(0), &|needle| {
        xfind(needle, &values, mm, sm)?.map(|i| Value::Number((i + 1) as f64)).ok_or(ErrorKind::NA)
    }))
}

/// Row `i` (or column) of a value, as a reference when it is one.
fn slice_of(a: &Args, v: &Val, i: usize, by_row: bool) -> R<Val> {
    match v {
        Val::R(area) => {
            let b = area.bounds;
            let bounds = if by_row {
                Bounds { r0: b.r0 + i as u32, r1: b.r0 + i as u32, ..b }
            } else {
                Bounds { c0: b.c0 + i as u32, c1: b.c0 + i as u32, ..b }
            };
            Ok(Val::R(Area { sheet: area.sheet.clone(), bounds, whole_columns: false }))
        }
        other => {
            let x = a.ev.array(other)?;
            Ok(Val::from_array(if by_row { x.slice(i, 0, 1, x.cols()) } else { x.slice(0, i, x.rows(), 1) }))
        }
    }
}

fn xlookup(a: &Args) -> R<Val> {
    a.arity(3, 6)?;
    let (keys, is_row) = vector(&*a.array(1)?).map_err(|_| ErrorKind::Value)?;
    let ret = a.val(2);
    let ret_arr = a.ev.array(&ret)?;
    let mm = a.num_or(4, 0.0)?.trunc() as i64;
    let sm = a.num_or(5, 1.0)?.trunc() as i64;
    let len = if is_row { ret_arr.cols() } else { ret_arr.rows() };
    if len != keys.len() {
        return Err(ErrorKind::Value);
    }
    let not_found = || if a.has(3) { Ok(a.val(3)) } else { Err(ErrorKind::NA) };
    let needle = a.val(0);
    let single = matches!(&needle, Val::S(_)) || a.ev.array(&needle).is_ok_and(|x| x.len() == 1);
    if single {
        let n = a.ev.value(&needle);
        if let Value::Error(e) = n {
            return Err(e);
        }
        return match xfind(&n, &keys, mm, sm)? {
            Some(i) => slice_of(a, &ret, i, !is_row),
            None => not_found(),
        };
    }
    // Several lookup values: one result each (the first value of the row/column found).
    let fallback = if a.has(3) { Some(a.value(3)) } else { None };
    Ok(per_needle(a, needle, &|n| match xfind(n, &keys, mm, sm)? {
        Some(i) => Ok(if is_row { ret_arr.get(0, i) } else { ret_arr.get(i, 0) }.clone()),
        None => fallback.clone().ok_or(ErrorKind::NA),
    }))
}

fn index(a: &Args) -> R<Val> {
    a.arity(2, 4)?;
    if a.has(3) && a.num(3)?.trunc() != 1.0 {
        return Err(ErrorKind::Ref);
    }
    let src = a.val(0);
    let (rows, cols) = match &src {
        Val::R(area) => {
            let b = a.ev.clip(area)?;
            (b.height() as usize, b.width() as usize)
        }
        other => {
            let x = a.ev.array(other)?;
            (x.rows(), x.cols())
        }
    };
    let rv = a.val(1);
    let cv = if a.has(2) { a.val(2) } else { Val::S(Value::Empty) };
    let pick = |r: f64, c: f64| -> R<(Option<usize>, Option<usize>)> {
        let (r, c) = (r.trunc(), c.trunc());
        if r < 0.0 || c < 0.0 {
            return Err(ErrorKind::Value);
        }
        // With a single row or column, one index picks along it.
        let (r, c) = if !a.has(2) && rows == 1 && cols > 1 { (1.0, r) } else { (r, c) };
        if r as usize > rows || c as usize > cols {
            return Err(ErrorKind::Ref);
        }
        Ok(((r > 0.0).then(|| r as usize - 1), (c > 0.0).then(|| c as usize - 1)))
    };
    let single = |v: &Val| match v {
        Val::S(_) => true,
        other => a.ev.array(other).is_ok_and(|x| x.len() == 1),
    };
    if !(single(&rv) && single(&cv)) {
        let x = a.ev.array(&src)?;
        return Ok(a.ev.broadcast(&[rv, cv], &|xs| {
            let res = (|| {
                let (r, c) = pick(to_number(&xs[0])?, to_number(&xs[1])?)?;
                Ok(x.get(r.unwrap_or(0), c.unwrap_or(0)).clone())
            })();
            res.unwrap_or_else(Value::Error)
        }));
    }
    let (r, c) = pick(to_number(&a.ev.value(&rv))?, to_number(&a.ev.value(&cv))?)?;
    match &src {
        Val::R(area) => {
            let b = a.ev.clip(area)?;
            let (r0, r1) = r.map_or((b.r0, b.r1), |r| (b.r0 + r as u32, b.r0 + r as u32));
            let (c0, c1) = c.map_or((b.c0, b.c1), |c| (b.c0 + c as u32, b.c0 + c as u32));
            Ok(Val::R(Area { sheet: area.sheet.clone(), bounds: Bounds { c0, r0, c1, r1 }, whole_columns: false }))
        }
        other => {
            let x = a.ev.array(other)?;
            let (r0, nr) = r.map_or((0, rows), |r| (r, 1));
            let (c0, nc) = c.map_or((0, cols), |c| (c, 1));
            Ok(Val::from_array(x.slice(r0, c0, nr, nc)))
        }
    }
}

fn offset(a: &Args) -> R<Val> {
    a.arity(3, 5)?;
    let area = a.area(0)?;
    let dr = a.num(1)?.trunc();
    let dc = a.num(2)?.trunc();
    let h = if a.has(3) { a.num(3)?.trunc() } else { f64::from(area.bounds.height()) };
    let w = if a.has(4) { a.num(4)?.trunc() } else { f64::from(area.bounds.width()) };
    if h == 0.0 || w == 0.0 {
        return Err(ErrorKind::Ref);
    }
    // A negative height or width extends up or left.
    let r0 = f64::from(area.bounds.r0) + dr + if h < 0.0 { h + 1.0 } else { 0.0 };
    let c0 = f64::from(area.bounds.c0) + dc + if w < 0.0 { w + 1.0 } else { 0.0 };
    let (h, w) = (h.abs(), w.abs());
    let r1 = r0 + h - 1.0;
    let c1 = c0 + w - 1.0;
    if r0 < 0.0 || c0 < 0.0 || r1 > f64::from(MAX_ROW) || c1 > f64::from(MAX_COL) {
        return Err(ErrorKind::Ref);
    }
    Ok(Val::R(Area {
        sheet: area.sheet,
        bounds: Bounds { c0: c0 as u32, r0: r0 as u32, c1: c1 as u32, r1: r1 as u32 },
        whole_columns: false,
    }))
}

/// `R1C1`, `R[-1]C[2]`, `R2C3:R4C5` relative to the formula's cell.
fn parse_r1c1(text: &str, origin: (u32, u32)) -> Option<(Option<String>, Bounds)> {
    let (sheet, body) = match text.rsplit_once('!') {
        Some((s, b)) => (Some(s.trim_matches('\'').replace("''", "'")), b),
        None => (None, text),
    };
    let one = |s: &str| -> Option<(u32, u32)> {
        let up = s.to_ascii_uppercase();
        let rest = up.strip_prefix('R')?;
        let cpos = rest.find('C')?;
        let (rp, cp) = (&rest[..cpos], &rest[cpos + 1..]);
        let part = |p: &str, base: u32| -> Option<u32> {
            if p.is_empty() {
                return Some(base);
            }
            if let Some(inner) = p.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
                let d: i64 = inner.parse().ok()?;
                return u32::try_from(i64::from(base) + d).ok();
            }
            let n: u32 = p.parse().ok()?;
            n.checked_sub(1)
        };
        let row = part(rp, origin.1)?;
        let col = part(cp, origin.0)?;
        (row <= MAX_ROW && col <= MAX_COL).then_some((col, row))
    };
    let (c0, r0, c1, r1) = match body.split_once(':') {
        Some((x, y)) => {
            let (c0, r0) = one(x)?;
            let (c1, r1) = one(y)?;
            (c0.min(c1), r0.min(r1), c0.max(c1), r0.max(r1))
        }
        None => {
            let (c, r) = one(body)?;
            (c, r, c, r)
        }
    };
    Some((sheet, Bounds { c0, r0, c1, r1 }))
}

fn indirect(a: &Args) -> R<Val> {
    a.arity(1, 2)?;
    let text = a.text(0)?;
    let a1 = a.bool_or(1, true)?;
    let text = text.trim();
    if !a1 {
        let (sheet, bounds) = parse_r1c1(text, a.ev.ctx.origin()).ok_or(ErrorKind::Ref)?;
        return Ok(Val::R(Area { sheet, bounds, whole_columns: false }));
    }
    match parse_formula(text) {
        Ok(Expr::Ref(r)) => Ok(Val::R(Area::cell(r.sheet, r.col, r.row))),
        Ok(Expr::Range(r)) => Ok(Val::R(Area { sheet: r.sheet.clone(), bounds: r.bounds(), whole_columns: r.whole_columns })),
        Ok(Expr::Name(n)) => match a.ev.ctx.name_reference(&n) {
            Some((sheet, bounds)) => Ok(Val::R(Area { sheet, bounds, whole_columns: false })),
            None => Err(ErrorKind::Ref),
        },
        Ok(Expr::Spill(r)) => match a.ev.ctx.spill_range(r.sheet.as_deref(), r.col, r.row) {
            Some(bounds) => Ok(Val::R(Area { sheet: r.sheet, bounds, whole_columns: false })),
            None => Err(ErrorKind::Ref),
        },
        _ => Err(ErrorKind::Ref),
    }
}

fn row_col(a: &Args, row: bool) -> R<Val> {
    a.arity(0, 1)?;
    if !a.has(0) {
        let (c, r) = a.ev.ctx.origin();
        return Ok(Val::num(f64::from(if row { r } else { c }) + 1.0));
    }
    let area = a.area(0)?;
    let b = a.ev.clip(&area)?;
    if row {
        if b.height() == 1 {
            return Ok(Val::num(f64::from(b.r0) + 1.0));
        }
        Ok(arr(b.height() as usize, 1, (b.r0..=b.r1).map(|r| Value::Number(f64::from(r) + 1.0)).collect()))
    } else {
        if b.width() == 1 {
            return Ok(Val::num(f64::from(b.c0) + 1.0));
        }
        Ok(arr(1, b.width() as usize, (b.c0..=b.c1).map(|c| Value::Number(f64::from(c) + 1.0)).collect()))
    }
}

fn dims(a: &Args, rows: bool) -> R<Value> {
    a.arity(1, 1)?;
    let n = match a.val(0) {
        Val::R(area) => {
            if rows {
                u64::from(area.bounds.height())
            } else {
                u64::from(area.bounds.width())
            }
        }
        Val::S(Value::Error(e)) => return Err(e),
        other => {
            let x = a.ev.array(&other)?;
            (if rows { x.rows() } else { x.cols() }) as u64
        }
    };
    Ok(Value::Number(n as f64))
}

fn address(a: &Args) -> R<Value> {
    a.arity(2, 5)?;
    let row = a.num(0)?.trunc();
    let col = a.num(1)?.trunc();
    let abs = a.num_or(2, 1.0)?.trunc() as i64;
    let a1 = a.bool_or(3, true)?;
    if row < 1.0 || col < 1.0 || row > f64::from(MAX_ROW) + 1.0 || col > f64::from(MAX_COL) + 1.0 || !(1..=4).contains(&abs) {
        return Err(ErrorKind::Value);
    }
    let (abs_row, abs_col) = match abs {
        1 => (true, true),
        2 => (true, false),
        3 => (false, true),
        _ => (false, false),
    };
    let body = if a1 {
        format!(
            "{}{}{}{}",
            if abs_col { "$" } else { "" },
            col_label(col as u32 - 1),
            if abs_row { "$" } else { "" },
            row as u32
        )
    } else {
        let part = |n: f64, absolute: bool| if absolute { format!("{}", n) } else { format!("[{}]", n) };
        format!("R{}C{}", part(row, abs_row), part(col, abs_col))
    };
    if a.has(4) {
        let sheet = a.text(4)?;
        let needs_quotes = sheet.chars().any(|c| !c.is_alphanumeric() && c != '_') || sheet.chars().next().is_some_and(|c| c.is_ascii_digit());
        let sheet = if needs_quotes { format!("'{}'", sheet.replace('\'', "''")) } else { sheet };
        Ok(Value::Text(format!("{}!{}", sheet, body)))
    } else {
        Ok(Value::Text(body))
    }
}

fn formulatext(a: &Args) -> R<Value> {
    a.arity(1, 1)?;
    let area = a.area(0)?;
    a.ev.ctx
        .formula_text(area.sheet.as_deref(), area.bounds.c0, area.bounds.r0)
        .map(Value::Text)
        .ok_or(ErrorKind::NA)
}

// ------------------------------------------------------------- dynamic arrays

fn rows_of(x: &Array) -> Vec<Vec<Value>> {
    (0..x.rows()).map(|r| x.row(r).to_vec()).collect()
}

fn from_rows(rows: Vec<Vec<Value>>) -> Val {
    if rows.is_empty() {
        return Val::err(ErrorKind::Calc);
    }
    Val::from_array(Array::from_rows(rows, Value::Error(ErrorKind::NA)))
}

fn filter(a: &Args) -> R<Val> {
    a.arity(2, 3)?;
    let x = a.array(0)?;
    let inc = a.array(1)?;
    let keep: Vec<bool> = inc
        .values()
        .iter()
        .map(|v| match v {
            Value::Error(e) => Err(*e),
            Value::Empty => Ok(false),
            v => to_bool(v),
        })
        .collect::<R<_>>()?;
    let result = if inc.cols() == 1 && inc.rows() == x.rows() {
        let rows: Vec<Vec<Value>> = (0..x.rows()).filter(|&r| keep[r]).map(|r| x.row(r).to_vec()).collect();
        rows
    } else if inc.rows() == 1 && inc.cols() == x.cols() {
        let cols: Vec<usize> = (0..x.cols()).filter(|&c| keep[c]).collect();
        if cols.is_empty() {
            Vec::new()
        } else {
            (0..x.rows()).map(|r| cols.iter().map(|&c| x.get(r, c).clone()).collect()).collect()
        }
    } else {
        return Err(ErrorKind::Value);
    };
    if result.is_empty() {
        return if a.has(2) { Ok(a.val(2)) } else { Err(ErrorKind::Calc) };
    }
    Ok(from_rows(result))
}

/// Sort keys: (column index, descending).
fn sort_rows(rows: &mut [Vec<Value>], keys: &[(usize, bool)]) {
    rows.sort_by(|p, q| {
        for &(k, desc) in keys {
            let (x, y) = (&p[k], &q[k]);
            // Blanks go last either way.
            let o = match (x.is_empty(), y.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                _ if desc => order(y, x),
                _ => order(x, y),
            };
            if o != Ordering::Equal {
                return o;
            }
        }
        Ordering::Equal
    });
}

fn orders(a: &Args, i: usize, n: usize) -> R<Vec<bool>> {
    if !a.has(i) {
        return Ok(vec![false; n]);
    }
    let x = a.array(i)?;
    let mut out = Vec::new();
    for v in x.values() {
        match to_number(v)?.trunc() {
            1.0 => out.push(false),
            -1.0 => out.push(true),
            _ => return Err(ErrorKind::Value),
        }
    }
    Ok(out)
}

fn sort(a: &Args) -> R<Val> {
    a.arity(1, 4)?;
    let x = a.array(0)?;
    let by_col = a.bool_or(3, false)?;
    let x = if by_col { Arc::new(x.transpose()) } else { x };
    let idx: Vec<usize> = if a.has(1) {
        a.array(1)?
            .values()
            .iter()
            .map(|v| {
                let k = to_number(v)?.trunc();
                if k < 1.0 || k as usize > x.cols() { Err(ErrorKind::Value) } else { Ok(k as usize - 1) }
            })
            .collect::<R<_>>()?
    } else {
        vec![0]
    };
    let desc = orders(a, 2, idx.len())?;
    let keys: Vec<(usize, bool)> = idx.iter().enumerate().map(|(i, &k)| (k, *desc.get(i).or(desc.last()).unwrap_or(&false))).collect();
    let mut rows = rows_of(&x);
    sort_rows(&mut rows, &keys);
    let out = Array::from_rows(rows, Value::Empty)?;
    Ok(Val::array(if by_col { out.transpose() } else { out }))
}

fn sortby(a: &Args) -> R<Val> {
    if a.len() < 2 {
        return Err(ErrorKind::Value);
    }
    let x = a.array(0)?;
    let mut keys = Vec::new();
    let mut by_col = None;
    let mut i = 1;
    while i < a.len() {
        let k = a.array(i)?;
        let col = if k.cols() == 1 && k.rows() == x.rows() {
            false
        } else if k.rows() == 1 && k.cols() == x.cols() {
            true
        } else {
            return Err(ErrorKind::Value);
        };
        if *by_col.get_or_insert(col) != col {
            return Err(ErrorKind::Value);
        }
        let desc = *orders(a, i + 1, 1)?.first().unwrap_or(&false);
        keys.push((if col { k.row(0).to_vec() } else { k.column(0) }, desc));
        i += 2;
    }
    let by_col = by_col.unwrap_or(false);
    let x = if by_col { Arc::new(x.transpose()) } else { x };
    let width = x.cols();
    // Append the keys as extra columns, sort, then cut them off.
    let mut rows: Vec<Vec<Value>> = (0..x.rows())
        .map(|r| {
            let mut row = x.row(r).to_vec();
            row.extend(keys.iter().map(|(k, _)| k[r].clone()));
            row
        })
        .collect();
    let spec: Vec<(usize, bool)> = keys.iter().enumerate().map(|(j, (_, d))| (width + j, *d)).collect();
    sort_rows(&mut rows, &spec);
    rows.iter_mut().for_each(|r| r.truncate(width));
    let out = Array::from_rows(rows, Value::Empty)?;
    Ok(Val::array(if by_col { out.transpose() } else { out }))
}

fn rows_equal(p: &[Value], q: &[Value]) -> bool {
    p.len() == q.len() && p.iter().zip(q).all(|(x, y)| same(x, y, false) || (x.is_empty() && y.is_empty()))
}

fn unique(a: &Args) -> R<Val> {
    a.arity(1, 3)?;
    let x = a.array(0)?;
    let by_col = a.bool_or(1, false)?;
    let once = a.bool_or(2, false)?;
    let x = if by_col { Arc::new(x.transpose()) } else { x };
    let rows = rows_of(&x);
    let mut groups: Vec<(Vec<Value>, usize)> = Vec::new();
    // Hash on a normalised key for speed; confirm with rows_equal.
    let mut index: std::collections::HashMap<String, Vec<usize>> = std::collections::HashMap::new();
    for row in rows {
        let key: String = row
            .iter()
            .map(|v| match v {
                Value::Text(t) => format!("t{}", t.to_lowercase()),
                Value::Number(n) => format!("n{}", crate::formula::value::round_significant(*n, 15)),
                other => format!("{:?}", other),
            })
            .collect::<Vec<_>>()
            .join("\u{1}");
        let bucket = index.entry(key).or_default();
        match bucket.iter().find(|&&g| rows_equal(&groups[g].0, &row)) {
            Some(&g) => groups[g].1 += 1,
            None => {
                bucket.push(groups.len());
                groups.push((row, 1));
            }
        }
    }
    let rows: Vec<Vec<Value>> = groups.into_iter().filter(|(_, n)| !once || *n == 1).map(|(r, _)| r).collect();
    if rows.is_empty() {
        return Err(ErrorKind::Calc);
    }
    let out = Array::from_rows(rows, Value::Empty)?;
    Ok(Val::array(if by_col { out.transpose() } else { out }))
}

fn take_drop(a: &Args, take: bool) -> R<Val> {
    a.arity(2, 3)?;
    let x = a.array(0)?;
    let span = |i: usize, len: usize| -> R<(usize, usize)> {
        if !a.has(i) {
            return Ok((0, len));
        }
        let n = a.num(i)?.trunc();
        let k = (n.abs() as usize).min(len);
        Ok(match (take, n >= 0.0) {
            (true, true) => (0, k),
            (true, false) => (len - k, k),
            (false, true) => (k, len - k),
            (false, false) => (0, len - k),
        })
    };
    let (r0, nr) = span(1, x.rows())?;
    let (c0, nc) = span(2, x.cols())?;
    if nr == 0 || nc == 0 {
        return Err(ErrorKind::Calc);
    }
    Ok(Val::from_array(x.slice(r0, c0, nr, nc)))
}

fn choose(a: &Args, rows: bool) -> R<Val> {
    if a.len() < 2 {
        return Err(ErrorKind::Value);
    }
    let x = a.array(0)?;
    let x = if rows { x } else { Arc::new(x.transpose()) };
    let mut picked = Vec::new();
    for i in 1..a.len() {
        for v in a.array(i)?.values() {
            let n = to_number(v)?.trunc();
            let len = x.rows() as f64;
            if n == 0.0 || n.abs() > len {
                return Err(ErrorKind::Value);
            }
            let r = if n > 0.0 { n as usize - 1 } else { (len + n) as usize };
            picked.push(x.row(r).to_vec());
        }
    }
    let out = Array::from_rows(picked, Value::Empty)?;
    Ok(Val::array(if rows { out } else { out.transpose() }))
}

fn stack(a: &Args, vertical: bool) -> R<Val> {
    a.arity(1, 254)?;
    let parts: Vec<Arc<Array>> = (0..a.len()).map(|i| a.array(i)).collect::<R<_>>()?;
    let na = Value::Error(ErrorKind::NA);
    if vertical {
        let width = parts.iter().map(|p| p.cols()).max().unwrap_or(1);
        let mut rows = Vec::new();
        for p in &parts {
            for r in 0..p.rows() {
                let mut row = p.row(r).to_vec();
                row.resize(width, na.clone());
                rows.push(row);
            }
        }
        Ok(from_rows(rows))
    } else {
        let height = parts.iter().map(|p| p.rows()).max().unwrap_or(1);
        let rows = (0..height)
            .map(|r| {
                let mut row = Vec::new();
                for p in &parts {
                    for c in 0..p.cols() {
                        row.push(p.try_get(r, c).cloned().unwrap_or_else(|| na.clone()));
                    }
                }
                row
            })
            .collect();
        Ok(from_rows(rows))
    }
}

fn to_line(a: &Args, column: bool) -> R<Val> {
    a.arity(1, 3)?;
    let x = a.array(0)?;
    let ignore = a.num_or(1, 0.0)?.trunc() as i64;
    let by_col = a.bool_or(2, false)?;
    if !(0..=3).contains(&ignore) {
        return Err(ErrorKind::Value);
    }
    let order: Vec<&Value> = if by_col {
        (0..x.cols()).flat_map(|c| (0..x.rows()).map(move |r| (r, c))).map(|(r, c)| x.get(r, c)).collect()
    } else {
        x.values().iter().collect()
    };
    let kept: Vec<Value> = order
        .into_iter()
        .filter(|v| match v {
            Value::Empty => ignore & 1 == 0,
            Value::Error(_) => ignore & 2 == 0,
            _ => true,
        })
        .cloned()
        .collect();
    if kept.is_empty() {
        return Err(ErrorKind::Calc);
    }
    let n = kept.len();
    Ok(if column { arr(n, 1, kept) } else { arr(1, n, kept) })
}

fn wrap(a: &Args, rows: bool) -> R<Val> {
    a.arity(2, 3)?;
    let x = a.array(0)?;
    if x.rows() > 1 && x.cols() > 1 {
        return Err(ErrorKind::Value);
    }
    let n = a.num(1)?.trunc();
    if n < 1.0 {
        return Err(ErrorKind::Num);
    }
    let n = n as usize;
    let pad = if a.has(2) { a.value(2) } else { Value::Error(ErrorKind::NA) };
    let values = x.values();
    let lines = values.len().div_ceil(n);
    let get = |i: usize| values.get(i).cloned().unwrap_or_else(|| pad.clone());
    if rows {
        Ok(arr(lines, n, (0..lines * n).map(get).collect()))
    } else {
        let data = (0..n).flat_map(|r| (0..lines).map(move |c| c * n + r)).map(get).collect();
        Ok(arr(n, lines, data))
    }
}

fn expand(a: &Args) -> R<Val> {
    a.arity(2, 4)?;
    let x = a.array(0)?;
    let rows = if a.has(1) { a.num(1)?.trunc() } else { x.rows() as f64 };
    let cols = if a.has(2) { a.num(2)?.trunc() } else { x.cols() as f64 };
    if rows < x.rows() as f64 || cols < x.cols() as f64 {
        return Err(ErrorKind::Value);
    }
    if rows * cols > MAX_ARRAY_CELLS as f64 {
        return Err(ErrorKind::Num);
    }
    let pad = if a.has(3) { a.value(3) } else { Value::Error(ErrorKind::NA) };
    let (rows, cols) = (rows as usize, cols as usize);
    let data = (0..rows * cols).map(|i| x.try_get(i / cols, i % cols).cloned().unwrap_or_else(|| pad.clone())).collect();
    Ok(arr(rows, cols, data))
}

#[cfg(test)]
mod tests {
    use crate::formula::functions::testing::*;

    fn sales() -> Grid {
        Grid::with(&[
            ("A1", t("Item")),
            ("B1", t("Qty")),
            ("C1", t("Price")),
            ("A2", t("Apple")),
            ("B2", n(10.0)),
            ("C2", n(0.5)),
            ("A3", t("Banana")),
            ("B3", n(5.0)),
            ("C3", n(0.25)),
            ("A4", t("apple pie")),
            ("B4", n(2.0)),
            ("C4", n(3.0)),
            ("A5", t("Cherry")),
            ("C5", n(4.0)),
        ])
    }

    #[test]
    fn vlookup_exact_and_approximate() {
        let g = sales();
        assert_eq!(g.eval("VLOOKUP(\"banana\", A2:C5, 3, FALSE)"), n(0.25));
        assert_eq!(g.eval("VLOOKUP(\"cherry\", A2:C5, 2, FALSE)"), n(0.0));
        assert_eq!(g.eval("VLOOKUP(\"kiwi\", A2:C5, 2, FALSE)"), err(ErrorKind::NA));
        assert_eq!(g.eval("VLOOKUP(\"app*\", A2:C5, 3, FALSE)"), n(0.5));
        assert_eq!(g.eval("VLOOKUP(\"apple\", A2:C5, 4, FALSE)"), err(ErrorKind::Ref));
        assert_eq!(g.eval("VLOOKUP(\"apple\", A2:C5, 0, FALSE)"), err(ErrorKind::Value));
        assert_eq!(g.eval("IFERROR(VLOOKUP(\"kiwi\", A2:C5, 2, FALSE), \"none\")"), t("none"));
        assert_eq!(g.eval_rows("VLOOKUP({\"banana\";\"apple\"}, A2:C5, 3, FALSE)"), vec![vec![n(0.25)], vec![n(0.5)]]);
        assert_eq!(g.eval("HLOOKUP(\"Qty\", A1:C5, 3, FALSE)"), n(5.0));
        assert_eq!(g.eval("VLOOKUP(\"banana\", {\"apple\",1;\"banana\",2}, 2, FALSE)"), n(2.0));

        let brackets = Grid::with(&[
            ("A1", n(0.0)),
            ("B1", n(0.1)),
            ("A2", n(10000.0)),
            ("B2", n(0.2)),
            ("A3", n(50000.0)),
            ("B3", n(0.4)),
        ]);
        assert_eq!(brackets.eval("VLOOKUP(25000, A1:B3, 2)"), n(0.2));
        assert_eq!(brackets.eval("VLOOKUP(50000, A1:B3, 2, TRUE)"), n(0.4));
        assert_eq!(brackets.eval("VLOOKUP(1E9, A1:B3, 2)"), n(0.4));
        assert_eq!(brackets.eval("VLOOKUP(-1, A1:B3, 2)"), err(ErrorKind::NA));
        assert_eq!(brackets.eval("LOOKUP(25000, A1:A3, B1:B3)"), n(0.2));
        assert_eq!(brackets.eval("LOOKUP(25000, A1:B3)"), n(0.2));
        assert_eq!(brackets.eval("MATCH(25000, A1:A3)"), n(2.0));
        assert_eq!(brackets.eval("MATCH(10000, A1:A3, 0)"), n(2.0));
        assert_eq!(brackets.eval("MATCH(5, {9,7,5,3}, -1)"), n(3.0));
        assert_eq!(brackets.eval("MATCH(6, {9,7,5,3}, -1)"), n(2.0));
    }

    #[test]
    fn xlookup_and_xmatch() {
        let g = sales();
        assert_eq!(g.eval("XLOOKUP(\"banana\", A2:A5, C2:C5)"), n(0.25));
        assert_eq!(g.eval("XLOOKUP(\"kiwi\", A2:A5, C2:C5, \"none\")"), t("none"));
        assert_eq!(g.eval("XLOOKUP(\"kiwi\", A2:A5, C2:C5)"), err(ErrorKind::NA));
        assert_eq!(g.eval_rows("XLOOKUP(\"banana\", A2:A5, B2:C5)"), vec![vec![n(5.0), n(0.25)]]);
        assert_eq!(g.eval("XLOOKUP(\"a*\", A2:A5, B2:B5, , 2, -1)"), n(2.0));
        assert_eq!(g.eval("XLOOKUP(\"Price\", A1:C1, A3:C3)"), n(0.25));
        assert_eq!(g.eval("ISREF(XLOOKUP(\"Apple\", A2:A5, B2:B5))"), b(true));
        assert_eq!(g.eval("XMATCH(4, {1,3,5,7}, 1)"), n(3.0));
        assert_eq!(g.eval("XMATCH(4, {1,3,5,7}, -1)"), n(2.0));
        assert_eq!(g.eval("XMATCH(5, {1,3,5,7}, 0, 2)"), n(3.0));
        assert_eq!(g.eval("XMATCH(4, {1,3,5,7}, 1, 2)"), n(3.0));
        assert_eq!(g.eval("XMATCH(4, {1,3,5,7}, 0, 2)"), err(ErrorKind::NA));
        assert_eq!(g.eval("XMATCH(\"b*\", A1:A5, 2)"), n(3.0));
    }

    #[test]
    fn references() {
        let g = sales();
        assert_eq!(g.eval("INDEX(A1:C5, 3, 2)"), n(5.0));
        assert_eq!(g.eval("INDEX({1,2,3}, 2)"), n(2.0));
        assert_eq!(g.eval("INDEX({1;2;3}, 3)"), n(3.0));
        assert_eq!(g.eval("SUM(INDEX(A1:C5, 0, 2))"), n(17.0));
        assert_eq!(g.eval("INDEX(A1:C5, 6, 1)"), err(ErrorKind::Ref));
        assert_eq!(g.eval_rows("INDEX(B2:B5, {1;3})"), vec![vec![n(10.0)], vec![n(2.0)]]);
        assert_eq!(g.eval("SUM(OFFSET(A1, 1, 1, 3, 1))"), n(17.0));
        assert_eq!(g.eval("OFFSET(B3, -1, 0)"), n(10.0));
        assert_eq!(g.eval("OFFSET(A1, -1, 0)"), err(ErrorKind::Ref));
        assert_eq!(g.eval("INDIRECT(\"B\" & 3)"), n(5.0));
        assert_eq!(g.eval("SUM(INDIRECT(\"B2:B5\"))"), n(17.0));
        assert_eq!(g.eval("INDIRECT(\"R3C2\", FALSE)"), n(5.0));
        assert_eq!(g.eval("INDIRECT(\"nope\")"), err(ErrorKind::Ref));
        assert_eq!(g.eval("ROW(B7)"), n(7.0));
        assert_eq!(g.eval("COLUMN(C1)"), n(3.0));
        assert_eq!(g.eval_rows("ROW(A2:A4)"), vec![vec![n(2.0)], vec![n(3.0)], vec![n(4.0)]]);
        assert_eq!(g.eval("ROWS(A1:C5)"), n(5.0));
        assert_eq!(g.eval("COLUMNS({1,2,3})"), n(3.0));
        assert_eq!(g.eval("ADDRESS(2, 3)"), t("$C$2"));
        assert_eq!(g.eval("ADDRESS(2, 3, 4)"), t("C2"));
        assert_eq!(g.eval("ADDRESS(2, 3, 2, FALSE)"), t("R2C[3]"));
        assert_eq!(g.eval("ADDRESS(1, 1, 1, TRUE, \"My Sheet\")"), t("'My Sheet'!$A$1"));
        assert_eq!(g.eval("AREAS(A1:B2)"), n(1.0));
        assert_eq!(g.eval("HYPERLINK(\"http://x\", \"site\")"), t("site"));
    }

    #[test]
    fn shaping() {
        let g = sales();
        assert_eq!(g.eval_rows("FILTER(A2:A5, B2:B5>4)"), vec![vec![t("Apple")], vec![t("Banana")]]);
        assert_eq!(g.eval("FILTER(A2:A5, B2:B5>100)"), err(ErrorKind::Calc));
        assert_eq!(g.eval("FILTER(A2:A5, B2:B5>100, \"none\")"), t("none"));
        assert_eq!(g.eval_rows("SORT(B2:B5)"), vec![vec![n(2.0)], vec![n(5.0)], vec![n(10.0)], vec![n(0.0)]]);
        assert_eq!(g.eval_rows("SORT({3,1,2}, 1, -1, TRUE)"), vec![vec![n(3.0), n(2.0), n(1.0)]]);
        assert_eq!(g.eval_rows("SORT({\"b\",2;\"a\",2;\"c\",1}, {2,1})"), vec![
            vec![t("c"), n(1.0)],
            vec![t("a"), n(2.0)],
            vec![t("b"), n(2.0)]
        ]);
        assert_eq!(g.eval_rows("SORTBY(A2:A4, C2:C4, -1)"), vec![vec![t("apple pie")], vec![t("Apple")], vec![t("Banana")]]);
        assert_eq!(g.eval_rows("UNIQUE({\"a\";\"A\";\"b\";1;1})"), vec![vec![t("a")], vec![t("b")], vec![n(1.0)]]);
        assert_eq!(g.eval_rows("UNIQUE({1;2;1}, FALSE, TRUE)"), vec![vec![n(2.0)]]);
        assert_eq!(g.eval_rows("TAKE({1,2;3,4;5,6}, -1)"), vec![vec![n(5.0), n(6.0)]]);
        assert_eq!(g.eval_rows("DROP({1,2;3,4;5,6}, 1, 1)"), vec![vec![n(4.0)], vec![n(6.0)]]);
        assert_eq!(g.eval("DROP({1,2}, 1)"), err(ErrorKind::Calc));
        assert_eq!(g.eval_rows("CHOOSEROWS({1,2;3,4;5,6}, -1, 1)"), vec![vec![n(5.0), n(6.0)], vec![n(1.0), n(2.0)]]);
        assert_eq!(g.eval_rows("CHOOSECOLS({1,2;3,4}, 2)"), vec![vec![n(2.0)], vec![n(4.0)]]);
        assert_eq!(g.eval_rows("VSTACK({1,2}, 3)"), vec![vec![n(1.0), n(2.0)], vec![n(3.0), err(ErrorKind::NA)]]);
        assert_eq!(g.eval_rows("HSTACK({1;2}, 3)"), vec![vec![n(1.0), n(3.0)], vec![n(2.0), err(ErrorKind::NA)]]);
        assert_eq!(g.eval_rows("TOCOL({1,2;3,4}, 0, TRUE)"), vec![vec![n(1.0)], vec![n(3.0)], vec![n(2.0)], vec![n(4.0)]]);
        assert_eq!(g.eval_rows("TOROW(B2:B5, 1)"), vec![vec![n(10.0), n(5.0), n(2.0)]]);
        assert_eq!(g.eval_rows("WRAPROWS({1,2,3}, 2, 0)"), vec![vec![n(1.0), n(2.0)], vec![n(3.0), n(0.0)]]);
        assert_eq!(g.eval_rows("WRAPCOLS({1,2,3}, 2, 0)"), vec![vec![n(1.0), n(3.0)], vec![n(2.0), n(0.0)]]);
        assert_eq!(g.eval_rows("EXPAND({1}, 2, 2, \"\")"), vec![vec![n(1.0), t("")], vec![t(""), t("")]]);
        assert_eq!(g.eval_rows("TRANSPOSE({1,2})"), vec![vec![n(1.0)], vec![n(2.0)]]);
    }
}
