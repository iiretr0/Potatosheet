//! Drawing charts on the grid, and the Insert Chart / Edit Chart window.
//!
//! Charts are drawn with plain shapes and text from the numbers in the
//! cells; nothing is rendered ahead of time, so they cost nothing while
//! off screen and follow every change to the data.

use std::f32::consts::{FRAC_PI_2, TAU};

use eframe::egui::{self, Align2, Color32, FontId, Id, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2};
use potatosheet::app::AppState;
use potatosheet::formula::ast::Bounds;
use potatosheet::model::chart::{guess_chart, parse_area, range_ref, ChartKind, ChartSpec, SeriesData};
use potatosheet::model::Picture;

use super::data_dialogs::{buttons, error_line, hint};
use super::Palette;

/// Series colours, as in Office's default theme.
const SERIES: [Color32; 10] = [
    Color32::from_rgb(0x44, 0x72, 0xC4),
    Color32::from_rgb(0xED, 0x7D, 0x31),
    Color32::from_rgb(0xA5, 0xA5, 0xA5),
    Color32::from_rgb(0xFF, 0xC0, 0x00),
    Color32::from_rgb(0x5B, 0x9B, 0xD5),
    Color32::from_rgb(0x70, 0xAD, 0x47),
    Color32::from_rgb(0x26, 0x44, 0x78),
    Color32::from_rgb(0x9E, 0x48, 0x0E),
    Color32::from_rgb(0x63, 0x63, 0x63),
    Color32::from_rgb(0x99, 0x73, 0x00),
];

pub fn series_color(i: usize) -> Color32 {
    SERIES[i % SERIES.len()]
}

/// Round numbers for an axis from `lo` to `hi`: (first, step, count).
fn nice_ticks(lo: f64, hi: f64) -> (f64, f64, usize) {
    let (lo, hi) = if (hi - lo).abs() < 1e-12 { (lo - 1.0, hi + 1.0) } else { (lo, hi) };
    let raw = (hi - lo) / 5.0;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|m| m * mag).find(|s| *s >= raw).unwrap_or(10.0 * mag);
    let first = (lo / step).floor() * step;
    let last = (hi / step).ceil() * step;
    (first, step, ((last - first) / step).round() as usize)
}

fn tick_text(v: f64) -> String {
    let a = v.abs();
    if a >= 1e9 {
        format!("{}B", trim(v / 1e9))
    } else if a >= 1e6 {
        format!("{}M", trim(v / 1e6))
    } else if a >= 1e4 {
        format!("{}K", trim(v / 1e3))
    } else {
        trim(v)
    }
}

