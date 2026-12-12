//! Evaluate a formula one piece at a time, the way Excel's "Evaluate
//! Formula" does: each step shows the formula with the parts worked out so
//! far replaced by their values, and the part worked out next.
//!
//! Values always come from evaluating the formula's own pieces in the
//! cell's context, so a step can never disagree with the real result; the
//! substituted text is only for display. Branches `IF`, `IFERROR`, `IFNA`
//! and `CHOOSE` do not take are skipped, as the evaluator skips them.
//! `LET` and `LAMBDA` (whose names only exist inside them) are evaluated
//! in one step.

use crate::formula::ast::{Expr, UnaryOp};
use crate::formula::eval::Outcome;
use crate::formula::value::Value;
use crate::model::Workbook;

/// One step.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// The formula as it stands before this step (without `=`).
    pub text: String,
    /// Byte range of `text` evaluated in this step.
    pub focus: std::ops::Range<usize>,
    /// What it evaluates to.
    pub result: String,
}

/// At most this many steps; a longer formula's last step evaluates the rest.
pub const MAX_STEPS: usize = 400;

/// Functions whose reference arguments must stay references.
const TAKES_REFERENCES: [&str; 22] = [
    "ROW", "ROWS", "COLUMN", "COLUMNS", "OFFSET", "CELL", "ISREF", "FORMULATEXT", "ISFORMULA", "SHEET", "SHEETS", "SUMIF",
    "SUMIFS", "COUNTIF", "COUNTIFS", "AVERAGEIF", "AVERAGEIFS", "MAXIFS", "MINIFS", "SUBTOTAL", "AGGREGATE", "COUNTBLANK",
];

const MARK: &str = "\u{1}STEP\u{1}";

fn is_value(e: &Expr) -> bool {
    match e {
        Expr::Number(_) | Expr::Text(_) | Expr::Bool(_) | Expr::Error(_) | Expr::Missing => true,
        Expr::Unary(UnaryOp::Neg, inner) => matches!(**inner, Expr::Number(_)),
        Expr::Array(rows) => rows.iter().flatten().all(is_value),
        // Areas are handed to the function using them.
        Expr::Range(_) | Expr::Structured(_) => true,
        // Stand-ins for big results.
        Expr::Name(n) => n.starts_with('{'),
        _ => false,
    }
}

fn truthy(e: &Expr) -> Option<bool> {
    match e {
        Expr::Bool(b) => Some(*b),
        Expr::Number(n) => Some(*n != 0.0),
        Expr::Unary(UnaryOp::Neg, inner) => truthy(inner),
        Expr::Text(t) if t.eq_ignore_ascii_case("true") => Some(true),
        Expr::Text(t) if t.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    }
}

fn child(e: &Expr, i: usize) -> Option<&Expr> {
    match e {
        Expr::Paren(x) | Expr::Unary(_, x) | Expr::Percent(x) => (i == 0).then_some(&**x),
        Expr::Binary(_, a, b) => match i {
            0 => Some(a),
            1 => Some(b),
            _ => None,
        },
        Expr::Call(_, args) => args.get(i),
        _ => None,
    }
}

fn child_mut(e: &mut Expr, i: usize) -> Option<&mut Expr> {
    match e {
        Expr::Paren(x) | Expr::Unary(_, x) | Expr::Percent(x) => (i == 0).then_some(&mut **x),
        Expr::Binary(_, a, b) => match i {
            0 => Some(a),
            1 => Some(b),
            _ => None,
        },
        Expr::Call(_, args) => args.get_mut(i),
        _ => None,
    }
}

fn at<'a>(e: &'a Expr, path: &[usize]) -> &'a Expr {
    path.iter().fold(e, |node, &i| child(node, i).expect("valid path"))
}

fn at_mut<'a>(e: &'a mut Expr, path: &[usize]) -> &'a mut Expr {
    path.iter().fold(e, |node, &i| child_mut(node, i).expect("valid path"))
}

