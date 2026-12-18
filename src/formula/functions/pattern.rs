//! Pattern functions beyond Excel's own: regular expressions (REGEXTEST,
//! REGEXEXTRACT, REGEXREPLACE, same arguments as Excel 365), fuzzy
//! matching (FUZZYSCORE, FUZZYMATCH) and SQL queries over sheet data and
//! files (SQL).

use std::cell::RefCell;
use std::sync::Arc;

use crate::formula::eval::{to_text, Val};
use crate::formula::functions::{arr, done_val, lift, num, Args, R};
use crate::formula::regex::Regex;
use crate::formula::sql;
use crate::formula::value::{Array, ErrorKind, Value};

pub(super) const NAMES: &[&str] = &["REGEXTEST", "REGEXEXTRACT", "REGEXREPLACE", "FUZZYSCORE", "FUZZYMATCH", "SQL"];

pub(super) fn call(name: &str, a: &Args) -> Option<Val> {
    Some(match name {
        "REGEXTEST" => lift(a, 2, 3, |s| {
            let re = compiled(&s.text(1)?, s.num_or(2, 0.0)? != 0.0)?;
            let text: Vec<char> = s.text(0)?.chars().collect();
            Ok(Value::Bool(re.is_match(&text).map_err(|_| ErrorKind::Num)?))
        }),
        "REGEXEXTRACT" => done_val(regexextract(a)),
        "REGEXREPLACE" => lift(a, 3, 5, |s| {
            let re = compiled(&s.text(1)?, s.num_or(4, 0.0)? != 0.0)?;
            let text: Vec<char> = s.text(0)?.chars().collect();
            let replacement = s.text(2)?;
            let occurrence = s.num_or(3, 0.0)?.trunc() as i64;
            let all = re.find_all(&text).map_err(|_| ErrorKind::Num)?;
            let pick: Option<usize> = match occurrence {
                0 => None,
                n if n > 0 => Some(n as usize - 1),
                n => all.len().checked_sub(n.unsigned_abs() as usize),
            };
            if occurrence != 0 && pick.is_none_or(|p| p >= all.len()) {
                return Ok(Value::Text(text.iter().collect()));
            }
            let mut out = String::new();
            let mut last = 0;
            for (i, caps) in all.iter().enumerate() {
                if pick.is_some_and(|p| p != i) {
                    continue;
                }
                let (st, en) = caps[0].expect("whole match");
                out.extend(&text[last..st]);
                out.push_str(&re.expand(&replacement, &text, caps));
                last = en;
            }
            out.extend(&text[last..]);
            if out.chars().count() > super::text::MAX_TEXT {
                return Err(ErrorKind::Value);
            }
            Ok(Value::Text(out))
        }),
        "FUZZYSCORE" => lift(a, 2, 2, |s| num(score(&s.text(0)?, &s.text(1)?))),
        "FUZZYMATCH" => done_val(fuzzymatch(a)),
        "SQL" => done_val(sql_fn(a)),
        _ => return None,
    })
}

// ------------------------------------------------------------- regex

thread_local! {
    /// Recently compiled patterns: formulas copied down a column reuse them.
    static CACHE: RefCell<Vec<(String, bool, Arc<Regex>)>> = const { RefCell::new(Vec::new()) };
}

fn compiled(pattern: &str, ignore_case: bool) -> R<Arc<Regex>> {
    if let Some(re) = CACHE.with(|c| c.borrow().iter().find(|(p, ci, _)| p == pattern && *ci == ignore_case).map(|e| e.2.clone())) {
        return Ok(re);
    }
    let re = Arc::new(Regex::new(pattern, ignore_case).map_err(|_| ErrorKind::Value)?);
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= 32 {
            c.remove(0);
        }
        c.push((pattern.to_string(), ignore_case, re.clone()));
    });
    Ok(re)
}

