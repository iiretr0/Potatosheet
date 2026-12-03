//! AutoFilter: which rows a filter hides, and the values its buttons list.
//!
//! As in Excel, a filter is worked out when it is applied; editing data
//! afterwards does not re-filter until the filter is reapplied.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::formula::value::Value;
use crate::model::rules::{AutoFilter, Criterion, FilterOp};
use crate::model::Workbook;
use crate::tools::compare_values;

/// The rows `filter` hides on `sheet`.
pub fn hidden_rows(wb: &Workbook, sheet: &str, filter: &AutoFilter) -> BTreeSet<u32> {
    let mut hidden = BTreeSet::new();
    for (&col, crit) in &filter.criteria {
        if col < filter.bounds.c0 || col > filter.bounds.c1 {
            continue;
        }
        let pass = passing_rows(wb, sheet, filter, col, crit);
        hidden.extend(filter.data_rows().filter(|r| !pass.contains(r)));
    }
    hidden
}

/// Rows of the filter that `crit` lets through in column `col`.
fn passing_rows(wb: &Workbook, sheet: &str, filter: &AutoFilter, col: u32, crit: &Criterion) -> BTreeSet<u32> {
    let cells: Vec<(u32, Value)> = filter.data_rows().map(|r| (r, wb.value(sheet, col, r))).collect();
    match crit {
        Criterion::Values { shown, blanks } => {
            let shown: BTreeSet<String> = shown.iter().map(|s| s.to_lowercase()).collect();
            cells
                .into_iter()
                .filter(|(_, v)| if v.is_empty() { *blanks } else { shown.contains(&v.display().to_lowercase()) })
                .map(|(r, _)| r)
                .collect()
        }
        Criterion::Custom { first, second } => cells
            .into_iter()
            .filter(|(_, v)| {
                let a = test(v, first.0, &first.1);
                match second {
                    None => a,
                    Some((true, op, t)) => a && test(v, *op, t),
                    Some((false, op, t)) => a || test(v, *op, t),
                }
            })
            .map(|(r, _)| r)
            .collect(),
        Criterion::Top { count, percent, bottom } => {
            let mut nums: Vec<f64> = cells.iter().filter_map(|(_, v)| number(v)).collect();
            if nums.is_empty() {
                return BTreeSet::new();
            }
            nums.sort_by(|a, b| if *bottom { a.total_cmp(b) } else { b.total_cmp(a) });
            let n = if *percent { (nums.len() as f64 * count / 100.0).floor() } else { count.floor() };
            let n = (n.max(1.0) as usize).min(nums.len());
            let edge = nums[n - 1];
            cells
                .into_iter()
                .filter(|(_, v)| number(v).is_some_and(|x| if *bottom { x <= edge } else { x >= edge }))
                .map(|(r, _)| r)
                .collect()
        }
        Criterion::Average { above } => {
            let nums: Vec<f64> = cells.iter().filter_map(|(_, v)| number(v)).collect();
            if nums.is_empty() {
                return BTreeSet::new();
            }
            let mean = nums.iter().sum::<f64>() / nums.len() as f64;
            cells
                .into_iter()
                .filter(|(_, v)| number(v).is_some_and(|x| if *above { x > mean } else { x < mean }))
                .map(|(r, _)| r)
                .collect()
        }
    }
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => Some(*n),
        _ => None,
    }
}

/// One condition of a custom filter against a cell. Numbers compare as
/// numbers when the criterion is a number; text compares ignoring case,
/// and `=`/`<>` accept `*` and `?` wildcards (`~` escapes them).
pub fn test(v: &Value, op: FilterOp, crit: &str) -> bool {
    let crit_num = crit.trim().parse::<f64>().ok();
    let text = v.display().to_lowercase();
    let c = crit.to_lowercase();
    if let (Some(x), Some(y)) = (number(v), crit_num) {
        return match op {
            FilterOp::Equal => x == y,
            FilterOp::NotEqual => x != y,
            FilterOp::Greater => x > y,
            FilterOp::GreaterOrEqual => x >= y,
            FilterOp::Less => x < y,
            FilterOp::LessOrEqual => x <= y,
            FilterOp::BeginsWith => text.starts_with(&c),
            FilterOp::EndsWith => text.ends_with(&c),
            FilterOp::Contains => text.contains(&c),
            FilterOp::NotContains => !text.contains(&c),
        };
    }
    match op {
        FilterOp::Equal => wildcard_match(&c, &text),
        FilterOp::NotEqual => !wildcard_match(&c, &text),
        // Text against a number limit (or vice versa) never passes an inequality.
        FilterOp::Greater | FilterOp::GreaterOrEqual | FilterOp::Less | FilterOp::LessOrEqual => {
            if v.is_empty() || crit_num.is_some() || number(v).is_some() {
                return false;
            }
            let o = text.cmp(&c);
            match op {
                FilterOp::Greater => o.is_gt(),
                FilterOp::GreaterOrEqual => o.is_ge(),
                FilterOp::Less => o.is_lt(),
                _ => o.is_le(),
            }
        }
        FilterOp::BeginsWith => text.starts_with(&c),
        FilterOp::EndsWith => text.ends_with(&c),
        FilterOp::Contains => text.contains(&c),
        FilterOp::NotContains => !text.contains(&c),
    }
}

