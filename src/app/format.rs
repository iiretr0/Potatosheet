//! Cell formatting and sheet layout as undoable steps, and Excel's way of
//! reading typed entries: `10%`, `$1,200`, `2024-03-15` and `9:30 AM`
//! become numbers with a matching format instead of text.

use std::collections::HashMap;

use super::{AppState, Step};
use crate::formula::ast::Bounds;
use crate::io::spreadsheet::iso_date_to_serial;
use crate::model::layout::{is_date_format, Borders, CellFormat, Edge, FmtKey, Picture, SheetLayout, NO_STYLE};
use crate::model::{cell_name, CellInput, MAX_COL, MAX_ROW};
use crate::settings::{DateFormat, RegionalSettings};

/// Narrowest column and lowest row, in pixels.
const MIN_SIZE: f32 = 2.0;

/// Which borders [`AppState::set_borders`] draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderKind {
    None,
    All,
    Outside,
    Inside,
    Top,
    Bottom,
    Left,
    Right,
}

impl AppState {
    /// The format a cell shows.
    pub fn cell_format(&self, col: u32, row: u32) -> &CellFormat {
        self.workbook.format_at(&self.sheet_name, col, row)
    }

    /// The format of the active cell.
    pub fn format_here(&self) -> &CellFormat {
        let (c, r) = self.cursor();
        self.cell_format(c, r)
    }

    /// Change the format of the selection (whole columns and rows too) as
    /// one undo step. `what` names the change for the status line.
    pub fn update_format(&mut self, what: &str, change: impl Fn(&mut CellFormat)) -> Result<(), String> {
        let b = self.selection_bounds();
        self.update_format_in(b, change)?;
        self.status_message = format!("{} ({})", what, self.selection_ref());
        Ok(())
    }

    /// Change the format of `b` on the current sheet as one undo step.
    pub(crate) fn update_format_in(&mut self, b: Bounds, change: impl Fn(&mut CellFormat)) -> Result<(), String> {
        let Some(formats) = self.workbook.sheet_formats(&self.sheet_name) else { return Ok(()) };
        let keys = formats.keys_for(b);
        let shown: Vec<(FmtKey, u32)> = keys.into_iter().map(|k| (k, formats.shown(k))).collect();
        // Each distinct style is changed once.
        let mut changed: HashMap<u32, u32> = HashMap::new();
        for &(_, id) in &shown {
            if let std::collections::hash_map::Entry::Vacant(e) = changed.entry(id) {
                let mut f = self.workbook.styles().get(id).clone();
                change(&mut f);
                e.insert(self.workbook.intern_style(f));
            }
        }
        let formats = self.workbook.sheet_formats(&self.sheet_name).expect("sheet exists");
        let writes: Vec<(FmtKey, u32)> = shown.into_iter().map(|(k, id)| (k, formats.store_for(k, changed[&id]))).collect();
        self.apply_step(Step { formats: writes, ..Step::default() })
    }

    /// Draw or remove borders on the selection, as one undo step. Outside
    /// and inside borders depend on where each cell sits in the selection.
    pub fn set_borders(&mut self, kind: BorderKind, edge: Edge) -> Result<(), String> {
        let b = self.selection_bounds();
        let whole = b.r0 == 0 && b.r1 >= MAX_ROW || b.c0 == 0 && b.c1 >= MAX_COL;
        let none = Edge::default();
        if whole || kind == BorderKind::All || kind == BorderKind::None {
            if whole && !matches!(kind, BorderKind::All | BorderKind::None) {
                return Err("Select a block of cells (not whole rows or columns) for these borders".into());
            }
            let e = if kind == BorderKind::None { none } else { edge };
            return self.update_format("Borders", move |f| f.borders = Borders { left: e, right: e, top: e, bottom: e });
        }
        if b.area() > 1_000_000 {
            return Err("That selection is too big for borders".into());
        }
        if self.workbook.sheet_formats(&self.sheet_name).is_none() {
            return Ok(());
        }
        let mut writes = Vec::new();
        let mut made: HashMap<(u32, Borders), u32> = HashMap::new();
        for r in b.r0..=b.r1 {
            for c in b.c0..=b.c1 {
                let key = FmtKey::Cell(c, r);
                let id = self.workbook.sheet_formats(&self.sheet_name).expect("sheet exists").shown(key);
                let mut borders = self.workbook.styles().get(id).borders;
                let (top, bottom, left, right) = (r == b.r0, r == b.r1, c == b.c0, c == b.c1);
                let set = |e: &mut Edge, on: bool| {
                    if on {
                        *e = edge;
                    }
                };
                match kind {
                    BorderKind::Outside => {
                        set(&mut borders.top, top);
                        set(&mut borders.bottom, bottom);
                        set(&mut borders.left, left);
                        set(&mut borders.right, right);
                    }
                    BorderKind::Inside => {
                        set(&mut borders.top, !top);
                        set(&mut borders.bottom, !bottom);
                        set(&mut borders.left, !left);
                        set(&mut borders.right, !right);
                    }
                    BorderKind::Top => set(&mut borders.top, top),
                    BorderKind::Bottom => set(&mut borders.bottom, bottom),
                    BorderKind::Left => set(&mut borders.left, left),
                    BorderKind::Right => set(&mut borders.right, right),
                    BorderKind::All | BorderKind::None => {}
                }
                let new_id = match made.get(&(id, borders)) {
                    Some(&n) => n,
                    None => {
                        let mut f = self.workbook.styles().get(id).clone();
                        f.borders = borders;
                        let n = self.workbook.intern_style(f);
                        made.insert((id, borders), n);
                        n
                    }
                };
                let formats = self.workbook.sheet_formats(&self.sheet_name).expect("sheet exists");
                writes.push((key, formats.store_for(key, new_id)));
            }
        }
        self.apply_step(Step { formats: writes, ..Step::default() })?;
        self.status_message = format!("Borders ({})", self.selection_ref());
        Ok(())
    }