fn trim(v: f64) -> String {
    let s = format!("{:.2}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

fn text_width(painter: &Painter, text: &str, font: &FontId) -> f32 {
    painter.layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE).size().x
}

/// Draw a chart filling `rect`. `z` scales text with the zoom.
pub fn paint_chart(painter: &Painter, rect: Rect, spec: &ChartSpec, data: &[SeriesData], pal: &Palette, z: f32) {
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    painter.rect_filled(rect, 2.0, pal.cell_bg);
    painter.rect_stroke(rect, 2.0, Stroke::new(1.0, pal.border), StrokeKind::Inside);
    let z = z.clamp(0.5, 2.5);
    let small = FontId::proportional(10.5 * z);
    let text = pal.cell_text;
    let muted = pal.header_text;
    let pad = 10.0 * z;
    let mut area = rect.shrink(pad);

    // Title.
    let title = match spec.title.as_deref() {
        Some("") => data.first().map(|d| d.name.clone()),
        Some(t) => Some(t.to_string()),
        None => None,
    };
    if let Some(t) = title.filter(|t| !t.is_empty()) {
        let font = FontId::proportional(14.0 * z);
        painter.text(Pos2::new(area.center().x, area.top()), Align2::CENTER_TOP, t, font, text);
        area.min.y += 22.0 * z;
    }
    if data.is_empty() || data.iter().all(|d| d.values.iter().all(Option::is_none)) {
        painter.text(area.center(), Align2::CENTER_CENTER, "No numbers to show", small, muted);
        return;
    }

    // Legend on the right.
    let entries: Vec<(String, Color32)> = if spec.kind == ChartKind::Pie {
        data[0].labels.iter().enumerate().map(|(i, l)| (l.clone(), series_color(i))).collect()
    } else {
        data.iter().enumerate().map(|(i, d)| (d.name.clone(), series_color(i))).collect()
    };
    if spec.legend && !entries.is_empty() {
        let widest = entries.iter().map(|(n, _)| text_width(&painter, n, &small)).fold(0.0, f32::max);
        let w = (widest + 18.0 * z).min(area.width() * 0.35);
        let line = 16.0 * z;
        let shown = ((area.height() / line).floor() as usize).max(1);
        let top = area.center().y - (entries.len().min(shown) as f32 * line) / 2.0;
        let x = area.right() - w;
        for (k, (name, color)) in entries.iter().take(shown).enumerate() {
            let y = top + k as f32 * line + line / 2.0;
            painter.rect_filled(Rect::from_center_size(Pos2::new(x + 5.0 * z, y), Vec2::splat(8.0 * z)), 1.0, *color);
            let lp = painter.with_clip_rect(Rect::from_min_max(Pos2::new(x, rect.top()), rect.max));
            lp.text(Pos2::new(x + 13.0 * z, y), Align2::LEFT_CENTER, name, small.clone(), text);
        }
        area.max.x -= w + 6.0 * z;
    }
    if area.width() < 20.0 || area.height() < 20.0 {
        return;
    }

    match spec.kind {
        ChartKind::Pie => paint_pie(&painter, area, &data[0]),
        ChartKind::Scatter => paint_scatter(&painter, area, data, pal, &small),
        _ => paint_axes_chart(&painter, area, spec, data, pal, &small),
    }
}

fn paint_pie(painter: &Painter, area: Rect, d: &SeriesData) {
    let values: Vec<f64> = d.values.iter().map(|v| v.unwrap_or(0.0).max(0.0)).collect();
    let total: f64 = values.iter().sum();
    if total <= 0.0 {
        return;
    }
    let center = area.center();
    let radius = area.width().min(area.height()) / 2.0 - 2.0;
    let mut angle = -FRAC_PI_2;
    for (i, v) in values.iter().enumerate() {
        let sweep = (*v / total) as f32 * TAU;
        if sweep <= 0.0 {
            continue;
        }
        // Convex pieces of at most a quarter turn.
        let pieces = (sweep / FRAC_PI_2).ceil().max(1.0) as usize;
        for k in 0..pieces {
            let a0 = angle + sweep * k as f32 / pieces as f32;
            let a1 = angle + sweep * (k + 1) as f32 / pieces as f32;
            let steps = ((a1 - a0) * radius / 6.0).ceil().max(2.0) as usize;
            let mut pts = vec![center];
            for s in 0..=steps {
                let a = a0 + (a1 - a0) * s as f32 / steps as f32;
                pts.push(center + Vec2::angled(a) * radius);
            }
            painter.add(Shape::convex_polygon(pts, series_color(i), Stroke::NONE));
        }
        if sweep < TAU - 0.001 {
            painter.line_segment([center, center + Vec2::angled(angle) * radius], Stroke::new(1.0, Color32::WHITE));
        }
        angle += sweep;
    }
}

/// Column, bar, line and area charts.
fn paint_axes_chart(painter: &Painter, area: Rect, spec: &ChartSpec, data: &[SeriesData], pal: &Palette, font: &FontId) {
    let n = data.iter().map(|d| d.values.len()).max().unwrap_or(0);
    if n == 0 {
        return;
    }
    let stacked = spec.stacked && spec.kind != ChartKind::Line;
    // The value range, with zero for bars and areas.
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for k in 0..n {
        if stacked {
            let (pos, neg) = data.iter().filter_map(|d| d.values.get(k).copied().flatten()).fold((0.0, 0.0), |(p, q), v| if v >= 0.0 { (p + v, q) } else { (p, q + v) });
            hi = hi.max(pos);
            lo = lo.min(neg);
        } else {
            for v in data.iter().filter_map(|d| d.values.get(k).copied().flatten()) {
                hi = hi.max(v);
                lo = lo.min(v);
            }
        }
    }
    if !lo.is_finite() {
        return;
    }
    if spec.kind != ChartKind::Line {
        lo = lo.min(0.0);
        hi = hi.max(0.0);
    }
    let (first, step, count) = nice_ticks(lo, hi);
    let (lo, hi) = (first, first + step * count as f64);
    let horizontal = spec.kind == ChartKind::Bar;
    let labels = &data[0].labels;

    // Room for the axis labels.
    let label_w = (0..=count).map(|t| text_width(painter, &tick_text(first + step * t as f64), font)).fold(0.0, f32::max);
    let cat_w = labels.iter().map(|l| text_width(painter, l, font)).fold(0.0, f32::max);
    let line_h = font.size * 1.4;
    let plot = if horizontal {
        Rect::from_min_max(Pos2::new(area.left() + cat_w.min(area.width() * 0.3) + 6.0, area.top()), Pos2::new(area.right() - label_w / 2.0, area.bottom() - line_h))
    } else {
        Rect::from_min_max(Pos2::new(area.left() + label_w + 6.0, area.top() + line_h / 2.0), Pos2::new(area.right(), area.bottom() - line_h))
    };
    if plot.width() < 10.0 || plot.height() < 10.0 {
        return;
    }
    // Value → screen position along the value axis.
    let at = |v: f64| -> f32 {
        let t = ((v - lo) / (hi - lo)) as f32;
        if horizontal { plot.left() + t * plot.width() } else { plot.bottom() - t * plot.height() }
    };
    let grid = Stroke::new(1.0, pal.grid_line);
    for t in 0..=count {
        let v = first + step * t as f64;
        let p = at(v);
        let label = tick_text(v);
        if horizontal {
            painter.line_segment([Pos2::new(p, plot.top()), Pos2::new(p, plot.bottom())], grid);
            painter.text(Pos2::new(p, plot.bottom() + 2.0), Align2::CENTER_TOP, label, font.clone(), pal.header_text);
        } else {
            painter.line_segment([Pos2::new(plot.left(), p), Pos2::new(plot.right(), p)], grid);
            painter.text(Pos2::new(plot.left() - 4.0, p), Align2::RIGHT_CENTER, label, font.clone(), pal.header_text);
        }
    }
    // Category slots and labels (thinned out when crowded).
    let slot = if horizontal { plot.height() } else { plot.width() } / n as f32;
    let every = if horizontal { ((line_h / slot).ceil() as usize).max(1) } else { (((cat_w + 6.0) / slot).ceil() as usize).max(1) };
    let center_of = |k: usize| -> f32 { if horizontal { plot.top() + slot * (k as f32 + 0.5) } else { plot.left() + slot * (k as f32 + 0.5) } };
    for (k, l) in labels.iter().enumerate().take(n) {
        if k % every != 0 {
            continue;
        }
        if horizontal {
            painter.text(Pos2::new(plot.left() - 4.0, center_of(k)), Align2::RIGHT_CENTER, l, font.clone(), pal.header_text);
        } else {
            painter.text(Pos2::new(center_of(k), plot.bottom() + 2.0), Align2::CENTER_TOP, l, font.clone(), pal.header_text);
        }
    }
    let zero = at(0.0f64.clamp(lo, hi));
    let axis = Stroke::new(1.0, pal.border);
    if horizontal {
        painter.line_segment([Pos2::new(zero, plot.top()), Pos2::new(zero, plot.bottom())], axis);
    } else {
        painter.line_segment([Pos2::new(plot.left(), zero), Pos2::new(plot.right(), zero)], axis);
    }

    match spec.kind {
        ChartKind::Column | ChartKind::Bar => {
            let groups = if stacked { 1 } else { data.len() };
            let band = slot * 0.7;
            let bar = band / groups as f32;
            let mut pos_base = vec![0.0f64; n];
            let mut neg_base = vec![0.0f64; n];
            for (i, d) in data.iter().enumerate() {
                for (k, v) in d.values.iter().enumerate().take(n) {
                    let Some(v) = *v else { continue };
                    let (from, to) = if stacked {
                        let base = if v >= 0.0 { &mut pos_base[k] } else { &mut neg_base[k] };
                        let from = *base;
                        *base += v;
                        (from, *base)
                    } else {
                        (0.0f64.clamp(lo, hi), v)
                    };
                    let g = if stacked { 0 } else { i };
                    let c0 = center_of(k) - band / 2.0 + bar * g as f32;
                    let (a, b) = (at(from), at(to));
                    let r = if horizontal {
                        Rect::from_min_max(Pos2::new(a.min(b), c0), Pos2::new(a.max(b), c0 + bar - 1.0))
                    } else {
                        Rect::from_min_max(Pos2::new(c0, a.min(b)), Pos2::new(c0 + bar - 1.0, a.max(b)))
                    };
                    painter.rect_filled(r, 0.0, series_color(i));
                }
            }
        }
        ChartKind::Line => {
            for (i, d) in data.iter().enumerate() {
                let mut run: Vec<Pos2> = Vec::new();
                let flush = |run: &mut Vec<Pos2>| {
                    if run.len() > 1 {
                        painter.add(Shape::line(std::mem::take(run), Stroke::new(2.0, series_color(i))));
                    } else if let Some(p) = run.pop() {
                        painter.circle_filled(p, 2.5, series_color(i));
                    }
                };
                for (k, v) in d.values.iter().enumerate().take(n) {
                    match v {
                        Some(v) => run.push(Pos2::new(center_of(k), at(*v))),
                        None => flush(&mut run),
                    }
                }
                flush(&mut run);
            }
        }
        ChartKind::Area => {
            let mut base = vec![0.0f64; n];
            for (i, d) in data.iter().enumerate() {
                let tops: Vec<f64> = (0..n).map(|k| d.values.get(k).copied().flatten().unwrap_or(0.0) + if stacked { base[k] } else { 0.0 }).collect();
                let color = series_color(i).gamma_multiply(if stacked { 0.9 } else { 0.55 });
                for k in 0..n.saturating_sub(1) {
                    let (b0, b1) = if stacked { (base[k], base[k + 1]) } else { (0.0, 0.0) };
                    let pts = vec![
                        Pos2::new(center_of(k), at(b0.clamp(lo, hi))),
                        Pos2::new(center_of(k), at(tops[k])),
                        Pos2::new(center_of(k + 1), at(tops[k + 1])),
                        Pos2::new(center_of(k + 1), at(b1.clamp(lo, hi))),
                    ];
                    painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
                }
                let line: Vec<Pos2> = (0..n).map(|k| Pos2::new(center_of(k), at(tops[k]))).collect();
                painter.add(Shape::line(line, Stroke::new(1.5, series_color(i))));
                if stacked {
                    base = tops;
                }
            }
        }
        _ => {}
    }
}

fn paint_scatter(painter: &Painter, area: Rect, data: &[SeriesData], pal: &Palette, font: &FontId) {
    let points: Vec<(usize, f64, f64)> = data
        .iter()
        .enumerate()
        .flat_map(|(i, d)| d.xs.iter().zip(&d.values).filter_map(move |(x, y)| Some((i, (*x)?, (*y)?))))
        .collect();
    if points.is_empty() {
        return;
    }
    let range = |f: &dyn Fn(&(usize, f64, f64)) -> f64| points.iter().map(f).fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(v), b.max(v)));
    let (x0, x1) = range(&|p| p.1);
    let (y0, y1) = range(&|p| p.2);
    let (xf, xs, xn) = nice_ticks(x0, x1);
    let (yf, ys, yn) = nice_ticks(y0, y1);
    let label_w = (0..=yn).map(|t| text_width(painter, &tick_text(yf + ys * t as f64), font)).fold(0.0, f32::max);
    let line_h = font.size * 1.4;
    let plot = Rect::from_min_max(Pos2::new(area.left() + label_w + 6.0, area.top() + line_h / 2.0), Pos2::new(area.right() - 8.0, area.bottom() - line_h));
    if plot.width() < 10.0 || plot.height() < 10.0 {
        return;
    }
    let sx = |x: f64| plot.left() + ((x - xf) / (xs * xn as f64)) as f32 * plot.width();
    let sy = |y: f64| plot.bottom() - ((y - yf) / (ys * yn as f64)) as f32 * plot.height();
    let grid = Stroke::new(1.0, pal.grid_line);
    for t in 0..=yn {
        let v = yf + ys * t as f64;
        painter.line_segment([Pos2::new(plot.left(), sy(v)), Pos2::new(plot.right(), sy(v))], grid);
        painter.text(Pos2::new(plot.left() - 4.0, sy(v)), Align2::RIGHT_CENTER, tick_text(v), font.clone(), pal.header_text);
    }
    for t in 0..=xn {
        let v = xf + xs * t as f64;
        painter.text(Pos2::new(sx(v), plot.bottom() + 2.0), Align2::CENTER_TOP, tick_text(v), font.clone(), pal.header_text);
    }
    painter.line_segment([plot.left_bottom(), plot.right_bottom()], Stroke::new(1.0, pal.border));
    for (i, x, y) in points {
        painter.circle_filled(Pos2::new(sx(x), sy(y)), 3.5, series_color(i));
    }
}

