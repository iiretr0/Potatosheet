use crate::formula::lexer::{CellCoordToken, Lexer};
use crate::formula::parser::{BinaryOperator, Expr, Parser, UnaryOperator};

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Number(f64),
    String(String),
    Boolean(bool),
    Empty,
    Error(String),
}

pub trait CellProvider {
    fn get_cell(&self, sheet: Option<&str>, col: u32, row: u32) -> Result<Value, String>;

    fn get_range(&self, start: &CellCoordToken, end: &CellCoordToken) -> Result<Vec<Value>, String> {
        let sheet_name = start.sheet_name.as_deref().or(end.sheet_name.as_deref());
        let min_col = start.col.min(end.col);
        let max_col = start.col.max(end.col);
        let min_row = start.row.min(end.row);
        let max_row = start.row.max(end.row);

        let mut values = Vec::new();
        for row in min_row..=max_row {
            for col in min_col..=max_col {
                values.push(self.get_cell(sheet_name, col, row)?);
            }
        }
        Ok(values)
    }
}

fn collect_values(args: &[Expr], provider: &dyn CellProvider) -> Result<Vec<Value>, String> {
    let mut values = Vec::new();
    for arg in args {
        match arg {
            Expr::Range(start, end) => {
                values.extend(provider.get_range(start, end)?);
            }
            _ => {
                values.push(eval_expr(arg, provider)?);
            }
        }
    }
    Ok(values)
}

