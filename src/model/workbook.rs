//! The workbook: sheets, calculated values, and incremental recalculation.
//!
//! Every edit goes through [`Workbook::set_cells`] (or a wrapper). An edit
//! updates the dependency graph for the changed cells, then recalculates only
//! those cells and everything downstream of them, in dependency order. Values
//! are cached, so reading any cell is a hash lookup.

use crate::model::fasthash::{FastMap as HashMap, FastSet as HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::formula::ast::{Bounds, CellRef, Expr, RangeRef, StructRef};
use crate::formula::eval::{evaluate_outcome, evaluate_outcome_shifted, EvalContext, Outcome, RowState};
use crate::formula::value::{Array, ErrorKind, Value, MAX_ARRAY_CELLS};
use crate::model::address::{parse_a1, MAX_COL, MAX_ROW};
use crate::model::cell::{CellInput, Formula};
use crate::model::deps::{CellKey, DepGraph, SheetId, Target};
use crate::model::layout::{CellFormat, FmtKey, SheetFormats, SheetLayout, StyleTable};
use crate::model::rules::SheetRules;
use crate::model::names::{unique_columns, validate_name, DefinedName, NameInfo, Table, TableInfo};
use crate::model::sheet::{Sheet, Visibility};

mod shift;
pub use shift::Axis;

/// How deep names may refer to other names before it counts as a loop.
const MAX_NAME_DEPTH: u32 = 16;

/// Edits touching more cells than this recalculate everything in one pass,
/// which is cheaper than tracing each cell's dependents (e.g. loading a file).
const BULK_EDIT: usize = 2_000;

/// Recalculation passes allowed for spills feeding other formulas (a spill
/// that keeps moving because of what it feeds stops here).
const MAX_SPILL_PASSES: usize = 16;

/// A wave of at least this many formulas is evaluated on several threads;
/// below it, starting threads costs more than it saves.
const PARALLEL_WAVE: usize = 4_096;
/// Formulas evaluated per parallel step (bounds the results held at once).
const PARALLEL_CHUNK: usize = 65_536;

/// A dynamic-array result: the area it fills and its values.
#[derive(Debug, Clone)]
struct Spill {
    bounds: Bounds,
    values: Arc<Array>,
}

/// Files read by SQL(), kept until they change on disk.
/// Results of formula cells, keyed by the packed cell (8 bytes, one hash
/// step) rather than the three-field key.
#[derive(Debug, Clone, Default)]
struct Values(crate::model::fasthash::WordMap<Value>);

impl Values {
    fn get(&self, key: &CellKey) -> Option<&Value> {
        self.0.get(&crate::model::deps::pack(*key))
    }

    fn insert(&mut self, key: CellKey, v: Value) {
        self.0.insert(crate::model::deps::pack(key), v);
    }

    fn remove(&mut self, key: &CellKey) {
        self.0.remove(&crate::model::deps::pack(*key));
    }

    fn iter(&self) -> impl Iterator<Item = (CellKey, &Value)> {
        self.0.iter().map(|(&w, v)| (crate::model::deps::unpack(w), v))
    }

    fn retain(&mut self, mut keep: impl FnMut(&CellKey, &mut Value) -> bool) {
        self.0.retain(|&w, v| keep(&crate::model::deps::unpack(w), v));
    }
}

/// Tables read from files by SQL(), by path. Behind a lock so formulas can
/// be evaluated on several threads.
#[derive(Debug, Default)]
struct FileCache(std::sync::Mutex<FileTables>);

/// Path → (modification time when read, the table).
type FileTables = HashMap<PathBuf, (Option<SystemTime>, Arc<Array>)>;

impl FileCache {
    fn lock(&self) -> std::sync::MutexGuard<'_, FileTables> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Clone for FileCache {
    fn clone(&self) -> Self {
        FileCache(std::sync::Mutex::new(self.lock().clone()))
    }
}

/// Days between Excel's day 0 (1899-12-30) and 1970-01-01.
const UNIX_EPOCH_SERIAL: f64 = 25_569.0;

#[derive(Debug, Clone)]
pub struct Workbook {
    sheets: HashMap<SheetId, Sheet>,
    order: Vec<SheetId>,
    next_id: SheetId,
    /// Calculated results of formula cells.
    values: Values,
    graph: DepGraph,
    /// Formula cells that call TODAY() and so recalculate on every pass.
    volatile: HashSet<CellKey>,
    today_override: Option<f64>,
    last_recalc_count: usize,
    names: Vec<DefinedName>,
    tables: Vec<Table>,
    /// Formulas that use names or table references, with those replaced by
    /// the cells they stand for. The graph and evaluator use this version.
    bound: HashMap<CellKey, Expr>,
    /// The file this came from had VBA macros.
    has_macros: bool,
    /// Macros, document properties and custom XML from the file, written
    /// back unchanged.
    kept: Option<std::sync::Arc<crate::model::kept::KeptPackage>>,
    /// Dynamic arrays by anchor cell.
    spills: HashMap<CellKey, Spill>,
    /// Cells filled by a spill (anchors excluded) → their anchor.
    spill_owner: HashMap<CellKey, CellKey>,
    /// Anchors showing `#SPILL!`, with the area they need.
    blocked: HashMap<CellKey, Bounds>,
    /// Folder that relative file names in SQL() are read from.
    base_dir: Option<PathBuf>,
    file_cache: FileCache,
    /// Goes up whenever any value or rule may have changed (for caches
    /// kept outside the workbook, such as conditional-format statistics).
    generation: u64,
    /// Workbook structure protection.
    structure_lock: Option<crate::model::protection::WorkbookProtection>,
    /// Every distinct cell format, stored once.
    styles: StyleTable,
}

impl Default for Workbook {
    fn default() -> Self {
        Self::empty()
    }
}

impl Workbook {
    /// A workbook with one empty sheet, `Sheet1`.
    pub fn new() -> Self {
        let mut wb = Self::empty();
        wb.add_sheet("Sheet1").expect("valid default name");
        wb
    }

    /// A workbook with no sheets (for loaders that add their own).
    pub fn empty() -> Self {
        Workbook {
            sheets: HashMap::default(),
            order: Vec::new(),
            next_id: 0,
            values: Values::default(),
            graph: DepGraph::default(),
            volatile: HashSet::default(),
            today_override: None,
            last_recalc_count: 0,
            names: Vec::new(),
            tables: Vec::new(),
            bound: HashMap::default(),
            has_macros: false,
            kept: None,
            spills: HashMap::default(),
            spill_owner: HashMap::default(),
            blocked: HashMap::default(),
            base_dir: None,
            file_cache: FileCache::default(),
            generation: 0,
            structure_lock: None,
            styles: StyleTable::default(),
        }
    }

    // ------------------------------------------------------------------ sheets

    /// Sheet names are matched case-insensitively, as in Excel.
    pub fn sheet_id(&self, name: &str) -> Option<SheetId> {
        self.order.iter().copied().find(|id| self.sheets[id].name().eq_ignore_ascii_case(name))
    }

    /// Sheet names in tab order.
    pub fn sheet_names(&self) -> Vec<String> {
        self.order.iter().map(|id| self.sheets[id].name().to_string()).collect()
    }

    pub fn has_sheet(&self, name: &str) -> bool {
        self.sheet_id(name).is_some()
    }

    pub fn get_sheet(&self, name: &str) -> Option<&Sheet> {
        self.sheet_id(name).map(|id| &self.sheets[&id])
    }

    pub fn add_sheet(&mut self, name: &str) -> Result<(), String> {
        let name = validate_sheet_name(name)?;
        if self.has_sheet(&name) {
            return Err(format!("A sheet named '{}' already exists", name));
        }
        let id = self.next_id;
        self.next_id += 1;
        self.sheets.insert(id, Sheet::new(name));
        self.order.push(id);
        // Formulas that pointed at this name (and showed #REF!) now resolve.
        self.rebuild();
        Ok(())
    }

    /// Add the sheet unless it already exists.
    pub fn ensure_sheet(&mut self, name: &str) -> Result<(), String> {
        if self.has_sheet(name) { Ok(()) } else { self.add_sheet(name) }
    }

    /// Rename a sheet and update every formula that refers to it.
    pub fn rename_sheet(&mut self, old: &str, new: &str) -> Result<(), String> {
        let id = self.sheet_id(old).ok_or_else(|| format!("Sheet '{}' does not exist", old))?;
        let new = validate_sheet_name(new)?;
        if self.sheet_id(&new).is_some_and(|other| other != id) {
            return Err(format!("A sheet named '{}' already exists", new));
        }
        let old_name = self.sheets[&id].name().to_string();
        for sheet in self.sheets.values_mut() {
            for (_, input) in sheet.formulas_mut() {
                if let CellInput::Formula(f) = input {
                    rename_sheet_in(f, &old_name, &new);
                }
            }
        }
        for name in &mut self.names {
            rename_sheet_in(&mut name.formula, &old_name, &new);
        }
        // Charts plot ranges by sheet name.
        for sheet in self.sheets.values_mut() {
            let mut layout = sheet.layout().clone();
            if let Some(objects) = &layout.objects {
                let mut changed = (**objects).clone();
                changed.rename_sheet(&old_name, &new);
                layout.objects = Some(std::sync::Arc::new(changed));
            }
            for pic in &mut layout.pictures {
                if let Some(spec) = &pic.chart {
                    let mut changed = (**spec).clone();
                    changed.rename_sheet(&old_name, &new);
                    pic.chart = Some(std::sync::Arc::new(changed));
                }
            }
            if layout != *sheet.layout() {
                sheet.set_layout(layout);
            }
        }
        self.with_pivots(|p| p.rename_sheet(&old_name, &new));
        self.sheets.get_mut(&id).expect("sheet exists").set_name(new);
        self.rebuild();
        Ok(())
    }

    /// Change the kept pivot tables, if there are any.
    pub(crate) fn with_pivots(&mut self, f: impl FnOnce(&mut crate::model::kept::KeptPivots)) {
        if let Some(k) = &mut self.kept
            && !k.pivots.parts.is_empty()
        {
            f(&mut std::sync::Arc::make_mut(k).pivots);
        }
    }

    /// Delete a sheet. Formulas that referred to it show `#REF!`.
    pub fn remove_sheet(&mut self, name: &str) -> Result<(), String> {
        let id = self.sheet_id(name).ok_or_else(|| format!("Sheet '{}' does not exist", name))?;
        if self.order.len() == 1 {
            return Err("A workbook needs at least one sheet".to_string());
        }
        if self.sheets[&id].is_visible() && self.visible_count() == 1 {
            return Err("At least one sheet must stay visible: unhide another sheet first".to_string());
        }
        self.sheets.remove(&id);
        self.order.retain(|&s| s != id);
        self.values.retain(|k, _| k.sheet != id);
        self.names.retain(|n| n.scope != Some(id));
        self.tables.retain(|t| t.sheet != id);
        let name = name.to_string();
        self.with_pivots(|p| p.drop_sheet(&name, "the sheet was deleted"));
        self.rebuild();
        Ok(())
    }

    /// Names of the sheets whose tabs are shown, in tab order.
    pub fn visible_sheet_names(&self) -> Vec<String> {
        self.order
            .iter()
            .map(|id| &self.sheets[id])
            .filter(|s| s.is_visible())
            .map(|s| s.name().to_string())
            .collect()
    }

    fn visible_count(&self) -> usize {
        self.sheets.values().filter(|s| s.is_visible()).count()
    }

    fn sheet_mut(&mut self, name: &str) -> Result<(SheetId, &mut Sheet), String> {
        let id = self.sheet_id(name).ok_or_else(|| format!("Sheet '{}' does not exist", name))?;
        Ok((id, self.sheets.get_mut(&id).expect("sheet exists")))
    }

    /// Hide or show a sheet. The last visible sheet cannot be hidden.
    pub fn set_sheet_visibility(&mut self, name: &str, visibility: Visibility) -> Result<(), String> {
        let hiding = visibility != Visibility::Visible;
        let only_visible = self.visible_count() == 1;
        let (_, sheet) = self.sheet_mut(name)?;
        if hiding && sheet.is_visible() && only_visible {
            return Err("At least one sheet must stay visible".to_string());
        }
        sheet.set_visibility(visibility);
        Ok(())
    }

    /// Set or clear a sheet's tab colour (RGB).
    pub fn set_tab_color(&mut self, name: &str, color: Option<[u8; 3]>) -> Result<(), String> {
        self.sheet_mut(name)?.1.set_tab_color(color);
        Ok(())
    }

    /// Move a sheet to position `index` in the tab order (clamped).
    pub fn move_sheet(&mut self, name: &str, index: usize) -> Result<(), String> {
        let id = self.sheet_id(name).ok_or_else(|| format!("Sheet '{}' does not exist", name))?;
        self.order.retain(|&s| s != id);
        let index = index.min(self.order.len());
        self.order.insert(index, id);
        Ok(())
    }

    /// Position of a sheet in the tab order.
    pub fn sheet_index(&self, name: &str) -> Option<usize> {
        let id = self.sheet_id(name)?;
        self.order.iter().position(|&s| s == id)
    }

    /// Copy a sheet (cells, tab colour and its sheet-level names) next to
    /// the original. Without a new name it is called `Name (2)`, `Name (3)`…
    /// Returns the new sheet's name.
    pub fn duplicate_sheet(&mut self, name: &str, new_name: Option<&str>) -> Result<String, String> {
        let src = self.sheet_id(name).ok_or_else(|| format!("Sheet '{}' does not exist", name))?;
        let src_name = self.sheets[&src].name().to_string();
        let target = match new_name {
            Some(n) => validate_sheet_name(n)?,
            None => {
                let mut n = 2;
                loop {
                    let suffix = format!(" ({})", n);
                    let room = 31 - suffix.chars().count();
                    let candidate: String = src_name.chars().take(room).collect::<String>() + suffix.as_str();
                    if !self.has_sheet(&candidate) {
                        break candidate;
                    }
                    n += 1;
                }
            }
        };
        if self.has_sheet(&target) {
            return Err(format!("A sheet named '{}' already exists", target));
        }
        let id = self.next_id;
        self.next_id += 1;
        let mut copy = Sheet::new(target.clone());
        copy.set_tab_color(self.sheets[&src].tab_color());
        copy.set_rules(self.sheets[&src].rules().clone());
        copy.set_protection(self.sheets[&src].protection().cloned());
        *copy.formats_mut() = self.sheets[&src].formats().clone();
        let mut layout = self.sheets[&src].layout().clone();
        // Macros tell sheets apart by code name: the copy gets none.
        layout.code_name = None;
        copy.set_layout(layout);
        for ((col, row), input) in self.sheets[&src].iter_cells() {
            copy.put(col, row, input.clone());
        }
        self.sheets.insert(id, copy);
        let pos = self.order.iter().position(|&s| s == src).map_or(self.order.len(), |p| p + 1);
        self.order.insert(pos, id);
        let local: Vec<DefinedName> = self
            .names
            .iter()
            .filter(|n| n.scope == Some(src))
            .map(|n| DefinedName { scope: Some(id), ..n.clone() })
            .collect();
        self.names.extend(local);
        self.rebuild();
        Ok(target)
    }

    // ------------------------------------------------------------------ names

    /// Define (or redefine) a name. `scope: None` makes it workbook-wide.
    /// `refers_to` is a formula such as `=Sheet1!$A$1:$A$10` or `=0.15`;
    /// references without a sheet are taken to be on `base_sheet` (default:
    /// the scope sheet, else the first sheet).
    pub fn define_name(
        &mut self,
        name: &str,
        scope: Option<&str>,
        refers_to: &str,
        base_sheet: Option<&str>,
    ) -> Result<(), String> {
        let name = validate_name(name)?;
        if self.tables.iter().any(|t| t.name.eq_ignore_ascii_case(&name)) {
            return Err(format!("'{}' is already the name of a table", name));
        }
        let scope_id = match scope {
            Some(s) => Some(self.sheet_id(s).ok_or_else(|| format!("Sheet '{}' does not exist", s))?),
            None => None,
        };
        let base = base_sheet
            .or(scope)
            .map(str::to_string)
            .or_else(|| self.sheet_names().into_iter().next())
            .ok_or("The workbook has no sheets")?;
        let base = self.get_sheet(&base).map(|s| s.name().to_string()).unwrap_or(base);
        let text = refers_to.trim();
        let text = text.strip_prefix('=').unwrap_or(text);
        let mut formula = Formula::new(text);
        if let Some(e) = formula.error() {
            return Err(format!("'{}' is not a valid reference or formula: {}", text, e));
        }
        if let Some(expr) = formula.expr_mut() {
            expr.walk_mut(&mut |e| {
                let sheet = match e {
                    Expr::Ref(r) => &mut r.sheet,
                    Expr::Range(r) => &mut r.sheet,
                    _ => return,
                };
                sheet.get_or_insert_with(|| base.clone());
            });
        }
        formula.refresh_source();
        let entry = DefinedName { name: name.clone(), scope: scope_id, formula };
        match self.names.iter_mut().find(|n| n.scope == scope_id && n.name.eq_ignore_ascii_case(&name)) {
            Some(existing) => *existing = entry,
            None => self.names.push(entry),
        }
        self.rebuild();
        Ok(())
    }

    pub fn delete_name(&mut self, name: &str, scope: Option<&str>) -> Result<(), String> {
        let scope_id = match scope {
            Some(s) => Some(self.sheet_id(s).ok_or_else(|| format!("Sheet '{}' does not exist", s))?),
            None => None,
        };
        let before = self.names.len();
        self.names.retain(|n| !(n.scope == scope_id && n.name.eq_ignore_ascii_case(name)));
        if self.names.len() == before {
            return Err(format!("There is no name '{}'", name));
        }
        self.rebuild();
        Ok(())
    }

    /// Every defined name, workbook-wide ones first, alphabetically.
    pub fn names(&self) -> Vec<NameInfo> {
        let mut out: Vec<NameInfo> = self
            .names
            .iter()
            .map(|n| NameInfo {
                name: n.name.clone(),
                scope: n.scope.and_then(|id| self.sheets.get(&id)).map(|s| s.name().to_string()),
                refers_to: n.formula.source().to_string(),
            })
            .collect();
        out.sort_by_key(|n| (n.scope.is_some(), n.name.to_lowercase()));
        out
    }

    /// The block of cells a name (or table) means when used on `from_sheet`,
    /// for "go to". `None` if it is unknown or not a plain reference.
    pub fn name_target(&self, name: &str, from_sheet: &str) -> Option<(String, Bounds)> {
        let id = self.sheet_id(from_sheet)?;
        let key = CellKey::new(id, 0, 0);
        let mut expr = self.name_expansion(name, key, 0);
        while let Expr::Paren(inner) = expr {
            expr = *inner;
        }
        let (sheet, bounds) = match &expr {
            Expr::Ref(r) => (r.sheet.clone(), Bounds::cell(r.col, r.row)),
            Expr::Range(r) => (r.sheet.clone(), r.bounds()),
            _ => return None,
        };
        let sheet = sheet.unwrap_or_else(|| from_sheet.to_string());
        let canonical = self.get_sheet(&sheet)?.name().to_string();
        Some((canonical, bounds))
    }

    // ----------------------------------------------------------------- tables

    /// Make `bounds` on `sheet` a table: its first row is the header.
    /// Blank or repeated headers are filled in (`Column2`, `Qty2`).
    pub fn add_table(&mut self, name: &str, sheet: &str, bounds: Bounds, totals_row: bool) -> Result<(), String> {
        let id = self.sheet_id(sheet).ok_or_else(|| format!("Sheet '{}' does not exist", sheet))?;
        let headers: Vec<String> =
            (bounds.c0..=bounds.c1).map(|c| self.value_at(CellKey::new(id, c, bounds.r0)).display()).collect();
        let columns = unique_columns(&headers);
        let fixes: Vec<(u32, u32, CellInput)> = columns
            .iter()
            .zip(&headers)
            .enumerate()
            .filter(|(_, (col, header))| col != header)
            .map(|(i, (col, _))| (bounds.c0 + i as u32, bounds.r0, CellInput::Text(col.clone())))
            .collect();
        self.insert_table(Table { name: name.to_string(), sheet: id, bounds, columns, totals_row })?;
        let sheet_name = self.sheets[&id].name().to_string();
        if !fixes.is_empty() {
            self.set_cells(&sheet_name, fixes)?;
        }
        Ok(())
    }

    /// Add a table whose column names are already known (file loaders).
    pub(crate) fn add_table_with_columns(
        &mut self,
        name: &str,
        sheet: &str,
        bounds: Bounds,
        columns: Vec<String>,
        totals_row: bool,
    ) -> Result<(), String> {
        let id = self.sheet_id(sheet).ok_or_else(|| format!("Sheet '{}' does not exist", sheet))?;
        if columns.len() as u32 != bounds.width() {
            return Err(format!("Table '{}' has {} columns but {} names", name, bounds.width(), columns.len()));
        }
        self.insert_table(Table { name: name.to_string(), sheet: id, bounds, columns: unique_columns(&columns), totals_row })
    }

    fn insert_table(&mut self, mut table: Table) -> Result<(), String> {
        table.name = validate_name(&table.name)?;
        let lower = table.name.to_lowercase();
        if self.tables.iter().any(|t| t.name.to_lowercase() == lower) || self.names.iter().any(|n| n.name.to_lowercase() == lower) {
            return Err(format!("The name '{}' is already used", table.name));
        }
        let min_rows = if table.totals_row { 3 } else { 2 };
        if table.bounds.height() < min_rows {
            return Err("A table needs a header row and at least one row of data".to_string());
        }
        let b = table.bounds;
        if let Some(other) = self.tables.iter().find(|t| {
            t.sheet == table.sheet && t.bounds.c0 <= b.c1 && b.c0 <= t.bounds.c1 && t.bounds.r0 <= b.r1 && b.r0 <= t.bounds.r1
        }) {
            return Err(format!("This overlaps table '{}'", other.name));
        }
        self.tables.push(table);
        self.rebuild();
        Ok(())
    }

    /// Turn a table back into plain cells, like Excel's "Convert to Range":
    /// formulas that used it are rewritten with ordinary references
    /// (`Stock[Qty]` → `$B$2:$B$3`), so every result stays the same.
    pub fn remove_table(&mut self, name: &str) -> Result<(), String> {
        let index = self
            .tables
            .iter()
            .position(|t| t.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("There is no table '{}'", name))?;
        let uses_table = |wb: &Workbook, r: &StructRef, key: CellKey| {
            wb.find_table(r, key).is_some_and(|t| std::ptr::eq(t, &wb.tables[index]))
        };
        let rewrite = |wb: &Workbook, f: &Formula, key: CellKey| -> Option<Formula> {
            let mut expr = f.expr()?.into_owned();
            let mut changed = false;
            expr.walk_mut(&mut |e| {
                if let Expr::Structured(r) = e
                    && uses_table(wb, r, key)
                {
                    let mut plain = wb.structured_expansion(r, key);
                    // Same-sheet references read better without the sheet name.
                    if wb.tables[index].sheet == key.sheet {
                        match &mut plain {
                            Expr::Ref(c) => c.sheet = None,
                            Expr::Range(rg) => rg.sheet = None,
                            _ => {}
                        }
                    }
                    *e = plain;
                    changed = true;
                }
            });
            changed.then(|| Formula::from_expr(expr))
        };

        let mut cells = Vec::new();
        for (&id, sheet) in &self.sheets {
            for ((col, row), input) in sheet.iter_cells() {
                if let CellInput::Formula(f) = input
                    && let Some(new) = rewrite(self, f, CellKey::new(id, col, row))
                {
                    cells.push((id, col, row, new));
                }
            }
        }
        let mut names = Vec::new();
        for (i, n) in self.names.iter().enumerate() {
            let sheet = n.scope.or_else(|| self.order.first().copied());
            if let Some(id) = sheet
                && let Some(new) = rewrite(self, &n.formula, CellKey::new(id, 0, 0))
            {
                names.push((i, new));
            }
        }
        for (id, col, row, f) in cells {
            if let Some(sheet) = self.sheets.get_mut(&id) {
                sheet.put(col, row, CellInput::Formula(f));
            }
        }
        for (i, f) in names {
            self.names[i].formula = f;
        }
        self.tables.remove(index);
        self.rebuild();
        Ok(())
    }

    pub fn tables(&self) -> Vec<TableInfo> {
        self.tables.iter().map(|t| t.info(self.sheets[&t.sheet].name())).collect()
    }

    /// The table covering a cell, if any.
    pub fn table_at(&self, sheet: &str, col: u32, row: u32) -> Option<TableInfo> {
        let id = self.sheet_id(sheet)?;
        self.tables
            .iter()
            .find(|t| t.sheet == id && t.bounds.contains(col, row))
            .map(|t| t.info(self.sheets[&id].name()))
    }

    /// Did the file this was loaded from contain VBA macros?
    pub fn has_macros(&self) -> bool {
        self.has_macros
    }

    pub(crate) fn set_has_macros(&mut self, yes: bool) {
        self.has_macros = yes;
    }

    /// Parts of the file kept unchanged for the next save.
    pub fn kept_package(&self) -> Option<&crate::model::kept::KeptPackage> {
        self.kept.as_deref()
    }

    pub(crate) fn set_kept_package(&mut self, kept: crate::model::kept::KeptPackage) {
        self.kept = (!kept.is_empty()).then(|| std::sync::Arc::new(kept));
    }

    /// Will saving as `.xlsm` keep the macros?
    pub fn macros_kept(&self) -> bool {
        self.kept_package().is_some_and(|k| k.vba.is_some())
    }

    // ---------------------------------------------------------------- binding

    /// A formula with its names and table references replaced by the cells
    /// they stand for, as evaluated in `key`. `None` if it uses neither.
    fn bind_formula(&self, key: CellKey, f: &Formula) -> Option<Expr> {
        let (template, ..) = f.parts()?;
        let mut needs = false;
        template.walk(&mut |e| needs |= matches!(e, Expr::Name(_) | Expr::Structured(_)));
        if !needs {
            return None;
        }
        self.bind(key, &*f.expr()?)
    }

    fn bind(&self, key: CellKey, expr: &Expr) -> Option<Expr> {
        let mut needs = false;
        expr.walk(&mut |e| needs |= matches!(e, Expr::Name(_) | Expr::Structured(_)));
        if !needs {
            return None;
        }
        let mut bound = expr.clone();
        self.expand(&mut bound, key, 0);
        Some(bound)
    }

    /// The formula of a cell as the engine sees it (names and table
    /// references resolved). File writers use this for formats that have no
    /// table references.
    pub fn bound_formula(&self, sheet: &str, col: u32, row: u32) -> Option<Expr> {
        let id = self.sheet_id(sheet)?;
        let key = CellKey::new(id, col, row);
        if let Some(e) = self.bound.get(&key) {
            return Some(e.clone());
        }
        self.sheets[&id].get_input(col, row).as_formula()?.expr().map(std::borrow::Cow::into_owned)
    }

    /// Resolve only the table references in a formula (names stay), as the
    /// formula would be read in `sheet` at (`col`, `row`).
    pub fn resolve_tables(&self, sheet: &str, col: u32, row: u32, expr: &Expr) -> Expr {
        let mut out = expr.clone();
        let Some(id) = self.sheet_id(sheet) else {
            return out;
        };
        let key = CellKey::new(id, col, row);
        out.walk_mut(&mut |e| {
            if let Expr::Structured(r) = e {
                *e = self.structured_expansion(r, key);
            }
        });
        out
    }

    /// For file writers: the table a structured reference means at a cell,
    /// so `[@Qty]` can be written as `Sales[[#This Row],[Qty]]`.
    pub fn table_for_reference(&self, sheet: &str, col: u32, row: u32, r: &StructRef) -> Option<String> {
        let id = self.sheet_id(sheet)?;
        self.find_table(r, CellKey::new(id, col, row)).map(|t| t.name.clone())
    }

    fn expand(&self, expr: &mut Expr, key: CellKey, depth: u32) {
        self.expand_in(expr, key, depth, &mut Vec::new());
    }

    /// Replace names and table references, leaving alone names that are
    /// LET variables or LAMBDA parameters where they are in scope.
    fn expand_in(&self, e: &mut Expr, key: CellKey, depth: u32, scope: &mut Vec<String>) {
        match e {
            Expr::Name(n) if scope.iter().any(|s| s.eq_ignore_ascii_case(n)) => {}
            Expr::Name(n) => *e = self.name_expansion(n, key, depth),
            Expr::Structured(r) => *e = self.structured_expansion(r, key),
            Expr::Call(name, args) if name == "LET" || name == "LAMBDA" => {
                let before = scope.len();
                let last = args.len().saturating_sub(1);
                let lambda = name == "LAMBDA";
                for (i, a) in args.iter_mut().enumerate() {
                    let is_param = i < last && (lambda || i % 2 == 0);
                    match a {
                        Expr::Name(p) if is_param => scope.push(p.clone()),
                        _ => self.expand_in(a, key, depth, scope),
                    }
                }
                scope.truncate(before);
            }
            Expr::Paren(x) | Expr::Unary(_, x) | Expr::Percent(x) => self.expand_in(x, key, depth, scope),
            Expr::Binary(_, a, b) => {
                self.expand_in(a, key, depth, scope);
                self.expand_in(b, key, depth, scope);
            }
            Expr::Call(_, args) => args.iter_mut().for_each(|a| self.expand_in(a, key, depth, scope)),
            Expr::Array(rows) => rows.iter_mut().flatten().for_each(|a| self.expand_in(a, key, depth, scope)),
            Expr::Invoke(callee, args) => {
                self.expand_in(callee, key, depth, scope);
                args.iter_mut().for_each(|a| self.expand_in(a, key, depth, scope));
            }
            _ => {}
        }
    }

    fn find_name(&self, name: &str, sheet: SheetId) -> Option<&DefinedName> {
        let matching = |n: &&DefinedName| n.name.eq_ignore_ascii_case(name);
        self.names
            .iter()
            .filter(matching)
            .find(|n| n.scope == Some(sheet))
            .or_else(|| self.names.iter().filter(matching).find(|n| n.scope.is_none()))
    }

    fn name_expansion(&self, name: &str, key: CellKey, depth: u32) -> Expr {
        if let Some(defined) = self.find_name(name, key.sheet) {
            if depth >= MAX_NAME_DEPTH {
                return Expr::Error(ErrorKind::Name);
            }
            let Some(expr) = defined.formula.expr() else {
                return Expr::Error(ErrorKind::Name);
            };
            let mut expr = expr.into_owned();
            self.expand(&mut expr, key, depth + 1);
            return match expr {
                e @ (Expr::Ref(_) | Expr::Range(_) | Expr::Error(_) | Expr::Number(_) | Expr::Text(_) | Expr::Bool(_)) => e,
                other => Expr::Paren(Box::new(other)),
            };
        }
        if let Some(table) = self.tables.iter().find(|t| t.name.eq_ignore_ascii_case(name)) {
            return self.table_expr(table, table.resolve("", key.row));
        }
        Expr::Name(name.to_string())
    }

    fn find_table(&self, r: &StructRef, key: CellKey) -> Option<&Table> {
        match &r.table {
            Some(name) => self.tables.iter().find(|t| t.name.eq_ignore_ascii_case(name)),
            // `[@Qty]` without a table name: the table the formula sits in.
            None => self.tables.iter().find(|t| t.sheet == key.sheet && t.bounds.contains(key.col, key.row)),
        }
    }

    fn structured_expansion(&self, r: &StructRef, key: CellKey) -> Expr {
        match self.find_table(r, key) {
            Some(table) => self.table_expr(table, table.resolve(&r.spec, key.row)),
            None => Expr::Error(ErrorKind::Ref),
        }
    }

    fn table_expr(&self, table: &Table, bounds: Result<Bounds, ErrorKind>) -> Expr {
        let b = match bounds {
            Ok(b) => b,
            Err(e) => return Expr::Error(e),
        };
        let sheet = Some(self.sheets[&table.sheet].name().to_string());
        let cell = |col, row| CellRef { sheet: None, col, row, abs_col: true, abs_row: true };
        if b.area() == 1 {
            return Expr::Ref(CellRef { sheet, ..cell(b.c0, b.r0) });
        }
        Expr::range(RangeRef { sheet, start: cell(b.c0, b.r0), end: cell(b.c1, b.r1), whole_columns: false, whole_rows: false })
    }

    // ----------------------------------------------------------------- reading

    /// What was entered in a cell (`Empty` for blanks or unknown sheets).
    pub fn input(&self, sheet: &str, col: u32, row: u32) -> &CellInput {
        static EMPTY: CellInput = CellInput::Empty;
        self.get_sheet(sheet).map(|s| s.get_input(col, row)).unwrap_or(&EMPTY)
    }

    /// The cell's current value. Formula results are cached: this never evaluates.
    pub fn value(&self, sheet: &str, col: u32, row: u32) -> Value {
        match self.sheet_id(sheet) {
            Some(id) => self.value_at(CellKey::new(id, col, row)),
            None => Value::Error(ErrorKind::Ref),
        }
    }

    /// `value` with an A1 reference, e.g. `wb.value_a1("Sheet1", "B3")`.
    pub fn value_a1(&self, sheet: &str, a1: &str) -> Value {
        match parse_a1(a1) {
            Some(a) => self.value(sheet, a.col, a.row),
            None => Value::Error(ErrorKind::Ref),
        }
    }

    pub(crate) fn value_at(&self, key: CellKey) -> Value {
        let Some(sheet) = self.sheets.get(&key.sheet) else {
            return Value::Error(ErrorKind::Ref);
        };
        match sheet.get(key.col, key.row) {
            None => match self.spill_owner.get(&key).and_then(|a| self.spills.get(a)) {
                Some(sp) => sp.values.get((key.row - sp.bounds.r0) as usize, (key.col - sp.bounds.c0) as usize).clone(),
                None => Value::Empty,
            },
            Some(input) => input
                .constant_value()
                .unwrap_or_else(|| self.values.get(&key).cloned().unwrap_or_default()),
        }
    }

    /// Call `f` with a cell's value without copying it where possible (range
    /// scans visit many cells). Text constants go through `scratch`, whose
    /// buffer is reused from cell to cell.
    fn visit_value<R>(&self, key: CellKey, scratch: &mut Value, f: impl FnOnce(&Value) -> R) -> R {
        let Some(sheet) = self.sheets.get(&key.sheet) else {
            return f(&Value::Error(ErrorKind::Ref));
        };
        match sheet.get(key.col, key.row) {
            None => match self.spill_owner.get(&key).and_then(|a| self.spills.get(a)) {
                Some(sp) => f(sp.values.get((key.row - sp.bounds.r0) as usize, (key.col - sp.bounds.c0) as usize)),
                None => f(&Value::Empty),
            },
            Some(CellInput::Formula(_)) => match self.values.get(&key) {
                Some(v) => f(v),
                None => f(&Value::Empty),
            },
            Some(CellInput::Text(t)) => {
                if let Value::Text(buf) = &mut *scratch {
                    buf.clear();
                    buf.push_str(t);
                } else {
                    *scratch = Value::Text(t.clone());
                }
                f(scratch)
            }
            Some(input) => f(&input.constant_value().unwrap_or_default()),
        }
    }

    /// How many formulas the last edit recalculated (for tests and diagnostics).
    pub fn last_recalc_count(&self) -> usize {
        self.last_recalc_count
    }

    /// Fix the date TODAY() returns (an Excel serial number); `None` uses the clock.
    pub fn set_today(&mut self, serial: Option<f64>) {
        self.today_override = serial;
        self.recalculate_volatile();
    }

    /// Today as an Excel serial number (UTC).
    pub fn today(&self) -> f64 {
        self.today_override.unwrap_or_else(|| {
            let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            (secs / 86_400) as f64 + UNIX_EPOCH_SERIAL
        })
    }

    /// The current date and time as a serial number (UTC); with a fixed
    /// TODAY (tests), that day at midnight.
    pub fn now(&self) -> f64 {
        self.today_override.unwrap_or_else(|| {
            let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
            secs / 86_400.0 + UNIX_EPOCH_SERIAL
        })
    }

    // ------------------------------------------------------------------- rules

    /// A sheet's filter, hidden rows, validation and conditional formats.
    pub fn sheet_rules(&self, sheet: &str) -> Option<&SheetRules> {
        self.get_sheet(sheet).map(Sheet::rules)
    }

    /// Replace a sheet's rules. When rows are hidden or shown, formulas
    /// using SUBTOTAL or AGGREGATE are recalculated.
    pub fn set_sheet_rules(&mut self, sheet: &str, rules: SheetRules) -> Result<(), String> {
        let (id, s) = self.sheet_mut(sheet)?;
        let rows_changed = s.rules().filtered_rows != rules.filtered_rows || s.rules().hidden_rows != rules.hidden_rows;
        s.set_rules(rules);
        self.generation += 1;
        if rows_changed {
            self.recalculate_row_sensitive(id);
        }
        Ok(())
    }

    // ----------------------------------------------------------- formatting

    pub fn styles(&self) -> &StyleTable {
        &self.styles
    }

    /// The id of a format, adding it to the style table if new.
    pub fn intern_style(&mut self, format: CellFormat) -> u32 {
        self.styles.intern(format)
    }

    /// The format a cell shows (its own, its row's or its column's).
    pub fn format_at(&self, sheet: &str, col: u32, row: u32) -> &CellFormat {
        let id = self.get_sheet(sheet).map_or(0, |s| s.formats().at(col, row));
        self.styles.get(id)
    }

    /// Style id a cell shows.
    pub fn style_id_at(&self, sheet: &str, col: u32, row: u32) -> u32 {
        self.get_sheet(sheet).map_or(0, |s| s.formats().at(col, row))
    }

    pub(crate) fn styles_mut(&mut self) -> &mut StyleTable {
        &mut self.styles
    }

    /// Replace a sheet's formats (when loading a file).
    pub(crate) fn set_sheet_formats(&mut self, sheet: &str, formats: SheetFormats) -> Result<(), String> {
        let (_, s) = self.sheet_mut(sheet)?;
        *s.formats_mut() = formats;
        self.generation += 1;
        Ok(())
    }

    pub fn sheet_formats(&self, sheet: &str) -> Option<&SheetFormats> {
        self.get_sheet(sheet).map(|s| s.formats())
    }

    /// Set the style ids of several cells, columns or rows.
    pub fn set_formats(&mut self, sheet: &str, changes: &[(FmtKey, u32)]) -> Result<(), String> {
        let (_, s) = self.sheet_mut(sheet)?;
        let f = s.formats_mut();
        for &(key, id) in changes {
            f.set(key, id);
        }
        self.generation += 1;
        Ok(())
    }

    pub fn layout(&self, sheet: &str) -> Option<&SheetLayout> {
        self.get_sheet(sheet).map(|s| s.layout())
    }

    pub fn set_layout(&mut self, sheet: &str, layout: SheetLayout) -> Result<(), String> {
        let (_, s) = self.sheet_mut(sheet)?;
        s.set_layout(layout);
        self.generation += 1;
        Ok(())
    }

    /// Is a row hidden (by a filter or by hand)?
    /// Protect a sheet (`Some`) or remove its protection (`None`). Passwords
    /// are checked by the caller.
    pub fn set_sheet_protection(&mut self, sheet: &str, protection: Option<crate::model::protection::SheetProtection>) -> Result<(), String> {
        let id = self.sheet_id(sheet).ok_or_else(|| format!("Sheet '{}' does not exist", sheet))?;
        self.sheets.get_mut(&id).expect("sheet exists").set_protection(protection);
        self.generation += 1;
        Ok(())
    }

    pub fn sheet_protection(&self, sheet: &str) -> Option<&crate::model::protection::SheetProtection> {
        self.get_sheet(sheet)?.protection()
    }

    pub fn structure_lock(&self) -> Option<&crate::model::protection::WorkbookProtection> {
        self.structure_lock.as_ref()
    }

    pub fn set_structure_lock(&mut self, lock: Option<crate::model::protection::WorkbookProtection>) {
        self.structure_lock = lock;
    }

    pub fn row_hidden(&self, sheet: &str, row: u32) -> bool {
        self.get_sheet(sheet).is_some_and(|s| s.row_hidden(row))
    }

    /// Changes whenever values or rules may have changed.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn set_generation(&mut self, generation: u64) {
        self.generation = generation;
    }

    /// Rerun SUBTOTAL/AGGREGATE formulas that read `sheet`, and what follows from them.
    fn recalculate_row_sensitive(&mut self, sheet: SheetId) {
        let mut seeds = Vec::new();
        for (&id, s) in &self.sheets {
            for ((col, row), input) in s.iter_cells() {
                let Some((expr, dc, dr)) = input.as_formula().and_then(|f| f.parts()) else { continue };
                let key = CellKey::new(id, col, row);
                let (expr, dc, dr) = self.bound.get(&key).map_or((expr, dc, dr), |b| (b, 0, 0));
                let mut uses = false;
                expr.walk(&mut |e| uses |= matches!(e, Expr::Call(n, _) if n == "SUBTOTAL" || n == "AGGREGATE"));
                if uses && (id == sheet || self.references(id, expr, dc, dr).iter().any(|t| matches!(t, Target::Cell(k) if k.sheet == sheet) || matches!(t, Target::Area(s, _) if *s == sheet))) {
                    seeds.push(key);
                }
            }
        }
        if seeds.is_empty() {
            return;
        }
        let mut dirty = self.graph.dependents(&seeds);
        dirty.extend(seeds);
        self.recalculate(dirty);
    }

    /// Evaluate formula text (without `=`) as if it were in a cell, without
    /// storing it. Used by validation and conditional formatting.
    pub fn evaluate_at(&self, sheet: &str, col: u32, row: u32, formula: &str) -> Result<Outcome, String> {
        let id = self.sheet_id(sheet).ok_or_else(|| format!("Sheet '{}' does not exist", sheet))?;
        let expr = crate::formula::parser::parse_formula(formula.trim().trim_start_matches('='))?;
        Ok(self.evaluate_expr_at(id, col, row, &expr))
    }

    /// [`Workbook::evaluate_at`] for a parsed formula. With `pending`, the
    /// formula's own cell reads as that value (a validation rule checking
    /// an entry before it is stored).
    pub fn evaluate_expr_at_sheet(&self, sheet: &str, col: u32, row: u32, expr: &Expr, pending: Option<&Value>) -> Option<Outcome> {
        let id = self.sheet_id(sheet)?;
        let key = CellKey::new(id, col, row);
        let bound = self.bind(key, expr);
        let ctx = Context { wb: self, key, pending: pending.map(|v| (key, v.clone())) };
        Some(evaluate_outcome(bound.as_ref().unwrap_or(expr), &ctx))
    }

    fn evaluate_expr_at(&self, id: SheetId, col: u32, row: u32, expr: &Expr) -> Outcome {
        let key = CellKey::new(id, col, row);
        let bound = self.bind(key, expr);
        evaluate_outcome(bound.as_ref().unwrap_or(expr), &Context { wb: self, key, pending: None })
    }

    // ------------------------------------------------------------ auditing

    fn sheet_name_of(&self, id: SheetId) -> String {
        self.sheets.get(&id).map(|s| s.name().to_string()).unwrap_or_default()
    }

    /// What a formula cell reads directly, as (sheet, area), in the order
    /// the formula mentions them.
    pub fn precedents_of(&self, sheet: &str, col: u32, row: u32) -> Vec<(String, Bounds)> {
        let Some(id) = self.sheet_id(sheet) else { return Vec::new() };
        let mut out: Vec<(String, Bounds)> = Vec::new();
        for t in self.graph.precedents(CellKey::new(id, col, row)) {
            let item = match *t {
                Target::Cell(k) => (self.sheet_name_of(k.sheet), Bounds::cell(k.col, k.row)),
                Target::Area(s, b) => (self.sheet_name_of(s), b),
            };
            if !out.contains(&item) {
                out.push(item);
            }
        }
        out
    }

    /// Formula cells that read (`col`, `row`) directly, in sheet order.
    pub fn dependents_of(&self, sheet: &str, col: u32, row: u32) -> Vec<(String, u32, u32)> {
        let Some(id) = self.sheet_id(sheet) else { return Vec::new() };
        let mut keys = HashSet::default();
        self.graph.for_each_reader(CellKey::new(id, col, row), &mut |k| {
            keys.insert(k);
        });
        self.sorted_cells(keys)
    }

    fn sorted_cells(&self, keys: HashSet<CellKey>) -> Vec<(String, u32, u32)> {
        let mut keys: Vec<CellKey> = keys.into_iter().collect();
        let pos = |id: SheetId| self.order.iter().position(|&s| s == id).unwrap_or(usize::MAX);
        keys.sort_by_key(|k| (pos(k.sheet), k.row, k.col));
        keys.into_iter().map(|k| (self.sheet_name_of(k.sheet), k.col, k.row)).collect()
    }

    /// Cells on a circular reference (each one ends up reading itself),
    /// not those that only read from one.
    pub fn circular_cells(&self) -> Vec<(String, u32, u32)> {
        let circ = Value::Error(ErrorKind::Circular);
        let mut found = HashSet::default();
        for (k, v) in self.values.iter() {
            if *v == circ && !found.contains(&k) && self.graph.dependents(&[k]).contains(&k) {
                found.insert(k);
            }
        }
        self.sorted_cells(found)
    }

    // ------------------------------------------------------------ dynamic arrays

    /// The area the dynamic array anchored at a cell fills, if it spills.
    pub fn spill_range(&self, sheet: &str, col: u32, row: u32) -> Option<Bounds> {
        let id = self.sheet_id(sheet)?;
        self.spills.get(&CellKey::new(id, col, row)).map(|s| s.bounds)
    }

    /// The anchor of the spill covering a cell (the cell itself for an anchor).
    pub fn spill_anchor(&self, sheet: &str, col: u32, row: u32) -> Option<(u32, u32)> {
        let id = self.sheet_id(sheet)?;
        let key = CellKey::new(id, col, row);
        if self.spills.contains_key(&key) {
            return Some((col, row));
        }
        self.spill_owner.get(&key).map(|a| (a.col, a.row))
    }

    /// The area a formula needs to spill into when it shows `#SPILL!`.
    pub fn blocked_spill(&self, sheet: &str, col: u32, row: u32) -> Option<Bounds> {
        let id = self.sheet_id(sheet)?;
        self.blocked.get(&CellKey::new(id, col, row)).copied()
    }

    /// Largest (col, row) holding data on a sheet, spilled values included.
    /// How many cells are filled, on every sheet.
    pub fn cell_total(&self) -> usize {
        self.sheets.values().map(|s| s.cell_count()).sum()
    }

    pub fn used_extent(&self, sheet: &str) -> Option<(u32, u32)> {
        let id = self.sheet_id(sheet)?;
        let mut extent = self.sheets[&id].used_extent();
        for (k, sp) in &self.spills {
            if k.sheet == id {
                let (c, r) = (sp.bounds.c1, sp.bounds.r1);
                extent = Some(extent.map_or((c, r), |(mc, mr)| (mc.max(c), mr.max(r))));
            }
        }
        extent
    }

    /// Positions inside `bounds` that hold data, spilled values included,
    /// sorted row by row.
    pub fn filled_cells(&self, sheet: &str, bounds: Bounds) -> Vec<(u32, u32)> {
        match self.sheet_id(sheet) {
            Some(id) => self.filled_in(id, bounds),
            None => Vec::new(),
        }
    }

    fn filled_in(&self, id: SheetId, bounds: Bounds) -> Vec<(u32, u32)> {
        let mut cells = self.sheets[&id].cells_in(bounds);
        let mut extra = false;
        for (k, sp) in &self.spills {
            let b = sp.bounds;
            if k.sheet != id || b.c0 > bounds.c1 || bounds.c0 > b.c1 || b.r0 > bounds.r1 || bounds.r0 > b.r1 {
                continue;
            }
            for r in b.r0.max(bounds.r0)..=b.r1.min(bounds.r1) {
                for c in b.c0.max(bounds.c0)..=b.c1.min(bounds.c1) {
                    if (c, r) != (k.col, k.row) {
                        cells.push((c, r));
                        extra = true;
                    }
                }
            }
        }
        if extra {
            cells.sort_unstable_by_key(|&(c, r)| (r, c));
            cells.dedup();
        }
        cells
    }

    /// `A1#` references replaced by the ranges they cover now (for file
    /// formats that cannot express them).
    pub fn resolve_spill_refs(&self, sheet: &str, expr: &Expr) -> Expr {
        let mut out = expr.clone();
        out.walk_mut(&mut |e| {
            if let Expr::Spill(r) = e {
                let target = r.sheet.as_deref().unwrap_or(sheet);
                *e = match self.spill_range(target, r.col, r.row) {
                    Some(b) => Expr::range(RangeRef {
                        sheet: r.sheet.clone(),
                        start: CellRef { sheet: None, col: b.c0, row: b.r0, abs_col: r.abs_col, abs_row: r.abs_row },
                        end: CellRef { sheet: None, col: b.c1, row: b.r1, abs_col: r.abs_col, abs_row: r.abs_row },
                        whole_columns: false,
                        whole_rows: false,
                    }),
                    None => Expr::Error(ErrorKind::Ref),
                };
            }
        });
        out
    }

    /// The folder relative file names in SQL() are read from.
    pub fn set_base_dir(&mut self, dir: Option<&Path>) {
        let dir = dir.map(Path::to_path_buf);
        if dir != self.base_dir {
            self.base_dir = dir;
            self.file_cache.lock().clear();
            self.recalculate_volatile();
        }
    }

    /// Remove an anchor's spill; returns the area it covered.
    fn clear_spill(&mut self, key: CellKey) -> Option<Bounds> {
        let sp = self.spills.remove(&key)?;
        let b = sp.bounds;
        for r in b.r0..=b.r1 {
            for c in b.c0..=b.c1 {
                self.spill_owner.remove(&CellKey::new(key.sheet, c, r));
            }
        }
        Some(b)
    }

    /// Would an array anchored at `key` over `b` run into data or another spill?
    fn spill_is_blocked(&self, key: CellKey, b: Bounds) -> bool {
        let sheet = &self.sheets[&key.sheet];
        if sheet.cells_in(b).into_iter().any(|(c, r)| (c, r) != (key.col, key.row)) {
            return true;
        }
        self.spills.iter().any(|(k, sp)| {
            *k != key && k.sheet == key.sheet && sp.bounds.c0 <= b.c1 && b.c0 <= sp.bounds.c1 && sp.bounds.r0 <= b.r1 && b.r0 <= sp.bounds.r1
        })
    }

    /// Store a formula's result. Returns the area whose values changed when
    /// a spill appeared, moved, changed or went away.
    fn apply_outcome(&mut self, key: CellKey, outcome: Outcome) -> Vec<Bounds> {
        let arr = match outcome {
            Outcome::Value(v) => {
                self.values.insert(key, v);
                self.blocked.remove(&key);
                return self.clear_spill(key).into_iter().collect();
            }
            Outcome::Array(a) => a,
        };
        let c1 = u64::from(key.col) + arr.cols() as u64 - 1;
        let r1 = u64::from(key.row) + arr.rows() as u64 - 1;
        if c1 > u64::from(MAX_COL) || r1 > u64::from(MAX_ROW) {
            self.values.insert(key, Value::Error(ErrorKind::Spill));
            self.blocked.remove(&key);
            return self.clear_spill(key).into_iter().collect();
        }
        let b = Bounds { c0: key.col, r0: key.row, c1: c1 as u32, r1: r1 as u32 };
        if self.spill_is_blocked(key, b) {
            self.values.insert(key, Value::Error(ErrorKind::Spill));
            self.blocked.insert(key, b);
            return self.clear_spill(key).into_iter().collect();
        }
        self.blocked.remove(&key);
        self.values.insert(key, arr.get(0, 0).clone());
        if let Some(old) = self.spills.get(&key)
            && old.bounds == b
            && *old.values == *arr
        {
            return Vec::new();
        }
        let mut changed: Vec<Bounds> = self.clear_spill(key).into_iter().collect();
        for r in b.r0..=b.r1 {
            for c in b.c0..=b.c1 {
                if (c, r) != (key.col, key.row) {
                    self.spill_owner.insert(CellKey::new(key.sheet, c, r), key);
                }
            }
        }
        self.spills.insert(key, Spill { bounds: b, values: arr });
        changed.push(b);
        changed
    }

    /// Anchors to recalculate because `changed` cells sit in their spill
    /// area or in the area they could not spill into.
    fn spill_anchors_touching(&self, changed: &[CellKey]) -> HashSet<CellKey> {
        let mut out = HashSet::default();
        for k in changed {
            if let Some(a) = self.spill_owner.get(k) {
                out.insert(*a);
            }
            for (a, b) in &self.blocked {
                if a.sheet == k.sheet && b.contains(k.col, k.row) {
                    out.insert(*a);
                }
            }
        }
        out
    }

    /// Formulas to rerun because spill areas changed: their direct readers,
    /// and anchors that were blocked by them.
    fn readers_of_changed(&self, changed: &[(SheetId, Bounds)]) -> HashSet<CellKey> {
        let mut out = HashSet::default();
        for &(sheet, b) in changed {
            out.extend(self.graph.readers_of_area(sheet, b));
            for (a, bb) in &self.blocked {
                if a.sheet == sheet && bb.c0 <= b.c1 && b.c0 <= bb.c1 && bb.r0 <= b.r1 && b.r0 <= bb.r1 {
                    out.insert(*a);
                }
            }
        }
        out
    }

    /// The values in a block of cells (spills included).
    fn block(&self, sheet: SheetId, b: Bounds) -> Result<Arc<Array>, String> {
        let (rows, cols) = (b.height() as usize, b.width() as usize);
        if rows.saturating_mul(cols) > MAX_ARRAY_CELLS {
            return Err("range is too large".into());
        }
        let mut data = Vec::with_capacity(rows * cols);
        for r in b.r0..=b.r1 {
            for c in b.c0..=b.c1 {
                data.push(self.value_at(CellKey::new(sheet, c, r)));
            }
        }
        Array::new(rows, cols, data).map(Arc::new).map_err(|e| e.description().to_string())
    }

    /// Read a file for SQL(): its first sheet's used area.
    fn file_table(&self, name: &str) -> Result<Arc<Array>, String> {
        let raw = Path::new(name);
        let path = if raw.is_absolute() { raw.to_path_buf() } else { self.base_dir.clone().unwrap_or_default().join(raw) };
        let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if let Some((when, arr)) = self.file_cache.lock().get(&path)
            && *when == modified
        {
            return Ok(arr.clone());
        }
        if !path.is_file() {
            return Err(format!("Unknown table or file '{}'", name));
        }
        let loaded = crate::io::load(&path, &crate::model::cell::ParseRules::default())?;
        let wb = loaded.workbook;
        let first = wb.sheet_names().into_iter().next().ok_or("the file has no sheets")?;
        let id = wb.sheet_id(&first).ok_or("the file has no sheets")?;
        let (c1, r1) = wb.used_extent(&first).ok_or_else(|| format!("'{}' is empty", name))?;
        let arr = wb.block(id, Bounds { c0: 0, r0: 0, c1, r1 })?;
        self.file_cache.lock().insert(path, (modified, arr.clone()));
        Ok(arr)
    }

    // ----------------------------------------------------------------- editing

    /// Set one cell and recalculate what depends on it.
    pub fn set_cell(&mut self, sheet: &str, col: u32, row: u32, input: CellInput) -> Result<(), String> {
        self.set_cells(sheet, [(col, row, input)])
    }

    /// Set one cell from typed text (see [`CellInput::parse`]).
    pub fn set_cell_text(&mut self, sheet: &str, col: u32, row: u32, text: &str) -> Result<(), String> {
        self.set_cell(sheet, col, row, CellInput::parse(text))
    }

    /// Set many cells, then recalculate once.
    pub fn set_cells(
        &mut self,
        sheet: &str,
        cells: impl IntoIterator<Item = (u32, u32, CellInput)>,
    ) -> Result<(), String> {
        let id = self.sheet_id(sheet).ok_or_else(|| format!("Sheet '{}' does not exist", sheet))?;
        let mut changed = Vec::new();
        // A bulk edit recalculates everything, so its keys need not be kept.
        let mut bulk = false;
        for (col, row, input) in cells {
            if col > MAX_COL || row > MAX_ROW {
                // Cells already stored still get their results.
                if bulk {
                    self.recalculate_all();
                } else if !changed.is_empty() {
                    self.recalculate_after(&changed);
                }
                return Err(format!("Cell ({}, {}) is outside the sheet", col, row));
            }
            let key = CellKey::new(id, col, row);
            self.store(key, input);
            if !bulk {
                changed.push(key);
                if changed.len() > BULK_EDIT {
                    bulk = true;
                    changed = Vec::new();
                }
            }
        }
        if bulk {
            if let Some(sheet) = self.sheets.get_mut(&id) {
                sheet.compact();
            }
            self.recalculate_all();
        } else {
            self.recalculate_after(&changed);
        }
        Ok(())
    }

    /// Put an input in place and update the graph, without recalculating.
    fn store(&mut self, key: CellKey, input: CellInput) {
        let parts = input.as_formula().and_then(|f| f.parts());
        let bound = input.as_formula().and_then(|f| self.bind_formula(key, f));
        let deps = match (&bound, parts) {
            (Some(b), _) => Some((self.references(key.sheet, b, 0, 0), b.is_volatile())),
            (None, Some((e, dc, dr))) => Some((self.references(key.sheet, e, dc, dr), e.is_volatile())),
            (None, None) => None,
        };
        match bound {
            Some(b) => {
                self.bound.insert(key, b);
            }
            None => {
                self.bound.remove(&key);
            }
        }
        let is_formula = input.is_formula();
        self.sheets.get_mut(&key.sheet).expect("sheet exists").put(key.col, key.row, input);
        match deps {
            Some((targets, volatile)) => {
                self.graph.set_precedents(key, targets);
                if volatile {
                    self.volatile.insert(key);
                } else {
                    self.volatile.remove(&key);
                }
            }
            None => {
                // A constant, a blank, or a formula that did not parse.
                self.graph.remove(key);
                self.volatile.remove(&key);
                if !is_formula {
                    self.values.remove(&key);
                }
            }
        }
    }

    /// The cells and ranges an expression reads. References to sheets that
    /// do not exist are left out (they evaluate to `#REF!`).
    /// `dc` and `dr` move relative references (a shared formula's offset).
    fn references(&self, own_sheet: SheetId, expr: &Expr, dc: i64, dr: i64) -> Vec<Target> {
        let mut out = Vec::new();
        expr.walk(&mut |e| {
            let (sheet, bounds) = match e {
                Expr::Ref(r) | Expr::Spill(r) => (r.sheet.as_deref(), Bounds::cell(r.col_at(dc), r.row_at(dr))),
                Expr::Range(r) => (r.sheet.as_deref(), r.bounds_at(dc, dr)),
                _ => return,
            };
            let Some(id) = (match sheet {
                None => Some(own_sheet),
                Some(name) => self.sheet_id(name),
            }) else {
                return;
            };
            out.push(if bounds.area() == 1 {
                Target::Cell(CellKey::new(id, bounds.c0, bounds.r0))
            } else {
                Target::Area(id, bounds)
            });
        });
        out
    }

    // ------------------------------------------------------------- calculation

    fn formula_keys(&self) -> HashSet<CellKey> {
        let mut keys = HashSet::default();
        for (&id, sheet) in &self.sheets {
            for ((col, row), input) in sheet.iter_cells() {
                if input.is_formula() {
                    keys.insert(CellKey::new(id, col, row));
                }
            }
        }
        keys
    }

    /// Re-derive the whole graph (after sheets are added, renamed or removed)
    /// and recalculate everything.
    fn rebuild(&mut self) {
        for sheet in self.sheets.values_mut() {
            sheet.reshare();
        }
        let mut entries = Vec::new();
        let mut bound = HashMap::default();
        for (&id, sheet) in &self.sheets {
            for ((col, row), input) in sheet.iter_cells() {
                if let Some(f) = input.as_formula()
                    && let Some((expr, dc, dr)) = f.parts()
                {
                    let key = CellKey::new(id, col, row);
                    let b = self.bind_formula(key, f);
                    let (effective, dc, dr) = b.as_ref().map_or((expr, dc, dr), |b| (b, 0, 0));
                    entries.push((key, self.references(id, effective, dc, dr), effective.is_volatile()));
                    if let Some(b) = b {
                        bound.insert(key, b);
                    }
                }
            }
        }
        self.bound = bound;
        self.graph.clear();
        self.volatile.clear();
        self.spills.clear();
        self.spill_owner.clear();
        self.blocked.clear();
        for (key, targets, volatile) in entries {
            self.graph.set_precedents(key, targets);
            if volatile {
                self.volatile.insert(key);
            }
        }
        self.recalculate_all();
    }

    /// Recalculate every formula in the workbook.
    pub fn recalculate_all(&mut self) {
        // Spills of cells that are no longer formulas go first.
        let stale: Vec<CellKey> = self
            .spills
            .keys()
            .chain(self.blocked.keys())
            .copied()
            .filter(|k| !self.sheets.get(&k.sheet).is_some_and(|s| s.get_input(k.col, k.row).is_formula()))
            .collect();
        for k in stale {
            self.clear_spill(k);
            self.blocked.remove(&k);
        }
        let all = self.formula_keys();
        self.recalculate(all);
    }

    fn recalculate_volatile(&mut self) {
        if self.volatile.is_empty() {
            return;
        }
        let seeds: Vec<CellKey> = self.volatile.iter().copied().collect();
        let mut dirty = self.graph.dependents(&seeds);
        dirty.extend(seeds);
        self.recalculate(dirty);
    }

    fn recalculate_after(&mut self, changed: &[CellKey]) {
        if changed.len() > BULK_EDIT {
            self.recalculate_all();
            return;
        }
        let mut dirty = self.graph.dependents(changed);
        let mut vanished = Vec::new();
        for &k in changed {
            if self.sheets[&k.sheet].get_input(k.col, k.row).is_formula() {
                dirty.insert(k);
            } else {
                // A former anchor: its spill goes away.
                self.blocked.remove(&k);
                if let Some(b) = self.clear_spill(k) {
                    vanished.push((k.sheet, b));
                }
            }
        }
        // Typing into a spill area (or clearing what blocked one) reruns its anchor.
        let anchors = self.spill_anchors_touching(changed);
        let mut seeds: Vec<CellKey> = anchors.into_iter().collect();
        seeds.extend(self.readers_of_changed(&vanished));
        dirty.extend(self.graph.dependents(&seeds));
        dirty.extend(seeds);
        dirty.extend(self.volatile.iter().copied());
        self.recalculate(dirty);
    }

    fn recalculate(&mut self, dirty: HashSet<CellKey>) {
        self.generation += 1;
        let mut dirty = dirty;
        let mut count = 0;
        for _ in 0..MAX_SPILL_PASSES {
            let plan = self.graph.plan(&dirty);
            count += plan.order.len() + plan.cyclic.len();
            let mut moved: Vec<(SheetId, Bounds)> = Vec::new();
            for key in plan.cyclic {
                self.blocked.remove(&key);
                if let Some(b) = self.clear_spill(key) {
                    moved.push((key.sheet, b));
                }
                self.values.insert(key, Value::Error(ErrorKind::Circular));
            }
            let mut start = 0;
            for &end in &plan.waves {
                self.evaluate_wave(&plan.order[start..end], &mut moved);
                start = end;
            }
            // Cells downstream of a cycle, in order.
            for &key in &plan.order[start..] {
                let outcome = self.evaluate_cell(key);
                for b in self.apply_outcome(key, outcome) {
                    moved.push((key.sheet, b));
                }
            }
            if moved.is_empty() {
                break;
            }
            // Formulas reading spilled cells run again with the new values.
            let seeds: Vec<CellKey> = self.readers_of_changed(&moved).into_iter().collect();
            if seeds.is_empty() {
                break;
            }
            dirty = self.graph.dependents(&seeds);
            dirty.extend(seeds);
        }
        self.last_recalc_count = count;
    }

    /// Evaluate cells that do not read each other, and store the results in
    /// order. Big waves are evaluated on every core. A wave holding a
    /// volatile formula (INDIRECT, OFFSET…, which may read cells the graph
    /// does not know about) goes one cell at a time, as it always did.
    fn evaluate_wave(&mut self, wave: &[CellKey], moved: &mut Vec<(SheetId, Bounds)>) {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let parallel = threads > 1 && wave.len() >= PARALLEL_WAVE && !wave.iter().any(|k| self.volatile.contains(k));
        if !parallel {
            for &key in wave {
                let outcome = self.evaluate_cell(key);
                for b in self.apply_outcome(key, outcome) {
                    moved.push((key.sheet, b));
                }
            }
            return;
        }
        for chunk in wave.chunks(PARALLEL_CHUNK) {
            let this: &Workbook = self;
            let per_thread = chunk.len().div_ceil(threads);
            let outcomes: Vec<Vec<Outcome>> = std::thread::scope(|scope| {
                let jobs: Vec<_> = chunk
                    .chunks(per_thread)
                    .map(|part| {
                        // Deeply nested formulas recurse: the main thread's stack size.
                        std::thread::Builder::new()
                            .stack_size(8 << 20)
                            .spawn_scoped(scope, move || part.iter().map(|&k| this.evaluate_cell(k)).collect::<Vec<_>>())
                    })
                    .collect();
                jobs.into_iter()
                    .zip(chunk.chunks(per_thread))
                    .map(|(job, part)| match job {
                        Ok(j) => j.join().unwrap_or_else(|e| std::panic::resume_unwind(e)),
                        // No thread to be had: evaluate that part here.
                        Err(_) => part.iter().map(|&k| this.evaluate_cell(k)).collect(),
                    })
                    .collect()
            });
            for (&key, outcome) in chunk.iter().zip(outcomes.into_iter().flatten()) {
                for b in self.apply_outcome(key, outcome) {
                    moved.push((key.sheet, b));
                }
            }
        }
    }

    fn evaluate_cell(&self, key: CellKey) -> Outcome {
        let input = self.sheets[&key.sheet].get_input(key.col, key.row);
        match input.as_formula() {
            None => Outcome::Value(input.constant_value().unwrap_or_default()),
            Some(f) => match self.bound.get(&key).map(|b| (b, 0, 0)).or(f.parts()) {
                None => Outcome::Value(Value::Error(ErrorKind::Syntax)),
                Some((expr, dc, dr)) => evaluate_outcome_shifted(expr, dc, dr, &Context { wb: self, key, pending: None }),
            },
        }
    }
}

