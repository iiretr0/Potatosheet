//! Statistical functions: averages, counts, spread, percentiles and ranks,
//! regression, conditional aggregates (the *IFS family), SUBTOTAL and
//! AGGREGATE, and probability distributions.

use std::sync::Arc;

use crate::formula::eval::{numbers_equal, to_number, RowState, Val};
use crate::formula::functions::criteria::{conditions, range_data, Criteria};
use crate::formula::functions::{
    arr, array_numbers, column, done, done_val, each_value, lift, num, numbers, numbers_a, paired, Args, Sum, R,
};
use crate::formula::special::{
    beta_inc, chisq_cdf, erf, erfc, f_cdf, gamma, gamma_p, invert, invert_real, ln_gamma, norm_cdf, norm_inv, norm_pdf,
    t_cdf, t_pdf,
};
use crate::formula::value::{round_significant, Array, ErrorKind, Value};

pub(super) const NAMES: &[&str] = &[
    "AVERAGE", "AVERAGEA", "AVERAGEIF", "AVERAGEIFS", "COUNT", "COUNTA", "COUNTBLANK", "COUNTIF", "COUNTIFS", "MIN",
    "MAX", "MINA", "MAXA", "MINIFS", "MAXIFS", "MEDIAN", "MODE.SNGL", "MODE.MULT", "LARGE", "SMALL", "RANK.EQ",
    "RANK.AVG", "PERCENTILE.INC", "PERCENTILE.EXC", "QUARTILE.INC", "QUARTILE.EXC", "PERCENTRANK.INC",
    "PERCENTRANK.EXC", "STDEV.S", "STDEV.P", "STDEVA", "STDEVPA", "VAR.S", "VAR.P", "VARA", "VARPA", "AVEDEV",
    "DEVSQ", "GEOMEAN", "HARMEAN", "TRIMMEAN", "CORREL", "PEARSON", "RSQ", "COVARIANCE.P", "COVARIANCE.S", "SLOPE",
    "INTERCEPT", "STEYX", "FORECAST.LINEAR", "TREND", "GROWTH", "LINEST", "LOGEST", "SKEW", "SKEW.P", "KURT",
    "STANDARDIZE", "FISHER", "FISHERINV", "FREQUENCY", "PROB", "SUBTOTAL", "AGGREGATE", "NORM.DIST", "NORM.INV",
    "NORM.S.DIST", "NORM.S.INV", "NORMSDIST", "LOGNORM.DIST", "LOGNORM.INV", "EXPON.DIST", "POISSON.DIST",
    "BINOM.DIST", "BINOM.DIST.RANGE", "BINOM.INV", "NEGBINOM.DIST", "HYPGEOM.DIST", "GAMMA", "GAMMALN", "GAMMA.DIST",
    "GAMMA.INV", "BETA.DIST", "BETA.INV", "CHISQ.DIST", "CHISQ.DIST.RT", "CHISQ.INV", "CHISQ.INV.RT", "CHISQ.TEST",
    "T.DIST", "T.DIST.2T", "T.DIST.RT", "T.INV", "T.INV.2T", "T.TEST", "TDIST", "F.DIST", "F.DIST.RT", "F.INV",
    "F.INV.RT", "F.TEST", "Z.TEST", "WEIBULL.DIST", "CONFIDENCE.NORM", "CONFIDENCE.T", "PHI", "GAUSS", "ERF", "ERFC",
];

