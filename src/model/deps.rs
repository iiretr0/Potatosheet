//! Dependency graph between cells, and recalculation planning.
//!
//! For every formula cell the graph stores what it reads (its precedents).
//! The reverse direction, "who reads this cell?", is answered from two indexes:
//!
//! * single-cell references: a map from the cell to the formulas reading it;
//! * ranges: bucketed by (sheet, column), so a lookup only checks ranges that
//!   cover that column. Ranges wider than [`WIDE_COLUMNS`] go into one list
//!   that every lookup scans (they are rare).
//!
//! Planning never recurses, so a 100,000-row running total cannot overflow
//! the stack.

use std::collections::VecDeque;

use crate::model::fasthash::{FastMap as HashMap, FastSet as HashSet};

use crate::formula::ast::Bounds;

pub type SheetId = u32;

/// A cell anywhere in the workbook. Ordered by sheet, then row, then column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CellKey {
    pub sheet: SheetId,
    pub row: u32,
    pub col: u32,
}

impl CellKey {
    pub fn new(sheet: SheetId, col: u32, row: u32) -> Self {
        CellKey { sheet, row, col }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Cell(CellKey),
    Area(SheetId, Bounds),
}

/// Ranges spanning more columns than this are indexed in a single list.
pub const WIDE_COLUMNS: u32 = 64;

#[derive(Debug, Clone, Default)]
pub struct DepGraph {
    precedents: HashMap<CellKey, Vec<Target>>,
    cell_readers: HashMap<CellKey, Vec<CellKey>>,
    column_readers: HashMap<(SheetId, u32), Vec<(Bounds, CellKey)>>,
    wide_readers: Vec<(SheetId, Bounds, CellKey)>,
}

/// The order to recalculate a set of cells in.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// Cells to evaluate, each after everything it reads.
    pub order: Vec<CellKey>,
    /// Cells that are part of a circular reference.
    pub cyclic: Vec<CellKey>,
}

impl DepGraph {
    pub fn clear(&mut self) {
        *self = DepGraph::default();
    }

