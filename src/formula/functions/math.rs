//! Math and trigonometry: rounding, powers, combinatorics, sums, matrices,
//! number bases, random numbers and SEQUENCE.

use std::f64::consts::PI;

use crate::formula::eval::{to_number, Val};
use crate::formula::functions::criteria::{conditions, Criteria};
use crate::formula::functions::{arr, done, each_value, lift, num, numbers, paired, Args, Sum, S, R};
use crate::formula::value::{round_half_away, round_significant, ErrorKind, Value, MAX_ARRAY_CELLS, SIGNIFICANT_DIGITS};

pub(super) const NAMES: &[&str] = &[
    "SUM", "SUMSQ", "PRODUCT", "SUMPRODUCT", "SUMIF", "SUMIFS", "SUMX2MY2", "SUMX2PY2", "SUMXMY2", "SERIESSUM",
    "ABS", "SIGN", "INT", "TRUNC", "ROUND", "ROUNDUP", "ROUNDDOWN", "MROUND", "CEILING", "CEILING.MATH",
    "CEILING.PRECISE", "FLOOR", "FLOOR.MATH", "FLOOR.PRECISE", "EVEN", "ODD", "MOD", "QUOTIENT", "POWER", "SQRT",
    "SQRTPI", "EXP", "LN", "LOG", "LOG10", "PI", "SIN", "COS", "TAN", "ASIN", "ACOS", "ATAN", "ATAN2", "SINH",
    "COSH", "TANH", "ASINH", "ACOSH", "ATANH", "COT", "COTH", "CSC", "CSCH", "SEC", "SECH", "ACOT", "ACOTH",
    "DEGREES", "RADIANS", "FACT", "FACTDOUBLE", "COMBIN", "COMBINA", "PERMUT", "PERMUTATIONA", "MULTINOMIAL", "GCD",
    "LCM", "ROMAN", "ARABIC", "BASE", "DECIMAL", "RAND", "RANDBETWEEN", "RANDARRAY", "SEQUENCE", "MMULT", "MDETERM",
    "MINVERSE", "MUNIT",
];

