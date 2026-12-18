//! AutoFilter, hidden rows, data validation and conditional formatting in
//! xlsx files (and, through `xlsx_review`, notes and protection). The spreadsheet library used for reading does not expose
//! these parts, so they are read here straight from the archive.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::Path;

use crate::formula::ast::Bounds;
use crate::formula::dialect::excel_from_file;
use crate::formula::parser::parse_formula;
use crate::io::xlsx::file_formula;
use crate::io::xml::{self, get, Event, Reader};
use crate::io::zip::ZipReader;
use crate::model::address::{cell_name, parse_a1};
use crate::model::rules::{
    AutoFilter, CellStyle, CfRule, Compare, CondFormat, Criterion, ErrorStyle, FilterOp, Rgb, ScalePoint, ScaleStop,
    SheetRules, TextTest, Validation, ValidationKind,
};
use crate::model::protection::{SheetProtection, WorkbookProtection};
use crate::model::rules::Note;
use crate::model::Workbook;
use super::xlsx_layout::{place_pictures, read_color, read_drawing, read_styles, read_theme, SheetRead};
use crate::model::layout::{CellFormat, Picture, SheetLayout};
use super::xlsx_chart;
use super::xlsx_keep::{self, collect_set, raw_rels, ContentTypes};
use crate::model::kept::{KeptObjects, KeptPackage};
use super::xlsx_review::{read_cell_xfs, read_comments, read_sheet_protection, read_workbook_protection, CellLocks};

// =================================================================== writing

/// Differential formats (`<dxfs>` in styles.xml) used by conditional formats.
#[derive(Default)]
pub(crate) struct Dxfs {
    list: Vec<CellStyle>,
}

impl Dxfs {
    fn id(&mut self, style: &CellStyle) -> usize {
        match self.list.iter().position(|s| s == style) {
            Some(i) => i,
            None => {
                self.list.push(*style);
                self.list.len() - 1
            }
        }
    }

    /// The `<dxfs>` element, or nothing when no format needs one.
    pub(crate) fn xml(&self) -> String {
        if self.list.is_empty() {
            return String::new();
        }
        let mut out = format!("<dxfs count=\"{}\">", self.list.len());
        for s in &self.list {
            out.push_str("<dxf>");
            if s.bold || s.italic || s.strike || s.underline || s.text.is_some() {
                out.push_str("<font>");
                if s.bold {
                    out.push_str("<b/>");
                }
                if s.italic {
                    out.push_str("<i/>");
                }
                if s.strike {
                    out.push_str("<strike/>");
                }
                if s.underline {
                    out.push_str("<u/>");
                }
                if let Some(c) = s.text {
                    let _ = write!(out, "<color rgb=\"{}\"/>", argb(c));
                }
                out.push_str("</font>");
            }
            if let Some(c) = s.fill {
                let _ = write!(out, "<fill><patternFill><bgColor rgb=\"{}\"/></patternFill></fill>", argb(c));
            }
            out.push_str("</dxf>");
        }
        out.push_str("</dxfs>");
        out
    }
}

fn argb([r, g, b]: Rgb) -> String {
    format!("FF{:02X}{:02X}{:02X}", r, g, b)
}

fn range_ref(b: &Bounds) -> String {
    if b.area() == 1 {
        cell_name(b.c0, b.r0)
    } else {
        format!("{}:{}", cell_name(b.c0, b.r0), cell_name(b.c1, b.r1))
    }
}

pub(super) fn sqref(ranges: &[Bounds]) -> String {
    ranges.iter().map(range_ref).collect::<Vec<_>>().join(" ")
}

/// A rule formula as Excel stores it (`_xlfn.` prefixes and so on).
fn rule_formula(wb: &Workbook, sheet: &str, (col, row): (u32, u32), text: &str) -> String {
    match parse_formula(text.trim().trim_start_matches('=')) {
        Ok(expr) => file_formula(wb, sheet, col, row, &expr),
        Err(_) => text.to_string(),
    }
}

/// `<autoFilter>`, written after `<sheetData>`.
pub(crate) fn auto_filter_xml(rules: &SheetRules) -> String {
    let Some(f) = &rules.filter else { return String::new() };
    let mut out = format!("<autoFilter ref=\"{}\">", range_ref(&f.bounds));
    for (&col, crit) in &f.criteria {
        let _ = write!(out, "<filterColumn colId=\"{}\">", col - f.bounds.c0);
        match crit {
            Criterion::Values { shown, blanks } => {
                out.push_str(if *blanks { "<filters blank=\"1\">" } else { "<filters>" });
                for v in shown {
                    let _ = write!(out, "<filter val=\"{}\"/>", xml::attr(v));
                }
                out.push_str("</filters>");
            }
            Criterion::Custom { first, second } => {
                let and = matches!(second, Some((true, _, _)));
                out.push_str(if and { "<customFilters and=\"1\">" } else { "<customFilters>" });
                for (op, value) in std::iter::once((first.0, &first.1)).chain(second.iter().map(|(_, op, v)| (*op, v))) {
                    let (name, val) = custom_filter(op, value);
                    match name {
                        Some(n) => {
                            let _ = write!(out, "<customFilter operator=\"{}\" val=\"{}\"/>", n, xml::attr(&val));
                        }
                        None => {
                            let _ = write!(out, "<customFilter val=\"{}\"/>", xml::attr(&val));
                        }
                    }
                }
                out.push_str("</customFilters>");
            }
            Criterion::Top { count, percent, bottom } => {
                let _ = write!(
                    out,
                    "<top10{}{} val=\"{}\"/>",
                    if *bottom { " top=\"0\"" } else { "" },
                    if *percent { " percent=\"1\"" } else { "" },
                    count
                );
            }
            Criterion::Average { above } => {
                let _ = write!(out, "<dynamicFilter type=\"{}\"/>", if *above { "aboveAverage" } else { "belowAverage" });
            }
        }
        out.push_str("</filterColumn>");
    }
    out.push_str("</autoFilter>");
    out
}

