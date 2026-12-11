//! Charts: what a chart shows (its kind, title and series, as cell ranges)
//! and the numbers it plots, read from the workbook when it is drawn.
//!
//! A chart made in PotatoSheet floats over the cells like a picture (see
//! [`crate::model::Picture::chart`]), so it moves, resizes and undoes the
//! same way, and is saved as a real Excel chart.

use crate::formula::ast::Bounds;
use crate::formula::eval::Outcome;
use crate::formula::value::Value;
use crate::model::address::cell_name;
use crate::model::Workbook;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChartKind {
    #[default]
    Column,
    Bar,
    Line,
    Area,
    Pie,
    Scatter,
}

impl ChartKind {
    pub const ALL: [ChartKind; 6] = [ChartKind::Column, ChartKind::Bar, ChartKind::Line, ChartKind::Area, ChartKind::Pie, ChartKind::Scatter];

    pub fn label(self) -> &'static str {
        match self {
            ChartKind::Column => "Column",
            ChartKind::Bar => "Bar",
            ChartKind::Line => "Line",
            ChartKind::Area => "Area",
            ChartKind::Pie => "Pie",
            ChartKind::Scatter => "Scatter",
        }
    }
}

/// One series: its values, the labels along the axis (or the x values of a
/// scatter chart) and its name. References are sheet-qualified formula
/// text such as `Data!$B$2:$B$9`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChartSeries {
    /// A reference to the cell holding the name, or `None`.
    pub name_ref: Option<String>,
    /// The name when there is no reference (or as last read).
    pub name: String,
    pub categories: Option<String>,
    pub values: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChartSpec {
    pub kind: ChartKind,
    pub title: Option<String>,
    pub series: Vec<ChartSeries>,
    /// Columns, bars and areas stacked on each other.
    pub stacked: bool,
    pub legend: bool,
}

/// The numbers and labels of one series, ready to draw.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SeriesData {
    pub name: String,
    pub labels: Vec<String>,
    /// `None` for blank or non-numeric cells (gaps).
    pub values: Vec<Option<f64>>,
    /// Scatter charts: the x value of each point.
    pub xs: Vec<Option<f64>>,
}

/// `name` as written before `!` in a formula.
pub fn sheet_prefix(name: &str) -> String {
    let plain = !name.is_empty()
        && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && crate::model::address::parse_a1(&name.to_ascii_uppercase()).is_none();
    if plain { format!("{}!", name) } else { format!("'{}'!", name.replace('\'', "''")) }
}

/// `Sheet!$A$1:$B$2` for an area.
pub fn range_ref(sheet: &str, b: Bounds) -> String {
    let abs = |c: u32, r: u32| {
        let name = cell_name(c, r);
        let split = name.find(|ch: char| ch.is_ascii_digit()).unwrap_or(name.len());
        format!("${}${}", &name[..split], &name[split..])
    };
    if b.area() == 1 {
        format!("{}{}", sheet_prefix(sheet), abs(b.c0, b.r0))
    } else {
        format!("{}{}:{}", sheet_prefix(sheet), abs(b.c0, b.r0), abs(b.c1, b.r1))
    }
}

/// The values a reference stands for, in reading order. Blank cells stay
/// blank (gaps in the chart).
fn read_ref(wb: &Workbook, reference: &str) -> Vec<Value> {
    if let Some((sheet, area)) = reference.rsplit_once('!') {
        let sheet = sheet.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).map_or(sheet.to_string(), |s| s.replace("''", "'"));
        if let (true, Some(b)) = (wb.has_sheet(&sheet), parse_area(area)) {
            // Whole columns and rows stop at the used area.
            let (max_c, max_r) = wb.used_extent(&sheet).unwrap_or((0, 0));
            let b = Bounds { c1: b.c1.min(max_c.max(b.c0)), r1: b.r1.min(max_r.max(b.r0)), ..b };
            return (b.r0..=b.r1).flat_map(|r| (b.c0..=b.c1).map(move |c| (c, r))).map(|(c, r)| wb.value(&sheet, c, r)).collect();
        }
    }
    let Some(sheet) = wb.sheet_names().into_iter().next() else { return Vec::new() };
    match wb.evaluate_at(&sheet, 0, 0, reference) {
        Ok(Outcome::Array(a)) => a.values().to_vec(),
        Ok(Outcome::Value(v)) => vec![v],
        Err(_) => Vec::new(),
    }
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) if n.is_finite() => Some(*n),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        _ => None,
    }
}