pub(super) fn call(name: &str, a: &Args) -> Option<Val> {
    Some(match name {
        "SUM" => done(agg(a, Sum::of)),
        "SUMSQ" => done(agg(a, |xs| xs.iter().map(|x| x * x).sum())),
        "PRODUCT" => done(agg(a, |xs| if xs.is_empty() { 0.0 } else { xs.iter().product() })),
        "SUMPRODUCT" => done(sumproduct(a)),
        "SUMIF" => done(sumif(a)),
        "SUMIFS" => done(sumifs(a)),
        "SUMX2MY2" => done(pairs(a, |x, y| x * x - y * y)),
        "SUMX2PY2" => done(pairs(a, |x, y| x * x + y * y)),
        "SUMXMY2" => done(pairs(a, |x, y| (x - y) * (x - y))),
        "SERIESSUM" => done(seriessum(a)),
        "ABS" => f1(a, f64::abs),
        "SIGN" => f1(a, |x| if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 }),
        "INT" => f1(a, |x| round_significant(x, SIGNIFICANT_DIGITS).floor()),
        "TRUNC" => lift(a, 1, 2, |s| num(trunc(s.num(0)?, s.int_or(1, 0)?))),
        "ROUND" => lift(a, 1, 2, |s| num(round_half_away(s.num(0)?, s.int_or(1, 0)?.clamp(-300, 300) as i32))),
        "ROUNDUP" => lift(a, 1, 2, |s| num(round_dir(s.num(0)?, s.int_or(1, 0)?, true))),
        "ROUNDDOWN" => lift(a, 1, 2, |s| num(round_dir(s.num(0)?, s.int_or(1, 0)?, false))),
        "MROUND" => lift(a, 2, 2, |s| mround(s.num(0)?, s.num(1)?)),
        "CEILING" => lift(a, 1, 2, |s| ceiling(s.num(0)?, s.num_or(1, 1.0)?)),
        "FLOOR" => lift(a, 1, 2, |s| floor(s.num(0)?, s.num_or(1, 1.0)?)),
        "CEILING.MATH" => lift(a, 1, 3, |s| ceiling_math(s.num(0)?, s.num_or(1, 1.0)?, s.num_or(2, 0.0)? != 0.0, true)),
        "FLOOR.MATH" => lift(a, 1, 3, |s| ceiling_math(s.num(0)?, s.num_or(1, 1.0)?, s.num_or(2, 0.0)? != 0.0, false)),
        "CEILING.PRECISE" => lift(a, 1, 2, |s| ceiling_math(s.num(0)?, s.num_or(1, 1.0)?, false, true)),
        "FLOOR.PRECISE" => lift(a, 1, 2, |s| ceiling_math(s.num(0)?, s.num_or(1, 1.0)?, false, false)),
        "EVEN" => f1(a, |x| parity(x, 0.0)),
        "ODD" => f1(a, |x| parity(x, 1.0)),
        "MOD" => lift(a, 2, 2, |s| modulo(s.num(0)?, s.num(1)?)),
        "QUOTIENT" => lift(a, 2, 2, |s| {
            let (n, d) = (s.num(0)?, s.num(1)?);
            if d == 0.0 { Err(ErrorKind::Div0) } else { num((n / d).trunc()) }
        }),
        "POWER" => lift(a, 2, 2, |s| num(crate::formula::eval::power(s.num(0)?, s.num(1)?)?)),
        "SQRT" => f1d(a, |x| if x < 0.0 { Err(ErrorKind::Num) } else { Ok(x.sqrt()) }),
        "SQRTPI" => f1d(a, |x| if x < 0.0 { Err(ErrorKind::Num) } else { Ok((x * PI).sqrt()) }),
        "EXP" => f1(a, f64::exp),
        "LN" => f1d(a, |x| if x <= 0.0 { Err(ErrorKind::Num) } else { Ok(x.ln()) }),
        "LOG10" => f1d(a, |x| if x <= 0.0 { Err(ErrorKind::Num) } else { Ok(x.log10()) }),
        "LOG" => lift(a, 1, 2, |s| {
            let (x, base) = (s.num(0)?, s.num_or(1, 10.0)?);
            if x <= 0.0 || base <= 0.0 {
                return Err(ErrorKind::Num);
            }
            if base == 1.0 {
                return Err(ErrorKind::Div0);
            }
            num(x.ln() / base.ln())
        }),
        "PI" => done(a.arity(0, 0).map(|_| Value::Number(PI))),
        "SIN" => f1(a, f64::sin),
        "COS" => f1(a, f64::cos),
        "TAN" => f1(a, f64::tan),
        "ASIN" => f1d(a, |x| if x.abs() > 1.0 { Err(ErrorKind::Num) } else { Ok(x.asin()) }),
        "ACOS" => f1d(a, |x| if x.abs() > 1.0 { Err(ErrorKind::Num) } else { Ok(x.acos()) }),
        "ATAN" => f1(a, f64::atan),
        "ATAN2" => lift(a, 2, 2, |s| {
            let (x, y) = (s.num(0)?, s.num(1)?);
            if x == 0.0 && y == 0.0 { Err(ErrorKind::Div0) } else { num(y.atan2(x)) }
        }),
        "SINH" => f1(a, f64::sinh),
        "COSH" => f1(a, f64::cosh),
        "TANH" => f1(a, f64::tanh),
        "ASINH" => f1(a, f64::asinh),
        "ACOSH" => f1d(a, |x| if x < 1.0 { Err(ErrorKind::Num) } else { Ok(x.acosh()) }),
        "ATANH" => f1d(a, |x| if x.abs() >= 1.0 { Err(ErrorKind::Num) } else { Ok(x.atanh()) }),
        "COT" => f1d(a, |x| if x == 0.0 { Err(ErrorKind::Div0) } else { Ok(1.0 / x.tan()) }),
        "COTH" => f1d(a, |x| if x == 0.0 { Err(ErrorKind::Div0) } else { Ok(1.0 / x.tanh()) }),
        "CSC" => f1d(a, |x| if x == 0.0 { Err(ErrorKind::Div0) } else { Ok(1.0 / x.sin()) }),
        "CSCH" => f1d(a, |x| if x == 0.0 { Err(ErrorKind::Div0) } else { Ok(1.0 / x.sinh()) }),
        "SEC" => f1(a, |x| 1.0 / x.cos()),
        "SECH" => f1(a, |x| 1.0 / x.cosh()),
        "ACOT" => f1(a, |x| PI / 2.0 - x.atan()),
        "ACOTH" => f1d(a, |x| if x.abs() <= 1.0 { Err(ErrorKind::Num) } else { Ok(0.5 * ((x + 1.0) / (x - 1.0)).ln()) }),
        "DEGREES" => f1(a, f64::to_degrees),
        "RADIANS" => f1(a, f64::to_radians),
        "FACT" => f1d(a, |x| factorial(x.trunc())),
        "FACTDOUBLE" => f1d(a, |x| {
            let n = x.trunc();
            if n < -1.0 {
                return Err(ErrorKind::Num);
            }
            let mut p = 1.0;
            let mut k = n;
            while k > 1.0 {
                p *= k;
                k -= 2.0;
            }
            Ok(p)
        }),
        "COMBIN" => lift(a, 2, 2, |s| num(combin(s.num(0)?.trunc(), s.num(1)?.trunc())?)),
        "COMBINA" => lift(a, 2, 2, |s| {
            let (n, k) = (s.num(0)?.trunc(), s.num(1)?.trunc());
            if n < 0.0 || k < 0.0 {
                return Err(ErrorKind::Num);
            }
            if n == 0.0 && k == 0.0 {
                return num(1.0);
            }
            num(combin(n + k - 1.0, k)?)
        }),
        "PERMUT" => lift(a, 2, 2, |s| {
            let (n, k) = (s.num(0)?.trunc(), s.num(1)?.trunc());
            if n < 0.0 || k < 0.0 || k > n {
                return Err(ErrorKind::Num);
            }
            num(((n - k + 1.0) as i64..=n as i64).map(|i| i as f64).product::<f64>().max(1.0))
        }),
        "PERMUTATIONA" => lift(a, 2, 2, |s| {
            let (n, k) = (s.num(0)?.trunc(), s.num(1)?.trunc());
            if n < 0.0 || k < 0.0 { Err(ErrorKind::Num) } else { num(n.powf(k)) }
        }),
        "MULTINOMIAL" => done(multinomial(a)),
        "GCD" => done(gcd_lcm(a, true)),
        "LCM" => done(gcd_lcm(a, false)),
        "ROMAN" => lift(a, 1, 2, |s| roman(s.num(0)?)),
        "ARABIC" => lift(a, 1, 1, |s| arabic(&s.text(0)?)),
        "BASE" => lift(a, 2, 3, |s| to_base(s.num(0)?, s.num(1)?, s.num_or(2, 0.0)?)),
        "DECIMAL" => lift(a, 2, 2, |s| from_base(&s.text(0)?, s.num(1)?)),
        "RAND" => done(a.arity(0, 0).map(|_| Value::Number(a.ev.ctx.random()))),
        "RANDBETWEEN" => {
            let ctx = a.ev.ctx;
            lift(a, 2, 2, move |s: &S| {
                let (lo, hi) = (s.num(0)?.ceil(), s.num(1)?.floor());
                if lo > hi {
                    return Err(ErrorKind::Num);
                }
                num(lo + (ctx.random() * (hi - lo + 1.0)).floor())
            })
        }
        "RANDARRAY" => done_val(randarray(a)),
        "SEQUENCE" => done_val(sequence(a)),
        "MMULT" => done_val(mmult(a)),
        "MDETERM" => done(mdeterm(a)),
        "MINVERSE" => done_val(minverse(a)),
        "MUNIT" => done_val(munit(a)),
        _ => return None,
    })
}

