//! Dates and times. Dates are Excel serial numbers in the 1900 system:
//! serial 1 is 1900-01-01, and 60 is the 29 February 1900 that Excel
//! (copying Lotus 1-2-3) pretends existed. Times are fractions of a day.

use crate::formula::eval::{to_number, Val};
use crate::formula::functions::{done, each_value, lift, num, Args, S, R};
use crate::formula::value::{coerce_text_to_number, ErrorKind, Value};

pub(super) const NAMES: &[&str] = &[
    "DATE", "TIME", "YEAR", "MONTH", "DAY", "HOUR", "MINUTE", "SECOND", "TODAY", "NOW", "WEEKDAY", "WEEKNUM",
    "ISOWEEKNUM", "EDATE", "EOMONTH", "DATEDIF", "DAYS", "DAYS360", "NETWORKDAYS", "NETWORKDAYS.INTL", "WORKDAY",
    "WORKDAY.INTL", "YEARFRAC", "DATEVALUE", "TIMEVALUE",
];

/// The largest serial (9999-12-31).
const MAX_SERIAL: f64 = 2_958_465.0;

pub(super) fn call(name: &str, a: &Args) -> Option<Val> {
    Some(match name {
        "DATE" => lift(a, 3, 3, |s| date(s.num(0)?.trunc(), s.num(1)?.trunc(), s.num(2)?.trunc())),
        "TIME" => lift(a, 3, 3, |s| {
            let secs = s.num(0)?.trunc() * 3600.0 + s.num(1)?.trunc() * 60.0 + s.num(2)?.trunc();
            if secs < 0.0 || s.num(0)? >= 32768.0 {
                return Err(ErrorKind::Num);
            }
            num(secs.rem_euclid(86_400.0) / 86_400.0)
        }),
        "YEAR" => lift(a, 1, 1, |s| part(s, |y, _, _| y as f64)),
        "MONTH" => lift(a, 1, 1, |s| part(s, |_, m, _| m as f64)),
        "DAY" => lift(a, 1, 1, |s| part(s, |_, _, d| d as f64)),
        "HOUR" => lift(a, 1, 1, |s| num((seconds_of_day(date_arg(s.get(0))?) / 3600) as f64)),
        "MINUTE" => lift(a, 1, 1, |s| num((seconds_of_day(date_arg(s.get(0))?) / 60 % 60) as f64)),
        "SECOND" => lift(a, 1, 1, |s| num((seconds_of_day(date_arg(s.get(0))?) % 60) as f64)),
        "TODAY" => done(a.arity(0, 0).map(|_| Value::Number(a.ev.ctx.today()))),
        "NOW" => done(a.arity(0, 0).map(|_| Value::Number(a.ev.ctx.now()))),
        "WEEKDAY" => lift(a, 1, 2, |s| {
            let d = day_arg(s.get(0))?;
            num(weekday(d, s.int_or(1, 1)?)? as f64)
        }),
        "WEEKNUM" => lift(a, 1, 2, |s| {
            let d = day_arg(s.get(0))?;
            num(weeknum(d, s.int_or(1, 1)?)? as f64)
        }),
        "ISOWEEKNUM" => lift(a, 1, 1, |s| num(iso_week(day_arg(s.get(0))?) as f64)),
        "EDATE" => lift(a, 2, 2, |s| {
            let d = day_arg(s.get(0))?;
            add_months(d, s.num(1)?.trunc(), false)
        }),
        "EOMONTH" => lift(a, 2, 2, |s| {
            let d = day_arg(s.get(0))?;
            add_months(d, s.num(1)?.trunc(), true)
        }),
        "DATEDIF" => lift(a, 3, 3, |s| datedif(day_arg(s.get(0))?, day_arg(s.get(1))?, &s.text(2)?)),
        "DAYS" => lift(a, 2, 2, |s| num(day_arg(s.get(0))? - day_arg(s.get(1))?)),
        "DAYS360" => lift(a, 2, 3, |s| num(days360(day_arg(s.get(0))?, day_arg(s.get(1))?, s.bool_or(2, false)?))),
        "NETWORKDAYS" => done(networkdays(a, false)),
        "NETWORKDAYS.INTL" => done(networkdays(a, true)),
        "WORKDAY" => done(workday(a, false)),
        "WORKDAY.INTL" => done(workday(a, true)),
        "YEARFRAC" => lift(a, 2, 3, |s| yearfrac(day_arg(s.get(0))?, day_arg(s.get(1))?, s.int_or(2, 0)?)),
        "DATEVALUE" => lift(a, 1, 1, |s| match s.get(0) {
            Value::Text(t) => parse_date_time(t).map(|x| Value::Number(x.floor())).ok_or(ErrorKind::Value),
            Value::Error(e) => Err(*e),
            _ => Err(ErrorKind::Value),
        }),
        "TIMEVALUE" => lift(a, 1, 1, |s| match s.get(0) {
            Value::Text(t) => parse_date_time(t).map(|x| Value::Number(x - x.floor())).ok_or(ErrorKind::Value),
            Value::Error(e) => Err(*e),
            _ => Err(ErrorKind::Value),
        }),
        _ => return None,
    })
}