    /// Set the number format of the selection (`General` clears it).
    pub fn set_number_format(&mut self, code: &str) -> Result<(), String> {
        let code = code.trim().to_string();
        let general = code.is_empty() || code.eq_ignore_ascii_case("general");
        self.update_format("Number format", move |f| f.num_fmt = if general { None } else { Some(code.clone()) })
    }

    /// One more or one fewer decimal place, starting from the active cell's format.
    pub fn step_decimals(&mut self, more: bool) -> Result<(), String> {
        let (c, r) = self.cursor();
        let mut code = self.format_here().code().to_string();
        if code.eq_ignore_ascii_case("general") {
            // Start from the decimals the value shows now, as Excel does.
            if let crate::formula::value::Value::Number(n) = self.cell_value(c, r) {
                let shown = crate::model::cell::number_text(n);
                let places = shown.split_once('.').map_or(0, |(_, d)| d.len().min(10));
                code = if places == 0 { "0".to_string() } else { format!("0.{}", "0".repeat(places)) };
            }
        }
        let next = crate::model::layout::change_decimals(&code, more);
        self.set_number_format(&next)
    }

    /// Remove all formatting from the selection.
    pub fn clear_formats(&mut self) -> Result<(), String> {
        let b = self.selection_bounds();
        let Some(formats) = self.workbook.sheet_formats(&self.sheet_name) else { return Ok(()) };
        let writes: Vec<(FmtKey, u32)> = formats.keys_for(b).into_iter().map(|k| (k, formats.store_for(k, 0))).collect();
        let mut layout = self.layout_here();
        layout.merges.retain(|m| !(m.c0 <= b.c1 && m.c1 >= b.c0 && m.r0 <= b.r1 && m.r1 >= b.r0));
        self.apply_step(Step { formats: writes, layout: Some(layout), ..Step::default() })?;
        self.status_message = format!("Cleared formats ({})", self.selection_ref());
        Ok(())
    }

    /// Copy the active cell's format to `b` (the Format Painter).
    pub fn paint_format(&mut self, style: u32, b: Bounds) -> Result<(), String> {
        let Some(formats) = self.workbook.sheet_formats(&self.sheet_name) else { return Ok(()) };
        let writes: Vec<(FmtKey, u32)> = formats.keys_for(b).into_iter().map(|k| (k, formats.store_for(k, style))).collect();
        self.apply_step(Step { formats: writes, ..Step::default() })?;
        self.status_message = format!("Format copied to {}", self.selection_ref());
        Ok(())
    }

    /// The style id of the active cell (for the Format Painter).
    pub fn style_here(&self) -> u32 {
        let (c, r) = self.cursor();
        self.workbook.style_id_at(&self.sheet_name, c, r)
    }

    // -------------------------------------------------------------- layout

    /// The current sheet's layout (a copy to change and pass to `set_layout`).
    pub fn layout_here(&self) -> SheetLayout {
        self.workbook.layout(&self.sheet_name).cloned().unwrap_or_default()
    }

    /// Replace the current sheet's layout as one undo step.
    pub fn set_layout(&mut self, layout: SheetLayout) -> Result<(), String> {
        self.apply_step(Step { layout: Some(layout), ..Step::default() })
    }

    /// Set (`Some`) or reset (`None`) the width of columns, in pixels at 100%.
    pub fn set_col_widths(&mut self, cols: impl IntoIterator<Item = u32>, width: Option<f32>) -> Result<(), String> {
        let mut layout = self.layout_here();
        for c in cols {
            match width {
                Some(w) => layout.col_widths.insert(c, w.max(MIN_SIZE)),
                None => layout.col_widths.remove(&c),
            };
        }
        self.set_layout(layout)
    }