    pub fn precedents(&self, cell: CellKey) -> &[Target] {
        self.precedents.get(&cell).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Replace what `cell` reads.
    pub fn set_precedents(&mut self, cell: CellKey, targets: Vec<Target>) {
        self.remove(cell);
        for t in &targets {
            match *t {
                Target::Cell(k) => self.cell_readers.entry(k).or_default().push(cell),
                Target::Area(sheet, b) if b.width() > WIDE_COLUMNS => self.wide_readers.push((sheet, b, cell)),
                Target::Area(sheet, b) => {
                    for c in b.c0..=b.c1 {
                        self.column_readers.entry((sheet, c)).or_default().push((b, cell));
                    }
                }
            }
        }
        if !targets.is_empty() {
            self.precedents.insert(cell, targets);
        }
    }

    /// Forget everything `cell` reads (it is no longer a formula).
    pub fn remove(&mut self, cell: CellKey) {
        let Some(old) = self.precedents.remove(&cell) else {
            return;
        };
        for t in old {
            match t {
                Target::Cell(k) => {
                    if let Some(readers) = self.cell_readers.get_mut(&k) {
                        readers.retain(|&d| d != cell);
                        if readers.is_empty() {
                            self.cell_readers.remove(&k);
                        }
                    }
                }
                Target::Area(_, b) if b.width() > WIDE_COLUMNS => self.wide_readers.retain(|&(_, _, d)| d != cell),
                Target::Area(sheet, b) => {
                    for c in b.c0..=b.c1 {
                        if let Some(list) = self.column_readers.get_mut(&(sheet, c)) {
                            list.retain(|&(_, d)| d != cell);
                            if list.is_empty() {
                                self.column_readers.remove(&(sheet, c));
                            }
                        }
                    }
                }
            }
        }
    }

    /// Formulas that read `cell` directly (may contain repeats).
    pub fn for_each_reader(&self, cell: CellKey, f: &mut dyn FnMut(CellKey)) {
        if let Some(readers) = self.cell_readers.get(&cell) {
            readers.iter().copied().for_each(&mut *f);
        }
        if let Some(list) = self.column_readers.get(&(cell.sheet, cell.col)) {
            for &(b, d) in list {
                if b.contains(cell.col, cell.row) {
                    f(d);
                }
            }
        }
        for &(sheet, b, d) in &self.wide_readers {
            if sheet == cell.sheet && b.contains(cell.col, cell.row) {
                f(d);
            }
        }
    }

    /// Formulas that read any cell inside `area` of `sheet` directly
    /// (used when a dynamic array's spill area changes).
    pub fn readers_of_area(&self, sheet: SheetId, area: Bounds) -> HashSet<CellKey> {
        let overlaps = |b: &Bounds| b.c0 <= area.c1 && area.c0 <= b.c1 && b.r0 <= area.r1 && area.r0 <= b.r1;
        let mut out = HashSet::default();
        if area.area() <= self.cell_readers.len() as u64 {
            for r in area.r0..=area.r1 {
                for c in area.c0..=area.c1 {
                    if let Some(list) = self.cell_readers.get(&CellKey::new(sheet, c, r)) {
                        out.extend(list.iter().copied());
                    }
                }
            }
        } else {
            for (k, list) in &self.cell_readers {
                if k.sheet == sheet && area.contains(k.col, k.row) {
                    out.extend(list.iter().copied());
                }
            }
        }
        for c in area.c0..=area.c1.min(area.c0.saturating_add(WIDE_COLUMNS * 4)) {
            if let Some(list) = self.column_readers.get(&(sheet, c)) {
                out.extend(list.iter().filter(|(b, _)| overlaps(b)).map(|&(_, d)| d));
            }
        }
        if area.width() > WIDE_COLUMNS * 4 {
            for (&(s, _), list) in &self.column_readers {
                if s == sheet {
                    out.extend(list.iter().filter(|(b, _)| overlaps(b)).map(|&(_, d)| d));
                }
            }
        }
        out.extend(self.wide_readers.iter().filter(|(s, b, _)| *s == sheet && overlaps(b)).map(|&(_, _, d)| d));
        out
    }

    /// Every formula that reads any of `seeds`, directly or indirectly.
    pub fn dependents(&self, seeds: &[CellKey]) -> HashSet<CellKey> {
        let mut seen = HashSet::default();
        let mut queue: VecDeque<CellKey> = seeds.iter().copied().collect();
        while let Some(k) = queue.pop_front() {
            self.for_each_reader(k, &mut |d| {
                if seen.insert(d) {
                    queue.push_back(d);
                }
            });
        }
        seen
    }

    /// Order `dirty` so every cell comes after the dirty cells it reads.
    ///
    /// Cells left over by the topological sort are either on a cycle or only
    /// downstream of one. Peeling off cells that nothing left over reads
    /// separates the two: peeled cells are evaluated normally (after the
    /// cycle is marked `#CIRC!`, so `IFERROR` around a cycle works), the rest
    /// are reported as cyclic.
    pub fn plan(&self, dirty: &HashSet<CellKey>) -> Plan {
        let mut nodes: Vec<CellKey> = dirty.iter().copied().collect();
        nodes.sort_unstable();
        let n = nodes.len();
        let index: HashMap<CellKey, usize> = nodes.iter().enumerate().map(|(i, &k)| (k, i)).collect();
        let mut by_column: HashMap<(SheetId, u32), Vec<(u32, usize)>> = HashMap::default();
        for (i, k) in nodes.iter().enumerate() {
            by_column.entry((k.sheet, k.col)).or_default().push((k.row, i));
        }
        // Rows are already ascending within a column because nodes are sorted.

        let mut reads: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, &k) in nodes.iter().enumerate() {
            for t in self.precedents(k) {
                match *t {
                    Target::Cell(p) => {
                        if let Some(&j) = index.get(&p) {
                            reads[i].push(j);
                        }
                    }
                    Target::Area(sheet, b) if b.width() <= WIDE_COLUMNS => {
                        for c in b.c0..=b.c1 {
                            if let Some(rows) = by_column.get(&(sheet, c)) {
                                let start = rows.partition_point(|&(r, _)| r < b.r0);
                                reads[i].extend(rows[start..].iter().take_while(|&&(r, _)| r <= b.r1).map(|&(_, j)| j));
                            }
                        }
                    }
                    Target::Area(sheet, b) => {
                        reads[i].extend(
                            nodes.iter().enumerate().filter(|(_, q)| q.sheet == sheet && b.contains(q.col, q.row)).map(|(j, _)| j),
                        );
                    }
                }
            }
            reads[i].sort_unstable();
            reads[i].dedup();
        }
        let mut readers: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, list) in reads.iter().enumerate() {
            for &j in list {
                readers[j].push(i);
            }
        }

        // Kahn's algorithm.
        let mut waiting: Vec<usize> = reads.iter().map(Vec::len).collect();
        let mut queue: VecDeque<usize> = (0..n).filter(|&i| waiting[i] == 0).collect();
        let mut done = vec![false; n];
        let mut order = Vec::with_capacity(n);
        while let Some(i) = queue.pop_front() {
            done[i] = true;
            order.push(nodes[i]);
            for &r in &readers[i] {
                waiting[r] -= 1;
                if waiting[r] == 0 {
                    queue.push_back(r);
                }
            }
        }
        if order.len() == n {
            return Plan { order, cyclic: Vec::new() };
        }

