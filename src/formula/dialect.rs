//! Formula text as other programs store it in files.
//!
//! * **Excel files** (xlsx) store functions newer than Excel 2007 with a
//!   prefix: `CONCAT(…)` is written `_xlfn.CONCAT(…)`, or Excel shows `#NAME?`.
//! * **OpenDocument** (ods) uses OpenFormula: `of:=SUM([.A1:.B3];[Data.C1])`,
//!   with references in brackets, `.` between sheet and cell, and `;`
//!   between arguments.

use crate::formula::ast::{CellRef, Expr, RangeRef, UnaryOp};
use crate::model::address::{col_label, MAX_ROW};

/// Functions added after Excel 2007, which files must write with `_xlfn.`.
/// (Dynamic-array functions also carry `_xlws.`.)
const FUTURE_FUNCTIONS: &[&str] = &[
    "ACOT", "ACOTH", "AGGREGATE", "ARABIC", "ARRAYTOTEXT", "BETA.DIST", "BETA.INV", "BINOM.DIST",
    "BINOM.DIST.RANGE", "BINOM.INV", "CHISQ.DIST", "CHISQ.DIST.RT", "CHISQ.INV", "CHISQ.INV.RT",
    "CHISQ.TEST", "COMBINA", "CONFIDENCE.NORM", "CONFIDENCE.T", "COVARIANCE.P", "COVARIANCE.S",
    "ERF.PRECISE", "ERFC.PRECISE", "EXPON.DIST", "F.DIST", "F.DIST.RT", "F.INV", "F.INV.RT", "F.TEST",
    "FORECAST.LINEAR", "GAMMA.DIST", "GAMMA.INV", "GAMMALN.PRECISE", "GAUSS", "HYPGEOM.DIST",
    "IMCOSH", "IMCOT", "IMCSC", "IMCSCH", "IMSEC", "IMSECH", "IMSINH", "IMTAN", "ISOMITTED",
    "LOGNORM.DIST", "LOGNORM.INV", "NEGBINOM.DIST", "NETWORKDAYS.INTL", "PDURATION", "PERCENTRANK.EXC",
    "PERCENTRANK.INC", "PERMUTATIONA", "PHI", "POISSON.DIST", "RRI", "SKEW.P", "T.DIST", "T.DIST.2T",
    "T.DIST.RT", "T.INV", "T.INV.2T", "T.TEST", "VALUETOTEXT", "WEIBULL.DIST", "WORKDAY.INTL", "Z.TEST", "BASE", "BITAND", "BITLSHIFT", "BITOR", "BITRSHIFT", "BITXOR", "BYCOL",
    "BYROW", "CEILING.MATH", "CEILING.PRECISE", "CHOOSECOLS", "CHOOSEROWS", "CONCAT", "COT", "COTH",
    "CSC", "CSCH", "DAYS", "DECIMAL", "DROP", "EXPAND", "FLOOR.MATH", "FLOOR.PRECISE", "FORMULATEXT",
    "GAMMA", "HSTACK", "IFNA", "IFS", "IMAGE", "ISFORMULA", "ISOWEEKNUM", "LAMBDA", "LET", "MAKEARRAY",
    "MAP", "MAXIFS", "MINIFS", "MODE.MULT", "MODE.SNGL", "NORM.DIST", "NORM.INV", "NORM.S.DIST",
    "NORM.S.INV", "NUMBERVALUE", "PERCENTILE.EXC", "PERCENTILE.INC", "QUARTILE.EXC", "QUARTILE.INC",
    "RANDARRAY", "RANK.AVG", "RANK.EQ", "REDUCE", "REGEXEXTRACT", "REGEXREPLACE", "REGEXTEST", "SCAN",
    "SEC", "SECH", "SEQUENCE", "SHEET", "SHEETS", "SORTBY", "STDEV.P", "STDEV.S", "SWITCH", "TAKE",
    "TEXTAFTER", "TEXTBEFORE", "TEXTJOIN", "TEXTSPLIT", "TOCOL", "TOROW", "UNICHAR", "UNICODE", "UNIQUE",
    "VAR.P", "VAR.S", "VSTACK", "WRAPCOLS", "WRAPROWS", "XLOOKUP", "XMATCH", "XOR",
];

/// Worksheet functions that need `_xlfn._xlws.`.
const WORKSHEET_FUNCTIONS: &[&str] = &["FILTER", "SORT"];