/// `*` any run, `?` any one character, `~` escapes; the whole text must match.
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    // Tokens: Some(c) literal, None for `?`, and a star marker.
    #[derive(Clone, Copy, PartialEq)]
    enum Tok {
        Lit(char),
        One,
        Any,
    }
    let mut toks = Vec::new();
    let mut i = 0;
    while i < p.len() {
        match p[i] {
            '~' if i + 1 < p.len() => {
                toks.push(Tok::Lit(p[i + 1]));
                i += 1;
            }
            '*' => toks.push(Tok::Any),
            '?' => toks.push(Tok::One),
            c => toks.push(Tok::Lit(c)),
        }
        i += 1;
    }
    // Classic two-pointer match with backtracking to the last star.
    let (mut ti, mut ki) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if ki < toks.len() && (toks[ki] == Tok::One || toks[ki] == Tok::Lit(t[ti])) {
            ti += 1;
            ki += 1;
        } else if ki < toks.len() && toks[ki] == Tok::Any {
            star = Some((ki, ti));
            ki += 1;
        } else if let Some((sk, st)) = star {
            ki = sk + 1;
            ti = st + 1;
            star = Some((sk, st + 1));
        } else {
            return false;
        }
    }
    toks[ki..].iter().all(|&k| k == Tok::Any)
}

/// The distinct values a filter button lists for `col`, in sort order, with
/// how often each appears, counting only rows the *other* columns' criteria
/// let through (as Excel does). The flag says whether there are blanks.
pub fn column_values(wb: &Workbook, sheet: &str, filter: &AutoFilter, col: u32) -> (Vec<(String, usize)>, bool) {
    let mut others = filter.clone();
    others.criteria.remove(&col);
    let hidden = hidden_rows(wb, sheet, &others);
    let mut seen: HashMap<String, (Value, String, usize)> = HashMap::new();
    let mut blanks = false;
    for r in filter.data_rows() {
        if hidden.contains(&r) {
            continue;
        }
        let v = wb.value(sheet, col, r);
        if v.is_empty() {
            blanks = true;
            continue;
        }
        let shown = v.display();
        seen.entry(shown.to_lowercase()).or_insert_with(|| (v.clone(), shown, 0)).2 += 1;
    }
    let mut items: Vec<(Value, String, usize)> = seen.into_values().collect();
    items.sort_by(|a, b| compare_values(&a.0, &b.0, false));
    (items.into_iter().map(|(_, s, n)| (s, n)).collect(), blanks)
}

/// Read a criterion typed as text, for the command line:
/// `>100`, `<=5`, `=*son`, `<>x`, `contains abc`, `begins A`,
/// `top 10`, `top 10%`, `bottom 3`, `above average`, `below average`,
/// `blanks`, or `a,b,c` (show these values).
pub fn parse_criterion(text: &str) -> Result<Criterion, String> {
    let t = text.trim();
    let lower = t.to_lowercase();
    if lower.is_empty() {
        return Err("Give a condition, e.g. >100, contains abc, top 10, or a list of values".into());
    }
    match lower.as_str() {
        "above average" => return Ok(Criterion::Average { above: true }),
        "below average" => return Ok(Criterion::Average { above: false }),
        "blanks" | "(blanks)" => return Ok(Criterion::Values { shown: BTreeSet::new(), blanks: true }),
        _ => {}
    }
    for (word, bottom) in [("top ", false), ("bottom ", true)] {
        if let Some(rest) = lower.strip_prefix(word) {
            let rest = rest.trim();
            let (num, percent) = match rest.strip_suffix('%') {
                Some(n) => (n.trim(), true),
                None => (rest, false),
            };
            let count: f64 = num.parse().map_err(|_| format!("'{}' is not a number", num))?;
            if count <= 0.0 {
                return Err("The count must be above 0".into());
            }
            return Ok(Criterion::Top { count, percent, bottom });
        }
    }
    for sym in ["<>", ">=", "<=", "=", ">", "<"] {
        if let Some(rest) = t.strip_prefix(sym) {
            let op = FilterOp::parse(sym).expect("known symbol");
            return Ok(Criterion::Custom { first: (op, rest.trim().to_string()), second: None });
        }
    }
    if let Some((word, rest)) = t.split_once(' ')
        && let Some(op) = FilterOp::parse(word)
    {
        return Ok(Criterion::Custom { first: (op, rest.trim().to_string()), second: None });
    }
    let shown: BTreeSet<String> = t.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    Ok(Criterion::Values { shown, blanks: false })
}

