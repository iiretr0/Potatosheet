//! Data validation: checking an entry against a cell's rule, the items of
//! a drop-down list, and finding cells that break their rules.

use crate::formula::ast::{Bounds, Expr};
use crate::formula::eval::Outcome;
use crate::formula::functions::parse_date_time;
use crate::formula::parser::parse_formula;
use crate::formula::value::Value;
use crate::model::rules::{ErrorStyle, SheetRules, Validation, ValidationKind};
use crate::model::Workbook;
use crate::tools::{first_value, rule_formula_at, subtract};

/// An entry that breaks a rule, with what to tell the user.
#[derive(Debug, Clone, PartialEq)]
pub struct Violation {
    pub style: ErrorStyle,
    pub title: String,
    pub message: String,
}

/// The rule covering a cell, if any.
pub fn rule_at(rules: &SheetRules, col: u32, row: u32) -> Option<&Validation> {
    rules.validations.iter().find(|v| v.covers(col, row))
}

/// Add `v`, taking its cells away from older rules (a cell has one rule).
pub fn add_rule(rules: &mut SheetRules, v: Validation) {
    remove_rules_in(rules, &v.ranges);
    if v.kind != ValidationKind::Any || !v.input_message.is_empty() {
        rules.validations.push(v);
    }
}

/// Clear validation from `ranges`.
pub fn remove_rules_in(rules: &mut SheetRules, ranges: &[Bounds]) {
    for old in &mut rules.validations {
        for cut in ranges {
            old.ranges = old.ranges.iter().flat_map(|b| subtract(*b, *cut)).collect();
        }
    }
    rules.validations.retain(|v| !v.ranges.is_empty());
}

/// Check that a rule's settings make sense before it is added.
pub fn check_rule(v: &Validation) -> Result<(), String> {
    let needs1 = v.kind != ValidationKind::Any;
    if needs1 && v.formula1.trim().is_empty() {
        return Err(match v.kind {
            ValidationKind::List => "Give the list items (a,b,c) or a range".into(),
            ValidationKind::Custom => "Give a formula".into(),
            _ => "Give a value to compare with".into(),
        });
    }
    if v.kind.uses_compare() && v.compare.needs_two() && v.formula2.trim().is_empty() {
        return Err("Give both limits".into());
    }
    for f in [&v.formula1, &v.formula2] {
        if !f.trim().is_empty() && v.kind != ValidationKind::List {
            parse_formula(f.trim().trim_start_matches('=')).map_err(|e| format!("'{}': {}", f, e))?;
        }
    }
    Ok(())
}

/// Turn what a user typed into rule text: a number, date or formula stays,
/// anything else becomes a text constant.
pub fn limit_text(typed: &str) -> String {
    let t = typed.trim();
    if let Some(f) = t.strip_prefix('=') {
        return f.to_string();
    }
    if t.parse::<f64>().is_ok() {
        return t.to_string();
    }
    // Dates before formulas: 2024-01-01 is a date, not 2024 minus 1 minus 1.
    if let Some(serial) = parse_date_time(t) {
        return serial.to_string();
    }
    if parse_formula(t).is_ok_and(|e| !matches!(e, Expr::Name(_))) {
        return t.to_string();
    }
    format!("\"{}\"", t.replace('"', "\"\""))
}

/// Check `value` (what a cell would hold) against the rule at (`col`, `row`).
pub fn check(wb: &Workbook, sheet: &str, col: u32, row: u32, value: &Value) -> Result<(), Violation> {
    let Some(rules) = wb.sheet_rules(sheet) else { return Ok(()) };
    let Some(rule) = rule_at(rules, col, row) else { return Ok(()) };
    if passes(wb, sheet, rule, col, row, value) {
        return Ok(());
    }
    Err(Violation {
        style: rule.error_style,
        title: if rule.error_title.is_empty() { "Not allowed".to_string() } else { rule.error_title.clone() },
        message: if rule.error_message.is_empty() { default_message(rule) } else { rule.error_message.clone() },
    })
}

fn default_message(rule: &Validation) -> String {
    let what = match rule.kind {
        ValidationKind::Any => return "This value is not allowed here".into(),
        ValidationKind::List => return "Choose a value from the list".into(),
        ValidationKind::Custom => return "This value does not meet the cell's rule".into(),
        ValidationKind::WholeNumber => "a whole number",
        ValidationKind::Decimal => "a number",
        ValidationKind::Date => "a date",
        ValidationKind::Time => "a time",
        ValidationKind::TextLength => "text whose length is",
    };
    let limits = if rule.compare.needs_two() {
        format!("{} {} and {}", rule.compare.label(), shown_limit(&rule.formula1), shown_limit(&rule.formula2))
    } else {
        format!("{} {}", rule.compare.label(), shown_limit(&rule.formula1))
    };
    format!("Enter {} {}", what, limits)
}