    /// Set (`Some`) or reset (`None`) the height of rows, in pixels at 100%.
    pub fn set_row_heights(&mut self, rows: impl IntoIterator<Item = u32>, height: Option<f32>) -> Result<(), String> {
        let mut layout = self.layout_here();
        for r in rows {
            match height {
                Some(h) => layout.row_heights.insert(r, h.max(MIN_SIZE)),
                None => layout.row_heights.remove(&r),
            };
        }
        self.set_layout(layout)
    }

    /// Hide the selected columns (width 0, as Excel stores it), or show the
    /// hidden ones among them again.
    pub fn hide_cols(&mut self, hide: bool) -> Result<(), String> {
        let mut layout = self.layout_here();
        let cols = self.selected_cols();
        if hide {
            for c in cols {
                layout.col_widths.insert(c, 0.0);
            }
        } else {
            let (c0, c1) = (*cols.start(), *cols.end());
            // One column selected: the hidden ones beside it come back too.
            let (c0, c1) = if c0 == c1 { (c0.saturating_sub(1), c1 + 1) } else { (c0, c1) };
            layout.col_widths.retain(|&c, w| !((c0..=c1).contains(&c) && *w < 1.0));
        }
        self.set_layout(layout)
    }

    /// The currency format of the regional settings: `$#,##0.00`, `#,##0.00 "€"`.
    pub fn currency_format(&self) -> String {
        let r = &self.settings.regional;
        let decimals = if r.currency_decimals > 0 { format!(".{}", "0".repeat(usize::from(r.currency_decimals))) } else { String::new() };
        let symbol = if r.currency_symbol == "$" { "$".to_string() } else { format!("\"{}\"", r.currency_symbol.replace('"', "")) };
        match r.currency_position {
            crate::settings::CurrencyPosition::Before => format!("{}#,##0{}", symbol, decimals),
            _ => format!("#,##0{} {}", decimals, symbol),
        }
    }

    /// The columns of the selection (clipped to the used area when whole rows are selected).
    pub fn selected_cols(&self) -> std::ops::RangeInclusive<u32> {
        let ((c0, _), (c1, _)) = self.selection();
        let last = if c1 >= MAX_COL { self.used_extent().map_or(c0, |(c, _)| c.max(c0)) } else { c1 };
        c0..=last
    }

    /// The rows of the selection (clipped to the used area when whole columns are selected).
    pub fn selected_rows(&self) -> std::ops::RangeInclusive<u32> {
        let ((_, r0), (_, r1)) = self.selection();
        let last = if r1 >= MAX_ROW { self.used_extent().map_or(r0, |(_, r)| r.max(r0)) } else { r1 };
        r0..=last
    }

    /// Merge the selection into one cell. Like Excel, only the top-left
    /// value is kept; `center` also centres it.
    pub fn merge_selection(&mut self, center: bool) -> Result<(), String> {
        let b = self.selection_bounds();
        if b.c1 >= MAX_COL || b.r1 >= MAX_ROW {
            return Err("Select a range, not whole rows or columns, to merge".to_string());
        }
        if b.area() == 1 {
            return Err("Select more than one cell to merge".to_string());
        }
        if self.workbook.tables().iter().any(|t| t.sheet == self.sheet_name && t.bounds.c0 <= b.c1 && t.bounds.c1 >= b.c0 && t.bounds.r0 <= b.r1 && t.bounds.r1 >= b.r0) {
            return Err("Cells in a table cannot be merged".to_string());
        }
        let mut layout = self.layout_here();
        // Merging over existing merged areas absorbs them.
        let mut area = b;
        loop {
            let grown = layout.merges_in(&area).fold(area, |a, m| Bounds { c0: a.c0.min(m.c0), r0: a.r0.min(m.r0), c1: a.c1.max(m.c1), r1: a.r1.max(m.r1) });
            if grown == area {
                break;
            }
            area = grown;
        }
        layout.merges.retain(|m| !(m.c0 >= area.c0 && m.c1 <= area.c1 && m.r0 >= area.r0 && m.r1 <= area.r1));
        layout.merges.push(area);
        let dropped: Vec<(u32, u32, CellInput)> = self
            .workbook
            .filled_cells(&self.sheet_name, area)
            .into_iter()
            .filter(|&(c, r)| (c, r) != (area.c0, area.r0))
            .map(|(c, r)| (c, r, CellInput::Empty))
            .collect();
        let lost = dropped.len();
        let formats = if center {
            let Some(f) = self.workbook.sheet_formats(&self.sheet_name) else { return Ok(()) };
            let key = FmtKey::Cell(area.c0, area.r0);
            let mut fmt = self.workbook.styles().get(f.shown(key)).clone();
            fmt.h_align = crate::model::layout::HAlign::Center;
            let id = self.workbook.intern_style(fmt);
            let store = self.workbook.sheet_formats(&self.sheet_name).expect("sheet exists").store_for(key, id);
            vec![(key, store)]
        } else {
            Vec::new()
        };
        self.apply_step(Step { cells: dropped, formats, layout: Some(layout), ..Step::default() })?;
        self.cursor_col = area.c0;
        self.cursor_row = area.r0;
        self.sel_end = (area.c1, area.r1);
        self.status_message = match lost {
            0 => format!("Merged {}", self.selection_ref()),
            n => format!("Merged {}; only the top-left value was kept ({} cleared, Ctrl+Z to undo)", self.selection_ref(), n),
        };
        Ok(())
    }

