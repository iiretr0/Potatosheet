//! Cells of one sheet, stored column by column.
//!
//! Each column keeps its filled rows in ascending order next to the cells
//! themselves, so a cell costs the size of its content plus 4 bytes for the
//! row number. A hash map needs about twice that, because it keeps empty
//! slots to stay fast. Reading a range is a binary search followed by a walk
//! down the column, which is also what a calculation over a range does.

use crate::formula::ast::Bounds;
use crate::model::cell::CellInput;

/// Cells in one block; a full block splits in two.
const BLOCK: usize = 256;

#[derive(Debug, Clone, Default)]
struct Block {
    /// Ascending, no repeats.
    rows: Vec<u32>,
    /// `cells[i]` is the cell at `rows[i]`; never `Empty`.
    cells: Vec<CellInput>,
}

impl Block {
    fn first(&self) -> u32 {
        self.rows[0]
    }

    fn last(&self) -> u32 {
        self.rows[self.rows.len() - 1]
    }

    fn find(&self, row: u32) -> Result<usize, usize> {
        // Rows strictly increase, so `rows[i] >= rows[0] + i`: with no gaps
        // the row sits exactly at its offset, otherwise at or before it.
        let guess = row.wrapping_sub(self.first()) as usize;
        if row >= self.first() && guess < self.rows.len() {
            if self.rows[guess] == row {
                return Ok(guess);
            }
            return self.rows[..guess].binary_search(&row);
        }
        self.rows.binary_search(&row)
    }
}

/// One column: blocks of at most [`BLOCK`] cells, in row order. A change
/// moves at most one block's worth of cells, however long the column is.
#[derive(Debug, Clone, Default)]
struct Column {
    blocks: Vec<Block>,
}

impl Column {
    /// The block that holds, or would hold, `row`: the first whose last row
    /// is at or after it, or the final block when `row` is past them all.
    fn block_for(&self, row: u32) -> usize {
        let n = self.blocks.len();
        // Full blocks of consecutive rows: go straight to the right one.
        if let Some(b) = self.blocks.first()
            && row >= b.first()
        {
            let guess = (row - b.first()) as usize / BLOCK;
            if guess < n && self.blocks[guess].first() <= row && row <= self.blocks[guess].last() {
                return guess;
            }
        }
        self.blocks.partition_point(|b| b.last() < row).min(n.saturating_sub(1))
    }

    fn get(&self, row: u32) -> Option<&CellInput> {
        if self.blocks.is_empty() {
            return None;
        }
        let b = &self.blocks[self.block_for(row)];
        b.find(row).ok().map(|i| &b.cells[i])
    }

    fn get_mut(&mut self, row: u32) -> Option<&mut CellInput> {
        if self.blocks.is_empty() {
            return None;
        }
        let bi = self.block_for(row);
        let b = &mut self.blocks[bi];
        b.find(row).ok().map(move |i| &mut b.cells[i])
    }

    fn insert(&mut self, row: u32, input: CellInput) -> Option<CellInput> {
        if self.blocks.is_empty() {
            self.blocks.push(Block { rows: vec![row], cells: vec![input] });
            return None;
        }
        let mut bi = self.block_for(row);
        match self.blocks[bi].find(row) {
            Ok(i) => return Some(std::mem::replace(&mut self.blocks[bi].cells[i], input)),
            Err(mut at) => {
                // Past the end of a full last block: start a new one.
                if self.blocks[bi].rows.len() >= BLOCK {
                    if at == BLOCK && bi + 1 == self.blocks.len() {
                        // A column that fills up goes on filling: allocate the
                        // block whole instead of growing it by doubling.
                        self.blocks.push(Block { rows: Vec::with_capacity(BLOCK), cells: Vec::with_capacity(BLOCK) });
                        bi += 1;
                        at = 0;
                    } else {
                        let tail = self.blocks[bi].split_off(BLOCK / 2);
                        self.blocks.insert(bi + 1, tail);
                        if at > BLOCK / 2 {
                            bi += 1;
                            at -= BLOCK / 2;
                        }
                    }
                }
                let b = &mut self.blocks[bi];
                b.rows.insert(at, row);
                b.cells.insert(at, input);
            }
        }
        None
    }

    fn remove(&mut self, row: u32) -> Option<CellInput> {
        if self.blocks.is_empty() {
            return None;
        }
        let bi = self.block_for(row);
        let b = &mut self.blocks[bi];
        let i = b.find(row).ok()?;
        b.rows.remove(i);
        let cell = b.cells.remove(i);
        if b.rows.is_empty() {
            self.blocks.remove(bi);
        }
        Some(cell)
    }

    /// Position of the first cell at or after `row`: (block, index).
    fn lower_bound(&self, row: u32) -> (usize, usize) {
        let bi = self.blocks.partition_point(|b| b.last() < row);
        match self.blocks.get(bi) {
            Some(b) => (bi, b.rows.partition_point(|&r| r < row)),
            None => (bi, 0),
        }
    }