pub(super) fn call(name: &str, a: &Args) -> Option<Val> {
    Some(match name {
        "AVERAGE" => done(stat(a, mean)),
        "AVERAGEA" => done(stat_a(a, mean)),
        "COUNT" => done(count(a)),
        "COUNTA" => done(counta(a)),
        "COUNTBLANK" => done(countblank(a)),
        "COUNTIF" => done_val(countif(a)),
        "COUNTIFS" => done(countifs(a)),
        "AVERAGEIF" => done(averageif(a)),
        "AVERAGEIFS" => done(ifs_values(a).and_then(|xs| num(mean(&xs)?))),
        "MINIFS" => done(ifs_values(a).and_then(|xs| Ok(xs.iter().copied().fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.min(x)))).unwrap_or(0.0)).and_then(num))),
        "MAXIFS" => done(ifs_values(a).and_then(|xs| Ok(xs.iter().copied().fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x)))).unwrap_or(0.0)).and_then(num))),
        "MIN" => done(stat(a, |xs| Ok(xs.iter().copied().reduce(f64::min).unwrap_or(0.0)))),
        "MAX" => done(stat(a, |xs| Ok(xs.iter().copied().reduce(f64::max).unwrap_or(0.0)))),
        "MINA" => done(stat_a(a, |xs| Ok(xs.iter().copied().reduce(f64::min).unwrap_or(0.0)))),
        "MAXA" => done(stat_a(a, |xs| Ok(xs.iter().copied().reduce(f64::max).unwrap_or(0.0)))),
        "MEDIAN" => done(stat(a, |xs| percentile_inc(xs, 0.5))),
        "MODE.SNGL" => done(stat(a, |xs| modes(xs).first().copied().ok_or(ErrorKind::NA))),
        "MODE.MULT" => done_val(mode_mult(a)),
        "LARGE" => nth(a, true),
        "SMALL" => nth(a, false),
        "RANK.EQ" => done(rank(a, false)),
        "RANK.AVG" => done(rank(a, true)),
        "PERCENTILE.INC" => quantile(a, 1.0, percentile_inc),
        "PERCENTILE.EXC" => quantile(a, 1.0, percentile_exc),
        "QUARTILE.INC" => quantile(a, 4.0, |xs, q| if q.fract() != 0.0 && q * 4.0 != (q * 4.0).trunc() { Err(ErrorKind::Num) } else { percentile_inc(xs, q) }),
        "QUARTILE.EXC" => quantile(a, 4.0, |xs, q| if q <= 0.0 || q >= 1.0 { Err(ErrorKind::Num) } else { percentile_exc(xs, q) }),
        "PERCENTRANK.INC" => done(percentrank(a, false)),
        "PERCENTRANK.EXC" => done(percentrank(a, true)),
        "STDEV.S" => done(stat(a, |xs| var(xs, true).map(f64::sqrt))),
        "STDEV.P" => done(stat(a, |xs| var(xs, false).map(f64::sqrt))),
        "STDEVA" => done(stat_a(a, |xs| var(xs, true).map(f64::sqrt))),
        "STDEVPA" => done(stat_a(a, |xs| var(xs, false).map(f64::sqrt))),
        "VAR.S" => done(stat(a, |xs| var(xs, true))),
        "VAR.P" => done(stat(a, |xs| var(xs, false))),
        "VARA" => done(stat_a(a, |xs| var(xs, true))),
        "VARPA" => done(stat_a(a, |xs| var(xs, false))),
        "AVEDEV" => done(stat(a, |xs| {
            let m = mean(xs)?;
            Ok(Sum::of(&xs.iter().map(|x| (x - m).abs()).collect::<Vec<_>>()) / xs.len() as f64)
        })),
        "DEVSQ" => done(stat(a, |xs| if xs.is_empty() { Ok(0.0) } else { devsq(xs) })),
        "GEOMEAN" => done(stat(a, |xs| {
            if xs.is_empty() || xs.iter().any(|&x| x <= 0.0) {
                return Err(ErrorKind::Num);
            }
            Ok((Sum::of(&xs.iter().map(|x| x.ln()).collect::<Vec<_>>()) / xs.len() as f64).exp())
        })),
        "HARMEAN" => done(stat(a, |xs| {
            if xs.is_empty() || xs.iter().any(|&x| x <= 0.0) {
                return Err(ErrorKind::Num);
            }
            Ok(xs.len() as f64 / Sum::of(&xs.iter().map(|x| 1.0 / x).collect::<Vec<_>>()))
        })),
        "TRIMMEAN" => done(trimmean(a)),
        "CORREL" | "PEARSON" => done(two(a, correl)),
        "RSQ" => done(two(a, |p| correl(p).map(|r| r * r))),
        "COVARIANCE.P" => done(two(a, |p| covariance(p, false))),
        "COVARIANCE.S" => done(two(a, |p| covariance(p, true))),
        "SLOPE" => done(two(a, |p| regression(&swap(p)).map(|(m, _)| m))),
        "INTERCEPT" => done(two(a, |p| regression(&swap(p)).map(|(_, b)| b))),
        "STEYX" => done(two(a, |p| steyx(&swap(p)))),
        "FORECAST.LINEAR" => done(forecast(a)),
        "TREND" => done_val(trend(a, false)),
        "GROWTH" => done_val(trend(a, true)),
        "LINEST" => done_val(linest(a, false)),
        "LOGEST" => done_val(linest(a, true)),
        "SKEW" => done(stat(a, |xs| skew(xs, true))),
        "SKEW.P" => done(stat(a, |xs| skew(xs, false))),
        "KURT" => done(stat(a, kurt)),
        "STANDARDIZE" => lift(a, 3, 3, |s| {
            let (x, m, sd) = (s.num(0)?, s.num(1)?, s.num(2)?);
            if sd <= 0.0 { Err(ErrorKind::Num) } else { num((x - m) / sd) }
        }),
        "FISHER" => lift(a, 1, 1, |s| {
            let x = s.num(0)?;
            if x.abs() >= 1.0 { Err(ErrorKind::Num) } else { num(0.5 * ((1.0 + x) / (1.0 - x)).ln()) }
        }),
        "FISHERINV" => lift(a, 1, 1, |s| num(s.num(0)?.tanh())),
        "FREQUENCY" => done_val(frequency(a)),
        "PROB" => done(prob(a)),
        "SUBTOTAL" => done(subtotal(a)),
        "AGGREGATE" => done(aggregate(a)),
        // ---------------------------------------------------- distributions
        "NORM.DIST" => lift(a, 4, 4, |s| {
            let (x, m, sd, cum) = (s.num(0)?, s.num(1)?, s.num(2)?, s.bool_or(3, true)?);
            if sd <= 0.0 {
                return Err(ErrorKind::Num);
            }
            let z = (x - m) / sd;
            num(if cum { norm_cdf(z) } else { norm_pdf(z) / sd })
        }),
        "NORM.INV" => lift(a, 3, 3, |s| {
            let (p, m, sd) = (s.num(0)?, s.num(1)?, s.num(2)?);
            if sd <= 0.0 || p <= 0.0 || p >= 1.0 { Err(ErrorKind::Num) } else { num(m + sd * norm_inv(p)) }
        }),
        "NORM.S.DIST" => lift(a, 2, 2, |s| {
            let z = s.num(0)?;
            num(if s.bool_or(1, true)? { norm_cdf(z) } else { norm_pdf(z) })
        }),
        "NORMSDIST" => lift(a, 1, 1, |s| num(norm_cdf(s.num(0)?))),
        "NORM.S.INV" => lift(a, 1, 1, |s| {
            let p = s.num(0)?;
            if p <= 0.0 || p >= 1.0 { Err(ErrorKind::Num) } else { num(norm_inv(p)) }
        }),
        "PHI" => lift(a, 1, 1, |s| num(norm_pdf(s.num(0)?))),
        "GAUSS" => lift(a, 1, 1, |s| num(norm_cdf(s.num(0)?) - 0.5)),
        "ERF" => lift(a, 1, 2, |s| {
            let lo = s.num(0)?;
            if s.has(1) { num(erf(s.num(1)?) - erf(lo)) } else { num(erf(lo)) }
        }),
        "ERFC" => lift(a, 1, 1, |s| num(erfc(s.num(0)?))),
        "LOGNORM.DIST" => lift(a, 4, 4, |s| {
            let (x, m, sd, cum) = (s.num(0)?, s.num(1)?, s.num(2)?, s.bool_or(3, true)?);
            if x <= 0.0 || sd <= 0.0 {
                return Err(ErrorKind::Num);
            }
            let z = (x.ln() - m) / sd;
            num(if cum { norm_cdf(z) } else { norm_pdf(z) / (x * sd) })
        }),
        "LOGNORM.INV" => lift(a, 3, 3, |s| {
            let (p, m, sd) = (s.num(0)?, s.num(1)?, s.num(2)?);
            if p <= 0.0 || p >= 1.0 || sd <= 0.0 { Err(ErrorKind::Num) } else { num((m + sd * norm_inv(p)).exp()) }
        }),
        "EXPON.DIST" => lift(a, 3, 3, |s| {
            let (x, l, cum) = (s.num(0)?, s.num(1)?, s.bool_or(2, true)?);
            if x < 0.0 || l <= 0.0 {
                return Err(ErrorKind::Num);
            }
            num(if cum { 1.0 - (-l * x).exp() } else { l * (-l * x).exp() })
        }),
        "POISSON.DIST" => lift(a, 3, 3, |s| {
            let (k, m, cum) = (s.num(0)?.trunc(), s.num(1)?, s.bool_or(2, true)?);
            if k < 0.0 || m < 0.0 {
                return Err(ErrorKind::Num);
            }
            if cum {
                num(if m == 0.0 { 1.0 } else { 1.0 - gamma_p(k + 1.0, m) })
            } else {
                num((k * m.ln() - m - ln_gamma(k + 1.0)).exp())
            }
        }),
        "BINOM.DIST" => lift(a, 4, 4, |s| {
            let (k, n, p, cum) = (s.num(0)?.trunc(), s.num(1)?.trunc(), s.num(2)?, s.bool_or(3, true)?);
            if k < 0.0 || k > n || !(0.0..=1.0).contains(&p) {
                return Err(ErrorKind::Num);
            }
            num(if cum { binom_cdf(k, n, p) } else { binom_pmf(k, n, p) })
        }),
        "BINOM.DIST.RANGE" => lift(a, 3, 4, |s| {
            let (n, p, k1) = (s.num(0)?.trunc(), s.num(1)?, s.num(2)?.trunc());
            let k2 = if s.has(3) { s.num(3)?.trunc() } else { k1 };
            if !(0.0..=1.0).contains(&p) || k1 < 0.0 || k1 > n || k2 < k1 || k2 > n {
                return Err(ErrorKind::Num);
            }
            if k2 - k1 > TERM_LIMIT {
                // Too many terms to list: take the difference of the two CDFs.
                let below = if k1 == 0.0 { 0.0 } else { binom_cdf(k1 - 1.0, n, p) };
                return num((binom_cdf(k2, n, p) - below).clamp(0.0, 1.0));
            }
            num(Sum::of(&(k1 as u64..=k2 as u64).map(|k| binom_pmf(k as f64, n, p)).collect::<Vec<_>>()))
        }),
        "BINOM.INV" => lift(a, 3, 3, |s| {
            let (n, p, alpha) = (s.num(0)?.trunc(), s.num(1)?, s.num(2)?);
            if n < 0.0 || !(0.0..=1.0).contains(&p) || !(0.0..=1.0).contains(&alpha) {
                return Err(ErrorKind::Num);
            }
            if n > TERM_LIMIT {
                // The smallest k whose CDF reaches alpha, by bisection.
                let (mut lo, mut hi) = (0.0_f64, n);
                while hi - lo > 1.0 {
                    let mid = ((lo + hi) / 2.0).floor();
                    if binom_cdf(mid, n, p) >= alpha * (1.0 - 1e-15) { hi = mid } else { lo = mid }
                }
                return num(if binom_cdf(lo, n, p) >= alpha * (1.0 - 1e-15) { lo } else { hi });
            }
            let mut cdf = 0.0;
            for k in 0..=n as u64 {
                cdf += binom_pmf(k as f64, n, p);
                if cdf >= alpha * (1.0 - 1e-15) {
                    return num(k as f64);
                }
            }
            num(n)
        }),
        "NEGBINOM.DIST" => lift(a, 4, 4, |s| {
            let (f, sc, p, cum) = (s.num(0)?.trunc(), s.num(1)?.trunc(), s.num(2)?, s.bool_or(3, true)?);
            if f < 0.0 || sc < 1.0 || !(0.0..=1.0).contains(&p) {
                return Err(ErrorKind::Num);
            }
            if cum {
                num(beta_inc(sc, f + 1.0, p))
            } else {
                num((ln_gamma(f + sc) - ln_gamma(f + 1.0) - ln_gamma(sc) + sc * p.ln() + f * (1.0 - p).ln()).exp())
            }
        }),
        "HYPGEOM.DIST" => lift(a, 5, 5, |s| {
            let (k, n, big_k, big_n) = (s.num(0)?.trunc(), s.num(1)?.trunc(), s.num(2)?.trunc(), s.num(3)?.trunc());
            let cum = s.bool_or(4, true)?;
            if k < 0.0 || n > big_n || big_k > big_n || k > n.min(big_k) || n < 1.0 {
                return Err(ErrorKind::Num);
            }
            let pmf = |k: f64| {
                (ln_choose(big_k, k) + ln_choose(big_n - big_k, n - k) - ln_choose(big_n, n)).exp()
            };
            let lo = (n - (big_n - big_k)).max(0.0);
            if cum && k - lo > TERM_LIMIT {
                return Err(ErrorKind::Num);
            }
            num(if cum { (lo as u64..=k as u64).map(|i| pmf(i as f64)).sum() } else { pmf(k) })
        }),
        "GAMMA" => lift(a, 1, 1, |s| {
            let x = s.num(0)?;
            if x == 0.0 || (x < 0.0 && x.fract() == 0.0) { Err(ErrorKind::Num) } else { num(gamma(x)) }
        }),
        "GAMMALN" => lift(a, 1, 1, |s| {
            let x = s.num(0)?;
            if x <= 0.0 { Err(ErrorKind::Num) } else { num(ln_gamma(x)) }
        }),
        "GAMMA.DIST" => lift(a, 4, 4, |s| {
            let (x, al, be, cum) = (s.num(0)?, s.num(1)?, s.num(2)?, s.bool_or(3, true)?);
            if x < 0.0 || al <= 0.0 || be <= 0.0 {
                return Err(ErrorKind::Num);
            }
            num(if cum { gamma_p(al, x / be) } else { ((al - 1.0) * x.ln() - x / be - ln_gamma(al) - al * be.ln()).exp() })
        }),
        "GAMMA.INV" => lift(a, 3, 3, |s| {
            let (p, al, be) = (s.num(0)?, s.num(1)?, s.num(2)?);
            if !(0.0..1.0).contains(&p) || al <= 0.0 || be <= 0.0 {
                return Err(ErrorKind::Num);
            }
            num(invert(|x| gamma_p(al, x / be), p, 0.0, al * be * 2.0 + 1.0))
        }),
        "BETA.DIST" => lift(a, 4, 6, |s| {
            let (x, al, be, cum) = (s.num(0)?, s.num(1)?, s.num(2)?, s.bool_or(3, true)?);
            let (lo, hi) = (s.num_or(4, 0.0)?, s.num_or(5, 1.0)?);
            if al <= 0.0 || be <= 0.0 || x < lo || x > hi || lo >= hi {
                return Err(ErrorKind::Num);
            }
            let u = (x - lo) / (hi - lo);
            num(if cum {
                beta_inc(al, be, u)
            } else {
                ((al - 1.0) * u.ln() + (be - 1.0) * (1.0 - u).ln() - crate::formula::special::ln_beta(al, be)).exp() / (hi - lo)
            })
        }),
        "BETA.INV" => lift(a, 3, 5, |s| {
            let (p, al, be) = (s.num(0)?, s.num(1)?, s.num(2)?);
            let (lo, hi) = (s.num_or(3, 0.0)?, s.num_or(4, 1.0)?);
            if !(0.0..=1.0).contains(&p) || al <= 0.0 || be <= 0.0 || lo >= hi {
                return Err(ErrorKind::Num);
            }
            num(lo + (hi - lo) * invert(|u| beta_inc(al, be, u), p, 0.0, 1.0))
        }),
        "CHISQ.DIST" => lift(a, 3, 3, |s| {
            let (x, df, cum) = (s.num(0)?, s.num(1)?.trunc(), s.bool_or(2, true)?);
            if x < 0.0 || df < 1.0 {
                return Err(ErrorKind::Num);
            }
            num(if cum {
                chisq_cdf(x, df)
            } else {
                ((df / 2.0 - 1.0) * x.ln() - x / 2.0 - (df / 2.0) * 2f64.ln() - ln_gamma(df / 2.0)).exp()
            })
        }),
        "CHISQ.DIST.RT" => lift(a, 2, 2, |s| {
            let (x, df) = (s.num(0)?, s.num(1)?.trunc());
            if x < 0.0 || df < 1.0 { Err(ErrorKind::Num) } else { num(1.0 - chisq_cdf(x, df)) }
        }),
        "CHISQ.INV" => lift(a, 2, 2, |s| {
            let (p, df) = (s.num(0)?, s.num(1)?.trunc());
            if !(0.0..1.0).contains(&p) || df < 1.0 { Err(ErrorKind::Num) } else { num(invert(|x| chisq_cdf(x, df), p, 0.0, df + 10.0)) }
        }),
        "CHISQ.INV.RT" => lift(a, 2, 2, |s| {
            let (p, df) = (s.num(0)?, s.num(1)?.trunc());
            if p <= 0.0 || p > 1.0 || df < 1.0 { Err(ErrorKind::Num) } else { num(invert(|x| chisq_cdf(x, df), 1.0 - p, 0.0, df + 10.0)) }
        }),
        "CHISQ.TEST" => done(chisq_test(a)),
        "T.DIST" => lift(a, 3, 3, |s| {
            let (x, df, cum) = (s.num(0)?, s.num(1)?.trunc(), s.bool_or(2, true)?);
            if df < 1.0 { Err(ErrorKind::Div0) } else { num(if cum { t_cdf(x, df) } else { t_pdf(x, df) }) }
        }),
        "T.DIST.2T" => lift(a, 2, 2, |s| {
            let (x, df) = (s.num(0)?, s.num(1)?.trunc());
            if x < 0.0 || df < 1.0 { Err(ErrorKind::Num) } else { num(2.0 * (1.0 - t_cdf(x, df))) }
        }),
        "T.DIST.RT" => lift(a, 2, 2, |s| {
            let (x, df) = (s.num(0)?, s.num(1)?.trunc());
            if df < 1.0 { Err(ErrorKind::Num) } else { num(1.0 - t_cdf(x, df)) }
        }),
        "TDIST" => lift(a, 3, 3, |s| {
            let (x, df, tails) = (s.num(0)?, s.num(1)?.trunc(), s.num(2)?.trunc());
            if x < 0.0 || df < 1.0 || !(tails == 1.0 || tails == 2.0) {
                return Err(ErrorKind::Num);
            }
            num(tails * (1.0 - t_cdf(x, df)))
        }),
        "T.INV" => lift(a, 2, 2, |s| {
            let (p, df) = (s.num(0)?, s.num(1)?.trunc());
            if p <= 0.0 || p >= 1.0 || df < 1.0 { Err(ErrorKind::Num) } else { num(invert_real(|x| t_cdf(x, df), p)) }
        }),
        "T.INV.2T" => lift(a, 2, 2, |s| {
            let (p, df) = (s.num(0)?, s.num(1)?.trunc());
            if p <= 0.0 || p > 1.0 || df < 1.0 { Err(ErrorKind::Num) } else { num(invert_real(|x| t_cdf(x, df), 1.0 - p / 2.0)) }
        }),
        "T.TEST" => done(t_test(a)),
        "F.DIST" => lift(a, 4, 4, |s| {
            let (x, d1, d2, cum) = (s.num(0)?, s.num(1)?.trunc(), s.num(2)?.trunc(), s.bool_or(3, true)?);
            if x < 0.0 || d1 < 1.0 || d2 < 1.0 {
                return Err(ErrorKind::Num);
            }
            num(if cum {
                f_cdf(x, d1, d2)
            } else {
                ((d1 / 2.0) * (d1 / d2).ln() + (d1 / 2.0 - 1.0) * x.ln() - ((d1 + d2) / 2.0) * (1.0 + d1 * x / d2).ln()
                    - crate::formula::special::ln_beta(d1 / 2.0, d2 / 2.0))
                .exp()
            })
        }),
        "F.DIST.RT" => lift(a, 3, 3, |s| {
            let (x, d1, d2) = (s.num(0)?, s.num(1)?.trunc(), s.num(2)?.trunc());
            if x < 0.0 || d1 < 1.0 || d2 < 1.0 { Err(ErrorKind::Num) } else { num(1.0 - f_cdf(x, d1, d2)) }
        }),
        "F.INV" => lift(a, 3, 3, |s| {
            let (p, d1, d2) = (s.num(0)?, s.num(1)?.trunc(), s.num(2)?.trunc());
            if !(0.0..1.0).contains(&p) || d1 < 1.0 || d2 < 1.0 { Err(ErrorKind::Num) } else { num(invert(|x| f_cdf(x, d1, d2), p, 0.0, 10.0)) }
        }),
        "F.INV.RT" => lift(a, 3, 3, |s| {
            let (p, d1, d2) = (s.num(0)?, s.num(1)?.trunc(), s.num(2)?.trunc());
            if p <= 0.0 || p > 1.0 || d1 < 1.0 || d2 < 1.0 { Err(ErrorKind::Num) } else { num(invert(|x| f_cdf(x, d1, d2), 1.0 - p, 0.0, 10.0)) }
        }),
        "F.TEST" => done(f_test(a)),
        "Z.TEST" => done(z_test(a)),
        "WEIBULL.DIST" => lift(a, 4, 4, |s| {
            let (x, al, be, cum) = (s.num(0)?, s.num(1)?, s.num(2)?, s.bool_or(3, true)?);
            if x < 0.0 || al <= 0.0 || be <= 0.0 {
                return Err(ErrorKind::Num);
            }
            let r = (x / be).powf(al);
            num(if cum { 1.0 - (-r).exp() } else { al / be.powf(al) * x.powf(al - 1.0) * (-r).exp() })
        }),
        "CONFIDENCE.NORM" => lift(a, 3, 3, |s| {
            let (alpha, sd, n) = (s.num(0)?, s.num(1)?, s.num(2)?.trunc());
            if alpha <= 0.0 || alpha >= 1.0 || sd <= 0.0 || n < 1.0 {
                return Err(ErrorKind::Num);
            }
            num(norm_inv(1.0 - alpha / 2.0) * sd / n.sqrt())
        }),
        "CONFIDENCE.T" => lift(a, 3, 3, |s| {
            let (alpha, sd, n) = (s.num(0)?, s.num(1)?, s.num(2)?.trunc());
            if alpha <= 0.0 || alpha >= 1.0 || sd <= 0.0 || n < 1.0 {
                return Err(ErrorKind::Num);
            }
            if n == 1.0 {
                return Err(ErrorKind::Div0);
            }
            num(invert_real(|x| t_cdf(x, n - 1.0), 1.0 - alpha / 2.0) * sd / n.sqrt())
        }),
        _ => return None,
    })
}