// ================================================================== dialog

/// Insert Chart (or Edit Chart, for the chart picture `editing`).
pub struct ChartDialog {
    kind: ChartKind,
    title: String,
    range: String,
    legend: bool,
    stacked: bool,
    editing: Option<usize>,
    /// The chart being edited, as it was (kept when its range is unchanged).
    original: Option<ChartSpec>,
    error: Option<String>,
}

/// `A1:C9` on the current sheet, or `Sheet!A1:C9`, as (sheet, area).
fn parse_range(state: &AppState, text: &str) -> Result<(String, Bounds), String> {
    let t = text.trim().trim_start_matches('=');
    let (sheet, area) = match t.rsplit_once('!') {
        Some((s, a)) => {
            let s = s.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).map_or(s.to_string(), |s| s.replace("''", "'"));
            (s, a)
        }
        None => (state.sheet_name.clone(), t),
    };
    if !state.workbook.has_sheet(&sheet) {
        return Err(format!("There is no sheet named '{}'", sheet));
    }
    let b = parse_area(area).ok_or_else(|| format!("'{}' is not a range such as A1:C9", text.trim()))?;
    Ok((sheet, b))
}

impl ChartDialog {
    pub fn insert(state: &AppState) -> Self {
        let ((c0, r0), (c1, r1)) = state.selection();
        // One cell selected: chart the block of data around it.
        let b = if (c0, r0) == (c1, r1) { state.current_region() } else { Bounds { c0, r0, c1, r1 } };
        ChartDialog {
            kind: ChartKind::Column,
            title: String::new(),
            range: range_ref(&state.sheet_name, b).replace('$', ""),
            legend: false,
            stacked: false,
            editing: None,
            original: None,
            error: None,
        }
        .with_guess(state)
    }

