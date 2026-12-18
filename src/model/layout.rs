//! How cells look and where things sit: cell formats (number format, font,
//! fill, borders, alignment), column widths, row heights, merged cells,
//! frozen panes and pictures.
//!
//! Formats are stored once in the workbook's [`StyleTable`] and referred to
//! by id, as Excel does, so a sheet with a million formatted cells keeps one
//! small number per cell. Sizes are in screen pixels at 100% zoom; Excel's
//! own units (characters, points, EMUs) are converted when files are read
//! and written.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::formula::ast::Bounds;
use crate::model::address::{MAX_COL, MAX_ROW};
use crate::model::rules::Rgb;

// ------------------------------------------------------------------ formats

/// Horizontal alignment. `General` puts numbers right and text left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HAlign {
    #[default]
    General,
    Left,
    Center,
    Right,
    /// Excel's "Center Across Selection" and "Justify" read as centred / left.
    Justify,
}

impl HAlign {
    pub fn xml(self) -> Option<&'static str> {
        match self {
            HAlign::General => None,
            HAlign::Left => Some("left"),
            HAlign::Center => Some("center"),
            HAlign::Right => Some("right"),
            HAlign::Justify => Some("justify"),
        }
    }

    pub fn parse(s: &str) -> HAlign {
        match s {
            "left" | "fill" | "distributed" => HAlign::Left,
            "center" | "centerContinuous" => HAlign::Center,
            "right" => HAlign::Right,
            "justify" => HAlign::Justify,
            _ => HAlign::General,
        }
    }
}

/// Vertical alignment. Excel's default is the bottom of the cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum VAlign {
    Top,
    Center,
    #[default]
    Bottom,
}

impl VAlign {
    pub fn xml(self) -> Option<&'static str> {
        match self {
            VAlign::Top => Some("top"),
            VAlign::Center => Some("center"),
            VAlign::Bottom => None,
        }
    }

    pub fn parse(s: &str) -> VAlign {
        match s {
            "top" => VAlign::Top,
            "center" | "justify" | "distributed" => VAlign::Center,
            _ => VAlign::Bottom,
        }
    }
}

/// A border line's style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LineStyle {
    #[default]
    None,
    Thin,
    Medium,
    Thick,
    Dashed,
    Dotted,
    Double,
}

impl LineStyle {
    pub fn xml(self) -> Option<&'static str> {
        Some(match self {
            LineStyle::None => return None,
            LineStyle::Thin => "thin",
            LineStyle::Medium => "medium",
            LineStyle::Thick => "thick",
            LineStyle::Dashed => "dashed",
            LineStyle::Dotted => "dotted",
            LineStyle::Double => "double",
        })
    }

    pub fn parse(s: &str) -> LineStyle {
        match s {
            "" | "none" => LineStyle::None,
            "medium" | "mediumDashed" | "mediumDashDot" | "mediumDashDotDot" | "slantDashDot" => LineStyle::Medium,
            "thick" => LineStyle::Thick,
            "dashed" | "dashDot" | "dashDotDot" => LineStyle::Dashed,
            "dotted" | "hair" => LineStyle::Dotted,
            "double" => LineStyle::Double,
            _ => LineStyle::Thin,
        }
    }

    /// Line width on screen, in pixels.
    pub fn width(self) -> f32 {
        match self {
            LineStyle::None => 0.0,
            LineStyle::Medium | LineStyle::Double => 2.0,
            LineStyle::Thick => 3.0,
            _ => 1.0,
        }
    }
}

/// One side of a cell's border. `color: None` is automatic (black).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Edge {
    pub style: LineStyle,
    pub color: Option<Rgb>,
}

impl Edge {
    pub const THIN: Edge = Edge { style: LineStyle::Thin, color: None };

