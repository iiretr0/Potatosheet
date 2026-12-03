//! Text functions. Positions and lengths count characters (not bytes), so
//! `LEN("héllo")` is 5.

use crate::formula::eval::{to_number, to_text, Val};
use crate::formula::format::{format_number, format_text};
use crate::formula::functions::criteria::wildcard_match;
use crate::formula::functions::datetime::parse_date_time;
use crate::formula::functions::{arr, done, done_val, each_value, lift, num, Args, R};
use crate::formula::value::{coerce_text_to_number, format_general, ErrorKind, Value};

pub(super) const NAMES: &[&str] = &[
    "CONCAT", "TEXTJOIN", "LEFT", "RIGHT", "MID", "LEN", "LOWER", "UPPER", "PROPER", "TRIM", "CLEAN", "SUBSTITUTE",
    "REPLACE", "REPT", "FIND", "SEARCH", "EXACT", "TEXT", "VALUE", "NUMBERVALUE", "FIXED", "DOLLAR", "CHAR", "CODE",
    "UNICHAR", "UNICODE", "T", "TEXTBEFORE", "TEXTAFTER", "TEXTSPLIT", "VALUETOTEXT", "ARRAYTOTEXT", "ENCODEURL",
];

/// Excel's limit on the length of a text value.
pub(crate) const MAX_TEXT: usize = 32_767;

fn text_result(s: String) -> R<Value> {
    if s.chars().count() > MAX_TEXT { Err(ErrorKind::Value) } else { Ok(Value::Text(s)) }
}

fn count(n: f64) -> R<usize> {
    if n < 0.0 {
        return Err(ErrorKind::Value);
    }
    Ok(n.trunc().min(MAX_TEXT as f64 * 2.0) as usize)
}

