//! Cell formats and sheet layout in xlsx files: `styles.xml` (number
//! formats, fonts, fills, borders, alignment), column widths, row heights,
//! merged cells, frozen panes and pictures (`xl/drawings`, `xl/media`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

use super::xml::{self, get, Event, Reader};
use crate::formula::ast::Bounds;
use crate::model::address::{cell_name, parse_a1, MAX_COL, MAX_ROW};
use crate::model::layout::{
    base_width_to_px, builtin_num_fmt, builtin_num_fmt_id, excel_width_to_px, pt_to_px, px_to_excel_width, px_to_pt, Borders, CellFormat,
    Edge, HAlign, ImageKind, LineStyle, Picture, SheetFormats, SheetLayout, StyleTable, VAlign, EMU_PER_PX,
};
use crate::model::rules::Rgb;

/// Row height Excel uses when a sheet does not say, in pixels (15 pt).
pub const DEFAULT_ROW_PX: f32 = 20.0;
/// Column width Excel uses when a sheet does not say, in pixels.
pub const DEFAULT_COL_PX: f32 = 64.0;

// ==================================================================== colours

/// Excel's legacy palette, for `indexed` colours.
const INDEXED: [u32; 66] = [
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF,
    0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000, 0x008000, 0x000080, 0x808000, 0x800080, 0x008080, 0xC0C0C0, 0x808080, 0x9999FF, 0x993366,
    0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, 0x000080, 0xFF00FF, 0xFFFF00, 0x00FFFF, 0x800080, 0x800000, 0x008080,
    0x0000FF, 0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99, 0x99CCFF, 0xFF99CC, 0xCC99FF, 0xFFCC99, 0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00,
    0xFF9900, 0xFF6600, 0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399, 0x333333, 0x000000,
    0xFFFFFF,
];

/// The Office theme's colours, used when a file has no theme part.
const OFFICE_THEME: [u32; 12] = [0xFFFFFF, 0x000000, 0xE7E6E6, 0x44546A, 0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5, 0x70AD47, 0x0563C1, 0x954F72];