    fn len(&self) -> usize {
        self.blocks.iter().map(|b| b.rows.len()).sum()
    }

    fn last_row(&self) -> Option<u32> {
        self.blocks.last().map(Block::last)
    }

    fn iter(&self) -> impl Iterator<Item = (u32, &CellInput)> {
        self.blocks.iter().flat_map(|b| b.rows.iter().copied().zip(&b.cells))
    }

    fn iter_mut(&mut self) -> impl Iterator<Item = (u32, &mut CellInput)> {
        self.blocks.iter_mut().flat_map(|b| b.rows.iter().copied().zip(b.cells.iter_mut()))
    }
}

impl Block {
    fn split_off(&mut self, at: usize) -> Block {
        Block { rows: self.rows.split_off(at), cells: self.cells.split_off(at) }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Columns {
    /// Indexed by column; grows to the last column that was ever used.
    cols: Vec<Column>,
    len: usize,
}

impl Columns {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn get(&self, col: u32, row: u32) -> Option<&CellInput> {
        self.cols.get(col as usize)?.get(row)
    }

    pub fn get_mut(&mut self, col: u32, row: u32) -> Option<&mut CellInput> {
        self.cols.get_mut(col as usize)?.get_mut(row)
    }

    /// Store `input` (not `Empty`); returns what was there.
    pub fn insert(&mut self, col: u32, row: u32, input: CellInput) -> Option<CellInput> {
        let col = col as usize;
        if col >= self.cols.len() {
            self.cols.resize_with(col + 1, Column::default);
        }
        let old = self.cols[col].insert(row, input);
        if old.is_none() {
            self.len += 1;
        }
        old
    }

    pub fn remove(&mut self, col: u32, row: u32) -> Option<CellInput> {
        let old = self.cols.get_mut(col as usize)?.remove(row);
        if old.is_some() {
            self.len -= 1;
        }
        old
    }

    /// Give back the room left over from growing (after a big load).
    pub fn shrink(&mut self) {
        for col in &mut self.cols {
            for b in &mut col.blocks {
                b.rows.shrink_to_fit();
                b.cells.shrink_to_fit();
            }
            col.blocks.shrink_to_fit();
        }
        while self.cols.last().is_some_and(|c| c.blocks.is_empty()) {
            self.cols.pop();
        }
        self.cols.shrink_to_fit();
    }

    /// Every cell, column by column and top to bottom.
    pub fn iter(&self) -> impl Iterator<Item = ((u32, u32), &CellInput)> {
        self.cols.iter().enumerate().flat_map(|(c, col)| col.iter().map(move |(r, cell)| ((c as u32, r), cell)))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = ((u32, u32), &mut CellInput)> {
        self.cols.iter_mut().enumerate().flat_map(|(c, col)| col.iter_mut().map(move |(r, cell)| ((c as u32, r), cell)))
    }

    /// Visit the cells of column `col` from row `r0` to `r1`, in order,
    /// until `visit` returns `false`.
    pub fn each_in_column(&self, col: u32, r0: u32, r1: u32, visit: &mut dyn FnMut(u32, &CellInput) -> bool) {
        let Some(column) = self.cols.get(col as usize) else { return };
        let (first, mut i) = column.lower_bound(r0);
        for block in &column.blocks[first.min(column.blocks.len())..] {
            for (&r, cell) in block.rows[i..].iter().zip(&block.cells[i..]) {
                if r > r1 || !visit(r, cell) {
                    return;
                }
            }
            i = 0;
        }
    }

    /// Positions of the cells inside `b`, row by row.
    pub fn positions_in(&self, b: Bounds) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        if self.cols.is_empty() {
            return out;
        }
        let last = (b.c1 as usize).min(self.cols.len() - 1);
        for (c, col) in self.cols.iter().enumerate().take(last + 1).skip(b.c0 as usize) {
            let (mut bi, mut i) = col.lower_bound(b.r0);
            'column: while let Some(block) = col.blocks.get(bi) {
                while let Some(&r) = block.rows.get(i) {
                    if r > b.r1 {
                        break 'column;
                    }
                    out.push((c as u32, r));
                    i += 1;
                }
                bi += 1;
                i = 0;
            }
        }
        out.sort_unstable_by_key(|&(c, r)| (r, c));
        out
    }

    /// Largest column and largest row that hold a cell.
    pub fn extent(&self) -> Option<(u32, u32)> {
        let mut out: Option<(u32, u32)> = None;
        for (c, col) in self.cols.iter().enumerate() {
            if let Some(r) = col.last_row() {
                out = Some(out.map_or((c as u32, r), |(mc, mr)| (mc.max(c as u32), mr.max(r))));
            }
        }
        out
    }

    /// Every cell, leaving this empty.
    pub fn take_all(&mut self) -> Vec<((u32, u32), CellInput)> {
        let cols = std::mem::take(&mut self.cols);
        self.len = 0;
        let mut out = Vec::with_capacity(cols.iter().map(Column::len).sum());
        for (c, col) in cols.into_iter().enumerate() {
            for b in col.blocks {
                out.extend(b.rows.into_iter().zip(b.cells).map(|(r, cell)| ((c as u32, r), cell)));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(v: f64) -> CellInput {
        CellInput::Number(v)
    }

    #[test]
    fn stores_in_any_order_and_finds_cells() {
        let mut s = Columns::default();
        for (c, r) in [(2, 5), (0, 9), (0, 1), (2, 0), (0, 4), (0, 100), (3, 3)] {
            assert_eq!(s.insert(c, r, n(f64::from(c * 1000 + r))), None);
        }
        assert_eq!(s.len(), 7);
        assert_eq!(s.get(0, 4), Some(&n(4.0)));
        assert_eq!(s.get(2, 5), Some(&n(2005.0)));
        assert_eq!(s.get(1, 1), None);
        assert_eq!(s.get(9, 9), None);
        assert_eq!(s.insert(0, 4, n(-1.0)), Some(n(4.0)));
        assert_eq!(s.len(), 7);
        assert_eq!(s.remove(0, 9), Some(n(9.0)));
        assert_eq!(s.remove(0, 9), None);
        assert_eq!(s.len(), 6);
        let all: Vec<_> = s.iter().map(|(k, _)| k).collect();
        assert_eq!(all, vec![(0, 1), (0, 4), (0, 100), (2, 0), (2, 5), (3, 3)]);
        assert_eq!(s.extent(), Some((3, 100)));
    }

    #[test]
    fn ranges_come_back_row_by_row() {
        let mut s = Columns::default();
        for r in 0..10 {
            for c in 0..4 {
                if (r + c) % 3 != 0 {
                    s.insert(c, r, n(1.0));
                }
            }
        }
        let b = Bounds { c0: 1, r0: 2, c1: 2, r1: 4 };
        let got = s.positions_in(b);
        let want: Vec<_> = (2..=4).flat_map(|r| (1..=2).map(move |c| (c, r))).filter(|&(c, r)| (r + c) % 3 != 0).collect();
        assert_eq!(got, want);
        assert!(s.positions_in(Bounds { c0: 50, r0: 0, c1: 60, r1: 9 }).is_empty());
        assert!(Columns::default().positions_in(b).is_empty());
    }

    #[test]
    fn big_columns_split_and_agree_with_a_map() {
        use std::collections::BTreeMap;
        let mut s = Columns::default();
        let mut model: BTreeMap<(u32, u32), f64> = BTreeMap::new();
        let mut x: u64 = 0x9E3779B97F4A7C15;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for step in 0..60_000 {
            let (c, r) = ((next() % 3) as u32, (next() % 2500) as u32);
            if next() % 3 == 0 {
                assert_eq!(s.remove(c, r).is_some(), model.remove(&(c, r)).is_some(), "step {step}");
            } else {
                let v = (step % 97) as f64;
                let old = s.insert(c, r, n(v));
                assert_eq!(old.is_some(), model.insert((c, r), v).is_some(), "step {step}");
            }
        }
        assert_eq!(s.len(), model.len());
        let got: Vec<_> = s.iter().map(|(k, cell)| (k, cell.clone())).collect();
        let want: Vec<_> = model.iter().map(|(&k, &v)| (k, n(v))).collect();
        assert_eq!(got, want);
        for (&(c, r), &v) in model.iter().take(500) {
            assert_eq!(s.get(c, r), Some(&n(v)));
        }
        assert_eq!(s.get(1, 99_999), None);
        let b = Bounds { c0: 0, r0: 700, c1: 1, r1: 900 };
        let mut want: Vec<_> = model.keys().copied().filter(|&(c, r)| b.contains(c, r)).collect();
        want.sort_unstable_by_key(|&(c, r)| (r, c));
        assert_eq!(s.positions_in(b), want);
        assert_eq!(s.extent(), model.keys().fold(None, |a: Option<(u32, u32)>, &(c, r)| Some(a.map_or((c, r), |(x, y)| (x.max(c), y.max(r))))));
    }

    #[test]
    fn ascending_fill_makes_full_blocks_and_clearing_is_cheap() {
        let mut s = Columns::default();
        for r in 0..100_000 {
            s.insert(0, r, n(f64::from(r)));
        }
        s.shrink();
        assert!(s.cols[0].blocks.iter().all(|b| b.rows.len() == BLOCK || b.last() == 99_999));
        let t = std::time::Instant::now();
        for r in 0..100_000 {
            s.remove(0, r);
        }
        assert!(s.is_empty() && t.elapsed().as_secs() < 2);
    }

    #[test]
    fn take_all_empties_and_shrink_keeps_cells() {
        let mut s = Columns::default();
        for r in 0..1000 {
            s.insert(1, r, n(f64::from(r)));
        }
        s.shrink();
        assert_eq!(s.get(1, 999), Some(&n(999.0)));
        let all = s.take_all();
        assert_eq!(all.len(), 1000);
        assert!(s.is_empty());
        assert_eq!(s.extent(), None);
    }
}