/// The next piece to evaluate in `shown`, as a path of child indexes.
fn next(shown: &Expr, path: &mut Vec<usize>, parent_takes_refs: bool) -> Option<Vec<usize>> {
    if is_value(shown) {
        return None;
    }
    if matches!(shown, Expr::Ref(_)) && parent_takes_refs {
        return None;
    }
    let search = |i: usize, path: &mut Vec<usize>, takes_refs: bool| -> Option<Vec<usize>> {
        let c = child(shown, i)?;
        path.push(i);
        let found = next(c, path, takes_refs);
        path.pop();
        found
    };
    match shown {
        Expr::Paren(_) | Expr::Unary(..) | Expr::Percent(_) => {
            if let Some(p) = search(0, path, false) {
                return Some(p);
            }
        }
        Expr::Binary(op, ..) => {
            // A range operator needs its references.
            let refs = op.symbol() == ":";
            for i in 0..2 {
                if let Some(p) = search(i, path, refs) {
                    return Some(p);
                }
            }
        }
        Expr::Call(name, args) => {
            let upper = name.to_ascii_uppercase();
            let upper = upper.trim_start_matches("_XLFN.");
            if matches!(upper, "LET" | "LAMBDA") {
                return Some(path.clone());
            }
            let refs = TAKES_REFERENCES.contains(&upper);
            // Short-circuits: the branch not taken is never evaluated.
            let lazy: Option<usize> = match upper {
                "IF" | "IFERROR" | "IFNA" | "CHOOSE" => Some(1),
                _ => None,
            };
            let first_args = lazy.unwrap_or(args.len());
            for i in 0..first_args.min(args.len()) {
                if let Some(p) = search(i, path, refs) {
                    return Some(p);
                }
            }
            if lazy.is_some() {
                let decided = &args[0];
                let chosen: Option<usize> = match upper {
                    "IF" => truthy(decided).map(|t| if t { 1 } else { 2 }),
                    "IFERROR" => Some(if matches!(decided, Expr::Error(_)) { 1 } else { usize::MAX }),
                    "IFNA" => Some(if matches!(decided, Expr::Error(crate::formula::value::ErrorKind::NA)) { 1 } else { usize::MAX }),
                    _ => match decided {
                        Expr::Number(n) if *n >= 1.0 => Some(*n as usize),
                        _ => None,
                    },
                };
                match chosen {
                    Some(i) if i < args.len() => {
                        if let Some(p) = search(i, path, refs) {
                            return Some(p);
                        }
                    }
                    Some(_) => {}
                    // Not a plain choice (an error, or text): evaluate the call as a whole.
                    None => return Some(path.clone()),
                }
            }
        }
        _ => {}
    }
    Some(path.clone())
}

/// A value as formula text (a stand-in for big arrays).
fn literal(o: &Outcome) -> Expr {
    let one = |v: &Value| match v {
        Value::Empty => Expr::Number(0.0),
        Value::Number(n) => Expr::Number(*n),
        Value::Text(t) => Expr::Text(t.clone()),
        Value::Bool(b) => Expr::Bool(*b),
        Value::Error(e) => Expr::Error(*e),
    };
    match o {
        Outcome::Value(v) => one(v),
        Outcome::Array(a) if a.len() <= 60 => Expr::Array((0..a.rows()).map(|r| a.row(r).iter().map(one).collect()).collect()),
        Outcome::Array(a) => Expr::Name(format!("{{{}×{} array}}", a.rows(), a.cols())),
    }
}

fn show(o: &Outcome) -> String {
    let e = literal(o);
    match (&e, o) {
        (Expr::Number(_), Outcome::Value(Value::Empty)) => "0 (empty)".into(),
        _ => e.to_string(),
    }
}

