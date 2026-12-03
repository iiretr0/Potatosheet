//! Excel number format codes, as used by `TEXT(value, "0.00")` (and by cell
//! formatting later): `0 # ? . , %`, scientific `0.00E+00`, fractions
//! `# ?/?`, text `@`, literals in quotes or after `\`, up to four sections
//! `positive;negative;zero;text`, conditions `[>=100]`, colours `[Red]`,
//! and dates and times `yyyy-mm-dd hh:mm:ss AM/PM`, `[h]:mm` and so on.

use crate::formula::functions::ymd_from_serial;
use crate::formula::value::{format_general, round_half_away};

const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    /// Digit placeholder: '0', '#' or '?'.
    Digit(char),
    Point,
    /// A comma next to digit placeholders (thousands, or scaling at the end).
    Comma,
    Percent,
    /// `E+` / `E-` / `e+`: `true` when the sign is always shown.
    Exp(bool),
    Slash,
    Lit(String),
    Text,
    /// Date/time code, upper-cased (`YYYY`, `M`, `MM`, `D`, `H`, `S`, `AM/PM`, `[H]`, `.00`).
    Date(String),
}

#[derive(Debug, Clone)]
struct Section {
    tokens: Vec<Tok>,
    condition: Option<(String, f64)>,
    is_date: bool,
}

/// Split a format into sections at `;` (outside quotes and brackets).
fn split_sections(fmt: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = fmt.chars().peekable();
    let mut in_quote = false;
    let mut in_bracket = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => in_quote = !in_quote,
            '[' if !in_quote => in_bracket = true,
            ']' if !in_quote => in_bracket = false,
            '\\' if !in_quote => {
                out.last_mut().expect("section").push(c);
                if let Some(n) = chars.next() {
                    out.last_mut().expect("section").push(n);
                }
                continue;
            }
            ';' if !in_quote && !in_bracket => {
                out.push(String::new());
                continue;
            }
            _ => {}
        }
        out.last_mut().expect("section").push(c);
    }
    out
}