fn stat(a: &Args, f: impl Fn(&[f64]) -> R<f64>) -> R<Value> {
    a.arity(1, 255)?;
    num(f(&numbers(a, 0..a.len())?)?)
}

fn stat_a(a: &Args, f: impl Fn(&[f64]) -> R<f64>) -> R<Value> {
    a.arity(1, 255)?;
    num(f(&numbers_a(a, 0..a.len())?)?)
}

pub(crate) fn mean(xs: &[f64]) -> R<f64> {
    if xs.is_empty() {
        return Err(ErrorKind::Div0);
    }
    Ok(Sum::of(xs) / xs.len() as f64)
}

fn devsq(xs: &[f64]) -> R<f64> {
    let m = mean(xs)?;
    Ok(Sum::of(&xs.iter().map(|x| (x - m) * (x - m)).collect::<Vec<_>>()))
}

pub(crate) fn var(xs: &[f64], sample: bool) -> R<f64> {
    let n = xs.len() as f64;
    if n < if sample { 2.0 } else { 1.0 } {
        return Err(ErrorKind::Div0);
    }
    Ok(devsq(xs)? / if sample { n - 1.0 } else { n })
}

fn sorted(xs: &[f64]) -> Vec<f64> {
    let mut v = xs.to_vec();
    v.sort_by(f64::total_cmp);
    v
}

pub(crate) fn percentile_inc(xs: &[f64], p: f64) -> R<f64> {
    if xs.is_empty() || !(0.0..=1.0).contains(&p) {
        return Err(ErrorKind::Num);
    }
    let v = sorted(xs);
    let rank = p * (v.len() - 1) as f64;
    let lo = rank.floor() as usize;
    let frac = rank - lo as f64;
    Ok(if lo + 1 < v.len() { v[lo] + frac * (v[lo + 1] - v[lo]) } else { v[lo] })
}

fn percentile_exc(xs: &[f64], p: f64) -> R<f64> {
    let n = xs.len() as f64;
    let rank = p * (n + 1.0);
    if xs.is_empty() || rank < 1.0 || rank > n {
        return Err(ErrorKind::Num);
    }
    let v = sorted(xs);
    let lo = rank.floor() as usize - 1;
    let frac = rank - rank.floor();
    Ok(if lo + 1 < v.len() { v[lo] + frac * (v[lo + 1] - v[lo]) } else { v[lo] })
}

/// PERCENTILE/QUARTILE: the data, then `k` (lifted when it is an array).
fn quantile(a: &Args, scale: f64, f: fn(&[f64], f64) -> R<f64>) -> Val {
    if let Err(e) = a.arity(2, 2) {
        return Val::err(e);
    }
    let xs = match numbers(a, 0..1) {
        Ok(xs) => xs,
        Err(e) => return Val::err(e),
    };
    let k = a.val(1);
    a.ev.map(&k, &|v| match to_number(v) {
        Ok(k) => {
            let k = if scale == 4.0 { k.trunc() / 4.0 } else { k };
            num(f(&xs, k).unwrap_or(f64::NAN)).unwrap_or_else(Value::Error)
        }
        Err(e) => Value::Error(e),
    })
}

/// The most frequent values, in order of first appearance.
fn modes(xs: &[f64]) -> Vec<f64> {
    let mut counts: Vec<(f64, usize)> = Vec::new();
    for &x in xs {
        match counts.iter_mut().find(|(v, _)| numbers_equal(*v, x)) {
            Some((_, c)) => *c += 1,
            None => counts.push((x, 1)),
        }
    }
    let best = counts.iter().map(|&(_, c)| c).max().unwrap_or(0);
    if best < 2 {
        return Vec::new();
    }
    counts.into_iter().filter(|&(_, c)| c == best).map(|(v, _)| v).collect()
}

