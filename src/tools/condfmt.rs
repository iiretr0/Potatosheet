//! Conditional formatting: how a cell is drawn, given its sheet's rules.
//!
//! Rules that need the whole range (top 10, above average, duplicates,
//! colour scales, data bars) work from statistics gathered once per rule;
//! [`Formatter`] keeps them until the workbook changes, so drawing a screen
//! of cells does not rescan the data for every cell.

use std::collections::HashMap;

use crate::formula::ast::{Bounds, Expr};
use crate::formula::parser::parse_formula;
use crate::formula::value::Value;
use crate::model::rules::{CellStyle, CfRule, CondFormat, Rgb, ScalePoint, ScaleStop, TextTest};
use crate::model::Workbook;
use crate::tools::{first_value, rule_formula_at, value_key};

/// How conditional formatting draws one cell.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CellLook {
    pub style: CellStyle,
    /// A data bar: how much of the cell it fills (0–1) and its colour.
    pub bar: Option<(f32, Rgb)>,
}

impl CellLook {
    pub fn is_empty(&self) -> bool {
        self.style.is_empty() && self.bar.is_none()
    }
}

/// Figures about a rule's range, worked out on first use.
#[derive(Debug, Clone, Default)]
struct Stats {
    /// Numbers in the range, ascending.
    numbers: Vec<f64>,
    /// How often each value appears (duplicates rule).
    counts: HashMap<String, usize>,
    /// Parsed rule formulas.
    formulas: Vec<Option<Expr>>,
}

/// Works out cell looks for one sheet, caching per-rule statistics.
#[derive(Debug, Clone, Default)]
pub struct Formatter {
    sheet: String,
    generation: u64,
    stats: HashMap<usize, Stats>,
}

impl Formatter {
    pub fn new() -> Self {
        Formatter::default()
    }

    /// The look of (`col`, `row`) on `sheet`, or `None` when no rule applies.
    pub fn look(&mut self, wb: &Workbook, sheet: &str, col: u32, row: u32) -> Option<CellLook> {
        let rules = wb.sheet_rules(sheet)?;
        if rules.formats.is_empty() {
            return None;
        }
        if self.sheet != sheet || self.generation != wb.generation() {
            self.sheet = sheet.to_string();
            self.generation = wb.generation();
            self.stats.clear();
        }
        let value = wb.value(sheet, col, row);
        // Matching rules in priority order, until one says "stop if true".
        let mut matched: Vec<CellLook> = Vec::new();
        for (i, f) in rules.formats.iter().enumerate() {
            if !f.covers(col, row) {
                continue;
            }
            let stats = self.stats.entry(i).or_insert_with(|| gather(wb, sheet, f));
            if let Some(look) = apply(wb, sheet, f, stats, col, row, &value) {
                matched.push(look);
                if f.stop_if_true {
                    break;
                }
            }
        }
        if matched.is_empty() {
            return None;
        }
        // Lowest priority first, so higher-priority rules draw over it.
        let mut out = CellLook::default();
        for look in matched.into_iter().rev() {
            out.style.overlay(&look.style);
            if look.bar.is_some() {
                out.bar = look.bar;
            }
        }
        (!out.is_empty()).then_some(out)
    }
}

fn gather(wb: &Workbook, sheet: &str, f: &CondFormat) -> Stats {
    let mut stats = Stats::default();
    let needs_values = matches!(
        f.rule,
        CfRule::Top { .. } | CfRule::Average { .. } | CfRule::Duplicates { .. } | CfRule::ColorScale(_) | CfRule::DataBar { .. }
    );
    if needs_values {
        for b in &f.ranges {
            for (c, r) in wb.filled_cells(sheet, clip(wb, sheet, *b)) {
                let v = wb.value(sheet, c, r);
                if let Value::Number(n) = v {
                    stats.numbers.push(n);
                }
                if matches!(f.rule, CfRule::Duplicates { .. }) && !v.is_empty() {
                    *stats.counts.entry(value_key(&v)).or_insert(0) += 1;
                }
            }
        }
        stats.numbers.sort_by(f64::total_cmp);
    }
    let parse = |s: &str| parse_formula(s.trim().trim_start_matches('=')).ok();
    stats.formulas = match &f.rule {
        CfRule::CellValue { formula1, formula2, .. } => vec![parse(formula1), parse(formula2)],
        CfRule::Formula(src) => vec![parse(src)],
        _ => Vec::new(),
    };
    stats
}