pub fn eval_expr(expr: &Expr, provider: &dyn CellProvider) -> Result<Value, String> {
    match expr {
        Expr::Number(n) => Ok(Value::Number(*n)),
        Expr::String(s) => Ok(Value::String(s.clone())),
        Expr::Boolean(b) => Ok(Value::Boolean(*b)),
        Expr::CellRef(coord) => provider.get_cell(coord.sheet_name.as_deref(), coord.col, coord.row),
        Expr::Range(_, _) => Err("Range cannot be evaluated as a scalar value".into()),
        Expr::UnaryOp { op, expr } => {
            let value = eval_expr(expr, provider)?;
            match op {
                UnaryOperator::Plus => match value {
                    Value::Number(n) => Ok(Value::Number(n)),
                    Value::Empty => Ok(Value::Number(0.0)),
                    _ => Err("Cannot apply unary plus to non-numeric value".into()),
                },
                UnaryOperator::Minus => match value {
                    Value::Number(n) => Ok(Value::Number(-n)),
                    Value::Empty => Ok(Value::Number(0.0)),
                    _ => Err("Cannot apply unary minus to non-numeric value".into()),
                },
            }
        }
        Expr::BinaryOp { left, op, right } => {
            let left_val = eval_expr(left, provider)?;
            let right_val = eval_expr(right, provider)?;

            match op {
                BinaryOperator::Add => {
                    let left_num = to_number(&left_val)?;
                    let right_num = to_number(&right_val)?;
                    Ok(Value::Number(left_num + right_num))
                }
                BinaryOperator::Sub => {
                    let left_num = to_number(&left_val)?;
                    let right_num = to_number(&right_val)?;
                    Ok(Value::Number(left_num - right_num))
                }
                BinaryOperator::Mul => {
                    let left_num = to_number(&left_val)?;
                    let right_num = to_number(&right_val)?;
                    Ok(Value::Number(left_num * right_num))
                }
                BinaryOperator::Div => {
                    let left_num = to_number(&left_val)?;
                    let right_num = to_number(&right_val)?;
                    if right_num == 0.0 {
                        Err("Division by zero".into())
                    } else {
                        Ok(Value::Number(left_num / right_num))
                    }
                }
                BinaryOperator::Pow => {
                    let left_num = to_number(&left_val)?;
                    let right_num = to_number(&right_val)?;
                    Ok(Value::Number(left_num.powf(right_num)))
                }
                BinaryOperator::Concat => {
                    let left_str = to_string(&left_val)?;
                    let right_str = to_string(&right_val)?;
                    Ok(Value::String(format!("{}{}", left_str, right_str)))
                }
                BinaryOperator::Eq => Ok(Value::Boolean(values_equal(&left_val, &right_val)?)),
                BinaryOperator::Ne => Ok(Value::Boolean(!values_equal(&left_val, &right_val)?)),
                BinaryOperator::Lt => {
                    let left_num = to_number(&left_val)?;
                    let right_num = to_number(&right_val)?;
                    Ok(Value::Boolean(left_num < right_num))
                }
                BinaryOperator::Gt => {
                    let left_num = to_number(&left_val)?;
                    let right_num = to_number(&right_val)?;
                    Ok(Value::Boolean(left_num > right_num))
                }
                BinaryOperator::Le => {
                    let left_num = to_number(&left_val)?;
                    let right_num = to_number(&right_val)?;
                    Ok(Value::Boolean(left_num <= right_num))
                }
                BinaryOperator::Ge => {
                    let left_num = to_number(&left_val)?;
                    let right_num = to_number(&right_val)?;
                    Ok(Value::Boolean(left_num >= right_num))
                }
            }
        }
        Expr::FunctionCall { name, args } => match name.to_ascii_lowercase().as_str() {
            "sum" => {
                if args.is_empty() {
                    return Err("SUM requires at least one argument".into());
                }
                let values = collect_values(args, provider)?;
                let mut total = 0.0;
                for val in values {
                    match val {
                        Value::Number(n) => total += n,
                        Value::Empty => {}
                        Value::Error(e) => return Err(e),
                        _ => return Err("SUM requires numeric values".into()),
                    }
                }
                Ok(Value::Number(total))
            }
            "average" => {
                if args.is_empty() {
                    return Err("AVERAGE requires at least one argument".into());
                }
                let values = collect_values(args, provider)?;
                let mut total = 0.0;
                let mut count = 0usize;
                for val in values {
                    match val {
                        Value::Number(n) => {
                            total += n;
                            count += 1;
                        }
                        Value::Empty => {}
                        Value::Error(e) => return Err(e),
                        _ => return Err("AVERAGE requires numeric values".into()),
                    }
                }
                if count == 0 {
                    Err("AVERAGE has no numeric values".into())
                } else {
                    Ok(Value::Number(total / count as f64))
                }
            }
            "count" => {
                if args.is_empty() {
                    return Err("COUNT requires at least one argument".into());
                }
                let values = collect_values(args, provider)?;
                let mut count = 0usize;
                for val in values {
                    match val {
                        Value::Number(_) => count += 1,
                        Value::Empty => {}
                        Value::Error(e) => return Err(e),
                        _ => {}
                    }
                }
                Ok(Value::Number(count as f64))
            }
            "min" => {
                if args.is_empty() {
                    return Err("MIN requires at least one argument".into());
                }
                let values = collect_values(args, provider)?;
                let mut min_val: Option<f64> = None;
                for val in values {
                    match val {
                        Value::Number(n) => {
                            min_val = Some(min_val.map_or(n, |cur| cur.min(n)));
                        }
                        Value::Empty => {}
                        Value::Error(e) => return Err(e),
                        _ => return Err("MIN requires numeric values".into()),
                    }
                }
                min_val
                    .map(Value::Number)
                    .ok_or_else(|| "MIN has no numeric values".into())
            }
            "max" => {
                if args.is_empty() {
                    return Err("MAX requires at least one argument".into());
                }
                let values = collect_values(args, provider)?;
                let mut max_val: Option<f64> = None;
                for val in values {
                    match val {
                        Value::Number(n) => {
                            max_val = Some(max_val.map_or(n, |cur| cur.max(n)));
                        }
                        Value::Empty => {}
                        Value::Error(e) => return Err(e),
                        _ => return Err("MAX requires numeric values".into()),
                    }
                }
                max_val
                    .map(Value::Number)
                    .ok_or_else(|| "MAX has no numeric values".into())
            }
            "if" => {
                if args.len() != 3 {
                    return Err("IF requires exactly three arguments".into());
                }
                let cond = eval_expr(&args[0], provider)?;
                if to_boolean(&cond)? {
                    eval_expr(&args[1], provider)
                } else {
                    eval_expr(&args[2], provider)
                }
            }
            "round" => {
                if args.len() != 2 {
                    return Err("ROUND requires exactly two arguments".into());
                }
                let num = to_number(&eval_expr(&args[0], provider)?)?;
                let digits = to_number(&eval_expr(&args[1], provider)?)?.trunc() as i32;
                let factor = 10f64.powi(digits.clamp(-15, 15));
                Ok(Value::Number((num * factor).round() / factor))
            }
            "abs" => {
                if args.len() != 1 {
                    return Err("ABS requires exactly one argument".into());
                }
                let num = to_number(&eval_expr(&args[0], provider)?)?;
                Ok(Value::Number(num.abs()))
            }
            "and" => {
                if args.is_empty() {
                    return Err("AND requires at least one argument".into());
                }
                let values = collect_values(args, provider)?;
                for val in values {
                    if !to_boolean(&val)? {
                        return Ok(Value::Boolean(false));
                    }
                }
                Ok(Value::Boolean(true))
            }
            "or" => {
                if args.is_empty() {
                    return Err("OR requires at least one argument".into());
                }
                let values = collect_values(args, provider)?;
                for val in values {
                    if to_boolean(&val)? {
                        return Ok(Value::Boolean(true));
                    }
                }
                Ok(Value::Boolean(false))
            }
            "not" => {
                if args.len() != 1 {
                    return Err("NOT requires exactly one argument".into());
                }
                let val = eval_expr(&args[0], provider)?;
                Ok(Value::Boolean(!to_boolean(&val)?))
            }
            "len" => {
                if args.len() != 1 {
                    return Err("LEN requires exactly one argument".into());
                }
                let text = to_string(&eval_expr(&args[0], provider)?)?;
                Ok(Value::Number(text.chars().count() as f64))
            }
            "upper" => {
                if args.len() != 1 {
                    return Err("UPPER requires exactly one argument".into());
                }
                let text = to_string(&eval_expr(&args[0], provider)?)?;
                Ok(Value::String(text.to_uppercase()))
            }
            "lower" => {
                if args.len() != 1 {
                    return Err("LOWER requires exactly one argument".into());
                }
                let text = to_string(&eval_expr(&args[0], provider)?)?;
                Ok(Value::String(text.to_lowercase()))
            }
            "concatenate" => {
                if args.is_empty() {
                    return Err("CONCATENATE requires at least one argument".into());
                }
                let values = collect_values(args, provider)?;
                let mut out = String::new();
                for val in values {
                    out.push_str(&to_string(&val)?);
                }
                Ok(Value::String(out))
            }
            _ => Err(format!("Unknown function: {}", name)),
        },
    }
}

