//! Rules that sit on top of a sheet's cells: AutoFilter, hidden rows, data
//! validation, conditional formatting, notes, and which cells protection
//! leaves editable.
//!
//! These are plain data. What they *do* (which rows a filter hides, whether
//! an entry is valid, how a cell is painted) is worked out in `crate::tools`.
//! Ranges are stored as cell bounds on the sheet the rules belong to;
//! formulas inside rules are kept as text (without `=`), the way Excel files
//! store them, and are read relative to the top-left cell of the first range.

use std::collections::{BTreeMap, BTreeSet};

use crate::formula::ast::Bounds;

pub type Rgb = [u8; 3];

/// Everything a sheet carries besides its cells.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SheetRules {
    pub filter: Option<AutoFilter>,
    /// Rows the AutoFilter hides (worked out when the filter is applied,
    /// as in Excel: editing data does not re-filter until it is reapplied).
    pub filtered_rows: BTreeSet<u32>,
    /// Rows the user hid.
    pub hidden_rows: BTreeSet<u32>,
    pub validations: Vec<Validation>,
    /// Conditional formats, highest priority first.
    pub formats: Vec<CondFormat>,
    /// Notes (comments) by (col, row).
    pub notes: BTreeMap<(u32, u32), Note>,
    /// Cells left editable when the sheet is protected (every other cell
    /// is locked, as in Excel).
    pub unlocked: Vec<Bounds>,
    /// Cells whose formulas are not shown while the sheet is protected.
    pub hidden_formulas: Vec<Bounds>,
}

/// A note on a cell.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Note {
    pub text: String,
    /// Who wrote it, as stored in the file (may be empty).
    pub author: String,
}

impl SheetRules {
    pub fn row_hidden(&self, row: u32) -> bool {
        self.filtered_rows.contains(&row) || self.hidden_rows.contains(&row)
    }

    /// Every hidden row (filtered or hidden by hand), ascending.
    pub fn all_hidden_rows(&self) -> Vec<u32> {
        let mut rows: Vec<u32> = self.filtered_rows.union(&self.hidden_rows).copied().collect();
        rows.sort_unstable();
        rows
    }

    pub fn is_empty(&self) -> bool {
        *self == SheetRules::default()
    }

    pub fn is_locked(&self, col: u32, row: u32) -> bool {
        !self.unlocked.iter().any(|b| b.contains(col, row))
    }

    pub fn formula_hidden(&self, col: u32, row: u32) -> bool {
        self.hidden_formulas.iter().any(|b| b.contains(col, row))
    }
}

// ------------------------------------------------------------------ compare

/// How a value is compared with one or two limits (validation and
/// "format cells whose value is…").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compare {
    Between,
    NotBetween,
    Equal,
    NotEqual,
    Greater,
    Less,
    GreaterOrEqual,
    LessOrEqual,
}

impl Compare {
    pub const ALL: [Compare; 8] = [
        Compare::Between,
        Compare::NotBetween,
        Compare::Equal,
        Compare::NotEqual,
        Compare::Greater,
        Compare::Less,
        Compare::GreaterOrEqual,
        Compare::LessOrEqual,
    ];

    pub fn needs_two(self) -> bool {
        matches!(self, Compare::Between | Compare::NotBetween)
    }

    /// `a` and `b` may come in either order for (not) between, as in Excel.
    pub fn test(self, x: f64, a: f64, b: f64) -> bool {
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        match self {
            Compare::Between => x >= lo && x <= hi,
            Compare::NotBetween => x < lo || x > hi,
            Compare::Equal => x == a,
            Compare::NotEqual => x != a,
            Compare::Greater => x > a,
            Compare::Less => x < a,
            Compare::GreaterOrEqual => x >= a,
            Compare::LessOrEqual => x <= a,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Compare::Between => "between",
            Compare::NotBetween => "not between",
            Compare::Equal => "equal to",
            Compare::NotEqual => "not equal to",
            Compare::Greater => "greater than",
            Compare::Less => "less than",
            Compare::GreaterOrEqual => "greater than or equal to",
            Compare::LessOrEqual => "less than or equal to",
        }
    }