    pub fn is_none(&self) -> bool {
        self.style == LineStyle::None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Borders {
    pub left: Edge,
    pub right: Edge,
    pub top: Edge,
    pub bottom: Edge,
}

impl Borders {
    pub fn is_none(&self) -> bool {
        self.left.is_none() && self.right.is_none() && self.top.is_none() && self.bottom.is_none()
    }
}

/// Font size used when a format does not set one, in points.
pub const DEFAULT_FONT_POINTS: f32 = 11.0;

/// Everything about how one cell looks. The default is Excel's "Normal".
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct CellFormat {
    /// Excel number format code (`0.00`, `yyyy-mm-dd`, `$#,##0`…). `None` is General.
    pub num_fmt: Option<String>,
    /// Font family as written in the file (kept so files round-trip).
    pub font_name: Option<String>,
    /// Font size in tenths of a point (110 is 11 pt). `None` is the default.
    pub font_size: Option<u16>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// Text colour. `None` is automatic.
    pub color: Option<Rgb>,
    /// Solid background fill.
    pub fill: Option<Rgb>,
    pub h_align: HAlign,
    pub v_align: VAlign,
    pub wrap: bool,
    /// Indent level (each step is about three characters).
    pub indent: u8,
    pub borders: Borders,
}

impl CellFormat {
    pub fn is_default(&self) -> bool {
        *self == CellFormat::default()
    }

    /// Font size in points.
    pub fn points(&self) -> f32 {
        self.font_size.map_or(DEFAULT_FONT_POINTS, |t| f32::from(t) / 10.0)
    }

    /// The number format code, `General` when none is set.
    pub fn code(&self) -> &str {
        self.num_fmt.as_deref().unwrap_or("General")
    }
}

/// Every distinct format in a workbook, stored once. Id 0 is the default.
#[derive(Debug, Clone)]
pub struct StyleTable {
    list: Vec<Arc<CellFormat>>,
    index: HashMap<Arc<CellFormat>, u32>,
}

impl Default for StyleTable {
    fn default() -> Self {
        let normal = Arc::new(CellFormat::default());
        let mut index = HashMap::new();
        index.insert(normal.clone(), 0);
        StyleTable { list: vec![normal], index }
    }
}

impl StyleTable {
    /// The id of `format`, adding it if new.
    pub fn intern(&mut self, format: CellFormat) -> u32 {
        if let Some(&id) = self.index.get(&format) {
            return id;
        }
        let id = self.list.len() as u32;
        let rc = Arc::new(format);
        self.list.push(rc.clone());
        self.index.insert(rc, id);
        id
    }

    /// The format with this id (the default for an unknown id).
    pub fn get(&self, id: u32) -> &CellFormat {
        self.list.get(id as usize).unwrap_or(&self.list[0])
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.len() <= 1
    }
}

/// What a format is set on: one cell, a whole column or a whole row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FmtKey {
    Cell(u32, u32),
    Col(u32),
    Row(u32),
}

/// "No format of its own" (the cell shows its row's or column's). Unlike
/// style 0, which is the Normal style set explicitly, e.g. on a cell of a
/// formatted column whose formats were cleared.
pub const NO_STYLE: u32 = u32::MAX;

/// A sheet's formats, as style ids. A cell's own format wins over its
/// row's, and a row's over its column's (Excel's order).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SheetFormats {
    pub cells: HashMap<(u32, u32), u32>,
    pub cols: BTreeMap<u32, u32>,
    pub rows: BTreeMap<u32, u32>,
}

impl SheetFormats {
    /// The style id a cell shows.
    pub fn at(&self, col: u32, row: u32) -> u32 {
        if let Some(&id) = self.cells.get(&(col, row)) {
            return id;
        }
        self.inherited(col, row)
    }

    /// The style a cell gets from its row or column.
    pub fn inherited(&self, col: u32, row: u32) -> u32 {
        if let Some(&id) = self.rows.get(&row) {
            return id;
        }
        self.cols.get(&col).copied().unwrap_or(0)
    }

    /// The style id stored on exactly `key`, or [`NO_STYLE`].
    pub fn get(&self, key: FmtKey) -> u32 {
        let found = match key {
            FmtKey::Cell(c, r) => self.cells.get(&(c, r)),
            FmtKey::Col(c) => self.cols.get(&c),
            FmtKey::Row(r) => self.rows.get(&r),
        };
        found.copied().unwrap_or(NO_STYLE)
    }

    /// The style `key` shows now (what a change to it starts from).
    pub fn shown(&self, key: FmtKey) -> u32 {
        match key {
            FmtKey::Cell(c, r) => self.at(c, r),
            FmtKey::Col(c) => self.cols.get(&c).copied().unwrap_or(0),
            FmtKey::Row(r) => self.rows.get(&r).copied().unwrap_or(0),
        }
    }