fn parse_section(src: &str) -> Section {
    let chars: Vec<char> = src.chars().collect();
    let mut tokens = Vec::new();
    let mut condition = None;
    let mut i = 0;
    let lit = |tokens: &mut Vec<Tok>, s: &str| match tokens.last_mut() {
        Some(Tok::Lit(prev)) => prev.push_str(s),
        _ => tokens.push(Tok::Lit(s.to_string())),
    };
    while i < chars.len() {
        let c = chars[i];
        let rest: String = chars[i..].iter().collect();
        let upper = rest.to_ascii_uppercase();
        match c {
            '"' => {
                let end = chars[i + 1..].iter().position(|&x| x == '"').map_or(chars.len(), |p| i + 1 + p);
                let s: String = chars[i + 1..end].iter().collect();
                lit(&mut tokens, &s);
                i = end + 1;
            }
            '\\' => {
                if let Some(n) = chars.get(i + 1) {
                    lit(&mut tokens, &n.to_string());
                }
                i += 2;
            }
            '_' => {
                // Space as wide as the next character.
                lit(&mut tokens, " ");
                i += 2;
            }
            '*' => i += 2, // fill character: no fixed width in text
            '[' => {
                let end = chars[i..].iter().position(|&x| x == ']').map_or(chars.len(), |p| i + p);
                let inner: String = chars[i + 1..end].iter().collect();
                let up = inner.to_ascii_uppercase();
                if matches!(up.as_str(), "H" | "HH" | "M" | "MM" | "S" | "SS") {
                    tokens.push(Tok::Date(format!("[{}]", &up[..1])));
                } else if let Some(op) = ["<=", ">=", "<>", "<", ">", "="].iter().find(|op| inner.starts_with(**op))
                    && let Ok(v) = inner[op.len()..].trim().parse::<f64>() {
                        condition = Some((op.to_string(), v));
                    }
                // Colours and locale codes ([Red], [$€-407]) are dropped,
                // except a currency symbol.
                if let Some(cur) = inner.strip_prefix('$') {
                    let sym: String = cur.chars().take_while(|&c| c != '-').collect();
                    lit(&mut tokens, &sym);
                }
                i = end + 1;
            }
            '0' | '#' | '?' => {
                tokens.push(Tok::Digit(c));
                i += 1;
            }
            '.' => {
                // `.0` after seconds is fractional seconds.
                let after_seconds = matches!(tokens.iter().rev().find(|t| !matches!(t, Tok::Lit(_))), Some(Tok::Date(d)) if d.starts_with('S') || d == "[S]");
                if after_seconds && chars.get(i + 1) == Some(&'0') {
                    let n = chars[i + 1..].iter().take_while(|&&x| x == '0').count();
                    tokens.push(Tok::Date(format!(".{}", "0".repeat(n))));
                    i += 1 + n;
                } else {
                    tokens.push(Tok::Point);
                    i += 1;
                }
            }
            ',' => {
                tokens.push(Tok::Comma);
                i += 1;
            }
            '%' => {
                tokens.push(Tok::Percent);
                i += 1;
            }
            'E' | 'e' if matches!(chars.get(i + 1), Some('+') | Some('-')) => {
                tokens.push(Tok::Exp(chars[i + 1] == '+'));
                i += 2;
            }
            '/' => {
                tokens.push(Tok::Slash);
                i += 1;
            }
            '@' => {
                tokens.push(Tok::Text);
                i += 1;
            }
            _ if upper.starts_with("AM/PM") => {
                tokens.push(Tok::Date("AM/PM".into()));
                i += 5;
            }
            _ if upper.starts_with("A/P") => {
                tokens.push(Tok::Date(if c == 'a' { "a/p".into() } else { "A/P".into() }));
                i += 3;
            }
            _ if upper.starts_with("GENERAL") => {
                tokens.push(Tok::Date("GENERAL".into()));
                i += 7;
            }
            'y' | 'Y' | 'm' | 'M' | 'd' | 'D' | 'h' | 'H' | 's' | 'S' => {
                let lc = c.to_ascii_uppercase();
                let n = chars[i..].iter().take_while(|x| x.to_ascii_uppercase() == lc).count();
                tokens.push(Tok::Date(std::iter::repeat_n(lc, n).collect()));
                i += n;
            }
            _ => {
                lit(&mut tokens, &c.to_string());
                i += 1;
            }
        }
    }
    let is_date = tokens.iter().any(|t| matches!(t, Tok::Date(d) if d != "GENERAL"));
    Section { tokens, condition, is_date }
}

fn condition_holds((op, v): &(String, f64), x: f64) -> bool {
    match op.as_str() {
        "<" => x < *v,
        "<=" => x <= *v,
        ">" => x > *v,
        ">=" => x >= *v,
        "<>" => x != *v,
        _ => x == *v,
    }
}

/// Format a number with an Excel format code.
pub fn format_number(x: f64, fmt: &str) -> String {
    let sections: Vec<Section> = split_sections(fmt).iter().map(|s| parse_section(s)).collect();
    let has_conditions = sections.iter().any(|s| s.condition.is_some());
    let (section, value) = if has_conditions {
        let pick = sections
            .iter()
            .take(3)
            .find(|s| s.condition.as_ref().is_some_and(|c| condition_holds(c, x)))
            .or_else(|| sections.iter().take(3).find(|s| s.condition.is_none()))
            .unwrap_or(&sections[0]);
        // A negative number shown by a later section loses its sign
        // only when the section is the plain "negative" slot.
        (pick, x)
    } else {
        match sections.len() {
            1 => (&sections[0], x),
            2 => {
                if x < 0.0 {
                    (&sections[1], -x)
                } else {
                    (&sections[0], x)
                }
            }
            _ => {
                if x > 0.0 {
                    (&sections[0], x)
                } else if x < 0.0 {
                    (&sections[1], -x)
                } else {
                    (&sections[2], x)
                }
            }
        }
    };
    if section.is_date {
        return format_date(x, &section.tokens);
    }
    let explicit_negative = !has_conditions && sections.len() >= 2 && x < 0.0;
    let body = format_with(value, &section.tokens);
    if value < 0.0 && !explicit_negative && !body.starts_with('-') && body.chars().any(|c| c.is_ascii_digit() && c != '0') {
        format!("-{}", body)
    } else {
        body
    }
}