    pub fn edit(state: &AppState, index: usize) -> Option<Self> {
        let pic = state.layout_here().pictures.get(index)?.clone();
        let spec = (*pic.chart?).clone();
        Some(ChartDialog {
            kind: spec.kind,
            title: spec.title.clone().unwrap_or_default(),
            range: spec.source_range().unwrap_or_default().replace('$', ""),
            legend: spec.legend,
            stacked: spec.stacked,
            editing: Some(index),
            original: Some(spec),
            error: None,
        })
    }

    /// Title and legend as Excel would pick them for the range.
    fn with_guess(mut self, state: &AppState) -> Self {
        if let Ok((sheet, b)) = parse_range(state, &self.range)
            && let Ok(spec) = guess_chart(&state.workbook, &sheet, b, self.kind)
        {
            self.title = spec.title.unwrap_or_default();
            self.legend = spec.legend;
        }
        self
    }

    /// The chart as the window describes it now.
    fn spec(&self, state: &AppState) -> Result<ChartSpec, String> {
        let unchanged = self.original.as_ref().filter(|o| o.source_range().unwrap_or_default().replace('$', "") == self.range.trim());
        let mut spec = match unchanged {
            Some(o) => o.clone(),
            None => {
                let (sheet, b) = parse_range(state, &self.range)?;
                guess_chart(&state.workbook, &sheet, b, self.kind)?
            }
        };
        spec.kind = self.kind;
        spec.title = Some(self.title.trim().to_string()).filter(|t| !t.is_empty());
        spec.legend = self.legend;
        spec.stacked = self.stacked;
        spec.tidy();
        Ok(spec)
    }