fn mode_mult(a: &Args) -> R<Val> {
    a.arity(1, 255)?;
    let m = modes(&numbers(a, 0..a.len())?);
    if m.is_empty() {
        return Err(ErrorKind::NA);
    }
    Ok(column(m.into_iter().map(Value::Number).collect()))
}

fn nth(a: &Args, largest: bool) -> Val {
    if let Err(e) = a.arity(2, 2) {
        return Val::err(e);
    }
    let xs = match numbers(a, 0..1) {
        Ok(xs) => sorted(&xs),
        Err(e) => return Val::err(e),
    };
    let k = a.val(1);
    a.ev.map(&k, &|v| match to_number(v) {
        Ok(k) => {
            let k = k.ceil();
            if k < 1.0 || k > xs.len() as f64 {
                return Value::Error(ErrorKind::Num);
            }
            let i = k as usize - 1;
            Value::Number(if largest { xs[xs.len() - 1 - i] } else { xs[i] })
        }
        Err(e) => Value::Error(e),
    })
}

fn rank(a: &Args, average: bool) -> R<Value> {
    a.arity(2, 3)?;
    let x = a.num(0)?;
    let xs = numbers(a, 1..2)?;
    let ascending = a.has(2) && a.num(2)? != 0.0;
    let better = xs.iter().filter(|&&v| if ascending { v < x } else { v > x } && !numbers_equal(v, x)).count();
    let ties = xs.iter().filter(|&&v| numbers_equal(v, x)).count();
    if ties == 0 {
        return Err(ErrorKind::NA);
    }
    num(if average { better as f64 + (ties as f64 + 1.0) / 2.0 } else { better as f64 + 1.0 })
}

fn percentrank(a: &Args, exclusive: bool) -> R<Value> {
    a.arity(2, 3)?;
    let v = sorted(&numbers(a, 0..1)?);
    let x = a.num(1)?;
    let digits = a.num_or(2, 3.0)?.trunc();
    if v.is_empty() || digits < 1.0 {
        return Err(ErrorKind::Num);
    }
    if x < v[0] || x > v[v.len() - 1] {
        return Err(ErrorKind::NA);
    }
    let n = v.len() as f64;
    // Position of x among the data, interpolated between neighbours.
    let below = v.iter().filter(|&&y| y < x).count();
    let pos = if below < v.len() && numbers_equal(v[below], x) {
        below as f64
    } else {
        let (lo, hi) = (v[below - 1], v[below]);
        below as f64 - 1.0 + (x - lo) / (hi - lo)
    };
    let r = if exclusive { (pos + 1.0) / (n + 1.0) } else if n == 1.0 { 1.0 } else { pos / (n - 1.0) };
    let factor = 10f64.powi(digits as i32);
    num((round_significant(r * factor, 15)).floor() / factor)
}

fn trimmean(a: &Args) -> R<Value> {
    a.arity(2, 2)?;
    let v = sorted(&numbers(a, 0..1)?);
    let p = a.num(1)?;
    if !(0.0..1.0).contains(&p) || v.is_empty() {
        return Err(ErrorKind::Num);
    }
    let cut = ((v.len() as f64 * p).floor() as usize / 2).min(v.len() / 2);
    num(mean(&v[cut..v.len() - cut])?)
}

fn two(a: &Args, f: impl Fn(&[(f64, f64)]) -> R<f64>) -> R<Value> {
    a.arity(2, 2)?;
    num(f(&paired(a, 0, 1)?)?)
}

/// SLOPE and friends take (known_y, known_x): turn into (x, y) pairs.
fn swap(p: &[(f64, f64)]) -> Vec<(f64, f64)> {
    p.iter().map(|&(y, x)| (x, y)).collect()
}

fn correl(p: &[(f64, f64)]) -> R<f64> {
    let (xs, ys): (Vec<f64>, Vec<f64>) = p.iter().copied().unzip();
    let (mx, my) = (mean(&xs)?, mean(&ys)?);
    let sxy = Sum::of(&p.iter().map(|(x, y)| (x - mx) * (y - my)).collect::<Vec<_>>());
    let sxx = devsq(&xs)?;
    let syy = devsq(&ys)?;
    if sxx == 0.0 || syy == 0.0 {
        return Err(ErrorKind::Div0);
    }
    Ok(sxy / (sxx * syy).sqrt())
}

fn covariance(p: &[(f64, f64)], sample: bool) -> R<f64> {
    let n = p.len() as f64;
    if n < if sample { 2.0 } else { 1.0 } {
        return Err(ErrorKind::Div0);
    }
    let (xs, ys): (Vec<f64>, Vec<f64>) = p.iter().copied().unzip();
    let (mx, my) = (mean(&xs)?, mean(&ys)?);
    Ok(Sum::of(&p.iter().map(|(x, y)| (x - mx) * (y - my)).collect::<Vec<_>>()) / if sample { n - 1.0 } else { n })
}

/// Least squares line through (x, y): (slope, intercept).
fn regression(p: &[(f64, f64)]) -> R<(f64, f64)> {
    let (xs, ys): (Vec<f64>, Vec<f64>) = p.iter().copied().unzip();
    let (mx, my) = (mean(&xs)?, mean(&ys)?);
    let sxx = devsq(&xs)?;
    if sxx == 0.0 {
        return Err(ErrorKind::Div0);
    }
    let sxy = Sum::of(&p.iter().map(|(x, y)| (x - mx) * (y - my)).collect::<Vec<_>>());
    let m = sxy / sxx;
    Ok((m, my - m * mx))
}

fn steyx(p: &[(f64, f64)]) -> R<f64> {
    if p.len() < 3 {
        return Err(ErrorKind::Div0);
    }
    let (m, b) = regression(p)?;
    let ss = Sum::of(&p.iter().map(|(x, y)| (y - (m * x + b)).powi(2)).collect::<Vec<_>>());
    Ok((ss / (p.len() as f64 - 2.0)).sqrt())
}

fn forecast(a: &Args) -> R<Value> {
    a.arity(3, 3)?;
    let x = a.num(0)?;
    let p = paired(a, 1, 2)?;
    let (m, b) = regression(&swap(&p))?;
    num(m * x + b)
}

/// Solve the least-squares problem y ≈ X·β (X has a leading column of ones
/// when `constant`). Returns β (constant first) and the residual sum of squares.
fn least_squares(xs: &[Vec<f64>], ys: &[f64], constant: bool) -> R<(Vec<f64>, f64)> {
    let n = ys.len();
    let k = xs.len() + usize::from(constant);
    if n == 0 || k == 0 {
        return Err(ErrorKind::Value);
    }
    let row = |i: usize| -> Vec<f64> {
        let mut r = Vec::with_capacity(k);
        if constant {
            r.push(1.0);
        }
        r.extend(xs.iter().map(|col| col[i]));
        r
    };
    // Normal equations (XᵀX)β = Xᵀy, solved by Gaussian elimination.
    let mut m = vec![vec![0.0; k + 1]; k];
    for (i, &y) in ys.iter().enumerate().take(n) {
        let r = row(i);
        for (p, mp) in m.iter_mut().enumerate() {
            for (q, cell) in mp.iter_mut().take(k).enumerate() {
                *cell += r[p] * r[q];
            }
            mp[k] += r[p] * y;
        }
    }
    for col in 0..k {
        let pivot = (col..k).max_by(|&i, &j| m[i][col].abs().total_cmp(&m[j][col].abs())).expect("rows");
        if m[pivot][col].abs() < 1e-12 {
            return Err(ErrorKind::Num);
        }
        m.swap(pivot, col);
        let pivot_row = m[col].clone();
        for (r, mr) in m.iter_mut().enumerate() {
            if r != col {
                let f = mr[col] / pivot_row[col];
                for (cell, &pv) in mr.iter_mut().zip(&pivot_row).skip(col) {
                    *cell -= f * pv;
                }
            }
        }
    }
    let beta: Vec<f64> = (0..k).map(|i| m[i][k] / m[i][i]).collect();
    let rss = (0..n).map(|i| (ys[i] - row(i).iter().zip(&beta).map(|(a, b)| a * b).sum::<f64>()).powi(2)).sum();
    Ok((beta, rss))
}

/// Known y and x arguments of TREND/LINEST: y as a list, x as columns of
/// predictors (one per column or row of x, matching y's orientation).
/// Regression inputs: y values, x predictor columns, and the original y array.
type RegressionData = (Vec<f64>, Vec<Vec<f64>>, Arc<Array>);

fn regression_data(a: &Args, log_y: bool) -> R<RegressionData> {
    let y_arr = a.array(0)?;
    let mut ys = Vec::with_capacity(y_arr.len());
    for v in y_arr.values() {
        let y = to_number(v).map_err(|_| ErrorKind::Value)?;
        if log_y {
            if y <= 0.0 {
                return Err(ErrorKind::Num);
            }
            ys.push(y.ln());
        } else {
            ys.push(y);
        }
    }
    let x_arr = if a.has(1) {
        a.array(1)?
    } else {
        Arc::new(Array::new(ys.len(), 1, (1..=ys.len()).map(|i| Value::Number(i as f64)).collect())?)
    };
    let as_num = |v: &Value| to_number(v).map_err(|_| ErrorKind::Value);
    let columns: Vec<Vec<f64>> = if x_arr.len() == ys.len() {
        vec![x_arr.values().iter().map(as_num).collect::<R<_>>()?]
    } else if y_arr.cols() == 1 && x_arr.rows() == ys.len() {
        (0..x_arr.cols()).map(|c| x_arr.column(c).iter().map(as_num).collect()).collect::<R<_>>()?
    } else if y_arr.rows() == 1 && x_arr.cols() == ys.len() {
        (0..x_arr.rows()).map(|r| x_arr.row(r).iter().map(as_num).collect()).collect::<R<_>>()?
    } else {
        return Err(ErrorKind::Ref);
    };
    Ok((ys, columns, x_arr))
}

