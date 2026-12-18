//! Financial functions: time value of money, cash-flow analysis,
//! depreciation and interest-rate conversion. Signs follow Excel: money
//! paid out is negative, money received positive.

use crate::formula::eval::{to_number, Val};
use crate::formula::functions::{done, each_value, lift, num, Args, R};
use crate::formula::value::{ErrorKind, Value};

pub(super) const NAMES: &[&str] = &[
    "PMT", "PPMT", "IPMT", "FV", "PV", "NPER", "RATE", "NPV", "XNPV", "IRR", "XIRR", "MIRR", "SLN", "SYD", "DB", "DDB",
    "VDB", "EFFECT", "NOMINAL", "CUMIPMT", "CUMPRINC", "PDURATION", "RRI", "FVSCHEDULE", "ISPMT", "DOLLARDE",
    "DOLLARFR",
];

pub(super) fn call(name: &str, a: &Args) -> Option<Val> {
    Some(match name {
        "PMT" => lift(a, 3, 5, |s| num(pmt(s.num(0)?, s.num(1)?, s.num(2)?, s.num_or(3, 0.0)?, kind(s.num_or(4, 0.0)?))?)),
        "FV" => lift(a, 3, 5, |s| num(fv(s.num(0)?, s.num(1)?, s.num(2)?, s.num_or(3, 0.0)?, kind(s.num_or(4, 0.0)?)))),
        "PV" => lift(a, 3, 5, |s| num(pv(s.num(0)?, s.num(1)?, s.num(2)?, s.num_or(3, 0.0)?, kind(s.num_or(4, 0.0)?)))),
        "NPER" => lift(a, 3, 5, |s| {
            let (r, p, v, f, t) = (s.num(0)?, s.num(1)?, s.num(2)?, s.num_or(3, 0.0)?, kind(s.num_or(4, 0.0)?));
            if r == 0.0 {
                if p == 0.0 {
                    return Err(ErrorKind::Num);
                }
                return num(-(v + f) / p);
            }
            let q = p * (1.0 + r * t);
            num(((q - f * r) / (q + v * r)).ln() / (1.0 + r).ln())
        }),
        "IPMT" => lift(a, 4, 6, |s| {
            num(ipmt(s.num(0)?, s.num(1)?, s.num(2)?, s.num(3)?, s.num_or(4, 0.0)?, kind(s.num_or(5, 0.0)?))?)
        }),
        "PPMT" => lift(a, 4, 6, |s| {
            let (r, per, n, v, f, t) = (s.num(0)?, s.num(1)?, s.num(2)?, s.num(3)?, s.num_or(4, 0.0)?, kind(s.num_or(5, 0.0)?));
            num(pmt(r, n, v, f, t)? - ipmt(r, per, n, v, f, t)?)
        }),
        "RATE" => lift(a, 3, 6, |s| {
            let (n, p, v, f, t) = (s.num(0)?, s.num(1)?, s.num(2)?, s.num_or(3, 0.0)?, kind(s.num_or(4, 0.0)?));
            let guess = s.num_or(5, 0.1)?;
            num(rate(n, p, v, f, t, guess)?)
        }),
        "NPV" => done(npv(a)),
        "XNPV" => done(xnpv(a)),
        "IRR" => done(irr(a)),
        "XIRR" => done(xirr(a)),
        "MIRR" => done(mirr(a)),
        "SLN" => lift(a, 3, 3, |s| {
            let life = s.num(2)?;
            if life == 0.0 { Err(ErrorKind::Div0) } else { num((s.num(0)? - s.num(1)?) / life) }
        }),
        "SYD" => lift(a, 4, 4, |s| {
            let (cost, salvage, life, per) = (s.num(0)?, s.num(1)?, s.num(2)?, s.num(3)?);
            if life <= 0.0 || per <= 0.0 || per > life {
                return Err(ErrorKind::Num);
            }
            num((cost - salvage) * (life - per + 1.0) * 2.0 / (life * (life + 1.0)))
        }),
        "DB" => lift(a, 4, 5, |s| db(s.num(0)?, s.num(1)?, s.num(2)?, s.num(3)?, s.num_or(4, 12.0)?)),
        "DDB" => lift(a, 4, 5, |s| {
            let (cost, salvage, life, per, factor) = (s.num(0)?, s.num(1)?, s.num(2)?, s.num(3)?, s.num_or(4, 2.0)?);
            if cost < 0.0 || salvage < 0.0 || life <= 0.0 || per <= 0.0 || per > life || factor <= 0.0 {
                return Err(ErrorKind::Num);
            }
            let schedule = declining(cost, salvage, life, factor, true);
            num(schedule.get(per.ceil() as usize - 1).copied().unwrap_or(0.0))
        }),
        "VDB" => lift(a, 5, 7, |s| {
            let (cost, salvage, life, start, end) = (s.num(0)?, s.num(1)?, s.num(2)?, s.num(3)?, s.num(4)?);
            let factor = s.num_or(5, 2.0)?;
            let no_switch = s.bool_or(6, false)?;
            if cost < 0.0 || salvage < 0.0 || life <= 0.0 || start < 0.0 || end < start || end > life || factor <= 0.0 {
                return Err(ErrorKind::Num);
            }
            let schedule = declining(cost, salvage, life, factor, no_switch);
            // Fractional periods take their share of the period's depreciation.
            let mut total = 0.0;
            for (i, d) in schedule.iter().enumerate() {
                let (p0, p1) = (i as f64, i as f64 + 1.0);
                let overlap = (end.min(p1) - start.max(p0)).max(0.0);
                total += d * overlap;
            }
            num(total)
        }),
        "EFFECT" => lift(a, 2, 2, |s| {
            let (r, p) = (s.num(0)?, s.num(1)?.trunc());
            if r <= 0.0 || p < 1.0 { Err(ErrorKind::Num) } else { num((1.0 + r / p).powf(p) - 1.0) }
        }),
        "NOMINAL" => lift(a, 2, 2, |s| {
            let (r, p) = (s.num(0)?, s.num(1)?.trunc());
            if r <= 0.0 || p < 1.0 { Err(ErrorKind::Num) } else { num(p * ((1.0 + r).powf(1.0 / p) - 1.0)) }
        }),
        "CUMIPMT" => lift(a, 6, 6, |s| cumulative(s.num(0)?, s.num(1)?, s.num(2)?, s.num(3)?, s.num(4)?, s.num(5)?, true)),
        "CUMPRINC" => lift(a, 6, 6, |s| cumulative(s.num(0)?, s.num(1)?, s.num(2)?, s.num(3)?, s.num(4)?, s.num(5)?, false)),
        "PDURATION" => lift(a, 3, 3, |s| {
            let (r, p, f) = (s.num(0)?, s.num(1)?, s.num(2)?);
            if r <= 0.0 || p <= 0.0 || f <= 0.0 { Err(ErrorKind::Num) } else { num((f.ln() - p.ln()) / (1.0 + r).ln()) }
        }),
        "RRI" => lift(a, 3, 3, |s| {
            let (n, p, f) = (s.num(0)?, s.num(1)?, s.num(2)?);
            if n <= 0.0 || p == 0.0 { Err(ErrorKind::Num) } else { num((f / p).powf(1.0 / n) - 1.0) }
        }),
        "FVSCHEDULE" => done(fvschedule(a)),
        "ISPMT" => lift(a, 4, 4, |s| {
            let (r, per, n, v) = (s.num(0)?, s.num(1)?, s.num(2)?, s.num(3)?);
            if n == 0.0 { Err(ErrorKind::Div0) } else { num(v * r * (per / n - 1.0)) }
        }),
        "DOLLARDE" => lift(a, 2, 2, |s| {
            let (x, f) = (s.num(0)?, s.num(1)?.trunc());
            if f < 0.0 {
                return Err(ErrorKind::Num);
            }
            if f == 0.0 {
                return Err(ErrorKind::Div0);
            }
            let scale = 10f64.powf(f.log10().ceil());
            num(x.trunc() + x.fract() * scale / f)
        }),
        "DOLLARFR" => lift(a, 2, 2, |s| {
            let (x, f) = (s.num(0)?, s.num(1)?.trunc());
            if f < 0.0 {
                return Err(ErrorKind::Num);
            }
            if f == 0.0 {
                return Err(ErrorKind::Div0);
            }
            let scale = 10f64.powf(f.log10().ceil());
            num(x.trunc() + x.fract() * f / scale)
        }),
        _ => return None,
    })
}