    /// What to store on `key` so that it shows style `id`: nothing when it
    /// would inherit `id` anyway, else `id` itself.
    pub fn store_for(&self, key: FmtKey, id: u32) -> u32 {
        match key {
            FmtKey::Cell(c, r) if self.inherited(c, r) == id => NO_STYLE,
            FmtKey::Col(_) | FmtKey::Row(_) if id == 0 => NO_STYLE,
            _ => id,
        }
    }

    /// Store `id` on `key`; [`NO_STYLE`] removes the entry.
    pub fn set(&mut self, key: FmtKey, id: u32) {
        match key {
            FmtKey::Cell(c, r) if id == NO_STYLE => {
                self.cells.remove(&(c, r));
            }
            FmtKey::Cell(c, r) => {
                self.cells.insert((c, r), id);
            }
            FmtKey::Col(c) if id == NO_STYLE => {
                self.cols.remove(&c);
            }
            FmtKey::Col(c) => {
                self.cols.insert(c, id);
            }
            FmtKey::Row(r) if id == NO_STYLE => {
                self.rows.remove(&r);
            }
            FmtKey::Row(r) => {
                self.rows.insert(r, id);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty() && self.cols.is_empty() && self.rows.is_empty()
    }

    /// The keys a change of format over `b` must write. Full-height ranges
    /// set their columns, full-width ranges their rows; cells that would
    /// not follow (their own format, or a crossing row or column with its
    /// own format) are written one by one, as Excel does.
    pub fn keys_for(&self, b: Bounds) -> Vec<FmtKey> {
        let whole_cols = b.r0 == 0 && b.r1 >= MAX_ROW;
        let whole_rows = b.c0 == 0 && b.c1 >= MAX_COL;
        let (c1, r1) = (b.c1.min(MAX_COL), b.r1.min(MAX_ROW));
        let mut keys = Vec::new();
        let own_cells = self.cells.keys().filter(|&&(c, r)| c >= b.c0 && c <= c1 && r >= b.r0 && r <= r1).map(|&(c, r)| FmtKey::Cell(c, r));
        if whole_cols && whole_rows {
            keys.extend((0..=MAX_COL).map(FmtKey::Col));
            keys.extend(self.rows.keys().map(|&r| FmtKey::Row(r)));
            keys.extend(own_cells);
        } else if whole_cols {
            keys.extend((b.c0..=c1).map(FmtKey::Col));
            // Rows with their own format beat the column: write their cells.
            for &r in self.rows.keys() {
                keys.extend((b.c0..=c1).map(|c| FmtKey::Cell(c, r)));
            }
            keys.extend(own_cells);
        } else if whole_rows {
            keys.extend((b.r0..=r1).map(FmtKey::Row));
            // Keep what formatted columns give the cells they cross.
            for &c in self.cols.keys() {
                keys.extend((b.r0..=r1).map(|r| FmtKey::Cell(c, r)));
            }
            keys.extend(own_cells);
        } else {
            for r in b.r0..=r1 {
                for c in b.c0..=c1 {
                    keys.push(FmtKey::Cell(c, r));
                }
            }
        }
        keys.sort();
        keys.dedup();
        keys
    }
}

// ------------------------------------------------------------------ pictures

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageKind {
    Png,
    Jpeg,
    Gif,
    Bmp,
}

impl ImageKind {
    /// Recognise an image from its first bytes.
    pub fn sniff(data: &[u8]) -> Option<ImageKind> {
        if data.starts_with(&[0x89, b'P', b'N', b'G']) {
            Some(ImageKind::Png)
        } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(ImageKind::Jpeg)
        } else if data.starts_with(b"GIF8") {
            Some(ImageKind::Gif)
        } else if data.starts_with(b"BM") {
            Some(ImageKind::Bmp)
        } else {
            None
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            ImageKind::Png => "png",
            ImageKind::Jpeg => "jpeg",
            ImageKind::Gif => "gif",
            ImageKind::Bmp => "bmp",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            ImageKind::Png => "image/png",
            ImageKind::Jpeg => "image/jpeg",
            ImageKind::Gif => "image/gif",
            ImageKind::Bmp => "image/bmp",
        }
    }

    /// Pixel size read from the file header, without decoding the image.
    pub fn dimensions(self, d: &[u8]) -> Option<(u32, u32)> {
        let be16 = |i: usize| Some(u32::from(u16::from_be_bytes([*d.get(i)?, *d.get(i + 1)?])));
        let be32 = |i: usize| Some(u32::from_be_bytes(d.get(i..i + 4)?.try_into().ok()?));
        let le16 = |i: usize| Some(u32::from(u16::from_le_bytes([*d.get(i)?, *d.get(i + 1)?])));
        let le32 = |i: usize| Some(i32::from_le_bytes(d.get(i..i + 4)?.try_into().ok()?));
        match self {
            ImageKind::Png => Some((be32(16)?, be32(20)?)),
            ImageKind::Gif => Some((le16(6)?, le16(8)?)),
            ImageKind::Bmp => Some((le32(18)?.unsigned_abs(), le32(22)?.unsigned_abs())),
            ImageKind::Jpeg => {
                // Walk the segments to the frame header (SOF0–SOF15, not DHT/JPG/DAC).
                let mut i = 2;
                while i + 9 < d.len() {
                    if d[i] != 0xFF {
                        return None;
                    }
                    let marker = d[i + 1];
                    if marker == 0xFF {
                        i += 1;
                        continue;
                    }
                    let len = be16(i + 2)? as usize;
                    if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                        return Some((be16(i + 7)?, be16(i + 5)?));
                    }
                    i += 2 + len;
                }
                None
            }
        }
    }
}