// ------------------------------------------------------------- calendar

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// Serial number of a date, with Excel's overflow rules: month 13 is
/// January of the next year, day 0 the last day of the previous month.
/// `None` before 1900-01-00 or after 9999-12-31.
pub(crate) fn serial_from_ymd(y: i64, m: i64, d: i64) -> Option<f64> {
    let y = y + (m - 1).div_euclid(12);
    let m = (m - 1).rem_euclid(12) + 1;
    let mut first = days_from_civil(y, m, 1) + 25_569;
    if first < 61 {
        // January and February 1900 are one day earlier in Excel's calendar.
        first -= 1;
    }
    let serial = (first + d - 1) as f64;
    (0.0..=MAX_SERIAL).contains(&serial).then_some(serial)
}

/// (year, month, day) of a serial, including Excel's 1900-02-29 and the
/// "day zero" 1900-01-00.
pub(crate) fn ymd_from_serial(serial: f64) -> (i64, u32, u32) {
    let s = serial.floor() as i64;
    match s {
        i64::MIN..=0 => (1900, 1, 0),
        60 => (1900, 2, 29),
        1..=59 => civil_from_days(s + 1 - 25_569),
        _ => civil_from_days(s - 25_569),
    }
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        2 if is_leap(y) || y == 1900 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn date(y: f64, m: f64, d: f64) -> R<Value> {
    if !(0.0..10_000.0).contains(&y) {
        return Err(ErrorKind::Num);
    }
    let y = if y < 1900.0 { y + 1900.0 } else { y };
    if m.abs() > 1e6 || d.abs() > 1e8 {
        return Err(ErrorKind::Num);
    }
    serial_from_ymd(y as i64, m as i64, d as i64).map(Value::Number).ok_or(ErrorKind::Num)
}

/// A date argument: a number, or text Excel reads as a date.
fn date_arg(v: &Value) -> R<f64> {
    let x = match v {
        Value::Text(t) => match coerce_text_to_number(t) {
            Some(n) => n,
            None => parse_date_time(t).ok_or(ErrorKind::Value)?,
        },
        other => to_number(other)?,
    };
    if !(0.0..MAX_SERIAL + 1.0).contains(&x) {
        return Err(ErrorKind::Num);
    }
    Ok(x)
}

/// A date argument without its time.
fn day_arg(v: &Value) -> R<f64> {
    date_arg(v).map(f64::floor)
}

fn part(s: &S, f: fn(i64, u32, u32) -> f64) -> R<Value> {
    let (y, m, d) = ymd_from_serial(date_arg(s.get(0))?);
    num(f(y, m, d))
}

/// Seconds into the day, rounded to the nearest second as Excel does.
fn seconds_of_day(x: f64) -> u64 {
    let secs = ((x - x.floor()) * 86_400.0).round() as u64;
    secs.min(86_399)
}

/// Weekday, 0 = Sunday.
fn dow(serial: f64) -> i64 {
    (serial as i64 - 1).rem_euclid(7)
}

fn weekday(serial: f64, kind: i64) -> R<i64> {
    let d = dow(serial); // 0 = Sunday
    let first = match kind {
        1 | 17 => 0, // Sunday first
        2 | 11 => 1,
        3 => return Ok((d + 6) % 7),
        12..=16 => kind - 10,
        _ => return Err(ErrorKind::Num),
    };
    Ok((d - first).rem_euclid(7) + 1)
}

fn weeknum(serial: f64, kind: i64) -> R<i64> {
    if kind == 21 {
        return Ok(iso_week(serial));
    }
    let first = match kind {
        1 | 17 => 0,
        2 | 11 => 1,
        12..=16 => kind - 10,
        _ => return Err(ErrorKind::Num),
    };
    let (y, _, _) = ymd_from_serial(serial);
    let jan1 = serial_from_ymd(y, 1, 1).unwrap_or(1.0);
    let offset = (dow(jan1) - first).rem_euclid(7);
    Ok(((serial - jan1) as i64 + offset) / 7 + 1)
}

fn iso_week(serial: f64) -> i64 {
    let monday_based = (dow(serial) + 6) % 7; // 0 = Monday
    // The Thursday of this week decides the year.
    let thursday = serial - monday_based as f64 + 3.0;
    let (y, _, _) = ymd_from_serial(thursday);
    let jan1 = serial_from_ymd(y, 1, 1).unwrap_or(1.0);
    ((thursday - jan1) as i64) / 7 + 1
}

fn add_months(serial: f64, months: f64, end_of_month: bool) -> R<Value> {
    let (y, m, d) = ymd_from_serial(serial);
    let total = y * 12 + i64::from(m) - 1 + months as i64;
    let (ny, nm) = (total.div_euclid(12), (total.rem_euclid(12) + 1) as u32);
    if !(1900..=9999).contains(&ny) {
        return Err(ErrorKind::Num);
    }
    let last = days_in_month(ny, nm);
    let day = if end_of_month { last } else { d.min(last) };
    serial_from_ymd(ny, i64::from(nm), i64::from(day)).map(Value::Number).ok_or(ErrorKind::Num)
}

fn datedif(start: f64, end: f64, unit: &str) -> R<Value> {
    if start > end {
        return Err(ErrorKind::Num);
    }
    let (y1, m1, d1) = ymd_from_serial(start);
    let (y2, m2, d2) = ymd_from_serial(end);
    let months = (y2 - y1) * 12 + i64::from(m2) - i64::from(m1) - i64::from(d2 < d1);
    let r = match unit.to_ascii_uppercase().as_str() {
        "Y" => months / 12,
        "M" => months,
        "D" => (end - start) as i64,
        "YM" => months % 12,
        "MD" => {
            if d2 >= d1 {
                i64::from(d2 - d1)
            } else {
                // Days from d1 in the previous month to d2.
                let (py, pm) = if m2 == 1 { (y2 - 1, 12) } else { (y2, m2 - 1) };
                i64::from(days_in_month(py, pm)) - i64::from(d1) + i64::from(d2)
            }
        }
        "YD" => {
            let years = months / 12;
            let anniversary = serial_from_ymd(y1 + years, i64::from(m1), i64::from(d1)).ok_or(ErrorKind::Num)?;
            (end - anniversary) as i64
        }
        _ => return Err(ErrorKind::Num),
    };
    num(r as f64)
}

fn days360(start: f64, end: f64, european: bool) -> f64 {
    let (y1, m1, mut d1) = ymd_from_serial(start);
    let (y2, m2, mut d2) = ymd_from_serial(end);
    if european {
        d1 = d1.min(30);
        d2 = d2.min(30);
    } else {
        let last_of_feb = |y: i64, m: u32, d: u32| m == 2 && d == days_in_month(y, 2);
        if last_of_feb(y1, m1, d1) {
            d1 = 30;
        }
        if d1 == 31 {
            d1 = 30;
        }
        if d2 == 31 && d1 >= 30 {
            d2 = 30;
        }
    }
    ((y2 - y1) * 360 + (i64::from(m2) - i64::from(m1)) * 30 + i64::from(d2) - i64::from(d1)) as f64
}

/// Which weekdays (0 = Sunday) are weekend days, from a WORKDAY.INTL
/// weekend argument: a number 1–7 or 11–17, or a seven-character mask
/// starting Monday ("0000011").
fn weekend_mask(v: Option<Value>) -> R<[bool; 7]> {
    let mut mask = [false; 7];
    match v {
        None | Some(Value::Empty) => {
            mask[0] = true;
            mask[6] = true;
        }
        Some(Value::Text(t)) => {
            let chars: Vec<char> = t.chars().collect();
            if chars.len() != 7 || chars.iter().any(|c| *c != '0' && *c != '1') {
                return Err(ErrorKind::Value);
            }
            for (i, c) in chars.iter().enumerate() {
                mask[(i + 1) % 7] = *c == '1';
            }
            if mask.iter().all(|&w| w) {
                return Err(ErrorKind::Value);
            }
        }
        Some(Value::Error(e)) => return Err(e),
        Some(other) => {
            let n = to_number(&other)?.trunc() as i64;
            match n {
                1..=7 => {
                    // 1: Sat+Sun, 2: Sun+Mon, … 7: Fri+Sat.
                    let a = (n + 5) % 7;
                    mask[a as usize] = true;
                    mask[((a + 1) % 7) as usize] = true;
                }
                11..=17 => mask[((n - 11) % 7) as usize] = true,
                _ => return Err(ErrorKind::Num),
            }
        }
    }
    Ok(mask)
}

fn holidays(a: &Args, i: usize) -> R<Vec<f64>> {
    let mut out = Vec::new();
    if a.has(i) {
        each_value(a, i..i + 1, &mut |v, _| {
            out.push(day_arg(v)?);
            Ok(())
        })?;
    }
    out.sort_by(f64::total_cmp);
    Ok(out)
}

fn is_workday(d: f64, mask: &[bool; 7], hols: &[f64]) -> bool {
    !mask[dow(d) as usize] && hols.binary_search_by(|h| h.total_cmp(&d)).is_err()
}

fn networkdays(a: &Args, intl: bool) -> R<Value> {
    a.arity(2, if intl { 4 } else { 3 })?;
    let start = day_arg(&a.value(0))?;
    let end = day_arg(&a.value(1))?;
    let mask = if intl { weekend_mask(a.has(2).then(|| a.value(2)))? } else { weekend_mask(None)? };
    let hols = holidays(a, if intl { 3 } else { 2 })?;
    let (lo, hi, sign) = if start <= end { (start, end, 1.0) } else { (end, start, -1.0) };
    // Whole weeks at once, then the remainder day by day.
    let days = (hi - lo) as i64 + 1;
    let per_week = mask.iter().filter(|w| !**w).count() as i64;
    let mut count = days / 7 * per_week;
    let mut d = lo + (days / 7 * 7) as f64;
    while d <= hi {
        count += i64::from(!mask[dow(d) as usize]);
        d += 1.0;
    }
    count -= hols.iter().filter(|&&h| h >= lo && h <= hi && !mask[dow(h) as usize]).count() as i64;
    num(sign * count as f64)
}

fn workday(a: &Args, intl: bool) -> R<Value> {
    a.arity(2, if intl { 4 } else { 3 })?;
    let mut d = day_arg(&a.value(0))?;
    let n = a.num(1)?.trunc();
    let mask = if intl { weekend_mask(a.has(2).then(|| a.value(2)))? } else { weekend_mask(None)? };
    let hols = holidays(a, if intl { 3 } else { 2 })?;
    if n.abs() > 1e7 {
        return Err(ErrorKind::Num);
    }
    let step = if n < 0.0 { -1.0 } else { 1.0 };
    let mut left = n.abs() as i64;
    while left > 0 {
        d += step;
        if !(1.0..=MAX_SERIAL).contains(&d) {
            return Err(ErrorKind::Num);
        }
        if is_workday(d, &mask, &hols) {
            left -= 1;
        }
    }
    num(d)
}

fn yearfrac(start: f64, end: f64, basis: i64) -> R<Value> {
    let (start, end) = if start <= end { (start, end) } else { (end, start) };
    let r = match basis {
        0 => {
            let (y1, m1, mut d1) = ymd_from_serial(start);
            let (y2, m2, mut d2) = ymd_from_serial(end);
            let last_feb = |y: i64, m: u32, d: u32| m == 2 && d == days_in_month(y, 2);
            if last_feb(y1, m1, d1) && last_feb(y2, m2, d2) {
                d2 = 30;
            }
            if last_feb(y1, m1, d1) {
                d1 = 30;
            }
            if d2 == 31 && d1 >= 30 {
                d2 = 30;
            }
            if d1 == 31 {
                d1 = 30;
            }
            ((y2 - y1) * 360 + (i64::from(m2) - i64::from(m1)) * 30 + i64::from(d2) - i64::from(d1)) as f64 / 360.0
        }
        1 => {
            let (y1, m1, d1) = ymd_from_serial(start);
            let (y2, _, _) = ymd_from_serial(end);
            let next = serial_from_ymd(y1 + 1, i64::from(m1), i64::from(d1)).unwrap_or(f64::MAX);
            let days = end - start;
            if end <= next {
                // Within a year: 366 if a 29 February falls in the span.
                let feb29 = |y: i64| if is_leap(y) { serial_from_ymd(y, 2, 29) } else { None };
                let includes_leap = (y1..=y2).filter_map(feb29).any(|f| f >= start && f <= end)
                    || (y1 == y2 && is_leap(y1));
                days / if includes_leap { 366.0 } else { 365.0 }
            } else {
                let years = (y2 - y1 + 1) as f64;
                let total = serial_from_ymd(y2 + 1, 1, 1).unwrap_or(MAX_SERIAL) - serial_from_ymd(y1, 1, 1).unwrap_or(1.0);
                days / (total / years)
            }
        }
        2 => (end - start) / 360.0,
        3 => (end - start) / 365.0,
        4 => days360(start, end, true) / 360.0,
        _ => return Err(ErrorKind::Num),
    };
    num(r)
}

// ------------------------------------------------------------- parsing

const MONTH_NAMES: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

fn month_from_name(s: &str) -> Option<i64> {
    let l = s.to_ascii_lowercase();
    if l.len() < 3 {
        return None;
    }
    MONTH_NAMES.iter().position(|m| l.starts_with(m)).map(|i| i as i64 + 1)
}

/// Parse a time of day: `13:45`, `1:45:30 PM`, `9 am`, `12:00:00.5`.
fn parse_time(s: &str) -> Option<f64> {
    let t = s.trim().to_ascii_lowercase();
    let (body, pm) = if let Some(b) = t.strip_suffix("pm").or_else(|| t.strip_suffix("p")) {
        (b.trim(), Some(true))
    } else if let Some(b) = t.strip_suffix("am").or_else(|| t.strip_suffix("a")) {
        (b.trim(), Some(false))
    } else {
        (t.as_str(), None)
    };
    let parts: Vec<&str> = body.split(':').collect();
    if parts.len() > 3 || (parts.len() == 1 && pm.is_none()) {
        return None;
    }
    let h: f64 = parts[0].trim().parse().ok()?;
    let m: f64 = parts.get(1).map_or(Some(0.0), |p| p.trim().parse().ok())?;
    let sec: f64 = parts.get(2).map_or(Some(0.0), |p| p.trim().parse().ok())?;
    if h < 0.0 || m < 0.0 || !(0.0..60.0).contains(&sec) || m >= 60.0 || h.fract() != 0.0 || m.fract() != 0.0 {
        return None;
    }
    let h = match pm {
        Some(p) => {
            if !(1.0..=12.0).contains(&h) {
                return None;
            }
            (h % 12.0) + if p { 12.0 } else { 0.0 }
        }
        None => h,
    };
    Some((h * 3600.0 + m * 60.0 + sec) / 86_400.0)
}

/// Parse a date: `2024-03-05`, `3/5/2024` (month first), `5-Mar-2024`,
/// `March 5, 2024`, `5 March 2024`, `Mar 2024`.
fn parse_date(s: &str) -> Option<f64> {
    let s = s.trim().trim_end_matches(',');
    let year = |y: &str| -> Option<i64> {
        let n: i64 = y.parse().ok()?;
        match y.len() {
            1 | 2 => Some(if n < 30 { 2000 + n } else { 1900 + n }),
            4 => Some(n),
            _ => None,
        }
    };
    let ymd = |y: i64, m: i64, d: i64| -> Option<f64> {
        if !(1..=12).contains(&m) || d < 1 || d > i64::from(days_in_month(y, m as u32)) || !(1900..=9999).contains(&y) {
            return None;
        }
        serial_from_ymd(y, m, d)
    };
    let parts: Vec<&str> = s.split(['-', '/', ' ', ',', '.']).filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        [a, b, c] => {
            let num = |x: &str| x.parse::<i64>().ok();
            if a.len() == 4 {
                let m = num(b).or_else(|| month_from_name(b))?;
                return ymd(num(a)?, m, num(c)?);
            }
            if let Some(m) = month_from_name(a) {
                return ymd(year(c)?, m, num(b)?);
            }
            if let Some(m) = month_from_name(b) {
                return ymd(year(c)?, m, num(a)?);
            }
            ymd(year(c)?, num(a)?, num(b)?)
        }
        [a, b] => {
            // "Mar 2024", "5-Mar" (current year is unknown here: use 1st of month or treat as invalid).
            if let Some(m) = month_from_name(a) {
                return ymd(year(b)?, m, 1);
            }
            if let Some(m) = month_from_name(b) {
                let y: i64 = a.parse().ok()?;
                if a.len() == 4 {
                    return ymd(y, m, 1);
                }
                return None;
            }
            None
        }
        _ => None,
    }
}