    /// The name used in xlsx files (`operator="between"`).
    pub fn file_name(self) -> &'static str {
        match self {
            Compare::Between => "between",
            Compare::NotBetween => "notBetween",
            Compare::Equal => "equal",
            Compare::NotEqual => "notEqual",
            Compare::Greater => "greaterThan",
            Compare::Less => "lessThan",
            Compare::GreaterOrEqual => "greaterThanOrEqual",
            Compare::LessOrEqual => "lessThanOrEqual",
        }
    }

    /// Reads a file name, a symbol (`>=`) or a word (`between`, `gt`).
    pub fn parse(s: &str) -> Option<Compare> {
        let t = s.trim().to_ascii_lowercase().replace([' ', '_', '-'], "");
        Some(match t.as_str() {
            "between" => Compare::Between,
            "notbetween" => Compare::NotBetween,
            "equal" | "=" | "==" | "eq" | "equalto" => Compare::Equal,
            "notequal" | "<>" | "!=" | "ne" | "notequalto" => Compare::NotEqual,
            "greaterthan" | ">" | "gt" => Compare::Greater,
            "lessthan" | "<" | "lt" => Compare::Less,
            "greaterthanorequal" | ">=" | "ge" | "greaterthanorequalto" => Compare::GreaterOrEqual,
            "lessthanorequal" | "<=" | "le" | "lessthanorequalto" => Compare::LessOrEqual,
            _ => return None,
        })
    }
}

// --------------------------------------------------------------- AutoFilter

/// An AutoFilter: a header row with filter buttons over a block of data.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoFilter {
    /// Header row (`r0`) through the last data row.
    pub bounds: Bounds,
    /// Criteria by sheet column.
    pub criteria: BTreeMap<u32, Criterion>,
}

impl AutoFilter {
    pub fn new(bounds: Bounds) -> Self {
        AutoFilter { bounds, criteria: BTreeMap::new() }
    }

    /// The data rows (below the header).
    pub fn data_rows(&self) -> std::ops::RangeInclusive<u32> {
        (self.bounds.r0 + 1)..=self.bounds.r1
    }
}

/// Text comparisons a custom filter may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterOp {
    Equal,
    NotEqual,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
    BeginsWith,
    EndsWith,
    Contains,
    NotContains,
}

impl FilterOp {
    pub const ALL: [FilterOp; 10] = [
        FilterOp::Equal,
        FilterOp::NotEqual,
        FilterOp::Greater,
        FilterOp::GreaterOrEqual,
        FilterOp::Less,
        FilterOp::LessOrEqual,
        FilterOp::BeginsWith,
        FilterOp::EndsWith,
        FilterOp::Contains,
        FilterOp::NotContains,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FilterOp::Equal => "equals",
            FilterOp::NotEqual => "does not equal",
            FilterOp::Greater => "is greater than",
            FilterOp::GreaterOrEqual => "is greater than or equal to",
            FilterOp::Less => "is less than",
            FilterOp::LessOrEqual => "is less than or equal to",
            FilterOp::BeginsWith => "begins with",
            FilterOp::EndsWith => "ends with",
            FilterOp::Contains => "contains",
            FilterOp::NotContains => "does not contain",
        }
    }

    /// Reads `=`, `<>`, `>`, `>=`, `<`, `<=` or a word (`contains`, `begins`…).
    pub fn parse(s: &str) -> Option<FilterOp> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "=" | "==" | "eq" | "equals" => FilterOp::Equal,
            "<>" | "!=" | "ne" => FilterOp::NotEqual,
            ">" | "gt" => FilterOp::Greater,
            ">=" | "ge" => FilterOp::GreaterOrEqual,
            "<" | "lt" => FilterOp::Less,
            "<=" | "le" => FilterOp::LessOrEqual,
            "begins" | "beginswith" | "starts" => FilterOp::BeginsWith,
            "ends" | "endswith" => FilterOp::EndsWith,
            "contains" | "has" => FilterOp::Contains,
            "!contains" | "notcontains" | "lacks" => FilterOp::NotContains,
            _ => return None,
        })
    }
}

/// What one column of an AutoFilter lets through.
#[derive(Debug, Clone, PartialEq)]
pub enum Criterion {
    /// Rows whose shown text is in the list (compared ignoring case);
    /// `blanks` lets empty cells through.
    Values { shown: BTreeSet<String>, blanks: bool },
    /// One or two conditions. `*` and `?` are wildcards in text comparisons.
    Custom { first: (FilterOp, String), second: Option<(bool, FilterOp, String)> },
    /// The largest (or smallest) items, by count or percent.
    Top { count: f64, percent: bool, bottom: bool },
    /// Above or below the column's average.
    Average { above: bool },
}

