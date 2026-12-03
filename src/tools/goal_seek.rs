//! Goal Seek: find the value of an input cell that makes a formula reach a
//! target. Works on a copy of the workbook, so nothing changes until the
//! answer is applied.

use crate::formula::value::Value;
use crate::model::{CellInput, Workbook};

/// The answer and how close the formula got.
#[derive(Debug, Clone, PartialEq)]
pub struct Sought {
    pub input: f64,
    pub result: f64,
    pub iterations: usize,
}

const MAX_ITERATIONS: usize = 200;

/// Change (`in_col`, `in_row`) until (`out_col`, `out_row`) equals `target`.
pub fn goal_seek(
    wb: &Workbook,
    sheet: &str,
    (out_col, out_row): (u32, u32),
    target: f64,
    (in_col, in_row): (u32, u32),
) -> Result<Sought, String> {
    if !wb.input(sheet, out_col, out_row).is_formula() {
        return Err("The cell to set must hold a formula".into());
    }
    let start = match wb.input(sheet, in_col, in_row) {
        CellInput::Empty => 0.0,
        CellInput::Number(n) => *n,
        CellInput::Formula(_) => return Err("The cell to change must hold a value, not a formula".into()),
        _ => return Err("The cell to change must hold a number".into()),
    };
    let mut trial = wb.clone();
    let iterations = std::cell::Cell::new(0usize);
    let mut f = |x: f64| -> Option<f64> {
        iterations.set(iterations.get() + 1);
        trial.set_cell(sheet, in_col, in_row, CellInput::Number(x)).ok()?;
        match trial.value(sheet, out_col, out_row) {
            Value::Number(y) if y.is_finite() => Some(y - target),
            Value::Empty => Some(-target),
            _ => None,
        }
    };
    let tol = 1e-9 * target.abs().max(1.0);
    let done = |x: f64, fx: f64, it: usize| Sought { input: clean(x), result: fx + target, iterations: it };

    // Secant steps from the current value.
    let mut x0 = start;
    let mut f0 = f(x0).ok_or("The formula gives an error at the starting value")?;
    if f0.abs() <= tol {
        return Ok(done(x0, f0, 1));
    }
    let mut x1 = if x0 == 0.0 { 1.0 } else { x0 * 1.01 };
    let mut f1 = f(x1);
    let mut bracket: Option<(f64, f64, f64, f64)> = None;
    for _ in 0..MAX_ITERATIONS / 2 {
        let Some(fx1) = f1 else { break };
        if fx1.abs() <= tol {
            return Ok(done(x1, fx1, iterations.get()));
        }
        if f0.signum() != fx1.signum() {
            bracket = Some((x0, f0, x1, fx1));
            break;
        }
        if fx1 == f0 {
            // Flat: step further out.
            let step = (x1 - x0) * 2.0;
            x0 = x1;
            f0 = fx1;
            x1 += step;
        } else {
            let next = x1 - fx1 * (x1 - x0) / (fx1 - f0);
            if !next.is_finite() {
                break;
            }
            // Keep steps from exploding.
            let limit = 10.0 * (x1 - x0).abs().max(1.0);
            let next = x1 + (next - x1).clamp(-limit, limit);
            x0 = x1;
            f0 = fx1;
            x1 = next;
        }
        f1 = f(x1);
    }

    // Widen around the start until the sign changes, then bisect.
    if bracket.is_none() {
        let f_start = f(start).ok_or("The formula gives an error at the starting value")?;
        let mut width = start.abs().max(1.0);
        'search: for _ in 0..60 {
            for x in [start - width, start + width] {
                if let Some(fx) = f(x)
                    && fx.signum() != f_start.signum()
                {
                    bracket = Some((start, f_start, x, fx));
                    break 'search;
                }
            }
            width *= 2.0;
        }
    }
    let (mut a, mut fa, mut b, mut fb) = bracket.ok_or("Goal Seek could not find a value that reaches the target")?;
    for _ in 0..MAX_ITERATIONS {
        // Regula falsi step, falling back to the midpoint.
        let mut m = b - fb * (b - a) / (fb - fa);
        if !m.is_finite() || m <= a.min(b) || m >= a.max(b) {
            m = (a + b) / 2.0;
        }
        let fm = f(m).ok_or("The formula gives an error on the way to the target")?;
        if fm.abs() <= tol || (b - a).abs() <= 1e-12 * m.abs().max(1.0) {
            return Ok(done(m, fm, iterations.get()));
        }
        if fm.signum() == fa.signum() {
            a = m;
            fa = fm;
            // Halve the stuck end's weight (Illinois method) so it converges fast.
            fb /= 2.0;
        } else {
            b = m;
            fb = fm;
            fa /= 2.0;
        }
    }
    let m = (a + b) / 2.0;
    let fm = f(m).unwrap_or(f64::NAN);
    if fm.abs() <= 1e-6 * target.abs().max(1.0) {
        return Ok(done(m, fm, iterations.get()));
    }
    Err("Goal Seek did not settle on an answer".into())
}

/// Round away floating-point noise (`2.9999999999999996` → `3`).
fn clean(x: f64) -> f64 {
    let r = (x * 1e9).round() / 1e9;
    if (r - x).abs() <= 1e-12 * x.abs().max(1.0) { r } else { x }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::testing::*;

    #[test]
    fn finds_inputs() {
        // A loan payment: what amount gives a payment of -500?
        let wb = sheet(&[&["0.05", "60", "10000", "=PMT(A1/12,B1,C1)"]]);
        let s = goal_seek(&wb, "Sheet1", (3, 0), -500.0, (2, 0)).unwrap();
        assert!((s.input - 26_495.35).abs() < 0.01, "{:?}", s);
        assert!((s.result + 500.0).abs() < 1e-6);
        // Non-linear: x^2 = 2 starting from 1.
        let wb = sheet(&[&["1", "=A1^2"]]);
        let s = goal_seek(&wb, "Sheet1", (1, 0), 2.0, (0, 0)).unwrap();
        assert!((s.input - 2f64.sqrt()).abs() < 1e-9);
        // Blank input, linear chain through another cell.
        let wb = sheet(&[&["", "=A1*3", "=B1+1"]]);
        assert_eq!(goal_seek(&wb, "Sheet1", (2, 0), 10.0, (0, 0)).unwrap().input, 3.0);
        // Impossible targets and bad cells.
        let wb = sheet(&[&["1", "=A1^2"]]);
        assert!(goal_seek(&wb, "Sheet1", (1, 0), -4.0, (0, 0)).is_err());
        assert!(goal_seek(&wb, "Sheet1", (0, 0), 1.0, (1, 0)).is_err());
        assert!(goal_seek(&wb, "Sheet1", (1, 0), 1.0, (1, 0)).is_err());
        // The original workbook is untouched.
        assert_eq!(wb.value("Sheet1", 0, 0), Value::Number(1.0));
    }
}