impl ChartSpec {
    /// What each series plots now.
    pub fn data(&self, wb: &Workbook) -> Vec<SeriesData> {
        self.series
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let values: Vec<Value> = read_ref(wb, &s.values);
                let cats: Vec<Value> = s.categories.as_deref().map(|c| read_ref(wb, c)).unwrap_or_default();
                let name = s
                    .name_ref
                    .as_deref()
                    .and_then(|r| read_ref(wb, r).into_iter().next())
                    .map(|v| v.display())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| if s.name.is_empty() { format!("Series {}", i + 1) } else { s.name.clone() });
                let labels = (0..values.len())
                    .map(|k| cats.get(k).map(Value::display).unwrap_or_else(|| (k + 1).to_string()))
                    .collect();
                let xs = (0..values.len()).map(|k| cats.get(k).and_then(number).or(Some((k + 1) as f64))).collect();
                SeriesData { name, labels, values: values.iter().map(number).collect(), xs }
            })
            .collect()
    }

    /// Make the chart consistent with its kind: a pie shows one series, and
    /// only columns, bars and areas stack.
    pub fn tidy(&mut self) {
        if self.kind == ChartKind::Pie {
            self.series.truncate(1);
        }
        self.stacked &= matches!(self.kind, ChartKind::Column | ChartKind::Bar | ChartKind::Area);
    }

    /// Rename a sheet in every reference.
    pub fn rename_sheet(&mut self, old: &str, new: &str) {
        let fix = |r: &mut String| *r = crate::model::kept::rename_in_formula(r, old, new);
        for s in &mut self.series {
            fix(&mut s.values);
            if let Some(c) = s.categories.as_mut() {
                fix(c);
            }
            if let Some(n) = s.name_ref.as_mut() {
                fix(n);
            }
        }
    }

    /// The area the chart's references cover on `sheet`, if they are all
    /// there (for showing and editing as one range).
    pub fn source_range(&self) -> Option<String> {
        let first = self.series.first()?;
        let all: Vec<&str> = self
            .series
            .iter()
            .flat_map(|s| [Some(s.values.as_str()), s.categories.as_deref(), s.name_ref.as_deref()])
            .flatten()
            .collect();
        let sheet_of = |r: &str| r.rsplit_once('!').map(|(s, _)| s.to_string());
        let sheet = sheet_of(&first.values)?;
        let mut b: Option<Bounds> = None;
        for r in all {
            if sheet_of(r).as_deref() != Some(sheet.as_str()) {
                return None;
            }
            let area = parse_area(r.rsplit_once('!')?.1)?;
            b = Some(match b {
                None => area,
                Some(x) => Bounds { c0: x.c0.min(area.c0), r0: x.r0.min(area.r0), c1: x.c1.max(area.c1), r1: x.r1.max(area.r1) },
            });
        }
        let b = b?;
        let name = sheet.trim_end_matches('!');
        let name = name.strip_prefix('\'').and_then(|n| n.strip_suffix('\'')).map_or(name.to_string(), |n| n.replace("''", "'"));
        Some(range_ref(&name, b))
    }
}

/// `$A$1:$B$9` or `A1` → bounds.
pub fn parse_area(s: &str) -> Option<Bounds> {
    let cell = |t: &str| crate::model::address::parse_a1(&t.replace('$', "").to_ascii_uppercase()).map(|a| (a.col, a.row));
    let (a, b) = match s.split_once(':') {
        Some((a, b)) => (cell(a)?, cell(b)?),
        None => {
            let a = cell(s)?;
            (a, a)
        }
    };
    Some(Bounds { c0: a.0.min(b.0), r0: a.1.min(b.1), c1: a.0.max(b.0), r1: a.1.max(b.1) })
}