/// Format text with the text section of a format (`@` is the text).
pub fn format_text(text: &str, fmt: &str) -> String {
    let sections = split_sections(fmt);
    let src = match sections.len() {
        4 => &sections[3],
        _ if sections[0].contains('@') => &sections[0],
        _ => return text.to_string(),
    };
    let mut out = String::new();
    for t in parse_section(src).tokens {
        match t {
            Tok::Text => out.push_str(text),
            Tok::Lit(s) => out.push_str(&s),
            _ => {}
        }
    }
    out
}

/// Number formatting for one section without date codes.
fn format_with(mut x: f64, tokens: &[Tok]) -> String {
    if tokens.iter().any(|t| matches!(t, Tok::Date(d) if d == "GENERAL")) {
        let g = format_general(x.abs());
        return tokens
            .iter()
            .map(|t| match t {
                Tok::Date(_) => g.clone(),
                Tok::Lit(s) => s.clone(),
                _ => String::new(),
            })
            .collect();
    }
    if !tokens.iter().any(|t| matches!(t, Tok::Digit(_))) {
        // Only literals: the number is not shown.
        return tokens
            .iter()
            .map(|t| match t {
                Tok::Lit(s) => s.clone(),
                Tok::Percent => "%".into(),
                _ => String::new(),
            })
            .collect();
    }
    let percents = tokens.iter().filter(|t| matches!(t, Tok::Percent)).count();
    x *= 100f64.powi(percents as i32);
    if let Some(e) = tokens.iter().position(|t| matches!(t, Tok::Exp(_))) {
        return format_scientific(x, tokens, e);
    }
    if let Some(slash) = tokens.iter().position(|t| matches!(t, Tok::Slash))
        && tokens[slash + 1..]
            .iter()
            .any(|t| matches!(t, Tok::Digit(_)) || matches!(t, Tok::Lit(s) if s.starts_with(|c: char| c.is_ascii_digit())))
        && tokens[..slash].iter().any(|t| matches!(t, Tok::Digit(_)))
    {
        return format_fraction(x, tokens, slash);
    }
    let last_digit = tokens.iter().rposition(|t| matches!(t, Tok::Digit(_))).unwrap_or(0);
    let point = tokens.iter().position(|t| matches!(t, Tok::Point));
    // Commas right after the last integer placeholder scale by 1000 each.
    let int_end = point.unwrap_or(last_digit + 1);
    let mut scale = 0;
    let mut k = int_end;
    while k > 0 && matches!(tokens[k - 1], Tok::Comma) {
        scale += 1;
        k -= 1;
    }
    let mut k = last_digit + 1;
    while k < tokens.len() && matches!(tokens[k], Tok::Comma) {
        scale += 1;
        k += 1;
    }
    x /= 1000f64.powi(scale);
    let int_digits: Vec<char> = tokens[..int_end].iter().filter_map(|t| if let Tok::Digit(d) = t { Some(*d) } else { None }).collect();
    let thousands = tokens[..int_end.saturating_sub(scale as usize)]
        .iter()
        .enumerate()
        .any(|(i, t)| matches!(t, Tok::Comma) && tokens[..i].iter().any(|t| matches!(t, Tok::Digit(_))));
    let frac_digits: Vec<char> = match point {
        Some(p) => tokens[p + 1..].iter().filter_map(|t| if let Tok::Digit(d) = t { Some(*d) } else { None }).collect(),
        None => Vec::new(),
    };
    let rounded = round_half_away(x.abs(), frac_digits.len() as i32);
    let text = format!("{:.*}", frac_digits.len(), rounded);
    let (int_text, frac_text) = text.split_once('.').unwrap_or((&text, ""));
    let mut int_text = if int_text == "0" { String::new() } else { int_text.to_string() };
    let min_int = int_digits.iter().filter(|&&d| d == '0').count();
    while int_text.len() < min_int {
        int_text.insert(0, '0');
    }
    let pad_int = int_digits.iter().filter(|&&d| d == '?').count();
    if thousands {
        let digits: Vec<char> = int_text.chars().collect();
        let mut grouped = String::new();
        for (i, ch) in digits.iter().enumerate() {
            if i > 0 && (digits.len() - i).is_multiple_of(3) {
                grouped.push(',');
            }
            grouped.push(*ch);
        }
        int_text = grouped;
    }
    // Fractional digits: '#' drops trailing zeros, '?' shows spaces.
    let mut frac: Vec<char> = frac_text.chars().collect();
    for (i, d) in frac_digits.iter().enumerate().rev() {
        if frac[i] != '0' {
            break;
        }
        match d {
            '#' => {
                frac.truncate(i);
            }
            '?' => frac[i] = ' ',
            _ => break,
        }
    }
    let frac: String = frac.into_iter().collect();
    // Write tokens: integer digits go at the first digit placeholder.
    let mut out = String::new();
    let mut int_written = false;
    let mut frac_written = false;
    for (i, t) in tokens.iter().enumerate() {
        match t {
            Tok::Digit(_) if point.is_none_or(|p| i < p) => {
                if !int_written {
                    int_written = true;
                    let shown = int_text.len().max(pad_int);
                    out.push_str(&" ".repeat(shown - int_text.len()));
                    out.push_str(&int_text);
                }
            }
            Tok::Digit(_) => {
                if !frac_written {
                    frac_written = true;
                    out.push_str(&frac);
                }
            }
            // Excel keeps the point even when no decimals follow (`#.` shows `3.`).
            Tok::Point => out.push('.'),
            Tok::Comma => {}
            Tok::Percent => out.push('%'),
            Tok::Lit(s) => out.push_str(s),
            Tok::Slash => out.push('/'),
            Tok::Text | Tok::Exp(_) | Tok::Date(_) => {}
        }
    }
    out
}

