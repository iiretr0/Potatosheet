//! Precedents, dependents and the origin of errors.

use std::collections::HashSet;

use crate::formula::ast::Bounds;
use crate::formula::value::{ErrorKind, Value};
use crate::model::address::cell_name;
use crate::model::Workbook;

/// A cell somewhere in the workbook.
pub type Place = (String, u32, u32);

/// What a cell reads and what reads it, `levels` steps out.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Trace {
    /// Areas read, with the level they were found at (1 = read directly).
    pub precedents: Vec<(String, Bounds, u32)>,
    /// Cells reading it, with their level.
    pub dependents: Vec<(String, u32, u32, u32)>,
    /// One arrow per reference found: from an area to the formula cell
    /// that reads it.
    pub arrows: Vec<Arrow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Arrow {
    pub from: (String, Bounds),
    pub to: Place,
}

/// Most cells a trace collects, so tracing a huge model stays quick.
const MAX_TRACED: usize = 2000;

/// Trace from a cell: `back` levels of what it reads, `forward` levels of
/// what reads it (0 = none).
fn arrow(out: &mut Trace, from: (String, Bounds), to: Place) {
    let a = Arrow { from, to };
    if out.arrows.len() < MAX_TRACED && !out.arrows.contains(&a) {
        out.arrows.push(a);
    }
}