/// Text conditions become wildcard patterns, as Excel stores them.
fn custom_filter(op: FilterOp, value: &str) -> (Option<&'static str>, String) {
    match op {
        FilterOp::Equal => (None, value.to_string()),
        FilterOp::NotEqual => (Some("notEqual"), value.to_string()),
        FilterOp::Greater => (Some("greaterThan"), value.to_string()),
        FilterOp::GreaterOrEqual => (Some("greaterThanOrEqual"), value.to_string()),
        FilterOp::Less => (Some("lessThan"), value.to_string()),
        FilterOp::LessOrEqual => (Some("lessThanOrEqual"), value.to_string()),
        FilterOp::BeginsWith => (None, format!("{}*", value)),
        FilterOp::EndsWith => (None, format!("*{}", value)),
        FilterOp::Contains => (None, format!("*{}*", value)),
        FilterOp::NotContains => (Some("notEqual"), format!("*{}*", value)),
    }
}

/// The `<definedName>` Excel keeps for a sheet's filter range.
pub(crate) fn filter_database_name(sheet: &str, sheet_index: usize, rules: &SheetRules) -> Option<String> {
    let f = rules.filter.as_ref()?;
    let quoted = format!("'{}'", sheet.replace('\'', "''"));
    let abs = |c: u32, r: u32| {
        let name = cell_name(c, r);
        let split = name.find(|ch: char| ch.is_ascii_digit()).unwrap_or(name.len());
        format!("${}${}", &name[..split], &name[split..])
    };
    Some(format!(
        "<definedName name=\"_xlnm._FilterDatabase\" localSheetId=\"{}\" hidden=\"1\">{}!{}:{}</definedName>",
        sheet_index,
        xml::text(&quoted, true),
        abs(f.bounds.c0, f.bounds.r0),
        abs(f.bounds.c1, f.bounds.r1)
    ))
}

fn cfvo(p: &ScalePoint) -> String {
    match p {
        ScalePoint::Min => "<cfvo type=\"min\"/>".into(),
        ScalePoint::Max => "<cfvo type=\"max\"/>".into(),
        ScalePoint::Number(n) => format!("<cfvo type=\"num\" val=\"{}\"/>", n),
        ScalePoint::Percent(n) => format!("<cfvo type=\"percent\" val=\"{}\"/>", n),
        ScalePoint::Percentile(n) => format!("<cfvo type=\"percentile\" val=\"{}\"/>", n),
    }
}

/// `<conditionalFormatting>` elements, written after the filter.
pub(crate) fn cond_format_xml(wb: &Workbook, sheet: &str, rules: &SheetRules, dxfs: &mut Dxfs) -> String {
    let mut out = String::new();
    for (i, f) in rules.formats.iter().enumerate() {
        let anchor = f.anchor();
        let a1 = cell_name(anchor.0, anchor.1);
        let formula = |text: &str| format!("<formula>{}</formula>", xml::text(&rule_formula(wb, sheet, anchor, text), true));
        let quoted = |t: &str| format!("\"{}\"", t.replace('"', "\"\""));
        let mut attrs = String::new();
        let mut body = String::new();
        let kind = match &f.rule {
            CfRule::CellValue { compare, formula1, formula2 } => {
                let _ = write!(attrs, " operator=\"{}\"", compare.file_name());
                body.push_str(&formula(formula1));
                if compare.needs_two() {
                    body.push_str(&formula(formula2));
                }
                "cellIs"
            }
            CfRule::Text { test, text } => {
                let q = quoted(text);
                let (kind, op, test) = match test {
                    TextTest::Contains => ("containsText", "containsText", format!("NOT(ISERROR(SEARCH({},{})))", q, a1)),
                    TextTest::NotContains => ("notContainsText", "notContains", format!("ISERROR(SEARCH({},{}))", q, a1)),
                    TextTest::BeginsWith => ("beginsWith", "beginsWith", format!("LEFT({},LEN({}))={}", a1, q, q)),
                    TextTest::EndsWith => ("endsWith", "endsWith", format!("RIGHT({},LEN({}))={}", a1, q, q)),
                };
                let _ = write!(attrs, " operator=\"{}\" text=\"{}\"", op, xml::attr(text));
                body.push_str(&formula(&test));
                kind
            }
            CfRule::Blanks(blank) => {
                body.push_str(&formula(&format!("LEN(TRIM({})){}0", a1, if *blank { "=" } else { ">" })));
                if *blank { "containsBlanks" } else { "notContainsBlanks" }
            }
            CfRule::Errors(errors) => {
                body.push_str(&formula(&if *errors { format!("ISERROR({})", a1) } else { format!("NOT(ISERROR({}))", a1) }));
                if *errors { "containsErrors" } else { "notContainsErrors" }
            }
            CfRule::Top { rank, percent, bottom } => {
                let _ = write!(
                    attrs,
                    " rank=\"{}\"{}{}",
                    rank,
                    if *percent { " percent=\"1\"" } else { "" },
                    if *bottom { " bottom=\"1\"" } else { "" }
                );
                "top10"
            }
            CfRule::Average { above, equal, std_dev } => {
                if !above {
                    attrs.push_str(" aboveAverage=\"0\"");
                }
                if *equal {
                    attrs.push_str(" equalAverage=\"1\"");
                }
                if *std_dev > 0 {
                    let _ = write!(attrs, " stdDev=\"{}\"", std_dev);
                }
                "aboveAverage"
            }
            CfRule::Duplicates { unique } => {
                if *unique { "uniqueValues" } else { "duplicateValues" }
            }
            CfRule::Formula(text) => {
                body.push_str(&formula(text));
                "expression"
            }
            CfRule::ColorScale(stops) => {
                body.push_str("<colorScale>");
                for s in stops {
                    body.push_str(&cfvo(&s.point));
                }
                for s in stops {
                    let _ = write!(body, "<color rgb=\"{}\"/>", argb(s.color));
                }
                body.push_str("</colorScale>");
                "colorScale"
            }
            CfRule::DataBar { color, min, max } => {
                let _ = write!(body, "<dataBar>{}{}<color rgb=\"{}\"/></dataBar>", cfvo(min), cfvo(max), argb(*color));
                "dataBar"
            }
        };
        let dxf = if f.rule.is_graded() { String::new() } else { format!(" dxfId=\"{}\"", dxfs.id(&f.style)) };
        let stop = if f.stop_if_true { " stopIfTrue=\"1\"" } else { "" };
        let _ = write!(
            out,
            "<conditionalFormatting sqref=\"{}\"><cfRule type=\"{}\"{} priority=\"{}\"{}{}>{}</cfRule></conditionalFormatting>",
            sqref(&f.ranges),
            kind,
            dxf,
            i + 1,
            stop,
            attrs,
            body
        );
    }
    out
}