    /// Split merged areas that overlap the selection.
    pub fn unmerge_selection(&mut self) -> Result<(), String> {
        let b = self.selection_bounds();
        let mut layout = self.layout_here();
        let before = layout.merges.len();
        layout.merges.retain(|m| !(m.c0 <= b.c1 && m.c1 >= b.c0 && m.r0 <= b.r1 && m.r1 >= b.r0));
        if layout.merges.len() == before {
            self.status_message = "Nothing merged here".to_string();
            return Ok(());
        }
        self.set_layout(layout)?;
        self.status_message = "Unmerged cells".to_string();
        Ok(())
    }

    /// The merged area covering a cell on the current sheet.
    pub fn merge_at(&self, col: u32, row: u32) -> Option<Bounds> {
        self.workbook.layout(&self.sheet_name).and_then(|l| l.merge_at(col, row))
    }

    /// Freeze the rows above and columns left of the active cell
    /// (`top_row`/`first_col` freeze just those); `None` unfreezes.
    pub fn freeze_panes(&mut self, panes: Option<(u32, u32)>) -> Result<(), String> {
        let mut layout = self.layout_here();
        layout.freeze = panes.filter(|&(c, r)| c > 0 || r > 0);
        self.set_layout(layout)?;
        self.status_message = match panes.filter(|&(c, r)| c > 0 || r > 0) {
            Some((0, r)) => format!("Froze the top {} row{}", r, if r == 1 { "" } else { "s" }),
            Some((c, 0)) => format!("Froze the first {} column{}", c, if c == 1 { "" } else { "s" }),
            Some((c, r)) => format!("Froze rows and columns above and left of {}", cell_name(c, r)),
            None => "Unfroze panes".to_string(),
        };
        Ok(())
    }

    /// Put a picture on the current sheet, as one undo step.
    /// Insert as many rows as are selected, above the selection.
    pub fn insert_rows(&mut self) -> Result<(), String> {
        let ((_, r0), (_, r1)) = self.selection();
        let (sheet, n) = (self.sheet_name.clone(), r1 - r0 + 1);
        if n > MAX_ROW {
            return Err("Select some rows (not the whole sheet) to insert".into());
        }
        self.book_step("Insert rows", |wb| wb.insert_rows(&sheet, r0, n))
    }

    /// Delete the selected rows.
    pub fn delete_rows(&mut self) -> Result<(), String> {
        let ((_, r0), (_, r1)) = self.selection();
        let sheet = self.sheet_name.clone();
        self.book_step("Delete rows", |wb| wb.delete_rows(&sheet, r0, r1 - r0 + 1))?;
        let c = self.cursor_col;
        self.select_cell(c, r0);
        Ok(())
    }

    /// Insert as many columns as are selected, left of the selection.
    pub fn insert_cols(&mut self) -> Result<(), String> {
        let ((c0, _), (c1, _)) = self.selection();
        let (sheet, n) = (self.sheet_name.clone(), c1 - c0 + 1);
        if n > MAX_COL {
            return Err("Select some columns (not the whole sheet) to insert".into());
        }
        self.book_step("Insert columns", |wb| wb.insert_cols(&sheet, c0, n))
    }

    /// Delete the selected columns.
    pub fn delete_cols(&mut self) -> Result<(), String> {
        let ((c0, _), (c1, _)) = self.selection();
        let sheet = self.sheet_name.clone();
        self.book_step("Delete columns", |wb| wb.delete_cols(&sheet, c0, c1 - c0 + 1))?;
        let r = self.cursor_row;
        self.select_cell(c0, r);
        Ok(())
    }