/// The name a function is stored under in an xlsx file.
pub fn excel_file_function(name: &str) -> String {
    if WORKSHEET_FUNCTIONS.contains(&name) {
        format!("_xlfn._xlws.{}", name)
    } else if FUTURE_FUNCTIONS.contains(&name) {
        format!("_xlfn.{}", name)
    } else {
        name.to_string()
    }
}

/// Functions OpenFormula writes with an application prefix.
const OPENFORMULA_MICROSOFT: &[&str] = &["CONCAT", "IFS", "MAXIFS", "MINIFS", "SWITCH", "TEXTJOIN", "XLOOKUP", "XMATCH", "IFNA", "XOR"];

// ------------------------------------------------------------ ods → excel

/// Formula text from an Excel file as typed: without the `_xlfn.` and
/// `_xlws.` markers Excel adds to newer functions (string contents untouched).
pub fn excel_from_file(src: &str) -> String {
    let src = src.trim().trim_start_matches('=');
    // Most formulas have no prefixes at all.
    if !src.contains("_xl") {
        return src.to_string();
    }
    let mut out = src.to_string();
    for marker in ["_xlfn.", "_xlws.", "_xlpm."] {
        out = replace_outside_strings(&out, marker, "");
    }
    out
}

/// Translate an OpenFormula cell formula (`of:=SUM([.A1:.A3])`) into
/// Excel syntax without the `=` (`SUM(A1:A3)`).
pub fn openformula_to_excel(src: &str) -> String {
    let body = src.trim();
    let body = ["of:=", "oooc:=", "msoxl:=", "="]
        .iter()
        .find_map(|p| body.strip_prefix(p))
        .unwrap_or(body);
    let mut out = String::with_capacity(body.len());
    let mut braces = 0i32;
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                // Strings are copied untouched ("" is an escaped quote).
                out.push('"');
                while let Some(s) = chars.next() {
                    out.push(s);
                    if s == '"' {
                        if chars.peek() == Some(&'"') {
                            out.push(chars.next().unwrap_or('"'));
                        } else {
                            break;
                        }
                    }
                }
            }
            '[' => {
                let mut inner = String::new();
                let mut in_quote = false;
                for r in chars.by_ref() {
                    match r {
                        '\'' => {
                            in_quote = !in_quote;
                            inner.push(r);
                        }
                        ']' if !in_quote => break,
                        _ => inner.push(r),
                    }
                }
                out.push_str(&ods_reference_to_excel(&inner).unwrap_or_else(|| "#REF!".to_string()));
            }
            '{' => {
                braces += 1;
                out.push(c);
            }
            '}' => {
                braces -= 1;
                out.push(c);
            }
            // In array constants OpenFormula separates rows with `|`.
            '|' if braces > 0 => out.push(';'),
            ';' => out.push(','),
            _ => out.push(c),
        }
    }
    // OpenFormula spells logical constants as functions, and some names
    // carry an application prefix.
    for (from, to) in [("TRUE()", "TRUE"), ("FALSE()", "FALSE"), ("COM.MICROSOFT.", ""), ("ORG.OPENOFFICE.", "")] {
        out = replace_outside_strings(&out, from, to);
    }
    out
}

/// Replace text in a formula, leaving string literals untouched.
fn replace_outside_strings(src: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut code = String::new();
    let mut in_string = false;
    for c in src.chars() {
        if in_string {
            out.push(c);
            if c == '"' {
                in_string = false;
            }
        } else if c == '"' {
            out.push_str(&code.replace(from, to));
            code.clear();
            out.push(c);
            in_string = true;
        } else {
            code.push(c);
        }
    }
    out.push_str(&code.replace(from, to));
    out
}

/// Split `'My Sheet'.$A$1` into (sheet, cell). The sheet part may start
/// with `$` (absolute sheet), which Excel has no use for.
fn split_sheet(part: &str) -> (Option<String>, &str) {
    let part = part.trim();
    if let Some(rest) = part.strip_prefix('.') {
        return (None, rest);
    }
    let unquoted = part.strip_prefix('$').unwrap_or(part);
    if let Some(stripped) = unquoted.strip_prefix('\'') {
        // Quoted sheet: '' is an escaped quote.
        let mut name = String::new();
        let mut chars = stripped.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if c == '\'' {
                if matches!(chars.peek(), Some((_, '\''))) {
                    chars.next();
                    name.push('\'');
                    continue;
                }
                let rest = &stripped[i + 1..];
                return (Some(name), rest.strip_prefix('.').unwrap_or(rest));
            }
            name.push(c);
        }
        return (Some(name), "");
    }
    match unquoted.rfind('.') {
        Some(dot) => (Some(unquoted[..dot].to_string()), &unquoted[dot + 1..]),
        None => (None, unquoted),
    }
}