/// `<dataValidations>`, written after the conditional formats.
pub(crate) fn validation_xml(wb: &Workbook, sheet: &str, rules: &SheetRules) -> String {
    if rules.validations.is_empty() {
        return String::new();
    }
    let mut out = format!("<dataValidations count=\"{}\">", rules.validations.len());
    for v in &rules.validations {
        out.push_str("<dataValidation");
        if v.kind != ValidationKind::Any {
            let _ = write!(out, " type=\"{}\"", v.kind.file_name());
        }
        if v.error_style != ErrorStyle::Stop {
            let _ = write!(out, " errorStyle=\"{}\"", v.error_style.file_name());
        }
        if v.kind.uses_compare() && v.compare != Compare::Between {
            let _ = write!(out, " operator=\"{}\"", v.compare.file_name());
        }
        if v.allow_blank {
            out.push_str(" allowBlank=\"1\"");
        }
        // The attribute's name is misleading: "1" hides the drop-down.
        if v.kind == ValidationKind::List && !v.dropdown {
            out.push_str(" showDropDown=\"1\"");
        }
        out.push_str(" showInputMessage=\"1\" showErrorMessage=\"1\"");
        for (key, text) in [
            ("errorTitle", &v.error_title),
            ("error", &v.error_message),
            ("promptTitle", &v.input_title),
            ("prompt", &v.input_message),
        ] {
            if !text.is_empty() {
                let _ = write!(out, " {}=\"{}\"", key, xml::attr(text));
            }
        }
        let _ = write!(out, " sqref=\"{}\">", sqref(&v.ranges));
        let anchor = v.anchor();
        for (tag, text) in [("formula1", &v.formula1), ("formula2", &v.formula2)] {
            if !text.trim().is_empty() {
                let _ = write!(out, "<{0}>{1}</{0}>", tag, xml::text(&rule_formula(wb, sheet, anchor, text), true));
            }
        }
        out.push_str("</dataValidation>");
    }
    out.push_str("</dataValidations>");
    out
}

// =================================================================== reading