use crate::formula::functions::done_val;

/// One-number function, element by element.
fn f1(a: &Args, f: fn(f64) -> f64) -> Val {
    lift(a, 1, 1, |s| num(f(s.num(0)?)))
}

fn f1d(a: &Args, f: fn(f64) -> R<f64>) -> Val {
    lift(a, 1, 1, |s| num(f(s.num(0)?)?))
}

fn agg(a: &Args, f: fn(&[f64]) -> f64) -> R<Value> {
    a.arity(1, 255)?;
    num(f(&numbers(a, 0..a.len())?))
}

/// The value scaled to `digits` decimals, without binary noise.
fn scaled(x: f64, digits: i64) -> (f64, f64) {
    let factor = 10f64.powi(digits.clamp(-300, 300) as i32);
    (round_significant(x * factor, SIGNIFICANT_DIGITS), factor)
}

fn trunc(x: f64, digits: i64) -> f64 {
    let (s, f) = scaled(x, digits);
    s.trunc() / f
}

fn round_dir(x: f64, digits: i64, up: bool) -> f64 {
    let (s, f) = scaled(x, digits);
    let r = if up { s.abs().ceil() } else { s.abs().floor() };
    round_significant(r.copysign(s) / f, SIGNIFICANT_DIGITS)
}

fn quotient_clean(x: f64, step: f64) -> f64 {
    round_significant(x / step, SIGNIFICANT_DIGITS)
}

fn mround(x: f64, m: f64) -> R<Value> {
    if m == 0.0 {
        return num(0.0);
    }
    if x * m < 0.0 {
        return Err(ErrorKind::Num);
    }
    let q = quotient_clean(x, m);
    num(round_significant(q.abs().round().copysign(q) * m, SIGNIFICANT_DIGITS))
}

fn ceiling(x: f64, sig: f64) -> R<Value> {
    if sig == 0.0 || x == 0.0 {
        return num(0.0);
    }
    if x > 0.0 && sig < 0.0 {
        return Err(ErrorKind::Num);
    }
    num(round_significant(quotient_clean(x, sig).ceil() * sig, SIGNIFICANT_DIGITS))
}

fn floor(x: f64, sig: f64) -> R<Value> {
    if x == 0.0 {
        return num(0.0);
    }
    if sig == 0.0 {
        return Err(ErrorKind::Div0);
    }
    if x > 0.0 && sig < 0.0 {
        return Err(ErrorKind::Num);
    }
    num(round_significant(quotient_clean(x, sig).floor() * sig, SIGNIFICANT_DIGITS))
}

/// CEILING.MATH / FLOOR.MATH (and .PRECISE): the step's sign is ignored;
/// `away` makes negative numbers round away from zero (CEILING) or
/// towards it (FLOOR).
fn ceiling_math(x: f64, sig: f64, mode: bool, up: bool) -> R<Value> {
    let sig = sig.abs();
    if sig == 0.0 || x == 0.0 {
        return num(0.0);
    }
    let q = quotient_clean(x, sig);
    let r = match (up, x < 0.0 && mode) {
        (true, false) => q.ceil(),
        (true, true) => -((-q).ceil()),
        (false, false) => q.floor(),
        (false, true) => -((-q).floor()),
    };
    num(round_significant(r * sig, SIGNIFICANT_DIGITS))
}