fn excel_sheet_prefix(sheet: &str) -> String {
    let plain = sheet.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && sheet.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.');
    if plain { format!("{}!", sheet) } else { format!("'{}'!", sheet.replace('\'', "''")) }
}

/// `.A1`, `Sheet2.A1:.B2`, `$'My Sheet'.$A$1:$'My Sheet'.$B$2`, `.A:.A`
/// → `A1`, `Sheet2!A1:B2`, `'My Sheet'!$A$1:$B$2`, `A:A`.
pub fn ods_reference_to_excel(reference: &str) -> Option<String> {
    let mut parts = reference.splitn(2, ':');
    let (sheet, first) = split_sheet(parts.next()?);
    let mut out = sheet.as_deref().map(excel_sheet_prefix).unwrap_or_default();
    if first.is_empty() {
        return None;
    }
    out.push_str(first);
    if let Some(second) = parts.next() {
        let (_, cell) = split_sheet(second);
        if cell.is_empty() {
            return None;
        }
        out.push(':');
        out.push_str(cell);
    }
    Some(out)
}

/// A named-range address from an ods file (`$Sheet1.$A$1:.$A$5`), as an
/// Excel refers-to formula (`Sheet1!$A$1:$A$5`). Expressions (`of:=…`)
/// are translated as formulas.
pub fn ods_name_to_excel(text: &str) -> String {
    let t = text.trim();
    if t.starts_with("of:") || t.starts_with("oooc:") || t.starts_with('=') {
        return openformula_to_excel(t);
    }
    ods_reference_to_excel(t).unwrap_or_else(|| t.to_string())
}

// ------------------------------------------------------------ excel → ods

fn ods_sheet(sheet: &str) -> String {
    let plain = sheet.chars().all(|c| c.is_alphanumeric() || c == '_');
    if plain { sheet.to_string() } else { format!("'{}'", sheet.replace('\'', "''")) }
}

fn ods_cell(r: &CellRef) -> String {
    format!(
        "{}{}{}{}",
        if r.abs_col { "$" } else { "" },
        col_label(r.col),
        if r.abs_row { "$" } else { "" },
        r.row + 1
    )
}

fn ods_range(r: &RangeRef) -> String {
    let sheet = r.sheet.as_deref().map(ods_sheet).unwrap_or_default();
    let (start, end) = if r.whole_columns {
        let b = r.bounds();
        (
            CellRef { row: 0, abs_row: true, ..r.start.clone() },
            CellRef { row: b.r1.min(MAX_ROW), abs_row: true, ..r.end.clone() },
        )
    } else {
        (r.start.clone(), r.end.clone())
    };
    format!("[{}.{}:.{}]", sheet, ods_cell(&start), ods_cell(&end))
}

/// An absolute address for `table:cell-range-address`: `$Sheet1.$A$1:.$B$2`.
pub fn ods_range_address(sheet: &str, c0: u32, r0: u32, c1: u32, r1: u32) -> String {
    let cell = |c: u32, r: u32| format!("${}${}", col_label(c), r + 1);
    if (c0, r0) == (c1, r1) {
        format!("${}.{}", ods_sheet(sheet), cell(c0, r0))
    } else {
        format!("${}.{}:.{}", ods_sheet(sheet), cell(c0, r0), cell(c1, r1))
    }
}

/// Print an expression as OpenFormula (without the `of:=` prefix).
/// Structured references must be resolved before calling this.
pub fn excel_to_openformula(expr: &Expr) -> String {
    let mut out = String::new();
    write_of(expr, &mut out);
    out
}