    pub fn insert_picture(&mut self, picture: Picture) -> Result<(), String> {
        let mut layout = self.layout_here();
        let name = picture.name.clone();
        layout.pictures.push(picture);
        self.set_layout(layout)?;
        self.status_message = format!("Inserted {}", name);
        Ok(())
    }

    /// Move, resize or rename the picture at `index`.
    pub fn update_picture(&mut self, index: usize, picture: Picture) -> Result<(), String> {
        let mut layout = self.layout_here();
        let Some(slot) = layout.pictures.get_mut(index) else { return Err("That picture is gone".to_string()) };
        *slot = picture;
        self.set_layout(layout)
    }

    pub fn delete_picture(&mut self, index: usize) -> Result<(), String> {
        let mut layout = self.layout_here();
        if index >= layout.pictures.len() {
            return Ok(());
        }
        let p = layout.pictures.remove(index);
        self.set_layout(layout)?;
        self.status_message = format!("Deleted {}", p.name);
        Ok(())
    }

    /// Bring a picture to the front (`true`) or send it to the back.
    pub fn reorder_picture(&mut self, index: usize, front: bool) -> Result<usize, String> {
        let mut layout = self.layout_here();
        if index >= layout.pictures.len() {
            return Ok(index);
        }
        let p = layout.pictures.remove(index);
        let at = if front { layout.pictures.len() } else { 0 };
        layout.pictures.insert(at, p);
        self.set_layout(layout)?;
        Ok(at)
    }

    /// The text a cell shows, with its number format applied.
    pub(crate) fn formatted_number(&self, n: f64, format: &CellFormat) -> Option<String> {
        let code = format.num_fmt.as_deref()?;
        if code.eq_ignore_ascii_case("general") {
            return None;
        }
        Some(crate::formula::format::format_number(n, code))
    }

    /// Store a typed entry: numbers typed with `%`, a currency symbol,
    /// thousands separators, dates or times get a matching format when the
    /// cell's format is General (as Excel does). One undo step.
    pub(crate) fn store_typed(&mut self, col: u32, row: u32, text: &str) -> Result<(), String> {
        let rules = self.settings.parse_rules();
        let input = CellInput::parse_with(text, &rules);
        let format = self.cell_format(col, row);
        let general = format.num_fmt.is_none();
        let text_format = format.num_fmt.as_deref() == Some("@");
        // A cell formatted as Text keeps what is typed, as text.
        if text_format && !text.starts_with('=') {
            let input = if text.is_empty() { CellInput::Empty } else { CellInput::Text(text.to_string()) };
            return self.apply_step(Step { cells: vec![(col, row, input)], ..Step::default() });
        }
        if let CellInput::Text(t) = &input
            && let Some((n, code)) = typed_entry(t, &self.settings.regional)
        {
            let formats = if general || is_date_format(&code) != is_date_format(format.code()) {
                let mut f = format.clone();
                f.num_fmt = Some(code);
                let id = self.workbook.intern_style(f);
                let key = FmtKey::Cell(col, row);
                let store = self.workbook.sheet_formats(&self.sheet_name).map_or(NO_STYLE, |f| f.store_for(key, id));
                vec![(key, store)]
            } else {
                Vec::new()
            };
            return self.apply_step(Step { cells: vec![(col, row, CellInput::Number(n))], formats, ..Step::default() });
        }
        self.apply_step(Step { cells: vec![(col, row, input)], ..Step::default() })
    }
}

/// Days from 1970-01-01 → (year, month, day).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// A real calendar date → Excel serial (Feb 30 and the like are refused).
fn date_serial(y: i64, m: u32, d: u32) -> Option<f64> {
    if !(1900..=9999).contains(&y) {
        return None;
    }
    let serial = iso_date_to_serial(&format!("{:04}-{:02}-{:02}", y, m, d))?;
    let (yy, mm, dd) = civil_from_days(serial as i64 - 25_569);
    ((yy, mm, dd) == (y, m, d)).then_some(serial)
}

