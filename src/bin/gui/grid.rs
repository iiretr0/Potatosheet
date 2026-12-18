//! The grid: cells with their formats, merged cells, frozen panes, row
//! heights, pictures, the column and row headings, and what the mouse does
//! on all of them.
//!
//! Only what is on screen is laid out and painted, so big sheets stay quick
//! on slow machines.

use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::Arc;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{Galley, Painter};
use potatosheet::model::layout::{Borders, CellFormat, Edge, HAlign, LineStyle, VAlign};
use potatosheet::model::rules::{CellStyle, Note};
use potatosheet::model::chart::{ChartSpec, SeriesData};
use potatosheet::model::Picture;
use std::rc::Rc;

use super::*;

/// Excel's sizes at 100%: 64 px columns, 20 px rows.
pub const DEFAULT_COL_WIDTH: f32 = 64.0;
pub const DEFAULT_ROW_HEIGHT: f32 = 20.0;
/// Space between a cell's edge and its text, at 100%.
const PAD: f32 = 4.0;
/// One indent step, at 100%.
const INDENT: f32 = 9.0;

/// A column or row being resized: its new size at 100%.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Resize {
    Col(u32, f32),
    Row(u32, f32),
}

// ================================================================= geometry

/// Column positions for one frame, at the current zoom.
pub struct ColLayout {
    /// `starts[c]` is the left edge of column c, `starts[n]` the right edge of the last.
    starts: Vec<f32>,
}

impl ColLayout {
    pub fn n(&self) -> u32 {
        (self.starts.len() - 1) as u32
    }
    pub fn total(&self) -> f32 {
        *self.starts.last().unwrap_or(&0.0)
    }
    pub fn left(&self, c: u32) -> f32 {
        self.starts[(c as usize).min(self.starts.len() - 1)]
    }
    pub fn right(&self, c: u32) -> f32 {
        self.starts[(c as usize + 1).min(self.starts.len() - 1)]
    }
    /// Column at content x (clamped to the grid). Hidden (zero-width)
    /// columns are never hit.
    pub fn col_at(&self, x: f32) -> u32 {
        let i = self.starts.partition_point(|&s| s <= x);
        (i.saturating_sub(1) as u32).min(self.n().saturating_sub(1))
    }
}

/// The rows the grid shows (hidden ones skipped) and where they are.
/// Rows have the default height unless the sheet gives them their own.
pub struct RowMap {
    pub hidden: Vec<u32>,
    rh: f32,
    /// Rows with their own height: (display row, height, extra space above
    /// it from earlier such rows).
    tall: Vec<(u32, f32, f32)>,
}

impl RowMap {
    fn new(hidden: Vec<u32>, rh: f32, heights: &[(u32, f32)]) -> Self {
        let mut tall = Vec::with_capacity(heights.len());
        let mut extra = 0.0;
        for &(r, h) in heights {
            if hidden.binary_search(&r).is_ok() {
                continue;
            }
            let d = r - hidden.partition_point(|&x| x < r) as u32;
            tall.push((d, h, extra));
            extra += h - rh;
        }
        RowMap { hidden, rh, tall }
    }

    /// Display position of a sheet row (a hidden row shares the next row's).
    pub fn disp(&self, row: u32) -> u32 {
        row - self.hidden.partition_point(|&h| h < row) as u32
    }

    /// Sheet row shown at display position `d`.
    pub fn sheet(&self, d: u32) -> u32 {
        let mut r = d;
        loop {
            let next = d + self.hidden.partition_point(|&h| h <= r) as u32;
            if next == r {
                return r.min(MAX_ROW);
            }
            r = next;
        }
    }

    /// Is the row just above `row` hidden (draw a marker)?
    pub fn gap_above(&self, row: u32) -> bool {
        row > 0 && self.hidden.binary_search(&(row - 1)).is_ok()
    }

    /// Top of display row `d`, in content coordinates.
    pub fn top(&self, d: u32) -> f32 {
        let i = self.tall.partition_point(|t| t.0 < d);
        let extra = if i == 0 {
            0.0
        } else {
            let (_, h, e) = self.tall[i - 1];
            e + h - self.rh
        };
        d as f32 * self.rh + extra
    }

    pub fn height(&self, d: u32) -> f32 {
        match self.tall.binary_search_by_key(&d, |t| t.0) {
            Ok(i) => self.tall[i].1,
            Err(_) => self.rh,
        }
    }

    /// Display row at content y (not limited to the rows that exist).
    pub fn at(&self, y: f32) -> u32 {
        let y = y.max(0.0);
        let i = self.tall.partition_point(|&(d, _, e)| d as f32 * self.rh + e <= y);
        if i == 0 {
            return (y / self.rh) as u32;
        }
        let (d, h, e) = self.tall[i - 1];
        let top = d as f32 * self.rh + e;
        if y < top + h { d } else { d + 1 + ((y - top - h) / self.rh) as u32 }
    }
}

/// Where cells are for one frame. Frozen columns and rows stay pinned to
/// the top-left of the visible area while the rest scrolls under them.
pub struct Geo {
    pub cols: ColLayout,
    pub rows: RowMap,
    /// Display rows in the grid.
    pub n_rows: u32,
    /// Frozen columns and display rows, and the room they take.
    pub fc: u32,
    pub fd: u32,
    pub fw: f32,
    pub fh: f32,
    /// Content position of the visible area's top-left (the scroll offset).
    pub scroll: Vec2,
}

impl Geo {
    fn new(cols: ColLayout, rows: RowMap, n_rows: u32, freeze: Option<(u32, u32)>, viewport: Rect) -> Self {
        let (fc, fr) = freeze.unwrap_or((0, 0));
        let fc = fc.min(cols.n());
        let fd = rows.disp(fr.min(MAX_ROW)).min(n_rows);
        let (mut fw, mut fh) = (cols.left(fc), rows.top(fd));
        // Panes that would fill the window are not pinned.
        let (fc, fd) = (
            if fw > viewport.width() * 0.85 {
                fw = 0.0;
                0
            } else {
                fc
            },
            if fh > viewport.height() * 0.85 {
                fh = 0.0;
                0
            } else {
                fd
            },
        );
        Geo { cols, rows, n_rows, fc, fd, fw, fh, scroll: viewport.min.to_vec2() }
    }

    pub fn x0(&self, c: u32) -> f32 {
        if c < self.fc { self.scroll.x + self.cols.left(c) } else { self.cols.left(c) }
    }

    pub fn x1(&self, c: u32) -> f32 {
        self.x0(c) + self.cols.right(c) - self.cols.left(c)
    }

    pub fn y0_disp(&self, d: u32) -> f32 {
        if d < self.fd { self.scroll.y + self.rows.top(d) } else { self.rows.top(d) }
    }

    pub fn y1_disp(&self, d: u32) -> f32 {
        self.y0_disp(d) + self.rows.height(d)
    }

    pub fn col_at(&self, x: f32) -> u32 {
        if self.fc > 0 && x - self.scroll.x < self.fw { self.cols.col_at(x - self.scroll.x) } else { self.cols.col_at(x) }
    }

    pub fn disp_at(&self, y: f32) -> u32 {
        let d = if self.fd > 0 && y - self.scroll.y < self.fh { self.rows.at(y - self.scroll.y) } else { self.rows.at(y) };
        d.min(self.n_rows - 1)
    }

    /// A cell's rectangle in content coordinates.
    pub fn cell(&self, c: u32, r: u32) -> Rect {
        let d = self.rows.disp(r);
        Rect::from_min_max(Pos2::new(self.x0(c), self.y0_disp(d)), Pos2::new(self.x1(c), self.y1_disp(d)))
    }

    /// A block of cells' rectangle in content coordinates.
    pub fn area(&self, b: &Bounds) -> Rect {
        self.cell(b.c0, b.r0).union(self.cell(b.c1.min(self.cols.n().saturating_sub(1)), b.r1))
    }

    /// Visible scrolled columns and display rows (the frozen ones aside).
    fn scrolled(&self, view: Rect) -> (RangeInclusive<u32>, RangeInclusive<u32>) {
        let c0 = self.cols.col_at(view.min.x + self.fw).max(self.fc);
        let c1 = self.cols.col_at(view.max.x).max(c0);
        let d0 = self.rows.at(view.min.y + self.fh).max(self.fd).min(self.n_rows - 1);
        let d1 = self.rows.at(view.max.y).min(self.n_rows - 1).max(d0);
        (c0..=c1, d0..=d1)
    }
}

// ================================================================ painting