/// Payment timing: 0 at the end of each period, 1 at the start.
fn kind(t: f64) -> f64 {
    if t != 0.0 { 1.0 } else { 0.0 }
}

fn fv(r: f64, n: f64, p: f64, v: f64, t: f64) -> f64 {
    if r == 0.0 {
        return -(v + p * n);
    }
    let g = (1.0 + r).powf(n);
    -(v * g + p * (1.0 + r * t) * (g - 1.0) / r)
}

fn pv(r: f64, n: f64, p: f64, f: f64, t: f64) -> f64 {
    if r == 0.0 {
        return -(f + p * n);
    }
    let g = (1.0 + r).powf(n);
    -(f + p * (1.0 + r * t) * (g - 1.0) / r) / g
}

fn pmt(r: f64, n: f64, v: f64, f: f64, t: f64) -> R<f64> {
    if n == 0.0 {
        return Err(ErrorKind::Num);
    }
    if r == 0.0 {
        return Ok(-(v + f) / n);
    }
    let g = (1.0 + r).powf(n);
    Ok(-(r * (v * g + f)) / ((1.0 + r * t) * (g - 1.0)))
}

fn ipmt(r: f64, per: f64, n: f64, v: f64, f: f64, t: f64) -> R<f64> {
    if per < 1.0 || per > n {
        return Err(ErrorKind::Num);
    }
    let p = pmt(r, n, v, f, t)?;
    if t == 1.0 {
        if per == 1.0 {
            return Ok(0.0);
        }
        return Ok((fv(r, per - 2.0, p, v, 1.0) - p) * r);
    }
    Ok(fv(r, per - 1.0, p, v, 0.0) * r)
}