    /// Draw the window. Returns `true` when it should close.
    pub fn show(&mut self, state: &mut AppState, ctx: &egui::Context, pal: &Palette) -> bool {
        let mut close = false;
        egui::Modal::new(Id::unique("chart_dialog")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading(if self.editing.is_some() { "Edit Chart" } else { "Insert Chart" });
            ui.horizontal_wrapped(|ui| {
                for kind in ChartKind::ALL {
                    if ui.selectable_label(self.kind == kind, kind.label()).clicked() {
                        self.kind = kind;
                        if kind == ChartKind::Pie {
                            self.legend = true;
                        }
                    }
                }
            });
            ui.add_space(4.0);
            egui::Grid::new("chart_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Data");
                ui.add(egui::TextEdit::singleline(&mut self.range).desired_width(300.0));
                ui.end_row();
                ui.label("Title");
                ui.add(egui::TextEdit::singleline(&mut self.title).desired_width(300.0).hint_text("No title"));
                ui.end_row();
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.legend, "Legend");
                if matches!(self.kind, ChartKind::Column | ChartKind::Bar | ChartKind::Area) {
                    ui.checkbox(&mut self.stacked, "Stacked");
                }
            });
            hint(ui, pal, "A first row of text names the series; a first column of text labels the points.");
            ui.add_space(6.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 230.0), Sense::hover());
            match self.spec(state) {
                Ok(spec) => paint_chart(ui.painter(), rect, &spec, &spec.data(&state.workbook), pal, 1.0),
                Err(e) => {
                    ui.painter().rect_stroke(rect, 2.0, Stroke::new(1.0, pal.border), StrokeKind::Inside);
                    ui.painter().text(rect.center(), Align2::CENTER_CENTER, e, FontId::proportional(12.0), pal.header_text);
                }
            }
            error_line(ui, pal, &self.error);
            let (ok, cancel) = buttons(ui, pal, if self.editing.is_some() { "OK" } else { "Insert" });
            if ok {
                let result = self.spec(state).and_then(|spec| match self.editing {
                    Some(i) => {
                        let mut pic = state.layout_here().pictures.get(i).cloned().ok_or("That chart is gone")?;
                        pic.chart = Some(std::sync::Arc::new(spec));
                        state.update_picture(i, pic)
                    }
                    None => {
                        let layout = state.layout_here();
                        let name = layout.next_chart_name();
                        let ((_, r0), (c1, _)) = state.selection();
                        let anchor = (c1.saturating_add(2).min(potatosheet::model::MAX_COL), r0);
                        state.insert_picture(Picture::chart(&name, spec, anchor))
                    }
                });
                match result {
                    Ok(()) => close = true,
                    Err(e) => self.error = Some(e),
                }
            }
            close |= cancel;
        });
        close
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_ticks_are_round() {
        assert_eq!(nice_ticks(0.0, 22.0), (0.0, 5.0, 5));
        assert_eq!(nice_ticks(-3.0, 9.0), (-5.0, 2.5, 6));
        assert_eq!(nice_ticks(5.0, 5.0).2, 4);
        assert_eq!(tick_text(25_000.0), "25K");
        assert_eq!(tick_text(1.5e6), "1.5M");
        assert_eq!(tick_text(0.25), "0.25");
    }
}