fn rgb([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// Black or white, whichever reads better on `fill`.
fn ink_on(fill: Color32) -> Color32 {
    let l = 0.299 * f32::from(fill.r()) + 0.587 * f32::from(fill.g()) + 0.114 * f32::from(fill.b());
    if l > 140.0 { Color32::from_rgb(25, 25, 25) } else { Color32::from_rgb(245, 245, 245) }
}

/// One side of a border, from `a` to `b`.
fn edge_line(p: &Painter, a: Pos2, b: Pos2, e: &Edge, auto: Color32) {
    let color = e.color.map_or(auto, rgb);
    let stroke = Stroke::new(e.style.width().max(1.0), color);
    match e.style {
        LineStyle::None => {}
        LineStyle::Dashed => p.extend(egui::Shape::dashed_line(&[a, b], stroke, 4.0, 2.0)),
        LineStyle::Dotted => p.extend(egui::Shape::dotted_line(&[a, b], color, 2.0, 0.6)),
        LineStyle::Double => {
            let n = (b - a).normalized().rot90() * 1.0;
            let thin = Stroke::new(1.0, color);
            p.line_segment([a - n, b - n], thin);
            p.line_segment([a + n, b + n], thin);
        }
        _ => {
            p.line_segment([a, b], stroke);
        }
    }
}

/// Draw `borders` on `rect`, skipping the sides `skip` (left, right, top, bottom).
fn paint_borders(p: &Painter, rect: Rect, b: &Borders, auto: Color32, skip: [bool; 4]) {
    let (l, r, t, bt) = (rect.left() - 0.5, rect.right() - 0.5, rect.top() - 0.5, rect.bottom() - 0.5);
    if !skip[0] && !b.left.is_none() {
        edge_line(p, Pos2::new(l, t), Pos2::new(l, bt), &b.left, auto);
    }
    if !skip[1] && !b.right.is_none() {
        edge_line(p, Pos2::new(r, t), Pos2::new(r, bt), &b.right, auto);
    }
    if !skip[2] && !b.top.is_none() {
        edge_line(p, Pos2::new(l, t), Pos2::new(r, t), &b.top, auto);
    }
    if !skip[3] && !b.bottom.is_none() {
        edge_line(p, Pos2::new(l, bt), Pos2::new(r, bt), &b.bottom, auto);
    }
}

/// A cell's conditional style, its own fill, and the fill shown (own or table).
type CellPaint = (Option<CellStyle>, Option<Color32>, Option<Color32>);

/// How a cell's text is drawn.
struct TextPlan {
    galley: Arc<Galley>,
    h: HAlign,
    v: VAlign,
    indent: f32,
    bold: bool,
    color: Color32,
    /// Plain text that may run over empty neighbours.
    spills: bool,
}

impl TextPlan {
    /// Where the galley goes in `rect`.
    fn pos(&self, rect: Rect, zoom: f32) -> Pos2 {
        let pad = PAD * zoom;
        let x = match self.h {
            HAlign::Center => rect.center().x,
            HAlign::Right => rect.right() - pad - self.indent,
            _ => rect.left() + pad + self.indent,
        };
        let h = self.galley.size().y;
        let y = match self.v {
            VAlign::Top => rect.top() + 1.0,
            VAlign::Center => rect.center().y - h / 2.0,
            VAlign::Bottom => rect.bottom() - h - 1.0,
        };
        Pos2::new(x, y)
    }

    fn paint(&self, p: &Painter, rect: Rect, clip: Rect, zoom: f32) {
        let p = p.with_clip_rect(clip.intersect(p.clip_rect()));
        let at = self.pos(rect, zoom);
        if self.bold {
            p.galley(at + Vec2::new(0.6, 0.0), self.galley.clone(), self.color);
        }
        p.galley(at, self.galley.clone(), self.color);
    }
}

impl PotatoApp {
    /// Row height at 100%: the user's choice, but never too small for the text.
    pub(super) fn row_h_at_100(&self) -> f32 {
        self.row_height.max((self.state.settings.display.grid_font_size * 1.25 + 4.0).round())
    }

    /// Row height on screen, at the current zoom.
    pub(super) fn row_h(&self) -> f32 {
        (self.row_h_at_100() * self.zoom).round().max(6.0)
    }

    /// A column's width at 100%: its own, else the sheet's default, else the app's.
    pub(super) fn col_width_at_100(&self, col: u32) -> f32 {
        if let Some(Resize::Col(c, w)) = self.size_preview
            && c == col
        {
            return w;
        }
        let layout = self.state.workbook.layout(&self.state.sheet_name);
        layout.and_then(|l| l.col_widths.get(&col).copied().or(l.default_col_width)).unwrap_or(self.default_col_width)
    }

    /// Column width on screen, at the current zoom.
    pub(super) fn col_width(&self, col: u32) -> f32 {
        self.col_width_at_100(col) * self.zoom
    }

    /// A row's height at 100%.
    fn row_height_at_100(&self, row: u32) -> f32 {
        if let Some(Resize::Row(r, h)) = self.size_preview
            && r == row
        {
            return h;
        }
        self.state.workbook.layout(&self.state.sheet_name).and_then(|l| l.row_heights.get(&row).copied()).unwrap_or(self.row_h_at_100())
    }

    /// The columns a resize of `col` applies to: every selected whole
    /// column when it is one of them, as in Excel.
    fn cols_for(&self, col: u32) -> Vec<u32> {
        let ((c0, r0), (c1, r1)) = self.state.selection();
        if r0 == 0 && r1 == MAX_ROW && (c0..=c1).contains(&col) && c1 - c0 < 1000 { (c0..=c1).collect() } else { vec![col] }
    }

    fn rows_for(&self, row: u32) -> Vec<u32> {
        let ((c0, r0), (c1, r1)) = self.state.selection();
        if c0 == 0 && c1 == MAX_COL && (r0..=r1).contains(&row) && r1 - r0 < 100_000 { (r0..=r1).collect() } else { vec![row] }
    }

    /// Report a refused change in the status bar.
    fn report(&mut self, result: Result<(), String>) {
        if let Err(e) = result {
            self.state.status_message = e;
        }
    }

    /// Width that fits a column's contents, on screen.
    fn fit_width(&self, col: u32, painter: &Painter) -> f32 {
        let mut width: f32 = 0.0;
        let column = Bounds { c0: col, r0: 0, c1: col, r1: MAX_ROW };
        for (c, r) in self.state.workbook.filled_cells(&self.state.sheet_name, column) {
            if self.state.merge_at(c, r).is_some() {
                continue;
            }
            let text = self.state.cell_display(c, r);
            let font = self.cell_font(self.state.cell_format(c, r));
            width = width.max(painter.layout_no_wrap(text, font, Color32::WHITE).size().x);
        }
        let header = painter.layout_no_wrap(col_label(col), FontId::proportional(12.5 * self.zoom), Color32::WHITE);
        (width.max(header.size().x) + (PAD * 2.0 + 4.0) * self.zoom).max(24.0 * self.zoom)
    }

    /// Size a column (and the other selected ones) to fit.
    pub(super) fn autofit(&mut self, col: u32, painter: &Painter) {
        let cols = self.cols_for(col);
        if !self.state.commit_edit() {
            return;
        }
        let mut layout = self.state.layout_here();
        for c in cols {
            layout.col_widths.insert(c, (self.fit_width(c, painter) / self.zoom).round());
        }
        let r = self.state.set_layout(layout);
        self.report(r);
    }

    /// Height that fits a row's contents at 100% (`None`: the default fits).
    fn fit_height(&self, row: u32, painter: &Painter) -> Option<f32> {
        let base = self.row_h_at_100();
        let line = self.state.settings.display.grid_font_size;
        let mut need: f32 = 0.0;
        for (c, r) in self.state.workbook.filled_cells(&self.state.sheet_name, Bounds { c0: 0, r0: row, c1: MAX_COL, r1: row }) {
            if self.state.merge_at(c, r).is_some() {
                continue;
            }
            let f = self.state.cell_format(c, r);
            let size = line * f.points() / 11.0;
            let mut h = size * 1.25 + 4.0;
            if f.wrap {
                let width = (self.col_width_at_100(c) - PAD * 2.0).max(4.0);
                let font = if f.font_name.as_deref().is_some_and(is_mono) { FontId::monospace(size) } else { FontId::proportional(size) };
                let mut job = LayoutJob::simple(self.state.cell_display(c, r), font, Color32::WHITE, width);
                job.halign = Align::LEFT;
                h = h.max(painter.layout_job(job).size().y + 4.0);
            }
            need = need.max(h);
        }
        (need > base + 0.5).then(|| need.ceil())
    }

    /// Size rows to fit their text (after a font size or wrap change).
    pub(super) fn autofit_rows(&mut self, rows: impl IntoIterator<Item = u32>, painter: &Painter) {
        let mut layout = self.state.layout_here();
        let mut changed = false;
        for r in rows.into_iter().take(2000) {
            let h = self.fit_height(r, painter);
            if layout.row_heights.get(&r).copied() != h {
                match h {
                    Some(h) => layout.row_heights.insert(r, h),
                    None => layout.row_heights.remove(&r),
                };
                changed = true;
            }
        }
        if changed {
            let r = self.state.set_layout(layout);
            self.report(r);
        }
    }

    /// Widen the columns of a fresh template so its labels show in full.
    /// The title row is left to spill over, and nothing gets narrower.
    pub(super) fn widen_to_fit(&mut self, ctx: &egui::Context) {
        let painter = ctx.layer_painter(egui::LayerId::background());
        let all = Bounds { c0: 0, r0: 1, c1: MAX_COL, r1: MAX_ROW };
        let mut widest: HashMap<u32, f32> = HashMap::new();
        for (c, r) in self.state.workbook.filled_cells(&self.state.sheet_name, all) {
            let text = self.state.cell_display(c, r);
            let w = painter.layout_no_wrap(text, self.grid_font(), Color32::WHITE).size().x + 16.0 * self.zoom;
            let e = widest.entry(c).or_default();
            *e = e.max(w);
        }
        let mut layout = self.state.layout_here();
        for (c, w) in widest {
            if w > self.col_width(c) {
                layout.col_widths.insert(c, (w.min(260.0 * self.zoom) / self.zoom).round());
            }
        }
        // Part of making the workbook, not a step to undo.
        let sheet = self.state.sheet_name.clone();
        let _ = self.state.workbook.set_layout(&sheet, layout);
    }

    /// The font a cell's format asks for, at the current zoom.
    pub(super) fn cell_font(&self, f: &CellFormat) -> FontId {
        let d = &self.state.settings.display;
        let size = (d.grid_font_size * f.points() / 11.0 * self.zoom).max(3.0);
        if d.grid_font == GridFont::Monospace || f.font_name.as_deref().is_some_and(is_mono) {
            FontId::monospace(size)
        } else {
            FontId::proportional(size)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn text_plan(
        &self,
        p: &Painter,
        pal: &Palette,
        view: &CellView,
        f: &CellFormat,
        style: &CellStyle,
        header: bool,
        own_fill: Option<Color32>,
        width: f32,
    ) -> TextPlan {
        let font = self.cell_font(f);
        let color = match (style.text, f.color) {
            (Some(c), _) | (None, Some(c)) => rgb(c),
            _ if view.kind == CellKind::Error => pal.error_text,
            _ if header => pal.table_header_text,
            _ => own_fill.map_or(pal.cell_text, ink_on),
        };
        let rtl = bidi::is_rtl(&view.text);
        let h = match f.h_align {
            HAlign::General => match view.kind {
                CellKind::Number => HAlign::Right,
                CellKind::Boolean | CellKind::Error => HAlign::Center,
                _ if rtl => HAlign::Right,
                _ => HAlign::Left,
            },
            HAlign::Justify => HAlign::Left,
            other => other,
        };
        let wrap = f.wrap && view.kind == CellKind::Text;
        let format = |color: Color32| TextFormat {
            font_id: font.clone(),
            color,
            italics: f.italic || style.italic,
            underline: if f.underline || style.underline { Stroke::new(1.0, color) } else { Stroke::NONE },
            strikethrough: if f.strike || style.strike { Stroke::new(1.0, color) } else { Stroke::NONE },
            ..Default::default()
        };
        let pad = PAD * self.zoom;
        let indent = f32::from(f.indent) * INDENT * self.zoom;
        let mut job = LayoutJob::single_section(bidi::visual(&view.text).into_owned(), format(color));
        job.halign = match h {
            HAlign::Center => Align::Center,
            HAlign::Right => Align::Max,
            _ => Align::Min,
        };
        if wrap {
            job.wrap.max_width = (width - pad * 2.0 - indent).max(4.0);
        }
        let mut galley = p.layout_job(job);
        // A number too wide for its cell shows as ####, as in Excel.
        if view.kind == CellKind::Number && galley.size().x + pad * 2.0 > width {
            let hash = p.layout_no_wrap("#".into(), font.clone(), color).size().x.max(1.0);
            let n = ((width - pad) / hash).floor().max(1.0) as usize;
            let mut job = LayoutJob::single_section("#".repeat(n), format(color));
            job.halign = Align::Max;
            galley = p.layout_job(job);
        }
        TextPlan {
            galley,
            h,
            v: f.v_align,
            indent,
            bold: f.bold || style.bold || header,
            color,
            spills: !wrap && view.kind == CellKind::Text && h == HAlign::Left,
        }
    }

    /// What a cell shows (its formula, with Show Formulas on).
    fn view_at(&self, c: u32, r: u32) -> CellView {
        let mut view = self.state.cell_view(c, r);
        if self.show_formulas {
            let raw = self.state.raw_cell_text(c, r);
            if raw.starts_with('=') {
                view.text = raw;
                view.kind = CellKind::Text;
                view.error = None;
            }
        }
        view
    }

    // ============================================================== pictures

    /// The texture of a picture, decoded the first time it is needed.
    fn picture_texture(&mut self, ctx: &egui::Context, pic: &Picture) -> Option<TextureHandle> {
        let key = pic.data.as_ptr() as usize;
        if let Some((_, t)) = self.textures.get(&key) {
            return t.clone();
        }
        // Largest side kept in memory: enough for the screen, light on memory.
        let max = self.state.settings.performance.picture_max_size;
        let texture = image::load_from_memory(&pic.data).ok().map(|img| {
            let img = if img.width() > max || img.height() > max { img.thumbnail(max, max) } else { img };
            let rgba = img.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let color = ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            ctx.load_texture(format!("picture-{}", key), color, TextureOptions::LINEAR)
        });
        // Pictures gone from the workbook and its undo history are let go.
        self.textures.retain(|_, (data, _)| std::sync::Arc::strong_count(data) > 1);
        self.textures.insert(key, (pic.data.clone(), texture.clone()));
        texture
    }

    /// The current sheet's pictures, with the one being dragged as it would be.
    fn pictures_shown(&self) -> Vec<Picture> {
        let mut pics = self.state.workbook.layout(&self.state.sheet_name).map(|l| l.pictures.clone()).unwrap_or_default();
        if let Some((i, p)) = &self.picture_preview
            && let Some(slot) = pics.get_mut(*i)
        {
            *slot = p.clone();
        }
        pics
    }

    /// The selected picture, when it is a chart.
    pub(super) fn selected_chart(&self) -> Option<usize> {
        let i = self.picture_sel?;
        self.state.workbook.layout(&self.state.sheet_name)?.pictures.get(i)?.is_chart().then_some(i)
    }

    /// What a chart plots, read again only when the workbook changed.
    fn chart_data(&mut self, spec: &ChartSpec) -> Rc<Vec<SeriesData>> {
        let key = spec as *const ChartSpec as usize;
        let generation = self.state.workbook.generation();
        if let Some((g, d)) = self.chart_cache.get(&key)
            && *g == generation
        {
            return d.clone();
        }
        if self.chart_cache.len() > 64 {
            self.chart_cache.clear();
        }
        let d = Rc::new(spec.data(&self.state.workbook));
        self.chart_cache.insert(key, (generation, d.clone()));
        d
    }

    /// Put a picture file on the sheet at the active cell.
    pub(super) fn insert_picture_file(&mut self, path: &Path) -> Result<(), String> {
        let data = std::fs::read(path).map_err(|e| format!("Could not read '{}': {}", path.display(), e))?;
        if data.len() > 64 << 20 {
            return Err("That picture is over 64 MB: make it smaller first".into());
        }
        // Check it decodes before it goes into the workbook.
        image::load_from_memory(&data).map_err(|e| format!("Could not read the picture: {}", e))?;
        let name = self.state.layout_here().next_picture_name();
        let max = (self.grid_size.x.min(self.grid_size.y) / self.zoom * 0.8).max(120.0);
        let mut pic = Picture::from_bytes(&name, data, self.state.cursor(), max)?;
        pic.description = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.state.commit_edit();
        self.state.insert_picture(pic)?;
        self.picture_sel = self.state.layout_here().pictures.len().checked_sub(1);
        Ok(())
    }

    // ================================================================ frame

    fn col_layout(&self) -> ColLayout {
        let used = self.state.used_extent().unwrap_or((0, 0));
        let mut far = used.0.max(self.state.cursor_col);
        if self.state.sel_end.0 < MAX_COL {
            far = far.max(self.state.sel_end.0);
        }
        let n = (far + 1 + 26 + self.extra_cols).clamp(40, MAX_COL + 1);
        let layout = self.state.workbook.layout(&self.state.sheet_name);
        let default = layout.and_then(|l| l.default_col_width).unwrap_or(self.default_col_width);
        let widths = layout.map(|l| &l.col_widths);
        let preview = match self.size_preview {
            Some(Resize::Col(c, w)) => Some((c, w)),
            _ => None,
        };
        let mut starts = Vec::with_capacity(n as usize + 1);
        let mut x = 0.0;
        starts.push(x);
        for c in 0..n {
            let w = match preview {
                Some((pc, pw)) if pc == c => pw,
                _ => widths.and_then(|m| m.get(&c)).copied().unwrap_or(default),
            };
            x += (w * self.zoom).max(0.0);
            starts.push(x);
        }
        ColLayout { starts }
    }

    fn row_map(&self) -> RowMap {
        let layout = self.state.workbook.layout(&self.state.sheet_name);
        let mut heights: Vec<(u32, f32)> = layout.map(|l| l.row_heights.iter().map(|(&r, &h)| (r, h)).collect()).unwrap_or_default();
        if let Some(Resize::Row(r, h)) = self.size_preview {
            match heights.binary_search_by_key(&r, |x| x.0) {
                Ok(i) => heights[i].1 = h,
                Err(i) => heights.insert(i, (r, h)),
            }
        }
        for h in &mut heights {
            h.1 = (h.1 * self.zoom).round().max(2.0);
        }
        RowMap::new(self.state.hidden_rows(), self.row_h(), &heights)
    }

    fn row_count(&self) -> u32 {
        let used = self.state.used_extent().unwrap_or((0, 0));
        let mut far = used.1.max(self.state.cursor_row);
        if self.state.sel_end.1 < MAX_ROW {
            far = far.max(self.state.sel_end.1);
        }
        (far + 1 + 100 + self.extra_rows).clamp(200, MAX_ROW + 1)
    }

    pub(super) fn render_grid(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());

        // Ctrl + mouse wheel zooms the grid.
        if ui.rect_contains_pointer(full) {
            let z = ui.input(|i| i.zoom_delta());
            if (z - 1.0).abs() > 0.001 {
                self.zoom = (self.zoom * z).clamp(ZOOM_RANGE.0, ZOOM_RANGE.1);
            }
        }
        // A picture selection belongs to the sheet it was made on.
        let pictures = self.state.workbook.layout(&self.state.sheet_name).map_or(0, |l| l.pictures.len());
        if self.picture_sel.is_some_and(|i| i >= pictures) {
            self.picture_sel = None;
        }
        let cols = self.col_layout();
        let rows = self.row_map();
        let n_rows = rows.disp(self.row_count()).max(1);
        let rh = self.row_h();
        let digits = (rows.sheet(n_rows - 1) + 1).to_string().len() as f32;
        let (head_h, rn_w) = if self.show_headings {
            let z = self.zoom.clamp(0.7, 2.0);
            ((HEADER_HEIGHT * z).round(), ((14.0 + digits * 7.5) * z).max(40.0 * z).round())
        } else {
            (0.0, 0.0)
        };

        let body = Rect::from_min_max(full.min + Vec2::new(rn_w, head_h), full.max);
        self.grid_size = body.size();
        let freeze = self.state.workbook.layout(&self.state.sheet_name).and_then(|l| l.freeze);
        let mut body_ui = ui.new_child(UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::Min)));
        let sheet_id = self.state.sheet_name.clone();
        let output = egui::ScrollArea::both()
            .id_salt(("grid", sheet_id))
            .auto_shrink([false, false])
            .show_viewport(&mut body_ui, |ui, viewport| {
                let geo = Geo::new(cols, rows, n_rows, freeze, viewport);
                self.grid_body(ui, viewport, &geo, pal);
                geo
            });
        let geo = output.inner;
        let visible_rows = ((body.height() - geo.fh) / rh).floor().max(1.0) as u32;
        self.page_rows = visible_rows.saturating_sub(1).max(1);

        if self.show_headings {
            self.grid_headers(ui, full, body, &geo, pal);
        }

        if !ui.input(|i| i.pointer.primary_down()) {
            self.finish_drag();
        }
    }

    /// The mouse button went up: commit what a drag was doing.
    fn finish_drag(&mut self) {
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        let preview = self.size_preview.take();
        match (drag, preview) {
            (Drag::ColSize { col, .. }, Some(Resize::Col(_, w))) => {
                let cols = self.cols_for(col);
                if self.state.commit_edit() {
                    let r = self.state.set_col_widths(cols, Some(w.round()));
                    self.report(r);
                }
            }
            (Drag::RowSize { row, .. }, Some(Resize::Row(_, h))) => {
                let rows = self.rows_for(row);
                if self.state.commit_edit() {
                    let r = self.state.set_row_heights(rows, Some(h.round()));
                    self.report(r);
                }
            }
            (Drag::Picture { .. }, _) => {
                if let Some((i, pic)) = self.picture_preview.take() {
                    let r = self.state.update_picture(i, pic);
                    self.report(r);
                }
            }
            (Drag::Cells | Drag::Columns | Drag::Rows, _) => {
                if let Some(style) = self.format_painter.take() {
                    let ((c0, r0), (c1, r1)) = self.state.selection();
                    let r = self.state.paint_format(style, Bounds { c0, r0, c1, r1 });
                    self.report(r);
                }
            }
            _ => {}
        }
        self.picture_preview = None;
    }

    #[allow(clippy::too_many_lines)]
    fn grid_body(&mut self, ui: &mut egui::Ui, viewport: Rect, geo: &Geo, pal: &Palette) {
        let rh = self.row_h();
        let zoom = self.zoom;
        let n_rows = geo.n_rows;
        let size = Vec2::new(geo.cols.total(), geo.rows.top(n_rows));
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let origin = rect.min;
        let off = origin.to_vec2();
        let layout = self.state.workbook.layout(&self.state.sheet_name).cloned().unwrap_or_default();
        let merges = layout.merges.clone();
        let merge_at = |c: u32, r: u32| merges.iter().find(|m| m.contains(c, r)).copied();
        let cell_rect = |c: u32, r: u32| geo.cell(c, r).translate(off);
        // A cell, or the merged cell it is part of.
        let span_rect = |c: u32, r: u32| match merge_at(c, r) {
            Some(m) => geo.area(&m).translate(off),
            None => cell_rect(c, r),
        };
        let cell_at = |p: Pos2| -> (u32, u32) {
            let q = p - off;
            (geo.col_at(q.x), geo.rows.sheet(geo.disp_at(q.y)))
        };
        let snap = |(c, r): (u32, u32)| merge_at(c, r).map_or((c, r), |m| (m.c0, m.r0));
        // Filter buttons on the header row, and the list drop-down of the active cell.
        let filter = self.state.filter();
        let button_rect = |c: u32, r: u32| {
            let cell = cell_rect(c, r);
            let side = (cell.height() - 6.0).clamp(10.0, 18.0);
            Rect::from_center_size(Pos2::new(cell.max.x - side / 2.0 - 3.0, cell.center().y), Vec2::splat(side))
        };
        let (cur_c, cur_r) = self.state.cursor();
        let list_button = (!self.state.editing && self.state.validation_here().is_some_and(|v| v.dropdown))
            .then(|| self.state.list_choices(cur_c, cur_r))
            .flatten()
            .map(|_| {
                let cell = span_rect(cur_c, cur_r);
                Rect::from_min_size(Pos2::new(cell.max.x + 1.0, cell.min.y), Vec2::new(16.0, cell.height()))
            });
        let filter_button_at = |p: Pos2| -> Option<u32> {
            let f = filter.as_ref()?;
            (f.bounds.c0..=f.bounds.c1).find(|&c| button_rect(c, f.bounds.r0).contains(p))
        };

        // Grow the grid as the user scrolls near its end.
        if viewport.max.y > size.y - rh * 10.0 && n_rows <= MAX_ROW {
            self.extra_rows += 100;
        }
        if viewport.max.x > size.x - self.default_col_width * zoom * 3.0 && geo.cols.n() <= MAX_COL {
            self.extra_cols += 10;
        }

        // ---- pictures: where they are, and which one the pointer is on
        let pictures = self.pictures_shown();
        let pic_rect = |p: &Picture| {
            let min = Pos2::new(geo.cols.left(p.anchor.0) + p.offset.0 * zoom, geo.rows.top(geo.rows.disp(p.anchor.1)) + p.offset.1 * zoom);
            Rect::from_min_size(min + off, Vec2::new(p.size.0, p.size.1) * zoom)
        };
        let handle_of = |r: Rect| Rect::from_center_size(r.right_bottom(), Vec2::splat(9.0));
        let (shift, primary_pressed, primary_down) =
            ui.input(|i| (i.modifiers.shift, i.pointer.primary_pressed(), i.pointer.primary_down()));
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let pic_hit = pointer.filter(|_| resp.hovered()).and_then(|p| {
            if let Some(i) = self.picture_sel
                && let Some(pic) = pictures.get(i)
                && handle_of(pic_rect(pic)).expand(2.0).contains(p)
            {
                return Some((i, true));
            }
            pictures.iter().enumerate().rev().find(|(_, pic)| pic_rect(pic).contains(p)).map(|(i, _)| (i, false))
        });
        match (pic_hit, self.drag) {
            (_, Drag::Picture { resize: true, .. }) | (Some((_, true)), _) => ui.ctx().set_cursor_icon(CursorIcon::ResizeNwSe),
            (_, Drag::Picture { .. }) | (Some(_), _) => ui.ctx().set_cursor_icon(CursorIcon::Move),
            _ => {}
        }
        if let Drag::Picture { index, from, resize } = self.drag
            && primary_down
            && let (Some(p), Some(base)) = (pointer, layout.pictures.get(index))
        {
            let d = (p - from) / zoom;
            let mut pic = base.clone();
            if resize {
                let w = (base.size.0 + d.x).max(8.0);
                pic.size = if shift { (w, (base.size.1 + d.y).max(8.0)) } else { (w, (w * base.size.1 / base.size.0.max(1.0)).max(8.0)) };
            } else {
                let start = pic_rect(base).min - off;
                let x = (start.x + p.x - from.x).max(0.0);
                let y = (start.y + p.y - from.y).max(0.0);
                let c = geo.cols.col_at(x);
                let dr = geo.rows.at(y).min(n_rows - 1);
                pic.anchor = (c, geo.rows.sheet(dr));
                pic.offset = (((x - geo.cols.left(c)) / zoom).max(0.0), ((y - geo.rows.top(dr)) / zoom).max(0.0));
            }
            self.picture_preview = (pic != *base).then_some((index, pic));
        }

        // ---- the fill handle: the small square at the selection's corner
        let ((h_c0, h_r0), (h_c1, h_r1)) = self.state.selection();
        let handle = (!self.state.editing
            && h_c1 < MAX_COL
            && h_r1 < MAX_ROW
            && h_c1 < geo.cols.n()
            && geo.rows.disp(h_r1) < n_rows
            && !geo.rows.hidden.contains(&h_r1)
            && self.picture_sel.is_none())
        .then(|| Rect::from_center_size(span_rect(h_c1, h_r1).right_bottom() - Vec2::splat(1.0), Vec2::splat(7.0)));
        let on_handle = |p: Pos2| handle.is_some_and(|h| h.expand(3.0).contains(p));
        if pointer.is_some_and(on_handle) && resp.hovered() || matches!(self.drag, Drag::Fill { .. }) {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        } else if self.format_painter.is_some() && resp.hovered() && pic_hit.is_none() {
            ui.ctx().set_cursor_icon(CursorIcon::Cell);
        }
        if let Drag::Fill { source } = self.drag {
            if primary_down {
                if let Some(p) = pointer {
                    let (c, r) = cell_at(p);
                    let down = r as i64 - source.r1 as i64;
                    let up = source.r0 as i64 - r as i64;
                    let right = c as i64 - source.c1 as i64;
                    let left = source.c0 as i64 - c as i64;
                    let (v, h) = (down.max(up), right.max(left));
                    self.fill_target = if v <= 0 && h <= 0 {
                        None
                    } else if v >= h {
                        Some(if down > 0 { Bounds { r1: r, ..source } } else { Bounds { r0: r, ..source } })
                    } else {
                        Some(if right > 0 { Bounds { c1: c, ..source } } else { Bounds { c0: c, ..source } })
                    };
                    ui.scroll_to_rect(cell_rect(c, r), None);
                }
            } else {
                if let Some(target) = self.fill_target.take() {
                    self.run_data(|s| s.fill_range(source, target));
                }
                self.drag = Drag::None;
            }
        }

        // ---- clicks
        let on_button = pointer.is_some_and(|p| filter_button_at(p).is_some() || list_button.is_some_and(|b| b.contains(p)));
        if primary_pressed && resp.hovered() && let (Some(p), Some((i, resize))) = (pointer, pic_hit) {
            if self.state.commit_edit() {
                self.picture_sel = Some(i);
                self.drag = Drag::Picture { index: i, from: p, resize };
                self.picture_preview = None;
            }
        } else if primary_pressed && resp.hovered() && pointer.is_some_and(on_handle) {
            if self.state.commit_edit() {
                self.drag = Drag::Fill { source: Bounds { c0: h_c0, r0: h_r0, c1: h_c1, r1: h_r1 } };
                self.fill_target = None;
            }
        } else if resp.double_clicked()
            && let Some((i, _)) = pic_hit
            && pictures.get(i).is_some_and(Picture::is_chart)
        {
            self.picture_sel = Some(i);
            let ctx = ui.ctx().clone();
            self.run(Cmd::EditChart, &ctx);
        } else if resp.double_clicked() && pic_hit.is_none() {
            if let Some(p) = pointer.filter(|_| !on_button) {
                let (c, r) = snap(cell_at(p));
                self.state.select_cell(c, r);
                self.begin_edit(EditKind::Edit, None);
            }
        } else if primary_pressed
            && resp.hovered()
            && let Some(p) = pointer
        {
            self.picture_sel = None;
            let (c, r) = cell_at(p);
            if let Some(fc) = filter_button_at(p) {
                if self.state.commit_edit() {
                    let below = button_rect(fc, filter.as_ref().map_or(0, |f| f.bounds.r0)).right_bottom();
                    let at = Pos2::new((below.x - 250.0).max(origin.x + viewport.min.x), below.y + 2.0);
                    self.filter_popup = FilterPopup::new(&self.state, fc, at);
                }
            } else if let Some(b) = list_button.filter(|b| b.contains(p)) {
                self.open_list_popup(b.left_bottom());
            } else {
                if shift {
                    self.state.extend_to(c, r);
                } else {
                    let (c, r) = snap((c, r));
                    self.state.select_cell(c, r);
                    if let Some(m) = merge_at(c, r) {
                        self.state.extend_to(m.c1, m.r1);
                    }
                }
                self.drag = Drag::Cells;
            }
        }
        if self.drag == Drag::Cells
            && primary_down
            && let Some(p) = pointer
        {
            let (c, r) = cell_at(p);
            // Dragging over a merged cell takes all of it.
            let (c, r) = match merge_at(c, r) {
                Some(m) => (if c >= self.state.cursor_col { m.c1 } else { m.c0 }, if r >= self.state.cursor_row { m.r1 } else { m.r0 }),
                None => (c, r),
            };
            if (c, r) != self.state.sel_end {
                self.state.extend_to(c, r);
                ui.scroll_to_rect(cell_rect(c, r), None);
            }
        }
        if resp.secondary_clicked()
            && let Some(p) = pointer
        {
            self.picture_menu = false;
            if let Some((i, _)) = pic_hit {
                self.picture_sel = Some(i);
                self.picture_menu = true;
            } else {
                self.picture_sel = None;
                let (c, r) = cell_at(p);
                if !self.state.in_selection(c, r) {
                    let (c, r) = snap((c, r));
                    self.state.select_cell(c, r);
                }
            }
        }
        let ctx = ui.ctx().clone();
        resp.context_menu(|ui| {
            if self.picture_menu && self.picture_sel.is_some() {
                self.picture_context_menu(ui, pal, &ctx);
            } else {
                self.cell_context_menu(ui, pal, &ctx);
            }
        });

        // Wait for a real layout: on the first frames the panels are still
        // settling and the grid can be a sliver, which would scroll it.
        if self.scroll_to_cursor && viewport.height() > rh * 3.0 && viewport.width() > 60.0 {
            let (c, r) = if self.state.sel_end.0 < MAX_COL && self.state.sel_end.1 < MAX_ROW {
                self.state.sel_end
            } else {
                self.state.cursor()
            };
            let d = geo.rows.disp(r);
            if c < geo.cols.n() && d < n_rows {
                // Scrolled cells must clear the frozen panes too.
                let (x0, x1) = if c < geo.fc { (viewport.min.x, viewport.min.x + 1.0) } else { (geo.cols.left(c) - geo.fw, geo.cols.right(c)) };
                let (y0, y1) = if d < geo.fd { (viewport.min.y, viewport.min.y + 1.0) } else { (geo.rows.top(d) - geo.fh, geo.rows.top(d) + geo.rows.height(d)) };
                ui.scroll_to_rect(Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1)).translate(off).expand(2.0), None);
            }
            self.scroll_to_cursor = false;
        }

        // Red circles around invalid data need the list of invalid cells.
        if self.circle_invalid {
            let generation = self.state.workbook.generation();
            let stale = !matches!(&self.invalid_cache, Some((s, g, _)) if *s == self.state.sheet_name && *g == generation);
            if stale {
                self.invalid_cache = Some((self.state.sheet_name.clone(), generation, self.state.invalid_cells()));
            }
        }
        // Decode the pictures on screen, and read what the charts plot.
        let on_screen = |r: Rect| r.intersects(viewport.translate(off));
        let textures: Vec<Option<TextureHandle>> = pictures
            .iter()
            .map(|p| if !p.is_chart() && on_screen(pic_rect(p)) { self.picture_texture(ui.ctx(), p) } else { None })
            .collect();
        let chart_data: Vec<Option<Rc<Vec<SeriesData>>>> = pictures
            .iter()
            .map(|p| p.chart.as_ref().filter(|_| on_screen(pic_rect(p))).map(|spec| self.chart_data(spec)))
            .collect();
        // Charts from other programs: drawn, kept as they are, not editable.
        let corner = |(c, dx, r, dy): (u32, f32, u32, f32)| {
            Pos2::new(geo.cols.left(c.min(geo.cols.n().saturating_sub(1))) + dx * zoom, geo.rows.top(geo.rows.disp(r)) + dy * zoom) + off
        };
        let previews: Vec<(Rect, Rc<Vec<SeriesData>>, ChartSpec)> = layout
            .objects
            .clone()
            .map(|o| {
                o.previews
                    .iter()
                    .filter_map(|p| {
                        let min = corner(p.from);
                        let max = match (p.to, p.size) {
                            (Some(to), _) => corner(to),
                            (None, Some((w, h))) => min + Vec2::new(w, h) * zoom,
                            (None, None) => min + Vec2::new(480.0, 288.0) * zoom,
                        };
                        let r = Rect::from_min_max(min, max);
                        (r.width() > 4.0 && r.height() > 4.0 && on_screen(r)).then(|| (r, self.chart_data(&p.spec), p.spec.clone()))
                    })
                    .collect()
            })
            .unwrap_or_default();

        // ================================================================ painting
        let this: &PotatoApp = self;
        let painter = ui.painter().clone();
        let vis = viewport.translate(off);
        painter.rect_filled(vis, 0.0, pal.cell_bg);

        let tables: Vec<Bounds> =
            this.state.workbook.tables().into_iter().filter(|t| t.sheet == this.state.sheet_name).map(|t| t.bounds).collect();
        // Some(true) for a table's header row, Some(false) for a banded row.
        let table_at = |c: u32, r: u32| -> Option<bool> {
            let b = tables.iter().find(|b| b.contains(c, r))?;
            if r == b.r0 { Some(true) } else { (r - b.r0).is_multiple_of(2).then_some(false) }
        };
        let table_fill = |c: u32, r: u32| match table_at(c, r) {
            Some(true) => Some(pal.table_header),
            Some(false) => Some(pal.table_band),
            None => None,
        };
        let trace = this.state.trace.as_ref().filter(|t| t.sheet == this.state.sheet_name);
        let hover_cell = resp.hover_pos().map(cell_at);
        let editing_inline = this.state.editing && this.edit_kind != EditKind::Bar;
        let (cc, cr) = this.state.cursor();
        let ((s_c0, s_r0), (s_c1, s_r1)) = this.state.selection();
        let s_c1 = s_c1.min(geo.cols.n() - 1);
        let s_r1 = s_r1.min(geo.rows.sheet(n_rows - 1));
        let sel_rect = geo.area(&Bounds { c0: s_c0, r0: s_r0, c1: s_c1, r1: s_r1 }).translate(off);
        let gridlines = this.state.settings.display.show_gridlines;

        // Paint one pane: `cs` columns by `ds` display rows, clipped to `clip`.
        let paint_pane = |cs: RangeInclusive<u32>, ds: RangeInclusive<u32>, clip: Rect| -> (Option<String>, Option<(Rect, Note)>) {
            let p = painter.with_clip_rect(clip.intersect(vis));
            let rows: Vec<u32> = ds.clone().map(|d| geo.rows.sheet(d)).collect();
            let mut hovered_error = None;
            let mut hovered_note = None;
            // Merged cells reaching into this pane.
            let pane = Bounds { c0: *cs.start(), r0: rows[0], c1: *cs.end(), r1: *rows.last().expect("one row at least") };
            let shown_merges: Vec<Bounds> = merges
                .iter()
                .filter(|m| m.c0 <= pane.c1 && m.c1 >= pane.c0 && m.r0 <= pane.r1 && m.r1 >= pane.r0)
                .copied()
                .collect();
            let covered = |c: u32, r: u32| shown_merges.iter().find(|m| m.contains(c, r)).copied();

            // Gridlines first: fills cover them, as in Excel.
            if gridlines {
                let stroke = Stroke::new(1.0, pal.grid_line);
                for c in cs.clone() {
                    let x = origin.x + geo.x1(c) - 0.5;
                    p.line_segment([Pos2::new(x, clip.top()), Pos2::new(x, clip.bottom())], stroke);
                }
                for d in ds.clone() {
                    let y = origin.y + geo.y1_disp(d) - 0.5;
                    p.line_segment([Pos2::new(clip.left(), y), Pos2::new(clip.right(), y)], stroke);
                }
            }

            // Fills: conditional formats, then the cell's own, then tables.
            let mut cells: HashMap<(u32, u32), CellPaint> = HashMap::new();
            let mut fill_of = |c: u32, r: u32| -> CellPaint {
                *cells.entry((c, r)).or_insert_with(|| {
                    let look = this.state.cell_look(c, r);
                    let own = look.as_ref().and_then(|l| l.style.fill).or(this.state.cell_format(c, r).fill).map(rgb);
                    let fill = own.or_else(|| table_fill(c, r));
                    (look.map(|l| l.style), own, fill)
                })
            };
            for &r in &rows {
                for c in cs.clone() {
                    if covered(c, r).is_some() {
                        continue;
                    }
                    let (_, _, fill) = fill_of(c, r);
                    let rect = cell_rect(c, r);
                    if let Some(f) = fill {
                        p.rect_filled(rect, 0.0, f);
                    }
                    if let Some(look) = this.state.cell_look(c, r)
                        && let Some((frac, [red, g, b])) = look.bar
                    {
                        let bar = Rect::from_min_size(rect.min + Vec2::new(2.0, 3.0), Vec2::new((rect.width() - 4.0) * frac, rect.height() - 6.0));
                        let color = Color32::from_rgb(red, g, b);
                        p.rect_filled(bar, 1.0, color.gamma_multiply(0.55));
                        p.rect_stroke(bar, 1.0, Stroke::new(1.0, color), StrokeKind::Inside);
                    }
                    let tint = match this.state.diff_at(c, r) {
                        Some(Change::Added) => Some(Color32::from_rgba_unmultiplied(60, 170, 80, 90)),
                        Some(Change::Edited) => Some(Color32::from_rgba_unmultiplied(230, 180, 40, 110)),
                        Some(Change::Removed) => Some(Color32::from_rgba_unmultiplied(210, 60, 60, 90)),
                        Some(Change::Recalculated) => Some(Color32::from_rgba_unmultiplied(90, 120, 220, 70)),
                        None => None,
                    };
                    if let Some(t) = tint {
                        p.rect_filled(rect, 0.0, t);
                    }
                }
            }
            // Merged cells: one fill over the inner gridlines.
            for m in &shown_merges {
                let area = geo.area(m).translate(off);
                let (_, _, fill) = fill_of(m.c0, m.r0);
                p.rect_filled(Rect::from_min_max(area.min, area.max - Vec2::splat(1.0)), 0.0, fill.unwrap_or(pal.cell_bg));
            }
            if let Some(t) = trace {
                for (sheet, b, _) in &t.trace.precedents {
                    if *sheet == this.state.sheet_name {
                        let area = geo.area(b).translate(off);
                        p.rect_filled(area, 0.0, Color32::from_rgba_unmultiplied(70, 110, 220, 40));
                        p.rect_stroke(area, 0.0, Stroke::new(1.5, Color32::from_rgb(70, 110, 220)), StrokeKind::Inside);
                    }
                }
            }
            if this.state.has_range() {
                p.rect_filled(sel_rect, 0.0, pal.selection_fill);
                let active = span_rect(cc, cr);
                let (_, _, fill) = fill_of(cc, cr);
                p.rect_filled(Rect::from_min_max(active.min, active.max - Vec2::splat(1.0)), 0.0, fill.unwrap_or(pal.cell_bg));
            }

            // Borders.
            for &r in &rows {
                for c in cs.clone() {
                    let f = this.state.cell_format(c, r);
                    if f.borders.is_none() {
                        continue;
                    }
                    // Inside a merged cell only its outline is drawn.
                    let skip = match covered(c, r) {
                        Some(m) => [c != m.c0, c != m.c1, r != m.r0, r != m.r1],
                        None => [false; 4],
                    };
                    paint_borders(&p, cell_rect(c, r), &f.borders, pal.cell_text, skip);
                }
            }

            // Text.
            for &r in &rows {
                let views: Vec<CellView> = cs.clone().map(|c| if covered(c, r).is_some() { CellView { text: String::new(), kind: CellKind::Empty, error: None } } else { this.view_at(c, r) }).collect();
                for (i, view) in views.iter().enumerate() {
                    let c = cs.start() + i as u32;
                    if view.text.is_empty() || (editing_inline && (c, r) == (cc, cr)) {
                        continue;
                    }
                    if hover_cell == Some((c, r)) {
                        hovered_error = view.error.clone();
                    }
                    let rect = cell_rect(c, r);
                    let (style, own, _) = fill_of(c, r);
                    let f = this.state.cell_format(c, r);
                    let plan = this.text_plan(&p, pal, view, f, &style.unwrap_or_default(), table_at(c, r) == Some(true), own, rect.width());
                    let rect = match &filter {
                        // Leave room for the filter button.
                        Some(fl) if fl.bounds.r0 == r && (fl.bounds.c0..=fl.bounds.c1).contains(&c) => {
                            Rect::from_min_max(rect.min, Pos2::new(button_rect(c, r).min.x - 1.0, rect.max.y))
                        }
                        _ => rect,
                    };
                    // Long text runs over empty neighbours, like other spreadsheets.
                    let mut clip = rect;
                    let need = plan.galley.size().x + PAD * zoom * 2.0 + plan.indent;
                    if plan.spills && need > rect.width() {
                        let mut j = i + 1;
                        while j < views.len() && views[j].text.is_empty() && clip.width() < need {
                            let kc = cs.start() + j as u32;
                            if covered(kc, r).is_some() {
                                break;
                            }
                            // Hide the gridline the text runs over.
                            let x = clip.max.x;
                            let under = fill_of(kc - 1, r).2.unwrap_or(pal.cell_bg);
                            let line = Rect::from_min_max(Pos2::new(x - 1.0, rect.min.y), Pos2::new(x, rect.max.y - 1.0));
                            let selected = this.state.in_selection(kc, r) && this.state.in_selection(kc - 1, r) && (kc - 1, r) != (cc, cr);
                            p.rect_filled(line, 0.0, under);
                            if selected {
                                p.rect_filled(line, 0.0, pal.selection_fill);
                            }
                            clip.max.x = cell_rect(kc, r).max.x;
                            j += 1;
                        }
                    }
                    plan.paint(&p, rect, clip, zoom);
                }
            }
            for m in &shown_merges {
                let view = this.view_at(m.c0, m.r0);
                if view.text.is_empty() || (editing_inline && (m.c0, m.r0) == (cc, cr)) {
                    continue;
                }
                let area = geo.area(m).translate(off);
                if hover_cell.is_some_and(|(c, r)| m.contains(c, r)) {
                    hovered_error = view.error.clone();
                }
                let (style, own, _) = fill_of(m.c0, m.r0);
                let f = this.state.cell_format(m.c0, m.r0);
                let plan = this.text_plan(&p, pal, &view, f, &style.unwrap_or_default(), false, own, area.width());
                plan.paint(&p, area, area, zoom);
            }

            // Notes: a red triangle in the top-right corner; hovering shows the note.
            for &r in &rows {
                for c in cs.clone() {
                    if !this.state.has_note(c, r) {
                        continue;
                    }
                    let rect = span_rect(c, r);
                    let k = (rect.height() * 0.3).clamp(5.0, 8.0);
                    p.add(egui::Shape::convex_polygon(
                        vec![
                            Pos2::new(rect.max.x - k - 1.0, rect.min.y + 1.0),
                            Pos2::new(rect.max.x - 1.0, rect.min.y + 1.0),
                            Pos2::new(rect.max.x - 1.0, rect.min.y + k + 1.0),
                        ],
                        Color32::from_rgb(214, 40, 40),
                        Stroke::NONE,
                    ));
                    if hover_cell == Some((c, r)) {
                        hovered_note = this.state.note(c, r).map(|n| (rect, n));
                    }
                }
            }
            (hovered_error, hovered_note)
        };

        // The scrolled pane, then the frozen ones over it.
        let (sc, sd) = geo.scrolled(viewport);
        let split = vis.min + Vec2::new(geo.fw, geo.fh);
        let mut panes = vec![(sc.clone(), sd.clone(), Rect::from_min_max(split, vis.max))];
        if geo.fd > 0 {
            panes.push((sc.clone(), 0..=geo.fd - 1, Rect::from_min_max(Pos2::new(split.x, vis.min.y), Pos2::new(vis.max.x, split.y))));
        }
        if geo.fc > 0 {
            panes.push((0..=geo.fc - 1, sd, Rect::from_min_max(Pos2::new(vis.min.x, split.y), Pos2::new(split.x, vis.max.y))));
        }
        if geo.fc > 0 && geo.fd > 0 {
            panes.push((0..=geo.fc - 1, 0..=geo.fd - 1, Rect::from_min_max(vis.min, split)));
        }
        let mut hovered_error = None;
        let mut hovered_note = None;
        for (cs, ds, clip) in panes {
            let (e, n) = paint_pane(cs, ds, clip);
            hovered_error = hovered_error.or(e);
            hovered_note = hovered_note.or(n);
        }
        // The lines where the panes are frozen.
        let freeze_line = Stroke::new(1.0, pal.header_text);
        if geo.fc > 0 {
            painter.line_segment([Pos2::new(split.x - 0.5, vis.top()), Pos2::new(split.x - 0.5, vis.bottom())], freeze_line);
        }
        if geo.fd > 0 {
            painter.line_segment([Pos2::new(vis.left(), split.y - 0.5), Pos2::new(vis.right(), split.y - 0.5)], freeze_line);
        }

        // Pictures and charts float over the cells (and under the frozen panes).
        let pics_clip = painter.with_clip_rect(Rect::from_min_max(split, vis.max));
        for (r, data, spec) in &previews {
            charts::paint_chart(&pics_clip, *r, spec, data, pal, zoom);
        }
        for (i, (pic, tex)) in pictures.iter().zip(&textures).enumerate() {
            let r = pic_rect(pic);
            if !r.intersects(vis) {
                continue;
            }
            match (tex, &pic.chart, &chart_data[i]) {
                (_, Some(spec), Some(data)) => charts::paint_chart(&pics_clip, r, spec, data, pal, zoom),
                (Some(t), _, _) => {
                    pics_clip.image(t.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                }
                _ => {
                    pics_clip.rect_filled(r, 0.0, pal.header_bg);
                    pics_clip.rect_stroke(r, 0.0, Stroke::new(1.0, pal.border), StrokeKind::Inside);
                    pics_clip.text(r.center(), Align2::CENTER_CENTER, &pic.name, FontId::proportional(12.0), pal.header_text);
                }
            }
            if this.picture_sel == Some(i) {
                pics_clip.rect_stroke(r, 0.0, Stroke::new(1.5, pal.accent), StrokeKind::Outside);
                for corner in [r.left_top(), r.right_top(), r.left_bottom()] {
                    pics_clip.circle_filled(corner, 3.5, pal.cell_bg);
                    pics_clip.circle_stroke(corner, 3.5, Stroke::new(1.0, pal.accent));
                }
                let h = handle_of(r);
                pics_clip.rect_filled(h, 1.0, pal.accent);
                pics_clip.rect_stroke(h, 1.0, Stroke::new(1.0, pal.cell_bg), StrokeKind::Inside);
            }
        }

        // Filter buttons.
        if let Some(f) = &filter
            && !geo.rows.hidden.contains(&f.bounds.r0)
        {
            let hover = resp.hover_pos();
            for c in f.bounds.c0..=f.bounds.c1.min(geo.cols.n() - 1) {
                let b = button_rect(c, f.bounds.r0);
                if !b.intersects(vis) {
                    continue;
                }
                let active = f.criteria.contains_key(&c);
                let hot = hover.is_some_and(|p| b.contains(p));
                painter.rect_filled(b, 3.0, if active { pal.accent } else if hot { pal.button_hover } else { pal.button_bg });
                painter.rect_stroke(b, 3.0, Stroke::new(1.0, pal.border), StrokeKind::Inside);
                let ink = if active { pal.on_accent } else { pal.header_text };
                let m = b.center();
                let w = b.width() * 0.22;
                painter.add(egui::Shape::convex_polygon(
                    vec![Pos2::new(m.x - w, m.y - w * 0.5), Pos2::new(m.x + w, m.y - w * 0.5), Pos2::new(m.x, m.y + w * 0.7)],
                    ink,
                    Stroke::NONE,
                ));
                if hot {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
            }
        }

        // Trace arrows: from what a formula reads, to what reads it.
        if let Some(t) = trace {
            let target = |c: u32, r: u32| cell_rect(c, r).center();
            let blue = Color32::from_rgb(50, 90, 210);
            let draw = |from: Pos2, to: Pos2, color: Color32, off_sheet: bool| {
                if off_sheet {
                    // A small sheet icon stands for cells on another sheet.
                    let icon = Rect::from_center_size(from, Vec2::new(14.0, 11.0));
                    painter.rect_filled(icon, 1.0, pal.cell_bg);
                    painter.rect_stroke(icon, 1.0, Stroke::new(1.2, color), StrokeKind::Inside);
                    painter.line_segment([icon.left_center() + Vec2::new(3.0, -2.0), icon.right_center() + Vec2::new(-3.0, -2.0)], Stroke::new(1.0, color));
                    painter.line_segment([icon.left_center() + Vec2::new(3.0, 2.0), icon.right_center() + Vec2::new(-3.0, 2.0)], Stroke::new(1.0, color));
                    painter.line_segment([from, to], Stroke::new(1.4, color));
                } else {
                    painter.circle_filled(from, 2.8, color);
                    painter.line_segment([from, to], Stroke::new(1.4, color));
                }
                painter.arrow(to - (to - from).normalized() * 9.0, (to - from).normalized() * 9.0, Stroke::new(1.6, color));
            };
            let visible = |r: u32| !geo.rows.hidden.contains(&r);
            let here = &this.state.sheet_name;
            for a in &t.trace.arrows {
                let ((fs, b), (ts, rc, rr)) = (&a.from, &a.to);
                match (fs == here, ts == here) {
                    (true, true) => {
                        if !visible(b.r0) || !visible(*rr) {
                            continue;
                        }
                        let area = geo.area(b).translate(off);
                        let from = if b.area() == 1 { area.center() } else { area.left_top() + Vec2::splat(4.0) };
                        draw(from, target(*rc, *rr), blue, false);
                    }
                    // Read from another sheet: the icon sits above-left of the reader.
                    (false, true) if visible(*rr) => {
                        let to = target(*rc, *rr);
                        draw(to + Vec2::new(-40.0, -26.0), to, Color32::from_gray(90), true);
                    }
                    // Read by a formula on another sheet.
                    (true, false) if visible(b.r0) => {
                        let from = target(b.c0, b.r0);
                        draw(from, from + Vec2::new(44.0, 28.0), Color32::from_gray(90), true);
                    }
                    _ => {}
                }
            }
        }

        // Red circles around data that breaks its validation rule.
        if this.circle_invalid
            && let Some((_, _, cells)) = &this.invalid_cache
        {
            for &(c, r) in cells {
                let rect = cell_rect(c, r);
                if rect.intersects(vis) && !geo.rows.hidden.contains(&r) {
                    painter.add(egui::Shape::ellipse_stroke(
                        rect.center(),
                        rect.size() / 2.0 + Vec2::new(1.0, 2.0),
                        Stroke::new(1.6, Color32::from_rgb(220, 30, 30)),
                    ));
                }
            }
        }

        // Selection outline, active cell and fill handle, as in Excel.
        let active = span_rect(cc, cr);
        if this.picture_sel.is_none() {
            if this.state.has_range() {
                painter.rect_stroke(sel_rect.expand(0.5), 0.0, Stroke::new(2.0, pal.accent), StrokeKind::Middle);
                painter.rect_stroke(active.shrink(1.5), 0.0, Stroke::new(1.0, pal.accent.gamma_multiply(0.5)), StrokeKind::Inside);
            } else {
                painter.rect_stroke(active.expand(0.5), 0.0, Stroke::new(2.0, pal.accent), StrokeKind::Middle);
            }
        }
        if let Some(h) = handle {
            painter.rect_filled(h.expand(1.0), 0.0, pal.cell_bg);
            painter.rect_filled(h, 0.0, pal.accent);
        }
        if let (Drag::Fill { .. }, Some(t)) = (this.drag, this.fill_target) {
            let area = geo.area(&t).translate(off).shrink(1.0);
            let pts = [area.left_top(), area.right_top(), area.right_bottom(), area.left_bottom(), area.left_top()];
            painter.extend(egui::Shape::dashed_line(&pts, Stroke::new(1.5, pal.header_text), 5.0, 3.0));
        }
        let modal = this.modal_open();
        if let Some(b) = list_button {
            painter.rect_filled(b, 2.0, pal.button_bg);
            painter.rect_stroke(b, 2.0, Stroke::new(1.0, pal.border), StrokeKind::Inside);
            painter.text(b.center(), Align2::CENTER_CENTER, "▾", FontId::proportional(12.0), pal.header_text);
        }
        let input_message = if modal { None } else { this.state.input_message(cc, cr) };
        let font = this.cell_font(this.state.cell_format(cc, cr));

        // ---- overlays that need `self` again
        if let Some(b) = list_button
            && ui.input(|i| i.modifiers.alt && i.key_pressed(Key::ArrowDown))
            && !modal
        {
            self.open_list_popup(b.left_bottom());
        }
        // The rule's input message, beside the active cell.
        if let Some((title, message)) = input_message {
            egui::Area::new(Id::unique("input_message"))
                .order(egui::Order::Tooltip)
                .fixed_pos(active.right_bottom() + Vec2::new(4.0, 4.0))
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_max_width(260.0);
                        if !title.is_empty() {
                            ui.label(RichText::new(title).strong());
                        }
                        ui.label(message);
                    });
                });
        }

        // Inline editor over the active cell, widening to fit what is typed.
        if editing_inline {
            let text_w = painter.layout_no_wrap(self.state.edit_buffer.clone(), font.clone(), pal.cell_text).size().x;
            let mut edit_rect = active;
            edit_rect.max.x = (active.min.x + text_w + 24.0).max(active.max.x).min(vis.max.x.max(active.max.x));
            edit_rect.max.y = edit_rect.max.y.max(edit_rect.min.y + font.size + 8.0);
            painter.rect_filled(edit_rect, 0.0, pal.cell_bg);
            painter.rect_stroke(edit_rect, 0.0, Stroke::new(2.0, pal.accent), StrokeKind::Inside);
            let mut child = ui.new_child(UiBuilder::new().max_rect(edit_rect.shrink2(Vec2::new(5.0, 2.0))));
            let mut layouter = bidi_layouter(font.clone());
            let rtl = bidi::has_rtl(&self.state.edit_buffer);
            let mut edit = egui::TextEdit::singleline(&mut self.state.edit_buffer)
                .id(inline_id())
                .frame(egui::Frame::NONE)
                .font(font.clone())
                .desired_width(edit_rect.width() - 10.0);
            if rtl {
                edit = edit.layouter(&mut layouter);
            }
            let mut out = edit.show(&mut child);
            if self.focus_inline {
                out.response.request_focus();
                self.focus_inline = false;
            }
            if self.caret_to_end {
                let n = self.state.edit_buffer.chars().count();
                out.state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(n))));
                out.state.store(ui.ctx(), out.response.id);
                self.caret_to_end = false;
            }
        }

        if let Some((rect, note)) = hovered_note.filter(|_| !modal) {
            egui::Area::new(Id::unique("note_hover"))
                .order(egui::Order::Tooltip)
                .fixed_pos(rect.right_top() + Vec2::new(6.0, 0.0))
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).fill(Color32::from_rgb(255, 250, 205)).show(ui, |ui| {
                        ui.set_max_width(260.0);
                        if !note.author.is_empty() {
                            ui.label(RichText::new(format!("{}:", note.author)).strong().color(Color32::from_rgb(40, 40, 40)));
                        }
                        ui.label(RichText::new(&note.text).color(Color32::from_rgb(40, 40, 40)));
                    });
                });
        } else if let Some(err) = hovered_error {
            resp.on_hover_ui_at_pointer(|ui| {
                ui.label(RichText::new(err).color(pal.error_text));
            });
        }
    }

    fn picture_context_menu(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        if self.selected_chart().is_some() {
            self.item(ui, pal, Cmd::EditChart, ctx);
            ui.separator();
        }
        self.item(ui, pal, Cmd::BringToFront, ctx);
        self.item(ui, pal, Cmd::SendToBack, ctx);
        ui.separator();
        self.item(ui, pal, Cmd::ResetPictureSize, ctx);
        self.item(ui, pal, Cmd::DeletePicture, ctx);
    }

    fn cell_context_menu(&mut self, ui: &mut egui::Ui, pal: &Palette, ctx: &egui::Context) {
        for cmd in [Cmd::Cut, Cmd::Copy, Cmd::Paste] {
            self.item(ui, pal, cmd, ctx);
        }
        ui.separator();
        self.item_as(ui, pal, Cmd::InsertRows, "Insert Rows Above", ctx);
        self.item_as(ui, pal, Cmd::InsertCols, "Insert Columns Left", ctx);
        self.item(ui, pal, Cmd::DeleteRows, ctx);
        self.item(ui, pal, Cmd::DeleteCols, ctx);
        self.item(ui, pal, Cmd::ClearContents, ctx);
        ui.menu_button("      Fill", |ui| {
            self.item_as(ui, pal, Cmd::FillDown, "Down", ctx);
            self.item_as(ui, pal, Cmd::FillRight, "Right", ctx);
        });
        ui.separator();
        ui.menu_button("      Filter", |ui| {
            if ribbon::menu_row(ui, pal, Icon::Filter, "Filter by Selected Cell's Value", "", true, None).clicked() {
                ui.close();
                self.run_data(|s| {
                    let (c, r) = s.cursor();
                    let text = s.cell_display(c, r);
                    if s.filter().is_none() {
                        s.toggle_filter()?;
                    }
                    s.set_filter(c, Some(potatosheet::model::rules::Criterion::Values { shown: [text.clone()].into(), blanks: text.is_empty() }))
                });
            }
            self.item(ui, pal, Cmd::ClearFilter, ctx);
            self.item(ui, pal, Cmd::Reapply, ctx);
        });
        ui.menu_button("      Sort", |ui| {
            self.item_as(ui, pal, Cmd::SortAsc, "Sort Smallest to Largest", ctx);
            self.item_as(ui, pal, Cmd::SortDesc, "Sort Largest to Smallest", ctx);
            self.item_as(ui, pal, Cmd::CustomSort, "Custom Sort…", ctx);
        });
        ui.separator();
        let (nc, nr) = self.state.cursor();
        let has_note = self.state.has_note(nc, nr);
        self.item_as(ui, pal, Cmd::NewNote, if has_note { "Edit Note…" } else { "New Note…" }, ctx);
        if has_note {
            self.item(ui, pal, Cmd::DeleteNote, ctx);
        }
        ui.separator();
        self.item_as(ui, pal, Cmd::FormatCells, "Format Cells…", ctx);
        self.item(ui, pal, Cmd::MergeCenter, ctx);
        self.item_as(ui, pal, Cmd::CreateTable, "Format as Table…", ctx);
        self.item_as(ui, pal, Cmd::ManageRules, "Conditional Formatting…", ctx);
        self.item_as(ui, pal, Cmd::DataValidation, "Data Validation…", ctx);
        self.item_as(ui, pal, Cmd::DefineName, "Define Name…", ctx);
        ui.menu_button("      Formula Auditing", |ui| {
            self.item(ui, pal, Cmd::TracePrecedents, ctx);
            self.item(ui, pal, Cmd::TraceDependents, ctx);
            self.item(ui, pal, Cmd::RemoveArrows, ctx);
            self.item(ui, pal, Cmd::EvaluateFormula, ctx);
            self.item_as(ui, pal, Cmd::ErrorOrigin, "Where Does This Error Start?", ctx);
        });
        ui.separator();
        self.item_as(ui, pal, Cmd::AutoSum, "Sum", ctx);
        self.item(ui, pal, Cmd::Average, ctx);
        self.item_as(ui, pal, Cmd::InsertFunction, "Insert Function…", ctx);
    }

    // ============================================================== headings

    fn grid_headers(&mut self, ui: &mut egui::Ui, full: Rect, body: Rect, geo: &Geo, pal: &Palette) {
        let zoom = self.zoom;
        let col_strip = Rect::from_min_max(Pos2::new(body.min.x, full.min.y), Pos2::new(full.max.x, body.min.y));
        let row_strip = Rect::from_min_max(Pos2::new(full.min.x, body.min.y), Pos2::new(body.min.x, full.max.y));
        let corner = Rect::from_min_max(full.min, body.min);
        let sx0 = |c: u32| body.min.x + geo.x0(c) - geo.scroll.x;
        let sx1 = |c: u32| body.min.x + geo.x1(c) - geo.scroll.x;
        let sy0 = |d: u32| body.min.y + geo.y0_disp(d) - geo.scroll.y;
        let sy1 = |d: u32| body.min.y + geo.y1_disp(d) - geo.scroll.y;

        let ((s_c0, s_r0), (s_c1, s_r1)) = self.state.selection();
        let whole_cols = s_r0 == 0 && s_r1 == MAX_ROW;
        let whole_rows = s_c0 == 0 && s_c1 == MAX_COL;
        let header_font = FontId::proportional((12.0 * zoom).clamp(8.0, 26.0));
        let border = Stroke::new(1.0, pal.grid_line);
        let view = Rect::from_min_size(geo.scroll.to_pos2(), body.size());
        let (sc, sd) = geo.scrolled(view);

        // ---- column headings: scrolled ones, then the frozen ones over them
        let painter = ui.painter_at(col_strip);
        painter.rect_filled(col_strip, 0.0, pal.header_bg);
        let split_x = body.min.x + geo.fw;
        let col_panes = [(sc.clone(), Rect::from_min_max(Pos2::new(split_x, col_strip.min.y), col_strip.max)), (0..=geo.fc.saturating_sub(1), col_strip)];
        for (k, (cs, clip)) in col_panes.into_iter().enumerate() {
            if k == 1 && geo.fc == 0 {
                break;
            }
            let p = painter.with_clip_rect(clip.intersect(col_strip));
            for c in cs {
                let r = Rect::from_min_max(Pos2::new(sx0(c), col_strip.min.y), Pos2::new(sx1(c), col_strip.max.y));
                if r.width() <= 0.5 {
                    continue;
                }
                let active = (s_c0..=s_c1).contains(&c);
                if active {
                    p.rect_filled(r, 0.0, if whole_cols { pal.accent.gamma_multiply(0.45) } else { pal.header_active_bg });
                    p.rect_filled(Rect::from_min_max(Pos2::new(r.min.x, r.max.y - 2.0), r.max), 0.0, pal.accent);
                }
                p.line_segment([r.right_top(), r.right_bottom()], border);
                p.text(r.center(), Align2::CENTER_CENTER, col_label(c), header_font.clone(), if active { pal.header_active_text } else { pal.header_text });
            }
        }
        painter.line_segment([col_strip.left_bottom(), col_strip.right_bottom()], border);

        // ---- row headings
        let painter = ui.painter_at(row_strip);
        painter.rect_filled(row_strip, 0.0, pal.header_bg);
        let split_y = body.min.y + geo.fh;
        let row_panes = [(sd.clone(), Rect::from_min_max(Pos2::new(row_strip.min.x, split_y), row_strip.max)), (0..=geo.fd.saturating_sub(1), row_strip)];
        for (k, (ds, clip)) in row_panes.into_iter().enumerate() {
            if k == 1 && geo.fd == 0 {
                break;
            }
            let p = painter.with_clip_rect(clip.intersect(row_strip));
            for d in ds {
                let row = geo.rows.sheet(d);
                let r = Rect::from_min_max(Pos2::new(row_strip.min.x, sy0(d)), Pos2::new(row_strip.max.x, sy1(d)));
                let active = (s_r0..=s_r1).contains(&row);
                if active {
                    p.rect_filled(r, 0.0, if whole_rows { pal.accent.gamma_multiply(0.45) } else { pal.header_active_bg });
                    p.rect_filled(Rect::from_min_max(Pos2::new(r.max.x - 2.0, r.min.y), r.max), 0.0, pal.accent);
                }
                p.line_segment([r.left_bottom(), r.right_bottom()], border);
                p.text(r.center(), Align2::CENTER_CENTER, (row + 1).to_string(), header_font.clone(), if active { pal.header_active_text } else { pal.header_text });
                if geo.rows.gap_above(row) {
                    // Hidden rows sit here.
                    p.line_segment([r.left_top(), r.right_top()], Stroke::new(2.0, pal.accent));
                }
            }
        }
        painter.line_segment([row_strip.right_top(), row_strip.right_bottom()], border);

        // ---- corner (select all)
        let painter = ui.painter_at(corner);
        painter.rect_filled(corner, 0.0, pal.header_bg);
        let tri = vec![
            Pos2::new(corner.max.x - 5.0, corner.min.y + 8.0),
            Pos2::new(corner.max.x - 5.0, corner.max.y - 5.0),
            Pos2::new(corner.max.x - (corner.height() - 8.0).max(6.0), corner.max.y - 5.0),
        ];
        painter.add(egui::Shape::convex_polygon(tri, pal.grid_line.gamma_multiply(2.0), Stroke::NONE));
        painter.line_segment([corner.right_top(), corner.right_bottom()], border);
        painter.line_segment([corner.left_bottom(), corner.right_bottom()], border);

        // ---- interaction
        let (shift, pressed, down, pointer) =
            ui.input(|i| (i.modifiers.shift, i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.interact_pos()));
        let corner_resp = ui.interact(corner, Id::unique("grid_corner"), Sense::click());
        if corner_resp.on_hover_text("Select all (Ctrl+A)").clicked() {
            self.picture_sel = None;
            self.state.select_all();
        }

        let col_under = |x: f32| geo.col_at(x - body.min.x + geo.scroll.x);
        let disp_under = |y: f32| geo.disp_at(y - body.min.y + geo.scroll.y);
        // Is the pointer on a column's right border, or a row's bottom one?
        let col_border = |x: f32| -> Option<u32> {
            let c = col_under(x);
            if (x - sx1(c)).abs() <= RESIZE_GRAB {
                Some(c)
            } else if c > 0 && (x - sx0(c)).abs() <= RESIZE_GRAB {
                // The column to the left, skipping hidden ones.
                (0..c).rev().find(|&k| geo.cols.right(k) - geo.cols.left(k) > 0.5).or(Some(c - 1))
            } else {
                None
            }
        };
        let row_border = |y: f32| -> Option<u32> {
            let d = disp_under(y);
            if (y - sy1(d)).abs() <= RESIZE_GRAB.min(geo.rows.height(d) / 3.0) {
                Some(geo.rows.sheet(d))
            } else if d > 0 && (y - sy0(d)).abs() <= RESIZE_GRAB.min(geo.rows.height(d) / 3.0) {
                Some(geo.rows.sheet(d - 1))
            } else {
                None
            }
        };

        let col_resp = ui.interact(col_strip, Id::unique("grid_col_header"), Sense::click_and_drag());
        if let Some(p) = col_resp.hover_pos()
            && (col_border(p.x).is_some() || matches!(self.drag, Drag::ColSize { .. }))
        {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeColumn);
        }
        if col_resp.double_clicked() {
            if let Some(c) = pointer.and_then(|p| col_border(p.x)) {
                let painter = ui.painter().clone();
                self.autofit(c, &painter);
            }
        } else if pressed
            && col_resp.hovered()
            && let Some(p) = pointer
        {
            self.picture_sel = None;
            if let Some(c) = col_border(p.x) {
                self.drag = Drag::ColSize { col: c, start: self.col_width_at_100(c), from: p.x };
            } else {
                let c = col_under(p.x);
                if shift {
                    self.state.extend_to(c, MAX_ROW);
                } else {
                    self.state.select_column(c);
                }
                self.drag = Drag::Columns;
            }
        }
        if col_resp.secondary_clicked()
            && let Some(p) = pointer
        {
            let c = col_under(p.x);
            let ((c0, r0), (c1, r1)) = self.state.selection();
            if !(r0 == 0 && r1 == MAX_ROW && (c0..=c1).contains(&c)) {
                self.state.select_column(c);
            }
        }
        let ctx = ui.ctx().clone();
        col_resp.context_menu(|ui| {
            for cmd in [Cmd::Cut, Cmd::Copy, Cmd::Paste] {
                self.item(ui, pal, cmd, &ctx);
            }
            ui.separator();
            self.item_as(ui, pal, Cmd::InsertCols, "Insert", &ctx);
            self.item_as(ui, pal, Cmd::DeleteCols, "Delete", &ctx);
            self.item(ui, pal, Cmd::ClearContents, &ctx);
            ui.separator();
            self.item_as(ui, pal, Cmd::FormatCells, "Format Cells…", &ctx);
            self.item_as(ui, pal, Cmd::ColumnWidth, "Column Width…", &ctx);
            self.item(ui, pal, Cmd::FitColumn, &ctx);
            self.item_as(ui, pal, Cmd::HideCols, "Hide", &ctx);
            self.item_as(ui, pal, Cmd::UnhideCols, "Unhide", &ctx);
        });
        if let Some(p) = pointer.filter(|_| down) {
            match self.drag {
                Drag::ColSize { col, start, from } => {
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeColumn);
                    self.size_preview = Some(Resize::Col(col, (start + (p.x - from) / zoom).max(2.0)));
                }
                Drag::RowSize { row, start, from } => {
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeRow);
                    self.size_preview = Some(Resize::Row(row, (start + (p.y - from) / zoom).max(2.0)));
                }
                Drag::Columns => self.state.extend_to(col_under(p.x), MAX_ROW),
                Drag::Rows => self.state.extend_to(MAX_COL, geo.rows.sheet(disp_under(p.y))),
                _ => {}
            }
        }

        let row_resp = ui.interact(row_strip, Id::unique("grid_row_header"), Sense::click_and_drag());
        if let Some(p) = row_resp.hover_pos()
            && (row_border(p.y).is_some() || matches!(self.drag, Drag::RowSize { .. }))
        {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeRow);
        }
        if row_resp.double_clicked() {
            if let Some(r) = pointer.and_then(|p| row_border(p.y)) {
                let rows = self.rows_for(r);
                let painter = ui.painter().clone();
                self.autofit_rows(rows, &painter);
            }
        } else if pressed
            && row_resp.hovered()
            && let Some(p) = pointer
        {
            self.picture_sel = None;
            if let Some(r) = row_border(p.y) {
                self.drag = Drag::RowSize { row: r, start: self.row_height_at_100(r), from: p.y };
            } else {
                let row = geo.rows.sheet(disp_under(p.y));
                if shift {
                    self.state.extend_to(MAX_COL, row);
                } else {
                    self.state.select_row(row);
                }
                self.drag = Drag::Rows;
            }
        }
        if row_resp.secondary_clicked()
            && let Some(p) = pointer
        {
            let row = geo.rows.sheet(disp_under(p.y));
            let ((c0, r0), (c1, r1)) = self.state.selection();
            if !(c0 == 0 && c1 == MAX_COL && (r0..=r1).contains(&row)) {
                self.state.select_row(row);
            }
        }
        row_resp.context_menu(|ui| {
            for cmd in [Cmd::Cut, Cmd::Copy, Cmd::Paste] {
                self.item(ui, pal, cmd, &ctx);
            }
            ui.separator();
            self.item_as(ui, pal, Cmd::InsertRows, "Insert", &ctx);
            self.item_as(ui, pal, Cmd::DeleteRows, "Delete", &ctx);
            self.item(ui, pal, Cmd::ClearContents, &ctx);
            ui.separator();
            self.item_as(ui, pal, Cmd::FormatCells, "Format Cells…", &ctx);
            self.item_as(ui, pal, Cmd::RowHeight, "Row Height…", &ctx);
            self.item(ui, pal, Cmd::AutoFitRow, &ctx);
            self.item_as(ui, pal, Cmd::HideRows, "Hide", &ctx);
            self.item_as(ui, pal, Cmd::UnhideRows, "Unhide", &ctx);
        });
    }
}

