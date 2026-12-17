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

use crate::model::fasthash::{FastMap as HashMap, FastSet as HashSet, WordMap};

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

/// A cell as one word: sheet, column (14 bits) and row (20 bits). The two
/// big maps below are keyed by it, which halves what each entry costs.
fn pack(k: CellKey) -> u64 {
    (u64::from(k.sheet & 0x3FFF_FFFF) << 34) | (u64::from(k.col & 0x3FFF) << 20) | u64::from(k.row & 0xF_FFFF)
}

fn unpack(w: u64) -> CellKey {
    CellKey { sheet: (w >> 34) as SheetId, col: ((w >> 20) & 0x3FFF) as u32, row: (w & 0xF_FFFF) as u32 }
}

#[cfg(test)]
mod pack_tests {
    use super::*;
    use crate::model::address::{MAX_COL, MAX_ROW};

    #[test]
    fn a_packed_cell_unpacks_to_itself() {
        for k in [CellKey::new(0, 0, 0), CellKey::new(7, MAX_COL, MAX_ROW), CellKey::new(0x3FFF_FFFF, 5, 9), CellKey::new(1, 0, MAX_ROW)] {
            assert_eq!(unpack(pack(k)), k);
        }
        assert_ne!(pack(CellKey::new(1, 2, 3)), pack(CellKey::new(1, 3, 2)));
    }
}

#[derive(Debug, Clone, Default)]
pub struct DepGraph {
    /// Exactly sized: a growing `Vec` would keep room for four.
    precedents: WordMap<Box<[Target]>>,
    cell_readers: WordMap<Readers>,
    column_readers: HashMap<(SheetId, u32), Vec<(Bounds, CellKey)>>,
    wide_readers: Vec<(SheetId, Bounds, CellKey)>,
}

/// The formulas that read one cell. Most cells are read by one formula,
/// kept inline without a separate allocation.
#[derive(Debug, Clone)]
enum Readers {
    One(CellKey),
    /// Boxed so that the common case above keeps the entry small (16
    /// bytes instead of 32, for millions of entries).
    #[allow(clippy::box_collection)]
    Many(Box<Vec<CellKey>>),
}

impl Readers {
    fn push(&mut self, k: CellKey) {
        match self {
            Readers::One(a) => *self = Readers::Many(Box::new(vec![*a, k])),
            Readers::Many(v) => v.push(k),
        }
    }

    fn as_slice(&self) -> &[CellKey] {
        match self {
            Readers::One(a) => std::slice::from_ref(a),
            Readers::Many(v) => v.as_slice(),
        }
    }