/// A picture placed on a sheet. Its top-left corner is anchored to a cell
/// (plus an offset), so it moves with that cell.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    /// Name shown in Excel's selection pane ("Picture 1").
    pub name: String,
    /// Alternative text for screen readers.
    pub description: String,
    pub kind: ImageKind,
    /// The image file's bytes, shared between undo steps and copies.
    pub data: Arc<[u8]>,
    /// Top-left cell (col, row).
    pub anchor: (u32, u32),
    /// Offset from that cell's top-left corner, in pixels at 100%.
    pub offset: (f32, f32),
    /// Size in pixels at 100%.
    pub size: (f32, f32),
    /// Set when this is a chart rather than an image (`data` is then empty).
    pub chart: Option<Arc<crate::model::chart::ChartSpec>>,
}

impl Picture {
    /// A chart floating over the cells at `anchor`.
    pub fn chart(name: &str, spec: crate::model::chart::ChartSpec, anchor: (u32, u32)) -> Picture {
        Picture {
            name: name.to_string(),
            description: String::new(),
            kind: ImageKind::Png,
            data: Arc::from(Vec::new()),
            anchor,
            offset: (0.0, 0.0),
            size: (480.0, 288.0),
            chart: Some(Arc::new(spec)),
        }
    }

    pub fn is_chart(&self) -> bool {
        self.chart.is_some()
    }

    /// A picture from image bytes at its natural size (scaled down to fit
    /// `max` pixels), or why it cannot be used.
    pub fn from_bytes(name: &str, data: Vec<u8>, anchor: (u32, u32), max: f32) -> Result<Picture, String> {
        let kind = ImageKind::sniff(&data).ok_or("Only PNG, JPEG, GIF and BMP pictures can be inserted")?;
        let (w, h) = kind.dimensions(&data).filter(|&(w, h)| w > 0 && h > 0).ok_or("The picture file looks damaged")?;
        let (w, h) = (w as f32, h as f32);
        let scale = (max / w.max(h)).min(1.0);
        Ok(Picture {
            name: name.to_string(),
            description: String::new(),
            kind,
            data: data.into(),
            anchor,
            offset: (0.0, 0.0),
            size: ((w * scale).round().max(1.0), (h * scale).round().max(1.0)),
            chart: None,
        })
    }
}

// ------------------------------------------------------------------- layout