fn parity(x: f64, odd: f64) -> f64 {
    let m = round_significant(x.abs(), SIGNIFICANT_DIGITS).ceil();
    let r = if (m - odd).rem_euclid(2.0) == 0.0 { m } else { m + 1.0 };
    let r = if odd == 1.0 && r == 0.0 { 1.0 } else { r };
    r.copysign(if x == 0.0 { 1.0 } else { x })
}

fn modulo(n: f64, d: f64) -> R<Value> {
    if d == 0.0 {
        return Err(ErrorKind::Div0);
    }
    let q = quotient_clean(n, d).floor();
    let r = n - d * q;
    // Keep the result within [0, d) after rounding noise.
    let r = if (d > 0.0 && r >= d) || (d < 0.0 && r <= d) { r - d } else { r };
    num(round_significant(r, SIGNIFICANT_DIGITS))
}

fn factorial(n: f64) -> R<f64> {
    if n < 0.0 {
        return Err(ErrorKind::Num);
    }
    if n > 170.0 {
        return Err(ErrorKind::Num);
    }
    Ok((1..=n as u32).map(f64::from).product())
}

pub(crate) fn combin(n: f64, k: f64) -> R<f64> {
    if n < 0.0 || k < 0.0 || k > n {
        return Err(ErrorKind::Num);
    }
    let k = k.min(n - k);
    let mut r = 1.0;
    for i in 1..=k as u64 {
        r = r * (n - k + i as f64) / i as f64;
    }
    Ok(if r < 9.0e15 { r.round() } else { r })
}

fn multinomial(a: &Args) -> R<Value> {
    a.arity(1, 255)?;
    let xs = numbers(a, 0..a.len())?;
    let mut total = 0.0;
    let mut result = 1.0;
    for x in xs {
        let k = x.trunc();
        if k < 0.0 {
            return Err(ErrorKind::Num);
        }
        total += k;
        result *= combin(total, k)?;
    }
    num(result)
}

fn gcd_lcm(a: &Args, gcd: bool) -> R<Value> {
    a.arity(1, 255)?;
    let xs = numbers(a, 0..a.len())?;
    let g = |mut x: u64, mut y: u64| {
        while y != 0 {
            (x, y) = (y, x % y);
        }
        x
    };
    let mut acc: u64 = if gcd { 0 } else { 1 };
    for x in xs {
        if x < 0.0 || x >= 9.007e15 {
            return Err(ErrorKind::Num);
        }
        let v = x.trunc() as u64;
        acc = if gcd {
            g(acc, v)
        } else if v == 0 || acc == 0 {
            0
        } else {
            let l = (acc / g(acc, v)) as u128 * v as u128;
            if l > 9_007_199_254_740_992 {
                return Err(ErrorKind::Num);
            }
            l as u64
        };
    }
    num(acc as f64)
}

fn roman(x: f64) -> R<Value> {
    let n = x.trunc();
    if !(0.0..=3999.0).contains(&n) {
        return Err(ErrorKind::Value);
    }
    let mut n = n as u32;
    let mut out = String::new();
    for (v, s) in [
        (1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"), (50, "L"), (40, "XL"), (10, "X"),
        (9, "IX"), (5, "V"), (4, "IV"), (1, "I"),
    ] {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    Ok(Value::Text(out))
}

fn arabic(text: &str) -> R<Value> {
    let t = text.trim();
    let (neg, t) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t),
    };
    let value = |c: char| match c.to_ascii_uppercase() {
        'I' => Some(1),
        'V' => Some(5),
        'X' => Some(10),
        'L' => Some(50),
        'C' => Some(100),
        'D' => Some(500),
        'M' => Some(1000),
        _ => None,
    };
    let digits: Vec<i64> = t.chars().map(value).collect::<Option<_>>().ok_or(ErrorKind::Value)?;
    let mut total = 0;
    for (i, &d) in digits.iter().enumerate() {
        if digits.get(i + 1).is_some_and(|&next| next > d) {
            total -= d;
        } else {
            total += d;
        }
    }
    num(if neg { -total } else { total } as f64)
}

fn to_base(n: f64, radix: f64, min_len: f64) -> R<Value> {
    let (n, radix, min_len) = (n.trunc(), radix.trunc(), min_len.trunc());
    if !(0.0..9.007e15).contains(&n) || !(2.0..=36.0).contains(&radix) || !(0.0..=255.0).contains(&min_len) {
        return Err(ErrorKind::Num);
    }
    let (mut n, radix) = (n as u64, radix as u64);
    let mut digits = Vec::new();
    loop {
        digits.push(std::char::from_digit((n % radix) as u32, radix as u32).expect("digit").to_ascii_uppercase());
        n /= radix;
        if n == 0 {
            break;
        }
    }
    while digits.len() < min_len as usize {
        digits.push('0');
    }
    Ok(Value::Text(digits.iter().rev().collect()))
}

fn from_base(text: &str, radix: f64) -> R<Value> {
    let radix = radix.trunc();
    if !(2.0..=36.0).contains(&radix) || text.len() > 255 {
        return Err(ErrorKind::Num);
    }
    let mut total = 0f64;
    for c in text.trim().chars() {
        let d = c.to_digit(radix as u32).ok_or(ErrorKind::Num)?;
        total = total * radix + f64::from(d);
    }
    num(total)
}