fn cumulative(r: f64, n: f64, v: f64, start: f64, end: f64, t: f64, interest: bool) -> R<Value> {
    let (start, end) = (start.trunc(), end.trunc());
    if r <= 0.0 || n <= 0.0 || v <= 0.0 || start < 1.0 || end < start || end > n || (t != 0.0 && t != 1.0) {
        return Err(ErrorKind::Num);
    }
    let p = pmt(r, n, v, 0.0, t)?;
    let periods = end - start + 1.0;
    if periods > LOOP_LIMIT {
        // Too many periods to add one by one (past 2^53 `per += 1` would
        // never end): sum the geometric series instead.
        let i = cumulative_interest(r, v, p, start, end, t);
        return num(if interest { i } else { p * periods - i });
    }
    let mut total = 0.0;
    let mut per = start;
    while per <= end {
        let i = ipmt(r, per, n, v, 0.0, t)?;
        total += if interest { i } else { p - i };
        per += 1.0;
    }
    num(total)
}

/// Above this many periods, `cumulative` uses the closed form.
const LOOP_LIMIT: f64 = 1e6;

/// The interest paid in periods `start..=end`, in closed form: the sum of
/// what `ipmt` gives for each period (r > 0).
fn cumulative_interest(r: f64, v: f64, p: f64, start: f64, end: f64, t: f64) -> f64 {
    let g = 1.0 + r;
    // g^a + g^(a+1) + … + g^(a+m-1)
    let geo = |a: f64, m: f64| g.powf(a) * (g.powf(m) - 1.0) / r;
    if t == 1.0 {
        // Period 1 has no interest; period k pays r·(fv(k-2) − p).
        let first = start.max(2.0);
        let m = (end - first + 1.0).max(0.0);
        -((r * v + p * g) * geo(first - 2.0, m) - p * m)
    } else {
        // Period k pays r·fv(k-1).
        let m = end - start + 1.0;
        -((r * v + p) * geo(start - 1.0, m) - p * m)
    }
}

/// Solve f(x) = 0 by Newton's method from `guess`, falling back to
/// bisection over a bracket when Newton does not converge.
fn solve(f: &dyn Fn(f64) -> f64, guess: f64) -> R<f64> {
    let mut x = guess;
    for _ in 0..100 {
        let y = f(x);
        if !y.is_finite() {
            break;
        }
        if y.abs() < 1e-10 {
            return Ok(x);
        }
        let h = 1e-7 * x.abs().max(1e-3);
        let d = (f(x + h) - f(x - h)) / (2.0 * h);
        if d == 0.0 || !d.is_finite() {
            break;
        }
        let next = x - y / d;
        if (next - x).abs() < 1e-12 * x.abs().max(1.0) {
            return if f(next).abs() < 1e-6 { Ok(next) } else { Err(ErrorKind::Num) };
        }
        x = next;
        if x <= -1.0 {
            x = (guess - 1.0) / 2.0;
        }
    }
    // Bisection: scan for a sign change on (-1, 10].
    let mut lo = -0.999_999;
    let mut prev = f(lo);
    let mut step = 0.01;
    let mut hi = lo + step;
    while hi <= 10.0 {
        let cur = f(hi);
        if prev.is_finite() && cur.is_finite() && prev.signum() != cur.signum() {
            for _ in 0..200 {
                let mid = 0.5 * (lo + hi);
                let fm = f(mid);
                if fm.signum() == prev.signum() {
                    lo = mid;
                    prev = fm;
                } else {
                    hi = mid;
                }
            }
            return Ok(0.5 * (lo + hi));
        }
        lo = hi;
        prev = cur;
        step *= 1.1;
        hi += step;
    }
    Err(ErrorKind::Num)
}