impl Criterion {
    /// A short description for the status line and the filter button tooltip.
    pub fn describe(&self) -> String {
        match self {
            Criterion::Values { shown, blanks } => {
                let mut items: Vec<String> = shown.iter().take(4).cloned().collect();
                if shown.len() > 4 {
                    items.push(format!("+{} more", shown.len() - 4));
                }
                if *blanks {
                    items.push("(blanks)".into());
                }
                format!("shows {}", items.join(", "))
            }
            Criterion::Custom { first, second } => {
                let mut s = format!("{} \"{}\"", first.0.label(), first.1);
                if let Some((and, op, v)) = second {
                    s.push_str(&format!(" {} {} \"{}\"", if *and { "and" } else { "or" }, op.label(), v));
                }
                s
            }
            Criterion::Top { count, percent, bottom } => {
                format!("{} {}{}", if *bottom { "bottom" } else { "top" }, count, if *percent { "%" } else { "" })
            }
            Criterion::Average { above: true } => "above average".into(),
            Criterion::Average { above: false } => "below average".into(),
        }
    }
}

// --------------------------------------------------------------- validation

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationKind {
    Any,
    WholeNumber,
    Decimal,
    /// A list: literal items or a range/formula giving the allowed values.
    List,
    Date,
    Time,
    TextLength,
    /// A formula that must be TRUE.
    Custom,
}

impl ValidationKind {
    pub const ALL: [ValidationKind; 8] = [
        ValidationKind::Any,
        ValidationKind::WholeNumber,
        ValidationKind::Decimal,
        ValidationKind::List,
        ValidationKind::Date,
        ValidationKind::Time,
        ValidationKind::TextLength,
        ValidationKind::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ValidationKind::Any => "Any value",
            ValidationKind::WholeNumber => "Whole number",
            ValidationKind::Decimal => "Decimal",
            ValidationKind::List => "List",
            ValidationKind::Date => "Date",
            ValidationKind::Time => "Time",
            ValidationKind::TextLength => "Text length",
            ValidationKind::Custom => "Custom",
        }
    }

    /// The name used in xlsx files (`type="whole"`).
    pub fn file_name(self) -> &'static str {
        match self {
            ValidationKind::Any => "none",
            ValidationKind::WholeNumber => "whole",
            ValidationKind::Decimal => "decimal",
            ValidationKind::List => "list",
            ValidationKind::Date => "date",
            ValidationKind::Time => "time",
            ValidationKind::TextLength => "textLength",
            ValidationKind::Custom => "custom",
        }
    }

    pub fn parse(s: &str) -> Option<ValidationKind> {
        Some(match s.trim().to_ascii_lowercase().replace([' ', '_', '-'], "").as_str() {
            "none" | "any" | "anyvalue" => ValidationKind::Any,
            "whole" | "wholenumber" | "integer" | "int" => ValidationKind::WholeNumber,
            "decimal" | "number" => ValidationKind::Decimal,
            "list" => ValidationKind::List,
            "date" => ValidationKind::Date,
            "time" => ValidationKind::Time,
            "textlength" | "length" | "len" => ValidationKind::TextLength,
            "custom" | "formula" => ValidationKind::Custom,
            _ => return None,
        })
    }

    /// Kinds that compare against one or two limits.
    pub fn uses_compare(self) -> bool {
        matches!(
            self,
            ValidationKind::WholeNumber
                | ValidationKind::Decimal
                | ValidationKind::Date
                | ValidationKind::Time
                | ValidationKind::TextLength
        )
    }
}

/// What happens when an entry breaks a validation rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ErrorStyle {
    /// The entry is refused.
    #[default]
    Stop,
    /// The user is asked whether to keep it.
    Warning,
    /// The entry is kept and the user is told.
    Information,
}

impl ErrorStyle {
    pub fn file_name(self) -> &'static str {
        match self {
            ErrorStyle::Stop => "stop",
            ErrorStyle::Warning => "warning",
            ErrorStyle::Information => "information",
        }
    }

    pub fn parse(s: &str) -> Option<ErrorStyle> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "stop" => ErrorStyle::Stop,
            "warning" | "warn" => ErrorStyle::Warning,
            "information" | "info" => ErrorStyle::Information,
            _ => return None,
        })
    }
}