/// Every step of evaluating the formula in (`col`, `row`). The last step's
/// result is the cell's value.
pub fn steps(wb: &Workbook, sheet: &str, col: u32, row: u32) -> Result<Vec<Step>, String> {
    let input = wb.input(sheet, col, row);
    let formula = input.as_formula().ok_or("The cell does not hold a formula")?;
    let original = formula.expr().ok_or_else(|| format!("The formula does not work: {}", formula.error().unwrap_or_default()))?.into_owned();
    let mut shown = original.clone();
    let mut out = Vec::new();
    let eval = |e: &Expr| wb.evaluate_expr_at_sheet(sheet, col, row, e, None).ok_or("The sheet no longer exists".to_string());
    while let Some(path) = next(&shown, &mut Vec::new(), false) {
        // Past the limit, the rest goes in one step.
        let path = if out.len() + 1 >= MAX_STEPS { Vec::new() } else { path };
        let piece = at(&shown, &path).to_string();
        let mut marked = shown.clone();
        *at_mut(&mut marked, &path) = Expr::Name(MARK.into());
        let marked = marked.to_string();
        let start = marked.find(MARK).expect("marker printed");
        let text = marked.replacen(MARK, &piece, 1);
        let value = eval(at(&original, &path))?;
        out.push(Step { focus: start..start + piece.len(), text, result: show(&value) });
        *at_mut(&mut shown, &path) = literal(&value);
        if path.is_empty() {
            break;
        }
    }
    if out.is_empty() {
        // A formula that is just a value: one step.
        let value = eval(&original)?;
        let text = original.to_string();
        out.push(Step { focus: 0..text.len(), text, result: show(&value) });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::testing::sheet;

    fn trail(wb: &Workbook, col: u32) -> Vec<String> {
        steps(wb, "Sheet1", col, 0)
            .unwrap()
            .iter()
            .map(|s| format!("{}[{}]{} → {}", &s.text[..s.focus.start], &s.text[s.focus.clone()], &s.text[s.focus.end..], s.result))
            .collect()
    }

    #[test]
    fn evaluates_in_order() {
        let wb = sheet(&[&["2", "3", "=A1*B1+SUM(A1:B1)"]]);
        assert_eq!(
            trail(&wb, 2),
            vec![
                "[A1]*B1+SUM(A1:B1) → 2",
                "2*[B1]+SUM(A1:B1) → 3",
                "[2*3]+SUM(A1:B1) → 6",
                "6+[SUM(A1:B1)] → 5",
                "[6+5] → 11",
            ]
        );
        assert_eq!(steps(&wb, "Sheet1", 2, 0).unwrap().last().unwrap().result, "11");
    }

    #[test]
    fn skips_branches_not_taken() {
        let wb = sheet(&[&["0", "=IF(A1>0,1/A1,\"none\")", "=IFERROR(1/A1,-1)", "=CHOOSE(2,A1,\"b\",1/0)", "=ROW(A1)+LET(x,2,x*x)"]]);
        assert_eq!(trail(&wb, 1), vec!["IF([A1]>0,1/A1,\"none\") → 0", "IF([0>0],1/A1,\"none\") → FALSE", "[IF(FALSE,1/A1,\"none\")] → \"none\""]);
        assert_eq!(
            trail(&wb, 2),
            vec!["IFERROR(1/[A1],-1) → 0", "IFERROR([1/0],-1) → #DIV/0!", "[IFERROR(#DIV/0!,-1)] → -1"]
        );
        assert_eq!(trail(&wb, 3), vec!["[CHOOSE(2,A1,\"b\",1/0)] → \"b\""]);
        // References that must stay references, and LET in one step.
        assert_eq!(trail(&wb, 4), vec!["[ROW(A1)]+LET(x,2,x*x) → 1", "1+[LET(x,2,x*x)] → 4", "[1+4] → 5"]);
    }

    #[test]
    fn plain_and_broken_formulas() {
        let wb = sheet(&[&["=5", "=SEQUENCE(2)*2", "x"]]);
        assert_eq!(trail(&wb, 0), vec!["[5] → 5"]);
        assert_eq!(trail(&wb, 1), vec!["[SEQUENCE(2)]*2 → {1;2}", "[{1;2}*2] → {2;4}"]);
        assert!(steps(&wb, "Sheet1", 2, 0).is_err());
    }
}
