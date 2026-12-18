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
pub(crate) fn pack(k: CellKey) -> u64 {
    (u64::from(k.sheet & 0x3FFF_FFFF) << 34) | (u64::from(k.col & 0x3FFF) << 20) | u64::from(k.row & 0xF_FFFF)
}

pub(crate) fn unpack(w: u64) -> CellKey {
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
    column_readers: HashMap<(SheetId, u32), Lazy<(Bounds, CellKey)>>,
    wide_readers: Lazy<(SheetId, Bounds, CellKey)>,
}

/// A list of readers that removing a formula does not rewrite at once: the
/// removal is only counted, entries are checked against what their formula
/// reads now while it has removals, and the list is swept once half of it
/// may be gone. Removing a formula then costs O(1) amortized instead of a
/// pass over every other formula reading the same cell or column (which made
/// clearing a column of running totals quadratic).
#[derive(Debug, Clone)]
struct Lazy<T> {
    items: Vec<T>,
    stale: usize,
}

impl<T> Default for Lazy<T> {
    fn default() -> Self {
        Lazy { items: Vec::new(), stale: 0 }
    }
}

impl<T: Copy + Eq + std::hash::Hash> Lazy<T> {
    /// Count one removed entry; sweep when they may be half the list.
    /// `live` says whether an entry's formula still reads what it says.
    fn removed(&mut self, live: impl Fn(&T) -> bool) {
        self.stale += 1;
        if self.stale * 2 >= self.items.len() {
            let mut seen: HashSet<T> = HashSet::default();
            self.items.retain(|t| live(t) && seen.insert(*t));
            self.items.shrink_to_fit();
            self.stale = 0;
        }
    }

    /// The entries, with removed ones skipped (repeats possible).
    fn each(&self, live: impl Fn(&T) -> bool, mut f: impl FnMut(&T)) {
        if self.stale == 0 {
            self.items.iter().for_each(f);
        } else {
            self.items.iter().filter(|t| live(t)).for_each(&mut f);
        }
    }
}

/// Does `cell`'s formula read `t` now?
fn still_reads(precedents: &WordMap<Box<[Target]>>, cell: CellKey, t: Target) -> bool {
    precedents.get(&pack(cell)).is_some_and(|ts| ts.contains(&t))
}

/// The formulas that read one cell. Most cells are read by one formula,
/// kept inline without a separate allocation.
#[derive(Debug, Clone)]
enum Readers {
    One(CellKey),
    /// Boxed so that the common case above keeps the entry small (16
    /// bytes instead of 32, for millions of entries).
    Many(Box<Lazy<CellKey>>),
}