/// Column widths, row heights, merged cells, frozen panes, pictures, and
/// drawing objects kept from the file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SheetLayout {
    /// Columns with their own width, in pixels at 100%.
    pub col_widths: BTreeMap<u32, f32>,
    /// Rows with their own height, in pixels at 100%.
    pub row_heights: BTreeMap<u32, f32>,
    /// Width of the other columns, from the file (`None`: the app's default).
    pub default_col_width: Option<f32>,
    /// Merged areas, each shown as one cell (its top-left).
    pub merges: Vec<Bounds>,
    /// Frozen panes: how many columns and rows stay in view.
    pub freeze: Option<(u32, u32)>,
    pub pictures: Vec<Picture>,
    /// Charts, shapes and text boxes from the file, kept unchanged.
    pub objects: Option<std::sync::Arc<crate::model::kept::KeptObjects>>,
    /// The sheet's code name, which macros refer to (`Sheet1`).
    pub code_name: Option<String>,
}

impl SheetLayout {
    pub fn is_empty(&self) -> bool {
        *self == SheetLayout::default()
    }

    /// The merged area covering a cell, if any.
    pub fn merge_at(&self, col: u32, row: u32) -> Option<Bounds> {
        self.merges.iter().copied().find(|b| b.contains(col, row))
    }

    /// Merged areas that overlap `b`.
    pub fn merges_in(&self, b: &Bounds) -> impl Iterator<Item = &Bounds> {
        let b = *b;
        self.merges.iter().filter(move |m| m.c0 <= b.c1 && m.c1 >= b.c0 && m.r0 <= b.r1 && m.r1 >= b.r0)
    }

    /// A name for a new picture: "Picture N" with the first free N.
    pub fn next_chart_name(&self) -> String {
        let n = (1..).find(|n| !self.pictures.iter().any(|p| p.name == format!("Chart {}", n))).unwrap_or(1);
        format!("Chart {}", n)
    }

    pub fn next_picture_name(&self) -> String {
        let n = (1..).find(|n| !self.pictures.iter().any(|p| p.name == format!("Picture {}", n))).unwrap_or(1);
        format!("Picture {}", n)
    }
}

// -------------------------------------------------------------------- units

/// Width of a digit in Excel's default font (Calibri 11), in pixels.
const DIGIT_PX: f64 = 7.0;

/// A `<col width>` from an xlsx file (characters, padding included: the
/// default 8.43-character column is stored as 9.140625) → pixels.
pub fn excel_width_to_px(width: f64) -> f32 {
    (width.max(0.0) * DIGIT_PX).round() as f32
}

/// Pixels → `<col width>`, as Excel writes it (whole 1/256ths).
pub fn px_to_excel_width(px: f32) -> f64 {
    (f64::from(px.max(0.0)) / DIGIT_PX * 256.0).trunc() / 256.0
}

/// `<sheetFormatPr baseColWidth>` (characters, no padding) → the default
/// column width in pixels: plus 5 pixels of padding, rounded up to a
/// multiple of 8, as Excel does (8 characters → 64 pixels).
pub fn base_width_to_px(chars: f64) -> f32 {
    let px = chars.max(0.0) * DIGIT_PX + 5.0;
    ((px / 8.0).ceil() * 8.0) as f32
}

/// Points → pixels (96 dpi).
pub fn pt_to_px(pt: f64) -> f32 {
    (pt * 96.0 / 72.0) as f32
}

/// Pixels → points.
pub fn px_to_pt(px: f32) -> f64 {
    (f64::from(px) * 72.0 / 96.0 * 4.0).round() / 4.0
}

/// English Metric Units per pixel at 96 dpi.
pub const EMU_PER_PX: f64 = 9525.0;

// ----------------------------------------------------------- number formats

/// Excel's built-in number formats by id (ids not listed are General).
pub fn builtin_num_fmt(id: u32) -> Option<&'static str> {
    Some(match id {
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 => "$#,##0_);($#,##0)",
        6 => "$#,##0_);[Red]($#,##0)",
        7 => "$#,##0.00_);($#,##0.00)",
        8 => "$#,##0.00_);[Red]($#,##0.00)",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 => "m/d/yyyy",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 => "h:mm:ss",
        22 => "m/d/yyyy h:mm",
        37 => "#,##0_);(#,##0)",
        38 => "#,##0_);[Red](#,##0)",
        39 => "#,##0.00_);(#,##0.00)",
        40 => "#,##0.00_);[Red](#,##0.00)",
        41 => "_(* #,##0_);_(* (#,##0);_(* \"-\"_);_(@_)",
        42 => "_($* #,##0_);_($* (#,##0);_($* \"-\"_);_(@_)",
        43 => "_(* #,##0.00_);_(* (#,##0.00);_(* \"-\"??_);_(@_)",
        44 => "_($* #,##0.00_);_($* (#,##0.00);_($* \"-\"??_);_(@_)",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mm:ss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => return None,
    })
}