fn to_number(value: &Value) -> Result<f64, String> {
    match value {
        Value::Number(n) => Ok(*n),
        Value::String(s) => s
            .parse::<f64>()
            .map_err(|_| format!("Cannot convert '{}' to number", s)),
        Value::Boolean(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Value::Empty => Ok(0.0),
        Value::Error(e) => Err(e.clone()),
    }
}

fn to_string(value: &Value) -> Result<String, String> {
    match value {
        Value::Number(n) => Ok(n.to_string()),
        Value::String(s) => Ok(s.clone()),
        Value::Boolean(b) => Ok(if *b { "TRUE" } else { "FALSE" }.to_string()),
        Value::Empty => Ok("".to_string()),
        Value::Error(e) => Err(e.clone()),
    }
}

fn to_boolean(value: &Value) -> Result<bool, String> {
    match value {
        Value::Boolean(b) => Ok(*b),
        Value::Number(n) => Ok(*n != 0.0),
        Value::String(s) => Ok(!s.is_empty()),
        Value::Empty => Ok(false),
        Value::Error(e) => Err(e.clone()),
    }
}

fn values_equal(a: &Value, b: &Value) -> Result<bool, String> {
    match (a, b) {
        (Value::Number(n1), Value::Number(n2)) => Ok(*n1 == *n2),
        (Value::String(s1), Value::String(s2)) => Ok(s1 == s2),
        (Value::Boolean(b1), Value::Boolean(b2)) => Ok(*b1 == *b2),
        (Value::Empty, Value::Empty) => Ok(true),
        (Value::Number(n), Value::String(s)) | (Value::String(s), Value::Number(n)) => s
            .parse::<f64>()
            .map(|parsed| parsed == *n)
            .map_err(|_| "Cannot convert string to number".into()),
        _ => Ok(false),
    }
}

pub fn eval_formula(input: &str, provider: &dyn CellProvider) -> Result<Value, String> {
    let lexer = Lexer::new(input);
    let mut parser = Parser::new(lexer)?;
    let expr = parser.parse()?;
    eval_expr(&expr, provider)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockCellProvider;

    impl CellProvider for MockCellProvider {
        fn get_cell(&self, _sheet: Option<&str>, col: u32, row: u32) -> Result<Value, String> {
            match (col, row) {
                (0, 0) => Ok(Value::Number(10.0)),
                (1, 0) => Ok(Value::Number(20.0)),
                (0, 1) => Ok(Value::Number(30.0)),
                (1, 1) => Ok(Value::Number(40.0)),
                _ => Ok(Value::Empty),
            }
        }
    }

    #[test]
    fn test_arithmetic() {
        let provider = MockCellProvider;
        assert_eq!(eval_formula("1 + 2", &provider).unwrap(), Value::Number(3.0));
        assert_eq!(eval_formula("10 - 5", &provider).unwrap(), Value::Number(5.0));
        assert_eq!(eval_formula("3 * 4", &provider).unwrap(), Value::Number(12.0));
        assert_eq!(eval_formula("10 / 2", &provider).unwrap(), Value::Number(5.0));
        assert_eq!(eval_formula("2 ^ 3", &provider).unwrap(), Value::Number(8.0));
    }

    #[test]
    fn test_string_concat() {
        let provider = MockCellProvider;
        assert_eq!(
            eval_formula("\"Hello\" & \"World\"", &provider).unwrap(),
            Value::String("HelloWorld".to_string())
        );
    }

    #[test]
    fn test_comparisons() {
        let provider = MockCellProvider;
        assert_eq!(eval_formula("1 = 1", &provider).unwrap(), Value::Boolean(true));
        assert_eq!(eval_formula("1 < 2", &provider).unwrap(), Value::Boolean(true));
        assert_eq!(eval_formula("2 > 1", &provider).unwrap(), Value::Boolean(true));
        assert_eq!(eval_formula("1 <= 1", &provider).unwrap(), Value::Boolean(true));
        assert_eq!(eval_formula("1 >= 1", &provider).unwrap(), Value::Boolean(true));
        assert_eq!(eval_formula("1 <> 2", &provider).unwrap(), Value::Boolean(true));
    }

    #[test]
    fn test_if_function() {
        let provider = MockCellProvider;
        assert_eq!(eval_formula("IF(1 < 2, 10, 20)", &provider).unwrap(), Value::Number(10.0));
        assert_eq!(eval_formula("IF(1 > 2, 10, 20)", &provider).unwrap(), Value::Number(20.0));
    }

    #[test]
    fn test_sum_function() {
        let provider = MockCellProvider;
        assert_eq!(eval_formula("SUM(10, 20)", &provider).unwrap(), Value::Number(30.0));
        assert_eq!(eval_formula("SUM(A1:B2)", &provider).unwrap(), Value::Number(100.0));
    }

    #[test]
    fn test_average_function() {
        let provider = MockCellProvider;
        assert_eq!(eval_formula("AVERAGE(10, 20)", &provider).unwrap(), Value::Number(15.0));
    }

    #[test]
    fn test_min_function() {
        let provider = MockCellProvider;
        assert_eq!(eval_formula("MIN(10, 20)", &provider).unwrap(), Value::Number(10.0));
    }

    #[test]
    fn test_max_function() {
        let provider = MockCellProvider;
        assert_eq!(eval_formula("MAX(10, 20)", &provider).unwrap(), Value::Number(20.0));
    }

    #[test]
    fn test_round_and_abs() {
        let provider = MockCellProvider;
        assert_eq!(eval_formula("ROUND(3.14159, 2)", &provider).unwrap(), Value::Number(3.14));
        assert_eq!(eval_formula("ABS(-42.5)", &provider).unwrap(), Value::Number(42.5));
    }

    #[test]
    fn test_logic_functions() {
        let provider = MockCellProvider;
        assert_eq!(eval_formula("AND(1 < 2, A1:B2)", &provider).unwrap(), Value::Boolean(true));
        assert_eq!(eval_formula("AND(1 < 2, 0)", &provider).unwrap(), Value::Boolean(false));
        assert_eq!(eval_formula("OR(0, 2 > 1)", &provider).unwrap(), Value::Boolean(true));
        assert_eq!(eval_formula("OR(0, \"\")", &provider).unwrap(), Value::Boolean(false));
        assert_eq!(eval_formula("NOT(1 > 2)", &provider).unwrap(), Value::Boolean(true));
    }

    #[test]
    fn test_text_functions() {
        let provider = MockCellProvider;
        assert_eq!(eval_formula("LEN(\"potatosheet\")", &provider).unwrap(), Value::Number(11.0));
        assert_eq!(
            eval_formula("UPPER(\"potato\")", &provider).unwrap(),
            Value::String("POTATO".to_string())
        );
        assert_eq!(
            eval_formula("LOWER(\"SHEET\")", &provider).unwrap(),
            Value::String("sheet".to_string())
        );
        assert_eq!(
            eval_formula("CONCATENATE(\"A1=\", A1)", &provider).unwrap(),
            Value::String("A1=10".to_string())
        );
    }

    #[test]
    fn test_division_by_zero() {
        let provider = MockCellProvider;
        assert_eq!(eval_formula("10 / 0", &provider).unwrap_err(), "Division by zero");
    }

    #[test]
    fn test_unknown_function() {
        let provider = MockCellProvider;
        assert_eq!(eval_formula("UNKNOWN(10)", &provider).unwrap_err(), "Unknown function: UNKNOWN");
    }
}