/// A data validation rule on one or more ranges.
#[derive(Debug, Clone, PartialEq)]
pub struct Validation {
    pub ranges: Vec<Bounds>,
    pub kind: ValidationKind,
    pub compare: Compare,
    /// First limit, list source or custom formula, as formula text without
    /// `=` (`10`, `$A$1`, `TODAY()`, `"Yes,No"` for a typed-in list).
    pub formula1: String,
    pub formula2: String,
    /// Blank cells always pass.
    pub allow_blank: bool,
    /// Show a drop-down of the allowed values (lists only).
    pub dropdown: bool,
    pub input_title: String,
    pub input_message: String,
    pub error_style: ErrorStyle,
    pub error_title: String,
    pub error_message: String,
}

impl Validation {
    pub fn new(ranges: Vec<Bounds>, kind: ValidationKind) -> Self {
        Validation {
            ranges,
            kind,
            compare: Compare::Between,
            formula1: String::new(),
            formula2: String::new(),
            allow_blank: true,
            dropdown: true,
            input_title: String::new(),
            input_message: String::new(),
            error_style: ErrorStyle::Stop,
            error_title: String::new(),
            error_message: String::new(),
        }
    }

    /// Formula text for a typed-in list: `"Yes,No,Maybe"`.
    pub fn list_literal(items: &[&str]) -> String {
        format!("\"{}\"", items.join(",").replace('"', "\"\""))
    }

    pub fn covers(&self, col: u32, row: u32) -> bool {
        self.ranges.iter().any(|b| b.contains(col, row))
    }

    /// Top-left cell of the first range: rule formulas are read from there.
    pub fn anchor(&self) -> (u32, u32) {
        self.ranges.first().map_or((0, 0), |b| (b.c0, b.r0))
    }
}

// -------------------------------------------------------- conditional format

/// How a matching cell is drawn. `None` parts keep the cell's own look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CellStyle {
    pub fill: Option<Rgb>,
    pub text: Option<Rgb>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
}

impl CellStyle {
    pub fn is_empty(&self) -> bool {
        *self == CellStyle::default()
    }

    /// Lay `other` over this style: what `other` sets wins.
    pub fn overlay(&mut self, other: &CellStyle) {
        self.fill = other.fill.or(self.fill);
        self.text = other.text.or(self.text);
        self.bold |= other.bold;
        self.italic |= other.italic;
        self.underline |= other.underline;
        self.strike |= other.strike;
    }

    /// Excel's ready-made styles, by name.
    pub fn preset(name: &str) -> Option<CellStyle> {
        let s = |fill: Rgb, text: Rgb| CellStyle { fill: Some(fill), text: Some(text), ..CellStyle::default() };
        Some(match name.trim().to_ascii_lowercase().replace([' ', '-', '_'], "").as_str() {
            "red" | "lightred" | "bad" => s([0xFF, 0xC7, 0xCE], [0x9C, 0x00, 0x06]),
            "yellow" | "neutral" => s([0xFF, 0xEB, 0x9C], [0x9C, 0x57, 0x00]),
            "green" | "good" => s([0xC6, 0xEF, 0xCE], [0x00, 0x61, 0x00]),
            "redtext" => CellStyle { text: Some([0x9C, 0x00, 0x06]), ..CellStyle::default() },
            "redfill" => CellStyle { fill: Some([0xFF, 0xC7, 0xCE]), ..CellStyle::default() },
            "bold" => CellStyle { bold: true, ..CellStyle::default() },
            _ => return None,
        })
    }
}

/// Text tests for conditional formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextTest {
    Contains,
    NotContains,
    BeginsWith,
    EndsWith,
}

/// A reference point of a colour scale or data bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScalePoint {
    Min,
    Max,
    Number(f64),
    /// 0–100 between the lowest and highest value.
    Percent(f64),
    /// 0–100 percentile of the values.
    Percentile(f64),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScaleStop {
    pub point: ScalePoint,
    pub color: Rgb,
}