/// The built-in id of a format code, so files use Excel's own ids where they can.
pub fn builtin_num_fmt_id(code: &str) -> Option<u32> {
    if code.eq_ignore_ascii_case("general") {
        return Some(0);
    }
    (1..=49).find(|&id| builtin_num_fmt(id) == Some(code))
}

/// Does this format code show dates or times?
pub fn is_date_format(code: &str) -> bool {
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '"' => {
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    i += 1;
                }
            }
            // The next character is shown as is (or is padding).
            '\\' | '_' | '*' => i += 1,
            '[' => {
                let end = chars[i..].iter().position(|&c| c == ']').map_or(chars.len(), |p| i + p);
                let inner: String = chars[i + 1..end].iter().collect::<String>().to_ascii_lowercase();
                // [h], [mm], [ss]: elapsed time. Colours and conditions are not dates.
                if !inner.is_empty() && inner.chars().all(|c| matches!(c, 'h' | 'm' | 's')) {
                    return true;
                }
                i = end;
            }
            'y' | 'Y' | 'd' | 'D' | 'h' | 'H' | 's' | 'S' | 'm' | 'M' => return true,
            _ => {}
        }
        i += 1;
    }
    false
}

/// Format codes offered in the Number Format list, with their labels.
pub const NUMBER_FORMATS: &[(&str, &str)] = &[
    ("General", "General"),
    ("Number", "#,##0.00"),
    ("Currency", "$#,##0.00"),
    ("Accounting", "_($* #,##0.00_);_($* (#,##0.00);_($* \"-\"??_);_(@_)"),
    ("Short Date", "yyyy-mm-dd"),
    ("Long Date", "dddd, mmmm d, yyyy"),
    ("Time", "h:mm:ss AM/PM"),
    ("Percentage", "0.00%"),
    ("Fraction", "# ?/?"),
    ("Scientific", "0.00E+00"),
    ("Text", "@"),
];