pub(super) fn call(name: &str, a: &Args) -> Option<Val> {
    Some(match name {
        "CONCAT" => done(concat(a)),
        "TEXTJOIN" => done(textjoin(a)),
        "LEFT" => lift(a, 1, 2, |s| {
            let n = count(s.num_or(1, 1.0)?)?;
            Ok(Value::Text(s.text(0)?.chars().take(n).collect()))
        }),
        "RIGHT" => lift(a, 1, 2, |s| {
            let n = count(s.num_or(1, 1.0)?)?;
            let t: Vec<char> = s.text(0)?.chars().collect();
            Ok(Value::Text(t[t.len().saturating_sub(n)..].iter().collect()))
        }),
        "MID" => lift(a, 3, 3, |s| {
            let start = s.num(1)?.trunc();
            if start < 1.0 {
                return Err(ErrorKind::Value);
            }
            let n = count(s.num(2)?)?;
            Ok(Value::Text(s.text(0)?.chars().skip(start as usize - 1).take(n).collect()))
        }),
        "LEN" => lift(a, 1, 1, |s| num(s.text(0)?.chars().count() as f64)),
        "LOWER" => lift(a, 1, 1, |s| Ok(Value::Text(s.text(0)?.to_lowercase()))),
        "UPPER" => lift(a, 1, 1, |s| Ok(Value::Text(s.text(0)?.to_uppercase()))),
        "PROPER" => lift(a, 1, 1, |s| Ok(Value::Text(proper(&s.text(0)?)))),
        "TRIM" => lift(a, 1, 1, |s| Ok(Value::Text(s.text(0)?.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")))),
        "CLEAN" => lift(a, 1, 1, |s| Ok(Value::Text(s.text(0)?.chars().filter(|&c| c as u32 >= 32).collect()))),
        "SUBSTITUTE" => lift(a, 3, 4, |s| {
            let (text, old, new) = (s.text(0)?, s.text(1)?, s.text(2)?);
            if old.is_empty() {
                return Ok(Value::Text(text));
            }
            if s.has(3) {
                let k = s.num(3)?.trunc();
                if k < 1.0 {
                    return Err(ErrorKind::Value);
                }
                match text.match_indices(&old).nth(k as usize - 1) {
                    Some((i, _)) => text_result(format!("{}{}{}", &text[..i], new, &text[i + old.len()..])),
                    None => Ok(Value::Text(text)),
                }
            } else {
                text_result(text.replace(&old, &new))
            }
        }),
        "REPLACE" => lift(a, 4, 4, |s| {
            let chars: Vec<char> = s.text(0)?.chars().collect();
            let start = s.num(1)?.trunc();
            if start < 1.0 {
                return Err(ErrorKind::Value);
            }
            let start = (start as usize - 1).min(chars.len());
            let end = (start + count(s.num(2)?)?).min(chars.len());
            let mut out: String = chars[..start].iter().collect();
            out.push_str(&s.text(3)?);
            out.extend(&chars[end..]);
            text_result(out)
        }),
        "REPT" => lift(a, 2, 2, |s| {
            let t = s.text(0)?;
            let n = count(s.num(1)?)?;
            if t.chars().count().saturating_mul(n) > MAX_TEXT {
                return Err(ErrorKind::Value);
            }
            Ok(Value::Text(t.repeat(n)))
        }),
        "FIND" => lift(a, 2, 3, |s| find(&s.text(0)?, &s.text(1)?, s.num_or(2, 1.0)?, false)),
        "SEARCH" => lift(a, 2, 3, |s| find(&s.text(0)?, &s.text(1)?, s.num_or(2, 1.0)?, true)),
        "EXACT" => lift(a, 2, 2, |s| Ok(Value::Bool(s.text(0)? == s.text(1)?))),
        "TEXT" => lift(a, 2, 2, |s| {
            let fmt = s.text(1)?;
            match s.get(0) {
                Value::Error(e) => Err(*e),
                Value::Text(t) => match coerce_text_to_number(t).or_else(|| parse_date_time(t)) {
                    Some(n) => text_result(format_number(n, &fmt)),
                    None => text_result(format_text(t, &fmt)),
                },
                Value::Bool(b) => text_result(format_text(if *b { "TRUE" } else { "FALSE" }, &fmt)),
                v => text_result(format_number(to_number(v)?, &fmt)),
            }
        }),
        "VALUE" => lift(a, 1, 1, |s| match s.get(0) {
            Value::Text(t) => coerce_text_to_number(t).or_else(|| parse_date_time(t)).map(Value::Number).ok_or(ErrorKind::Value),
            Value::Bool(_) => Err(ErrorKind::Value),
            v => num(to_number(v)?),
        }),
        "NUMBERVALUE" => lift(a, 1, 3, |s| {
            let t = s.text(0)?;
            let dec = s.text_or(1, ".")?.chars().next().unwrap_or('.');
            let group = s.text_or(2, ",")?.chars().next().unwrap_or(',');
            if dec == group {
                return Err(ErrorKind::Value);
            }
            let cleaned: String = t
                .chars()
                .filter(|c| !c.is_whitespace() && *c != group)
                .map(|c| if c == dec { '.' } else { c })
                .collect();
            if cleaned.is_empty() {
                return num(0.0);
            }
            coerce_text_to_number(&cleaned).map(Value::Number).ok_or(ErrorKind::Value)
        }),
        "FIXED" => lift(a, 1, 3, |s| {
            let n = s.num(0)?;
            let d = s.int_or(1, 2)?.clamp(-127, 127);
            let no_commas = s.bool_or(2, false)?;
            Ok(Value::Text(fixed(n, d, !no_commas, "")))
        }),
        "DOLLAR" => lift(a, 1, 2, |s| {
            let n = s.num(0)?;
            let d = s.int_or(1, 2)?.clamp(-127, 127);
            let body = fixed(n.abs(), d, true, "$");
            Ok(Value::Text(if n < 0.0 && body.chars().any(|c| c.is_ascii_digit() && c != '0') { format!("({})", body) } else { body }))
        }),
        "CHAR" => lift(a, 1, 1, |s| {
            let n = s.num(0)?.trunc();
            if !(1.0..=255.0).contains(&n) {
                return Err(ErrorKind::Value);
            }
            Ok(Value::Text(cp1252_char(n as u8).to_string()))
        }),
        "CODE" => lift(a, 1, 1, |s| {
            let c = s.text(0)?.chars().next().ok_or(ErrorKind::Value)?;
            num(f64::from(cp1252_code(c)))
        }),
        "UNICHAR" => lift(a, 1, 1, |s| {
            let n = s.num(0)?.trunc();
            if n < 1.0 || n > f64::from(u32::MAX) {
                return Err(ErrorKind::Value);
            }
            char::from_u32(n as u32).map(|c| Value::Text(c.to_string())).ok_or(ErrorKind::NA)
        }),
        "UNICODE" => lift(a, 1, 1, |s| {
            let c = s.text(0)?.chars().next().ok_or(ErrorKind::Value)?;
            num(f64::from(c as u32))
        }),
        "T" => lift(a, 1, 1, |s| match s.get(0) {
            Value::Text(t) => Ok(Value::Text(t.clone())),
            Value::Error(e) => Err(*e),
            _ => Ok(Value::Text(String::new())),
        }),
        "TEXTBEFORE" => done(before_after(a, true)),
        "TEXTAFTER" => done(before_after(a, false)),
        "TEXTSPLIT" => done_val(textsplit(a)),
        "VALUETOTEXT" => lift(a, 1, 2, |s| {
            let strict = s.int_or(1, 0)? == 1;
            Ok(Value::Text(value_text(s.get(0), strict)))
        }),
        "ARRAYTOTEXT" => done(arraytotext(a)),
        "ENCODEURL" => lift(a, 1, 1, |s| {
            let mut out = String::new();
            for b in s.text(0)?.bytes() {
                if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                    out.push(b as char);
                } else {
                    out.push_str(&format!("%{:02X}", b));
                }
            }
            text_result(out)
        }),
        _ => return None,
    })
}

fn proper(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut prev_letter = false;
    for c in t.chars() {
        if prev_letter {
            out.extend(c.to_lowercase());
        } else {
            out.extend(c.to_uppercase());
        }
        prev_letter = c.is_alphabetic();
    }
    out
}

fn find(needle: &str, haystack: &str, start: f64, wildcards: bool) -> R<Value> {
    let chars: Vec<char> = haystack.chars().collect();
    let start = start.trunc();
    if start < 1.0 || start > chars.len() as f64 + 1.0 {
        return Err(ErrorKind::Value);
    }
    let from = start as usize - 1;
    if needle.is_empty() {
        return num(start);
    }
    let pattern = format!("{}*", needle);
    let needle_chars: Vec<char> = needle.chars().collect();
    for i in from..chars.len() {
        let hit = if wildcards {
            let rest: String = chars[i..].iter().collect();
            wildcard_match(&pattern, &rest)
        } else {
            chars[i..].starts_with(&needle_chars)
        };
        if hit {
            return num((i + 1) as f64);
        }
    }
    Err(ErrorKind::Value)
}

fn fixed(n: f64, decimals: i64, commas: bool, prefix: &str) -> String {
    let (int_part, dec) = if decimals > 0 { ("0", format!(".{}", "0".repeat(decimals as usize))) } else { ("0", String::new()) };
    let n = if decimals < 0 {
        let f = 10f64.powi((-decimals) as i32);
        crate::formula::value::round_half_away(n / f, 0) * f
    } else {
        n
    };
    let fmt = format!("{}{}{}", if commas { "#,##" } else { "" }, int_part, dec);
    let body = format_number(n.abs(), &fmt);
    format!("{}{}{}", if n < 0.0 && prefix.is_empty() { "-" } else { "" }, prefix, body)
}

/// Windows-1252 byte → character (what CHAR gives on Windows Excel).
fn cp1252_char(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž', '\u{8F}', '\u{90}', '‘', '’',
        '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}', 'ž', 'Ÿ',
    ];
    if (0x80..0xA0).contains(&b) { HIGH[(b - 0x80) as usize] } else { b as char }
}

fn cp1252_code(c: char) -> u32 {
    (0x80u8..0xA0).find(|&b| cp1252_char(b) == c).map_or_else(|| if (c as u32) < 256 { c as u32 } else { 63 }, u32::from)
}

/// A value as text for VALUETOTEXT/ARRAYTOTEXT: strict mode quotes text.
fn value_text(v: &Value, strict: bool) -> String {
    match v {
        Value::Text(t) if strict => format!("\"{}\"", t.replace('"', "\"\"")),
        Value::Text(t) => t.clone(),
        Value::Number(n) => format_general(*n),
        Value::Bool(b) => (if *b { "TRUE" } else { "FALSE" }).to_string(),
        Value::Error(e) => e.code().to_string(),
        Value::Empty => String::new(),
    }
}

fn concat(a: &Args) -> R<Value> {
    a.arity(1, 255)?;
    let mut out = String::new();
    each_value(a, 0..a.len(), &mut |v, _| {
        out.push_str(&to_text(v)?);
        if out.len() > MAX_TEXT * 4 {
            return Err(ErrorKind::Value);
        }
        Ok(())
    })?;
    text_result(out)
}

fn textjoin(a: &Args) -> R<Value> {
    a.arity(3, 255)?;
    let delims: Vec<String> = a.array(0)?.values().iter().map(to_text).collect::<R<_>>()?;
    let ignore_empty = a.bool_or(1, true)?;
    let mut parts = Vec::new();
    for i in 2..a.len() {
        // Blank cells are kept as "" so they can be skipped or joined.
        match a.val(i) {
            Val::S(v) => parts.push(to_text(&v)?),
            other => {
                for v in a.ev.array(&other)?.values() {
                    parts.push(to_text(v)?);
                }
            }
        }
    }
    let mut out = String::new();
    let mut first = true;
    let mut k = 0;
    for p in parts {
        if ignore_empty && p.is_empty() {
            continue;
        }
        if !first {
            if let Some(d) = delims.get(k % delims.len().max(1)) {
                out.push_str(d);
            }
            k += 1;
        }
        first = false;
        out.push_str(&p);
        if out.len() > MAX_TEXT * 4 {
            return Err(ErrorKind::Value);
        }
    }
    text_result(out)
}

/// The delimiters of TEXTBEFORE/TEXTAFTER/TEXTSPLIT (one, or an array).
fn delimiters(a: &Args, i: usize) -> R<Vec<String>> {
    if !a.has(i) {
        return Ok(Vec::new());
    }
    a.array(i)?.values().iter().map(to_text).collect()
}

/// All (start, end) byte positions of any delimiter in `text`, left to right,
/// not overlapping. With `ignore_case`, matching is done on a lowercased copy.
fn delimiter_hits(text: &str, delims: &[String], ignore_case: bool) -> Vec<(usize, usize)> {
    let fold = |s: &str| if ignore_case { s.to_lowercase() } else { s.to_string() };
    // Lowercasing can change byte lengths; fall back to exact matching then.
    let hay = fold(text);
    let (hay, delims): (String, Vec<String>) =
        if hay.len() == text.len() { (hay, delims.iter().map(|d| fold(d)).collect()) } else { (text.to_string(), delims.to_vec()) };
    let mut hits = Vec::new();
    let mut i = 0;
    while i < hay.len() {
        let found = delims.iter().filter(|d| !d.is_empty()).filter(|d| hay[i..].starts_with(d.as_str())).map(String::len).max();
        match found {
            Some(len) => {
                hits.push((i, i + len));
                i += len;
            }
            None => i += hay[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
    hits
}

fn before_after(a: &Args, before: bool) -> R<Value> {
    a.arity(2, 6)?;
    let text = a.text(0)?;
    let delims = delimiters(a, 1)?;
    let instance = a.num_or(2, 1.0)?.trunc() as i64;
    let ignore_case = a.num_or(3, 0.0)? != 0.0;
    let match_end = a.num_or(4, 0.0)? != 0.0;
    let not_found = || if a.has(5) { Ok(a.value(5)) } else { Err(ErrorKind::NA) };
    if instance == 0 || instance.unsigned_abs() as usize > text.len() + 1 {
        return Err(ErrorKind::Value);
    }
    if delims.iter().all(String::is_empty) {
        // An empty delimiter matches at the very start (or end).
        return Ok(Value::Text(if before == (instance > 0) { String::new() } else { text }));
    }
    let mut hits = delimiter_hits(&text, &delims, ignore_case);
    if match_end {
        // The end of the text counts as a delimiter.
        if instance > 0 {
            hits.push((text.len(), text.len()));
        } else {
            hits.insert(0, (0, 0));
        }
    }
    let hit = if instance > 0 { hits.get(instance as usize - 1) } else { hits.len().checked_sub((-instance) as usize).and_then(|i| hits.get(i)) };
    match hit {
        Some(&(s, e)) => Ok(Value::Text(if before { text[..s].to_string() } else { text[e..].to_string() })),
        None => not_found(),
    }
}

fn textsplit(a: &Args) -> R<Val> {
    a.arity(2, 6)?;
    let text = a.text(0)?;
    let col_delims = delimiters(a, 1)?;
    let row_delims = delimiters(a, 2)?;
    let ignore_empty = a.bool_or(3, false)?;
    let ignore_case = a.num_or(4, 0.0)? != 0.0;
    let pad = if a.has(5) { a.value(5) } else { Value::Error(ErrorKind::NA) };
    if col_delims.iter().all(String::is_empty) && row_delims.iter().all(String::is_empty) {
        return Err(ErrorKind::Value);
    }
    let split = |s: &str, delims: &[String]| -> Vec<String> {
        if delims.iter().all(String::is_empty) {
            return vec![s.to_string()];
        }
        let mut out = Vec::new();
        let mut last = 0;
        for (st, en) in delimiter_hits(s, delims, ignore_case) {
            out.push(s[last..st].to_string());
            last = en;
        }
        out.push(s[last..].to_string());
        if ignore_empty {
            out.retain(|p| !p.is_empty());
        }
        out
    };
    let rows: Vec<Vec<Value>> = split(&text, &row_delims)
        .iter()
        .map(|line| split(line, &col_delims).into_iter().map(Value::Text).collect())
        .filter(|r: &Vec<Value>| !(ignore_empty && r.is_empty()))
        .collect();
    if rows.is_empty() {
        return Err(ErrorKind::Calc);
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let height = rows.len();
    let mut data = Vec::with_capacity(width * height);
    for mut r in rows {
        r.resize(width, pad.clone());
        data.extend(r);
    }
    Ok(arr(height, width, data))
}

fn arraytotext(a: &Args) -> R<Value> {
    a.arity(1, 2)?;
    let x = a.array(0)?;
    let strict = a.num_or(1, 0.0)?.trunc() == 1.0;
    let out = if strict {
        let rows: Vec<String> =
            (0..x.rows()).map(|r| x.row(r).iter().map(|v| value_text(v, true)).collect::<Vec<_>>().join(",")).collect();
        format!("{{{}}}", rows.join(";"))
    } else {
        x.values().iter().map(|v| value_text(v, false)).collect::<Vec<_>>().join(", ")
    };
    text_result(out)
}

#[cfg(test)]
mod tests {
    use crate::formula::functions::testing::*;

    #[test]
    fn basics() {
        let g = Grid::with(&[("A1", t("  Jane   Q  Doe ")), ("A2", n(3.5)), ("B2", t("kg"))]);
        assert_eq!(g.eval("TRIM(A1)"), t("Jane Q Doe"));
        assert_eq!(g.eval("CONCAT(A2, \" \", B2)"), t("3.5 kg"));
        assert_eq!(g.eval("CONCAT(A2:B2)"), t("3.5kg"));
        assert_eq!(g.eval("CONCATENATE(\"a\", 1/4)"), t("a0.25"));
        assert_eq!(g.eval("LEN(\"héllo\")"), n(5.0));
        assert_eq!(g.eval("UPPER(B2)"), t("KG"));
        assert_eq!(g.eval("LEFT(\"héllo\", 2)"), t("hé"));
        assert_eq!(g.eval("LEFT(\"abc\")"), t("a"));
        assert_eq!(g.eval("RIGHT(\"abc\", 5)"), t("abc"));
        assert_eq!(g.eval("MID(\"abcdef\", 3, 2)"), t("cd"));
        assert_eq!(g.eval("MID(\"abc\", 0, 2)"), err(ErrorKind::Value));
        assert_eq!(g.eval("PROPER(\"hello wORLD o'neil 2nd\")"), t("Hello World O'Neil 2Nd"));
        assert_eq!(g.eval("CLEAN(\"a\" & CHAR(9) & \"b\")"), t("ab"));
        assert_eq!(g.eval("REPT(\"ab\", 3)"), t("ababab"));
        assert_eq!(g.eval("REPT(\"ab\", 20000)"), err(ErrorKind::Value));
        assert_eq!(g.eval("EXACT(\"a\", \"A\")"), b(false));
        assert_eq!(g.eval("T(5)"), t(""));
    }

    #[test]
    fn find_replace() {
        let g = Grid::default();
        assert_eq!(g.eval("SUBSTITUTE(\"a-b-c\", \"-\", \"+\")"), t("a+b+c"));
        assert_eq!(g.eval("SUBSTITUTE(\"a-b-c\", \"-\", \"+\", 2)"), t("a-b+c"));
        assert_eq!(g.eval("SUBSTITUTE(\"a-b-c\", \"-\", \"+\", 3)"), t("a-b-c"));
        assert_eq!(g.eval("REPLACE(\"abcdef\", 2, 3, \"XY\")"), t("aXYef"));
        assert_eq!(g.eval("FIND(\"b\", \"abcabc\", 3)"), n(5.0));
        assert_eq!(g.eval("FIND(\"B\", \"abc\")"), err(ErrorKind::Value));
        assert_eq!(g.eval("SEARCH(\"B\", \"abc\")"), n(2.0));
        assert_eq!(g.eval("SEARCH(\"c?e\", \"abcdef\")"), n(3.0));
        assert_eq!(g.eval("SEARCH(\"~?\", \"why?\")"), n(4.0));
        assert_eq!(g.eval("FIND(\"\", \"abc\")"), n(1.0));
    }

    #[test]
    fn numbers_as_text() {
        let g = Grid::default();
        assert_eq!(g.eval("TEXT(1234.567, \"#,##0.00\")"), t("1,234.57"));
        assert_eq!(g.eval("TEXT(0.25, \"0%\")"), t("25%"));
        assert_eq!(g.eval("TEXT(45366, \"yyyy-mm-dd\")"), t("2024-03-15"));
        assert_eq!(g.eval("TEXT(\"2024-03-15\", \"d mmm\")"), t("15 Mar"));
        assert_eq!(g.eval("TEXT(\"abc\", \"@!\")"), t("abc!"));
        assert_eq!(g.eval("VALUE(\"1,234.5\")"), n(1234.5));
        assert_eq!(g.eval("VALUE(\"12:00\")"), n(0.5));
        assert_eq!(g.eval("VALUE(\"x\")"), err(ErrorKind::Value));
        assert_eq!(g.eval("NUMBERVALUE(\"1.234,5\", \",\", \".\")"), n(1234.5));
        assert_eq!(g.eval("NUMBERVALUE(\"12%\")"), n(0.12));
        assert_eq!(g.eval("FIXED(1234.567, 1)"), t("1,234.6"));
        assert_eq!(g.eval("FIXED(-1234.567, -1, TRUE)"), t("-1230"));
        assert_eq!(g.eval("DOLLAR(-1234.567)"), t("($1,234.57)"));
        assert_eq!(g.eval("DOLLAR(99.5, 0)"), t("$100"));
    }

    #[test]
    fn characters() {
        let g = Grid::default();
        assert_eq!(g.eval("CHAR(65)"), t("A"));
        assert_eq!(g.eval("CHAR(128)"), t("€"));
        assert_eq!(g.eval("CODE(\"€\")"), n(128.0));
        assert_eq!(g.eval("CODE(\"abc\")"), n(97.0));
        assert_eq!(g.eval("UNICHAR(9731)"), t("☃"));
        assert_eq!(g.eval("UNICODE(\"☃\")"), n(9731.0));
        assert_eq!(g.eval("CHAR(0)"), err(ErrorKind::Value));
        assert_eq!(g.eval("ENCODEURL(\"a b&c\")"), t("a%20b%26c"));
    }

    #[test]
    fn joining_and_splitting() {
        let g = Grid::with(&[("A1", t("a")), ("A3", t("c"))]);
        assert_eq!(g.eval("TEXTJOIN(\", \", TRUE, A1:A3)"), t("a, c"));
        assert_eq!(g.eval("TEXTJOIN(\"-\", FALSE, A1:A3)"), t("a--c"));
        assert_eq!(g.eval("TEXTJOIN({\"+\",\"=\"}, TRUE, 1, 2, 3)"), t("1+2=3"));
        assert_eq!(g.eval("TEXTBEFORE(\"a.b.c\", \".\")"), t("a"));
        assert_eq!(g.eval("TEXTBEFORE(\"a.b.c\", \".\", -1)"), t("a.b"));
        assert_eq!(g.eval("TEXTAFTER(\"a.b.c\", \".\", 2)"), t("c"));
        assert_eq!(g.eval("TEXTAFTER(\"aXbxc\", \"x\", 1, 1)"), t("bxc"));
        assert_eq!(g.eval("TEXTAFTER(\"abc\", \"x\")"), err(ErrorKind::NA));
        assert_eq!(g.eval("TEXTAFTER(\"abc\", \"x\", 1, 0, 0, \"none\")"), t("none"));
        assert_eq!(g.eval("TEXTBEFORE(\"abc\", \"x\", 1, 0, 1)"), t("abc"));
        assert_eq!(g.eval_rows("TEXTSPLIT(\"a,b;c\", \",\", \";\")"), vec![vec![t("a"), t("b")], vec![t("c"), err(ErrorKind::NA)]]);
        assert_eq!(g.eval_rows("TEXTSPLIT(\"a, b,,c\", {\",\",\", \"}, , TRUE)"), vec![vec![t("a"), t("b"), t("c")]]);
        assert_eq!(g.eval("ARRAYTOTEXT({1,\"x\";TRUE,2})"), t("1, x, TRUE, 2"));
        assert_eq!(g.eval("ARRAYTOTEXT({1,\"x\";TRUE,2}, 1)"), t("{1,\"x\";TRUE,2}"));
        assert_eq!(g.eval("VALUETOTEXT(\"x\", 1)"), t("\"x\""));
    }
}