/// Parse text as a date, a time, or both (`2024-03-05 14:30`,
/// `2024-03-05T14:30:00`). Returns the serial number.
pub(crate) fn parse_date_time(text: &str) -> Option<f64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(time) = parse_time(t) {
        return Some(time);
    }
    if let Some(d) = parse_date(t) {
        return Some(d);
    }
    // Date and time: split at 'T' or at the last space before a ':'.
    let split = t.find('T').filter(|&i| t[..i].chars().all(|c| c.is_ascii_digit() || c == '-')).or_else(|| {
        let colon = t.find(':')?;
        t[..colon].rfind(' ')
    })?;
    let (d, rest) = t.split_at(split);
    let rest = rest.trim_start_matches('T').trim();
    Some(parse_date(d)? + parse_time(rest)?)
}

#[cfg(test)]
mod tests {
    use crate::formula::functions::testing::*;

    #[test]
    fn serials() {
        let g = Grid::default();
        assert_eq!(g.eval("DATE(1900, 1, 1)"), n(1.0));
        assert_eq!(g.eval("DATE(1900, 2, 29)"), n(60.0));
        assert_eq!(g.eval("DATE(1900, 3, 1)"), n(61.0));
        assert_eq!(g.eval("DATE(2024, 3, 15)"), n(45366.0));
        assert_eq!(g.eval("DATE(2024, 14, 1)"), n(45689.0)); // 2025-02-01
        assert_eq!(g.eval("DATE(2024, 3, 0)"), n(45351.0)); // 2024-02-29
        assert_eq!(g.eval("DATE(124, 1, 1)"), g.eval("DATE(2024, 1, 1)"));
        assert_eq!(g.eval("DATE(10000, 1, 1)"), err(ErrorKind::Num));
        assert_eq!(g.eval("YEAR(45366)"), n(2024.0));
        assert_eq!(g.eval("MONTH(45366)"), n(3.0));
        assert_eq!(g.eval("DAY(60)"), n(29.0));
        assert_eq!(g.eval("DAY(0)"), n(0.0));
        assert_eq!(g.eval("YEAR(\"2024-03-15\")"), n(2024.0));
        assert_eq!(g.eval("TIME(14, 30, 0)"), n(14.5 / 24.0));
        assert_eq!(g.eval("TIME(25, 0, 0)"), n(1.0 / 24.0));
        assert_eq!(g.eval("HOUR(0.75)"), n(18.0));
        assert_eq!(g.eval("MINUTE(TIME(1, 59, 59.9))"), n(59.0));
        assert_eq!(g.eval("SECOND(\"12:00:30\")"), n(30.0));
        assert_eq!(g.eval("TODAY()"), n(46000.0));
        assert_eq!(g.eval("TODAY(1)"), err(ErrorKind::Value));
    }