fn write_of(expr: &Expr, out: &mut String) {
    match expr {
        Expr::Number(_) | Expr::Text(_) | Expr::Error(_) | Expr::Missing | Expr::Name(_) => out.push_str(&expr.to_string()),
        Expr::Bool(true) => out.push_str("TRUE()"),
        Expr::Bool(false) => out.push_str("FALSE()"),
        Expr::Ref(r) => {
            let sheet = r.sheet.as_deref().map(ods_sheet).unwrap_or_default();
            out.push_str(&format!("[{}.{}]", sheet, ods_cell(r)));
        }
        Expr::Range(r) => out.push_str(&ods_range(r)),
        Expr::Structured(_) => out.push_str("#REF!"),
        Expr::Paren(e) => {
            out.push('(');
            write_of(e, out);
            out.push(')');
        }
        Expr::Unary(UnaryOp::Implicit, e) => write_of(e, out),
        Expr::Unary(op, e) => {
            out.push(if *op == UnaryOp::Neg { '-' } else { '+' });
            write_of(e, out);
        }
        // Spill references are resolved to ranges before writing; one that
        // is not (no spill yet) has nothing to point at.
        Expr::Spill(_) => out.push_str("#REF!"),
        Expr::Array(rows) => {
            out.push('{');
            for (i, row) in rows.iter().enumerate() {
                if i > 0 {
                    out.push('|');
                }
                for (j, e) in row.iter().enumerate() {
                    if j > 0 {
                        out.push(';');
                    }
                    write_of(e, out);
                }
            }
            out.push('}');
        }
        Expr::Invoke(callee, args) => {
            write_of(callee, out);
            write_args_of(args, out);
        }
        Expr::Percent(e) => {
            write_of(e, out);
            out.push('%');
        }
        Expr::Binary(op, a, b) => {
            write_of(a, out);
            out.push_str(op.symbol());
            write_of(b, out);
        }
        Expr::Call(name, args) => {
            if OPENFORMULA_MICROSOFT.contains(&name.as_str()) {
                out.push_str("COM.MICROSOFT.");
            }
            out.push_str(name);
            write_args_of(args, out);
        }
    }
}

fn write_args_of(args: &[Expr], out: &mut String) {
    out.push('(');
    for (i, a) in args.iter().enumerate() {
        if i > 0 {
            out.push(';');
        }
        write_of(a, out);
    }
    out.push(')');
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formula::parser::parse_formula;

    #[test]
    fn xlfn_prefixes() {
        assert_eq!(excel_file_function("SUM"), "SUM");
        assert_eq!(excel_file_function("CONCAT"), "_xlfn.CONCAT");
        assert_eq!(excel_file_function("FILTER"), "_xlfn._xlws.FILTER");
        assert_eq!(excel_from_file("=_xlfn._xlws.FILTER(A1:A3,B1:B3)&\"_xlfn.\""), "FILTER(A1:A3,B1:B3)&\"_xlfn.\"");
    }

    #[test]
    fn ods_to_excel() {
        assert_eq!(openformula_to_excel("of:=SUM([.A1:.A3])"), "SUM(A1:A3)");
        assert_eq!(openformula_to_excel("of:=[Data.A2]*2"), "Data!A2*2");
        assert_eq!(openformula_to_excel("of:=[$'My Sheet'.$B$1]+1"), "'My Sheet'!$B$1+1");
        assert_eq!(openformula_to_excel("of:=IF([.A1]>0;\"a;b\";\"[x]\")"), "IF(A1>0,\"a;b\",\"[x]\")");
        assert_eq!(openformula_to_excel("of:=COM.MICROSOFT.CONCAT([.A1];\"-\")"), "CONCAT(A1,\"-\")");
        assert_eq!(openformula_to_excel("of:=IF(TRUE();1;0)"), "IF(TRUE,1,0)");
        assert_eq!(openformula_to_excel("of:=\"TRUE()\"&[.A1]"), "\"TRUE()\"&A1");
        assert_eq!(openformula_to_excel("of:=SUM([.A:.A])"), "SUM(A:A)");
        assert_eq!(openformula_to_excel("of:=[Q1.A1:Q1.B2]"), "Q1!A1:B2");
        assert_eq!(openformula_to_excel("of:=\"say \"\"hi\"\"\""), "\"say \"\"hi\"\"\"");
        assert_eq!(ods_name_to_excel("$Sheet1.$A$1:.$A$5"), "Sheet1!$A$1:$A$5");
        assert_eq!(ods_name_to_excel("$'It''s'.$A$1"), "'It''s'!$A$1");
    }

    #[test]
    fn excel_to_ods_round_trip() {
        for src in ["SUM(A1:B3)*2", "IF(Data!A2>0,\"yes\",TRUE)", "'My Sheet'!$A$1&CONCAT(A1,\"x\")", "-A1%+(B2^2)"] {
            let of = excel_to_openformula(&parse_formula(src).unwrap());
            let back = openformula_to_excel(&format!("of:={}", of));
            assert_eq!(parse_formula(&back).unwrap(), parse_formula(src).unwrap(), "{} → {} → {}", src, of, back);
        }
        assert_eq!(excel_to_openformula(&parse_formula("SUM(A:A)").unwrap()), "SUM([.A$1:.A$1048576])");
        assert_eq!(ods_range_address("My Sheet", 0, 0, 1, 4), "$'My Sheet'.$A$1:.$B$5");
    }
}