pub fn trace(wb: &Workbook, sheet: &str, col: u32, row: u32, back: u32, forward: u32) -> Trace {
    let mut out = Trace::default();
    // Precedents: each level reads the formula cells inside the last level's areas.
    let mut frontier: Vec<Place> = vec![(sheet.to_string(), col, row)];
    let mut seen_areas: HashSet<(String, Bounds)> = HashSet::new();
    let mut seen_cells: HashSet<Place> = frontier.iter().cloned().collect();
    for level in 1..=back {
        let mut next = Vec::new();
        for (s, c, r) in &frontier {
            for (ps, b) in wb.precedents_of(s, *c, *r) {
                if out.precedents.len() >= MAX_TRACED {
                    continue;
                }
                arrow(&mut out, (ps.clone(), b), (s.clone(), *c, *r));
                if !seen_areas.insert((ps.clone(), b)) {
                    continue;
                }
                out.precedents.push((ps.clone(), b, level));
                for (fc, fr) in wb.filled_cells(&ps, b) {
                    if wb.input(&ps, fc, fr).is_formula() && seen_cells.insert((ps.clone(), fc, fr)) {
                        next.push((ps.clone(), fc, fr));
                    }
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    // Dependents.
    let mut frontier: Vec<Place> = vec![(sheet.to_string(), col, row)];
    let mut seen: HashSet<Place> = frontier.iter().cloned().collect();
    for level in 1..=forward {
        let mut next = Vec::new();
        for (s, c, r) in &frontier {
            for d in wb.dependents_of(s, *c, *r) {
                if out.dependents.len() < MAX_TRACED {
                    arrow(&mut out, (s.clone(), Bounds::cell(*c, *r)), d.clone());
                }
                if out.dependents.len() < MAX_TRACED && seen.insert(d.clone()) {
                    out.dependents.push((d.0.clone(), d.1, d.2, level));
                    next.push(d);
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    out
}

/// Where an error shown in a cell starts.
#[derive(Debug, Clone, PartialEq)]
pub struct ErrorOrigin {
    pub error: ErrorKind,
    /// From the cell asked about to the cell the error starts in.
    pub path: Vec<Place>,
}

impl ErrorOrigin {
    pub fn origin(&self) -> &Place {
        self.path.last().expect("a path has at least the starting cell")
    }

    /// A sentence for the status bar.
    pub fn explain(&self, wb: &Workbook, from_sheet: &str) -> String {
        let name = |p: &Place| {
            if p.0 == from_sheet { cell_name(p.1, p.2) } else { format!("{}!{}", p.0, cell_name(p.1, p.2)) }
        };
        let (s, c, r) = self.origin();
        let input = wb.input(s, *c, *r);
        let what = match input.as_formula() {
            Some(f) => match f.error() {
                Some(e) => format!("its formula does not work: {}", e),
                None => format!("={} gives {}: {}", f.source(), self.error.code(), self.error.description()),
            },
            None => format!("it holds {} itself", self.error.code()),
        };
        if self.path.len() == 1 {
            return format!("{} starts here: {}", self.error.code(), what);
        }
        let route: Vec<String> = self.path.iter().map(name).collect();
        format!("{} comes from {}: {} (via {})", self.error.code(), name(self.origin()), what, route.join(" ← "))
    }
}

/// Follow an error back through the cells it came from. `None` when the
/// cell shows no error.
pub fn error_origin(wb: &Workbook, sheet: &str, col: u32, row: u32) -> Option<ErrorOrigin> {
    let Value::Error(first) = wb.value(sheet, col, row) else { return None };
    let mut here: Place = (sheet.to_string(), col, row);
    let mut path = vec![here.clone()];
    let mut seen: HashSet<Place> = path.iter().cloned().collect();
    loop {
        // A spilled cell's error belongs to the formula that spills it.
        if let Some((ac, ar)) = wb.spill_anchor(&here.0, here.1, here.2).filter(|&a| a != (here.1, here.2)) {
            let anchor = (here.0.clone(), ac, ar);
            if seen.insert(anchor.clone()) {
                path.push(anchor.clone());
                here = anchor;
                continue;
            }
        }
        let current = match wb.value(&here.0, here.1, here.2) {
            Value::Error(e) => e,
            _ => first,
        };
        // An error among what this cell reads; the same kind is the likelier cause.
        let mut candidates: Vec<(Place, ErrorKind)> = Vec::new();
        for (ps, b) in wb.precedents_of(&here.0, here.1, here.2) {
            for (c, r) in wb.filled_cells(&ps, b) {
                if let Value::Error(e) = wb.value(&ps, c, r) {
                    candidates.push(((ps.clone(), c, r), e));
                }
                if candidates.len() > 64 {
                    break;
                }
            }
        }
        let next = candidates
            .iter()
            .filter(|(p, _)| !seen.contains(p))
            .find(|(_, e)| *e == current)
            .or_else(|| candidates.iter().find(|(p, _)| !seen.contains(p)));
        match next {
            Some((p, _)) => {
                seen.insert(p.clone());
                path.push(p.clone());
                here = p.clone();
            }
            None => break,
        }
    }
    let (s, c, r) = path.last().expect("not empty");
    let error = match wb.value(s, *c, *r) {
        Value::Error(e) => e,
        _ => first,
    };
    Some(ErrorOrigin { error, path })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::testing::sheet;

    #[test]
    fn traces_both_ways() {
        let wb = sheet(&[&["1", "2", "=A1+B1", "=SUM(A1:C1)*2", "=D1"]]);
        let t = trace(&wb, "Sheet1", 3, 0, 1, 1);
        assert_eq!(t.precedents, vec![("Sheet1".to_string(), Bounds { c0: 0, r0: 0, c1: 2, r1: 0 }, 1)]);
        assert_eq!(t.dependents, vec![("Sheet1".to_string(), 4, 0, 1)]);
        let t = trace(&wb, "Sheet1", 4, 0, 3, 0);
        assert!(t.precedents.iter().any(|(_, b, level)| *b == Bounds::cell(0, 0) && *level == 3));
        // E1 ← D1 ← A1:C1 ← (C1 reads A1 and B1): every reference is an arrow.
        let ends: Vec<(Bounds, (u32, u32))> = t.arrows.iter().map(|a| (a.from.1, (a.to.1, a.to.2))).collect();
        assert_eq!(
            ends,
            vec![(Bounds::cell(3, 0), (4, 0)), (Bounds { c0: 0, r0: 0, c1: 2, r1: 0 }, (3, 0)), (Bounds::cell(0, 0), (2, 0)), (Bounds::cell(1, 0), (2, 0))]
        );
        let t = trace(&wb, "Sheet1", 0, 0, 0, 5);
        assert_eq!(t.dependents.iter().map(|d| (d.1, d.3)).collect::<Vec<_>>(), vec![(2, 1), (3, 1), (4, 2)]);
    }

    #[test]
    fn finds_where_errors_start() {
        let wb = sheet(&[&["0", "=10/A1", "=B1+1", "=SUM(B1:C1)", "=NA()", "=E1"]]);
        let o = error_origin(&wb, "Sheet1", 3, 0).unwrap();
        assert_eq!(o.origin(), &("Sheet1".to_string(), 1, 0));
        assert_eq!(o.error, ErrorKind::Div0);
        let text = o.explain(&wb, "Sheet1");
        assert!(text.starts_with("#DIV/0! comes from B1: =10/A1 gives #DIV/0!"), "{}", text);
        assert!(text.contains("D1 ← B1") || text.contains("D1 ← C1 ← B1"), "{}", text);
        let o = error_origin(&wb, "Sheet1", 5, 0).unwrap();
        assert_eq!(o.origin(), &("Sheet1".to_string(), 4, 0));
        assert!(o.explain(&wb, "Sheet1").contains("=NA() gives #N/A"), "{}", o.explain(&wb, "Sheet1"));
        assert_eq!(error_origin(&wb, "Sheet1", 0, 0), None);
        let own = error_origin(&wb, "Sheet1", 1, 0).unwrap();
        assert!(own.explain(&wb, "Sheet1").starts_with("#DIV/0! starts here"));
    }
}