/// `9:30`, `9:30:15`, `9:30 PM` → fraction of a day and its format.
fn typed_time(t: &str) -> Option<(f64, &'static str)> {
    let upper = t.trim().to_ascii_uppercase();
    let (clock, ampm) = match upper.strip_suffix("AM").or_else(|| upper.strip_suffix("A")) {
        Some(rest) => (rest.trim_end(), Some(false)),
        None => match upper.strip_suffix("PM").or_else(|| upper.strip_suffix("P")) {
            Some(rest) => (rest.trim_end(), Some(true)),
            None => (upper.as_str(), None),
        },
    };
    let parts: Vec<&str> = clock.split(':').collect();
    if !(2..=3).contains(&parts.len()) || parts.iter().any(|p| p.is_empty() || p.len() > 2 || !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let mut h: u32 = parts[0].parse().ok()?;
    let m: u32 = parts[1].parse().ok()?;
    let s: u32 = parts.get(2).map_or(Some(0), |p| p.parse().ok())?;
    if m > 59 || s > 59 {
        return None;
    }
    match ampm {
        Some(pm) => {
            if !(1..=12).contains(&h) {
                return None;
            }
            h = h % 12 + if pm { 12 } else { 0 };
        }
        None if h > 23 => return None,
        None => {}
    }
    let code = match (ampm.is_some(), parts.len() == 3) {
        (true, true) => "h:mm:ss AM/PM",
        (true, false) => "h:mm AM/PM",
        (false, true) => "h:mm:ss",
        (false, false) => "h:mm",
    };
    Some((f64::from(h * 3600 + m * 60 + s) / 86_400.0, code))
}

/// A date typed in full (four-digit year): `2024-03-15`, `2024/3/15`, or
/// day/month order from the regional settings (`15/03/2024`, `03/15/2024`),
/// optionally followed by a time.
fn typed_date(t: &str, order: DateFormat) -> Option<(f64, String)> {
    let (date, time) = match t.trim().split_once(' ') {
        Some((d, rest)) => (d, Some(rest)),
        None => (t.trim(), None),
    };
    let sep = if date.contains('-') { '-' } else if date.contains('/') { '/' } else if date.contains('.') { '.' } else { return None };
    let parts: Vec<&str> = date.split(sep).collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let n = |i: usize| parts[i].parse::<u32>().ok();
    let (y, m, d, code) = if parts[0].len() == 4 {
        (n(0)?, n(1)?, n(2)?, "yyyy-mm-dd")
    } else if parts[2].len() == 4 {
        match order {
            DateFormat::MonthDayYear => (n(2)?, n(0)?, n(1)?, "mm/dd/yyyy"),
            // Year-first users typing day/month/year: day first is the usual reading.
            DateFormat::DayMonthYear | DateFormat::YearMonthDay => (n(2)?, n(1)?, n(0)?, "dd/mm/yyyy"),
        }
    } else {
        return None;
    };
    let serial = date_serial(i64::from(y), m, d)?;
    match time {
        None => Some((serial, code.to_string())),
        Some(t) => {
            let (frac, tcode) = typed_time(t)?;
            Some((serial + frac, format!("{} {}", code, tcode)))
        }
    }
}

/// How Excel reads a typed entry that is not a plain number: the number and
/// the format it gets. `None` keeps the entry as text.
pub fn typed_entry(text: &str, regional: &RegionalSettings) -> Option<(f64, String)> {
    let t = text.trim();
    if t.is_empty() || t.len() > 40 {
        return None;
    }
    if let Some(found) = typed_date(t, regional.date_format) {
        return Some(found);
    }
    if let Some((n, code)) = typed_time(t) {
        return Some((n, code.to_string()));
    }
    let (dec, group) = match regional.decimal_separator {
        crate::settings::DecimalSeparator::Comma => (',', '.'),
        _ => ('.', ','),
    };
    // Sign, then the number with optional grouping and currency or percent.
    let (neg, body) = if let Some(rest) = t.strip_prefix('-') {
        (true, rest.trim_start())
    } else if t.starts_with('(') && t.ends_with(')') {
        (true, t[1..t.len() - 1].trim())
    } else {
        (false, t)
    };
    let symbol = regional.currency_symbol.trim();
    let mut currency = None;
    let mut body = body.to_string();
    for sym in [symbol, "$", "€", "£", "¥"] {
        if sym.is_empty() {
            continue;
        }
        if let Some(rest) = body.strip_prefix(sym) {
            currency = Some((sym.to_string(), true));
            body = rest.trim_start().to_string();
            break;
        }
        if let Some(rest) = body.strip_suffix(sym) {
            currency = Some((sym.to_string(), false));
            body = rest.trim_end().to_string();
            break;
        }
    }
    let (body, neg) = match body.strip_prefix('-') {
        Some(rest) if !neg => (rest.to_string(), true),
        _ => (body, neg),
    };
    let percent = body.ends_with('%');
    let digits = body.trim_end_matches('%').trim();
    if digits.is_empty() || !digits.chars().next()?.is_ascii_digit() {
        return None;
    }
    let (int_part, frac_part) = match digits.split_once(dec) {
        Some((i, f)) => (i, Some(f)),
        None => (digits, None),
    };
    if frac_part.is_some_and(|f| !f.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let grouped = int_part.contains(group);
    if grouped {
        // 1,234,567: groups of three after the first.
        let groups: Vec<&str> = int_part.split(group).collect();
        if groups[0].is_empty() || groups[0].len() > 3 || groups[1..].iter().any(|g| g.len() != 3) {
            return None;
        }
    }
    let int_digits: String = int_part.chars().filter(|&c| c != group).collect();
    if !int_digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    // Only something more than a plain number (plain ones were read already).
    if !percent && currency.is_none() && !grouped {
        return None;
    }
    let places = frac_part.map_or(0, str::len);
    let value: f64 = format!("{}.{}", int_digits, frac_part.unwrap_or("0")).parse().ok()?;
    let value = if neg { -value } else { value };
    let decimals = if places > 0 { format!(".{}", "0".repeat(places.min(10))) } else { String::new() };
    if percent {
        return Some((value / 100.0, format!("0{}%", decimals)));
    }
    let number = format!("#,##0{}", if currency.is_some() && places == 0 { "" } else { &decimals });
    let code = match currency {
        Some((sym, before)) => {
            let quoted = if sym == "$" { sym } else { format!("\"{}\"", sym) };
            if before { format!("{}{}", quoted, number) } else { format!("{} {}", number, quoted) }
        }
        None => number,
    };
    Some((value, code))
}

/// What the edit box shows for a number with this format: dates and times
/// as typed (so they read back the same), percentages with `%`. `None`
/// shows the plain number.
pub fn edit_text_for_format(n: f64, code: &str) -> Option<String> {
    if code.contains('%') && !code.contains('"') {
        let pct = crate::model::cell::number_text(((n * 100.0) * 1e9).round() / 1e9);
        return Some(format!("{}%", pct));
    }
    if !is_date_format(code) || !n.is_finite() || n < 0.0 {
        return None;
    }
    let days = n.floor();
    let secs = ((n - days) * 86_400.0).round() as u32;
    let (h, m, s) = (secs / 3600 % 24, secs / 60 % 60, secs % 60);
    let time = if s > 0 { format!("{}:{:02}:{:02}", h, m, s) } else { format!("{}:{:02}", h, m) };
    // Time-only formats and values below one day show only the time.
    let lower = code.to_ascii_lowercase();
    let has_date = lower.contains('y') || lower.contains('d') || (lower.contains('m') && !lower.contains('h') && !lower.contains('s'));
    if !has_date || days < 1.0 {
        return Some(time);
    }
    let (y, mo, d) = civil_from_days(days as i64 - 25_569);
    let date = format!("{:04}-{:02}-{:02}", y, mo, d);
    Some(if secs == 0 { date } else { format!("{} {}", date, time) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Workbook;

    fn regional() -> RegionalSettings {
        RegionalSettings::default()
    }

    #[test]
    fn typed_entries() {
        let r = regional();
        assert_eq!(typed_entry("10%", &r), Some((0.1, "0%".to_string())));
        assert_eq!(typed_entry("12.5%", &r), Some((0.125, "0.0%".to_string())));
        assert_eq!(typed_entry("$1,200", &r), Some((1200.0, "$#,##0".to_string())));
        assert_eq!(typed_entry("$1,200.50", &r), Some((1200.5, "$#,##0.00".to_string())));
        assert_eq!(typed_entry("-$5", &r), Some((-5.0, "$#,##0".to_string())));
        assert_eq!(typed_entry("1,234,567", &r), Some((1_234_567.0, "#,##0".to_string())));
        assert_eq!(typed_entry("2024-03-15", &r), Some((45366.0, "yyyy-mm-dd".to_string())));
        assert_eq!(typed_entry("2024-02-30", &r), None);
        assert_eq!(typed_entry("9:30", &r), Some((9.5 / 24.0, "h:mm".to_string())));
        assert_eq!(typed_entry("9:30 PM", &r), Some((21.5 / 24.0, "h:mm AM/PM".to_string())));
        // Left alone: IDs, codes and text.
        for keep in ["007", "1,23", "12-34", "A1", "hello", "1/2", "25:00", "3.5", "1-2-3"] {
            assert_eq!(typed_entry(keep, &r), None, "{}", keep);
        }
    }

    #[test]
    fn edit_text_reads_back() {
        let r = regional();
        for typed in ["2024-03-15", "9:30", "2024-03-15 9:30", "15%"] {
            let (n, code) = typed_entry(typed, &r).unwrap();
            let shown = edit_text_for_format(n, &code).unwrap();
            assert_eq!(typed_entry(&shown, &r).map(|(m, _)| m), Some(n), "{} → {}", typed, shown);
        }
    }

    fn state() -> AppState {
        AppState::new(Workbook::new(), "Sheet1".to_string())
    }

    #[test]
    fn typing_a_date_formats_the_cell_and_undoes_in_one_step() {
        let mut s = state();
        s.select_cell(0, 0);
        s.start_edit_with("2024-03-15");
        assert!(s.commit_edit());
        assert_eq!(s.cell_value(0, 0), crate::formula::value::Value::Number(45366.0));
        assert_eq!(s.cell_format(0, 0).num_fmt.as_deref(), Some("yyyy-mm-dd"));
        assert_eq!(s.cell_display(0, 0), "2024-03-15");
        assert_eq!(s.raw_cell_text(0, 0), "2024-03-15");
        s.undo();
        assert_eq!(s.raw_cell_text(0, 0), "");
        assert!(s.cell_format(0, 0).num_fmt.is_none());
        s.redo();
        assert_eq!(s.cell_display(0, 0), "2024-03-15");
    }

    #[test]
    fn formatting_whole_columns_and_clearing() {
        let mut s = state();
        s.select_column(1);
        s.update_format("Bold", |f| f.bold = true).unwrap();
        assert!(s.cell_format(1, 500_000).bold);
        assert!(!s.cell_format(0, 0).bold);
        s.select_cell(1, 3);
        s.clear_formats().unwrap();
        assert!(!s.cell_format(1, 3).bold);
        assert!(s.cell_format(1, 4).bold);
        s.undo();
        assert!(s.cell_format(1, 3).bold);
        s.undo();
        assert!(!s.cell_format(1, 3).bold);
    }

    #[test]
    fn number_formats_show_and_decimals_step() {
        let mut s = state();
        s.set_cell_text(0, 0, "1234.5");
        s.select_cell(0, 0);
        s.set_number_format("#,##0.00").unwrap();
        assert_eq!(s.cell_display(0, 0), "1,234.50");
        s.step_decimals(false).unwrap();
        assert_eq!(s.cell_display(0, 0), "1,234.5");
        s.set_number_format("General").unwrap();
        s.step_decimals(true).unwrap();
        assert_eq!(s.cell_format(0, 0).num_fmt.as_deref(), Some("0.00"));
    }

    #[test]
    fn merging_keeps_top_left_and_undoes() {
        let mut s = state();
        s.set_cell_text(0, 0, "Title");
        s.set_cell_text(1, 0, "lost");
        s.select_cell(0, 0);
        s.extend_to(2, 0);
        s.merge_selection(true).unwrap();
        assert_eq!(s.merge_at(1, 0), Some(Bounds { c0: 0, r0: 0, c1: 2, r1: 0 }));
        assert_eq!(s.raw_cell_text(1, 0), "");
        assert_eq!(s.cell_format(0, 0).h_align, crate::model::layout::HAlign::Center);
        s.undo();
        assert_eq!(s.merge_at(1, 0), None);
        assert_eq!(s.raw_cell_text(1, 0), "lost");
    }

    #[test]
    fn text_format_keeps_entries_as_text() {
        let mut s = state();
        s.select_cell(0, 0);
        s.set_number_format("@").unwrap();
        s.set_cell_text(0, 0, "00123");
        s.set_cell_text(0, 0, "1e5");
        assert_eq!(s.cell_value(0, 0), crate::formula::value::Value::Text("1e5".into()));
    }

    #[test]
    fn protection_blocks_formatting() {
        let mut s = state();
        s.protect_sheet("", crate::model::protection::Allow::default()).unwrap();
        assert!(s.update_format("Bold", |f| f.bold = true).is_err());
        assert!(s.set_col_widths([0], Some(200.0)).is_err());
    }
}

#[cfg(test)]
mod row_tests {
    use crate::app::AppState;
    use crate::model::Workbook;

    #[test]
    fn insert_and_delete_rows_undo() {
        let mut s = AppState::new(Workbook::new(), "Sheet1".into());
        s.set_cell_text(0, 0, "1");
        s.set_cell_text(0, 1, "2");
        s.set_cell_text(1, 0, "=A2*2");
        s.select_cell(0, 1);
        s.insert_rows().unwrap();
        assert_eq!(s.raw_cell_text(1, 0), "=A3*2");
        assert_eq!(s.raw_cell_text(0, 2), "2");
        s.set_cell_text(0, 1, "new");
        s.undo();
        assert_eq!(s.raw_cell_text(0, 1), "");
        s.undo();
        assert_eq!(s.raw_cell_text(1, 0), "=A2*2");
        assert_eq!(s.raw_cell_text(0, 1), "2");
        s.redo();
        assert_eq!(s.raw_cell_text(0, 2), "2");
        s.redo();
        assert_eq!(s.raw_cell_text(0, 1), "new");
        s.select_cell(5, 0);
        s.delete_cols().unwrap();
        s.select_cell(0, 0);
        s.extend_to(0, 1);
        s.delete_rows().unwrap();
        assert_eq!(s.raw_cell_text(0, 0), "2");
        s.undo();
        assert_eq!(s.raw_cell_text(0, 0), "1");
    }
}