        // Peel cells downstream of cycles, from the far end inwards.
        let left: Vec<usize> = (0..n).filter(|&i| !done[i]).collect();
        let mut pending_readers = vec![0usize; n];
        for &i in &left {
            pending_readers[i] = readers[i].iter().filter(|&&r| !done[r]).count();
        }
        let mut stack: Vec<usize> = left.iter().copied().filter(|&i| pending_readers[i] == 0).collect();
        let mut peeled = Vec::new();
        let mut is_peeled = vec![false; n];
        while let Some(i) = stack.pop() {
            is_peeled[i] = true;
            peeled.push(i);
            for &p in &reads[i] {
                if !done[p] && !is_peeled[p] {
                    pending_readers[p] -= 1;
                    if pending_readers[p] == 0 {
                        stack.push(p);
                    }
                }
            }
        }
        let cyclic = left.iter().filter(|&&i| !is_peeled[i]).map(|&i| nodes[i]).collect();
        order.extend(peeled.iter().rev().map(|&i| nodes[i]));
        Plan { order, cyclic }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(col: u32, row: u32) -> CellKey {
        CellKey::new(0, col, row)
    }

    fn area(c0: u32, r0: u32, c1: u32, r1: u32) -> Target {
        Target::Area(0, Bounds { c0, r0, c1, r1 })
    }

    #[test]
    fn readers_through_cells_and_ranges() {
        let mut g = DepGraph::default();
        g.set_precedents(k(1, 0), vec![Target::Cell(k(0, 0))]);
        g.set_precedents(k(2, 0), vec![area(0, 0, 0, 99)]);
        g.set_precedents(k(3, 0), vec![area(0, 0, 200, 0)]); // wide
        let mut seen = vec![];
        g.for_each_reader(k(0, 0), &mut |d| seen.push(d));
        seen.sort();
        assert_eq!(seen, vec![k(1, 0), k(2, 0), k(3, 0)]);

        let mut seen = vec![];
        g.for_each_reader(k(0, 50), &mut |d| seen.push(d));
        assert_eq!(seen, vec![k(2, 0)]);

        g.remove(k(2, 0));
        g.remove(k(3, 0));
        let mut seen = vec![];
        g.for_each_reader(k(0, 0), &mut |d| seen.push(d));
        assert_eq!(seen, vec![k(1, 0)]);
        assert!(g.column_readers.is_empty());
        assert!(g.wide_readers.is_empty());
    }

    #[test]
    fn transitive_dependents() {
        let mut g = DepGraph::default();
        g.set_precedents(k(0, 1), vec![Target::Cell(k(0, 0))]);
        g.set_precedents(k(0, 2), vec![Target::Cell(k(0, 1))]);
        g.set_precedents(k(5, 5), vec![Target::Cell(k(9, 9))]);
        let d = g.dependents(&[k(0, 0)]);
        assert_eq!(d, HashSet::from_iter([k(0, 1), k(0, 2)]));
    }

    #[test]
    fn plan_orders_and_finds_cycles() {
        let mut g = DepGraph::default();
        // A3 = A2 + 1, A2 = A1 * 2 (A1 is a formula too)
        g.set_precedents(k(0, 2), vec![Target::Cell(k(0, 1))]);
        g.set_precedents(k(0, 1), vec![Target::Cell(k(0, 0))]);
        g.set_precedents(k(0, 0), vec![]);
        let plan = g.plan(&HashSet::from_iter([k(0, 2), k(0, 1), k(0, 0)]));
        assert_eq!(plan.order, vec![k(0, 0), k(0, 1), k(0, 2)]);
        assert!(plan.cyclic.is_empty());

        // B1 <-> B2 cycle, B3 reads the cycle, B4 reads B3.
        g.set_precedents(k(1, 0), vec![Target::Cell(k(1, 1))]);
        g.set_precedents(k(1, 1), vec![Target::Cell(k(1, 0))]);
        g.set_precedents(k(1, 2), vec![Target::Cell(k(1, 0))]);
        g.set_precedents(k(1, 3), vec![Target::Cell(k(1, 2))]);
        let plan = g.plan(&HashSet::from_iter([k(1, 0), k(1, 1), k(1, 2), k(1, 3)]));
        assert_eq!(plan.cyclic, vec![k(1, 0), k(1, 1)]);
        assert_eq!(plan.order, vec![k(1, 2), k(1, 3)]);
    }

    #[test]
    fn self_reference_through_a_range_is_a_cycle() {
        let mut g = DepGraph::default();
        g.set_precedents(k(0, 5), vec![area(0, 0, 0, 9)]);
        let plan = g.plan(&HashSet::from_iter([k(0, 5)]));
        assert_eq!(plan.cyclic, vec![k(0, 5)]);
    }

    #[test]
    fn long_chain_does_not_recurse() {
        let mut g = DepGraph::default();
        let n = 200_000;
        for r in 1..n {
            g.set_precedents(k(0, r), vec![Target::Cell(k(0, r - 1))]);
        }
        let dirty = g.dependents(&[k(0, 0)]);
        assert_eq!(dirty.len(), (n - 1) as usize);
        let plan = g.plan(&dirty);
        assert_eq!(plan.order.first(), Some(&k(0, 1)));
        assert_eq!(plan.order.last(), Some(&k(0, n - 1)));
    }
}