fn format_scientific(x: f64, tokens: &[Tok], e: usize) -> String {
    let mantissa_tokens = &tokens[..e];
    let exp_tokens = &tokens[e + 1..];
    let point = mantissa_tokens.iter().position(|t| matches!(t, Tok::Point));
    let int_places = mantissa_tokens[..point.unwrap_or(mantissa_tokens.len())].iter().filter(|t| matches!(t, Tok::Digit(_))).count().max(1);
    let frac_places = point.map_or(0, |p| mantissa_tokens[p + 1..].iter().filter(|t| matches!(t, Tok::Digit(_))).count());
    let exp_digits = exp_tokens.iter().filter(|t| matches!(t, Tok::Digit(_))).count().max(1);
    let always_sign = matches!(tokens[e], Tok::Exp(true));
    let (mut m, mut exp) = if x == 0.0 {
        (0.0, 0i32)
    } else {
        // Exponent is a multiple of the integer places (engineering style for ##0.0E+0).
        let raw = x.abs().log10().floor() as i32;
        let exp = if int_places > 1 { raw.div_euclid(int_places as i32) * int_places as i32 } else { raw };
        (x.abs() / 10f64.powi(exp), exp)
    };
    m = round_half_away(m, frac_places as i32);
    if m >= 10f64.powi(int_places as i32) {
        m /= 10f64.powi(int_places as i32);
        exp += int_places as i32;
    }
    let mantissa = format!("{:.*}", frac_places, m);
    let sign = if exp < 0 { "-" } else if always_sign { "+" } else { "" };
    let mut out = String::new();
    let mut wrote = false;
    for t in mantissa_tokens {
        match t {
            Tok::Digit(_) | Tok::Point if !wrote => {
                out.push_str(&mantissa);
                wrote = true;
            }
            Tok::Lit(s) => out.push_str(s),
            _ => {}
        }
    }
    out.push('E');
    out.push_str(sign);
    out.push_str(&format!("{:0width$}", exp.abs(), width = exp_digits));
    for t in exp_tokens {
        if let Tok::Lit(s) = t {
            out.push_str(s);
        }
    }
    if x < 0.0 { format!("-{}", out) } else { out }
}