/// REGEXEXTRACT(text, pattern, [mode], [case]): mode 0 the first match,
/// 1 every match (a column), 2 the capture groups of the first match (a row).
fn regexextract(a: &Args) -> R<Val> {
    a.arity(2, 4)?;
    let mode = a.num_or(2, 0.0)?.trunc() as i64;
    if !(0..=2).contains(&mode) {
        return Err(ErrorKind::Value);
    }
    let ci = a.num_or(3, 0.0)? != 0.0;
    let run = |text: &str, pattern: &str| -> R<Vec<Value>> {
        let re = compiled(pattern, ci)?;
        let chars: Vec<char> = text.chars().collect();
        let piece = |r: Option<(usize, usize)>| Value::Text(r.map(|(s, e)| chars[s..e].iter().collect()).unwrap_or_default());
        match mode {
            1 => {
                let all = re.find_all(&chars).map_err(|_| ErrorKind::Num)?;
                if all.is_empty() {
                    return Err(ErrorKind::NA);
                }
                Ok(all.iter().map(|c| piece(c[0])).collect())
            }
            _ => {
                let caps = re.find_at(&chars, 0).map_err(|_| ErrorKind::Num)?.ok_or(ErrorKind::NA)?;
                if mode == 0 || re.group_count() == 0 {
                    Ok(vec![piece(caps[0])])
                } else {
                    Ok(caps[1..].iter().map(|c| piece(*c)).collect())
                }
            }
        }
    };
    let (tv, pv) = (a.val(0), a.val(1));
    let single = |v: &Val| match v {
        Val::S(_) => true,
        other => a.ev.array(other).is_ok_and(|x| x.len() == 1),
    };
    if single(&tv) && single(&pv) {
        let parts = run(&to_text(&a.ev.value(&tv))?, &to_text(&a.ev.value(&pv))?)?;
        let n = parts.len();
        return Ok(if mode == 2 { arr(1, n, parts) } else { arr(n, 1, parts) });
    }
    // Arrays of texts: the first result for each.
    Ok(a.ev.broadcast(&[tv, pv], &|xs| {
        let r = (|| {
            let parts = run(&to_text(&xs[0])?, &to_text(&xs[1])?)?;
            Ok(parts.into_iter().next().unwrap_or(Value::Error(ErrorKind::NA)))
        })();
        r.unwrap_or_else(Value::Error)
    }))
}

// ------------------------------------------------------------- fuzzy

/// Lowercase, strip accents of Latin letters, turn punctuation into spaces
/// and collapse runs of spaces.
fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'ī' => 'i',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => 'o',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' => 'u',
            'ý' | 'ÿ' => 'y',
            'ś' | 'š' | 'ş' => 's',
            'ź' | 'ż' | 'ž' => 'z',
            'ł' => 'l',
            'ř' => 'r',
            'ß' => {
                out.push_str("ss");
                continue;
            }
            '&' => {
                out.push_str(" and ");
                continue;
            }
            c if c.is_alphanumeric() => c,
            _ => ' ',
        };
        out.push(c);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn jaro_winkler(a: &[char], b: &[char]) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let window = (a.len().max(b.len()) / 2).saturating_sub(1);
    let mut b_used = vec![false; b.len()];
    let mut a_matches = Vec::new();
    for (i, &c) in a.iter().enumerate() {
        let lo = i.saturating_sub(window);
        let hi = (i + window + 1).min(b.len());
        if let Some(j) = (lo..hi).find(|&j| !b_used[j] && b[j] == c) {
            b_used[j] = true;
            a_matches.push(c);
        }
    }
    let m = a_matches.len() as f64;
    if m == 0.0 {
        return 0.0;
    }
    let b_matches: Vec<char> = b.iter().zip(&b_used).filter(|(_, u)| **u).map(|(c, _)| *c).collect();
    let transpositions = a_matches.iter().zip(&b_matches).filter(|(x, y)| x != y).count() as f64 / 2.0;
    let jaro = (m / a.len() as f64 + m / b.len() as f64 + (m - transpositions) / m) / 3.0;
    let prefix = a.iter().zip(b).take(4).take_while(|(x, y)| x == y).count() as f64;
    jaro + prefix * 0.1 * (1.0 - jaro)
}