fn rate(n: f64, p: f64, v: f64, f: f64, t: f64, guess: f64) -> R<f64> {
    if n <= 0.0 {
        return Err(ErrorKind::Num);
    }
    let g = |r: f64| {
        if r.abs() < 1e-12 {
            v + p * n + f
        } else {
            let q = (1.0 + r).powf(n);
            v * q + p * (1.0 + r * t) * (q - 1.0) / r + f
        }
    };
    solve(&g, guess)
}

/// Numbers of the arguments in `range` (cells with text or blanks are skipped).
fn flows(a: &Args, range: std::ops::Range<usize>) -> R<Vec<f64>> {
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

fn npv(a: &Args) -> R<Value> {
    a.arity(2, 255)?;
    let r = a.num(0)?;
    if r == -1.0 {
        return Err(ErrorKind::Div0);
    }
    let v = flows(a, 1..a.len())?;
    num(v.iter().enumerate().map(|(i, x)| x / (1.0 + r).powi(i as i32 + 1)).sum())
}

/// Cash flows and their dates, for XNPV/XIRR.
fn dated(a: &Args, vi: usize, di: usize) -> R<(Vec<f64>, Vec<f64>)> {
    let v = a.array(vi)?;
    let d = a.array(di)?;
    if v.len() != d.len() {
        return Err(ErrorKind::Num);
    }
    let vals: Vec<f64> = v.values().iter().map(to_number).collect::<R<_>>()?;
    let dates: Vec<f64> = d.values().iter().map(|x| to_number(x).map(f64::trunc)).collect::<R<_>>()?;
    if dates.iter().any(|&x| x < dates[0]) {
        return Err(ErrorKind::Num);
    }
    Ok((vals, dates))
}

fn xnpv_of(r: f64, v: &[f64], d: &[f64]) -> f64 {
    v.iter().zip(d).map(|(x, t)| x / (1.0 + r).powf((t - d[0]) / 365.0)).sum()
}

fn xnpv(a: &Args) -> R<Value> {
    a.arity(3, 3)?;
    let r = a.num(0)?;
    let (v, d) = dated(a, 1, 2)?;
    if r <= -1.0 {
        return Err(ErrorKind::Num);
    }
    num(xnpv_of(r, &v, &d))
}

fn has_sign_change(v: &[f64]) -> bool {
    v.iter().any(|&x| x > 0.0) && v.iter().any(|&x| x < 0.0)
}

fn irr(a: &Args) -> R<Value> {
    a.arity(1, 2)?;
    let v = flows(a, 0..1)?;
    let guess = a.num_or(1, 0.1)?;
    if !has_sign_change(&v) {
        return Err(ErrorKind::Num);
    }
    let f = |r: f64| v.iter().enumerate().map(|(i, x)| x / (1.0 + r).powi(i as i32)).sum::<f64>();
    num(solve(&f, guess)?)
}

fn xirr(a: &Args) -> R<Value> {
    a.arity(2, 3)?;
    let (v, d) = dated(a, 0, 1)?;
    let guess = a.num_or(2, 0.1)?;
    if !has_sign_change(&v) {
        return Err(ErrorKind::Num);
    }
    num(solve(&|r| xnpv_of(r, &v, &d), guess)?)
}

fn mirr(a: &Args) -> R<Value> {
    a.arity(3, 3)?;
    let v = flows(a, 0..1)?;
    let fr = a.num(1)?;
    let rr = a.num(2)?;
    let n = v.len() as f64;
    if !has_sign_change(&v) {
        return Err(ErrorKind::Div0);
    }
    let pos: f64 = v.iter().enumerate().filter(|(_, x)| **x > 0.0).map(|(i, x)| x / (1.0 + rr).powi(i as i32)).sum();
    let neg: f64 = v.iter().enumerate().filter(|(_, x)| **x < 0.0).map(|(i, x)| x / (1.0 + fr).powi(i as i32)).sum();
    num((-pos * (1.0 + rr).powf(n - 1.0) / neg).powf(1.0 / (n - 1.0)) - 1.0)
}

fn db(cost: f64, salvage: f64, life: f64, period: f64, month: f64) -> R<Value> {
    let (life, period, month) = (life.trunc(), period.trunc(), month.trunc());
    if cost < 0.0 || salvage < 0.0 || life <= 0.0 || period <= 0.0 || !(1.0..=12.0).contains(&month) || period > life + 1.0 {
        return Err(ErrorKind::Num);
    }
    if cost == 0.0 {
        return num(0.0);
    }
    let rate = crate::formula::value::round_half_away(1.0 - (salvage / cost).powf(1.0 / life), 3);
    let mut total = cost * rate * month / 12.0;
    if period == 1.0 {
        return num(total);
    }
    let mut dep = 0.0;
    for p in 2..=period as u32 {
        dep = if f64::from(p) == life + 1.0 { (cost - total) * rate * (12.0 - month) / 12.0 } else { (cost - total) * rate };
        total += dep;
    }
    num(dep)
}

/// Declining-balance depreciation for each whole period; with `no_switch`
/// false it moves to straight line once that gives more.
fn declining(cost: f64, salvage: f64, life: f64, factor: f64, no_switch: bool) -> Vec<f64> {
    let periods = life.ceil() as usize;
    let mut book = cost;
    let mut out = Vec::with_capacity(periods);
    for i in 0..periods {
        let ddb = book * (factor / life).min(1.0);
        let remaining = life - i as f64;
        let sl = if remaining > 0.0 { (book - salvage) / remaining } else { 0.0 };
        let mut d = if !no_switch && sl > ddb { sl } else { ddb };
        d = d.min(book - salvage).max(0.0);
        book -= d;
        out.push(d);
    }
    out
}

fn fvschedule(a: &Args) -> R<Value> {
    a.arity(2, 2)?;
    let mut x = a.num(0)?;
    for v in a.array(1)?.values() {
        x *= 1.0 + to_number(v)?;
    }
    num(x)
}

#[cfg(test)]
mod tests {
    use crate::formula::functions::testing::*;

    #[test]
    fn time_value_of_money() {
        let g = Grid::default();
        close(g.eval("PMT(0.08/12, 10, 10000)"), -1_037.032_089_726_3);
        close(g.eval("PMT(0.08/12, 10, 10000, 0, 1)"), -1_030.164_327_542_7);
        assert_eq!(g.eval("PMT(0, 10, 1000)"), n(-100.0));
        close(g.eval("FV(0.06/12, 10, -200, -500, 1)"), 2_581.403_374_480_5);
        close(g.eval("PV(0.08/12, 12*20, 500)"), -59_777.145_851_187_8);
        close(g.eval("NPER(0.12/12, -100, -1000, 10000, 1)"), 59.673_865_674_3);
        close(g.eval("IPMT(0.1/12, 1, 36, 8000)"), -66.666_666_666_7);
        close(g.eval("IPMT(0.1, 3, 3, 8000)"), -292.447_129_909_4);
        close(g.eval("PPMT(0.1/12, 1, 24, 2000)"), -75.623_186_008_9);
        close(g.eval("RATE(48, -200, 8000)"), 0.007_701_472_5);
        close(g.eval("CUMIPMT(0.09/12, 360, 125000, 13, 24, 0)"), -11_135.232_130_750_9);
        close(g.eval("CUMPRINC(0.09/12, 360, 125000, 13, 24, 0)"), -934.107_123_420_9);
        close(g.eval("EFFECT(0.0525, 4)"), 0.053_542_667_370_4);
        close(g.eval("NOMINAL(0.053543, 4)"), 0.052_500_319_8);
        close(g.eval("PDURATION(0.025, 2000, 2200)"), 3.859_866_162_5);
        close(g.eval("RRI(96, 10000, 11000)"), 1.1f64.powf(1.0 / 96.0) - 1.0);
        close(g.eval("FVSCHEDULE(1, {0.09,0.11,0.1})"), 1.330_89);
        assert_eq!(g.eval("ISPMT(0.1/12, 1, 36, 8000000)"), n(-64814.81481481482));
        assert_eq!(g.eval("DOLLARDE(1.02, 16)"), n(1.125));
        assert_eq!(g.eval("DOLLARFR(1.125, 16)"), n(1.02));
    }

    #[test]
    fn cash_flows() {
        let g = Grid::with(&[
            ("A1", n(-70000.0)),
            ("A2", n(12000.0)),
            ("A3", n(15000.0)),
            ("A4", n(18000.0)),
            ("A5", n(21000.0)),
            ("A6", n(26000.0)),
            ("B1", n(-10000.0)),
            ("B2", n(2750.0)),
            ("B3", n(4250.0)),
            ("B4", n(3250.0)),
            ("B5", n(2750.0)),
            ("C1", n(39448.0)),
            ("C2", n(39508.0)),
            ("C3", n(39751.0)),
            ("C4", n(39859.0)),
            ("C5", n(39904.0)),
        ]);
        close(g.eval("IRR(A1:A6)"), 0.086_630_948_036_7);
        close(g.eval("IRR(A1:A3, -0.1)"), -0.443_506_941_334_6);
        close(g.eval("NPV(0.1, A2:A6) + A1"), -2_683.311_497_600_15);
        close(g.eval("XNPV(0.09, B1:B5, C1:C5)"), 2_086.647_602_031_6);
        close(g.eval("XIRR(B1:B5, C1:C5)"), 0.373_362_533_518_831);
        close(g.eval("MIRR(A1:A6, 0.1, 0.12)"), 0.098_669_107_337_150_2);
        assert_eq!(g.eval("IRR({1,2,3})"), err(ErrorKind::Num));
    }

    #[test]
    fn depreciation() {
        let g = Grid::default();
        assert_eq!(g.eval("SLN(30000, 7500, 10)"), n(2250.0));
        close(g.eval("SYD(30000, 7500, 10, 10)"), 409.090_909_090_909);
        close(g.eval("DB(1000000, 100000, 6, 1, 7)"), 186_083.333_333_333);
        close(g.eval("DB(1000000, 100000, 6, 2, 7)"), 259_639.416_666_667);
        close(g.eval("DB(1000000, 100000, 6, 7, 7)"), 15_845.098_473_848);
        close(g.eval("DDB(2400, 300, 10*365, 1)"), 1.315_068_493);
        close(g.eval("DDB(2400, 300, 10, 1, 2)"), 480.0);
        close(g.eval("DDB(2400, 300, 10, 10)"), 22.122_547_2);
        close(g.eval("VDB(2400, 300, 10, 0, 1)"), 480.0);
        close(g.eval("VDB(2400, 300, 120, 0, 1)"), 40.0);
        close(g.eval("VDB(2400, 300, 120, 6, 18)"), 396.306_053_264_5);
        close(g.eval("VDB(2400, 300, 120, 6, 18, 1.5)"), 311.808_936_658_7);
        close(g.eval("VDB(2400, 300, 10, 0, 0.875, 1.5)"), 315.0);
    }

    #[test]
    fn cumulative_closed_form_matches_period_sums() {
        for t in [0.0, 1.0] {
            for (start, end) in [(1.0, 1.0), (1.0, 360.0), (13.0, 24.0), (2.0, 2.0), (100.0, 250.0)] {
                let (r, n, v) = (0.09 / 12.0, 360.0, 125_000.0);
                let p = super::pmt(r, n, v, 0.0, t).unwrap();
                let mut looped = 0.0;
                let mut per = start;
                while per <= end {
                    looped += super::ipmt(r, per, n, v, 0.0, t).unwrap();
                    per += 1.0;
                }
                let closed = super::cumulative_interest(r, v, p, start, end, t);
                assert!((closed - looped).abs() <= 1e-9 * looped.abs().max(1.0), "t={t} {start}..{end}: {closed} vs {looped}");
            }
        }
    }

    #[test]
    fn huge_period_counts_finish() {
        // Past 2^53 adding 1 to the period no longer changes it.
        // The growth factor overflows there, so any answer will do: it must return.
        let g = Grid::default();
        g.eval("CUMIPMT(0.01, 1E+17, 1000, 1, 1E+17, 0)");
        g.eval("CUMPRINC(0.01, 1E+17, 1000, 1, 1E+17, 1)");
        // Over a whole loan the principal repaid is the amount borrowed.
        close(g.eval("CUMPRINC(1E-9, 1E+8, 1000, 1, 1E+8, 0)"), -1000.0);
        close(g.eval("CUMPRINC(1E-9, 1E+8, 1000, 1, 1E+8, 1)"), -1000.0);
    }
}