fn is_mono(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("mono") || n.contains("courier") || n.contains("consol")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_with_their_own_heights() {
        let rows = RowMap::new(vec![3], 20.0, &[(1, 40.0), (3, 50.0), (5, 10.0)]);
        // Rows 0..: 20, 40, 20, (hidden), 20, 10, 20...
        assert_eq!(rows.top(0), 0.0);
        assert_eq!(rows.top(1), 20.0);
        assert_eq!(rows.top(2), 60.0);
        assert_eq!(rows.disp(4), 3);
        assert_eq!(rows.top(3), 80.0);
        assert_eq!(rows.height(4), 10.0, "sheet row 5 is display row 4");
        assert_eq!(rows.top(5), 110.0);
        for (y, d) in [(0.0, 0), (19.9, 0), (20.0, 1), (59.0, 1), (60.0, 2), (85.0, 3), (100.0, 4), (109.0, 4), (110.0, 5), (131.0, 6)] {
            assert_eq!(rows.at(y), d, "y = {}", y);
        }
    }

    #[test]
    fn columns_and_frozen_panes() {
        let cols = ColLayout { starts: vec![0.0, 64.0, 64.0, 164.0, 228.0] };
        assert_eq!(cols.col_at(64.0), 2, "a hidden column is skipped");
        let rows = RowMap::new(Vec::new(), 20.0, &[]);
        let view = Rect::from_min_size(Pos2::new(300.0, 400.0), Vec2::new(500.0, 300.0));
        let geo = Geo::new(cols, rows, 100, Some((1, 2)), view);
        assert_eq!((geo.fc, geo.fd, geo.fw, geo.fh), (1, 2, 64.0, 40.0));
        assert_eq!(geo.x0(0), 300.0, "frozen columns stay in view");
        assert_eq!(geo.x0(3), 164.0);
        assert_eq!(geo.col_at(310.0), 0);
        assert_eq!(geo.col_at(380.0), 3, "past the last column: the last one");
        assert_eq!(geo.disp_at(405.0), 0);
        assert_eq!(geo.disp_at(450.0), 22);
    }

    #[test]
    fn text_colour_on_fills() {
        assert_eq!(ink_on(Color32::from_rgb(255, 255, 0)), Color32::from_rgb(25, 25, 25));
        assert_eq!(ink_on(Color32::from_rgb(0, 32, 96)), Color32::from_rgb(245, 245, 245));
    }
}