fn levenshtein(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Similarity from 0 (nothing alike) to 1 (the same after normalizing):
/// the better of Jaro-Winkler on the whole text and an edit-distance ratio
/// on the words in sorted order (so "Smith, John" matches "John Smith").
pub(crate) fn score(a: &str, b: &str) -> f64 {
    let (na, nb) = (normalize(a), normalize(b));
    if na == nb {
        return 1.0;
    }
    let ca: Vec<char> = na.chars().collect();
    let cb: Vec<char> = nb.chars().collect();
    let jw = jaro_winkler(&ca, &cb);
    let sorted = |s: &str| {
        let mut w: Vec<&str> = s.split(' ').collect();
        w.sort_unstable();
        w.join(" ").chars().collect::<Vec<char>>()
    };
    let (sa, sb) = (sorted(&na), sorted(&nb));
    let longest = sa.len().max(sb.len()).max(1);
    let tokens = 1.0 - levenshtein(&sa, &sb) as f64 / longest as f64;
    let s = jw.max(tokens);
    (s * 1e6).round() / 1e6
}

/// FUZZYMATCH(lookup, lookup_array, [return_array], [min_score]): the item
/// most like `lookup`, or the matching item of `return_array`; `#N/A`
/// when nothing scores at least `min_score` (default 0.6).
fn fuzzymatch(a: &Args) -> R<Val> {
    a.arity(2, 4)?;
    let keys: Vec<String> = a.array(1)?.values().iter().map(|v| to_text(v).unwrap_or_default()).collect();
    let results = if a.has(2) { Some(a.array(2)?) } else { None };
    if let Some(r) = &results
        && r.len() != keys.len()
    {
        return Err(ErrorKind::Value);
    }
    let min = a.num_or(3, 0.6)?;
    if !(0.0..=1.0).contains(&min) {
        return Err(ErrorKind::Num);
    }
    let needle = a.val(0);
    Ok(a.ev.map(&needle, &|v| {
        let n = match to_text(v) {
            Ok(n) => n,
            Err(e) => return Value::Error(e),
        };
        let best = keys
            .iter()
            .enumerate()
            .filter(|(_, k)| !k.is_empty())
            .map(|(i, k)| (i, score(&n, k)))
            .fold(None, |best: Option<(usize, f64)>, (i, s)| if best.is_none_or(|(_, b)| s > b) { Some((i, s)) } else { best });
        match best {
            Some((i, s)) if s >= min => match &results {
                Some(r) => r.values()[i].clone(),
                None => Value::Text(keys[i].clone()),
            },
            _ => Value::Error(ErrorKind::NA),
        }
    }))
}

// ------------------------------------------------------------- SQL

/// SQL(query, [data1], [data2], …): run a query. Tables are found by
/// name (tables, defined names, sheets, ranges such as `[Sheet1!A1:C9]`,
/// or files such as `'orders.csv'`); extra arguments are available as
/// `arg1`, `arg2`, … with their first row as the column names. The result
/// spills with a header row.
fn sql_fn(a: &Args) -> R<Val> {
    a.arity(1, 255)?;
    let text = a.text(0)?;
    let extra: Vec<Arc<Array>> = (1..a.len()).map(|i| a.array(i)).collect::<R<_>>()?;
    let ctx = a.ev.ctx;
    let tables = |name: &str| -> Result<Arc<Array>, String> {
        let lower = name.to_ascii_lowercase();
        if let Some(i) = lower.strip_prefix("arg").and_then(|n| n.parse::<usize>().ok())
            && i >= 1
            && i <= extra.len()
        {
            return Ok(extra[i - 1].clone());
        }
        ctx.data_source(name)
    };
    let result = sql::query(&text, &tables).map_err(|_| ErrorKind::Value)?;
    let width = result.columns.len().max(1);
    let mut rows = Vec::with_capacity(result.rows.len() + 1);
    rows.push(result.columns.into_iter().map(Value::Text).collect::<Vec<_>>());
    for r in result.rows {
        // NULL shows as an empty cell, not 0.
        rows.push(r.into_iter().map(|v| if v.is_empty() { Value::Text(String::new()) } else { v }).collect());
    }
    if rows.len().saturating_mul(width) > crate::formula::value::MAX_ARRAY_CELLS {
        return Err(ErrorKind::Num);
    }
    Ok(Val::from_array(Array::from_rows(rows, Value::Text(String::new()))))
}

#[cfg(test)]
mod tests {
    use crate::formula::functions::testing::*;

    #[test]
    fn regex() {
        let g = Grid::with(&[("A1", t("Order 123, order 456")), ("A2", t("no digits"))]);
        assert_eq!(g.eval("REGEXTEST(A1, \"\\d+\")"), b(true));
        assert_eq!(g.eval_rows("REGEXTEST(A1:A2, \"\\d\")"), vec![vec![b(true)], vec![b(false)]]);
        assert_eq!(g.eval("REGEXTEST(\"ABC\", \"abc\")"), b(false));
        assert_eq!(g.eval("REGEXTEST(\"ABC\", \"abc\", 1)"), b(true));
        assert_eq!(g.eval("REGEXEXTRACT(A1, \"\\d+\")"), t("123"));
        assert_eq!(g.eval_rows("REGEXEXTRACT(A1, \"\\d+\", 1)"), vec![vec![t("123")], vec![t("456")]]);
        assert_eq!(g.eval_rows("REGEXEXTRACT(A1, \"(\\w+) (\\d+)\", 2)"), vec![vec![t("Order"), t("123")]]);
        assert_eq!(g.eval("REGEXEXTRACT(A2, \"\\d\")"), err(ErrorKind::NA));
        assert_eq!(g.eval_rows("REGEXEXTRACT(A1:A2, \"\\w+\")"), vec![vec![t("Order")], vec![t("no")]]);
        assert_eq!(g.eval("REGEXREPLACE(A1, \"\\d+\", \"#\")"), t("Order #, order #"));
        assert_eq!(g.eval("REGEXREPLACE(A1, \"\\d+\", \"#\", 2)"), t("Order 123, order #"));
        assert_eq!(g.eval("REGEXREPLACE(A1, \"\\d+\", \"#\", -2)"), t("Order #, order 456"));
        assert_eq!(g.eval("REGEXREPLACE(\"John Smith\", \"(\\w+) (\\w+)\", \"$2, $1\")"), t("Smith, John"));
        assert_eq!(g.eval("REGEXREPLACE(\"aAa\", \"a\", \"x\", 0, 1)"), t("xxx"));
        assert_eq!(g.eval("REGEXTEST(\"a\", \"(\")"), err(ErrorKind::Value));
        assert_eq!(g.eval("REGEXTEST(REPT(\"a\", 40), \"(a*)*b\")"), err(ErrorKind::Num));
    }

    #[test]
    fn fuzzy() {
        let g = Grid::with(&[
            ("A1", t("Acme Corporation")),
            ("A2", t("Globex Inc.")),
            ("A3", t("Initech")),
            ("B1", n(1.0)),
            ("B2", n(2.0)),
            ("B3", n(3.0)),
        ]);
        assert_eq!(g.eval("FUZZYSCORE(\"Café\", \"cafe\")"), n(1.0));
        assert_eq!(g.eval("FUZZYSCORE(\"Smith, John\", \"John Smith\")"), n(1.0));
        assert!(matches!(g.eval("FUZZYSCORE(\"apple\", \"zebra\")"), Value::Number(x) if x < 0.5));
        assert_eq!(g.eval("FUZZYMATCH(\"globex inc\", A1:A3)"), t("Globex Inc."));
        assert_eq!(g.eval("FUZZYMATCH(\"ACME corp\", A1:A3, B1:B3)"), n(1.0));
        assert_eq!(g.eval("FUZZYMATCH(\"Initek\", A1:A3, B1:B3)"), n(3.0));
        assert_eq!(g.eval("FUZZYMATCH(\"zzzz\", A1:A3)"), err(ErrorKind::NA));
        assert_eq!(g.eval_rows("FUZZYMATCH({\"initech\";\"globex\"}, A1:A3, B1:B3)"), vec![vec![n(3.0)], vec![n(2.0)]]);
    }

    #[test]
    fn sql_over_ranges() {
        let g = Grid::with(&[
            ("A1", t("name")),
            ("B1", t("qty")),
            ("A2", t("pen")),
            ("B2", n(3.0)),
            ("A3", t("ink")),
            ("B3", n(7.0)),
            ("A4", t("pen")),
            ("B4", n(1.0)),
        ]);
        assert_eq!(
            g.eval_rows("SQL(\"SELECT name, SUM(qty) AS total FROM arg1 GROUP BY name ORDER BY total DESC\", A1:B4)"),
            vec![vec![t("name"), t("total")], vec![t("ink"), n(7.0)], vec![t("pen"), n(4.0)]]
        );
        assert_eq!(g.eval("SQL(\"SELECT * FROM nowhere\")"), err(ErrorKind::Value));
        assert_eq!(g.eval("SQL(\"SELEC\")"), err(ErrorKind::Value));
    }
}
