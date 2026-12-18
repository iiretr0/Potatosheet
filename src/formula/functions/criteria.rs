//! Conditions such as `5`, `">=10"`, `"<>"`, `"app*"` used by SUMIF,
//! COUNTIFS, AVERAGEIFS, MAXIFS, DSUM-style functions and MATCH wildcards.

use std::cmp::Ordering;
use std::sync::Arc;

use crate::formula::eval::{compare, numbers_equal, Val};
use crate::formula::functions::{Args, R};
use crate::formula::value::{coerce_text_to_number, Array, ErrorKind, Value};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum CritOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone)]
pub(crate) struct Criteria {
    pub op: CritOp,
    pub operand: Value,
    /// A text operand, compiled once for matching against many cells.
    pattern: Option<Pattern>,
}

impl Criteria {
    pub fn parse(v: Value) -> R<Criteria> {
        let text = match v {
            Value::Error(e) => return Err(e),
            Value::Text(s) => s,
            Value::Empty => String::new(),
            other => return Ok(Criteria { op: CritOp::Eq, operand: other, pattern: None }),
        };
        let (op, rest) = [
            (">=", CritOp::Ge),
            ("<=", CritOp::Le),
            ("<>", CritOp::Ne),
            (">", CritOp::Gt),
            ("<", CritOp::Lt),
            ("=", CritOp::Eq),
        ]
        .iter()
        .find_map(|(p, op)| text.strip_prefix(p).map(|r| (*op, r)))
        .unwrap_or((CritOp::Eq, text.as_str()));
        let operand = if let Some(n) = coerce_text_to_number(rest) {
            Value::Number(n)
        } else if rest.eq_ignore_ascii_case("TRUE") {
            Value::Bool(true)
        } else if rest.eq_ignore_ascii_case("FALSE") {
            Value::Bool(false)
        } else if let Some(e) = ErrorKind::from_code(rest) {
            Value::Error(e)
        } else {
            Value::Text(rest.to_string())
        };
        let pattern = match &operand {
            Value::Text(t) => Some(Pattern::new(t)),
            _ => None,
        };
        Ok(Criteria { op, operand, pattern })
    }

    pub fn equals(&self, cell: &Value) -> bool {
        match (&self.operand, cell) {
            (Value::Number(x), Value::Number(y)) => numbers_equal(*x, *y),
            (Value::Number(x), Value::Text(s)) => coerce_text_to_number(s).is_some_and(|y| numbers_equal(*x, y)),
            (Value::Bool(x), Value::Bool(y)) => x == y,
            (Value::Error(x), Value::Error(y)) => x == y,
            (Value::Text(p), Value::Empty) => p.is_empty(),
            (Value::Text(p), Value::Text(s)) => match &self.pattern {
                Some(pat) => pat.matches(s),
                None => wildcard_match(p, s),
            },
            _ => false,
        }
    }