fn shown_limit(f: &str) -> String {
    let t = f.trim();
    match t.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        Some(inner) => inner.replace("\"\"", "\""),
        None => t.to_string(),
    }
}

fn passes(wb: &Workbook, sheet: &str, rule: &Validation, col: u32, row: u32, value: &Value) -> bool {
    if value.is_empty() || matches!(value, Value::Text(s) if s.is_empty()) {
        return rule.allow_blank || rule.kind == ValidationKind::Any;
    }
    let limit = |f: &str| -> Option<f64> {
        let expr = parse_formula(f.trim().trim_start_matches('=')).ok()?;
        match first_value(&rule_formula_at(wb, sheet, rule.anchor(), col, row, &expr, Some(value))) {
            Value::Number(n) => Some(n),
            Value::Bool(b) => Some(f64::from(u8::from(b))),
            Value::Text(s) => s.trim().parse().ok().or_else(|| parse_date_time(&s)),
            _ => None,
        }
    };
    let in_limits = |x: f64| -> bool {
        let Some(a) = limit(&rule.formula1) else { return false };
        let b = if rule.compare.needs_two() {
            match limit(&rule.formula2) {
                Some(b) => b,
                None => return false,
            }
        } else {
            a
        };
        rule.compare.test(x, a, b)
    };
    let number = match value {
        Value::Number(n) => Some(*n),
        _ => None,
    };
    match rule.kind {
        ValidationKind::Any => true,
        ValidationKind::WholeNumber => number.is_some_and(|x| x.fract() == 0.0 && in_limits(x)),
        ValidationKind::Decimal | ValidationKind::Date => number.is_some_and(in_limits),
        ValidationKind::Time => number.is_some_and(|x| (0.0..1.0).contains(&x.fract().abs()) && in_limits(x)),
        ValidationKind::TextLength => in_limits(value.display().chars().count() as f64),
        ValidationKind::List => {
            let shown = value.display().to_lowercase();
            list_items(wb, sheet, rule, col, row).iter().any(|i| i.to_lowercase() == shown)
        }
        ValidationKind::Custom => {
            let Ok(expr) = parse_formula(rule.formula1.trim().trim_start_matches('=')) else { return false };
            let result = first_value(&rule_formula_at(wb, sheet, rule.anchor(), col, row, &expr, Some(value)));
            matches!(result, Value::Bool(true)) || matches!(result, Value::Number(n) if n != 0.0)
        }
    }
}

/// The allowed values of a list rule, as shown in its drop-down.
pub fn list_items(wb: &Workbook, sheet: &str, rule: &Validation, col: u32, row: u32) -> Vec<String> {
    let src = rule.formula1.trim().trim_start_matches('=');
    // A typed-in list is stored as one quoted string: "a,b,c".
    if let Some(inner) = src.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return inner.replace("\"\"", "\"").split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    }
    match parse_formula(src) {
        Ok(expr) => match rule_formula_at(wb, sheet, rule.anchor(), col, row, &expr, None) {
            Outcome::Array(a) => a.values().iter().filter(|v| !v.is_empty()).map(Value::display).collect(),
            Outcome::Value(v) if v.is_empty() => Vec::new(),
            Outcome::Value(Value::Text(s)) => s.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
            Outcome::Value(v) => vec![v.display()],
        },
        // Plain words without quotes: a,b,c
        Err(_) => src.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
    }
}