/// Point references to sheet `old` at `new` instead, keeping the text in step.
fn rename_sheet_in(f: &mut Formula, old: &str, new: &str) {
    // Leave formulas that never name the sheet alone (and shared).
    let Some((template, ..)) = f.parts() else { return };
    let mut mentions = false;
    template.walk(&mut |e| {
        if let Expr::Ref(CellRef { sheet: Some(s), .. }) | Expr::Spill(CellRef { sheet: Some(s), .. }) = e {
            mentions |= s.eq_ignore_ascii_case(old);
        } else if let Expr::Range(r) = e {
            mentions |= r.sheet.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(old));
        }
    });
    if !mentions {
        return;
    }
    let mut changed = false;
    if let Some(expr) = f.expr_mut() {
        expr.walk_mut(&mut |e| {
            let sheet_ref = match e {
                Expr::Ref(r) => &mut r.sheet,
                Expr::Range(r) => &mut r.sheet,
                _ => return,
            };
            if sheet_ref.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(old)) {
                *sheet_ref = Some(new.to_string());
                changed = true;
            }
        });
    }
    if changed {
        f.refresh_source();
    }
}

/// Excel's rules: 1–31 characters, none of `: \ / ? * [ ]`, no apostrophe at either end.
pub fn validate_sheet_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("A sheet name cannot be empty".to_string());
    }
    if name.chars().count() > 31 {
        return Err("A sheet name can be at most 31 characters".to_string());
    }
    if let Some(c) = name.chars().find(|c| ":\\/?*[]".contains(*c)) {
        return Err(format!("A sheet name cannot contain '{}'", c));
    }
    if name.starts_with('\'') || name.ends_with('\'') {
        return Err("A sheet name cannot start or end with an apostrophe".to_string());
    }
    Ok(name.to_string())
}