/// When a conditional format applies.
#[derive(Debug, Clone, PartialEq)]
pub enum CfRule {
    /// The cell's value compared with one or two formulas.
    CellValue { compare: Compare, formula1: String, formula2: String },
    Text { test: TextTest, text: String },
    /// Blank cells (`true`) or filled cells (`false`).
    Blanks(bool),
    /// Cells holding an error (`true`) or not (`false`).
    Errors(bool),
    /// The top or bottom `rank` values (or percent of values) in the range.
    Top { rank: u32, percent: bool, bottom: bool },
    /// Above or below the range's average (`equal` includes it;
    /// `std_dev` > 0 means that many standard deviations away).
    Average { above: bool, equal: bool, std_dev: u32 },
    /// Values appearing more than once (or exactly once with `unique`).
    Duplicates { unique: bool },
    /// A formula that is TRUE for cells to format, written for the
    /// top-left cell (`$B2>100`).
    Formula(String),
    /// Two or three colours spread over the values.
    ColorScale(Vec<ScaleStop>),
    /// A bar whose length follows the value.
    DataBar { color: Rgb, min: ScalePoint, max: ScalePoint },
}

impl CfRule {
    /// Scales and bars paint every number instead of a matching style.
    pub fn is_graded(&self) -> bool {
        matches!(self, CfRule::ColorScale(_) | CfRule::DataBar { .. })
    }

    pub fn describe(&self) -> String {
        match self {
            CfRule::CellValue { compare, formula1, formula2 } if compare.needs_two() => {
                format!("value {} {} and {}", compare.label(), formula1, formula2)
            }
            CfRule::CellValue { compare, formula1, .. } => format!("value {} {}", compare.label(), formula1),
            CfRule::Text { test, text } => {
                let t = match test {
                    TextTest::Contains => "contains",
                    TextTest::NotContains => "does not contain",
                    TextTest::BeginsWith => "begins with",
                    TextTest::EndsWith => "ends with",
                };
                format!("text {} \"{}\"", t, text)
            }
            CfRule::Blanks(true) => "blank".into(),
            CfRule::Blanks(false) => "not blank".into(),
            CfRule::Errors(true) => "errors".into(),
            CfRule::Errors(false) => "no errors".into(),
            CfRule::Top { rank, percent, bottom } => {
                format!("{} {}{}", if *bottom { "bottom" } else { "top" }, rank, if *percent { "%" } else { "" })
            }
            CfRule::Average { above, equal, std_dev } => {
                let side = if *above { "above" } else { "below" };
                match (std_dev, equal) {
                    (0, false) => format!("{} average", side),
                    (0, true) => format!("{} or equal to average", side),
                    (n, _) => format!("{} std dev {} average", n, side),
                }
            }
            CfRule::Duplicates { unique: false } => "duplicate values".into(),
            CfRule::Duplicates { unique: true } => "unique values".into(),
            CfRule::Formula(f) => format!("formula ={}", f),
            CfRule::ColorScale(stops) => format!("{}-colour scale", stops.len()),
            CfRule::DataBar { .. } => "data bar".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CondFormat {
    pub ranges: Vec<Bounds>,
    pub rule: CfRule,
    pub style: CellStyle,
    /// Later (lower-priority) rules are skipped for cells this one matches.
    pub stop_if_true: bool,
}

impl CondFormat {
    pub fn new(ranges: Vec<Bounds>, rule: CfRule, style: CellStyle) -> Self {
        CondFormat { ranges, rule, style, stop_if_true: false }
    }

    pub fn covers(&self, col: u32, row: u32) -> bool {
        self.ranges.iter().any(|b| b.contains(col, row))
    }

    pub fn anchor(&self) -> (u32, u32) {
        self.ranges.first().map_or((0, 0), |b| (b.c0, b.r0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_and_names() {
        assert!(Compare::Between.test(5.0, 10.0, 1.0));
        assert!(!Compare::NotBetween.test(5.0, 1.0, 10.0));
        assert!(Compare::GreaterOrEqual.test(3.0, 3.0, 0.0));
        for c in Compare::ALL {
            assert_eq!(Compare::parse(c.file_name()), Some(c));
        }
        assert_eq!(Compare::parse(">="), Some(Compare::GreaterOrEqual));
        for k in ValidationKind::ALL {
            assert_eq!(ValidationKind::parse(k.file_name()), Some(k));
        }
        assert_eq!(Validation::list_literal(&["Yes", "No"]), "\"Yes,No\"");
    }

    #[test]
    fn hidden_rows_merge() {
        let mut r = SheetRules::default();
        assert!(r.is_empty());
        r.filtered_rows.extend([5, 2]);
        r.hidden_rows.extend([3, 5]);
        assert_eq!(r.all_hidden_rows(), vec![2, 3, 5]);
        assert!(r.row_hidden(3) && !r.row_hidden(4));
    }
}