fn rgb_of(v: u32) -> Rgb {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

/// The theme colours in the order `theme="n"` counts them.
pub(crate) fn read_theme(src: &str) -> Vec<Rgb> {
    let mut found: Vec<(String, Rgb)> = Vec::new();
    let mut current: Option<String> = None;
    let mut inside = false;
    for ev in Reader::new(src) {
        match ev {
            Event::Start { name, attrs } => match name.as_str() {
                "clrScheme" => inside = true,
                "dk1" | "lt1" | "dk2" | "lt2" | "accent1" | "accent2" | "accent3" | "accent4" | "accent5" | "accent6" | "hlink" | "folHlink"
                    if inside =>
                {
                    current = Some(name)
                }
                "srgbClr" | "sysClr" if inside => {
                    let hex = get(&attrs, "val").filter(|_| name == "srgbClr").or(get(&attrs, "lastClr"));
                    if let (Some(slot), Some(v)) = (current.take(), hex.and_then(|h| u32::from_str_radix(h, 16).ok())) {
                        found.push((slot, rgb_of(v)));
                    }
                }
                _ => {}
            },
            Event::End { name } if name == "clrScheme" => break,
            _ => {}
        }
    }
    let order = ["lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"];
    order
        .iter()
        .enumerate()
        .map(|(i, slot)| found.iter().find(|(s, _)| s == slot).map_or(rgb_of(OFFICE_THEME[i]), |(_, c)| *c))
        .collect()
}

/// Lighten (tint > 0) or darken (tint < 0) a colour, as Excel does: in HSL,
/// moving the lightness towards white or black.
fn apply_tint([r, g, b]: Rgb, tint: f64) -> Rgb {
    if tint == 0.0 {
        return [r, g, b];
    }
    let (r, g, b) = (f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let mut l = (max + min) / 2.0;
    let d = max - min;
    let (h, s) = if d == 0.0 {
        (0.0, 0.0)
    } else {
        let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
        let h = if max == r {
            (g - b) / d + if g < b { 6.0 } else { 0.0 }
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        (h / 6.0, s)
    };
    l = if tint < 0.0 { l * (1.0 + tint) } else { l * (1.0 - tint) + tint };
    let hue = |p: f64, q: f64, mut t: f64| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    let (r, g, b) = if s == 0.0 {
        (l, l, l)
    } else {
        let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
        let p = 2.0 * l - q;
        (hue(p, q, h + 1.0 / 3.0), hue(p, q, h), hue(p, q, h - 1.0 / 3.0))
    };
    let to = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    [to(r), to(g), to(b)]
}

/// A `<color>`-like element: `rgb`, `theme` (+ `tint`) or `indexed`.
/// `None` for automatic colours.
pub(crate) fn read_color(attrs: &[(String, String)], theme: &[Rgb]) -> Option<Rgb> {
    if get(attrs, "auto").is_some_and(|v| v == "1" || v == "true") {
        return None;
    }
    let tint: f64 = get(attrs, "tint").and_then(|t| t.parse().ok()).unwrap_or(0.0);
    let base = if let Some(hex) = get(attrs, "rgb") {
        let v = u32::from_str_radix(hex.trim_start_matches('#'), 16).ok()?;
        // ARGB with zero alpha is Excel's way of writing "no colour" in some tools.
        if hex.len() == 8 && v >> 24 == 0 && v != 0 {
            return None;
        }
        rgb_of(v & 0xFF_FFFF)
    } else if let Some(i) = get(attrs, "theme").and_then(|t| t.parse::<usize>().ok()) {
        *theme.get(i)?
    } else {
        let i = get(attrs, "indexed").and_then(|t| t.parse::<usize>().ok())?;
        // 64 and 65 are "system text" and "system background": automatic.
        rgb_of(*INDEXED.get(i).filter(|_| i < 64)?)
    };
    Some(apply_tint(base, tint))
}

fn argb([r, g, b]: Rgb) -> String {
    format!("FF{:02X}{:02X}{:02X}", r, g, b)
}

// ==================================================================== reading

#[derive(Debug, Clone, Default)]
struct Font {
    name: Option<String>,
    size: Option<u16>,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    color: Option<Rgb>,
}

/// The look of each `<cellXfs>` entry of styles.xml, in order.
pub(crate) fn read_styles(styles: &str, theme: &[Rgb]) -> Vec<CellFormat> {
    let mut num_fmts: HashMap<u32, String> = HashMap::new();
    let mut fonts: Vec<Font> = Vec::new();
    let mut fills: Vec<Option<Rgb>> = Vec::new();
    let mut borders: Vec<Borders> = Vec::new();
    let mut xfs: Vec<CellFormat> = Vec::new();

    #[derive(PartialEq)]
    enum In {
        None,
        Fonts,
        Fills,
        Borders,
        CellXfs,
        Other,
    }
    let mut section = In::None;
    let mut font: Option<Font> = None;
    let mut fill: Option<(bool, Option<Rgb>, Option<Rgb>)> = None;
    let mut border: Option<Borders> = None;
    let mut edge: Option<&'static str> = None;
    for ev in Reader::new(styles) {
        match ev {
            Event::Start { name, attrs } => match (name.as_str(), &section) {
                ("numFmt", _) => {
                    if let (Some(id), Some(code)) = (get(&attrs, "numFmtId").and_then(|v| v.parse().ok()), get(&attrs, "formatCode")) {
                        num_fmts.insert(id, code.to_string());
                    }
                }
                ("fonts", _) => section = In::Fonts,
                ("fills", _) => section = In::Fills,
                ("borders", _) => section = In::Borders,
                ("cellXfs", _) => section = In::CellXfs,
                ("cellStyleXfs" | "dxfs" | "cellStyles" | "tableStyles" | "colors" | "extLst", _) => section = In::Other,
                ("font", In::Fonts) => font = Some(Font::default()),
                ("name", In::Fonts) => {
                    if let Some(f) = font.as_mut() {
                        f.name = get(&attrs, "val").map(str::to_string);
                    }
                }
                ("sz", In::Fonts) => {
                    if let Some(f) = font.as_mut() {
                        f.size = get(&attrs, "val").and_then(|v| v.parse::<f64>().ok()).map(|v| (v * 10.0).round() as u16);
                    }
                }
                ("b" | "i" | "u" | "strike", In::Fonts) => {
                    let on = get(&attrs, "val").is_none_or(|v| v != "0" && v != "false" && v != "none");
                    if let Some(f) = font.as_mut() {
                        match name.as_str() {
                            "b" => f.bold = on,
                            "i" => f.italic = on,
                            "u" => f.underline = on,
                            _ => f.strike = on,
                        }
                    }
                }
                ("color", In::Fonts) => {
                    if let Some(f) = font.as_mut() {
                        f.color = read_color(&attrs, theme);
                    }
                }
                ("fill", In::Fills) => fill = Some((false, None, None)),
                ("patternFill", In::Fills) => {
                    if let Some(f) = fill.as_mut() {
                        f.0 = get(&attrs, "patternType").is_some_and(|p| p != "none");
                    }
                }
                ("fgColor", In::Fills) => {
                    if let Some(f) = fill.as_mut() {
                        f.1 = read_color(&attrs, theme);
                    }
                }
                ("bgColor", In::Fills) => {
                    if let Some(f) = fill.as_mut() {
                        f.2 = read_color(&attrs, theme);
                    }
                }
                // Gradient fills: the first stop's colour stands in.
                ("stop", In::Fills) => {}
                ("border", In::Borders) => border = Some(Borders::default()),
                ("left" | "start" | "right" | "end" | "top" | "bottom", In::Borders) => {
                    let side = match name.as_str() {
                        "left" | "start" => "left",
                        "right" | "end" => "right",
                        "top" => "top",
                        _ => "bottom",
                    };
                    edge = Some(side);
                    if let Some(b) = border.as_mut() {
                        let style = LineStyle::parse(get(&attrs, "style").unwrap_or(""));
                        let e = Edge { style, color: None };
                        match side {
                            "left" => b.left = e,
                            "right" => b.right = e,
                            "top" => b.top = e,
                            _ => b.bottom = e,
                        }
                    }
                }
                ("color", In::Borders) => {
                    if let (Some(b), Some(side)) = (border.as_mut(), edge) {
                        let c = read_color(&attrs, theme);
                        match side {
                            "left" => b.left.color = c,
                            "right" => b.right.color = c,
                            "top" => b.top.color = c,
                            _ => b.bottom.color = c,
                        }
                    }
                }
                ("xf", In::CellXfs) => {
                    let id = |k: &str| get(&attrs, k).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
                    let mut f = CellFormat::default();
                    let num = id("numFmtId") as u32;
                    f.num_fmt = num_fmts
                        .get(&num)
                        .cloned()
                        .or_else(|| builtin_num_fmt(num).map(str::to_string))
                        .filter(|c| !c.eq_ignore_ascii_case("general"));
                    if let Some(font) = fonts.get(id("fontId")) {
                        let base = fonts.first();
                        f.font_name = font.name.clone().filter(|n| base.and_then(|b| b.name.as_ref()) != Some(n));
                        f.font_size = font.size.filter(|s| base.and_then(|b| b.size) != Some(*s));
                        f.bold = font.bold;
                        f.italic = font.italic;
                        f.underline = font.underline;
                        f.strike = font.strike;
                        // Black is the automatic text colour in practice.
                        f.color = font.color.filter(|c| *c != [0, 0, 0]);
                    }
                    f.fill = fills.get(id("fillId")).copied().flatten();
                    f.borders = borders.get(id("borderId")).copied().unwrap_or_default();
                    xfs.push(f);
                }
                ("alignment", In::CellXfs) => {
                    if let Some(f) = xfs.last_mut() {
                        f.h_align = HAlign::parse(get(&attrs, "horizontal").unwrap_or(""));
                        f.v_align = VAlign::parse(get(&attrs, "vertical").unwrap_or("bottom"));
                        f.wrap = get(&attrs, "wrapText").is_some_and(|v| v == "1" || v == "true");
                        f.indent = get(&attrs, "indent").and_then(|v| v.parse::<u8>().ok()).unwrap_or(0).min(15);
                    }
                }
                _ => {}
            },
            Event::End { name } => match name.as_str() {
                "font" if section == In::Fonts => fonts.push(font.take().unwrap_or_default()),
                "fill" if section == In::Fills => {
                    let (solid, fg, bg) = fill.take().unwrap_or_default();
                    fills.push(if solid { fg.or(bg) } else { None });
                }
                "border" if section == In::Borders => borders.push(border.take().unwrap_or_default()),
                "left" | "start" | "right" | "end" | "top" | "bottom" => edge = None,
                "fonts" | "fills" | "borders" | "cellXfs" | "cellStyleXfs" | "dxfs" | "cellStyles" | "tableStyles" | "colors" | "extLst" => {
                    section = In::None
                }
                _ => {}
            },
            Event::Text(_) => {}
        }
    }
    xfs
}

/// Layout gathered while reading one worksheet part. Formats are `<cellXfs>`
/// indexes here; [`SheetRead::finish`] turns them into style ids.
#[derive(Default)]
pub(crate) struct SheetRead {
    pub layout: SheetLayout,
    cells: Vec<((u32, u32), u32)>,
    cols: Vec<(u32, u32, u32)>,
    rows: Vec<(u32, u32)>,
    default_row_px: Option<f32>,
    /// Relationship id of the sheet's drawing (pictures).
    pub drawing: Option<String>,
    /// The `<tabColor>` element's attributes (resolved once the theme is known).
    pub tab_color: Option<Vec<(String, String)>>,
}

impl SheetRead {
    /// Elements of the worksheet that carry layout. `row` is the current row.
    pub(crate) fn element(&mut self, name: &str, attrs: &[(String, String)], row: Option<u32>) {
        let num = |k: &str| get(attrs, k).and_then(|v| v.parse::<f64>().ok());
        let on = |k: &str| get(attrs, k).is_some_and(|v| v == "1" || v == "true");
        match name {
            "sheetFormatPr" => {
                if let Some(w) = num("defaultColWidth") {
                    self.layout.default_col_width = Some(excel_width_to_px(w));
                } else if let Some(b) = num("baseColWidth").filter(|b| (*b - 8.0).abs() > f64::EPSILON) {
                    self.layout.default_col_width = Some(base_width_to_px(b));
                }
                self.default_row_px = num("defaultRowHeight").map(pt_to_px);
            }
            "col" => {
                let (Some(min), Some(max)) = (num("min"), num("max")) else { return };
                if min < 1.0 || max < min {
                    return;
                }
                let (c0, c1) = (min as u32 - 1, (max as u32 - 1).min(MAX_COL));
                let default = self.layout.default_col_width.unwrap_or(DEFAULT_COL_PX);
                let width = if on("hidden") {
                    Some(0.0)
                } else {
                    // Columns listed only for their format carry the default width.
                    num("width").map(excel_width_to_px).filter(|w| on("customWidth") || (w - default).abs() >= 1.0)
                };
                if let Some(w) = width {
                    // A width given for every column is the sheet's default instead.
                    if c0 == 0 && c1 == MAX_COL && w > 0.0 {
                        self.layout.default_col_width = Some(w);
                    } else {
                        for c in c0..=c1 {
                            self.layout.col_widths.insert(c, w);
                        }
                    }
                }
                if let Some(s) = num("style").map(|s| s as u32).filter(|s| *s > 0) {
                    self.cols.push((c0, c1, s));
                }
            }
            "row" => {
                let Some(r) = row else { return };
                if let Some(ht) = num("ht").map(pt_to_px) {
                    let default = self.default_row_px.unwrap_or(DEFAULT_ROW_PX);
                    if on("customHeight") || (ht - default).abs() > 0.5 {
                        self.layout.row_heights.insert(r, ht);
                    }
                }
                if on("customFormat")
                    && let Some(s) = num("s").map(|s| s as u32)
                {
                    self.rows.push((r, s));
                }
            }
            "c" => {
                if let (Some(s), Some(at)) = (num("s").map(|s| s as u32), get(attrs, "r").and_then(parse_a1)) {
                    self.cells.push(((at.col, at.row), s));
                }
            }
            "mergeCell" => {
                if let Some(b) = get(attrs, "ref").and_then(parse_range)
                    && b.area() > 1
                {
                    self.layout.merges.push(b);
                }
            }
            "pane" => {
                let frozen = get(attrs, "state").is_some_and(|s| s == "frozen" || s == "frozenSplit");
                if frozen {
                    let x = num("xSplit").unwrap_or(0.0).max(0.0) as u32;
                    let y = num("ySplit").unwrap_or(0.0).max(0.0) as u32;
                    if x > 0 || y > 0 {
                        self.layout.freeze = Some((x, y));
                    }
                }
            }
            "drawing" => self.drawing = get(attrs, "id").map(str::to_string),
            _ => {}
        }
    }

    /// Turn `<cellXfs>` indexes into style ids of `styles`.
    pub(crate) fn finish(&mut self, xfs: &[CellFormat], styles: &mut StyleTable) -> SheetFormats {
        let mut ids: HashMap<u32, u32> = HashMap::new();
        let mut id = |xf: u32| *ids.entry(xf).or_insert_with(|| styles.intern(xfs.get(xf as usize).cloned().unwrap_or_default()));
        let mut f = SheetFormats::default();
        for &(c0, c1, xf) in &self.cols {
            let s = id(xf);
            if s != 0 {
                for c in c0..=c1 {
                    f.cols.insert(c, s);
                }
            }
        }
        for &(r, xf) in &self.rows {
            let s = id(xf);
            if s != 0 {
                f.rows.insert(r, s);
            }
        }
        for &((c, r), xf) in &self.cells {
            let s = id(xf);
            // Only what differs from the row or column is kept per cell.
            if s != f.inherited(c, r) {
                f.cells.insert((c, r), s);
            }
        }
        self.cells = Vec::new();
        f
    }
}

fn parse_range(s: &str) -> Option<Bounds> {
    let (a, b) = s.split_once(':').unwrap_or((s, s));
    let (a, b) = (parse_a1(a.trim_start_matches('$'))?, parse_a1(b.trim_start_matches('$'))?);
    Some(Bounds { c0: a.col.min(b.col), r0: a.row.min(b.row), c1: a.col.max(b.col), r1: a.row.max(b.row) })
}

/// One picture found in a drawing part, before its image is loaded.
pub(crate) struct DrawnPicture {
    pub name: String,
    pub description: String,
    pub embed: String,
    pub anchor: (u32, u32),
    pub offset: (f32, f32),
    pub size: Option<(f32, f32)>,
    /// The `to` corner of a two-cell anchor (col, col offset, row, row offset).
    pub to: Option<(u32, f32, u32, f32)>,
}

/// Pictures in a drawing part, and how many charts or shapes were skipped.
pub(crate) fn read_drawing(src: &str) -> (Vec<DrawnPicture>, usize) {
    let mut out = Vec::new();
    let mut skipped = 0;
    let mut r = Reader::new(src);
    // State inside one anchor.
    let mut in_anchor = false;
    let mut corner: Option<bool> = None; // Some(true) = from, Some(false) = to
    let mut field: Option<String> = None;
    let mut from = [0f64; 4];
    let mut to = [0f64; 4];
    let mut has_to = false;
    let mut ext: Option<(f32, f32)> = None;
    let mut pic: Option<(String, String, String)> = None;
    let mut other = false;
    while let Some(ev) = r.next() {
        match ev {
            Event::Start { name, attrs } => match name.as_str() {
                "twoCellAnchor" | "oneCellAnchor" | "absoluteAnchor" => {
                    in_anchor = true;
                    from = [0.0; 4];
                    to = [0.0; 4];
                    has_to = false;
                    ext = None;
                    pic = None;
                    other = false;
                }
                "from" if in_anchor => corner = Some(true),
                "to" if in_anchor => {
                    corner = Some(false);
                    has_to = true;
                }
                "col" | "colOff" | "row" | "rowOff" if corner.is_some() => field = Some(name),
                "ext" if in_anchor => {
                    if let (Some(cx), Some(cy)) = (get(&attrs, "cx").and_then(|v| v.parse::<f64>().ok()), get(&attrs, "cy").and_then(|v| v.parse::<f64>().ok())) {
                        ext = Some(((cx / EMU_PER_PX) as f32, (cy / EMU_PER_PX) as f32));
                    }
                }
                "pos" if in_anchor => {
                    // absoluteAnchor: a position in EMUs; kept as an offset from A1.
                    let v = |k: &str| get(&attrs, k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
                    from = [0.0, v("x"), 0.0, v("y")];
                }
                "pic" if in_anchor => pic = Some((String::new(), String::new(), String::new())),
                "cNvPr" if pic.is_some() => {
                    if let Some(p) = pic.as_mut() {
                        p.0 = get(&attrs, "name").unwrap_or("").to_string();
                        p.1 = get(&attrs, "descr").unwrap_or("").to_string();
                    }
                }
                "blip" if pic.is_some() => {
                    if let Some(p) = pic.as_mut() {
                        p.2 = get(&attrs, "embed").unwrap_or("").to_string();
                    }
                }
                "graphicFrame" | "sp" | "cxnSp" | "grpSp" if in_anchor && pic.is_none() => {
                    other = true;
                    r.skip_element();
                }
                _ => {}
            },
            Event::Text(t) => {
                if let (Some(f), Some(c)) = (field.as_deref(), corner) {
                    let v: f64 = t.trim().parse().unwrap_or(0.0);
                    let slot = match f {
                        "col" => 0,
                        "colOff" => 1,
                        "row" => 2,
                        _ => 3,
                    };
                    if c {
                        from[slot] = v;
                    } else {
                        to[slot] = v;
                    }
                }
            }
            Event::End { name } => match name.as_str() {
                "col" | "colOff" | "row" | "rowOff" => field = None,
                "from" | "to" => corner = None,
                "twoCellAnchor" | "oneCellAnchor" | "absoluteAnchor" => {
                    in_anchor = false;
                    match pic.take() {
                        Some((name, description, embed)) if !embed.is_empty() => out.push(DrawnPicture {
                            name,
                            description,
                            embed,
                            anchor: (from[0] as u32, from[2] as u32),
                            offset: ((from[1] / EMU_PER_PX) as f32, (from[3] / EMU_PER_PX) as f32),
                            size: ext,
                            to: has_to.then(|| (to[0] as u32, (to[1] / EMU_PER_PX) as f32, to[2] as u32, (to[3] / EMU_PER_PX) as f32)),
                        }),
                        _ if other => skipped += 1,
                        _ => {}
                    }
                }
                _ => {}
            },
        }
    }
    (out, skipped)
}

/// Turn found pictures into [`Picture`]s, with their images from `media`
/// (relationship id → bytes). Sizes missing from the file come from the
/// anchor's corners and the sheet's column widths and row heights.
pub(crate) fn place_pictures(found: Vec<DrawnPicture>, media: &HashMap<String, Vec<u8>>, layout: &SheetLayout) -> Vec<Picture> {
    let col_w = |c: u32| layout.col_widths.get(&c).copied().unwrap_or(layout.default_col_width.unwrap_or(DEFAULT_COL_PX));
    let row_h = |r: u32| layout.row_heights.get(&r).copied().unwrap_or(DEFAULT_ROW_PX);
    let x_of = |c: u32| (0..c).map(col_w).sum::<f32>();
    let y_of = |r: u32| (0..r.min(100_000)).map(row_h).sum::<f32>();
    let mut out = Vec::new();
    for (k, p) in found.into_iter().enumerate() {
        let Some(data) = media.get(&p.embed) else { continue };
        let Some(kind) = ImageKind::sniff(data) else { continue };
        let size = p.size.filter(|(w, h)| *w > 0.0 && *h > 0.0).or_else(|| {
            let (c1, dx, r1, dy) = p.to?;
            let w = x_of(c1) + dx - (x_of(p.anchor.0) + p.offset.0);
            let h = y_of(r1) + dy - (y_of(p.anchor.1) + p.offset.1);
            (w > 0.0 && h > 0.0).then_some((w, h))
        });
        let size = size.or_else(|| kind.dimensions(data).map(|(w, h)| (w as f32, h as f32))).unwrap_or((100.0, 100.0));
        out.push(Picture {
            name: if p.name.is_empty() { format!("Picture {}", k + 1) } else { p.name },
            description: p.description,
            kind,
            data: data.as_slice().into(),
            anchor: (p.anchor.0.min(MAX_COL), p.anchor.1.min(MAX_ROW)),
            offset: p.offset,
            size,
            chart: None,
        });
    }
    out
}

// ==================================================================== writing

/// Builds `styles.xml`: every style id used, combined with the cell's lock
/// state, gets one `<xf>`.
#[derive(Default)]
pub(crate) struct XfTable {
    /// (style id, lock bits) → xf index. xf 0 is Normal, unlocked bits 0.
    xfs: Vec<(u32, u8)>,
    index: HashMap<(u32, u8), u32>,
}

impl XfTable {
    pub fn new() -> Self {
        let mut t = XfTable::default();
        t.id(0, 0);
        t
    }

    /// The xf index for a style id and lock bits (1 unlocked, 2 hidden formula).
    pub fn id(&mut self, style: u32, lock: u8) -> u32 {
        if let Some(&i) = self.index.get(&(style, lock)) {
            return i;
        }
        let i = self.xfs.len() as u32;
        self.xfs.push((style, lock));
        self.index.insert((style, lock), i);
        i
    }

    /// The styles part, with the conditional-format styles `dxfs` at the end.
    pub fn xml(&self, styles: &StyleTable, dxfs: &str) -> String {
        let mut num_fmts: Vec<(u32, String)> = Vec::new();
        let mut fonts: Vec<String> = vec!["<font><sz val=\"11\"/><color theme=\"1\"/><name val=\"Calibri\"/><family val=\"2\"/><scheme val=\"minor\"/></font>".into()];
        let mut fills: Vec<String> = vec![
            "<fill><patternFill patternType=\"none\"/></fill>".into(),
            "<fill><patternFill patternType=\"gray125\"/></fill>".into(),
        ];
        let mut borders: Vec<String> = vec!["<border><left/><right/><top/><bottom/><diagonal/></border>".into()];
        let find_or_add = |list: &mut Vec<String>, item: String| -> usize {
            match list.iter().position(|x| *x == item) {
                Some(i) => i,
                None => {
                    list.push(item);
                    list.len() - 1
                }
            }
        };
        let mut cell_xfs = String::new();
        for &(style, lock) in &self.xfs {
            let f = styles.get(style);
            let num_id = match f.num_fmt.as_deref() {
                None => 0,
                Some(code) => match builtin_num_fmt_id(code) {
                    Some(id) => id,
                    None => match num_fmts.iter().find(|(_, c)| c == code) {
                        Some((id, _)) => *id,
                        None => {
                            let id = 164 + num_fmts.len() as u32;
                            num_fmts.push((id, code.to_string()));
                            id
                        }
                    },
                },
            };
            let font_id = find_or_add(&mut fonts, font_xml(f));
            let fill_id = match f.fill {
                None => 0,
                Some(c) => find_or_add(
                    &mut fills,
                    format!("<fill><patternFill patternType=\"solid\"><fgColor rgb=\"{}\"/><bgColor indexed=\"64\"/></patternFill></fill>", argb(c)),
                ),
            };
            let border_id = if f.borders.is_none() { 0 } else { find_or_add(&mut borders, border_xml(&f.borders)) };
            let _ = write!(cell_xfs, "<xf numFmtId=\"{}\" fontId=\"{}\" fillId=\"{}\" borderId=\"{}\" xfId=\"0\"", num_id, font_id, fill_id, border_id);
            if num_id != 0 {
                cell_xfs.push_str(" applyNumberFormat=\"1\"");
            }
            if font_id != 0 {
                cell_xfs.push_str(" applyFont=\"1\"");
            }
            if fill_id != 0 {
                cell_xfs.push_str(" applyFill=\"1\"");
            }
            if border_id != 0 {
                cell_xfs.push_str(" applyBorder=\"1\"");
            }
            let align = alignment_xml(f);
            if !align.is_empty() {
                cell_xfs.push_str(" applyAlignment=\"1\"");
            }
            if lock != 0 {
                cell_xfs.push_str(" applyProtection=\"1\"");
            }
            if align.is_empty() && lock == 0 {
                cell_xfs.push_str("/>");
                continue;
            }
            cell_xfs.push('>');
            cell_xfs.push_str(&align);
            if lock != 0 {
                cell_xfs.push_str("<protection");
                if lock & 1 != 0 {
                    cell_xfs.push_str(" locked=\"0\"");
                }
                if lock & 2 != 0 {
                    cell_xfs.push_str(" hidden=\"1\"");
                }
                cell_xfs.push_str("/>");
            }
            cell_xfs.push_str("</xf>");
        }
        let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
        let _ = write!(out, "<styleSheet xmlns=\"{}\">", super::xlsx::MAIN_NS);
        if !num_fmts.is_empty() {
            let _ = write!(out, "<numFmts count=\"{}\">", num_fmts.len());
            for (id, code) in &num_fmts {
                let _ = write!(out, "<numFmt numFmtId=\"{}\" formatCode=\"{}\"/>", id, xml::attr(code));
            }
            out.push_str("</numFmts>");
        }
        let _ = write!(out, "<fonts count=\"{}\">{}</fonts>", fonts.len(), fonts.concat());
        let _ = write!(out, "<fills count=\"{}\">{}</fills>", fills.len(), fills.concat());
        let _ = write!(out, "<borders count=\"{}\">{}</borders>", borders.len(), borders.concat());
        out.push_str("<cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>");
        let _ = write!(out, "<cellXfs count=\"{}\">{}</cellXfs>", self.xfs.len(), cell_xfs);
        out.push_str("<cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles>");
        out.push_str(dxfs);
        out.push_str("</styleSheet>");
        out
    }
}

fn font_xml(f: &CellFormat) -> String {
    let mut out = String::from("<font>");
    if f.bold {
        out.push_str("<b/>");
    }
    if f.italic {
        out.push_str("<i/>");
    }
    if f.strike {
        out.push_str("<strike/>");
    }
    if f.underline {
        out.push_str("<u/>");
    }
    let _ = write!(out, "<sz val=\"{}\"/>", f64::from(f.font_size.unwrap_or(110)) / 10.0);
    match f.color {
        Some(c) => {
            let _ = write!(out, "<color rgb=\"{}\"/>", argb(c));
        }
        None => out.push_str("<color theme=\"1\"/>"),
    }
    let _ = write!(out, "<name val=\"{}\"/><family val=\"2\"/>", xml::attr(f.font_name.as_deref().unwrap_or("Calibri")));
    if f.font_name.is_none() {
        out.push_str("<scheme val=\"minor\"/>");
    }
    out.push_str("</font>");
    out
}

fn border_xml(b: &Borders) -> String {
    let side = |name: &str, e: &Edge| match e.style.xml() {
        None => format!("<{}/>", name),
        Some(style) => match e.color {
            Some(c) => format!("<{} style=\"{}\"><color rgb=\"{}\"/></{}>", name, style, argb(c), name),
            None => format!("<{} style=\"{}\"><color indexed=\"64\"/></{}>", name, style, name),
        },
    };
    format!("<border>{}{}{}{}<diagonal/></border>", side("left", &b.left), side("right", &b.right), side("top", &b.top), side("bottom", &b.bottom))
}

fn alignment_xml(f: &CellFormat) -> String {
    let mut attrs = String::new();
    if let Some(h) = f.h_align.xml() {
        let _ = write!(attrs, " horizontal=\"{}\"", h);
    }
    if let Some(v) = f.v_align.xml() {
        let _ = write!(attrs, " vertical=\"{}\"", v);
    }
    if f.wrap {
        attrs.push_str(" wrapText=\"1\"");
    }
    if f.indent > 0 {
        let _ = write!(attrs, " indent=\"{}\"", f.indent);
    }
    if attrs.is_empty() { String::new() } else { format!("<alignment{}/>", attrs) }
}

/// `<sheetViews>` with frozen panes, and the sheet's default sizes.
pub(crate) fn sheet_views_xml(layout: &SheetLayout, selected: bool) -> String {
    let sel = if selected { " tabSelected=\"1\"" } else { "" };
    let mut out = match layout.freeze {
        Some((x, y)) if x > 0 || y > 0 => {
            let pane = match (x > 0, y > 0) {
                (true, true) => "bottomRight",
                (false, true) => "bottomLeft",
                _ => "topRight",
            };
            let mut p = String::from("<pane");
            if x > 0 {
                let _ = write!(p, " xSplit=\"{}\"", x);
            }
            if y > 0 {
                let _ = write!(p, " ySplit=\"{}\"", y);
            }
            let _ = write!(p, " topLeftCell=\"{}\" activePane=\"{}\" state=\"frozen\"/>", cell_name(x, y), pane);
            format!("<sheetViews><sheetView workbookViewId=\"0\"{}>{}<selection pane=\"{}\"/></sheetView></sheetViews>", sel, p, pane)
        }
        _ => format!("<sheetViews><sheetView workbookViewId=\"0\"{}/></sheetViews>", sel),
    };
    match layout.default_col_width {
        Some(w) => {
            let _ = write!(out, "<sheetFormatPr defaultColWidth=\"{}\" defaultRowHeight=\"15\"/>", px_to_excel_width(w));
        }
        None => out.push_str("<sheetFormatPr defaultRowHeight=\"15\"/>"),
    }
    out
}

/// `<cols>`: widths and column formats, as runs of equal columns.
pub(crate) fn cols_xml(layout: &SheetLayout, formats: &SheetFormats, xf_of: &mut dyn FnMut(u32) -> u32) -> String {
    let keys: BTreeSet<u32> = layout.col_widths.keys().chain(formats.cols.keys()).copied().collect();
    if keys.is_empty() {
        return String::new();
    }
    let default_w = layout.default_col_width.unwrap_or(DEFAULT_COL_PX);
    let mut out = String::from("<cols>");
    let mut run: Option<(u32, u32, Option<f32>, u32)> = None;
    let flush = |out: &mut String, (c0, c1, w, xf): (u32, u32, Option<f32>, u32)| {
        let _ = write!(out, "<col min=\"{}\" max=\"{}\"", c0 + 1, c1 + 1);
        match w {
            Some(w) if w <= 0.0 => {
                let _ = write!(out, " width=\"0\" hidden=\"1\" customWidth=\"1\"");
            }
            Some(w) => {
                let _ = write!(out, " width=\"{}\" customWidth=\"1\"", px_to_excel_width(w));
            }
            None => {
                let _ = write!(out, " width=\"{}\"", px_to_excel_width(default_w));
            }
        }
        if xf != 0 {
            let _ = write!(out, " style=\"{}\"", xf);
        }
        out.push_str("/>");
    };
    for c in keys {
        let item = (layout.col_widths.get(&c).copied(), formats.cols.get(&c).map_or(0, |&s| xf_of(s)));
        run = match run {
            Some((c0, c1, w, xf)) if c1 + 1 == c && (w, xf) == item => Some((c0, c, w, xf)),
            Some(done) => {
                flush(&mut out, done);
                Some((c, c, item.0, item.1))
            }
            None => Some((c, c, item.0, item.1)),
        };
    }
    if let Some(done) = run {
        flush(&mut out, done);
    }
    out.push_str("</cols>");
    out
}

/// `<mergeCells>`.
pub(crate) fn merges_xml(layout: &SheetLayout) -> String {
    if layout.merges.is_empty() {
        return String::new();
    }
    let mut out = format!("<mergeCells count=\"{}\">", layout.merges.len());
    for b in &layout.merges {
        let _ = write!(out, "<mergeCell ref=\"{}:{}\"/>", cell_name(b.c0, b.r0), cell_name(b.c1, b.r1));
    }
    out.push_str("</mergeCells>");
    out
}

/// Attributes of a `<row>` for its height and format.
pub(crate) fn row_attrs(layout: &SheetLayout, formats: &SheetFormats, row: u32, xf_of: &mut dyn FnMut(u32) -> u32) -> String {
    let mut out = String::new();
    if let Some(&s) = formats.rows.get(&row) {
        let _ = write!(out, " s=\"{}\" customFormat=\"1\"", xf_of(s));
    }
    if let Some(&h) = layout.row_heights.get(&row) {
        let _ = write!(out, " ht=\"{}\" customHeight=\"1\"", px_to_pt(h));
    }
    out
}

/// A drawing part placing the sheet's pictures and charts, with its
/// relationships. `targets` gives each one's image or chart part (relative
/// to the drawing) and `first_id` numbers the shapes; returns (drawing
/// xml, rels xml).
pub(crate) fn drawing_xml(pictures: &[Picture], targets: &[String], first_id: u32) -> (String, String) {
    let emu = |px: f32| (f64::from(px) * EMU_PER_PX).round() as i64;
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<xdr:wsDr xmlns:xdr=\"http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing\" \
         xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">",
    );
    let mut rels = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    for (k, (p, target)) in pictures.iter().zip(targets).enumerate() {
        let rid = format!("rId{}", k + 1);
        let id = first_id + k as u32;
        if p.is_chart() {
            let _ = write!(rels, "<Relationship Id=\"{}\" Type=\"{}\" Target=\"{}\"/>", rid, super::xlsx_chart::CHART_REL, xml::attr(target));
            super::xlsx_chart::chart_anchor_xml(&mut out, p, id, &rid);
            continue;
        }
        let _ = write!(
            rels,
            "<Relationship Id=\"{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"{}\"/>",
            rid,
            xml::attr(target)
        );
        let (cx, cy) = (emu(p.size.0), emu(p.size.1));
        let _ = write!(
            out,
            "<xdr:oneCellAnchor><xdr:from><xdr:col>{}</xdr:col><xdr:colOff>{}</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>{}</xdr:rowOff></xdr:from>\
             <xdr:ext cx=\"{}\" cy=\"{}\"/><xdr:pic><xdr:nvPicPr><xdr:cNvPr id=\"{}\" name=\"{}\" descr=\"{}\"/><xdr:cNvPicPr><a:picLocks noChangeAspect=\"1\"/></xdr:cNvPicPr></xdr:nvPicPr>\
             <xdr:blipFill><a:blip r:embed=\"{}\"/><a:stretch><a:fillRect/></a:stretch></xdr:blipFill>\
             <xdr:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></xdr:spPr></xdr:pic><xdr:clientData/></xdr:oneCellAnchor>",
            p.anchor.0,
            emu(p.offset.0),
            p.anchor.1,
            emu(p.offset.1),
            cx,
            cy,
            id,
            xml::attr(&p.name),
            xml::attr(&p.description),
            rid,
            cx,
            cy
        );
    }
    out.push_str("</xdr:wsDr>");
    rels.push_str("</Relationships>");
    (out, rels)
}

/// Formatted cells without data still need a `<c>` (borders, fills on empty cells).
pub(crate) fn formatted_cells_sorted(formats: &SheetFormats) -> Vec<(u32, u32)> {
    let mut v: Vec<(u32, u32)> = formats.cells.keys().copied().collect();
    v.sort_unstable_by_key(|&(c, r)| (r, c));
    v
}

/// Rows that need a `<row>` for their own sake (height or format), sorted.
pub(crate) fn rows_with_layout(layout: &SheetLayout, formats: &SheetFormats) -> BTreeMap<u32, ()> {
    layout.row_heights.keys().chain(formats.rows.keys()).map(|&r| (r, ())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tints_and_colors() {
        assert_eq!(apply_tint([0x44, 0x72, 0xC4], 0.0), [0x44, 0x72, 0xC4]);
        // Excel's "Blue, Accent 1, Lighter 80%" is D9E1F2; Excel rounds in
        // whole HSL steps, so allow a step or two.
        let close = |a: Rgb, b: Rgb| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 2);
        assert!(close(apply_tint([0x44, 0x72, 0xC4], 0.799_981_688_894_314_3), [0xD9, 0xE1, 0xF2]));
        assert!(close(apply_tint([0x44, 0x72, 0xC4], -0.249_977_111_117_893), [0x2F, 0x54, 0x96]));
        let theme: Vec<Rgb> = OFFICE_THEME.iter().map(|&v| rgb_of(v)).collect();
        let attrs = |k: &str, v: &str| vec![(k.to_string(), v.to_string())];
        assert_eq!(read_color(&attrs("rgb", "FFFF0000"), &theme), Some([255, 0, 0]));
        assert_eq!(read_color(&attrs("theme", "4"), &theme), Some([0x44, 0x72, 0xC4]));
        assert_eq!(read_color(&attrs("indexed", "10"), &theme), Some([255, 0, 0]));
        assert_eq!(read_color(&attrs("indexed", "64"), &theme), None);
    }

    #[test]
    fn styles_read_back() {
        let mut t = StyleTable::default();
        let fmt = CellFormat {
            num_fmt: Some("0.0%".into()),
            bold: true,
            color: Some([200, 0, 0]),
            fill: Some([255, 255, 0]),
            h_align: HAlign::Center,
            wrap: true,
            borders: Borders { bottom: Edge { style: LineStyle::Double, color: None }, ..Borders::default() },
            ..CellFormat::default()
        };
        let date = CellFormat { num_fmt: Some("yyyy-mm-dd".into()), ..CellFormat::default() };
        let (a, b) = (t.intern(fmt.clone()), t.intern(date.clone()));
        let mut xfs = XfTable::new();
        let (xa, xb, xl) = (xfs.id(a, 0), xfs.id(b, 0), xfs.id(a, 1));
        let xml = xfs.xml(&t, "");
        let back = read_styles(&xml, &[]);
        assert_eq!(back[xa as usize], fmt);
        assert_eq!(back[xb as usize], date);
        assert_eq!(back[xl as usize], fmt);
        assert_eq!(back[0], CellFormat::default());
    }

    #[test]
    fn drawings_read_back() {
        let png = {
            let mut v = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
            v.extend_from_slice(&40u32.to_be_bytes());
            v.extend_from_slice(&30u32.to_be_bytes());
            v
        };
        let mut p = Picture::from_bytes("Logo", png.clone(), (2, 5), 500.0).unwrap();
        p.offset = (3.0, 4.0);
        p.size = (80.0, 60.0);
        let (xml, rels) = drawing_xml(std::slice::from_ref(&p), &["../media/image1.png".to_string()], 2);
        assert!(rels.contains("../media/image1.png"));
        let (found, skipped) = read_drawing(&xml);
        assert_eq!(skipped, 0);
        let media: HashMap<String, Vec<u8>> = [("rId1".to_string(), png)].into();
        let placed = place_pictures(found, &media, &SheetLayout::default());
        assert_eq!(placed, vec![p]);
    }
}