    pub fn matches(&self, cell: &Value) -> bool {
        match self.op {
            CritOp::Eq => self.equals(cell),
            CritOp::Ne => !self.equals(cell),
            op => {
                // Ordering tests only compare like with like.
                let same_kind = matches!(
                    (&self.operand, cell),
                    (Value::Number(_), Value::Number(_)) | (Value::Text(_), Value::Text(_)) | (Value::Bool(_), Value::Bool(_))
                );
                if !same_kind {
                    return false;
                }
                let Ok(o) = compare(cell, &self.operand) else {
                    return false;
                };
                match op {
                    CritOp::Lt => o == Ordering::Less,
                    CritOp::Le => o != Ordering::Greater,
                    CritOp::Gt => o == Ordering::Greater,
                    CritOp::Ge => o != Ordering::Less,
                    CritOp::Eq | CritOp::Ne => unreachable!("handled above"),
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum P {
    Lit(char),
    One,
    Any,
}

/// A wildcard pattern, lowercased and parsed once.
#[derive(Debug, Clone)]
pub(crate) struct Pattern {
    parts: Vec<P>,
    /// The lowercased text when there are no wildcards (a plain comparison).
    literal: Option<String>,
    ascii: bool,
}

impl Pattern {
    pub fn new(pattern: &str) -> Pattern {
        let mut parts = Vec::new();
        let mut chars = pattern.chars().flat_map(char::to_lowercase);
        while let Some(c) = chars.next() {
            parts.push(match c {
                '~' => match chars.next() {
                    Some(n) => P::Lit(n),
                    None => P::Lit('~'),
                },
                '*' => P::Any,
                '?' => P::One,
                c => P::Lit(c),
            });
        }
        let literal = parts
            .iter()
            .map(|p| match p {
                P::Lit(c) => Some(*c),
                _ => None,
            })
            .collect::<Option<String>>();
        let ascii = parts.iter().all(|p| !matches!(p, P::Lit(c) if !c.is_ascii()));
        Pattern { parts, literal, ascii }
    }

    /// Case-insensitive match, without allocating for ASCII text.
    pub fn matches(&self, text: &str) -> bool {
        if let Some(lit) = &self.literal {
            return if text.is_ascii() {
                lit.len() == text.len() && lit.bytes().zip(text.bytes()).all(|(a, b)| a == b.to_ascii_lowercase())
            } else {
                text.chars().flat_map(char::to_lowercase).eq(lit.chars())
            };
        }
        if self.ascii && text.is_ascii() {
            let bytes = text.as_bytes();
            return run(&self.parts, bytes.len(), |p, t| matches!(p, P::Lit(c) if *c as u32 == u32::from(bytes[t].to_ascii_lowercase())));
        }
        let text: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
        run(&self.parts, text.len(), |p, t| matches!(p, P::Lit(c) if *c == text[t]))
    }
}

/// The wildcard algorithm over `len` characters; `lit(p, t)` tells whether
/// literal part `p` matches character `t`.
fn run(pat: &[P], len: usize, lit: impl Fn(&P, usize) -> bool) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < len {
        match pat.get(p) {
            Some(P::Any) => {
                star = Some((p, t));
                p += 1;
            }
            Some(P::One) => {
                p += 1;
                t += 1;
            }
            Some(x @ P::Lit(_)) if lit(x, t) => {
                p += 1;
                t += 1;
            }
            _ => match star {
                Some((sp, st)) => {
                    p = sp + 1;
                    t = st + 1;
                    star = Some((sp, st + 1));
                }
                None => return false,
            },
        }
    }
    pat[p..].iter().all(|x| *x == P::Any)
}

/// Case-insensitive match with `*` (any run), `?` (one character) and `~`
/// (escape the next character).
pub(crate) fn wildcard_match(pattern: &str, text: &str) -> bool {
    Pattern::new(pattern).matches(text)
}

/// Does `text` use wildcards (an unescaped `*` or `?`)?
pub(crate) fn has_wildcards(text: &str) -> bool {
    let mut escaped = false;
    for c in text.chars() {
        match c {
            '~' if !escaped => escaped = true,
            '*' | '?' if !escaped => return true,
            _ => escaped = false,
        }
    }
    false
}

/// The ranges and conditions of an *IFS function: pairs of arguments from
/// `start`. All ranges must have the same shape. Returns, per position of
/// the first range, whether every condition holds. Criteria may be arrays,
/// giving one result per criteria element (`COUNTIFS(A:A, {"x","y"})`).
pub(crate) struct Conditions {
    pub rows: usize,
    pub cols: usize,
    /// Positions where all conditions hold (row-major index).
    pub hits: Vec<bool>,
    /// Positions beyond the data read (whole-column ranges stop at the last
    /// used row): they are blank in every range.
    pub blank_rows_beyond: u64,
    pub all_match_blank: bool,
}

/// One range argument of an *IFS function as data, and how many rows of it
/// lie below the data that was read.
pub(crate) fn range_data(a: &Args, i: usize) -> R<(Arc<Array>, u64)> {
    match a.val(i) {
        Val::R(area) => {
            let clipped = a.ev.clip(&area)?;
            let beyond = u64::from(area.bounds.r1 - clipped.r1);
            Ok((a.ev.materialize(&area)?, beyond))
        }
        Val::S(Value::Error(e)) => Err(e),
        // Excel requires references here; arrays are accepted too.
        Val::A(arr) => Ok((arr, 0)),
        _ => Err(ErrorKind::Value),
    }
}

/// Evaluate condition pairs `(range, criteria)` starting at argument `start`.
pub(crate) fn conditions(a: &Args, start: usize, criteria: &[Criteria]) -> R<Conditions> {
    let pairs = (a.len() - start) / 2;
    let mut first: Option<(usize, usize, u64)> = None;
    let mut hits: Vec<bool> = Vec::new();
    let mut all_match_blank = true;
    for (k, crit) in criteria.iter().enumerate().take(pairs) {
        let (data, beyond) = range_data(a, start + 2 * k)?;
        match first {
            None => {
                first = Some((data.rows(), data.cols(), beyond));
                hits = vec![true; data.len()];
            }
            Some((r, c, _)) if r != data.rows() || c != data.cols() => return Err(ErrorKind::Value),
            _ => {}
        }
        for (h, v) in hits.iter_mut().zip(data.values()) {
            if *h && !crit.matches(v) {
                *h = false;
            }
        }
        all_match_blank &= crit.matches(&Value::Empty);
    }
    let (rows, cols, beyond) = first.ok_or(ErrorKind::Value)?;
    Ok(Conditions { rows, cols, hits, blank_rows_beyond: beyond * cols as u64, all_match_blank })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards() {
        assert!(wildcard_match("app*", "Apple"));
        assert!(wildcard_match("*e", "apple"));
        assert!(wildcard_match("a?ple", "APPLE"));
        assert!(!wildcard_match("a?ple", "aple"));
        assert!(wildcard_match("*", ""));
        assert!(wildcard_match("100~*", "100*"));
        assert!(!wildcard_match("100~*", "1000"));
        assert!(wildcard_match("a*b*c", "aXXbYYc"));
        assert!(!wildcard_match("a*b*c", "aXXbYY"));
        assert!(has_wildcards("a*"));
        assert!(!has_wildcards("a~*"));
    }

    #[test]
    fn criteria_parsing() {
        let c = Criteria::parse(Value::Text(">=10".into())).unwrap();
        assert!(c.matches(&Value::Number(10.0)));
        assert!(!c.matches(&Value::Text("11".into())));
        let ne = Criteria::parse(Value::Text("<>".into())).unwrap();
        assert!(!ne.matches(&Value::Empty));
        assert!(ne.matches(&Value::Number(0.0)));
    }
}