fn format_fraction(x: f64, tokens: &[Tok], slash: usize) -> String {
    let before = &tokens[..slash];
    let after = &tokens[slash + 1..];
    // `# ?/?`: a whole part, then numerator; `?/?`: improper fraction.
    let groups: Vec<usize> = {
        let mut g = Vec::new();
        let mut in_digits = false;
        for (i, t) in before.iter().enumerate() {
            match t {
                Tok::Digit(_) if !in_digits => {
                    g.push(i);
                    in_digits = true;
                }
                Tok::Digit(_) => {}
                _ => in_digits = false,
            }
        }
        g
    };
    let has_whole = groups.len() >= 2;
    let denom_digits = after.iter().take_while(|t| matches!(t, Tok::Digit(_))).count();
    let fixed: String = after.iter().take_while(|t| matches!(t, Tok::Lit(s) if s.chars().all(|c| c.is_ascii_digit()))).map(|t| if let Tok::Lit(s) = t { s.clone() } else { String::new() }).collect();
    let abs = x.abs();
    let whole = if has_whole { abs.trunc() } else { 0.0 };
    let frac = abs - whole;
    let (num, den) = if let Ok(d) = fixed.parse::<u64>() {
        ((frac * d as f64).round() as u64, d)
    } else {
        let max_den = 10u64.pow(denom_digits.max(1) as u32) - 1;
        best_fraction(frac, max_den)
    };
    let (whole, num) = if num == den && den > 0 && has_whole { (whole + 1.0, 0) } else { (whole, num) };
    let sign = if x < 0.0 { "-" } else { "" };
    let num_total = if has_whole { num } else { num + (whole as u64) * den };
    let den_text = format!("{}", den);
    if has_whole && num == 0 {
        return format!("{}{}", sign, whole);
    }
    if has_whole && whole == 0.0 {
        return format!("{}{}/{}", sign, num_total, den_text);
    }
    if has_whole {
        format!("{}{} {}/{}", sign, whole, num_total, den_text)
    } else {
        format!("{}{}/{}", sign, num_total, den_text)
    }
}

/// The closest fraction with a denominator up to `max_den` (Stern–Brocot).
fn best_fraction(x: f64, max_den: u64) -> (u64, u64) {
    let (mut a, mut b, mut c, mut d) = (0u64, 1u64, 1u64, 1u64);
    let mut best = (x.round() as u64, 1u64);
    let mut best_err = (x - x.round()).abs();
    while b + d <= max_den {
        let (mn, md) = (a + c, b + d);
        let mid = mn as f64 / md as f64;
        let err = (x - mid).abs();
        if err < best_err {
            best = (mn, md);
            best_err = err;
        }
        if err == 0.0 {
            break;
        }
        if x < mid {
            (c, d) = (mn, md);
        } else {
            (a, b) = (mn, md);
        }
    }
    best
}