/// A chart of the block `b` on `sheet`, laid out the way Excel guesses:
/// a first row of text holds series names, a first column of text (or any
/// first column for scatter charts) holds the labels, and each other
/// column is a series.
pub fn guess_chart(wb: &Workbook, sheet: &str, b: Bounds, kind: ChartKind) -> Result<ChartSpec, String> {
    let is_text = |c: u32, r: u32| matches!(wb.value(sheet, c, r), Value::Text(_));
    let is_blank = |c: u32, r: u32| matches!(wb.value(sheet, c, r), Value::Empty);
    let header = b.r1 > b.r0 && (b.c0..=b.c1).any(|c| is_text(c, b.r0)) && !(b.c0..=b.c1).all(|c| is_blank(c, b.r0 + 1));
    let first_data = if header { b.r0 + 1 } else { b.r0 };
    let label_col = b.c1 > b.c0
        && (kind == ChartKind::Scatter || (first_data..=b.r1).any(|r| is_text(b.c0, r)) || (header && is_blank(b.c0, b.r0)));
    let first_series = if label_col { b.c0 + 1 } else { b.c0 };
    if first_series > b.c1 || first_data > b.r1 {
        return Err("Select some numbers to chart (with their labels, if any)".into());
    }
    let has_numbers = (first_series..=b.c1).any(|c| (first_data..=b.r1).any(|r| number(&wb.value(sheet, c, r)).is_some()));
    if !has_numbers {
        return Err("There are no numbers in the selection to chart".into());
    }
    let categories = label_col.then(|| range_ref(sheet, Bounds { c0: b.c0, r0: first_data, c1: b.c0, r1: b.r1 }));
    let series = (first_series..=b.c1)
        .map(|c| ChartSeries {
            name_ref: header.then(|| range_ref(sheet, Bounds { c0: c, r0: b.r0, c1: c, r1: b.r0 })),
            name: String::new(),
            categories: categories.clone(),
            values: range_ref(sheet, Bounds { c0: c, r0: first_data, c1: c, r1: b.r1 }),
        })
        .collect::<Vec<_>>();
    let title = if series.len() == 1 {
        series[0].name_ref.as_deref().and_then(|r| read_ref(wb, r).into_iter().next()).map(|v| v.display()).filter(|t| !t.is_empty())
    } else {
        None
    };
    let mut spec = ChartSpec { kind, title, legend: series.len() > 1 || kind == ChartKind::Pie, series, stacked: false };
    spec.tidy();
    Ok(spec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CellInput;

    fn sales() -> Workbook {
        let mut wb = Workbook::new();
        wb.rename_sheet("Sheet1", "My Data").unwrap();
        let rows: [[&str; 3]; 4] = [["Quarter", "North", "South"], ["Q1", "10", "7"], ["Q2", "12", ""], ["Q3", "=B2+B3", "9"]];
        for (r, row) in rows.iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                if !v.is_empty() {
                    wb.set_cell("My Data", c as u32, r as u32, CellInput::parse(v)).unwrap();
                }
            }
        }
        wb
    }

    #[test]
    fn guesses_headers_labels_and_series() {
        let wb = sales();
        let spec = guess_chart(&wb, "My Data", Bounds { c0: 0, r0: 0, c1: 2, r1: 3 }, ChartKind::Column).unwrap();
        assert_eq!(spec.series.len(), 2);
        assert_eq!(spec.series[0].values, "'My Data'!$B$2:$B$4");
        assert_eq!(spec.series[0].categories.as_deref(), Some("'My Data'!$A$2:$A$4"));
        assert_eq!(spec.series[1].name_ref.as_deref(), Some("'My Data'!$C$1"));
        assert!(spec.legend);
        let data = spec.data(&wb);
        assert_eq!(data[0].name, "North");
        assert_eq!(data[0].labels, vec!["Q1", "Q2", "Q3"]);
        assert_eq!(data[0].values, vec![Some(10.0), Some(12.0), Some(22.0)]);
        assert_eq!(data[1].values, vec![Some(7.0), None, Some(9.0)], "blank cells are gaps");
        assert_eq!(spec.source_range().as_deref(), Some("'My Data'!$A$1:$C$4"));

        let one = guess_chart(&wb, "My Data", Bounds { c0: 1, r0: 0, c1: 1, r1: 3 }, ChartKind::Pie).unwrap();
        assert_eq!(one.title.as_deref(), Some("North"));
        assert_eq!(one.series[0].categories, None);
        assert!(guess_chart(&wb, "My Data", Bounds { c0: 0, r0: 0, c1: 0, r1: 3 }, ChartKind::Line).is_err());
    }

    #[test]
    fn follows_renamed_sheets() {
        let mut wb = sales();
        let mut spec = guess_chart(&wb, "My Data", Bounds { c0: 0, r0: 0, c1: 1, r1: 3 }, ChartKind::Line).unwrap();
        wb.rename_sheet("My Data", "Sales").unwrap();
        spec.rename_sheet("My Data", "Sales");
        assert_eq!(spec.series[0].values, "Sales!$B$2:$B$4");
        assert_eq!(spec.data(&wb)[0].values[2], Some(22.0));
    }
}