    /// Drop `k`; `false` when nothing is left.
    fn remove(&mut self, k: CellKey) -> bool {
        match self {
            Readers::One(a) => *a != k,
            Readers::Many(v) => {
                v.retain(|&d| d != k);
                match v.as_slice() {
                    [] => false,
                    [one] => {
                        *self = Readers::One(*one);
                        true
                    }
                    _ => true,
                }
            }
        }
    }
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
        self.precedents.get(&pack(cell)).map(|t| &t[..]).unwrap_or(&[])
    }

    /// Replace what `cell` reads.
    pub fn set_precedents(&mut self, cell: CellKey, targets: Vec<Target>) {
        self.remove(cell);
        for t in &targets {
            match *t {
                Target::Cell(k) => match self.cell_readers.entry(pack(k)) {
                    std::collections::hash_map::Entry::Occupied(mut e) => e.get_mut().push(cell),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(Readers::One(cell));
                    }
                },
                Target::Area(sheet, b) if b.width() > WIDE_COLUMNS => self.wide_readers.push((sheet, b, cell)),
                Target::Area(sheet, b) => {
                    for c in b.c0..=b.c1 {
                        self.column_readers.entry((sheet, c)).or_default().push((b, cell));
                    }
                }
            }
        }
        if !targets.is_empty() {
            self.precedents.insert(pack(cell), targets.into_boxed_slice());
        }
    }

    /// Forget everything `cell` reads (it is no longer a formula).
    pub fn remove(&mut self, cell: CellKey) {
        let Some(old) = self.precedents.remove(&pack(cell)) else {
            return;
        };
        for &t in old.iter() {
            match t {
                Target::Cell(k) => {
                    if let Some(readers) = self.cell_readers.get_mut(&pack(k))
                        && !readers.remove(cell)
                    {
                        self.cell_readers.remove(&pack(k));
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
        if let Some(readers) = self.cell_readers.get(&pack(cell)) {
            readers.as_slice().iter().copied().for_each(&mut *f);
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
                    if let Some(list) = self.cell_readers.get(&pack(CellKey::new(sheet, c, r))) {
                        out.extend(list.as_slice().iter().copied());
                    }
                }
            }
        } else {
            for (&w, list) in &self.cell_readers {
                let k = unpack(w);
                if k.sheet == sheet && area.contains(k.col, k.row) {
                    out.extend(list.as_slice().iter().copied());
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
        // Compact adjacency (offsets into one edge list, u32 indices): a full
        // recalculation plans millions of cells at once.
        let mut nodes: Vec<CellKey> = dirty.iter().copied().collect();
        nodes.sort_unstable();
        let n = nodes.len();
        let mut index: HashMap<CellKey, u32> = HashMap::with_capacity_and_hasher(n, Default::default());
        index.extend(nodes.iter().enumerate().map(|(i, &k)| (k, i as u32)));
        let mut by_column: HashMap<(SheetId, u32), Vec<(u32, u32)>> = HashMap::default();
        for (i, k) in nodes.iter().enumerate() {
            by_column.entry((k.sheet, k.col)).or_default().push((k.row, i as u32));
        }
        // Rows are already ascending within a column because nodes are sorted.

        // reads[i] = edges[read_at[i]..read_at[i + 1]]: the dirty cells i reads.
        let mut read_at: Vec<u32> = Vec::with_capacity(n + 1);
        let mut edges: Vec<u32> = Vec::new();
        let mut scratch: Vec<u32> = Vec::new();
        for &k in &nodes {
            read_at.push(edges.len() as u32);
            scratch.clear();
            for t in self.precedents(k) {
                match *t {
                    Target::Cell(p) => {
                        if let Some(&j) = index.get(&p) {
                            scratch.push(j);
                        }
                    }
                    Target::Area(sheet, b) if b.width() <= WIDE_COLUMNS => {
                        for c in b.c0..=b.c1 {
                            if let Some(rows) = by_column.get(&(sheet, c)) {
                                let start = rows.partition_point(|&(r, _)| r < b.r0);
                                scratch.extend(rows[start..].iter().take_while(|&&(r, _)| r <= b.r1).map(|&(_, j)| j));
                            }
                        }
                    }
                    Target::Area(sheet, b) => {
                        scratch.extend(nodes.iter().enumerate().filter(|(_, q)| q.sheet == sheet && b.contains(q.col, q.row)).map(|(j, _)| j as u32));
                    }
                }
            }
            scratch.sort_unstable();
            scratch.dedup();
            edges.extend_from_slice(&scratch);
        }
        read_at.push(edges.len() as u32);
        drop(by_column);
        drop(index);
        let reads = |i: usize| &edges[read_at[i] as usize..read_at[i + 1] as usize];

        // The same edges the other way: who reads each cell.
        let mut reader_at = vec![0u32; n + 1];
        for &j in &edges {
            reader_at[j as usize + 1] += 1;
        }
        for i in 0..n {
            reader_at[i + 1] += reader_at[i];
        }
        let mut fill = reader_at.clone();
        let mut reader_edges = vec![0u32; edges.len()];
        for i in 0..n {
            for &j in reads(i) {
                reader_edges[fill[j as usize] as usize] = i as u32;
                fill[j as usize] += 1;
            }
        }
        drop(fill);
        let readers = |i: usize| &reader_edges[reader_at[i] as usize..reader_at[i + 1] as usize];

        // Kahn's algorithm.
        let mut waiting: Vec<u32> = (0..n).map(|i| read_at[i + 1] - read_at[i]).collect();
        let mut queue: VecDeque<u32> = (0..n as u32).filter(|&i| waiting[i as usize] == 0).collect();
        let mut done = vec![false; n];
        let mut order = Vec::with_capacity(n);
        while let Some(i) = queue.pop_front() {
            let i = i as usize;
            done[i] = true;
            order.push(nodes[i]);
            for &r in readers(i) {
                waiting[r as usize] -= 1;
                if waiting[r as usize] == 0 {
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
            pending_readers[i] = readers(i).iter().filter(|&&r| !done[r as usize]).count();
        }
        let mut stack: Vec<usize> = left.iter().copied().filter(|&i| pending_readers[i] == 0).collect();
        let mut peeled = Vec::new();
        let mut is_peeled = vec![false; n];
        while let Some(i) = stack.pop() {
            is_peeled[i] = true;
            peeled.push(i);
            for &p in reads(i) {
                let p = p as usize;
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