fn trend(a: &Args, growth: bool) -> R<Val> {
    a.arity(1, 4)?;
    let (ys, xs, x_arr) = regression_data(a, growth)?;
    let constant = a.bool_or(3, true)?;
    let (beta, _) = least_squares(&xs, &ys, constant)?;
    let new_x = if a.has(2) { a.array(2)? } else { x_arr };
    let k = xs.len();
    let predict = |vals: &[f64]| -> f64 {
        let mut y = if constant { beta[0] } else { 0.0 };
        let off = usize::from(constant);
        for (i, v) in vals.iter().enumerate() {
            y += beta[off + i] * v;
        }
        if growth { y.exp() } else { y }
    };
    let as_num = |v: &Value| to_number(v).map_err(|_| ErrorKind::Value);
    if k == 1 {
        let out: Vec<Value> = new_x.values().iter().map(|v| as_num(v).map(|x| Value::Number(predict(&[x])))).collect::<R<_>>()?;
        return Ok(arr(new_x.rows(), new_x.cols(), out));
    }
    // Several predictors: one prediction per row of new x.
    let mut out = Vec::with_capacity(new_x.rows());
    for r in 0..new_x.rows() {
        let vals: Vec<f64> = new_x.row(r).iter().map(as_num).collect::<R<_>>()?;
        if vals.len() != k {
            return Err(ErrorKind::Ref);
        }
        out.push(Value::Number(predict(&vals)));
    }
    Ok(column(out))
}

/// LINEST / LOGEST: coefficients right to left (last x first), the
/// constant last; with `stats`, four more rows of regression statistics.
fn linest(a: &Args, log: bool) -> R<Val> {
    a.arity(1, 4)?;
    let (ys, xs, _) = regression_data(a, log)?;
    let constant = a.bool_or(2, true)?;
    let stats = a.bool_or(3, false)?;
    let (beta, rss) = least_squares(&xs, &ys, constant)?;
    let k = xs.len();
    let width = k + 1;
    let mut coef: Vec<f64> = Vec::with_capacity(width);
    let off = usize::from(constant);
    for i in (0..k).rev() {
        coef.push(beta[off + i]);
    }
    coef.push(if constant { beta[0] } else { 0.0 });
    let tr = |x: f64| if log { x.exp() } else { x };
    let mut out: Vec<Value> = coef.iter().map(|&c| Value::Number(tr(c))).collect();
    if !stats {
        return Ok(arr(1, width, out));
    }
    let n = ys.len() as f64;
    let df = n - k as f64 - off as f64;
    let ym = if constant { mean(&ys)? } else { 0.0 };
    let tss: f64 = ys.iter().map(|y| (y - ym).powi(2)).sum();
    let ssreg = tss - rss;
    let r2 = if tss == 0.0 { 1.0 } else { ssreg / tss };
    let sey = if df > 0.0 { (rss / df).sqrt() } else { 0.0 };
    // Standard errors from the diagonal of (XᵀX)⁻¹ σ².
    let kk = k + off;
    let mut m = vec![vec![0.0; 2 * kk]; kk];
    for i in 0..ys.len() {
        let mut r = Vec::with_capacity(kk);
        if constant {
            r.push(1.0);
        }
        r.extend(xs.iter().map(|c| c[i]));
        for p in 0..kk {
            for q in 0..kk {
                m[p][q] += r[p] * r[q];
            }
        }
    }
    for (i, row) in m.iter_mut().enumerate() {
        row[kk + i] = 1.0;
    }
    for col in 0..kk {
        let pivot = (col..kk).max_by(|&i, &j| m[i][col].abs().total_cmp(&m[j][col].abs())).expect("rows");
        m.swap(pivot, col);
        let p = m[col][col];
        if p.abs() < 1e-300 {
            return Err(ErrorKind::Num);
        }
        for cell in m[col].iter_mut().take(2 * kk) {
            *cell /= p;
        }
        let pivot_row = m[col].clone();
        for (r, mr) in m.iter_mut().enumerate() {
            if r != col {
                let f = mr[col];
                for (cell, &pv) in mr.iter_mut().zip(&pivot_row).take(2 * kk) {
                    *cell -= f * pv;
                }
            }
        }
    }
    let se = |i: usize| (m[i][kk + i] * sey * sey).max(0.0).sqrt();
    let mut se_row: Vec<Value> = (0..k).rev().map(|i| Value::Number(se(off + i))).collect();
    se_row.push(if constant { Value::Number(se(0)) } else { Value::Error(ErrorKind::NA) });
    let na = || Value::Error(ErrorKind::NA);
    let f_stat = if df > 0.0 && rss > 0.0 { (ssreg / k as f64) / (rss / df) } else { f64::NAN };
    let pad = |a: Value, b: Value| {
        let mut row = vec![a, b];
        row.resize(width, na());
        row
    };
    out.extend(se_row);
    out.extend(pad(Value::Number(r2), Value::Number(sey)));
    out.extend(pad(num(f_stat).unwrap_or(Value::Error(ErrorKind::Num)), Value::Number(df)));
    out.extend(pad(Value::Number(ssreg), Value::Number(rss)));
    Ok(arr(5, width, out))
}

fn skew(xs: &[f64], sample: bool) -> R<f64> {
    let n = xs.len() as f64;
    if n < 3.0 && sample {
        return Err(ErrorKind::Div0);
    }
    let m = mean(xs)?;
    let sd = var(xs, sample)?.sqrt();
    if sd == 0.0 {
        return Err(ErrorKind::Div0);
    }
    let s3: f64 = xs.iter().map(|x| ((x - m) / sd).powi(3)).sum();
    Ok(if sample { n / ((n - 1.0) * (n - 2.0)) * s3 } else { s3 / n })
}

fn kurt(xs: &[f64]) -> R<f64> {
    let n = xs.len() as f64;
    if n < 4.0 {
        return Err(ErrorKind::Div0);
    }
    let m = mean(xs)?;
    let sd = var(xs, true)?.sqrt();
    if sd == 0.0 {
        return Err(ErrorKind::Div0);
    }
    let s4: f64 = xs.iter().map(|x| ((x - m) / sd).powi(4)).sum();
    Ok(n * (n + 1.0) / ((n - 1.0) * (n - 2.0) * (n - 3.0)) * s4 - 3.0 * (n - 1.0).powi(2) / ((n - 2.0) * (n - 3.0)))
}

fn frequency(a: &Args) -> R<Val> {
    a.arity(2, 2)?;
    let data = numbers(a, 0..1)?;
    let bins = numbers(a, 1..2)?;
    let mut order: Vec<usize> = (0..bins.len()).collect();
    order.sort_by(|&i, &j| bins[i].total_cmp(&bins[j]));
    let mut counts = vec![0.0; bins.len() + 1];
    for x in data {
        let slot = order.iter().find(|&&i| x <= bins[i]).copied().unwrap_or(bins.len());
        counts[slot] += 1.0;
    }
    Ok(column(counts.into_iter().map(Value::Number).collect()))
}

fn prob(a: &Args) -> R<Value> {
    a.arity(3, 4)?;
    let pairs = paired(a, 0, 1)?;
    let lo = a.num(2)?;
    let hi = a.num_or(3, lo)?;
    let total: f64 = pairs.iter().map(|p| p.1).sum();
    if pairs.iter().any(|&(_, p)| !(0.0..=1.0).contains(&p)) || (total - 1.0).abs() > 1e-9 {
        return Err(ErrorKind::Num);
    }
    num(pairs.iter().filter(|&&(x, _)| x >= lo && x <= hi).map(|p| p.1).sum())
}

fn count(a: &Args) -> R<Value> {
    a.arity(1, 255)?;
    let mut n = 0usize;
    each_value(a, 0..a.len(), &mut |v, from_block| {
        let counts = match v {
            Value::Number(_) => true,
            Value::Bool(_) => !from_block,
            Value::Text(s) => !from_block && crate::formula::value::coerce_text_to_number(s).is_some(),
            _ => false,
        };
        n += usize::from(counts);
        Ok(())
    })?;
    num(n as f64)
}

fn counta(a: &Args) -> R<Value> {
    a.arity(1, 255)?;
    let mut n = 0usize;
    // Typed blanks (`COUNTA(,)`) count, as in Excel; empty cells do not.
    for i in 0..a.len() {
        if !a.has(i) {
            n += 1;
        }
    }
    each_value(a, 0..a.len(), &mut |v, from_block| {
        n += usize::from(!v.is_empty() || !from_block);
        Ok(())
    })?;
    num(n as f64)
}

fn countblank(a: &Args) -> R<Value> {
    a.arity(1, 1)?;
    match a.val(0) {
        Val::R(area) => {
            let mut filled = 0u64;
            a.ev.ctx.for_each_cell(area.sheet.as_deref(), area.bounds, &mut |_, _, v| {
                filled += u64::from(!matches!(v, Value::Text(s) if s.is_empty()));
                true
            })?;
            num((area.bounds.area() - filled) as f64)
        }
        Val::A(x) => num(x.values().iter().filter(|v| v.is_empty() || matches!(v, Value::Text(s) if s.is_empty())).count() as f64),
        Val::S(Value::Error(e)) => Err(e),
        _ => Err(ErrorKind::Value),
    }
}

/// COUNTIF(range, criteria): with a reference only filled cells are
/// visited, and blanks are counted arithmetically. Array criteria give one
/// count per element.
fn countif(a: &Args) -> R<Val> {
    a.arity(2, 2)?;
    let range = a.val(0);
    let crit = a.val(1);
    let count_one = |c: &Value| -> Value {
        let crit = match Criteria::parse(c.clone()) {
            Ok(c) => c,
            Err(e) => return Value::Error(e),
        };
        match &range {
            Val::R(area) => {
                let (mut matched, mut filled) = (0u64, 0u64);
                let r = a.ev.ctx.for_each_cell(area.sheet.as_deref(), area.bounds, &mut |_, _, v| {
                    filled += 1;
                    matched += u64::from(crit.matches(v));
                    true
                });
                if let Err(e) = r {
                    return Value::Error(e);
                }
                if crit.matches(&Value::Empty) {
                    matched += area.bounds.area() - filled;
                }
                Value::Number(matched as f64)
            }
            Val::A(x) => Value::Number(x.values().iter().filter(|v| crit.matches(v)).count() as f64),
            Val::S(Value::Error(e)) => Value::Error(*e),
            _ => Value::Error(ErrorKind::Value),
        }
    };
    Ok(a.ev.map(&crit, &count_one))
}