fn parse_rgb(attrs: &[(String, String)]) -> Option<Rgb> {
    let hex = get(attrs, "rgb")?;
    let hex = &hex[hex.len().checked_sub(6)?..];
    let v = u32::from_str_radix(hex, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

pub(super) fn flag(attrs: &[(String, String)], key: &str, default: bool) -> bool {
    match get(attrs, key) {
        Some(v) => v == "1" || v.eq_ignore_ascii_case("true"),
        None => default,
    }
}

pub(super) fn parse_sqref(s: &str) -> Vec<Bounds> {
    s.split_whitespace()
        .filter_map(|part| {
            let part = part.replace('$', "").to_ascii_uppercase();
            let (a, b) = part.split_once(':').unwrap_or((&part, &part));
            let (a, b) = (parse_a1(a)?, parse_a1(b)?);
            Some(Bounds { c0: a.col.min(b.col), r0: a.row.min(b.row), c1: a.col.max(b.col), r1: a.row.max(b.row) })
        })
        .collect()
}

/// `<dxfs>` from styles.xml.
fn read_dxfs(styles: &str) -> Vec<CellStyle> {
    let mut out = Vec::new();
    let mut r = Reader::new(styles);
    let mut in_dxfs = false;
    let mut current: Option<CellStyle> = None;
    let mut in_font = false;
    let mut in_fill = false;
    let mut fill_fg = None;
    while let Some(ev) = r.next() {
        match ev {
            Event::Start { name, attrs } => match name.as_str() {
                "dxfs" => in_dxfs = true,
                "dxf" if in_dxfs => {
                    current = Some(CellStyle::default());
                    fill_fg = None;
                }
                "font" => in_font = true,
                "fill" => in_fill = true,
                "b" | "i" | "strike" | "u" if in_font => {
                    let on = get(&attrs, "val").is_none_or(|v| v != "0" && v != "false" && v != "none");
                    if let Some(s) = current.as_mut() {
                        match name.as_str() {
                            "b" => s.bold = on,
                            "i" => s.italic = on,
                            "strike" => s.strike = on,
                            _ => s.underline = on,
                        }
                    }
                }
                "color" if in_font => {
                    if let Some(s) = current.as_mut() {
                        s.text = parse_rgb(&attrs);
                    }
                }
                "bgColor" if in_fill => {
                    if let Some(s) = current.as_mut() {
                        s.fill = parse_rgb(&attrs).or(s.fill);
                    }
                }
                "fgColor" if in_fill => fill_fg = parse_rgb(&attrs),
                "extLst" => r.skip_element(),
                _ => {}
            },
            Event::End { name } => match name.as_str() {
                "dxfs" => break,
                "font" => in_font = false,
                "fill" => in_fill = false,
                "dxf" => {
                    if let Some(mut s) = current.take() {
                        s.fill = s.fill.or(fill_fg);
                        out.push(s);
                    }
                }
                _ => {}
            },
            Event::Text(_) => {}
        }
    }
    out
}

fn parse_point(attrs: &[(String, String)]) -> ScalePoint {
    let val = get(attrs, "val").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    match get(attrs, "type").unwrap_or("") {
        "min" => ScalePoint::Min,
        "max" => ScalePoint::Max,
        "percent" => ScalePoint::Percent(val),
        "percentile" => ScalePoint::Percentile(val),
        _ => ScalePoint::Number(val),
    }
}

/// A `<cfRule>` being read.
struct RawRule {
    attrs: Vec<(String, String)>,
    formulas: Vec<String>,
    points: Vec<ScalePoint>,
    colors: Vec<Rgb>,
}

impl RawRule {
    fn finish(self, ranges: &[Bounds], dxfs: &[CellStyle], notes: &mut BTreeSet<String>) -> Option<(i64, CondFormat)> {
        let a = &self.attrs;
        let f = |i: usize| self.formulas.get(i).map(|s| excel_from_file(s)).unwrap_or_default();
        let text = get(a, "text").unwrap_or("").to_string();
        let kind = get(a, "type").unwrap_or("");
        let rule = match kind {
            "cellIs" => CfRule::CellValue {
                compare: Compare::parse(get(a, "operator").unwrap_or("equal")).unwrap_or(Compare::Equal),
                formula1: f(0),
                formula2: f(1),
            },
            "containsText" => CfRule::Text { test: TextTest::Contains, text },
            "notContainsText" => CfRule::Text { test: TextTest::NotContains, text },
            "beginsWith" => CfRule::Text { test: TextTest::BeginsWith, text },
            "endsWith" => CfRule::Text { test: TextTest::EndsWith, text },
            "containsBlanks" => CfRule::Blanks(true),
            "notContainsBlanks" => CfRule::Blanks(false),
            "containsErrors" => CfRule::Errors(true),
            "notContainsErrors" => CfRule::Errors(false),
            "top10" => CfRule::Top {
                rank: get(a, "rank").and_then(|v| v.parse().ok()).unwrap_or(10),
                percent: flag(a, "percent", false),
                bottom: flag(a, "bottom", false),
            },
            "aboveAverage" => CfRule::Average {
                above: flag(a, "aboveAverage", true),
                equal: flag(a, "equalAverage", false),
                std_dev: get(a, "stdDev").and_then(|v| v.parse().ok()).unwrap_or(0),
            },
            "duplicateValues" => CfRule::Duplicates { unique: false },
            "uniqueValues" => CfRule::Duplicates { unique: true },
            "expression" => CfRule::Formula(f(0)),
            "colorScale" => {
                let stops: Vec<ScaleStop> =
                    self.points.iter().zip(&self.colors).map(|(p, c)| ScaleStop { point: *p, color: *c }).collect();
                if stops.len() < 2 {
                    notes.insert("A colour scale using theme colours was not kept".into());
                    return None;
                }
                CfRule::ColorScale(stops)
            }
            "dataBar" => CfRule::DataBar {
                color: self.colors.first().copied().unwrap_or([0x63, 0x8E, 0xC6]),
                min: self.points.first().copied().unwrap_or(ScalePoint::Min),
                max: self.points.get(1).copied().unwrap_or(ScalePoint::Max),
            },
            other => {
                let what = match other {
                    "iconSet" => "Icon sets",
                    "timePeriod" => "Date-period highlights (\"last week\" and so on)",
                    _ => "Some conditional formats",
                };
                notes.insert(format!("{} are not supported and were not kept", what));
                return None;
            }
        };
        let style = get(a, "dxfId").and_then(|i| i.parse::<usize>().ok()).and_then(|i| dxfs.get(i).copied()).unwrap_or_default();
        let mut format = CondFormat::new(ranges.to_vec(), rule, style);
        format.stop_if_true = flag(a, "stopIfTrue", false);
        let priority = get(a, "priority").and_then(|p| p.parse().ok()).unwrap_or(i64::MAX);
        Some((priority, format))
    }
}

fn read_custom(op: Option<&str>, val: &str) -> (FilterOp, String) {
    let starts = val.starts_with('*');
    let ends = val.ends_with('*') && !val.ends_with("~*");
    let inner = |s: &str| s.to_string();
    match op.unwrap_or("equal") {
        "notEqual" if starts && ends && val.len() >= 2 => (FilterOp::NotContains, inner(&val[1..val.len() - 1])),
        "notEqual" => (FilterOp::NotEqual, inner(val)),
        "greaterThan" => (FilterOp::Greater, inner(val)),
        "greaterThanOrEqual" => (FilterOp::GreaterOrEqual, inner(val)),
        "lessThan" => (FilterOp::Less, inner(val)),
        "lessThanOrEqual" => (FilterOp::LessOrEqual, inner(val)),
        _ if starts && ends && val.len() >= 2 => (FilterOp::Contains, inner(&val[1..val.len() - 1])),
        _ if ends && val.len() >= 2 => (FilterOp::BeginsWith, inner(&val[..val.len() - 1])),
        _ if starts && val.len() >= 2 => (FilterOp::EndsWith, inner(&val[1..])),
        _ => (FilterOp::Equal, inner(val)),
    }
}

/// Rules of one worksheet part.
fn read_sheet(
    src: &str,
    dxfs: &[CellStyle],
    xfs: &[(bool, bool)],
    notes: &mut BTreeSet<String>,
    layout: &mut SheetRead,
) -> (SheetRules, Option<SheetProtection>) {
    let mut rules = SheetRules::default();
    let mut protection = None;
    let mut locks = CellLocks::default();
    let mut current_row = None;
    let mut hidden = BTreeSet::new();
    let mut r = Reader::new(src);
    let mut formats: Vec<(i64, CondFormat)> = Vec::new();
    // Where we are.
    let mut cf_ranges: Vec<Bounds> = Vec::new();
    let mut rule: Option<RawRule> = None;
    let mut validation: Option<Validation> = None;
    let mut filter_col: Option<u32> = None;
    let mut values: Option<(BTreeSet<String>, bool)> = None;
    let mut customs: Option<(bool, Vec<(FilterOp, String)>)> = None;
    while let Some(ev) = r.next() {
        let Event::Start { name, attrs } = ev else {
            if let Event::End { name } = ev {
                match name.as_str() {
                    "cfRule" => {
                        if let Some(f) = rule.take().and_then(|raw| raw.finish(&cf_ranges, dxfs, notes)) {
                            formats.push(f);
                        }
                    }
                    "dataValidation" => {
                        if let Some(v) = validation.take().filter(|v| !v.ranges.is_empty()) {
                            rules.validations.push(v);
                        }
                    }
                    "filters" => {
                        if let (Some((shown, blanks)), Some(col), Some(f)) = (values.take(), filter_col, rules.filter.as_mut()) {
                            f.criteria.insert(col, Criterion::Values { shown, blanks });
                        }
                    }
                    "customFilters" => {
                        if let (Some((and, list)), Some(col), Some(f)) = (customs.take(), filter_col, rules.filter.as_mut()) {
                            let mut it = list.into_iter();
                            if let Some(first) = it.next() {
                                let second = it.next().map(|(op, v)| (and, op, v));
                                f.criteria.insert(col, Criterion::Custom { first, second });
                            }
                        }
                    }
                    _ => {}
                }
            }
            continue;
        };
        match name.as_str() {
            "sheetData" | "cols" | "sheetViews" => {}
            "sheetFormatPr" | "mergeCell" | "pane" | "drawing" => layout.element(&name, &attrs, None),
            "col" => {
                locks.element(&name, &attrs, xfs, None);
                layout.element(&name, &attrs, None);
            }
            "sheetProtection" => protection = read_sheet_protection(&attrs),
            "sheetPr" => layout.layout.code_name = get(&attrs, "codeName").map(str::to_string),
            "tabColor" => layout.tab_color = Some(attrs),
            "protectedRange" => locks.protected_range(&attrs),
            "row" => {
                current_row = get(&attrs, "r").and_then(|v| v.parse::<u32>().ok()).filter(|n| *n > 0).map(|n| n - 1);
                locks.element(&name, &attrs, xfs, current_row);
                layout.element(&name, &attrs, current_row);
                if flag(&attrs, "hidden", false)
                    && let Some(n) = get(&attrs, "r").and_then(|v| v.parse::<u32>().ok()).filter(|n| *n > 0)
                {
                    hidden.insert(n - 1);
                }
            }
            // Cells: only their lock state is read here, and skipping is faster.
            "c" => {
                locks.element(&name, &attrs, xfs, current_row);
                layout.element(&name, &attrs, current_row);
                r.skip_element();
            }
            "extLst" => r.skip_element(),
            "autoFilter" => {
                if let Some(b) = get(&attrs, "ref").map(parse_sqref).and_then(|v| v.into_iter().next()) {
                    rules.filter = Some(AutoFilter::new(b));
                }
            }
            "filterColumn" => {
                filter_col = rules
                    .filter
                    .as_ref()
                    .zip(get(&attrs, "colId").and_then(|v| v.parse::<u32>().ok()))
                    .map(|(f, id)| f.bounds.c0 + id);
            }
            "filters" => values = Some((BTreeSet::new(), flag(&attrs, "blank", false))),
            "filter" => {
                if let (Some((shown, _)), Some(v)) = (values.as_mut(), get(&attrs, "val")) {
                    shown.insert(v.to_string());
                }
            }
            "dateGroupItem" => {
                notes.insert("Date filters grouped by year or month were not kept".into());
            }
            "customFilters" => customs = Some((flag(&attrs, "and", false), Vec::new())),
            "customFilter" => {
                if let Some((_, list)) = customs.as_mut() {
                    list.push(read_custom(get(&attrs, "operator"), get(&attrs, "val").unwrap_or("")));
                }
            }
            "top10" if rules.filter.is_some() && rule.is_none() => {
                if let (Some(col), Some(f)) = (filter_col, rules.filter.as_mut()) {
                    let count = get(&attrs, "val").and_then(|v| v.parse().ok()).unwrap_or(10.0);
                    f.criteria.insert(
                        col,
                        Criterion::Top { count, percent: flag(&attrs, "percent", false), bottom: !flag(&attrs, "top", true) },
                    );
                }
            }
            "dynamicFilter" => {
                if let (Some(col), Some(f)) = (filter_col, rules.filter.as_mut()) {
                    match get(&attrs, "type") {
                        Some("aboveAverage") => {
                            f.criteria.insert(col, Criterion::Average { above: true });
                        }
                        Some("belowAverage") => {
                            f.criteria.insert(col, Criterion::Average { above: false });
                        }
                        _ => {
                            notes.insert("Date filters (\"this month\" and so on) were not kept".into());
                        }
                    }
                }
            }
            "colorFilter" | "iconFilter" => {
                notes.insert("Filters by colour or icon were not kept".into());
            }
            "conditionalFormatting" => cf_ranges = get(&attrs, "sqref").map(parse_sqref).unwrap_or_default(),
            "cfRule" => rule = Some(RawRule { attrs, formulas: Vec::new(), points: Vec::new(), colors: Vec::new() }),
            "formula" if rule.is_some() => {
                let text = r.element_text();
                if let Some(raw) = rule.as_mut() {
                    raw.formulas.push(text);
                }
            }
            "cfvo" => {
                if let Some(raw) = rule.as_mut() {
                    raw.points.push(parse_point(&attrs));
                }
            }
            "color" => {
                if let (Some(raw), Some(c)) = (rule.as_mut(), parse_rgb(&attrs)) {
                    raw.colors.push(c);
                }
            }
            "dataValidation" => {
                let kind = ValidationKind::parse(get(&attrs, "type").unwrap_or("none")).unwrap_or(ValidationKind::Any);
                let mut v = Validation::new(get(&attrs, "sqref").map(parse_sqref).unwrap_or_default(), kind);
                v.compare = get(&attrs, "operator").and_then(Compare::parse).unwrap_or(Compare::Between);
                v.allow_blank = flag(&attrs, "allowBlank", false);
                v.dropdown = !flag(&attrs, "showDropDown", false);
                v.error_style = get(&attrs, "errorStyle").and_then(ErrorStyle::parse).unwrap_or_default();
                v.error_title = get(&attrs, "errorTitle").unwrap_or("").to_string();
                v.error_message = get(&attrs, "error").unwrap_or("").to_string();
                v.input_title = get(&attrs, "promptTitle").unwrap_or("").to_string();
                v.input_message = get(&attrs, "prompt").unwrap_or("").to_string();
                validation = Some(v);
            }
            "formula1" | "formula2" if validation.is_some() => {
                let text = excel_from_file(&r.element_text());
                if let Some(v) = validation.as_mut() {
                    if name == "formula1" {
                        v.formula1 = text;
                    } else {
                        v.formula2 = text;
                    }
                }
            }
            _ => {}
        }
    }
    formats.sort_by_key(|(p, _)| *p);
    rules.formats = formats.into_iter().map(|(_, f)| f).collect();
    // Hidden rows under an active filter are the filter's doing.
    let filtering = rules.filter.as_ref().filter(|f| !f.criteria.is_empty()).map(|f| f.data_rows());
    for row in hidden {
        match &filtering {
            Some(rows) if rows.contains(&row) => rules.filtered_rows.insert(row),
            _ => rules.hidden_rows.insert(row),
        };
    }
    if locks.password_ranges {
        notes.insert("Ranges that need their own password to edit were kept locked".into());
    }
    locks.finish(&mut rules);
    (rules, protection)
}

/// Resolve a relationship target against the folder of its source part.
fn resolve(base: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        return abs.to_string();
    }
    let mut parts: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    for seg in target.split('/') {
        match seg {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// Messages about parts of a file that were not kept.
pub(crate) type Notes = Vec<String>;

/// What [`read`] finds beyond the cells.
#[derive(Default)]
pub(crate) struct Extras {
    /// Rules and protection of each sheet that has any.
    pub sheets: Vec<(String, SheetRules, Option<SheetProtection>)>,
    /// The look of each `<cellXfs>` entry.
    pub xf_formats: Vec<CellFormat>,
    /// Layout and cell formats (as xf indexes) of every sheet.
    pub layouts: Vec<(String, SheetRead)>,
    /// Sheet tab colours.
    pub tab_colors: Vec<(String, Rgb)>,
    pub structure: Option<WorkbookProtection>,
    /// Macros, theme, custom XML and document properties, kept unchanged.
    pub kept: KeptPackage,
    pub notes: Notes,
}

/// Rules of every worksheet, by sheet name, plus notes on what was dropped.
pub(crate) fn read(path: &Path) -> Result<Extras, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Could not read '{}': {}", path.display(), e))?;
    let zip = ZipReader::new(&bytes)?;
    let book = zip.read_text("xl/workbook.xml")?.ok_or("The file has no workbook part")?;
    let rels = zip.read_text("xl/_rels/workbook.xml.rels")?.unwrap_or_default();
    let mut targets = BTreeMap::new();
    for ev in Reader::new(&rels) {
        if let Event::Start { name, attrs } = ev
            && name == "Relationship"
            && let (Some(id), Some(target)) = (get(&attrs, "Id"), get(&attrs, "Target"))
        {
            targets.insert(id.to_string(), resolve("xl", target));
        }
    }
    let styles = zip.read_text("xl/styles.xml")?.unwrap_or_default();
    let dxfs = read_dxfs(&styles);
    let xfs = read_cell_xfs(&styles);
    let theme_part = targets.values().find(|t| t.contains("theme/")).cloned().unwrap_or_else(|| "xl/theme/theme1.xml".to_string());
    let theme = read_theme(&zip.read_text(&theme_part)?.unwrap_or_default());
    let mut notes = BTreeSet::new();
    let mut out = Extras { xf_formats: read_styles(&styles, &theme), ..Extras::default() };
    let types = ContentTypes::read(&zip)?;
    read_package(&zip, &types, &mut out.kept, &mut notes)?;
    // Pivot caches and tables go into one set (tables point at caches).
    let mut pivot_seen: HashMap<String, usize> = HashMap::new();
    let mut pivots = std::mem::take(&mut out.kept.pivots);
    let rel_types: BTreeMap<String, String> = raw_rels(&zip, "xl/workbook.xml")?.into_iter().map(|r| (r.id, r.rel_type)).collect();
    for ev in Reader::new(&book) {
        let Event::Start { name, attrs } = ev else { continue };
        if name == "externalReference" {
            if let Some(rid) = get(&attrs, "id")
                && let Some(target) = targets.get(rid)
                && let Some(set) = collect_set(&zip, &types, target)?
            {
                let sheets = std::str::from_utf8(&set.parts[0].data).map(read_link_cache).unwrap_or_default();
                let rel_type = rel_types.get(rid).cloned().unwrap_or_default();
                out.kept.links.push(crate::model::kept::KeptLink { rel_type, parts: set, sheets });
            }
            continue;
        }
        if name == "pivotCache" {
            if let (Some(cache_id), Some(rid)) = (get(&attrs, "cacheId").and_then(|v| v.parse::<u32>().ok()), get(&attrs, "id"))
                && let Some(target) = targets.get(rid)
                && let Some(i) = xlsx_keep::collect(&zip, &types, target, &mut pivots.parts, &mut pivot_seen)?
            {
                let rel_type = rel_types.get(rid).cloned().unwrap_or_else(|| PIVOT_CACHE_REL.to_string());
                pivots.caches.push((cache_id, rel_type, i));
            }
            continue;
        }
        if name == "workbookProtection" {
            out.structure = read_workbook_protection(&attrs);
            continue;
        }
        if name == "workbookPr" {
            out.kept.code_name = get(&attrs, "codeName").map(str::to_string);
            continue;
        }
        if name != "sheet" {
            continue;
        }
        let (Some(sheet), Some(part)) = (get(&attrs, "name"), get(&attrs, "id").and_then(|id| targets.get(id))) else {
            continue;
        };
        let Some(src) = zip.read_text(part)? else { continue };
        let mut layout = SheetRead::default();
        let (mut rules, protection) = read_sheet(&src, &dxfs, &xfs, &mut notes, &mut layout);
        drop(src);
        rules.notes = sheet_comments(&zip, part)?;
        if let Some(rid) = layout.drawing.take() {
            let (pictures, objects) = sheet_drawing(&zip, &types, part, &rid, &layout.layout)?;
            layout.layout.pictures = pictures;
            layout.layout.objects = objects.map(std::sync::Arc::new);
        }
        for r in raw_rels(&zip, part)? {
            let t = r.rel_type.rsplit('/').next().unwrap_or("");
            if t == "pivotTable" && !r.external {
                if let Some(i) = xlsx_keep::collect(&zip, &types, &r.target, &mut pivots.parts, &mut pivot_seen)? {
                    pivots.tables.push((sheet.to_string(), r.rel_type.clone(), i));
                }
                continue;
            }
            match t {
                "ctrlProp" | "control" => notes.insert("Form controls and buttons were not kept".into()),
                "slicer" | "timeline" => notes.insert("Slicers and timelines were not kept".into()),
                _ => false,
            };
        }
        if let Some(c) = layout.tab_color.take().and_then(|a| read_color(&a, &theme)) {
            out.tab_colors.push((sheet.to_string(), c));
        }
        out.layouts.push((sheet.to_string(), layout));
        if !rules.is_empty() || protection.is_some() {
            out.sheets.push((sheet.to_string(), rules, protection));
        }
    }
    // A table whose cache the workbook does not list cannot be written back.
    let listed: Vec<usize> = pivots.caches.iter().map(|c| c.2).collect();
    let before = pivots.tables.len();
    pivots.tables.retain(|(_, _, t)| {
        pivots.parts.parts[*t].rels.iter().any(|r| matches!(r.target, crate::model::kept::KeptTarget::Part(c) if listed.contains(&c)))
    });
    if pivots.tables.len() < before {
        notes.insert("Some pivot tables were not kept: their data source is missing".into());
    }
    if !pivots.tables.is_empty() {
        out.kept.pivots = pivots;
    }
    out.notes = notes.into_iter().collect();
    Ok(out)
}

/// The values Excel cached from a linked workbook: each sheet's cells, by
/// (row, col), from an `externalLink` part.
fn read_link_cache(xml: &str) -> Vec<(String, crate::model::kept::LinkedCells)> {
    use crate::formula::value::{ErrorKind, Value};
    let mut sheets: Vec<(String, crate::model::kept::LinkedCells)> = Vec::new();
    let mut current: Option<usize> = None;
    let mut cell: Option<((u32, u32), String)> = None;
    let mut r = Reader::new(xml);
    while let Some(ev) = r.next() {
        match ev {
            Event::Start { name, attrs } => match name.as_str() {
                "sheetName" => sheets.push((get(&attrs, "val").unwrap_or_default().to_string(), BTreeMap::new())),
                "sheetData" => current = get(&attrs, "sheetId").and_then(|v| v.parse().ok()),
                "cell" => {
                    cell = get(&attrs, "r").and_then(parse_a1).map(|a| ((a.row, a.col), get(&attrs, "t").unwrap_or("n").to_string()));
                }
                "v" => {
                    let text = r.element_text();
                    if let (Some(((row, col), t)), Some((_, cells))) = (&cell, current.and_then(|i| sheets.get_mut(i))) {
                        let v = match t.as_str() {
                            "b" => Value::Bool(text.trim() == "1"),
                            "e" => Value::Error(ErrorKind::from_code(text.trim()).unwrap_or(ErrorKind::NA)),
                            "s" | "str" | "inlineStr" => Value::Text(text),
                            _ => text.trim().parse().map(Value::Number).unwrap_or(Value::Text(text)),
                        };
                        cells.insert((*row, *col), v);
                    }
                }
                _ => {}
            },
            Event::End { name } if name == "cell" => cell = None,
            _ => {}
        }
    }
    sheets
}

const PIVOT_CACHE_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition";

/// Relationship targets of a part, by id.
fn part_rels(zip: &ZipReader, part: &str) -> Result<BTreeMap<String, String>, String> {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    let Some(rels) = zip.read_text(&format!("{}/_rels/{}.rels", dir, file))? else { return Ok(BTreeMap::new()) };
    let mut out = BTreeMap::new();
    for ev in Reader::new(&rels) {
        if let Event::Start { name, attrs } = ev
            && name == "Relationship"
            && let (Some(id), Some(target)) = (get(&attrs, "Id"), get(&attrs, "Target"))
            && get(&attrs, "TargetMode") != Some("External")
        {
            out.insert(id.to_string(), resolve(dir, target));
        }
    }
    Ok(out)
}

/// Workbook relationship types kept as they are (by their last segment).
const KEPT_WORKBOOK_PARTS: &[&str] = &["theme", "customXml"];

/// Macros, theme, custom XML, ribbon customisations and document properties.
fn read_package(zip: &ZipReader, types: &ContentTypes, kept: &mut KeptPackage, notes: &mut BTreeSet<String>) -> Result<(), String> {
    for r in raw_rels(zip, "")? {
        let t = r.rel_type.as_str();
        let keep = t.ends_with("/metadata/core-properties") || t.ends_with("/custom-properties") || t.contains("/ui/extensibility");
        if keep && !r.external
            && let Some(set) = collect_set(zip, types, &r.target)?
        {
            kept.package_parts.push((r.rel_type, set));
        }
    }
    for r in raw_rels(zip, "xl/workbook.xml")? {
        if r.external {
            continue;
        }
        let last = r.rel_type.rsplit('/').next().unwrap_or("");
        if last == "vbaProject" {
            if let Some(set) = collect_set(zip, types, &r.target)? {
                kept.vba = Some((r.rel_type, set));
            }
        } else if KEPT_WORKBOOK_PARTS.contains(&last) {
            if let Some(set) = collect_set(zip, types, &r.target)? {
                kept.workbook_parts.push((r.rel_type, set));
            }
        } else if last == "slicerCache" || last == "timelineCache" {
            notes.insert("Slicers and timelines were not kept".into());
        }
    }
    Ok(())
}

/// The pictures of the drawing `rid` of the worksheet at `part`, and its
/// other objects (charts, shapes), which are kept unchanged.
fn sheet_drawing(
    zip: &ZipReader,
    types: &ContentTypes,
    part: &str,
    rid: &str,
    layout: &SheetLayout,
) -> Result<(Vec<Picture>, Option<KeptObjects>), String> {
    let Some(drawing) = part_rels(zip, part)?.remove(rid) else { return Ok((Vec::new(), None)) };
    let Some(src) = zip.read_text(&drawing)? else { return Ok((Vec::new(), None)) };
    let rels = part_rels(zip, &drawing)?;
    let mut media: HashMap<String, Vec<u8>> = HashMap::new();
    let mut shown: Vec<Picture> = Vec::new();
    let mut previews = Vec::new();
    // Each anchor holding one picture PotatoSheet can show becomes a
    // picture, and each chart it wrote becomes an editable chart again;
    // everything else is kept as it is (charts from other programs also
    // get a preview).
    let mut is_shown = |anchor: &str| -> bool {
        if let Some(rid) = xlsx_chart::anchor_chart_rid(anchor) {
            let Some(src) = rels.get(&rid).and_then(|t| zip.read_text(t).ok().flatten()) else { return false };
            let Some((spec, ours)) = xlsx_chart::read_chart(&src) else { return false };
            if !ours {
                previews.extend(xlsx_chart::preview(spec, anchor));
                return false;
            }
            let Some(((col, dx, row, dy), _, size)) = xlsx_chart::anchor_placement(anchor) else { return false };
            let (name, description) = read_drawing_names(anchor);
            let mut pic = Picture::chart(&name, spec, (col, row));
            pic.description = description;
            pic.offset = (dx, dy);
            if let Some(size) = size.filter(|(w, h)| *w > 0.0 && *h > 0.0) {
                pic.size = size;
            }
            shown.push(pic);
            return true;
        }
        let (mut pics, _) = read_drawing(anchor);
        if pics.len() != 1 {
            return false;
        }
        let p = pics.remove(0);
        if !media.contains_key(&p.embed)
            && let Some(b) = rels.get(&p.embed).and_then(|t| zip.read(t).ok().flatten())
        {
            media.insert(p.embed.clone(), b);
        }
        let placed = place_pictures(vec![p], &media, layout);
        let ok = !placed.is_empty();
        shown.extend(placed);
        ok
    };
    let mut objects = xlsx_keep::read_objects(zip, types, &drawing, &src, &mut is_shown)?;
    if let Some(o) = objects.as_mut() {
        o.previews = previews;
    }
    Ok((shown, objects))
}

/// The `name` and `descr` of the first object in a drawing anchor.
fn read_drawing_names(anchor: &str) -> (String, String) {
    for ev in Reader::new(anchor) {
        if let Event::Start { name, attrs } = ev
            && name == "cNvPr"
        {
            return (get(&attrs, "name").unwrap_or("Chart").to_string(), get(&attrs, "descr").unwrap_or("").to_string());
        }
    }
    ("Chart".to_string(), String::new())
}

/// The notes of the worksheet stored at `part`, found through its
/// relationships.
fn sheet_comments(zip: &ZipReader, part: &str) -> Result<BTreeMap<(u32, u32), Note>, String> {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    let Some(rels) = zip.read_text(&format!("{}/_rels/{}.rels", dir, file))? else { return Ok(BTreeMap::new()) };
    for ev in Reader::new(&rels) {
        if let Event::Start { name, attrs } = ev
            && name == "Relationship"
            && get(&attrs, "Type").is_some_and(|t| t.ends_with("/comments"))
            && let Some(target) = get(&attrs, "Target")
            && let Some(src) = zip.read_text(&resolve(dir, target))?
        {
            return Ok(read_comments(&src));
        }
    }
    Ok(BTreeMap::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_rules_written_by_excel() {
        // Shaped like Excel's own output (attribute order, extLst, prefixes).
        let sheet = r#"<worksheet xmlns="m" xmlns:x14="x"><sheetData>
            <row r="1"><c r="A1" t="s"><v>0</v></c></row>
            <row r="3" hidden="1"><c r="A3"><v>5</v></c></row>
            <row r="9" hidden="1"/></sheetData>
            <autoFilter ref="A1:B5"><filterColumn colId="1"><customFilters and="1">
              <customFilter operator="greaterThan" val="10"/><customFilter val="*ab*"/></customFilters></filterColumn></autoFilter>
            <conditionalFormatting sqref="B2:B5 D2"><cfRule type="cellIs" dxfId="0" priority="2" operator="greaterThan"><formula>_xlfn.STDEV.S($B$2:$B$5)</formula></cfRule>
              <cfRule type="colorScale" priority="1"><colorScale><cfvo type="min"/><cfvo type="max"/><color rgb="FFF8696B"/><color rgb="FF63BE7B"/></colorScale></cfRule></conditionalFormatting>
            <conditionalFormatting sqref="C1"><cfRule type="iconSet" priority="3"><iconSet><cfvo type="min"/></iconSet></cfRule></conditionalFormatting>
            <dataValidations count="1"><dataValidation type="list" errorStyle="warning" allowBlank="1" showInputMessage="1" showErrorMessage="1" prompt="Pick &amp; go" sqref="E1:E9"><formula1>"Yes,No"</formula1></dataValidation></dataValidations>
            <extLst><ext><x14:conditionalFormattings><x14:conditionalFormatting><x14:cfRule type="dataBar"/></x14:conditionalFormatting></x14:conditionalFormattings></ext></extLst></worksheet>"#;
        let styles = r#"<styleSheet><fonts><font><color rgb="FF000000"/></font></fonts><dxfs count="1"><dxf><font><b/><color rgb="FF9C0006"/></font><fill><patternFill><bgColor rgb="FFFFC7CE"/></patternFill></fill></dxf></dxfs></styleSheet>"#;
        let dxfs = read_dxfs(styles);
        assert_eq!(dxfs, vec![CellStyle { fill: Some([0xFF, 0xC7, 0xCE]), text: Some([0x9C, 0, 6]), bold: true, ..CellStyle::default() }]);
        let mut notes = BTreeSet::new();
        let (rules, _) = read_sheet(sheet, &dxfs, &[], &mut notes, &mut SheetRead::default());
        assert_eq!(rules.filtered_rows, [2].into());
        assert_eq!(rules.hidden_rows, [8].into());
        let f = rules.filter.unwrap();
        assert_eq!(
            f.criteria[&1],
            Criterion::Custom { first: (FilterOp::Greater, "10".into()), second: Some((true, FilterOp::Contains, "ab".into())) }
        );
        assert_eq!(rules.formats.len(), 2);
        assert!(matches!(rules.formats[0].rule, CfRule::ColorScale(_)), "sorted by priority");
        assert_eq!(rules.formats[1].ranges.len(), 2);
        assert_eq!(
            rules.formats[1].rule,
            CfRule::CellValue { compare: Compare::Greater, formula1: "STDEV.S($B$2:$B$5)".into(), formula2: String::new() }
        );
        assert!(rules.formats[1].style.bold);
        let v = &rules.validations[0];
        assert_eq!((v.kind, v.error_style, v.formula1.as_str(), v.input_message.as_str()), (ValidationKind::List, ErrorStyle::Warning, "\"Yes,No\"", "Pick & go"));
        assert!(notes.iter().any(|n| n.starts_with("Icon sets")));
    }

    #[test]
    fn resolves_targets() {
        assert_eq!(resolve("xl", "worksheets/sheet1.xml"), "xl/worksheets/sheet1.xml");
        assert_eq!(resolve("xl", "/xl/worksheets/s.xml"), "xl/worksheets/s.xml");
        assert_eq!(resolve("xl/worksheets", "../tables/t.xml"), "xl/tables/t.xml");
        assert_eq!(read_custom(Some("notEqual"), "*x*"), (FilterOp::NotContains, "x".into()));
        assert_eq!(read_custom(None, "ab*"), (FilterOp::BeginsWith, "ab".into()));
        assert_eq!(read_custom(None, "*"), (FilterOp::Equal, "*".into()));
    }
}