/// Criteria with a column filtered out removed, for "Clear filter from column".
pub fn without_column(criteria: &BTreeMap<u32, Criterion>, col: u32) -> BTreeMap<u32, Criterion> {
    let mut c = criteria.clone();
    c.remove(&col);
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::testing::*;

    fn data() -> (Workbook, AutoFilter) {
        let wb = sheet(&[
            &["Item", "Qty", "Where"],
            &["apple", "5", "north"],
            &["pear", "50", "south"],
            &["plum", "", "north"],
            &["Apple pie", "12", "east"],
            &["kiwi", "7", "south"],
        ]);
        (wb, AutoFilter::new(b("A1:C6")))
    }

    fn shown_rows(wb: &Workbook, f: &AutoFilter) -> Vec<u32> {
        let hidden = hidden_rows(wb, "Sheet1", f);
        f.data_rows().filter(|r| !hidden.contains(r)).collect()
    }

    #[test]
    fn criteria_hide_rows() {
        let (wb, mut f) = data();
        f.criteria.insert(1, parse_criterion(">6").unwrap());
        assert_eq!(shown_rows(&wb, &f), [2, 4, 5]);
        f.criteria.insert(2, parse_criterion("south").unwrap());
        assert_eq!(shown_rows(&wb, &f), [2, 5]);
        f.criteria.clear();
        f.criteria.insert(0, parse_criterion("=apple*").unwrap());
        assert_eq!(shown_rows(&wb, &f), [1, 4]);
        f.criteria.insert(0, parse_criterion("contains P").unwrap());
        assert_eq!(shown_rows(&wb, &f), [1, 2, 3, 4]);
        f.criteria.insert(0, Criterion::Custom {
            first: (FilterOp::BeginsWith, "p".into()),
            second: Some((false, FilterOp::Equal, "kiwi".into())),
        });
        assert_eq!(shown_rows(&wb, &f), [2, 3, 5]);
        f.criteria.clear();
        f.criteria.insert(1, parse_criterion("top 2").unwrap());
        assert_eq!(shown_rows(&wb, &f), [2, 4]);
        f.criteria.insert(1, parse_criterion("bottom 50%").unwrap());
        assert_eq!(shown_rows(&wb, &f), [1, 5]);
        f.criteria.insert(1, parse_criterion("above average").unwrap());
        assert_eq!(shown_rows(&wb, &f), [2]);
        f.criteria.insert(1, parse_criterion("blanks").unwrap());
        assert_eq!(shown_rows(&wb, &f), [3]);
    }

    #[test]
    fn listed_values_follow_other_columns() {
        let (wb, mut f) = data();
        let (values, blanks) = column_values(&wb, "Sheet1", &f, 1);
        assert_eq!(values.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>(), ["5", "7", "12", "50"]);
        assert!(blanks);
        f.criteria.insert(2, parse_criterion("north").unwrap());
        let (values, _) = column_values(&wb, "Sheet1", &f, 0);
        assert_eq!(values.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>(), ["apple", "plum"]);
        // A column's own criterion does not narrow its own list.
        let (values, _) = column_values(&wb, "Sheet1", &f, 2);
        assert_eq!(values.len(), 3);
    }

    #[test]
    fn wildcards() {
        assert!(wildcard_match("a*e", "apple"));
        assert!(wildcard_match("?ear", "pear"));
        assert!(!wildcard_match("?ear", "spear"));
        assert!(wildcard_match("*", ""));
        assert!(wildcard_match("100~*", "100*"));
        assert!(!wildcard_match("100~*", "1000"));
        assert!(parse_criterion("top x").is_err());
    }
}