// Formulas are evaluated on several threads at once (see `evaluate_wave`).
const _: () = {
    fn shareable<T: Send + Sync>() {}
    let _ = shareable::<Workbook>;
};

/// Gives the evaluator read access to the workbook for one formula cell.
struct Context<'a> {
    wb: &'a Workbook,
    key: CellKey,
    /// A cell read as this value instead of its own (see `evaluate_expr_at_sheet`).
    pending: Option<(CellKey, Value)>,
}

impl Context<'_> {
    fn resolve(&self, sheet: Option<&str>) -> Option<SheetId> {
        match sheet {
            None => Some(self.key.sheet),
            Some(name) => self.wb.sheet_id(name),
        }
    }

    fn sheet_name(&self) -> &str {
        self.wb.sheets[&self.key.sheet].name()
    }
}

impl EvalContext for Context<'_> {
    fn cell(&self, sheet: Option<&str>, col: u32, row: u32) -> Value {
        match self.resolve(sheet) {
            Some(id) => {
                let key = CellKey::new(id, col, row);
                match &self.pending {
                    Some((k, v)) if *k == key => v.clone(),
                    _ => self.wb.value_at(key),
                }
            }
            None => match sheet.and_then(|s| self.wb.kept.as_ref()?.linked_sheet(s)) {
                Some(cells) => cells.get(&(row, col)).cloned().unwrap_or_default(),
                None => Value::Error(ErrorKind::Ref),
            },
        }
    }

    fn for_each_cell(
        &self,
        sheet: Option<&str>,
        bounds: Bounds,
        visit: &mut dyn FnMut(u32, u32, &Value) -> bool,
    ) -> Result<(), ErrorKind> {
        let Some(id) = self.resolve(sheet) else {
            // A sheet in a linked workbook: its cached values.
            let cells = sheet.and_then(|s| self.wb.kept.as_ref()?.linked_sheet(s)).ok_or(ErrorKind::Ref)?;
            for (&(row, col), v) in cells.range((bounds.r0, 0)..=(bounds.r1, u32::MAX)) {
                if bounds.contains(col, row) && !v.is_empty() && !visit(col, row, v) {
                    break;
                }
            }
            return Ok(());
        };
        let pending = self.pending.as_ref().filter(|(k, _)| k.sheet == id && bounds.contains(k.col, k.row));
        // One column with no spill in it (the usual SUM(C2:C99999)): walk the
        // column's cells in order, contents in hand, instead of listing
        // positions and looking each one up.
        if bounds.c0 == bounds.c1 && pending.is_none() && !self.wb.spills.iter().any(|(k, sp)| {
                let b = sp.bounds;
                k.sheet == id && b.c0 <= bounds.c1 && bounds.c0 <= b.c1 && b.r0 <= bounds.r1 && bounds.r0 <= b.r1
            }) {
            let mut scratch = Value::Empty;
            self.wb.sheets[&id].each_in_column(bounds.c0, bounds.r0, bounds.r1, &mut |row, input| {
                let col = bounds.c0;
                match input {
                    CellInput::Formula(_) => match self.wb.values.get(&CellKey::new(id, col, row)) {
                        Some(v) => v.is_empty() || visit(col, row, v),
                        None => true,
                    },
                    CellInput::Text(t) => {
                        if let Value::Text(buf) = &mut scratch {
                            buf.clear();
                            buf.push_str(t);
                        } else {
                            scratch = Value::Text(t.clone());
                        }
                        visit(col, row, &scratch)
                    }
                    other => {
                        let v = other.constant_value().unwrap_or_default();
                        v.is_empty() || visit(col, row, &v)
                    }
                }
            });
            return Ok(());
        }
        let mut cells = self.wb.filled_in(id, bounds);
        if let Some((k, _)) = pending
            && let Err(at) = cells.binary_search_by_key(&(k.row, k.col), |&(c, r)| (r, c))
        {
            cells.insert(at, (k.col, k.row));
        }
        let mut scratch = Value::Empty;
        for (col, row) in cells {
            let key = CellKey::new(id, col, row);
            let go_on = match pending {
                Some((k, v)) if *k == key => v.is_empty() || visit(col, row, v),
                _ => self.wb.visit_value(key, &mut scratch, |v| v.is_empty() || visit(col, row, v)),
            };
            if !go_on {
                break;
            }
        }
        Ok(())
    }

    fn today(&self) -> f64 {
        self.wb.today()
    }

    fn now(&self) -> f64 {
        self.wb.now()
    }

    fn origin(&self) -> (u32, u32) {
        (self.key.col, self.key.row)
    }

    fn used_rows(&self, sheet: Option<&str>) -> Result<Option<u32>, ErrorKind> {
        let id = self.resolve(sheet).ok_or(ErrorKind::Ref)?;
        let name = self.wb.sheets[&id].name();
        Ok(self.wb.used_extent(name).map(|(_, r)| r))
    }

    fn used_cols(&self, sheet: Option<&str>) -> Result<Option<u32>, ErrorKind> {
        let id = self.resolve(sheet).ok_or(ErrorKind::Ref)?;
        let name = self.wb.sheets[&id].name();
        Ok(self.wb.used_extent(name).map(|(c, _)| c))
    }

    fn spill_range(&self, sheet: Option<&str>, col: u32, row: u32) -> Option<Bounds> {
        let id = self.resolve(sheet)?;
        self.wb.spills.get(&CellKey::new(id, col, row)).map(|s| s.bounds)
    }

    fn formula_text(&self, sheet: Option<&str>, col: u32, row: u32) -> Option<String> {
        let id = self.resolve(sheet)?;
        self.wb.sheets[&id].get_input(col, row).as_formula().map(|f| format!("={}", f.source()))
    }

    fn sheet_number(&self, sheet: Option<&str>) -> Option<usize> {
        let id = self.resolve(sheet)?;
        self.wb.order.iter().position(|&s| s == id).map(|i| i + 1)
    }

    fn sheet_count(&self) -> usize {
        self.wb.order.len()
    }

    fn name_reference(&self, name: &str) -> Option<(Option<String>, Bounds)> {
        self.wb.name_target(name, self.sheet_name()).map(|(s, b)| (Some(s), b))
    }

    fn row_state(&self, sheet: Option<&str>, row: u32) -> RowState {
        let Some(id) = self.resolve(sheet) else { return RowState::Visible };
        let rules = self.wb.sheets[&id].rules();
        if rules.filtered_rows.contains(&row) {
            RowState::Filtered
        } else if rules.hidden_rows.contains(&row) {
            RowState::Hidden
        } else {
            RowState::Visible
        }
    }

    fn defined_function(&self, name: &str) -> Option<Expr> {
        let defined = self.wb.find_name(name, self.key.sheet)?;
        let mut expr = defined.formula.expr()?.into_owned();
        self.wb.expand(&mut expr, self.key, 1);
        Some(expr)
    }

    fn data_source(&self, name: &str) -> Result<Arc<Array>, String> {
        let wb = self.wb;
        let trimmed = name.trim();
        if let Some(t) = wb.tables.iter().find(|t| t.name.eq_ignore_ascii_case(trimmed)) {
            let b = if t.totals_row && t.bounds.height() > 1 { Bounds { r1: t.bounds.r1 - 1, ..t.bounds } } else { t.bounds };
            return wb.block(t.sheet, b);
        }
        if let Some((sheet, b)) = wb.name_target(trimmed, self.sheet_name()) {
            let id = wb.sheet_id(&sheet).ok_or("unknown sheet")?;
            return wb.block(id, b);
        }
        if let Some(id) = wb.sheet_id(trimmed) {
            let (c1, r1) = wb.used_extent(trimmed).ok_or_else(|| format!("sheet '{}' is empty", trimmed))?;
            return wb.block(id, Bounds { c0: 0, r0: 0, c1, r1 });
        }
        if let Ok(e) = crate::formula::parser::parse_formula(trimmed) {
            let target = match e {
                Expr::Ref(r) => Some((r.sheet.clone(), Bounds::cell(r.col, r.row))),
                Expr::Range(r) => Some((r.sheet.clone(), r.bounds())),
                _ => None,
            };
            if let Some((sheet, mut b)) = target {
                let id = self.resolve(sheet.as_deref()).ok_or_else(|| format!("no sheet named '{}'", sheet.unwrap_or_default()))?;
                // Whole columns stop at the last row with data.
                if b.r1 == MAX_ROW {
                    let last = wb.used_extent(wb.sheets[&id].name()).map_or(0, |(_, r)| r);
                    b.r1 = last.max(b.r0);
                }
                return wb.block(id, b);
            }
        }
        wb.file_table(trimmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(x: f64) -> Value {
        Value::Number(x)
    }

    fn book(cells: &[(&str, &str)]) -> Workbook {
        let mut wb = Workbook::new();
        for (a1, text) in cells {
            let a = parse_a1(a1).unwrap();
            wb.set_cell_text("Sheet1", a.col, a.row, text).unwrap();
        }
        wb
    }

    fn set(wb: &mut Workbook, a1: &str, text: &str) {
        let a = parse_a1(a1).unwrap();
        wb.set_cell_text("Sheet1", a.col, a.row, text).unwrap();
    }

    fn get(wb: &Workbook, a1: &str) -> Value {
        wb.value_a1("Sheet1", a1)
    }

    #[test]
    fn big_waves_evaluated_in_parallel_match_the_formulas() {
        let n = 3 * PARALLEL_WAVE as u32;
        let mut wb = Workbook::new();
        let mut cells = Vec::new();
        for r in 0..n {
            let row = r + 1;
            cells.push((0, r, CellInput::Number(f64::from(r))));
            cells.push((1, r, CellInput::parse(&format!("=A{row}*2"))));
            cells.push((2, r, CellInput::parse(&format!("=B{row}+A{row}"))));
            // Reads a cell of the spill below, which is filled in the same wave.
            if r < 5000 {
                cells.push((4, r, CellInput::parse(&format!("=D{row}*3"))));
            }
        }
        cells.push((3, 0, CellInput::parse("=SEQUENCE(5000)")));
        cells.push((5, 0, CellInput::parse(&format!("=SUM(C1:C{n})"))));
        wb.set_cells("Sheet1", cells).unwrap();
        for r in [0, 1, 777, n - 1] {
            assert_eq!(wb.value("Sheet1", 2, r), Value::Number(f64::from(r) * 3.0));
        }
        for r in [0, 1, 2500, 4999] {
            assert_eq!(wb.value("Sheet1", 4, r), Value::Number(f64::from(r + 1) * 3.0), "row {r}");
        }
        let total: f64 = (0..n).map(|r| f64::from(r) * 3.0).sum();
        assert_eq!(wb.value("Sheet1", 5, 0), Value::Number(total));
        // An edit with many dependents (a single column rewritten in bulk).
        let edits: Vec<_> = (0..n).map(|r| (0, r, CellInput::Number(1.0))).collect();
        wb.set_cells("Sheet1", edits).unwrap();
        assert_eq!(wb.value("Sheet1", 2, n / 2), Value::Number(3.0));
        assert_eq!(wb.value("Sheet1", 5, 0), Value::Number(f64::from(n) * 3.0));
    }

    #[test]
    fn ranges_ending_in_a_function_follow_the_data() {
        let mut wb = book(&[
            ("A1", "1"),
            ("A2", "2"),
            ("A3", "3"),
            ("B1", "=SUM(A1:INDEX(A:A,COUNTA(A:A)))"),
            ("B2", "=SUM(INDEX(A1:A9,2):A3)"),
        ]);
        assert_eq!(get(&wb, "B1"), n(6.0));
        assert_eq!(get(&wb, "B2"), n(5.0));
        set(&mut wb, "A4", "10");
        assert_eq!(get(&wb, "B1"), n(16.0));
        set(&mut wb, "A3", "7");
        assert_eq!(get(&wb, "B2"), n(9.0));
    }

    #[test]
    fn edits_flow_downstream() {
        let mut wb = book(&[("A1", "2"), ("A2", "=A1*10"), ("A3", "=A2+1"), ("B1", "=SUM(A1:A3)")]);
        assert_eq!(get(&wb, "A3"), n(21.0));
        assert_eq!(get(&wb, "B1"), n(43.0));
        set(&mut wb, "A1", "5");
        assert_eq!(get(&wb, "A2"), n(50.0));
        assert_eq!(get(&wb, "A3"), n(51.0));
        assert_eq!(get(&wb, "B1"), n(106.0));
    }

    #[test]
    fn only_affected_cells_recalculate() {
        let mut wb = book(&[("A1", "1"), ("A2", "=A1+1"), ("C1", "7"), ("C2", "=C1*2"), ("C3", "=C2*2")]);
        set(&mut wb, "A1", "10");
        assert_eq!(wb.last_recalc_count(), 1); // just A2
        set(&mut wb, "C1", "1");
        assert_eq!(wb.last_recalc_count(), 2); // C2 and C3
        set(&mut wb, "Z99", "unrelated");
        assert_eq!(wb.last_recalc_count(), 0);
        assert_eq!(get(&wb, "C3"), n(4.0));
    }

    #[test]
    fn ranges_and_whole_columns_track_new_cells() {
        let mut wb = book(&[("B1", "=SUM(A1:A100)"), ("C1", "=SUM(A:A)"), ("D1", "=COUNT(A:A)")]);
        assert_eq!(get(&wb, "B1"), n(0.0));
        set(&mut wb, "A50", "4");
        set(&mut wb, "A5000", "6");
        assert_eq!(get(&wb, "B1"), n(4.0));
        assert_eq!(get(&wb, "C1"), n(10.0));
        assert_eq!(get(&wb, "D1"), n(2.0));
        set(&mut wb, "A50", "");
        assert_eq!(get(&wb, "C1"), n(6.0));
    }

    #[test]
    fn circular_references_are_reported_and_recover() {
        let mut wb = book(&[
            ("A1", "=B1+1"),
            ("B1", "=A1+1"),
            ("C1", "=IFERROR(A1, \"loop\")"),
            ("C2", "=A1*2"),
            ("D1", "=D1+1"),
            ("E5", "=SUM(E1:E10)"),
        ]);
        let circ = Value::Error(ErrorKind::Circular);
        assert_eq!(get(&wb, "A1"), circ);
        assert_eq!(get(&wb, "B1"), circ);
        assert_eq!(get(&wb, "C1"), Value::Text("loop".into()));
        assert_eq!(get(&wb, "C2"), circ);
        assert_eq!(get(&wb, "D1"), circ);
        assert_eq!(get(&wb, "E5"), circ);

        // Breaking the loop recalculates everything that was stuck.
        set(&mut wb, "B1", "5");
        assert_eq!(get(&wb, "A1"), n(6.0));
        assert_eq!(get(&wb, "C1"), n(6.0));
        assert_eq!(get(&wb, "C2"), n(12.0));
    }

    #[test]
    fn deleting_a_formula_updates_readers() {
        let mut wb = book(&[("A1", "=2+3"), ("A2", "=A1*2")]);
        assert_eq!(get(&wb, "A2"), n(10.0));
        set(&mut wb, "A1", "");
        assert_eq!(get(&wb, "A1"), Value::Empty);
        assert_eq!(get(&wb, "A2"), n(0.0));
    }

    #[test]
    fn syntax_errors_keep_their_text() {
        let mut wb = book(&[("A1", "=SUM(1,"), ("A2", "=A1&\"!\"")]);
        assert_eq!(get(&wb, "A1"), Value::Error(ErrorKind::Syntax));
        assert_eq!(wb.input("Sheet1", 0, 0).source_text(), "=SUM(1,");
        assert_eq!(get(&wb, "A2"), Value::Error(ErrorKind::Syntax));
        set(&mut wb, "A1", "=SUM(1,2)");
        assert_eq!(get(&wb, "A2"), Value::Text("3!".into()));
    }

    #[test]
    fn cross_sheet_rename_and_remove() {
        let mut wb = book(&[("A1", "21")]);
        wb.add_sheet("Report").unwrap();
        wb.set_cell_text("Report", 0, 0, "=Sheet1!A1*2").unwrap();
        wb.set_cell_text("Report", 0, 1, "=SUM(sheet1!A1:A3)").unwrap();
        assert_eq!(wb.value("Report", 0, 0), n(42.0));

        set(&mut wb, "A1", "1");
        assert_eq!(wb.value("Report", 0, 0), n(2.0));

        wb.rename_sheet("Sheet1", "Raw Data").unwrap();
        assert_eq!(wb.input("Report", 0, 0).source_text(), "='Raw Data'!A1*2");
        assert_eq!(wb.input("Report", 0, 1).source_text(), "=SUM('Raw Data'!A1:A3)");
        assert_eq!(wb.value("Report", 0, 0), n(2.0));

        wb.remove_sheet("Raw Data").unwrap();
        assert_eq!(wb.value("Report", 0, 0), Value::Error(ErrorKind::Ref));
        assert_eq!(wb.sheet_names(), vec!["Report"]);
        assert!(wb.remove_sheet("Report").is_err());
    }

    #[test]
    fn reference_to_missing_sheet_resolves_when_added() {
        let mut wb = book(&[("A1", "=Later!B2+1")]);
        assert_eq!(get(&wb, "A1"), Value::Error(ErrorKind::Ref));
        wb.add_sheet("Later").unwrap();
        wb.set_cell_text("Later", 1, 1, "9").unwrap();
        assert_eq!(get(&wb, "A1"), n(10.0));
    }

    #[test]
    fn sheet_names_are_validated() {
        let mut wb = Workbook::new();
        assert!(wb.add_sheet("sheet1").is_err()); // case-insensitive duplicate
        assert!(wb.add_sheet("a/b").is_err());
        assert!(wb.add_sheet(&"x".repeat(32)).is_err());
        assert!(wb.add_sheet("  ").is_err());
        wb.add_sheet("Q1 2025").unwrap();
        assert_eq!(wb.sheet_names(), vec!["Sheet1", "Q1 2025"]);
        assert!(wb.rename_sheet("Q1 2025", "SHEET1").is_err());
        wb.rename_sheet("Q1 2025", "q1 2025").unwrap(); // change of case only
    }

    #[test]
    fn today_is_volatile() {
        let mut wb = Workbook::new();
        wb.set_today(Some(46000.0));
        set(&mut wb, "A1", "=TODAY()+1");
        assert_eq!(get(&wb, "A1"), n(46001.0));
        wb.set_today(Some(46005.0));
        assert_eq!(get(&wb, "A1"), n(46006.0));
    }

    #[test]
    fn data_integrity_on_entry() {
        let wb = book(&[("A1", "007"), ("A2", "4111111111111111"), ("A3", "=A1&\"-x\"")]);
        assert_eq!(get(&wb, "A1"), Value::Text("007".into()));
        assert_eq!(get(&wb, "A2"), Value::Text("4111111111111111".into()));
        assert_eq!(get(&wb, "A3"), Value::Text("007-x".into()));
    }

    #[test]
    fn long_running_total_recalculates_without_recursion() {
        let mut wb = Workbook::new();
        let rows = 50_000u32;
        let mut cells = vec![(0, 0, CellInput::Number(1.0))];
        cells.extend((1..rows).map(|r| (0, r, CellInput::formula(&format!("A{}+1", r)))));
        wb.set_cells("Sheet1", cells).unwrap();
        assert_eq!(wb.value("Sheet1", 0, rows - 1), n(f64::from(rows)));
        set(&mut wb, "A1", "101");
        assert_eq!(wb.last_recalc_count(), (rows - 1) as usize);
        assert_eq!(wb.value("Sheet1", 0, rows - 1), n(f64::from(rows) + 100.0));
    }

    #[test]
    fn out_of_grid_is_rejected() {
        let mut wb = Workbook::new();
        assert!(wb.set_cell_text("Sheet1", MAX_COL + 1, 0, "x").is_err());
        assert!(wb.set_cell_text("Nope", 0, 0, "x").is_err());
    }

    /// Timing check for the 50,000-cell target. Run with:
    /// `cargo test --release -- --ignored --nocapture perf`
    #[test]
    #[ignore]
    fn perf_50k_cells() {
        use std::time::Instant;
        let mut wb = Workbook::new();
        let rows = 50_000u32;
        let t = Instant::now();
        let mut cells = Vec::new();
        for r in 0..rows {
            cells.push((0, r, CellInput::Number(f64::from(r % 97))));
            cells.push((1, r, CellInput::formula(&format!("A{}*1.07", r + 1))));
        }
        cells.push((2, 0, CellInput::formula("SUM(B:B)")));
        cells.push((2, 1, CellInput::formula("AVERAGE(A1:A50000)")));
        wb.set_cells("Sheet1", cells).unwrap();
        println!("load + full calc of {} cells: {:?}", rows * 2 + 2, t.elapsed());

        let t = Instant::now();
        set(&mut wb, "A25000", "1000");
        println!("single edit ({} formulas recalculated): {:?}", wb.last_recalc_count(), t.elapsed());

        let t = Instant::now();
        let mut total = 0usize;
        for r in 0..60 {
            for c in 0..26 {
                total += wb.value("Sheet1", c, r).display().len();
            }
        }
        println!("read one screen of values: {:?} ({})", t.elapsed(), total);
    }

    #[test]
    fn named_ranges_calculate_and_follow_changes() {
        let mut wb = book(&[("A1", "10"), ("A2", "20"), ("A3", "30"), ("B1", "0.5")]);
        wb.define_name("Amounts", None, "=A1:A3", Some("Sheet1")).unwrap();
        wb.define_name("Rate", None, "=$B$1", Some("Sheet1")).unwrap();
        set(&mut wb, "C1", "=SUM(Amounts)*Rate");
        assert_eq!(get(&wb, "C1"), n(30.0));
        // The formula keeps its text; the name was stored sheet-qualified.
        assert_eq!(wb.input("Sheet1", 2, 0).source_text(), "=SUM(Amounts)*Rate");
        assert_eq!(wb.names()[0].refers_to, "Sheet1!A1:A3");

        // Edits inside the named range flow through it.
        set(&mut wb, "A2", "120");
        assert_eq!(get(&wb, "C1"), n(80.0));
        // Redefining a name recalculates its users.
        wb.define_name("Rate", None, "=0.1", None).unwrap();
        assert_eq!(get(&wb, "C1"), n(16.0));
        // A name built from other names.
        wb.define_name("Total", None, "=SUM(Amounts)", None).unwrap();
        set(&mut wb, "C2", "=Total*2");
        assert_eq!(get(&wb, "C2"), n(320.0));
        // Deleting a name gives #NAME?.
        wb.delete_name("Rate", None).unwrap();
        assert_eq!(get(&wb, "C1"), Value::Error(ErrorKind::Name));
        set(&mut wb, "C3", "=Unknown+1");
        assert_eq!(get(&wb, "C3"), Value::Error(ErrorKind::Name));
    }

    #[test]
    fn sheet_scoped_names_win_on_their_sheet() {
        let mut wb = book(&[("A1", "1")]);
        wb.add_sheet("Q2").unwrap();
        wb.set_cell_text("Q2", 0, 0, "2").unwrap();
        wb.define_name("Here", None, "=Sheet1!$A$1", None).unwrap();
        wb.define_name("Here", Some("Q2"), "=$A$1", None).unwrap();
        set(&mut wb, "B1", "=Here");
        wb.set_cell_text("Q2", 1, 0, "=Here").unwrap();
        assert_eq!(get(&wb, "B1"), n(1.0));
        assert_eq!(wb.value("Q2", 1, 0), n(2.0));
        assert_eq!(wb.names().len(), 2);
        assert_eq!(wb.name_target("Here", "Q2"), Some(("Q2".to_string(), Bounds::cell(0, 0))));
    }

    #[test]
    fn name_loops_and_bad_names() {
        let mut wb = book(&[]);
        wb.define_name("Loop", None, "=Loop+1", None).unwrap();
        set(&mut wb, "A1", "=Loop");
        assert_eq!(get(&wb, "A1"), Value::Error(ErrorKind::Name));
        assert!(wb.define_name("A1", None, "=1", None).is_err());
        assert!(wb.define_name("Two words", None, "=1", None).is_err());
        assert!(wb.define_name("Ok", None, "=SUM(", None).is_err());
        assert!(wb.define_name("Ok", Some("Nope"), "=1", None).is_err());
    }

    #[test]
    fn renaming_and_removing_sheets_updates_names() {
        let mut wb = book(&[("A1", "5")]);
        wb.add_sheet("Other").unwrap();
        wb.define_name("Five", None, "=Sheet1!$A$1", None).unwrap();
        wb.define_name("Local", Some("Other"), "=1", None).unwrap();
        set(&mut wb, "B1", "=Five");
        wb.rename_sheet("Sheet1", "Data").unwrap();
        assert_eq!(wb.names().iter().find(|n| n.name == "Five").unwrap().refers_to, "Data!$A$1");
        assert_eq!(wb.value("Data", 1, 0), n(5.0));
        wb.remove_sheet("Other").unwrap();
        assert!(wb.names().iter().all(|n| n.name != "Local"));
    }

    fn sales_table(wb: &mut Workbook) {
        for (a1, t) in [
            ("A1", "Item"), ("B1", "Qty"), ("C1", "Price"), ("D1", "Total"),
            ("A2", "Pen"), ("B2", "2"), ("C2", "1.5"),
            ("A3", "Pad"), ("B3", "3"), ("C3", "4"),
            ("A4", "Ink"), ("B4", "1"), ("C4", "10"),
        ] {
            set(wb, a1, t);
        }
        wb.add_table("Sales", "Sheet1", Bounds { c0: 0, r0: 0, c1: 3, r1: 3 }, false).unwrap();
    }

    #[test]
    fn table_references() {
        let mut wb = book(&[]);
        sales_table(&mut wb);
        set(&mut wb, "F1", "=SUM(Sales[Qty])");
        set(&mut wb, "F2", "=COUNTA(Sales[#All])");
        set(&mut wb, "F3", "=COUNTA(Sales)");
        set(&mut wb, "F4", "=Sales[[#Headers],[Price]]");
        set(&mut wb, "F5", "=SUM(Sales[[Qty]:[Price]])");
        assert_eq!(get(&wb, "F1"), n(6.0));
        assert_eq!(get(&wb, "F2"), n(13.0));
        assert_eq!(get(&wb, "F3"), n(9.0));
        assert_eq!(get(&wb, "F4"), Value::Text("Price".into()));
        assert_eq!(get(&wb, "F5"), n(21.5));
        // "This row" inside the table, with and without the table name.
        set(&mut wb, "D2", "=[@Qty]*[@Price]");
        set(&mut wb, "D3", "=Sales[@Qty]*Sales[@Price]");
        assert_eq!(get(&wb, "D2"), n(3.0));
        assert_eq!(get(&wb, "D3"), n(12.0));
        assert_eq!(get(&wb, "F2"), n(15.0), "the new Total cells are inside the table");
        // Outside the table, [@...] has no row: #REF! (no table) or #VALUE!.
        set(&mut wb, "F6", "=[@Qty]");
        set(&mut wb, "F7", "=Sales[@Qty]");
        assert_eq!(get(&wb, "F6"), Value::Error(ErrorKind::Ref));
        assert_eq!(get(&wb, "F7"), Value::Error(ErrorKind::Value));
        set(&mut wb, "F8", "=Sales[Nope]");
        assert_eq!(get(&wb, "F8"), Value::Error(ErrorKind::Ref));
        // Data edits flow through the table reference.
        set(&mut wb, "B4", "5");
        assert_eq!(get(&wb, "F1"), n(10.0));
        // Converting the table to a range rewrites references; results stay.
        wb.remove_table("Sales").unwrap();
        assert_eq!(get(&wb, "F1"), n(10.0));
        assert!(!wb.input("Sheet1", 5, 0).source_text().contains("Sales"));
        assert_eq!(get(&wb, "F8"), Value::Error(ErrorKind::Ref), "already-broken references stay broken");
        assert!(wb.remove_table("Sales").is_err());
    }

    #[test]
    fn tables_fill_in_headers_and_refuse_overlaps() {
        let mut wb = book(&[("A1", "Qty"), ("C1", "qty"), ("A2", "1")]);
        wb.add_table("Stock", "Sheet1", Bounds { c0: 0, r0: 0, c1: 2, r1: 1 }, false).unwrap();
        assert_eq!(wb.tables()[0].columns, vec!["Qty", "Column2", "qty2"]);
        assert_eq!(get(&wb, "B1"), Value::Text("Column2".into()));
        assert!(wb.add_table("Other", "Sheet1", Bounds { c0: 2, r0: 1, c1: 3, r1: 4 }, false).is_err());
        assert!(wb.add_table("Stock", "Sheet1", Bounds { c0: 5, r0: 0, c1: 6, r1: 3 }, false).is_err());
        assert!(wb.add_table("Thin", "Sheet1", Bounds { c0: 5, r0: 0, c1: 6, r1: 0 }, false).is_err());
        wb.define_name("Taken", None, "=1", None).unwrap();
        assert!(wb.add_table("Taken", "Sheet1", Bounds { c0: 5, r0: 0, c1: 6, r1: 3 }, false).is_err());
        assert_eq!(wb.table_at("Sheet1", 1, 1).map(|t| t.name), Some("Stock".to_string()));
    }

    #[test]
    fn hide_move_color_and_duplicate_sheets() {
        let mut wb = book(&[("A1", "7"), ("B1", "=A1*2")]);
        wb.add_sheet("Two").unwrap();
        wb.add_sheet("Three").unwrap();
        wb.define_name("Local", Some("Sheet1"), "=$A$1", None).unwrap();

        wb.set_sheet_visibility("Two", Visibility::Hidden).unwrap();
        assert_eq!(wb.visible_sheet_names(), vec!["Sheet1", "Three"]);
        wb.set_sheet_visibility("Three", Visibility::Hidden).unwrap();
        assert!(wb.set_sheet_visibility("Sheet1", Visibility::Hidden).is_err(), "last visible sheet");
        assert!(wb.remove_sheet("Sheet1").is_err(), "last visible sheet");
        wb.set_sheet_visibility("Two", Visibility::Visible).unwrap();

        wb.move_sheet("Three", 0).unwrap();
        assert_eq!(wb.sheet_names(), vec!["Three", "Sheet1", "Two"]);
        wb.move_sheet("Three", 99).unwrap();
        assert_eq!(wb.sheet_names(), vec!["Sheet1", "Two", "Three"]);

        wb.set_tab_color("Sheet1", Some([255, 0, 0])).unwrap();
        let copy = wb.duplicate_sheet("Sheet1", None).unwrap();
        assert_eq!(copy, "Sheet1 (2)");
        assert_eq!(wb.sheet_names(), vec!["Sheet1", "Sheet1 (2)", "Two", "Three"]);
        assert_eq!(wb.value(&copy, 1, 0), n(14.0));
        assert_eq!(wb.get_sheet(&copy).unwrap().tab_color(), Some([255, 0, 0]));
        // The copy's formulas are independent of the original's cells.
        wb.set_cell_text(&copy, 0, 0, "1").unwrap();
        assert_eq!(wb.value(&copy, 1, 0), n(2.0));
        assert_eq!(get(&wb, "B1"), n(14.0));
        // Sheet-level names come along.
        assert!(wb.names().iter().any(|n| n.name == "Local" && n.scope.as_deref() == Some("Sheet1 (2)")));
        assert_eq!(wb.duplicate_sheet("Sheet1", None).unwrap(), "Sheet1 (3)");
        assert!(wb.duplicate_sheet("Sheet1", Some("Two")).is_err());
        // Long names are shortened to fit Excel's 31 characters.
        wb.add_sheet("ABCDEFGHIJKLMNOPQRSTUVWXYZ12345").unwrap();
        let long = wb.duplicate_sheet("ABCDEFGHIJKLMNOPQRSTUVWXYZ12345", None).unwrap();
        assert_eq!(long.chars().count(), 31);
        assert!(long.ends_with(" (2)"));
    }

    fn t(s: &str) -> Value {
        Value::Text(s.into())
    }

    #[test]
    fn arrays_spill_and_follow_their_inputs() {
        let mut wb = book(&[("A1", "=SEQUENCE(3)")]);
        assert_eq!((get(&wb, "A1"), get(&wb, "A2"), get(&wb, "A3")), (n(1.0), n(2.0), n(3.0)));
        assert_eq!(get(&wb, "A4"), Value::Empty);
        assert_eq!(wb.spill_range("Sheet1", 0, 0), Some(Bounds { c0: 0, r0: 0, c1: 0, r1: 2 }));
        assert_eq!(wb.spill_anchor("Sheet1", 0, 2), Some((0, 0)));
        assert_eq!(wb.used_extent("Sheet1"), Some((0, 2)));

        // Readers of spilled cells, of A1#, and of ranges over the spill.
        set(&mut wb, "C1", "=A3*10");
        set(&mut wb, "C2", "=SUM(A1#)");
        set(&mut wb, "C3", "=SUM(A1:A10)");
        set(&mut wb, "C4", "=ROWS(A1#)");
        assert_eq!((get(&wb, "C1"), get(&wb, "C2"), get(&wb, "C3"), get(&wb, "C4")), (n(30.0), n(6.0), n(6.0), n(3.0)));

        // The array grows: everything reading it follows.
        set(&mut wb, "A1", "=SEQUENCE(4)");
        assert_eq!(get(&wb, "A4"), n(4.0));
        assert_eq!((get(&wb, "C2"), get(&wb, "C3"), get(&wb, "C4")), (n(10.0), n(10.0), n(4.0)));

        // It shrinks: the cells it left are blank again.
        set(&mut wb, "A1", "=SEQUENCE(2)");
        assert_eq!(get(&wb, "A3"), Value::Empty);
        assert_eq!(get(&wb, "C1"), n(0.0));
        assert_eq!(get(&wb, "C2"), n(3.0));

        // A single value no longer spills at all.
        set(&mut wb, "A1", "5");
        assert_eq!(get(&wb, "A2"), Value::Empty);
        assert_eq!(get(&wb, "C4"), Value::Error(ErrorKind::Ref));
        assert_eq!(wb.spill_range("Sheet1", 0, 0), None);
    }

    #[test]
    fn blocked_spills_show_spill_and_recover() {
        let mut wb = book(&[("B2", "x"), ("A1", "=SEQUENCE(2,2)")]);
        assert_eq!(get(&wb, "A1"), Value::Error(ErrorKind::Spill));
        assert_eq!(get(&wb, "A2"), Value::Empty);
        assert_eq!(wb.blocked_spill("Sheet1", 0, 0), Some(Bounds { c0: 0, r0: 0, c1: 1, r1: 1 }));
        // Clearing the obstacle lets it spill.
        set(&mut wb, "B2", "");
        assert_eq!(get(&wb, "B2"), n(4.0));
        // Typing into the spill area blocks it again.
        set(&mut wb, "A2", "y");
        assert_eq!(get(&wb, "A1"), Value::Error(ErrorKind::Spill));
        assert_eq!(get(&wb, "B2"), Value::Empty);
        assert_eq!(get(&wb, "A2"), t("y"));
        set(&mut wb, "A2", "");
        assert_eq!(get(&wb, "B1"), n(2.0));

        // Two arrays may not overlap: the second one blocked shows #SPILL!.
        let mut wb = book(&[("A1", "=SEQUENCE(3)"), ("B1", "=SEQUENCE(3)")]);
        set(&mut wb, "A5", "=TRANSPOSE(SEQUENCE(2))");
        set(&mut wb, "B3", "=1");
        assert_eq!(get(&wb, "B1"), Value::Error(ErrorKind::Spill));
        assert_eq!(get(&wb, "A3"), n(3.0));
        // Off the edge of the sheet.
        set(&mut wb, "D1048576", "=SEQUENCE(2)");
        assert_eq!(get(&wb, "D1048576"), Value::Error(ErrorKind::Spill));
    }

    #[test]
    fn chained_spills_settle() {
        // B1 spills from A1's spill; D1 sums B1's spill.
        let mut wb = book(&[("A1", "=SEQUENCE(3)"), ("B1", "=A1#*2"), ("D1", "=SUM(B1#)")]);
        assert_eq!(get(&wb, "B3"), n(6.0));
        assert_eq!(get(&wb, "D1"), n(12.0));
        set(&mut wb, "A1", "=SEQUENCE(5)");
        assert_eq!(get(&wb, "B5"), n(10.0));
        assert_eq!(get(&wb, "D1"), n(30.0));
        // Functions that look at many cells see spilled values.
        set(&mut wb, "E1", "=COUNT(A:A)");
        set(&mut wb, "E2", "=MAX(B:B)");
        assert_eq!((get(&wb, "E1"), get(&wb, "E2")), (n(5.0), n(10.0)));
    }

    #[test]
    fn lambdas_in_names_and_let_scoping() {
        let mut wb = book(&[("A1", "3")]);
        wb.define_name("DOUBLE", None, "LAMBDA(x,x*2)", None).unwrap();
        wb.define_name("HYP", None, "LAMBDA(a,b,SQRT(a^2+b^2))", None).unwrap();
        wb.define_name("x", None, "100", None).unwrap();
        set(&mut wb, "B1", "=DOUBLE(A1)");
        set(&mut wb, "B2", "=HYP(3,4)");
        set(&mut wb, "B3", "=MAP(SEQUENCE(3),DOUBLE)");
        // A LET variable hides the defined name `x`; outside the LET, the name applies.
        set(&mut wb, "C1", "=LET(x,5,x+1)+x");
        set(&mut wb, "C2", "=LAMBDA(x,x+1)(1)");
        set(&mut wb, "C3", "=NOSUCH(1)");
        assert_eq!(get(&wb, "B1"), n(6.0));
        assert_eq!(get(&wb, "B2"), n(5.0));
        assert_eq!((get(&wb, "B3"), get(&wb, "B5")), (n(2.0), n(6.0)));
        assert_eq!(get(&wb, "C1"), n(106.0));
        assert_eq!(get(&wb, "C2"), n(2.0));
        assert_eq!(get(&wb, "C3"), Value::Error(ErrorKind::Name));
        set(&mut wb, "A1", "10");
        assert_eq!(get(&wb, "B1"), n(20.0));
    }

    #[test]
    fn sql_reads_tables_sheets_names_and_ranges() {
        let mut wb = Workbook::new();
        wb.add_sheet("People").unwrap();
        let rows = [["id", "name", "dept"], ["1", "Ana", "IT"], ["2", "Bo", "HR"], ["3", "Cy", "IT"]];
        for (r, row) in rows.iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                wb.set_cell_text("People", c as u32, r as u32, v).unwrap();
            }
        }
        wb.add_table("Staff", "People", Bounds { c0: 0, r0: 0, c1: 2, r1: 3 }, false).unwrap();
        wb.define_name("Depts", None, "People!$C$1:$C$4", None).unwrap();
        set(&mut wb, "A1", r#"=SQL("SELECT dept, COUNT(*) AS n FROM Staff GROUP BY dept ORDER BY dept")"#);
        assert_eq!((get(&wb, "A1"), get(&wb, "B1")), (t("dept"), t("n")));
        assert_eq!((get(&wb, "A2"), get(&wb, "B2")), (t("HR"), n(1.0)));
        assert_eq!((get(&wb, "A3"), get(&wb, "B3")), (t("IT"), n(2.0)));
        set(&mut wb, "D1", r#"=SQL("SELECT name FROM People WHERE id > 1 ORDER BY name DESC")"#);
        assert_eq!((get(&wb, "D2"), get(&wb, "D3")), (t("Cy"), t("Bo")));
        set(&mut wb, "E1", r#"=SQL("SELECT COUNT(DISTINCT dept) AS d FROM Depts")"#);
        assert_eq!(get(&wb, "E2"), n(2.0));
        set(&mut wb, "F1", r#"=SQL("SELECT SUM(id) AS s FROM [People!A1:A4]")"#);
        assert_eq!(get(&wb, "F2"), n(6.0));
        // Data edits flow into the query.
        wb.set_cell_text("People", 0, 3, "30").unwrap();
        assert_eq!(get(&wb, "F2"), n(33.0));
        // Unknown tables are an error, not a crash.
        set(&mut wb, "G1", r#"=SQL("SELECT * FROM nowhere")"#);
        assert!(matches!(get(&wb, "G1"), Value::Error(_)));
    }

    #[test]
    fn sql_reads_files_next_to_the_workbook() {
        let dir = std::env::temp_dir().join(format!("potatosheet-sql-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("orders.csv"), "id,amount\n1,10\n2,32\n").unwrap();
        let mut wb = Workbook::new();
        wb.set_base_dir(Some(&dir));
        set(&mut wb, "A1", r#"=SQL("SELECT SUM(amount) AS total FROM 'orders.csv'")"#);
        assert_eq!(get(&wb, "A2"), n(42.0));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn formula_info_functions_see_the_workbook() {
        let mut wb = book(&[("A1", "=1+1"), ("B1", "=FORMULATEXT(A1)"), ("B2", "=SHEET()"), ("B3", "=SHEETS()")]);
        wb.add_sheet("Two").unwrap();
        set(&mut wb, "B4", "=ISFORMULA(A1)");
        assert_eq!(get(&wb, "B1"), t("=1+1"));
        assert_eq!(get(&wb, "B2"), n(1.0));
        assert_eq!(get(&wb, "B3"), n(2.0));
        assert_eq!(get(&wb, "B4"), Value::Bool(true));
    }
}

#[cfg(test)]
mod shared_formula_tests {
    use super::*;

    fn n(x: f64) -> Value {
        Value::Number(x)
    }

    /// A column of prices and quantities with `=A{r}*B{r}` filled down C.
    fn filled(rows: u32) -> Workbook {
        let mut wb = Workbook::new();
        let mut cells = Vec::new();
        for r in 0..rows {
            cells.push((0, r, CellInput::Number(f64::from(r + 1))));
            cells.push((1, r, CellInput::Number(2.0)));
            cells.push((2, r, CellInput::parse(&format!("=A{}*B{}+$E$1", r + 1, r + 1))));
        }
        cells.push((4, 0, CellInput::Number(100.0)));
        wb.set_cells("Sheet1", cells).unwrap();
        wb
    }

    fn shared(wb: &Workbook, col: u32, row: u32) -> bool {
        wb.input("Sheet1", col, row).as_formula().is_some_and(Formula::is_shared)
    }

    #[test]
    fn filled_formulas_share_and_calculate_per_cell() {
        let mut wb = filled(50);
        assert!(shared(&wb, 2, 0) && shared(&wb, 2, 49));
        assert_eq!(wb.value("Sheet1", 2, 9), n(120.0));
        assert_eq!(wb.input("Sheet1", 2, 9).source_text(), "=A10*B10+$E$1");
        // Each cell reads its own row, and the absolute cell for all.
        wb.set_cell("Sheet1", 0, 9, CellInput::Number(1000.0)).unwrap();
        assert_eq!(wb.value("Sheet1", 2, 9), n(2100.0));
        assert_eq!(wb.value("Sheet1", 2, 10), n(122.0));
        wb.set_cell("Sheet1", 4, 0, CellInput::Number(0.0)).unwrap();
        assert_eq!(wb.value("Sheet1", 2, 49), n(100.0));
        // Changing one cell of the run leaves the others alone.
        wb.set_cell("Sheet1", 2, 20, CellInput::parse("=A21")).unwrap();
        assert_eq!(wb.value("Sheet1", 2, 20), n(21.0));
        assert_eq!(wb.value("Sheet1", 2, 21), n(44.0));
        assert_eq!(wb.input("Sheet1", 2, 21).source_text(), "=A22*B22+$E$1");
    }

    #[test]
    fn rows_inserted_and_sheets_renamed() {
        let mut wb = filled(10);
        wb.insert_rows("Sheet1", 3, 2).unwrap();
        assert_eq!(wb.input("Sheet1", 2, 2).source_text(), "=A3*B3+$E$1");
        assert_eq!(wb.input("Sheet1", 2, 5).source_text(), "=A6*B6+$E$1");
        assert_eq!(wb.value("Sheet1", 2, 5), n(108.0));
        assert!(shared(&wb, 2, 6) && shared(&wb, 2, 11), "moved formulas are shared again");
        wb.delete_rows("Sheet1", 1, 1).unwrap();
        assert_eq!(wb.input("Sheet1", 2, 1).source_text(), "=A2*B2+$E$1");
        assert_eq!(wb.value("Sheet1", 2, 1), n(106.0));

        let mut wb = Workbook::new();
        wb.add_sheet("Data").unwrap();
        let cells: Vec<_> = (0..5).map(|r| (0, r, CellInput::parse(&format!("=Data!A{}*2", r + 1)))).collect();
        wb.set_cells("Sheet1", cells).unwrap();
        wb.set_cell("Data", 0, 3, CellInput::Number(7.0)).unwrap();
        wb.rename_sheet("Data", "Input").unwrap();
        assert_eq!(wb.input("Sheet1", 0, 3).source_text(), "=Input!A4*2");
        assert_eq!(wb.value("Sheet1", 0, 3), n(14.0));
    }

    #[test]
    fn names_lambdas_and_spacing() {
        let mut wb = filled(5);
        // A LAMBDA from a name keeps its own references in every cell.
        wb.define_name("PLUSE", None, "=LAMBDA(x, x + Sheet1!$E$1 + Sheet1!B1)", Some("Sheet1")).unwrap();
        let cells: Vec<_> = (0..5).map(|r| (3, r, CellInput::parse(&format!("=PLUSE(A{})", r + 1)))).collect();
        wb.set_cells("Sheet1", cells).unwrap();
        assert!(shared(&wb, 3, 4));
        assert_eq!(wb.value("Sheet1", 3, 4), n(5.0 + 100.0 + 2.0));
        // Text typed with its own spacing is kept as typed.
        wb.set_cell("Sheet1", 5, 0, CellInput::parse("=A1 * 2")).unwrap();
        wb.set_cell("Sheet1", 5, 1, CellInput::parse("=A2 * 2")).unwrap();
        assert_eq!(wb.input("Sheet1", 5, 1).source_text(), "=A2 * 2");
        assert_eq!(wb.value("Sheet1", 5, 1), n(4.0));
        // Filled right shares too.
        let cells: Vec<_> = (6..9).map(|c| (c, 0, CellInput::parse(&format!("={}1+1", crate::model::address::col_label(c - 6))))).collect();
        wb.set_cells("Sheet1", cells).unwrap();
        assert!(shared(&wb, 8, 0));
        assert_eq!(wb.value("Sheet1", 8, 0), n(103.0));
    }

    #[test]
    fn copies_and_undo_snapshots_stay_independent() {
        let mut wb = filled(5);
        let before = wb.clone();
        wb.set_cell("Sheet1", 2, 2, CellInput::parse("=0")).unwrap();
        assert_eq!(before.value("Sheet1", 2, 2), n(106.0));
        assert_eq!(before.input("Sheet1", 2, 3).source_text(), "=A4*B4+$E$1");
        let moved = wb.input("Sheet1", 2, 4).shifted(1, 3);
        assert_eq!(moved.source_text(), "=B8*C8+$E$1");
        assert_eq!(wb.input("Sheet1", 2, 4), before.input("Sheet1", 2, 4));
    }

    #[test]
    fn shared_formulas_survive_an_xlsx_round_trip() {
        let mut wb = filled(30);
        wb.set_cell("Sheet1", 2, 10, CellInput::parse("=A11-1")).unwrap();
        let dir = std::env::temp_dir().join(format!("potatosheet-shared-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shared.xlsx");
        crate::io::save(&wb, "Sheet1", &path, crate::io::ExportMode::Raw).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let zip = crate::io::zip::ZipReader::new(&bytes).unwrap();
        let xml = zip.read_text("xl/worksheets/sheet1.xml").unwrap().unwrap();
        assert!(xml.contains(r#"<f t="shared" ref="C1:C10" si="0">A1*B1+$E$1</f>"#), "{}", &xml[..600.min(xml.len())]);
        assert!(xml.contains(r#"<f t="shared" ref="C12:C30" si="1">"#));
        let back = crate::io::load_workbook_from_file_with(&path, &crate::model::ParseRules::default()).unwrap();
        for r in 0..30 {
            assert_eq!(back.input("Sheet1", 2, r).source_text(), wb.input("Sheet1", 2, r).source_text(), "row {}", r + 1);
            assert_eq!(back.value("Sheet1", 2, r), wb.value("Sheet1", 2, r));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tricky_shared_formulas_survive_an_xlsx_round_trip() {
        let mut wb = Workbook::new();
        wb.add_sheet("My Sheet").unwrap();
        wb.define_name("Rate", None, "=0.5", None).unwrap();
        let shapes = [
            "'My Sheet'!A{r}*2",
            "SUM($A$1:A{r})",
            "SUM(A:A)-A{r}",
            "IF(A{r}>0,\"see A1 (B2)\",A{r})",
            "A{r}&\"B2\"&'My Sheet'!$B{r}+C$1",
            "Rate*A{r}",
            "SUM($1:$1)+A{r}",
            "LET(x,A{r},x*x)",
            "MAP(A{r}:A{r},LAMBDA(v,v+1))",
            "A{r}%+-A{r}^2",
        ];
        let mut cells = Vec::new();
        for r in 1..=4u32 {
            cells.push((0, r - 1, CellInput::Number(f64::from(r))));
            for (k, shape) in shapes.iter().enumerate() {
                cells.push((3 + k as u32, r - 1, CellInput::parse(&format!("={}", shape.replace("{r}", &r.to_string())))));
            }
        }
        wb.set_cells("Sheet1", cells).unwrap();
        for k in 0..shapes.len() as u32 {
            assert!(shared(&wb, 3 + k, 3), "{} is shared", shapes[k as usize]);
        }
        let dir = std::env::temp_dir().join(format!("potatosheet-tricky-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tricky.xlsx");
        crate::io::save(&wb, "Sheet1", &path, crate::io::ExportMode::Raw).unwrap();
        let back = crate::io::load_workbook_from_file_with(&path, &crate::model::ParseRules::default()).unwrap();
        for r in 0..4 {
            for k in 0..shapes.len() as u32 {
                assert_eq!(back.input("Sheet1", 3 + k, r).source_text(), wb.input("Sheet1", 3 + k, r).source_text(), "row {} shape {}", r + 1, k);
                assert_eq!(back.value("Sheet1", 3 + k, r), wb.value("Sheet1", 3 + k, r), "row {} shape {}", r + 1, k);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod whole_row_tests {
    use super::*;

    #[test]
    fn whole_rows_calculate_move_and_save() {
        let mut wb = Workbook::new();
        wb.add_sheet("Data").unwrap();
        for (c, v) in [1.0, 2.0, 3.0].iter().enumerate() {
            wb.set_cell("Sheet1", c as u32, 0, CellInput::Number(*v)).unwrap();
            wb.set_cell("Data", c as u32 + 4, 2, CellInput::Number(v * 10.0)).unwrap();
        }
        wb.set_cell("Sheet1", 0, 4, CellInput::parse("=SUM(1:1)")).unwrap();
        wb.set_cell("Sheet1", 1, 4, CellInput::parse("=SUM(Data!$3:$3)+COUNT(1:2)")).unwrap();
        wb.set_cell("Sheet1", 2, 4, CellInput::parse("=INDEX(1:1,1,3)")).unwrap();
        assert_eq!(wb.value("Sheet1", 0, 4), Value::Number(6.0));
        assert_eq!(wb.value("Sheet1", 1, 4), Value::Number(63.0));
        assert_eq!(wb.value("Sheet1", 2, 4), Value::Number(3.0));
        // New cells in the row count at once.
        wb.set_cell("Sheet1", 9, 0, CellInput::Number(4.0)).unwrap();
        assert_eq!(wb.value("Sheet1", 0, 4), Value::Number(10.0));
        // Rows move them; columns do not.
        wb.insert_rows("Sheet1", 0, 1).unwrap();
        assert_eq!(wb.input("Sheet1", 0, 5).source_text(), "=SUM(2:2)");
        wb.insert_cols("Sheet1", 0, 1).unwrap();
        assert_eq!(wb.input("Sheet1", 1, 5).source_text(), "=SUM(2:2)");
        assert_eq!(wb.value("Sheet1", 1, 5), Value::Number(10.0));
        assert_eq!(wb.input("Sheet1", 2, 5).source_text(), "=SUM(Data!$3:$3)+COUNT(2:3)");

        let dir = std::env::temp_dir().join(format!("potatosheet-rows-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rows.xlsx");
        crate::io::save(&wb, "Sheet1", &path, crate::io::ExportMode::Raw).unwrap();
        let back = crate::io::load_workbook_from_file_with(&path, &crate::model::ParseRules::default()).unwrap();
        assert_eq!(back.input("Sheet1", 2, 5).source_text(), "=SUM(Data!$3:$3)+COUNT(2:3)");
        assert_eq!(back.value("Sheet1", 1, 5), Value::Number(10.0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