/// Filled cells that break their rule (Excel's "Circle Invalid Data").
pub fn invalid_cells(wb: &Workbook, sheet: &str) -> Vec<(u32, u32)> {
    let Some(rules) = wb.sheet_rules(sheet) else { return Vec::new() };
    let mut out = Vec::new();
    for rule in &rules.validations {
        for b in &rule.ranges {
            for (c, r) in wb.filled_cells(sheet, *b) {
                if rule_at(rules, c, r).is_some_and(|x| std::ptr::eq(x, rule)) && !passes(wb, sheet, rule, c, r, &wb.value(sheet, c, r)) {
                    out.push((c, r));
                }
            }
        }
    }
    out.sort_unstable_by_key(|&(c, r)| (r, c));
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::rules::Compare;
    use crate::tools::testing::*;

    fn with_rule(wb: &mut Workbook, v: Validation) {
        let mut rules = wb.sheet_rules("Sheet1").unwrap().clone();
        check_rule(&v).unwrap();
        add_rule(&mut rules, v);
        wb.set_sheet_rules("Sheet1", rules).unwrap();
    }

    fn ok(wb: &Workbook, a1: &str, v: Value) -> bool {
        let p = crate::model::address::parse_a1(a1).unwrap();
        check(wb, "Sheet1", p.col, p.row, &v).is_ok()
    }

    fn n(x: f64) -> Value {
        Value::Number(x)
    }

    #[test]
    fn numbers_dates_lengths() {
        let mut wb = sheet(&[&["", "", "", "100"]]);
        let mut v = Validation::new(vec![b("A1:A10")], ValidationKind::WholeNumber);
        v.formula1 = "1".into();
        v.formula2 = "$D$1".into();
        with_rule(&mut wb, v);
        assert!(ok(&wb, "A2", n(50.0)));
        assert!(!ok(&wb, "A2", n(50.5)));
        assert!(!ok(&wb, "A2", n(101.0)));
        assert!(!ok(&wb, "A2", Value::Text("x".into())));
        assert!(ok(&wb, "A2", Value::Empty), "blanks allowed by default");
        assert!(ok(&wb, "B2", n(-5.0)), "outside the rule's cells");
        let e = check(&wb, "Sheet1", 0, 1, &n(0.0)).unwrap_err();
        assert_eq!(e.message, "Enter a whole number between 1 and $D$1");

        let mut v = Validation::new(vec![b("B1:B5")], ValidationKind::TextLength);
        v.compare = Compare::LessOrEqual;
        v.formula1 = "3".into();
        v.error_style = ErrorStyle::Warning;
        v.error_message = "Keep it short".into();
        with_rule(&mut wb, v);
        assert!(ok(&wb, "B1", Value::Text("abc".into())));
        let e = check(&wb, "Sheet1", 1, 0, &Value::Text("abcd".into())).unwrap_err();
        assert_eq!((e.style, e.message.as_str()), (ErrorStyle::Warning, "Keep it short"));

        let mut v = Validation::new(vec![b("C1:C5")], ValidationKind::Date);
        v.compare = Compare::GreaterOrEqual;
        v.formula1 = limit_text("2024-01-01");
        with_rule(&mut wb, v);
        assert!(ok(&wb, "C1", n(45_300.0)));
        assert!(!ok(&wb, "C1", n(45_000.0)));
    }

    #[test]
    fn lists_custom_and_replacing() {
        let mut wb = sheet(&[&["Red", "", "5"], &["Green", "", ""], &["Blue", "", ""]]);
        let mut v = Validation::new(vec![b("B1:B9")], ValidationKind::List);
        v.formula1 = "$A$1:$A$3".into();
        with_rule(&mut wb, v);
        let rule = rule_at(wb.sheet_rules("Sheet1").unwrap(), 1, 4).unwrap().clone();
        assert_eq!(list_items(&wb, "Sheet1", &rule, 1, 4), ["Red", "Green", "Blue"]);
        assert!(ok(&wb, "B5", Value::Text("green".into())));
        assert!(!ok(&wb, "B5", Value::Text("Pink".into())));

        // A new rule over part of the old one takes those cells.
        let mut v = Validation::new(vec![b("B1:B2")], ValidationKind::List);
        v.formula1 = Validation::list_literal(&["Yes", "No"]);
        with_rule(&mut wb, v);
        assert!(ok(&wb, "B1", Value::Text("Yes".into())));
        assert!(!ok(&wb, "B1", Value::Text("Red".into())));
        assert!(ok(&wb, "B3", Value::Text("Red".into())));

        // Custom: the formula is written for the first cell and moves along.
        let mut v = Validation::new(vec![b("D1:D3")], ValidationKind::Custom);
        v.formula1 = "D1<C1".into();
        with_rule(&mut wb, v);
        assert!(ok(&wb, "D1", n(4.0)));
        assert!(!ok(&wb, "D1", n(6.0)));
        assert!(!ok(&wb, "D2", n(1.0)), "C2 is blank, so D2 must be below 0");

        // Circle invalid data.
        wb.set_cell_text("Sheet1", 1, 5, "Pink").unwrap();
        wb.set_cell_text("Sheet1", 1, 6, "Blue").unwrap();
        wb.set_cell_text("Sheet1", 3, 0, "9").unwrap();
        assert_eq!(invalid_cells(&wb, "Sheet1"), [(3, 0), (1, 5)]);

        let mut r = rules_of(&wb);
        remove_rules_in(&mut r, &[b("A1:Z99")]);
        assert!(r.validations.is_empty());
        assert_eq!(limit_text("abc"), "\"abc\"");
        assert_eq!(limit_text("=A1"), "A1");
        assert_eq!(limit_text("12.5"), "12.5");
    }

    fn rules_of(wb: &Workbook) -> SheetRules {
        wb.sheet_rules("Sheet1").unwrap().clone()
    }
}