/// Add or remove one decimal place in a number format code.
pub fn change_decimals(code: &str, more: bool) -> String {
    let base = if code.eq_ignore_ascii_case("general") { "0" } else { code };
    // Work on each section; skip quoted text.
    base.split(';')
        .map(|section| {
            let chars: Vec<char> = section.chars().collect();
            // The last run of digit placeholders that holds the number.
            let mut last_digit = None;
            let mut dot = None;
            let mut in_quote = false;
            for (i, &ch) in chars.iter().enumerate() {
                match ch {
                    '"' => in_quote = !in_quote,
                    '0' | '#' | '?' if !in_quote => last_digit = Some(i),
                    '.' if !in_quote && dot.is_none() => dot = Some(i),
                    'E' | 'e' if !in_quote => break,
                    _ => {}
                }
            }
            let Some(last) = last_digit else { return section.to_string() };
            let mut out: Vec<char> = chars.clone();
            match (more, dot) {
                (true, Some(_)) => out.insert(last + 1, '0'),
                (true, None) => {
                    out.insert(last + 1, '0');
                    out.insert(last + 1, '.');
                }
                (false, Some(d)) if last > d => {
                    out.remove(last);
                    if last == d + 1 {
                        out.remove(d);
                    }
                }
                (false, _) => {}
            }
            out.into_iter().collect()
        })
        .collect::<Vec<_>>()
        .join(";")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_match_excel() {
        assert_eq!(excel_width_to_px(9.140625), 64.0);
        assert_eq!(px_to_excel_width(64.0), 9.140625);
        assert_eq!(base_width_to_px(8.0), 64.0);
        for px in [20.0, 64.0, 100.0, 150.0, 333.0] {
            assert_eq!(excel_width_to_px(px_to_excel_width(px)), px);
        }
        assert_eq!(pt_to_px(15.0), 20.0);
        assert_eq!(px_to_pt(20.0), 15.0);
    }

    #[test]
    fn styles_are_stored_once() {
        let mut t = StyleTable::default();
        let bold = CellFormat { bold: true, ..CellFormat::default() };
        let a = t.intern(bold.clone());
        let b = t.intern(bold);
        assert_eq!(a, b);
        assert_eq!(t.intern(CellFormat::default()), 0);
        assert!(t.get(a).bold);
    }

    #[test]
    fn cell_beats_row_beats_column() {
        let mut f = SheetFormats::default();
        f.set(FmtKey::Col(1), 5);
        assert_eq!(f.at(1, 9), 5);
        f.set(FmtKey::Row(9), 6);
        assert_eq!(f.at(1, 9), 6);
        f.set(FmtKey::Cell(1, 9), 7);
        assert_eq!(f.at(1, 9), 7);
        // Normal set explicitly overrides the row.
        f.set(FmtKey::Cell(1, 9), 0);
        assert_eq!(f.at(1, 9), 0);
        assert_eq!(f.get(FmtKey::Cell(1, 9)), 0);
        f.set(FmtKey::Cell(1, 9), NO_STYLE);
        assert_eq!(f.at(1, 9), 6);
        assert_eq!(f.get(FmtKey::Cell(1, 9)), NO_STYLE);
        assert_eq!(f.store_for(FmtKey::Cell(1, 9), 6), NO_STYLE);
        assert_eq!(f.store_for(FmtKey::Cell(1, 9), 0), 0);
        assert_eq!(f.store_for(FmtKey::Cell(4, 4), 0), NO_STYLE);
    }

    #[test]
    fn whole_columns_write_crossing_rows() {
        let mut f = SheetFormats::default();
        f.set(FmtKey::Row(3), 2);
        f.set(FmtKey::Cell(0, 7), 4);
        let keys = f.keys_for(Bounds { c0: 0, r0: 0, c1: 1, r1: MAX_ROW });
        assert_eq!(keys, vec![FmtKey::Cell(0, 3), FmtKey::Cell(0, 7), FmtKey::Cell(1, 3), FmtKey::Col(0), FmtKey::Col(1)]);
        let small = f.keys_for(Bounds { c0: 2, r0: 2, c1: 3, r1: 2 });
        assert_eq!(small.len(), 2);
    }

    #[test]
    fn decimals() {
        assert_eq!(change_decimals("General", true), "0.0");
        assert_eq!(change_decimals("0", true), "0.0");
        assert_eq!(change_decimals("0.00", false), "0.0");
        assert_eq!(change_decimals("0.0", false), "0");
        assert_eq!(change_decimals("0.00%", true), "0.000%");
        assert_eq!(change_decimals("$#,##0.00", false), "$#,##0.0");
        assert_eq!(change_decimals("#,##0", true), "#,##0.0");
    }

    #[test]
    fn date_codes() {
        assert!(is_date_format("yyyy-mm-dd"));
        assert!(is_date_format("[h]:mm:ss"));
        assert!(is_date_format("h:mm AM/PM"));
        assert!(!is_date_format("0.00%"));
        assert!(!is_date_format("\"days\" 0"));
        assert!(!is_date_format("[Red]0.00"));
        assert!(!is_date_format("General"));
        assert!(!is_date_format("[Magenta]0.0"));
        assert!(!is_date_format("_($* #,##0.00_)"));
        assert!(is_date_format("[mm]:ss"));
    }

    #[test]
    fn image_sizes_from_headers() {
        let mut png = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        png.extend_from_slice(&300u32.to_be_bytes());
        png.extend_from_slice(&200u32.to_be_bytes());
        assert_eq!(ImageKind::sniff(&png), Some(ImageKind::Png));
        assert_eq!(ImageKind::Png.dimensions(&png), Some((300, 200)));
        let p = Picture::from_bytes("Picture 1", png, (1, 2), 150.0).unwrap();
        assert_eq!(p.size, (150.0, 100.0));
        let gif = b"GIF89a\x40\x00\x20\x00".to_vec();
        assert_eq!(ImageKind::Gif.dimensions(&gif), Some((64, 32)));
        assert!(Picture::from_bytes("x", b"not an image".to_vec(), (0, 0), 100.0).is_err());
    }
}