fn sumproduct(a: &Args) -> R<Value> {
    a.arity(1, 255)?;
    let arrays: Vec<_> = (0..a.len()).map(|i| a.array(i)).collect::<R<_>>()?;
    let (rows, cols) = (arrays[0].rows(), arrays[0].cols());
    if arrays.iter().any(|x| x.rows() != rows || x.cols() != cols) {
        return Err(ErrorKind::Value);
    }
    let mut sum = Sum::default();
    for i in 0..rows * cols {
        let mut p = 1.0;
        for x in &arrays {
            p *= match &x.values()[i] {
                Value::Number(n) => *n,
                Value::Error(e) => return Err(*e),
                _ => 0.0,
            };
        }
        sum.add(p);
    }
    num(sum.value())
}

/// SUMIF(range, criteria, [sum_range]). With references, only filled
/// cells are visited, so whole-column ranges are fast; `sum_range` takes
/// its top-left corner from the argument and its size from `range`.
fn sumif(a: &Args) -> R<Value> {
    a.arity(2, 3)?;
    let crit = Criteria::parse(a.value(1))?;
    match (a.val(0), if a.has(2) { a.val(2) } else { a.val(0) }) {
        (Val::R(range), Val::R(sum_area)) => {
            let ctx = a.ev.ctx;
            let bounds = range.bounds;
            let sum_bounds = crate::formula::ast::Bounds {
                c0: sum_area.bounds.c0,
                r0: sum_area.bounds.r0,
                c1: sum_area.bounds.c0.saturating_add(bounds.width() - 1),
                r1: sum_area.bounds.r0.saturating_add(bounds.height() - 1),
            };
            let (dc, dr) = (sum_bounds.c0 as i64 - bounds.c0 as i64, sum_bounds.r0 as i64 - bounds.r0 as i64);
            let (sheet, sum_sheet) = (range.sheet.as_deref(), sum_area.sheet.as_deref());
            let mut total = Sum::default();
            let mut failure = None;
            let mut add = |v: Value| match v {
                Value::Number(n) => total.add(n),
                Value::Error(e) if failure.is_none() => failure = Some(e),
                _ => {}
            };
            ctx.for_each_cell(sheet, bounds, &mut |c, r, v| {
                if crit.matches(v) {
                    add(ctx.cell(sum_sheet, (c as i64 + dc) as u32, (r as i64 + dr) as u32));
                }
                true
            })?;
            if crit.matches(&Value::Empty) {
                ctx.for_each_cell(sum_sheet, sum_bounds, &mut |sc, sr, v| {
                    if ctx.cell(sheet, (sc as i64 - dc) as u32, (sr as i64 - dr) as u32).is_empty() {
                        add(v.clone());
                    }
                    true
                })?;
            }
            if let Some(e) = failure {
                return Err(e);
            }
            num(total.value())
        }
        (Val::S(Value::Error(e)), _) | (_, Val::S(Value::Error(e))) => Err(e),
        (Val::A(range), sum) => {
            let sum = a.ev.array(&sum)?;
            let mut total = Sum::default();
            for (i, v) in range.values().iter().enumerate() {
                if crit.matches(v)
                    && let Some(Value::Number(n)) = sum.values().get(i)
                {
                    total.add(*n);
                }
            }
            num(total.value())
        }
        _ => Err(ErrorKind::Value),
    }
}

fn sumifs(a: &Args) -> R<Value> {
    if a.len() < 3 || a.len().is_multiple_of(2) {
        return Err(ErrorKind::Value);
    }
    let crits: Vec<Criteria> = (1..a.len()).step_by(2).map(|i| Criteria::parse(a.value(i + 1))).collect::<R<_>>()?;
    let cond = conditions(a, 1, &crits)?;
    let (sum, _) = crate::formula::functions::criteria::range_data(a, 0)?;
    if sum.rows() != cond.rows || sum.cols() != cond.cols {
        return Err(ErrorKind::Value);
    }
    let mut total = Sum::default();
    for (hit, v) in cond.hits.iter().zip(sum.values()) {
        if *hit {
            match v {
                Value::Number(n) => total.add(*n),
                Value::Error(e) => return Err(*e),
                _ => {}
            }
        }
    }
    num(total.value())
}

fn pairs(a: &Args, f: fn(f64, f64) -> f64) -> R<Value> {
    a.arity(2, 2)?;
    num(Sum::of(&paired(a, 0, 1)?.into_iter().map(|(x, y)| f(x, y)).collect::<Vec<_>>()))
}

fn seriessum(a: &Args) -> R<Value> {
    a.arity(4, 4)?;
    let (x, n, m) = (a.num(0)?, a.num(1)?, a.num(2)?);
    let mut total = Sum::default();
    let mut i = 0.0;
    let mut failure = None;
    each_value(a, 3..4, &mut |v, _| {
        match to_number(v) {
            Ok(c) => total.add(c * x.powf(n + i * m)),
            Err(e) => failure = Some(e),
        }
        i += 1.0;
        Ok(())
    })?;
    if let Some(e) = failure {
        return Err(e);
    }
    num(total.value())
}