impl Readers {
    fn push(&mut self, k: CellKey) {
        match self {
            Readers::One(a) => *self = Readers::Many(Box::new(Lazy { items: vec![*a, k], stale: 0 })),
            Readers::Many(v) => v.items.push(k),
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
    /// Where each wave of `order` ends. No cell in a wave reads another cell
    /// of the same wave, so a wave can be evaluated in any order (or at once).
    /// Cells after the last wave (downstream of a cycle) go one by one.
    pub waves: Vec<usize>,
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
                Target::Area(sheet, b) if b.width() > WIDE_COLUMNS => self.wide_readers.items.push((sheet, b, cell)),
                Target::Area(sheet, b) => {
                    for c in b.c0..=b.c1 {
                        self.column_readers.entry((sheet, c)).or_default().items.push((b, cell));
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
        let precedents = &self.precedents;
        for &t in old.iter() {
            match t {
                Target::Cell(k) => {
                    let w = pack(k);
                    let Some(readers) = self.cell_readers.get_mut(&w) else { continue };
                    let (keep, single) = match readers {
                        Readers::One(a) => (*a != cell, None),
                        Readers::Many(list) => {
                            list.removed(|&d| still_reads(precedents, d, t));
                            match list.items.as_slice() {
                                [] => (false, None),
                                &[one] if list.stale == 0 => (true, Some(one)),
                                _ => (true, None),
                            }
                        }
                    };
                    if let Some(one) = single {
                        *readers = Readers::One(one);
                    }
                    if !keep {
                        self.cell_readers.remove(&w);
                    }
                }
                Target::Area(_, b) if b.width() > WIDE_COLUMNS => {
                    self.wide_readers.removed(|&(s, b, d)| still_reads(precedents, d, Target::Area(s, b)));
                }
                Target::Area(sheet, b) => {
                    for c in b.c0..=b.c1 {
                        if let Some(list) = self.column_readers.get_mut(&(sheet, c)) {
                            list.removed(|&(b, d)| still_reads(precedents, d, Target::Area(sheet, b)));
                            if list.items.is_empty() {
                                self.column_readers.remove(&(sheet, c));
                            }
                        }
                    }
                }
            }
        }
    }

    /// The formulas reading `cell` itself (not through a range).
    fn each_cell_reader(&self, cell: CellKey, f: &mut dyn FnMut(CellKey)) {
        match self.cell_readers.get(&pack(cell)) {
            None => {}
            Some(Readers::One(d)) => f(*d),
            Some(Readers::Many(list)) => list.each(|&d| still_reads(&self.precedents, d, Target::Cell(cell)), |&d| f(d)),
        }
    }

    /// Formulas that read `cell` directly (may contain repeats).
    pub fn for_each_reader(&self, cell: CellKey, f: &mut dyn FnMut(CellKey)) {
        self.each_cell_reader(cell, f);
        if let Some(list) = self.column_readers.get(&(cell.sheet, cell.col)) {
            list.each(
                |&(b, d)| still_reads(&self.precedents, d, Target::Area(cell.sheet, b)),
                |&(b, d)| {
                    if b.contains(cell.col, cell.row) {
                        f(d);
                    }
                },
            );
        }
        self.wide_readers.each(
            |&(s, b, d)| still_reads(&self.precedents, d, Target::Area(s, b)),
            |&(sheet, b, d)| {
                if sheet == cell.sheet && b.contains(cell.col, cell.row) {
                    f(d);
                }
            },
        );
    }

    /// Formulas that read any cell inside `area` of `sheet` directly
    /// (used when a dynamic array's spill area changes).
    pub fn readers_of_area(&self, sheet: SheetId, area: Bounds) -> HashSet<CellKey> {
        let overlaps = |b: &Bounds| b.c0 <= area.c1 && area.c0 <= b.c1 && b.r0 <= area.r1 && area.r0 <= b.r1;
        let mut out = HashSet::default();
        if area.area() <= self.cell_readers.len() as u64 {
            for r in area.r0..=area.r1 {
                for c in area.c0..=area.c1 {
                    self.each_cell_reader(CellKey::new(sheet, c, r), &mut |d| {
                        out.insert(d);
                    });
                }
            }
        } else {
            for &w in self.cell_readers.keys() {
                let k = unpack(w);
                if k.sheet == sheet && area.contains(k.col, k.row) {
                    self.each_cell_reader(k, &mut |d| {
                        out.insert(d);
                    });
                }
            }
        }
        let mut column = |list: &Lazy<(Bounds, CellKey)>| {
            list.each(
                |&(b, d)| still_reads(&self.precedents, d, Target::Area(sheet, b)),
                |&(b, d)| {
                    if overlaps(&b) {
                        out.insert(d);
                    }
                },
            );
        };
        for c in area.c0..=area.c1.min(area.c0.saturating_add(WIDE_COLUMNS * 4)) {
            if let Some(list) = self.column_readers.get(&(sheet, c)) {
                column(list);
            }
        }
        if area.width() > WIDE_COLUMNS * 4 {
            for (&(s, _), list) in &self.column_readers {
                if s == sheet {
                    column(list);
                }
            }
        }
        self.wide_readers.each(
            |&(s, b, d)| still_reads(&self.precedents, d, Target::Area(s, b)),
            |&(s, b, d)| {
                if s == sheet && overlaps(&b) {
                    out.insert(d);
                }
            },
        );
        out
    }

    /// Every formula that reads any of `seeds`, directly or indirectly.
    ///
    /// Breadth first, a wave at a time, so that a column's list of range
    /// readers is read once per wave (checking each range against the wave's
    /// rows in that column) instead of once per cell: pasting many values
    /// into a column of moving averages would otherwise read the whole list
    /// for every pasted cell.
    pub fn dependents(&self, seeds: &[CellKey]) -> HashSet<CellKey> {
        let mut seen = HashSet::default();
        let mut wave: Vec<CellKey> = seeds.to_vec();
        let mut next: Vec<CellKey> = Vec::new();
        while !wave.is_empty() {
            let mut reached = |d: CellKey| {
                if seen.insert(d) {
                    next.push(d);
                }
            };
            for &k in &wave {
                self.each_cell_reader(k, &mut reached);
                self.wide_readers.each(
                    |&(s, b, d)| still_reads(&self.precedents, d, Target::Area(s, b)),
                    |&(sheet, b, d)| {
                        if sheet == k.sheet && b.contains(k.col, k.row) {
                            reached(d);
                        }
                    },
                );
            }
            if !self.column_readers.is_empty() {
                wave.sort_unstable_by_key(|k| (k.sheet, k.col, k.row));
                for group in wave.chunk_by(|a, b| (a.sheet, a.col) == (b.sheet, b.col)) {
                    let (sheet, col) = (group[0].sheet, group[0].col);
                    let Some(list) = self.column_readers.get(&(sheet, col)) else { continue };
                    list.each(
                        |&(b, d)| still_reads(&self.precedents, d, Target::Area(sheet, b)),
                        |&(b, d)| {
                            // Rows are sorted: the first at or below r0 decides.
                            let i = group.partition_point(|k| k.row < b.r0);
                            if group.get(i).is_some_and(|k| k.row <= b.r1) {
                                reached(d);
                            }
                        },
                    );
                }
            }
            std::mem::swap(&mut wave, &mut next);
            next.clear();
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

        // Kahn's algorithm, a wave at a time: a wave is every cell whose
        // inputs were all in earlier waves.
        let mut waiting: Vec<u32> = (0..n).map(|i| read_at[i + 1] - read_at[i]).collect();
        let mut wave: Vec<u32> = (0..n as u32).filter(|&i| waiting[i as usize] == 0).collect();
        let mut next: Vec<u32> = Vec::new();
        let mut done = vec![false; n];
        let mut order = Vec::with_capacity(n);
        let mut waves = Vec::new();
        while !wave.is_empty() {
            for &i in &wave {
                let i = i as usize;
                done[i] = true;
                order.push(nodes[i]);
                for &r in readers(i) {
                    waiting[r as usize] -= 1;
                    if waiting[r as usize] == 0 {
                        next.push(r);
                    }
                }
            }
            waves.push(order.len());
            std::mem::swap(&mut wave, &mut next);
            next.clear();
        }
        if order.len() == n {
            return Plan { order, cyclic: Vec::new(), waves };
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
        Plan { order, cyclic, waves }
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
        assert!(g.wide_readers.items.is_empty());
    }

    #[test]
    fn readers_stay_right_through_random_edits() {
        // Small grid, many repeats: formulas set, reset and removed at random.
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rand = move |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % u64::from(n)) as u32
        };
        let mut g = DepGraph::default();
        let mut model: HashMap<CellKey, Vec<Target>> = HashMap::default();
        for step in 0..6000 {
            let cell = k(rand(6), rand(30));
            if rand(3) == 0 {
                g.remove(cell);
                model.remove(&cell);
            } else {
                let mut targets = Vec::new();
                for _ in 0..1 + rand(3) {
                    targets.push(match rand(4) {
                        0 | 1 => Target::Cell(k(rand(6), rand(30))),
                        2 => {
                            let (c, r) = (rand(6), rand(30));
                            Target::Area(0, Bounds { c0: c, r0: r, c1: c + rand(2), r1: r + rand(10) })
                        }
                        _ => Target::Area(0, Bounds { c0: 0, r0: rand(30), c1: WIDE_COLUMNS + 1, r1: 29 }),
                    });
                }
                g.set_precedents(cell, targets.clone());
                model.insert(cell, targets);
            }
            if step % 7 == 0 {
                for _ in 0..8 {
                    let probe = k(rand(8), rand(32));
                    let mut got = HashSet::default();
                    g.for_each_reader(probe, &mut |d| {
                        got.insert(d);
                    });
                    let want: HashSet<CellKey> = model
                        .iter()
                        .filter(|(_, ts)| {
                            ts.iter().any(|t| match *t {
                                Target::Cell(p) => p == probe,
                                Target::Area(s, b) => s == probe.sheet && b.contains(probe.col, probe.row),
                            })
                        })
                        .map(|(&d, _)| d)
                        .collect();
                    assert_eq!(got, want, "step {step}, probe {probe:?}");
                }
                let area = Bounds { c0: rand(6), r0: rand(30), c1: 7, r1: 31 };
                let want: HashSet<CellKey> = model
                    .iter()
                    .filter(|(_, ts)| {
                        ts.iter().any(|t| match *t {
                            Target::Cell(p) => area.contains(p.col, p.row),
                            Target::Area(_, b) => b.c0 <= area.c1 && area.c0 <= b.c1 && b.r0 <= area.r1 && area.r0 <= b.r1,
                        })
                    })
                    .map(|(&d, _)| d)
                    .collect();
                assert_eq!(g.readers_of_area(0, area), want, "step {step}, area {area:?}");
            }
        }
        // Lists do not grow without bound when the same formulas are reset.
        let total: usize = g.column_readers.values().map(|l| l.items.len()).sum::<usize>() + g.wide_readers.items.len();
        assert!(total < 2000, "{total} column entries for {} formulas", model.len());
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