fn countifs(a: &Args) -> R<Value> {
    if a.len() < 2 || !a.len().is_multiple_of(2) {
        return Err(ErrorKind::Value);
    }
    let crits: Vec<Criteria> = (1..a.len()).step_by(2).map(|i| Criteria::parse(a.value(i))).collect::<R<_>>()?;
    let cond = conditions(a, 0, &crits)?;
    let mut n = cond.hits.iter().filter(|h| **h).count() as u64;
    if cond.all_match_blank {
        n += cond.blank_rows_beyond;
    }
    num(n as f64)
}

fn averageif(a: &Args) -> R<Value> {
    a.arity(2, 3)?;
    let crit = Criteria::parse(a.value(1))?;
    let (range, _) = range_data(a, 0)?;
    let (target, _) = if a.has(2) { range_data(a, 2)? } else { (range.clone(), 0) };
    let mut xs = Vec::new();
    for (i, v) in range.values().iter().enumerate() {
        if crit.matches(v) {
            let (r, c) = (i / range.cols(), i % range.cols());
            match target.try_get(r, c) {
                Some(Value::Number(n)) => xs.push(*n),
                Some(Value::Error(e)) => return Err(*e),
                _ => {}
            }
        }
    }
    num(mean(&xs)?)
}

/// The numbers of the first range (AVERAGEIFS, MINIFS, MAXIFS) where every
/// condition holds.
fn ifs_values(a: &Args) -> R<Vec<f64>> {
    if a.len() < 3 || a.len().is_multiple_of(2) {
        return Err(ErrorKind::Value);
    }
    let crits: Vec<Criteria> = (1..a.len()).step_by(2).map(|i| Criteria::parse(a.value(i + 1))).collect::<R<_>>()?;
    let cond = conditions(a, 1, &crits)?;
    let (target, _) = range_data(a, 0)?;
    if target.rows() != cond.rows || target.cols() != cond.cols {
        return Err(ErrorKind::Value);
    }
    let mut xs = Vec::new();
    for (hit, v) in cond.hits.iter().zip(target.values()) {
        if *hit {
            match v {
                Value::Number(n) => xs.push(*n),
                Value::Error(e) => return Err(*e),
                _ => {}
            }
        }
    }
    Ok(xs)
}

/// Above this many terms a sum is not added up one by one: it would freeze
/// the app (and past 2^53 never end).
const TERM_LIMIT: f64 = 1e7;

fn binom_pmf(k: f64, n: f64, p: f64) -> f64 {
    if p == 0.0 {
        return if k == 0.0 { 1.0 } else { 0.0 };
    }
    if p == 1.0 {
        return if k == n { 1.0 } else { 0.0 };
    }
    (ln_choose(n, k) + k * p.ln() + (n - k) * (1.0 - p).ln()).exp()
}

fn binom_cdf(k: f64, n: f64, p: f64) -> f64 {
    if k >= n {
        return 1.0;
    }
    if p == 0.0 {
        return 1.0;
    }
    if p == 1.0 {
        return 0.0;
    }
    1.0 - beta_inc(k + 1.0, n - k, p)
}

fn ln_choose(n: f64, k: f64) -> f64 {
    ln_gamma(n + 1.0) - ln_gamma(k + 1.0) - ln_gamma(n - k + 1.0)
}

fn chisq_test(a: &Args) -> R<Value> {
    a.arity(2, 2)?;
    let actual = a.array(0)?;
    let expected = a.array(1)?;
    if actual.rows() != expected.rows() || actual.cols() != expected.cols() {
        return Err(ErrorKind::NA);
    }
    let mut chi = 0.0;
    for (o, e) in actual.values().iter().zip(expected.values()) {
        if let (Value::Number(o), Value::Number(e)) = (o, e) {
            if *e == 0.0 {
                return Err(ErrorKind::Div0);
            }
            chi += (o - e).powi(2) / e;
        }
    }
    let (r, c) = (actual.rows(), actual.cols());
    let df = if r > 1 && c > 1 { (r - 1) * (c - 1) } else { r.max(c) - 1 };
    if df == 0 {
        return Err(ErrorKind::NA);
    }
    num(1.0 - chisq_cdf(chi, df as f64))
}

fn t_test(a: &Args) -> R<Value> {
    a.arity(4, 4)?;
    let tails = a.num(2)?.trunc();
    let kind = a.num(3)?.trunc();
    if !(tails == 1.0 || tails == 2.0) || !(1.0..=3.0).contains(&kind) {
        return Err(ErrorKind::Num);
    }
    let (t, df) = if kind == 1.0 {
        let p = paired(a, 0, 1)?;
        let d: Vec<f64> = p.iter().map(|(x, y)| x - y).collect();
        let n = d.len() as f64;
        (mean(&d)? / (var(&d, true)? / n).sqrt(), n - 1.0)
    } else {
        let x = array_numbers(&*a.array(0)?)?;
        let y = array_numbers(&*a.array(1)?)?;
        let (n1, n2) = (x.len() as f64, y.len() as f64);
        let (m1, m2) = (mean(&x)?, mean(&y)?);
        let (v1, v2) = (var(&x, true)?, var(&y, true)?);
        if kind == 2.0 {
            let sp = ((n1 - 1.0) * v1 + (n2 - 1.0) * v2) / (n1 + n2 - 2.0);
            ((m1 - m2) / (sp * (1.0 / n1 + 1.0 / n2)).sqrt(), n1 + n2 - 2.0)
        } else {
            let (a1, a2) = (v1 / n1, v2 / n2);
            let df = (a1 + a2).powi(2) / (a1 * a1 / (n1 - 1.0) + a2 * a2 / (n2 - 1.0));
            ((m1 - m2) / (a1 + a2).sqrt(), df)
        }
    };
    if !t.is_finite() {
        return Err(ErrorKind::Div0);
    }
    num(tails * (1.0 - t_cdf(t.abs(), df)))
}

fn f_test(a: &Args) -> R<Value> {
    a.arity(2, 2)?;
    let x = array_numbers(&*a.array(0)?)?;
    let y = array_numbers(&*a.array(1)?)?;
    let (v1, v2) = (var(&x, true)?, var(&y, true)?);
    if v2 == 0.0 || v1 == 0.0 {
        return Err(ErrorKind::Div0);
    }
    let f = v1 / v2;
    let (d1, d2) = (x.len() as f64 - 1.0, y.len() as f64 - 1.0);
    let p = f_cdf(f, d1, d2);
    num(2.0 * p.min(1.0 - p))
}

fn z_test(a: &Args) -> R<Value> {
    a.arity(2, 3)?;
    let xs = array_numbers(&*a.array(0)?)?;
    let x = a.num(1)?;
    let sd = if a.has(2) { a.num(2)? } else { var(&xs, true)?.sqrt() };
    if sd == 0.0 {
        return Err(ErrorKind::Div0);
    }
    num(1.0 - norm_cdf((mean(&xs)? - x) / (sd / (xs.len() as f64).sqrt())))
}

/// Is the cell a SUBTOTAL or AGGREGATE formula (left out by SUBTOTAL so
/// totals are not counted twice)?
fn is_subtotal_cell(a: &Args, sheet: Option<&str>, col: u32, row: u32) -> bool {
    a.ev.ctx.formula_text(sheet, col, row).is_some_and(|f| {
        let up = f.to_ascii_uppercase();
        up.contains("SUBTOTAL(") || up.contains("AGGREGATE(")
    })
}

/// Which hidden rows SUBTOTAL/AGGREGATE leave out.
#[derive(Clone, Copy, PartialEq)]
enum SkipRows {
    None,
    /// Rows a filter hides (SUBTOTAL 1–11).
    Filtered,
    /// Every hidden row (SUBTOTAL 101–111, AGGREGATE "ignore hidden rows").
    Hidden,
}

/// Values for SUBTOTAL/AGGREGATE from arguments `range`, leaving out nested
/// totals (`skip_totals`), errors (`skip_errors`) and hidden rows (`rows`).
fn total_values(a: &Args, range: std::ops::Range<usize>, skip_totals: bool, skip_errors: bool, rows: SkipRows) -> R<Vec<Value>> {
    let mut out = Vec::new();
    for i in range {
        match a.val(i) {
            Val::R(area) => {
                let b = a.ev.clip(&area)?;
                let mut cells = Vec::new();
                a.ev.ctx.for_each_cell(area.sheet.as_deref(), b, &mut |c, r, v| {
                    cells.push((c, r, v.clone()));
                    true
                })?;
                let sheet = area.sheet.as_deref();
                let mut last_row: Option<(u32, bool)> = None;
                for (c, r, v) in cells {
                    if rows != SkipRows::None {
                        let skip = match last_row {
                            Some((lr, s)) if lr == r => s,
                            _ => {
                                let s = match a.ev.ctx.row_state(sheet, r) {
                                    RowState::Visible => false,
                                    RowState::Filtered => true,
                                    RowState::Hidden => rows == SkipRows::Hidden,
                                };
                                last_row = Some((r, s));
                                s
                            }
                        };
                        if skip {
                            continue;
                        }
                    }
                    if skip_totals && is_subtotal_cell(a, sheet, c, r) {
                        continue;
                    }
                    out.push(v);
                }
            }
            other => {
                let x = a.ev.array(&other)?;
                out.extend(x.values().iter().filter(|v| !v.is_empty()).cloned());
            }
        }
    }
    let mut kept = Vec::with_capacity(out.len());
    for v in out {
        match v {
            Value::Error(_) if skip_errors => {}
            Value::Error(e) => return Err(e),
            v => kept.push(v),
        }
    }
    Ok(kept)
}