/// Format a date/time serial number.
fn format_date(x: f64, tokens: &[Tok]) -> String {
    if !(0.0..2_958_466.0).contains(&x) {
        return "#".repeat(10);
    }
    let has_ampm = tokens.iter().any(|t| matches!(t, Tok::Date(d) if d == "AM/PM" || d.eq_ignore_ascii_case("A/P")));
    // Fractional seconds decide the rounding of the time.
    let frac_digits = tokens.iter().find_map(|t| if let Tok::Date(d) = t { d.strip_prefix('.').map(str::len) } else { None }).unwrap_or(0);
    let unit = 86_400.0 * 10f64.powi(frac_digits as i32);
    let total = (x * unit).round();
    let day = (total / unit).floor();
    let in_day = total - day * unit;
    let secs_scaled = in_day as u64;
    let scale = 10u64.pow(frac_digits as u32);
    let secs = secs_scaled / scale;
    let sub = secs_scaled % scale;
    let (h, mi, s) = (secs / 3600, (secs / 60) % 60, secs % 60);
    let (y, mo, d) = ymd_from_serial(day);
    let weekday = ((day as i64 + 6) % 7) as usize; // serial 1 (1900-01-01) is a Sunday in Excel's calendar
    let elapsed_h = (x * 24.0 + 1e-9).floor() as i64;
    let elapsed_m = (x * 1440.0 + 1e-9).floor() as i64;
    let elapsed_s = (x * 86_400.0 + 0.5).floor() as i64;

    // `m`/`mm` mean minutes right after an hour or right before seconds.
    let codes: Vec<(usize, &str)> = tokens.iter().enumerate().filter_map(|(i, t)| if let Tok::Date(d) = t { Some((i, d.as_str())) } else { None }).collect();
    let is_minute = |i: usize| -> bool {
        let pos = codes.iter().position(|&(j, _)| j == i).expect("code");
        let prev = pos.checked_sub(1).map(|p| codes[p].1);
        let next = codes.get(pos + 1).map(|c| c.1);
        prev.is_some_and(|p| p.starts_with('H') || p == "[H]") || next.is_some_and(|n| n.starts_with('S') || n == "[S]")
    };
    let mut out = String::new();
    for (i, t) in tokens.iter().enumerate() {
        match t {
            Tok::Lit(s) => out.push_str(s),
            Tok::Digit(c) => out.push(*c),
            Tok::Point => out.push('.'),
            Tok::Comma => out.push(','),
            Tok::Slash => out.push('/'),
            Tok::Percent => out.push('%'),
            Tok::Text | Tok::Exp(_) => {}
            Tok::Date(code) => {
                let hour12 = if h % 12 == 0 { 12 } else { h % 12 };
                let hh = if has_ampm { hour12 } else { h };
                let piece = match code.as_str() {
                    "YY" | "Y" => format!("{:02}", y.rem_euclid(100)),
                    c if c.starts_with("YYY") => format!("{:04}", y),
                    "M" if is_minute(i) => format!("{}", mi),
                    "MM" if is_minute(i) => format!("{:02}", mi),
                    "M" => format!("{}", mo),
                    "MM" => format!("{:02}", mo),
                    "MMM" => MONTHS[mo as usize - 1][..3].to_string(),
                    "MMMMM" => MONTHS[mo as usize - 1][..1].to_string(),
                    c if c.starts_with("MMMM") => MONTHS[mo as usize - 1].to_string(),
                    "D" => format!("{}", d),
                    "DD" => format!("{:02}", d),
                    "DDD" => DAYS[weekday][..3].to_string(),
                    c if c.starts_with("DDDD") => DAYS[weekday].to_string(),
                    "H" => format!("{}", hh),
                    c if c.starts_with("HH") => format!("{:02}", hh),
                    "S" => format!("{}", s),
                    c if c.starts_with("SS") => format!("{:02}", s),
                    "[H]" => format!("{}", elapsed_h),
                    "[M]" => format!("{}", elapsed_m),
                    "[S]" => format!("{}", elapsed_s),
                    "AM/PM" => (if h < 12 { "AM" } else { "PM" }).to_string(),
                    "A/P" => (if h < 12 { "A" } else { "P" }).to_string(),
                    "a/p" => (if h < 12 { "a" } else { "p" }).to_string(),
                    "GENERAL" => format_general(x),
                    c if c.starts_with('.') => format!(".{:0width$}", sub, width = frac_digits),
                    other => other.to_string(),
                };
                out.push_str(&piece);
            }
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::approx_constant)] // 3.14159 etc. are sample inputs, not stand-ins for PI
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        for (x, f, want) in [
            (1234.567, "0.00", "1234.57"),
            (1234.567, "#,##0.00", "1,234.57"),
            (1234.5, "#,##0", "1,235"),
            (0.5, "0%", "50%"),
            (0.1234, "0.0%", "12.3%"),
            (-1234.5, "#,##0.00", "-1,234.50"),
            (-1234.5, "#,##0.00;(#,##0.00)", "(1,234.50)"),
            (0.0, "0.00;-0.00;\"zero\"", "zero"),
            (5.0, "00000", "00005"),
            (3.1, "#.##", "3.1"),
            (3.0, "#.##", "3."),
            (0.25, "#.00", ".25"),
            (1234567.0, "#,##0,", "1,235"),
            (1234567.0, "0.0,,\"M\"", "1.2M"),
            (12345.678, "0.00E+00", "1.23E+04"),
            (0.000123, "0.0E+0", "1.2E-4"),
            (12345.0, "##0.0E+0", "12.3E+3"),
            (1.25, "# ?/?", "1 1/4"),
            (0.3333, "?/?", "1/3"),
            (2.5, "# ?/2", "2 1/2"),
            (3.14159, "# ??/??", "3 14/99"),
            (3.14159, "# ?/?", "3 1/7"),
            (42.0, "\"Total: \"0", "Total: 42"),
            (7.0, "0\" items\"", "7 items"),
            (1500.0, "$#,##0.00", "$1,500.00"),
            (150.0, "[>=100][Red]\"big\";\"small\"", "big"),
            (50.0, "[>=100]\"big\";\"small\"", "small"),
            (0.5, "General", "0.5"),
            (12.0, "0.0?", "12.0 "),
        ] {
            assert_eq!(format_number(x, f), want, "{} with {}", x, f);
        }
    }

    #[test]
    fn dates_and_times() {
        // 2024-03-05 14:07:09 = 45356.588298611
        let x = 45356.0 + (14.0 * 3600.0 + 7.0 * 60.0 + 9.0) / 86400.0;
        for (f, want) in [
            ("yyyy-mm-dd", "2024-03-05"),
            ("m/d/yy", "3/5/24"),
            ("d mmm yyyy", "5 Mar 2024"),
            ("dddd, mmmm d", "Tuesday, March 5"),
            ("ddd", "Tue"),
            ("mmmmm", "M"),
            ("hh:mm:ss", "14:07:09"),
            ("h:mm AM/PM", "2:07 PM"),
            ("h:mm a/p", "2:07 p"),
            ("yyyy-mm-dd hh:mm", "2024-03-05 14:07"),
            ("mm:ss", "07:09"),
        ] {
            assert_eq!(format_number(x, f), want, "{}", f);
        }
        assert_eq!(format_number(1.5, "[h]:mm"), "36:00");
        assert_eq!(format_number(0.000_011_6, "ss.00"), "01.00");
        assert_eq!(format_number(1.0, "yyyy-mm-dd"), "1900-01-01");
        assert_eq!(format_number(60.0, "yyyy-mm-dd"), "1900-02-29");
        assert_eq!(format_number(61.0, "yyyy-mm-dd"), "1900-03-01");
    }

    #[test]
    fn text_sections() {
        assert_eq!(format_text("abc", "0;0;0;\"[\"@\"]\""), "[abc]");
        assert_eq!(format_text("abc", "@\"!\""), "abc!");
        assert_eq!(format_text("abc", "0.00"), "abc");
    }
}