fn dims(a: &Args, i: usize, default: f64) -> R<usize> {
    let n = a.num_or(i, default)?.trunc();
    if n < 1.0 {
        return Err(ErrorKind::Calc);
    }
    if n > MAX_ARRAY_CELLS as f64 {
        return Err(ErrorKind::Num);
    }
    Ok(n as usize)
}

fn sequence(a: &Args) -> R<Val> {
    a.arity(1, 4)?;
    let rows = dims(a, 0, 1.0)?;
    let cols = dims(a, 1, 1.0)?;
    let start = a.num_or(2, 1.0)?;
    let step = a.num_or(3, 1.0)?;
    if rows.saturating_mul(cols) > MAX_ARRAY_CELLS {
        return Err(ErrorKind::Num);
    }
    let data = (0..rows * cols).map(|i| Value::Number(round_significant(start + i as f64 * step, SIGNIFICANT_DIGITS))).collect();
    Ok(arr(rows, cols, data))
}

fn randarray(a: &Args) -> R<Val> {
    a.arity(0, 5)?;
    let rows = dims(a, 0, 1.0)?;
    let cols = dims(a, 1, 1.0)?;
    let lo = a.num_or(2, 0.0)?;
    let hi = a.num_or(3, 1.0)?;
    let whole = a.bool_or(4, false)?;
    if lo > hi || rows.saturating_mul(cols) > MAX_ARRAY_CELLS {
        return Err(ErrorKind::Value);
    }
    let ctx = a.ev.ctx;
    let data = (0..rows * cols)
        .map(|_| {
            let r = ctx.random();
            Value::Number(if whole { lo.ceil() + (r * (hi.floor() - lo.ceil() + 1.0)).floor() } else { lo + r * (hi - lo) })
        })
        .collect();
    Ok(arr(rows, cols, data))
}

/// A numeric matrix from an argument (every element must be a number).
fn matrix(a: &Args, i: usize) -> R<(usize, usize, Vec<f64>)> {
    let m = a.array(i)?;
    let mut out = Vec::with_capacity(m.len());
    for v in m.values() {
        match v {
            Value::Number(n) => out.push(*n),
            Value::Error(e) => return Err(*e),
            _ => return Err(ErrorKind::Value),
        }
    }
    Ok((m.rows(), m.cols(), out))
}

fn to_val(rows: usize, cols: usize, data: Vec<f64>) -> Val {
    arr(rows, cols, data.into_iter().map(|x| num(x).unwrap_or(Value::Error(ErrorKind::Num))).collect())
}

fn mmult(a: &Args) -> R<Val> {
    a.arity(2, 2)?;
    let (r1, c1, x) = matrix(a, 0)?;
    let (r2, c2, y) = matrix(a, 1)?;
    if c1 != r2 {
        return Err(ErrorKind::Value);
    }
    let mut out = vec![0.0; r1 * c2];
    for i in 0..r1 {
        for j in 0..c2 {
            let terms: Vec<f64> = (0..c1).map(|k| x[i * c1 + k] * y[k * c2 + j]).collect();
            out[i * c2 + j] = Sum::of(&terms);
        }
    }
    Ok(to_val(r1, c2, out))
}

fn square(a: &Args) -> R<(usize, Vec<f64>)> {
    let (r, c, m) = matrix(a, 0)?;
    if r != c {
        return Err(ErrorKind::Value);
    }
    Ok((r, m))
}

fn mdeterm(a: &Args) -> R<Value> {
    a.arity(1, 1)?;
    let (n, mut m) = square(a)?;
    let mut det = 1.0;
    for col in 0..n {
        let pivot = (col..n).max_by(|&i, &j| m[i * n + col].abs().total_cmp(&m[j * n + col].abs())).expect("rows");
        if m[pivot * n + col] == 0.0 {
            return num(0.0);
        }
        if pivot != col {
            for k in 0..n {
                m.swap(pivot * n + k, col * n + k);
            }
            det = -det;
        }
        let p = m[col * n + col];
        det *= p;
        for row in col + 1..n {
            let factor = m[row * n + col] / p;
            for k in col..n {
                m[row * n + k] -= factor * m[col * n + k];
            }
        }
    }
    num(round_significant(det, SIGNIFICANT_DIGITS))
}

fn minverse(a: &Args) -> R<Val> {
    a.arity(1, 1)?;
    let (n, mut m) = square(a)?;
    let mut inv: Vec<f64> = (0..n * n).map(|i| if i / n == i % n { 1.0 } else { 0.0 }).collect();
    for col in 0..n {
        let pivot = (col..n).max_by(|&i, &j| m[i * n + col].abs().total_cmp(&m[j * n + col].abs())).expect("rows");
        if m[pivot * n + col].abs() < 1e-300 {
            return Err(ErrorKind::Num);
        }
        for k in 0..n {
            m.swap(pivot * n + k, col * n + k);
            inv.swap(pivot * n + k, col * n + k);
        }
        let p = m[col * n + col];
        for k in 0..n {
            m[col * n + k] /= p;
            inv[col * n + k] /= p;
        }
        for row in 0..n {
            if row != col {
                let f = m[row * n + col];
                for k in 0..n {
                    m[row * n + k] -= f * m[col * n + k];
                    inv[row * n + k] -= f * inv[col * n + k];
                }
            }
        }
    }
    Ok(to_val(n, n, inv.into_iter().map(|x| round_significant(x, SIGNIFICANT_DIGITS)).collect()))
}