/// The SUBTOTAL/AGGREGATE function numbers 1–11.
fn total_fn(code: u32, values: &[Value]) -> R<f64> {
    let nums: Vec<f64> = values.iter().filter_map(|v| if let Value::Number(n) = v { Some(*n) } else { None }).collect();
    match code {
        1 => mean(&nums),
        2 => Ok(nums.len() as f64),
        3 => Ok(values.iter().filter(|v| !v.is_empty()).count() as f64),
        4 => Ok(nums.iter().copied().reduce(f64::max).unwrap_or(0.0)),
        5 => Ok(nums.iter().copied().reduce(f64::min).unwrap_or(0.0)),
        6 => Ok(if nums.is_empty() { 0.0 } else { nums.iter().product() }),
        7 => var(&nums, true).map(f64::sqrt),
        8 => var(&nums, false).map(f64::sqrt),
        9 => Ok(Sum::of(&nums)),
        10 => var(&nums, true),
        11 => var(&nums, false),
        12 => percentile_inc(&nums, 0.5),
        13 => modes(&nums).first().copied().ok_or(ErrorKind::NA),
        _ => Err(ErrorKind::Value),
    }
}

fn subtotal(a: &Args) -> R<Value> {
    if a.len() < 2 {
        return Err(ErrorKind::Value);
    }
    let code = a.num(0)?.trunc() as u32;
    let rows = if code > 100 { SkipRows::Hidden } else { SkipRows::Filtered };
    let code = if code > 100 { code - 100 } else { code };
    if !(1..=11).contains(&code) {
        return Err(ErrorKind::Value);
    }
    let values = total_values(a, 1..a.len(), true, false, rows)?;
    num(total_fn(code, &values)?)
}

fn aggregate(a: &Args) -> R<Value> {
    if a.len() < 3 {
        return Err(ErrorKind::Value);
    }
    let code = a.num(0)?.trunc() as u32;
    let options = a.num(1)?.trunc() as u32;
    if !(1..=19).contains(&code) || options > 7 {
        return Err(ErrorKind::Value);
    }
    let skip_totals = options <= 3;
    let skip_errors = matches!(options, 2 | 3 | 6 | 7);
    let rows = if options % 2 == 1 { SkipRows::Hidden } else { SkipRows::None };
    if code <= 13 {
        let values = total_values(a, 2..a.len(), skip_totals, skip_errors, rows)?;
        return num(total_fn(code, &values)?);
    }
    let values = total_values(a, 2..3, skip_totals, skip_errors, rows)?;
    let nums: Vec<f64> = values.iter().filter_map(|v| if let Value::Number(n) = v { Some(*n) } else { None }).collect();
    let k = a.num(3)?;
    let v = sorted(&nums);
    num(match code {
        14 | 15 => {
            let k = k.ceil();
            if k < 1.0 || k > v.len() as f64 {
                return Err(ErrorKind::Num);
            }
            if code == 14 { v[v.len() - k as usize] } else { v[k as usize - 1] }
        }
        16 => percentile_inc(&v, k)?,
        17 => percentile_inc(&v, k.trunc() / 4.0)?,
        18 => percentile_exc(&v, k)?,
        _ => percentile_exc(&v, k.trunc() / 4.0)?,
    })
}

#[cfg(test)]
mod tests {
    use crate::formula::functions::testing::*;

    fn data() -> Grid {
        Grid::with(&[
            ("A1", n(2.0)),
            ("A2", n(4.0)),
            ("A3", n(4.0)),
            ("A4", n(4.0)),
            ("A5", n(5.0)),
            ("A6", n(5.0)),
            ("A7", n(7.0)),
            ("A8", n(9.0)),
            ("B1", t("x")),
            ("B2", b(true)),
        ])
    }

    #[test]
    fn central_tendency_and_spread() {
        let g = data();
        assert_eq!(g.eval("AVERAGE(A1:A8)"), n(5.0));
        assert_eq!(g.eval("AVERAGE(B1:B2)"), err(ErrorKind::Div0));
        assert_eq!(g.eval("AVERAGEA(A1, B1:B2)"), n(1.0));
        assert_eq!(g.eval("STDEV.P(A1:A8)"), n(2.0));
        close(g.eval("STDEV.S(A1:A8)"), 2.138_089_935_299_395);
        assert_eq!(g.eval("STDEV(A1:A8)"), g.eval("STDEV.S(A1:A8)"));
        assert_eq!(g.eval("VAR.P(A1:A8)"), n(4.0));
        assert_eq!(g.eval("MEDIAN(A1:A8)"), n(4.5));
        assert_eq!(g.eval("MODE.SNGL(A1:A8)"), n(4.0));
        assert_eq!(g.eval("MODE(1,2,3)"), err(ErrorKind::NA));
        assert_eq!(g.eval_rows("MODE.MULT({1,1,2,2,3})"), vec![vec![n(1.0)], vec![n(2.0)]]);
        assert_eq!(g.eval("DEVSQ(A1:A8)"), n(32.0));
        assert_eq!(g.eval("AVEDEV(A1:A8)"), n(1.5));
        close(g.eval("GEOMEAN(A1:A8)"), 201_600f64.powf(1.0 / 8.0));
        close(g.eval("HARMEAN(A1:A8)"), 8.0 / (0.5 + 0.75 + 0.4 + 1.0 / 7.0 + 1.0 / 9.0));
        close(g.eval("TRIMMEAN(A1:A8, 0.25)"), 29.0 / 6.0);
        close(g.eval("SKEW(A1:A8)"), 0.818_487_553_311_878);
        close(g.eval("KURT(A1:A8)"), 0.940_625);
        assert_eq!(g.eval("MIN(A1:A8)"), n(2.0));
        assert_eq!(g.eval("MAXA(B1:B2)"), n(1.0));
    }

    #[test]
    fn counting() {
        let g = data();
        assert_eq!(g.eval("COUNT(A1:B9)"), n(8.0));
        assert_eq!(g.eval("COUNT(1, \"2\", \"x\", TRUE)"), n(3.0));
        assert_eq!(g.eval("COUNTA(A1:B9)"), n(10.0));
        assert_eq!(g.eval("COUNTBLANK(A1:B9)"), n(8.0));
        assert_eq!(g.eval("COUNTIF(A1:A8, \">4\")"), n(4.0));
        assert_eq!(g.eval("COUNTIF(A1:A20, \"\")"), n(12.0));
        assert_eq!(g.eval_rows("COUNTIF(A1:A8, {4,5})"), vec![vec![n(3.0), n(2.0)]]);
        assert_eq!(g.eval("COUNTIFS(A1:A8, \">=4\", A1:A8, \"<=5\")"), n(5.0));
        assert_eq!(g.eval("COUNTIFS(A:A, \"\")"), n(1_048_568.0));
        assert_eq!(g.eval("AVERAGEIF(A1:A8, \">4\")"), n(6.5));
        assert_eq!(g.eval("AVERAGEIFS(A1:A8, A1:A8, \"<5\")"), n(3.5));
        assert_eq!(g.eval("MAXIFS(A1:A8, A1:A8, \"<5\")"), n(4.0));
        assert_eq!(g.eval("MINIFS(A1:A8, A1:A8, \">100\")"), n(0.0));
    }

    #[test]
    fn order_statistics() {
        let g = data();
        assert_eq!(g.eval("LARGE(A1:A8, 2)"), n(7.0));
        assert_eq!(g.eval("SMALL(A1:A8, 1)"), n(2.0));
        assert_eq!(g.eval_rows("LARGE(A1:A8, {1;2})"), vec![vec![n(9.0)], vec![n(7.0)]]);
        assert_eq!(g.eval("SMALL(A1:A8, 9)"), err(ErrorKind::Num));
        assert_eq!(g.eval("RANK.EQ(5, A1:A8)"), n(3.0));
        assert_eq!(g.eval("RANK.AVG(4, A1:A8)"), n(6.0));
        assert_eq!(g.eval("RANK(4, A1:A8, 1)"), n(2.0));
        assert_eq!(g.eval("PERCENTILE.INC(A1:A8, 0.25)"), n(4.0));
        assert_eq!(g.eval("PERCENTILE.EXC(A1:A8, 0.25)"), n(4.0));
        assert_eq!(g.eval("QUARTILE.INC(A1:A8, 3)"), n(5.5));
        assert_eq!(g.eval("QUARTILE.EXC(A1:A8, 3)"), n(6.5));
        assert_eq!(g.eval("PERCENTRANK.INC(A1:A8, 5)"), n(0.571));
        assert_eq!(g.eval("PERCENTRANK.EXC(A1:A8, 5)"), n(0.555));
        assert_eq!(g.eval("PERCENTRANK.INC(A1:A8, 6)"), n(0.785));
        assert_eq!(g.eval_rows("FREQUENCY(A1:A8, {4;6})"), vec![vec![n(4.0)], vec![n(2.0)], vec![n(2.0)]]);
    }

    #[test]
    fn regression() {
        let g = Grid::with(&[
            ("A1", n(1.0)),
            ("A2", n(2.0)),
            ("A3", n(3.0)),
            ("A4", n(4.0)),
            ("B1", n(3.0)),
            ("B2", n(5.0)),
            ("B3", n(7.5)),
            ("B4", n(9.0)),
        ]);
        close(g.eval("SLOPE(B1:B4, A1:A4)"), 2.05);
        close(g.eval("INTERCEPT(B1:B4, A1:A4)"), 1.0);
        close(g.eval("FORECAST(5, B1:B4, A1:A4)"), 11.25);
        close(g.eval("CORREL(A1:A4, B1:B4)"), 0.995_861_643_492_383_5);
        close(g.eval("RSQ(B1:B4, A1:A4)"), 0.991_740_412_979_351_1);
        close(g.eval("COVARIANCE.P(A1:A4, B1:B4)"), 2.5625);
        close(g.eval("STEYX(B1:B4, A1:A4)"), 0.295_803_989_154_980_8);
        let trend = g.eval_rows("TREND(B1:B4, A1:A4, {5;6})");
        close(trend[0][0].clone(), 11.25);
        close(trend[1][0].clone(), 13.3);
        let line = g.eval_rows("LINEST(B1:B4, A1:A4, TRUE, TRUE)");
        close(line[0][0].clone(), 2.05);
        close(line[0][1].clone(), 1.0);
        close(line[2][0].clone(), 0.991_740_412_979_351_1);
        close(line[3][1].clone(), 2.0);
        let growth = g.eval_rows("GROWTH({2;4;8}, {1;2;3}, {4})");
        close(growth[0][0].clone(), 16.0);
    }