    #[test]
    fn weekdays_and_weeks() {
        let g = Grid::default();
        // 2024-03-15 is a Friday.
        assert_eq!(g.eval("WEEKDAY(45366)"), n(6.0));
        assert_eq!(g.eval("WEEKDAY(45366, 2)"), n(5.0));
        assert_eq!(g.eval("WEEKDAY(45366, 3)"), n(4.0));
        assert_eq!(g.eval("WEEKDAY(45366, 16)"), n(7.0));
        assert_eq!(g.eval("WEEKDAY(45366, 9)"), err(ErrorKind::Num));
        assert_eq!(g.eval("WEEKNUM(DATE(2024, 3, 15))"), n(11.0));
        assert_eq!(g.eval("WEEKNUM(DATE(2024, 1, 1), 2)"), n(1.0));
        assert_eq!(g.eval("WEEKNUM(DATE(2023, 12, 31))"), n(53.0));
        assert_eq!(g.eval("ISOWEEKNUM(DATE(2021, 1, 3))"), n(53.0));
        assert_eq!(g.eval("ISOWEEKNUM(DATE(2024, 12, 30))"), n(1.0));
        assert_eq!(g.eval("WEEKNUM(DATE(2024, 12, 30), 21)"), n(1.0));
    }

    #[test]
    fn date_arithmetic() {
        let g = Grid::default();
        assert_eq!(g.eval("EDATE(DATE(2024, 1, 31), 1)"), g.eval("DATE(2024, 2, 29)"));
        assert_eq!(g.eval("EDATE(DATE(2024, 3, 31), -13)"), g.eval("DATE(2023, 2, 28)"));
        assert_eq!(g.eval("EOMONTH(DATE(2024, 1, 15), 1)"), g.eval("DATE(2024, 2, 29)"));
        assert_eq!(g.eval("EOMONTH(DATE(2024, 1, 15), -1)"), g.eval("DATE(2023, 12, 31)"));
        assert_eq!(g.eval("DATEDIF(DATE(2001,6,1), DATE(2024,3,15), \"Y\")"), n(22.0));
        assert_eq!(g.eval("DATEDIF(DATE(2001,6,1), DATE(2024,3,15), \"M\")"), n(273.0));
        assert_eq!(g.eval("DATEDIF(DATE(2001,6,1), DATE(2024,3,15), \"YM\")"), n(9.0));
        assert_eq!(g.eval("DATEDIF(DATE(2001,6,20), DATE(2024,3,15), \"MD\")"), n(24.0));
        assert_eq!(g.eval("DATEDIF(DATE(2001,6,1), DATE(2024,3,15), \"YD\")"), n(288.0));
        assert_eq!(g.eval("DATEDIF(2, 1, \"D\")"), err(ErrorKind::Num));
        assert_eq!(g.eval("DAYS(DATE(2024,3,15), DATE(2024,1,1))"), n(74.0));
        assert_eq!(g.eval("DAYS360(DATE(2024,1,31), DATE(2024,3,31))"), n(60.0));
        assert_eq!(g.eval("DAYS360(DATE(2024,2,29), DATE(2024,3,31))"), n(30.0));
        assert_eq!(g.eval("DAYS360(DATE(2024,1,31), DATE(2024,3,31), TRUE)"), n(60.0));
    }