fn munit(a: &Args) -> R<Val> {
    a.arity(1, 1)?;
    let n = dims(a, 0, 1.0)?;
    if n * n > MAX_ARRAY_CELLS {
        return Err(ErrorKind::Num);
    }
    Ok(arr(n, n, (0..n * n).map(|i| Value::Number(if i / n == i % n { 1.0 } else { 0.0 })).collect()))
}

#[cfg(test)]
#[allow(clippy::approx_constant)] // 3.14159 etc. are sample inputs, not stand-ins for PI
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
    fn sums() {
        let g = sales();
        assert_eq!(g.eval("SUM(B1:B5)"), n(17.0));
        assert_eq!(g.eval("SUM(B:B)"), n(17.0));
        assert_eq!(g.eval("SUM(\"3\", TRUE, 1)"), n(5.0));
        assert_eq!(g.eval("SUM(\"x\")"), err(ErrorKind::Value));
        assert_eq!(g.eval("SUM({1,\"2\",TRUE})"), n(1.0));
        assert_eq!(g.eval("SUMPRODUCT(B2:B4, C2:C4)"), n(12.25));
        assert_eq!(g.eval("SUMPRODUCT((B2:B5>4)*C2:C5)"), n(0.75));
        assert_eq!(g.eval("SUMPRODUCT(B2:B4, C2:C3)"), err(ErrorKind::Value));
        assert_eq!(g.eval("PRODUCT(2, 3, B2)"), n(60.0));
        assert_eq!(g.eval("SUMSQ(3, 4)"), n(25.0));
        assert_eq!(g.eval("SUMX2MY2({2,3}, {1,1})"), n(11.0));
    }

    #[test]
    fn sum_is_exact_for_decimals() {
        let cells: Vec<(String, Value)> = (1..=10).map(|r| (format!("A{}", r), n(0.1))).collect();
        let refs: Vec<(&str, Value)> = cells.iter().map(|(a, v)| (a.as_str(), v.clone())).collect();
        let g = Grid::with(&refs);
        assert_eq!(g.eval("SUM(A1:A10)"), n(1.0));
        assert_eq!(g.eval("SUM(A1:A10)=1"), b(true));
    }

    #[test]
    fn conditional_sums() {
        let g = sales();
        assert_eq!(g.eval("SUMIF(A2:A5, \"apple\", B2:B5)"), n(10.0));
        assert_eq!(g.eval("SUMIF(A2:A5, \"apple*\", B2:B5)"), n(12.0));
        assert_eq!(g.eval("SUMIF(A2:A5, \"?anana\", B2)"), n(5.0));
        assert_eq!(g.eval("SUMIF(B2:B5, \">=5\")"), n(15.0));
        assert_eq!(g.eval("SUMIF(B2:B5, \"\", C2:C5)"), n(4.0));
        assert_eq!(g.eval("SUMIF(B2:B5, \"<>\", C2:C5)"), n(3.75));
        assert_eq!(g.eval("SUMIFS(C2:C5, A2:A5, \"*a*\", B2:B5, \">3\")"), n(0.75));
        assert_eq!(g.eval("SUMIFS(C2:C5, A2:A4, \"*\")"), err(ErrorKind::Value));
        assert_eq!(g.eval("SUMIFS(C:C, A:A, \"cherry\")"), n(4.0));
    }

    #[test]
    fn rounding() {
        let g = Grid::default();
        for (src, want) in [
            ("ROUND(2.675, 2)", 2.68),
            ("ROUND(-2.5, 0)", -3.0),
            ("ROUND(1234.5, -2)", 1200.0),
            ("ROUNDUP(3.14159, 3)", 3.142),
            ("ROUNDUP(-3.14159, 1)", -3.2),
            ("ROUNDDOWN(-3.14159, 1)", -3.1),
            ("ROUNDUP(0.1+0.2, 1)", 0.3),
            ("TRUNC(-8.9)", -8.0),
            ("TRUNC(8.95, 1)", 8.9),
            ("INT(-8.9)", -9.0),
            ("MROUND(10, 3)", 9.0),
            ("MROUND(-10, -3)", -9.0),
            ("MROUND(1.3, 0.2)", 1.4),
            ("CEILING(2.5, 1)", 3.0),
            ("CEILING(-2.5, -2)", -4.0),
            ("CEILING(-2.5, 2)", -2.0),
            ("CEILING(0.3, 0.1)", 0.3),
            ("FLOOR(0.3, 0.1)", 0.3),
            ("FLOOR(-2.5, 2)", -4.0),
            ("CEILING.MATH(-5.5, 2, -1)", -6.0),
            ("CEILING.MATH(-5.5, 2)", -4.0),
            ("FLOOR.MATH(-5.5, 2, 1)", -4.0),
            ("FLOOR.PRECISE(-3.2, -1)", -4.0),
            ("EVEN(1.5)", 2.0),
            ("EVEN(-1)", -2.0),
            ("ODD(2)", 3.0),
            ("ODD(0)", 1.0),
            ("MOD(-3, 2)", 1.0),
            ("MOD(3, -2)", -1.0),
            ("MOD(5.5, 1)", 0.5),
            ("QUOTIENT(-7, 2)", -3.0),
        ] {
            assert_eq!(g.eval(src), n(want), "{}", src);
        }
        assert_eq!(g.eval("MROUND(5, -2)"), err(ErrorKind::Num));
        assert_eq!(g.eval("CEILING(2.5, -1)"), err(ErrorKind::Num));
        assert_eq!(g.eval("MOD(1, 0)"), err(ErrorKind::Div0));
    }

    #[test]
    fn powers_logs_trig() {
        let g = Grid::default();
        assert_eq!(g.eval("POWER(-8, 1/3)"), n(-2.0));
        assert_eq!(g.eval("SQRT(-1)"), err(ErrorKind::Num));
        assert_eq!(g.eval("LOG(8, 2)"), n(3.0));
        assert_eq!(g.eval("LOG(100)"), n(2.0));
        assert_eq!(g.eval("LN(0)"), err(ErrorKind::Num));
        close(g.eval("SIN(PI()/6)"), 0.5);
        close(g.eval("DEGREES(ATAN2(1, 1))"), 45.0);
        close(g.eval("ACOT(1)"), std::f64::consts::FRAC_PI_4);
        assert_eq!(g.eval("ATAN2(0, 0)"), err(ErrorKind::Div0));
    }

    #[test]
    fn combinatorics_and_bases() {
        let g = Grid::default();
        assert_eq!(g.eval("FACT(5)"), n(120.0));
        assert_eq!(g.eval("FACT(-1)"), err(ErrorKind::Num));
        assert_eq!(g.eval("FACTDOUBLE(7)"), n(105.0));
        assert_eq!(g.eval("COMBIN(8, 2)"), n(28.0));
        assert_eq!(g.eval("COMBINA(4, 3)"), n(20.0));
        assert_eq!(g.eval("PERMUT(100, 3)"), n(970200.0));
        assert_eq!(g.eval("PERMUTATIONA(3, 2)"), n(9.0));
        assert_eq!(g.eval("MULTINOMIAL(2, 3, 4)"), n(1260.0));
        assert_eq!(g.eval("GCD(24, 36, 48)"), n(12.0));
        assert_eq!(g.eval("LCM(4, 6)"), n(12.0));
        assert_eq!(g.eval("ROMAN(1999)"), t("MCMXCIX"));
        assert_eq!(g.eval("ARABIC(\"mcmxcix\")"), n(1999.0));
        assert_eq!(g.eval("BASE(255, 16, 4)"), t("00FF"));
        assert_eq!(g.eval("DECIMAL(\"ff\", 16)"), n(255.0));
        assert_eq!(g.eval("DECIMAL(\"2\", 2)"), err(ErrorKind::Num));
    }

    #[test]
    fn arrays_and_matrices() {
        let g = Grid::default();
        assert_eq!(g.eval_rows("SEQUENCE(2, 3, 0, 5)"), vec![vec![n(0.0), n(5.0), n(10.0)], vec![n(15.0), n(20.0), n(25.0)]]);
        assert_eq!(g.eval_rows("SEQUENCE(3, 1, 0.1, 0.1)"), vec![vec![n(0.1)], vec![n(0.2)], vec![n(0.3)]]);
        assert_eq!(g.eval("SEQUENCE(0)"), err(ErrorKind::Calc));
        assert_eq!(g.eval("SEQUENCE(100000, 100000)"), err(ErrorKind::Num));
        assert_eq!(g.eval_rows("MMULT({1,2;3,4}, {5;6})"), vec![vec![n(17.0)], vec![n(39.0)]]);
        assert_eq!(g.eval("MMULT({1,2}, {1,2})"), err(ErrorKind::Value));
        assert_eq!(g.eval("MDETERM({1,2;3,4})"), n(-2.0));
        assert_eq!(g.eval_rows("MINVERSE({4,7;2,6})"), vec![vec![n(0.6), n(-0.7)], vec![n(-0.2), n(0.4)]]);
        assert_eq!(g.eval("MINVERSE({1,2;2,4})"), err(ErrorKind::Num));
        assert_eq!(g.eval_rows("MUNIT(2)"), vec![vec![n(1.0), n(0.0)], vec![n(0.0), n(1.0)]]);
        let r = g.eval_rows("RANDARRAY(20, 1, 5, 10, TRUE)");
        assert!(r.iter().all(|row| matches!(row[0], Value::Number(x) if (5.0..=10.0).contains(&x) && x.fract() == 0.0)));
        assert!(matches!(g.eval("RANDBETWEEN(1, 6)"), Value::Number(x) if (1.0..=6.0).contains(&x)));
    }
}