/// Whole-column rules only need the rows that hold data.
fn clip(wb: &Workbook, sheet: &str, b: Bounds) -> Bounds {
    match wb.used_extent(sheet) {
        Some((c, r)) => Bounds { c1: b.c1.min(c.max(b.c0)), r1: b.r1.min(r.max(b.r0)), ..b },
        None => Bounds::cell(b.c0, b.r0),
    }
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => Some(*n),
        _ => None,
    }
}

fn apply(wb: &Workbook, sheet: &str, f: &CondFormat, stats: &Stats, col: u32, row: u32, value: &Value) -> Option<CellLook> {
    let styled = |yes: bool| yes.then_some(CellLook { style: f.style, bar: None });
    match &f.rule {
        CfRule::CellValue { compare, .. } => {
            let limit = |i: usize| -> Option<Value> {
                let e = stats.formulas.get(i)?.as_ref()?;
                Some(first_value(&rule_formula_at(wb, sheet, f.anchor(), col, row, e, None)))
            };
            if value.is_empty() {
                return None;
            }
            let a = limit(0)?;
            let b = if compare.needs_two() { limit(1)? } else { a.clone() };
            let hit = match (value, &a, &b) {
                (Value::Number(x), Value::Number(a), Value::Number(b)) => compare.test(*x, *a, *b),
                (Value::Text(x), Value::Text(a), Value::Text(b)) => {
                    // Text compares in sort order: map to positions around the limits.
                    let (x, a, b) = (x.to_lowercase(), a.to_lowercase(), b.to_lowercase());
                    let pos = |s: &str| -> f64 {
                        match s.cmp(&x) {
                            std::cmp::Ordering::Less => -1.0,
                            std::cmp::Ordering::Equal => 0.0,
                            std::cmp::Ordering::Greater => 1.0,
                        }
                    };
                    compare.test(0.0, pos(&a), pos(&b))
                }
                _ => false,
            };
            styled(hit)
        }
        CfRule::Text { test, text } => {
            if value.is_empty() {
                return styled(*test == TextTest::NotContains);
            }
            let (s, t) = (value.display().to_lowercase(), text.to_lowercase());
            styled(match test {
                TextTest::Contains => s.contains(&t),
                TextTest::NotContains => !s.contains(&t),
                TextTest::BeginsWith => s.starts_with(&t),
                TextTest::EndsWith => s.ends_with(&t),
            })
        }
        CfRule::Blanks(want) => styled((value.is_empty() || matches!(value, Value::Text(s) if s.trim().is_empty())) == *want),
        CfRule::Errors(want) => styled(matches!(value, Value::Error(_)) == *want),
        CfRule::Top { rank, percent, bottom } => {
            let x = number(value)?;
            let nums = &stats.numbers;
            if nums.is_empty() {
                return None;
            }
            let n = if *percent { (nums.len() as f64 * f64::from(*rank) / 100.0).floor() as usize } else { *rank as usize };
            let n = n.clamp(1, nums.len());
            styled(if *bottom { x <= nums[n - 1] } else { x >= nums[nums.len() - n] })
        }
        CfRule::Average { above, equal, std_dev } => {
            let x = number(value)?;
            let nums = &stats.numbers;
            if nums.is_empty() {
                return None;
            }
            let mean = nums.iter().sum::<f64>() / nums.len() as f64;
            let sd = if nums.len() > 1 {
                (nums.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (nums.len() - 1) as f64).sqrt()
            } else {
                0.0
            };
            let edge = mean + if *above { 1.0 } else { -1.0 } * f64::from(*std_dev) * sd;
            styled(match (above, equal) {
                (true, true) => x >= edge,
                (true, false) => x > edge,
                (false, true) => x <= edge,
                (false, false) => x < edge,
            })
        }
        CfRule::Duplicates { unique } => {
            if value.is_empty() {
                return None;
            }
            let n = stats.counts.get(&value_key(value)).copied().unwrap_or(0);
            styled(if *unique { n == 1 } else { n > 1 })
        }
        CfRule::Formula(_) => {
            let e = stats.formulas.first()?.as_ref()?;
            let v = first_value(&rule_formula_at(wb, sheet, f.anchor(), col, row, e, None));
            styled(matches!(v, Value::Bool(true)) || matches!(v, Value::Number(n) if n != 0.0))
        }
        CfRule::ColorScale(stops) => {
            let x = number(value)?;
            let points: Vec<(f64, Rgb)> = stops.iter().map(|s| (point(&stats.numbers, s.point), s.color)).collect();
            let fill = scale_color(x, &points)?;
            Some(CellLook { style: CellStyle { fill: Some(fill), ..CellStyle::default() }, bar: None })
        }
        CfRule::DataBar { color, min, max } => {
            let x = number(value)?;
            let (lo, hi) = (point(&stats.numbers, *min), point(&stats.numbers, *max));
            let frac = if hi > lo { ((x - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 1.0 };
            // Excel draws even the smallest value as a short bar.
            Some(CellLook { style: CellStyle::default(), bar: Some((0.1 + 0.9 * frac as f32, *color)) })
        }
    }
}

/// The number a scale point stands for, over the range's numbers (ascending).
fn point(nums: &[f64], p: ScalePoint) -> f64 {
    let (lo, hi) = (nums.first().copied().unwrap_or(0.0), nums.last().copied().unwrap_or(0.0));
    match p {
        ScalePoint::Min => lo,
        ScalePoint::Max => hi,
        ScalePoint::Number(n) => n,
        ScalePoint::Percent(p) => lo + (hi - lo) * p / 100.0,
        ScalePoint::Percentile(p) => {
            if nums.is_empty() {
                return 0.0;
            }
            let k = (p / 100.0).clamp(0.0, 1.0) * (nums.len() - 1) as f64;
            let (i, f) = (k.floor() as usize, k.fract());
            nums[i] + (nums[(i + 1).min(nums.len() - 1)] - nums[i]) * f
        }
    }
}

/// Blend along the stops (sorted by value).
fn scale_color(x: f64, points: &[(f64, Rgb)]) -> Option<Rgb> {
    let first = points.first()?;
    if x <= first.0 {
        return Some(first.1);
    }
    for w in points.windows(2) {
        let ((a, ca), (b, cb)) = (w[0], w[1]);
        if x <= b {
            let t = if b > a { (x - a) / (b - a) } else { 1.0 };
            let mix = |i: usize| (f64::from(ca[i]) + (f64::from(cb[i]) - f64::from(ca[i])) * t).round() as u8;
            return Some([mix(0), mix(1), mix(2)]);
        }
    }
    points.last().map(|p| p.1)
}

/// Excel's default scales.
pub fn preset_scale(name: &str) -> Option<Vec<ScaleStop>> {
    let red = [0xF8, 0x69, 0x6B];
    let yellow = [0xFF, 0xEB, 0x84];
    let green = [0x63, 0xBE, 0x7B];
    let white = [0xFF, 0xFF, 0xFF];
    let stop = |point, color| ScaleStop { point, color };
    let mid = ScalePoint::Percentile(50.0);
    Some(match name.trim().to_ascii_lowercase().replace([' ', '-', '_'], "").as_str() {
        "greenyellowred" | "gyr" => vec![stop(ScalePoint::Min, red), stop(mid, yellow), stop(ScalePoint::Max, green)],
        "redyellowgreen" | "ryg" => vec![stop(ScalePoint::Min, green), stop(mid, yellow), stop(ScalePoint::Max, red)],
        "whitegreen" | "wg" => vec![stop(ScalePoint::Min, white), stop(ScalePoint::Max, green)],
        "whitered" | "wr" => vec![stop(ScalePoint::Min, white), stop(ScalePoint::Max, red)],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::rules::{CellStyle, Compare};
    use crate::tools::testing::*;

    fn add(wb: &mut Workbook, range: &str, rule: CfRule, style: CellStyle) {
        let mut rules = wb.sheet_rules("Sheet1").unwrap().clone();
        rules.formats.push(CondFormat::new(vec![b(range)], rule, style));
        wb.set_sheet_rules("Sheet1", rules).unwrap();
    }

    fn fill(f: &mut Formatter, wb: &Workbook, col: u32, row: u32) -> Option<Rgb> {
        f.look(wb, "Sheet1", col, row).and_then(|l| l.style.fill)
    }

    #[test]
    fn value_text_and_formula_rules() {
        let mut wb = sheet(&[&["5", "apple", "x"], &["15", "Pear", "y"], &["25", "", "x"], &["=1/0", "grape", "z"]]);
        let red = CellStyle::preset("red").unwrap();
        let green = CellStyle::preset("green").unwrap();
        add(&mut wb, "A1:A4", CfRule::CellValue { compare: Compare::Between, formula1: "10".into(), formula2: "20".into() }, red);
        add(&mut wb, "B1:B4", CfRule::Text { test: TextTest::Contains, text: "AP".into() }, red);
        add(&mut wb, "C1:C4", CfRule::Formula("$C1=\"x\"".into()), green);
        add(&mut wb, "A1:A4", CfRule::Errors(true), green);
        let mut f = Formatter::new();
        assert_eq!(fill(&mut f, &wb, 0, 0), None);
        assert_eq!(fill(&mut f, &wb, 0, 1), red.fill);
        assert_eq!(fill(&mut f, &wb, 0, 3), green.fill);
        assert_eq!(fill(&mut f, &wb, 1, 0), red.fill);
        assert_eq!(fill(&mut f, &wb, 1, 3), red.fill, "grApe");
        assert_eq!(fill(&mut f, &wb, 1, 1), None);
        assert_eq!(fill(&mut f, &wb, 2, 2), green.fill);
        assert_eq!(fill(&mut f, &wb, 2, 1), None);
        // Edits are picked up.
        wb.set_cell_text("Sheet1", 0, 0, "12").unwrap();
        assert_eq!(fill(&mut f, &wb, 0, 0), red.fill);
    }

    #[test]
    fn range_rules_and_priority() {
        let mut wb = sheet(&[&["1"], &["9"], &["5"], &["9"], &["3"]]);
        let red = CellStyle::preset("red").unwrap();
        let bold = CellStyle::preset("bold").unwrap();
        add(&mut wb, "A1:A5", CfRule::Top { rank: 2, percent: false, bottom: false }, red);
        add(&mut wb, "A1:A5", CfRule::Duplicates { unique: false }, bold);
        let mut f = Formatter::new();
        let look = f.look(&wb, "Sheet1", 0, 1).unwrap();
        assert_eq!(look.style.fill, red.fill);
        assert!(look.style.bold, "both rules apply");
        assert!(f.look(&wb, "Sheet1", 0, 0).is_none());

        // Stop if true leaves lower rules out.
        let mut rules = wb.sheet_rules("Sheet1").unwrap().clone();
        rules.formats[0].stop_if_true = true;
        wb.set_sheet_rules("Sheet1", rules).unwrap();
        assert!(!f.look(&wb, "Sheet1", 0, 1).unwrap().style.bold);

        let mut wb = sheet(&[&["1"], &["9"], &["5"], &["9"], &["3"]]);
        add(&mut wb, "A1:A5", CfRule::Average { above: true, equal: false, std_dev: 0 }, red);
        let mut f = Formatter::new();
        assert!(f.look(&wb, "Sheet1", 0, 1).is_some());
        assert!(f.look(&wb, "Sheet1", 0, 2).is_none(), "5 is not above 5.4");
    }

    #[test]
    fn scales_and_bars() {
        let mut wb = sheet(&[&["0"], &["50"], &["100"], &["text"]]);
        let stops = vec![
            ScaleStop { point: ScalePoint::Min, color: [0, 0, 0] },
            ScaleStop { point: ScalePoint::Max, color: [200, 100, 50] },
        ];
        add(&mut wb, "A1:A4", CfRule::ColorScale(stops), CellStyle::default());
        add(&mut wb, "A1:A4", CfRule::DataBar { color: [1, 2, 3], min: ScalePoint::Min, max: ScalePoint::Max }, CellStyle::default());
        let mut f = Formatter::new();
        assert_eq!(fill(&mut f, &wb, 0, 1), Some([100, 50, 25]));
        assert_eq!(fill(&mut f, &wb, 0, 2), Some([200, 100, 50]));
        assert_eq!(f.look(&wb, "Sheet1", 0, 2).unwrap().bar, Some((1.0, [1, 2, 3])));
        assert_eq!(f.look(&wb, "Sheet1", 0, 0).unwrap().bar.unwrap().0, 0.1);
        assert!(f.look(&wb, "Sheet1", 0, 3).is_none());
        assert_eq!(point(&[1.0, 2.0, 3.0, 4.0], ScalePoint::Percentile(50.0)), 2.5);
        assert!(preset_scale("green-yellow-red").is_some());
    }
}