    #[test]
    fn working_days() {
        let g = Grid::with(&[("A1", n(45366.0)), ("A2", n(45369.0))]); // Fri 15 Mar, Mon 18 Mar 2024
        assert_eq!(g.eval("NETWORKDAYS(DATE(2024,3,1), DATE(2024,3,31))"), n(21.0));
        assert_eq!(g.eval("NETWORKDAYS(DATE(2024,3,1), DATE(2024,3,31), A1:A2)"), n(19.0));
        assert_eq!(g.eval("NETWORKDAYS(DATE(2024,3,31), DATE(2024,3,1))"), n(-21.0));
        assert_eq!(g.eval("NETWORKDAYS.INTL(DATE(2024,3,1), DATE(2024,3,31), 7)"), n(21.0));
        assert_eq!(g.eval("NETWORKDAYS.INTL(DATE(2024,3,1), DATE(2024,3,31), \"0000001\")"), n(26.0));
        assert_eq!(g.eval("NETWORKDAYS.INTL(DATE(2024,3,1), DATE(2024,3,31), 11)"), n(26.0));
        assert_eq!(g.eval("WORKDAY(DATE(2024,3,15), 1)"), n(45369.0));
        assert_eq!(g.eval("WORKDAY(DATE(2024,3,15), 1, A2)"), n(45370.0));
        assert_eq!(g.eval("WORKDAY(DATE(2024,3,18), -1)"), n(45366.0));
        assert_eq!(g.eval("WORKDAY.INTL(DATE(2024,3,15), 1, 7)"), n(45368.0));
    }