    #[test]
    fn subtotals_skip_nested_totals() {
        let g = Grid::with(&[("A1", n(1.0)), ("A2", n(2.0)), ("A3", err(ErrorKind::Div0)), ("A4", n(4.0))]);
        assert_eq!(g.eval("SUBTOTAL(9, A1:A2)"), n(3.0));
        assert_eq!(g.eval("SUBTOTAL(9, A1:A4)"), err(ErrorKind::Div0));
        assert_eq!(g.eval("AGGREGATE(9, 6, A1:A4)"), n(7.0));
        assert_eq!(g.eval("AGGREGATE(14, 6, A1:A4, 1)"), n(4.0));
        assert_eq!(g.eval("SUBTOTAL(1, A1:A2)"), n(1.5));
        assert_eq!(g.eval("SUBTOTAL(103, A1:A4)"), err(ErrorKind::Div0));
        assert_eq!(g.eval("AGGREGATE(3, 6, A1:A4)"), n(3.0));
    }

    #[test]
    fn subtotal_and_aggregate_skip_hidden_rows() {
        use crate::formula::eval::RowState;
        let mut g = Grid::with(&[("A1", n(1.0)), ("A2", n(10.0)), ("A3", n(100.0)), ("A4", n(1000.0))]);
        g.rows.insert(1, RowState::Filtered);
        g.rows.insert(2, RowState::Hidden);
        // 1–11 leave out filtered rows only; 101–111 every hidden row.
        assert_eq!(g.eval("SUBTOTAL(9, A1:A4)"), n(1101.0));
        assert_eq!(g.eval("SUBTOTAL(109, A1:A4)"), n(1001.0));
        assert_eq!(g.eval("SUBTOTAL(102, A1:A4)"), n(2.0));
        // AGGREGATE: odd options ignore hidden rows.
        assert_eq!(g.eval("AGGREGATE(9, 5, A1:A4)"), n(1001.0));
        assert_eq!(g.eval("AGGREGATE(9, 4, A1:A4)"), n(1111.0));
        // Plain SUM is not affected.
        assert_eq!(g.eval("SUM(A1:A4)"), n(1111.0));
    }

    #[test]
    fn distributions() {
        let g = Grid::default();
        close6(g.eval("NORM.DIST(42, 40, 1.5, TRUE)"), 0.908_788_780_274_132);
        close6(g.eval("NORM.DIST(42, 40, 1.5, FALSE)"), 0.109_340_049_783_996);
        close6(g.eval("NORM.INV(0.908789, 40, 1.5)"), 42.000_002_008_416_9);
        close6(g.eval("NORM.S.INV(0.908789)"), 1.333_334_673_6);
        close6(g.eval("NORMSDIST(1)"), 0.841_344_746_068_543);
        close6(g.eval("LOGNORM.DIST(4, 3.5, 1.2, TRUE)"), 0.039_083_555_706_800_5);
        close6(g.eval("EXPON.DIST(0.2, 10, TRUE)"), 0.864_664_716_763_387);
        close6(g.eval("POISSON.DIST(2, 5, TRUE)"), 0.124_652_019_483_081);
        close6(g.eval("POISSON.DIST(2, 5, FALSE)"), 0.084_224_337_488_568);
        close6(g.eval("BINOM.DIST(6, 10, 0.5, FALSE)"), 0.205_078_125);
        close6(g.eval("BINOM.DIST(6, 10, 0.5, TRUE)"), 0.828_125);
        assert_eq!(g.eval("BINOM.INV(6, 0.5, 0.75)"), n(4.0));
        close6(g.eval("NEGBINOM.DIST(10, 5, 0.25, TRUE)"), 0.313_514_058_249_49);
        close6(g.eval("HYPGEOM.DIST(1, 4, 8, 20, TRUE)"), 0.465_428_276_573_788);
        close6(g.eval("GAMMA.DIST(10.00001131, 9, 2, TRUE)"), 0.068_094_003_869_786_8);
        close6(g.eval("GAMMA.INV(0.068094, 9, 2)"), 10.000_011_191_437);
        close6(g.eval("BETA.DIST(2, 8, 10, TRUE, 1, 3)"), 0.685_470_581_054_687);
        close6(g.eval("BETA.INV(0.685470581, 8, 10, 1, 3)"), 1.999_999_998_8);
        close6(g.eval("CHISQ.DIST.RT(18.307, 10)"), 0.050_000_589_8);
        close6(g.eval("CHISQ.INV.RT(0.050001, 10)"), 18.306_973_456_961);
        close6(g.eval("T.DIST(60, 1, TRUE)"), 0.994_695_326_367_3);
        close6(g.eval("T.DIST.2T(1.959999998, 60)"), 0.054_644_929_5);
        close6(g.eval("T.INV(0.75, 2)"), 0.816_496_580_927_7);
        close6(g.eval("T.INV.2T(0.546449, 60)"), 0.606_533_011_7);
        close6(g.eval("TDIST(1.96, 60, 2)"), 0.054_644_929_1);
        close6(g.eval("F.DIST(15.2069, 6, 4, TRUE)"), 0.990_000_043_6);
        close6(g.eval("F.INV(0.01, 6, 4)"), 0.109_309_914_8);
        close6(g.eval("WEIBULL.DIST(105, 20, 100, TRUE)"), 0.929_581_390_9);
        close6(g.eval("CONFIDENCE.NORM(0.05, 2.5, 50)"), 0.692_951_912_8);
        close6(g.eval("CONFIDENCE.T(0.05, 1, 50)"), 0.284_196_855_9);
        close6(g.eval("GAMMA(2.5)"), 1.329_340_388_179_14);
        close6(g.eval("GAMMALN(4.5)"), 2.453_736_570_842_44);
        close6(g.eval("FISHER(0.75)"), 0.972_955_074_527_657);
        close6(g.eval("ERF(1)"), 0.842_700_792_949_715);
        close6(g.eval("PHI(0.75)"), 0.301_137_432_154_804);
        assert_eq!(g.eval("NORM.DIST(1, 0, 0, TRUE)"), err(ErrorKind::Num));
    }

    #[test]
    fn tests_of_significance() {
        let g = Grid::with(&[
            ("A1", n(3.0)),
            ("A2", n(4.0)),
            ("A3", n(5.0)),
            ("A4", n(8.0)),
            ("A5", n(9.0)),
            ("A6", n(1.0)),
            ("A7", n(2.0)),
            ("A8", n(4.0)),
            ("A9", n(5.0)),
            ("B1", n(6.0)),
            ("B2", n(19.0)),
            ("B3", n(3.0)),
            ("B4", n(2.0)),
            ("B5", n(14.0)),
            ("B6", n(4.0)),
            ("B7", n(5.0)),
            ("B8", n(17.0)),
            ("B9", n(1.0)),
        ]);
        close(g.eval("T.TEST(A1:A9, B1:B9, 2, 1)"), 0.196_015_784_925);
        close(g.eval("F.TEST(A1:A9, B1:B9)"), 0.012_763_404_751_747_4);
        close(g.eval("Z.TEST(A1:A9, 4)"), 0.261_026_361_857_644);
        let c = Grid::with(&[
            ("A1", n(58.0)),
            ("A2", n(11.0)),
            ("A3", n(10.0)),
            ("B1", n(35.0)),
            ("B2", n(25.0)),
            ("B3", n(23.0)),
            ("C1", n(45.35)),
            ("C2", n(17.56)),
            ("C3", n(16.09)),
            ("D1", n(47.65)),
            ("D2", n(18.44)),
            ("D3", n(16.91)),
        ]);
        close6(c.eval("CHISQ.TEST(A1:B3, C1:D3)"), 0.000_308_192);
    }

    #[test]
    fn aggregates_skip_text_blanks_and_keep_errors() {
        let g = Grid::with(&[
            ("A1", t("Item")),
            ("B1", t("Qty")),
            ("A2", t("Apple")),
            ("B2", n(10.0)),
            ("A3", t("Banana")),
            ("B3", n(5.0)),
            ("A4", t("pie")),
            ("B4", n(2.0)),
            ("C1", n(4.0)),
            ("C3", n(8.0)),
            ("D1", n(1.0)),
            ("D2", err(ErrorKind::Div0)),
        ]);
        assert_eq!(g.eval("AVERAGE(B1:B5)"), n(17.0 / 3.0));
        assert_eq!(g.eval("COUNT(A1:B5)"), n(3.0));
        assert_eq!(g.eval("COUNTA(A1:B5)"), n(8.0));
        assert_eq!(g.eval("MAX(B1:B9, 99)"), n(99.0));
        assert_eq!(g.eval("MAX(Z1:Z9)"), n(0.0));
        // C2 is blank: the average is of two numbers, not three.
        assert_eq!(g.eval("AVERAGE(C1:C3)"), n(6.0));
        assert_eq!(g.eval("SUM(D1:D2)"), err(ErrorKind::Div0));
        assert_eq!(g.eval("COUNT(D1:D2)"), n(1.0));
        assert_eq!(g.eval("COUNTA(D1:D2)"), n(2.0));
        assert_eq!(g.eval("IFERROR(SUM(D1:D2), -1)"), n(-1.0));
        assert_eq!(g.eval("COUNTIF(B1:B10, \"\")"), n(6.0));
        assert_eq!(g.eval("COUNTIF(B1:B10, \"<>\")"), n(4.0));
        assert_eq!(g.eval("COUNTIF(5, 5)"), err(ErrorKind::Value));
    }

    #[test]
    fn huge_binomial_inputs_finish() {
        let g = Grid::default();
        // Whole range: the probabilities add up to 1.
        close6(g.eval("BINOM.DIST.RANGE(1E+12, 0.5, 0, 1E+12)"), 1.0);
        close6(g.eval("BINOM.DIST.RANGE(1E+8, 0.5, 0, 5E+7)"), 0.500_039_894);
        // The median of a fair binomial is n/2.
        close(g.eval("BINOM.INV(1E+12, 0.5, 0.5)"), 5e11);
        // Small n still adds term by term, as before.
        close(g.eval("BINOM.INV(6, 0.5, 0.75)"), 4.0);
        assert_eq!(g.eval("HYPGEOM.DIST(5E+7, 1E+8, 1E+15, 2E+15, TRUE)"), err(ErrorKind::Num));
    }
}