    #[test]
    fn year_fractions() {
        let g = Grid::default();
        close(g.eval("YEARFRAC(DATE(2012,1,1), DATE(2012,7,30))"), 0.580_555_555_556);
        close(g.eval("YEARFRAC(DATE(2012,1,1), DATE(2012,7,30), 1)"), 0.576_502_732_240);
        close(g.eval("YEARFRAC(DATE(2012,1,1), DATE(2012,7,30), 3)"), 0.578_082_191_781);
        close(g.eval("YEARFRAC(DATE(2010,1,1), DATE(2013,1,1), 1)"), 1096.0 / 365.25);
        close(g.eval("YEARFRAC(DATE(2012,1,1), DATE(2012,7,30), 2)"), 0.586_111_111_111);
        close(g.eval("YEARFRAC(DATE(2012,1,31), DATE(2012,7,30), 4)"), 0.5);
    }

    #[test]
    fn parsing() {
        let g = Grid::default();
        assert_eq!(g.eval("DATEVALUE(\"2024-03-15\")"), n(45366.0));
        assert_eq!(g.eval("DATEVALUE(\"3/15/2024\")"), n(45366.0));
        assert_eq!(g.eval("DATEVALUE(\"15-Mar-2024\")"), n(45366.0));
        assert_eq!(g.eval("DATEVALUE(\"March 15, 2024\")"), n(45366.0));
        assert_eq!(g.eval("DATEVALUE(\"2024-03-15 18:00\")"), n(45366.0));
        assert_eq!(g.eval("DATEVALUE(\"2/30/2024\")"), err(ErrorKind::Value));
        assert_eq!(g.eval("TIMEVALUE(\"6:00 PM\")"), n(0.75));
        assert_eq!(g.eval("TIMEVALUE(\"2024-03-15T18:00:00\")"), n(0.75));
        assert_eq!(g.eval("TIMEVALUE(\"25:00\")"), n(25.0 / 24.0 - 1.0));
        assert_eq!(g.eval("TIMEVALUE(\"x\")"), err(ErrorKind::Value));
    }
}
