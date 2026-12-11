//! Vector icons for the ribbon, menus and window chrome, drawn with egui
//! shapes so they never depend on which glyphs a font happens to have.
//! Every icon is drawn in a 16×16 box and scaled to the rect it is given.

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    // files
    New,
    Open,
    Save,
    SaveAs,
    Export,
    Close,
    Info,
    Home,
    Options,
    Back,
    Location,
    Recent,
    // edit
    Undo,
    Redo,
    Paste,
    Cut,
    Copy,
    Clear,
    AutoSum,
    Fill,
    FillDown,
    FillRight,
    SelectAll,
    Find,
    Replace,
    GoTo,
    // data
    SortAsc,
    SortDesc,
    Sort,
    Filter,
    FilterClear,
    Reapply,
    Dedupe,
    TextColumns,
    FlashFill,
    Validation,
    CondFormat,
    Table,
    Pivot,
    Goal,
    Refresh,
    // review
    Note,
    NoteDelete,
    Prev,
    Next,
    TracePrecedents,
    TraceDependents,
    RemoveArrows,
    ErrorCheck,
    Evaluate,
    Circular,
    Lock,
    Unlock,
    Shield,
    Snapshot,
    Compare,
    Report,
    // view
    Gridlines,
    Headings,
    FormulaBar,
    ShowFormulas,
    ZoomIn,
    ZoomOut,
    Zoom,
    Zoom100,
    ZoomSelection,
    FitColumn,
    ResetWidths,
    HideRows,
    UnhideRows,
    Theme,
    Sun,
    Moon,
    Fullscreen,
    Collapse,
    // insert / formulas
    Function,
    Names,
    DefineName,
    Sheet,
    SheetDuplicate,
    Rename,
    Delete,
    Insert,
    Format,
    TabColor,
    Financial,
    Logical,
    Text,
    DateTime,
    Lookup,
    MathTrig,
    Statistical,
    Engineering,
    // cell formats
    Bold,
    Italic,
    Underline,
    Strike,
    AlignLeft,
    AlignCenter,
    AlignRight,
    AlignTop,
    AlignMiddle,
    AlignBottom,
    Wrap,
    Merge,
    IndentMore,
    IndentLess,
    FontColor,
    FillColor,
    Borders,
    Percent,
    Comma,
    Currency,
    DecimalMore,
    DecimalLess,
    FontBigger,
    FontSmaller,
    Brush,
    Picture,
    Chart,
    Script,
    Freeze,
    InsertRows,
    InsertCols,
    DeleteRows,
    DeleteCols,
    // help
    Keyboard,
    Help,
    // chrome
    Search,
    Check,
    Cross,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    Minimize,
    Maximize,
    Restore,
    WinClose,
    Plus,
    Blank,
}

/// Colours an icon is drawn with.
#[derive(Clone, Copy)]
pub struct Ink {
    pub fg: Color32,
    pub paper: Color32,
    pub green: Color32,
    pub blue: Color32,
    pub red: Color32,
    pub amber: Color32,
}

impl Ink {
    /// Every part in one colour (title bar, disabled buttons).
    pub fn mono(fg: Color32, paper: Color32) -> Ink {
        Ink { fg, paper, green: fg, blue: fg, red: fg, amber: fg }
    }

    pub fn faded(self, f: f32) -> Ink {
        Ink {
            fg: self.fg.gamma_multiply(f),
            paper: self.paper,
            green: self.green.gamma_multiply(f),
            blue: self.blue.gamma_multiply(f),
            red: self.red.gamma_multiply(f),
            amber: self.amber.gamma_multiply(f),
        }
    }
}

struct Pen<'a> {
    p: &'a Painter,
    o: Pos2,
    s: f32,
    w: f32,
}

impl Pen<'_> {
    fn pt(&self, x: f32, y: f32) -> Pos2 {
        self.o + Vec2::new(x, y) * self.s
    }
    fn stroke(&self, c: Color32) -> Stroke {
        Stroke::new(self.w, c)
    }
    fn line(&self, pts: &[(f32, f32)], c: Color32) {
        let pts: Vec<Pos2> = pts.iter().map(|&(x, y)| self.pt(x, y)).collect();
        self.p.add(Shape::line(pts, self.stroke(c)));
    }
    fn thick(&self, pts: &[(f32, f32)], c: Color32, w: f32) {
        let pts: Vec<Pos2> = pts.iter().map(|&(x, y)| self.pt(x, y)).collect();
        self.p.add(Shape::line(pts, Stroke::new(w * self.s, c)));
    }
    fn closed(&self, pts: &[(f32, f32)], c: Color32) {
        let pts: Vec<Pos2> = pts.iter().map(|&(x, y)| self.pt(x, y)).collect();
        self.p.add(Shape::closed_line(pts, self.stroke(c)));
    }
    /// A filled convex polygon.
    fn poly(&self, pts: &[(f32, f32)], fill: Color32) {
        let pts: Vec<Pos2> = pts.iter().map(|&(x, y)| self.pt(x, y)).collect();
        self.p.add(Shape::convex_polygon(pts, fill, Stroke::NONE));
    }
    fn r(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(self.pt(x, y), Vec2::new(w, h) * self.s)
    }
    fn fill(&self, x: f32, y: f32, w: f32, h: f32, c: Color32) {
        self.p.rect_filled(self.r(x, y, w, h), 0.0, c);
    }
    fn rfill(&self, x: f32, y: f32, w: f32, h: f32, round: f32, c: Color32) {
        self.p.rect_filled(self.r(x, y, w, h), CornerRadius::same((round * self.s) as u8), c);
    }
    fn frame(&self, x: f32, y: f32, w: f32, h: f32, c: Color32) {
        self.p.rect_stroke(self.r(x, y, w, h), 0.0, self.stroke(c), StrokeKind::Middle);
    }
    fn rframe(&self, x: f32, y: f32, w: f32, h: f32, round: f32, c: Color32) {
        self.p.rect_stroke(self.r(x, y, w, h), CornerRadius::same((round * self.s) as u8), self.stroke(c), StrokeKind::Middle);
    }
    /// A paper box: filled with the paper colour and outlined.
    fn sheet(&self, x: f32, y: f32, w: f32, h: f32, ink: &Ink) {
        self.fill(x, y, w, h, ink.paper);
        self.frame(x, y, w, h, ink.fg);
    }
    fn circle(&self, x: f32, y: f32, r: f32, c: Color32) {
        self.p.circle_stroke(self.pt(x, y), r * self.s, self.stroke(c));
    }
    fn disc(&self, x: f32, y: f32, r: f32, c: Color32) {
        self.p.circle_filled(self.pt(x, y), r * self.s, c);
    }
    fn arc(&self, x: f32, y: f32, r: f32, from: f32, to: f32, c: Color32) {
        let n = 16;
        let pts: Vec<Pos2> = (0..=n)
            .map(|i| {
                let a = (from + (to - from) * i as f32 / n as f32).to_radians();
                self.pt(x + r * a.cos(), y + r * a.sin())
            })
            .collect();
        self.p.add(Shape::line(pts, self.stroke(c)));
    }
    /// A line ending in an arrow head.
    fn arrow(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: Color32) {
        self.line(&[(x0, y0), (x1, y1)], c);
        self.head(x0, y0, x1, y1, c);
    }
    fn head(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: Color32) {
        let d = Vec2::new(x1 - x0, y1 - y0).normalized();
        let n = Vec2::new(-d.y, d.x);
        let k = 2.6;
        let a = (x1 - d.x * k + n.x * k * 0.8, y1 - d.y * k + n.y * k * 0.8);
        let b = (x1 - d.x * k - n.x * k * 0.8, y1 - d.y * k - n.y * k * 0.8);
        self.poly(&[(x1 + d.x * 0.6, y1 + d.y * 0.6), a, b], c);
    }
    fn text(&self, x: f32, y: f32, t: &str, size: f32, c: Color32) {
        self.p.text(self.pt(x, y), Align2::CENTER_CENTER, t, FontId::proportional(size * self.s), c);
    }
    fn bold(&self, x: f32, y: f32, t: &str, size: f32, c: Color32) {
        self.text(x, y, t, size, c);
        self.p.text(self.pt(x, y) + Vec2::new(0.45 * self.s.max(1.0), 0.0), Align2::CENTER_CENTER, t, FontId::proportional(size * self.s), c);
    }
    /// A small spreadsheet: a grid of cells.
    #[allow(clippy::too_many_arguments)]
    fn grid(&self, x: f32, y: f32, w: f32, h: f32, cols: u32, rows: u32, ink: &Ink) {
        self.sheet(x, y, w, h, ink);
        for i in 1..cols {
            let gx = x + w * i as f32 / cols as f32;
            self.line(&[(gx, y), (gx, y + h)], ink.fg.gamma_multiply(0.55));
        }
        for i in 1..rows {
            let gy = y + h * i as f32 / rows as f32;
            self.line(&[(x, gy), (x + w, gy)], ink.fg.gamma_multiply(0.55));
        }
    }
    fn magnifier(&self, x: f32, y: f32, r: f32, c: Color32) {
        self.circle(x, y, r, c);
        let k = r * 0.72;
        self.thick(&[(x + k, y + k), (x + k + r * 0.9, y + k + r * 0.9)], c, 1.8);
    }
    fn page(&self, x: f32, y: f32, w: f32, h: f32, ink: &Ink) {
        // A page with a folded corner.
        let f = 3.0;
        self.poly(&[(x, y), (x + w - f, y), (x + w, y + f), (x + w, y + h), (x, y + h)], ink.paper);
        self.closed(&[(x, y), (x + w - f, y), (x + w, y + f), (x + w, y + h), (x, y + h)], ink.fg);
        self.line(&[(x + w - f, y), (x + w - f, y + f), (x + w, y + f)], ink.fg);
    }
    fn lock(&self, x: f32, y: f32, open: bool, ink: &Ink) {
        if open {
            self.arc(x + 4.0, y + 4.0, 2.6, 180.0, 340.0, ink.fg);
        } else {
            self.arc(x + 4.0, y + 4.0, 2.6, 180.0, 360.0, ink.fg);
            self.line(&[(x + 6.6, y + 4.0), (x + 6.6, y + 6.0)], ink.fg);
        }
        self.line(&[(x + 1.4, y + 4.0), (x + 1.4, y + 6.0)], ink.fg);
        self.rfill(x, y + 6.0, 8.0, 6.5, 1.0, ink.amber);
        self.disc(x + 4.0, y + 9.0, 0.9, ink.paper);
    }
    fn cycle(&self, x: f32, y: f32, r: f32, c: Color32) {
        self.arc(x, y, r, 200.0, 340.0, c);
        self.head(x + r * 0.7, y - r * 0.85, x + r * 0.94, y - r * 0.34, c);
        self.arc(x, y, r, 20.0, 160.0, c);
        self.head(x - r * 0.7, y + r * 0.85, x - r * 0.94, y + r * 0.34, c);
    }
    fn eye(&self, x: f32, y: f32, ink: &Ink) {
        self.arc(x, y + 4.0, 6.5, 218.0, 322.0, ink.fg);
        self.arc(x, y - 4.0, 6.5, 38.0, 142.0, ink.fg);
        self.disc(x, y, 1.8, ink.blue);
    }
    fn note(&self, x: f32, y: f32, ink: &Ink) {
        self.poly(&[(x, y), (x + 11.0, y), (x + 11.0, y + 7.0), (x + 7.0, y + 11.0), (x, y + 11.0)], ink.amber.gamma_multiply(0.35));
        self.closed(&[(x, y), (x + 11.0, y), (x + 11.0, y + 7.0), (x + 7.0, y + 11.0), (x, y + 11.0)], ink.fg);
        self.line(&[(x + 2.5, y + 3.5), (x + 8.5, y + 3.5)], ink.fg);
        self.line(&[(x + 2.5, y + 6.0), (x + 6.5, y + 6.0)], ink.fg);
    }
}

/// Draw `icon` filling `rect` (which should be square).
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, ink: Ink) {
    let size = rect.width().min(rect.height());
    let s = size / 16.0;
    let o = rect.center() - Vec2::splat(size / 2.0);
    let w = (1.15 * s).clamp(1.0, 2.4);
    let p = Pen { p: painter, o, s, w };
    let i = &ink;
    let (fg, g, b, red, am) = (i.fg, i.green, i.blue, i.red, i.amber);
    match icon {
        Icon::Blank => {}
        Icon::New => {
            p.page(3.0, 1.5, 10.0, 13.0, i);
            p.line(&[(10.5, 10.0), (10.5, 15.0)], g);
            p.line(&[(8.0, 12.5), (13.0, 12.5)], g);
        }
        Icon::Open => {
            p.poly(&[(1.0, 4.0), (6.0, 4.0), (7.5, 5.5), (14.0, 5.5), (14.0, 13.0), (1.0, 13.0)], am.gamma_multiply(0.45));
            p.closed(&[(1.0, 3.0), (6.0, 3.0), (7.5, 4.5), (14.0, 4.5), (14.0, 13.0), (1.0, 13.0)], fg);
            p.poly(&[(3.0, 7.0), (15.5, 7.0), (14.0, 13.0), (1.0, 13.0)], am);
        }
        Icon::Save | Icon::SaveAs => {
            p.rfill(2.0, 2.0, 12.0, 12.0, 1.5, b);
            p.fill(4.5, 2.0, 7.0, 4.5, i.paper);
            p.fill(9.0, 2.8, 1.5, 2.8, b);
            p.fill(4.0, 8.5, 8.0, 5.5, i.paper);
            p.line(&[(5.5, 10.5), (10.5, 10.5)], fg);
            p.line(&[(5.5, 12.3), (10.5, 12.3)], fg);
            if icon == Icon::SaveAs {
                p.thick(&[(9.0, 15.0), (15.0, 9.0)], am, 2.2);
                p.poly(&[(8.2, 15.8), (8.8, 13.9), (10.1, 15.2)], fg);
            }
        }
        Icon::Export => {
            p.line(&[(9.0, 3.0), (2.0, 3.0), (2.0, 14.0), (13.0, 14.0), (13.0, 9.0)], fg);
            p.arrow(6.0, 10.0, 14.0, 2.0, g);
            p.line(&[(10.0, 2.0), (14.0, 2.0), (14.0, 6.0)], g);
        }
        Icon::Close => {
            p.page(2.5, 1.5, 10.0, 13.0, i);
            p.line(&[(9.5, 9.5), (14.5, 14.5)], red);
            p.line(&[(14.5, 9.5), (9.5, 14.5)], red);
        }
        Icon::Info => {
            p.circle(8.0, 8.0, 6.5, b);
            p.disc(8.0, 4.8, 1.0, b);
            p.thick(&[(8.0, 7.2), (8.0, 11.8)], b, 1.8);
        }
        Icon::Home => {
            p.closed(&[(2.5, 7.5), (8.0, 2.5), (13.5, 7.5), (13.5, 14.0), (2.5, 14.0)], fg);
            p.fill(6.5, 9.5, 3.0, 4.5, g);
        }
        Icon::Options | Icon::Engineering => {
            let c = if icon == Icon::Engineering { b } else { fg };
            for k in 0..8 {
                let a = (k as f32 * 45.0).to_radians();
                p.thick(&[(8.0 + 4.6 * a.cos(), 8.0 + 4.6 * a.sin()), (8.0 + 6.8 * a.cos(), 8.0 + 6.8 * a.sin())], c, 2.2);
            }
            p.circle(8.0, 8.0, 4.4, c);
            p.circle(8.0, 8.0, 1.8, c);
        }
        Icon::Back => {
            p.circle(8.0, 8.0, 7.0, fg);
            p.arrow(12.0, 8.0, 4.0, 8.0, fg);
        }
        Icon::Location => {
            p.closed(&[(1.0, 3.0), (6.0, 3.0), (7.5, 4.5), (14.0, 4.5), (14.0, 13.0), (1.0, 13.0)], fg);
            p.arrow(5.0, 11.0, 11.0, 7.0, g);
        }
        Icon::Recent | Icon::Snapshot | Icon::DateTime => {
            p.circle(8.0, 8.0, 6.5, if icon == Icon::DateTime { b } else { fg });
            p.line(&[(8.0, 4.0), (8.0, 8.0), (11.0, 10.0)], if icon == Icon::Snapshot { g } else { fg });
            if icon == Icon::Snapshot {
                p.head(4.0, 1.0, 1.2, 4.2, g);
            }
        }
        Icon::Undo => {
            p.line(&[(4.5, 5.5), (10.0, 5.5)], b);
            p.arc(10.0, 9.25, 3.75, 270.0, 450.0, b);
            p.line(&[(10.0, 13.0), (6.0, 13.0)], b);
            p.head(6.0, 5.5, 2.5, 5.5, b);
        }
        Icon::Redo => {
            p.line(&[(11.5, 5.5), (6.0, 5.5)], b);
            p.arc(6.0, 9.25, 3.75, 270.0, 90.0, b);
            p.line(&[(6.0, 13.0), (10.0, 13.0)], b);
            p.head(10.0, 5.5, 13.5, 5.5, b);
        }
        Icon::Paste => {
            p.rfill(2.0, 3.0, 10.0, 12.0, 1.5, am.gamma_multiply(0.8));
            p.rframe(2.0, 3.0, 10.0, 12.0, 1.5, fg);
            p.rfill(4.5, 1.5, 5.0, 3.0, 1.0, fg);
            p.page(7.0, 7.0, 7.5, 8.5, i);
            p.line(&[(8.5, 10.5), (13.0, 10.5)], fg);
            p.line(&[(8.5, 12.5), (12.0, 12.5)], fg);
        }
        Icon::Cut => {
            p.circle(4.5, 12.0, 2.2, b);
            p.circle(11.5, 12.0, 2.2, b);
            p.line(&[(5.8, 10.2), (11.0, 2.0)], fg);
            p.line(&[(10.2, 10.2), (5.0, 2.0)], fg);
        }
        Icon::Copy => {
            p.page(2.0, 1.5, 8.5, 10.0, i);
            p.page(5.5, 4.5, 8.5, 10.0, i);
            p.line(&[(7.5, 9.0), (12.0, 9.0)], b);
            p.line(&[(7.5, 11.5), (12.0, 11.5)], b);
        }
        Icon::Clear => {
            p.poly(&[(6.0, 3.0), (14.0, 9.0), (10.5, 13.5), (2.5, 7.5)], red.gamma_multiply(0.8));
            p.closed(&[(6.0, 3.0), (14.0, 9.0), (10.5, 13.5), (2.5, 7.5)], fg);
            p.line(&[(4.3, 5.0), (12.3, 11.0)], i.paper);
            p.line(&[(6.0, 14.5), (14.5, 14.5)], fg);
        }
        Icon::AutoSum => {
            p.thick(&[(12.5, 3.5), (12.5, 2.0), (3.0, 2.0), (8.5, 8.0), (3.0, 14.0), (12.5, 14.0), (12.5, 12.5)], fg, 1.6);
        }
        Icon::Fill | Icon::FillDown => {
            p.grid(2.0, 1.5, 12.0, 13.0, 1, 3, i);
            p.fill(2.6, 2.1, 10.8, 3.5, g.gamma_multiply(0.5));
            p.arrow(8.0, 6.0, 8.0, 13.5, b);
        }
        Icon::FillRight => {
            p.grid(1.5, 2.0, 13.0, 12.0, 3, 1, i);
            p.fill(2.1, 2.6, 3.5, 10.8, g.gamma_multiply(0.5));
            p.arrow(6.0, 8.0, 13.5, 8.0, b);
        }
        Icon::SelectAll => {
            p.grid(1.5, 1.5, 13.0, 13.0, 3, 3, i);
            p.fill(1.5, 1.5, 13.0, 13.0, g.gamma_multiply(0.25));
            p.frame(1.5, 1.5, 13.0, 13.0, g);
        }
        Icon::Find | Icon::Search => {
            p.magnifier(6.5, 6.5, 4.5, if icon == Icon::Find { b } else { fg });
        }
        Icon::Replace => {
            p.text(4.5, 5.0, "ab", 7.5, fg);
            p.text(11.0, 12.0, "ac", 7.5, b);
            p.arc(8.0, 8.0, 5.5, 200.0, 290.0, g);
            p.head(2.9, 6.4, 2.9, 9.4, g);
        }
        Icon::GoTo => {
            p.circle(8.0, 8.0, 6.0, fg);
            p.circle(8.0, 8.0, 3.0, red);
            p.disc(8.0, 8.0, 1.0, red);
            p.arrow(15.0, 1.0, 9.5, 6.5, b);
        }
        Icon::SortAsc | Icon::SortDesc => {
            let (top, bottom) = if icon == Icon::SortAsc { ("A", "Z") } else { ("Z", "A") };
            p.bold(4.5, 4.2, top, 7.0, b);
            p.bold(4.5, 11.8, bottom, 7.0, fg);
            p.arrow(12.0, 2.0, 12.0, 14.5, fg);
        }
        Icon::Sort => {
            p.grid(1.5, 1.5, 9.0, 13.0, 1, 4, i);
            p.arrow(13.0, 2.0, 13.0, 14.5, b);
            p.fill(2.1, 2.1, 7.8, 2.6, g.gamma_multiply(0.6));
        }
        Icon::Filter | Icon::FilterClear => {
            p.poly(&[(1.5, 2.0), (14.5, 2.0), (9.5, 8.0), (6.5, 8.0)], b.gamma_multiply(0.55));
            p.closed(&[(1.5, 2.0), (14.5, 2.0), (9.5, 8.0), (9.5, 13.0), (6.5, 14.5), (6.5, 8.0)], fg);
            if icon == Icon::FilterClear {
                p.thick(&[(10.5, 10.0), (15.0, 14.5)], red, 1.6);
                p.thick(&[(15.0, 10.0), (10.5, 14.5)], red, 1.6);
            }
        }
        Icon::Reapply | Icon::Refresh => {
            p.cycle(8.0, 8.0, 5.5, if icon == Icon::Refresh { g } else { b });
        }
        Icon::Dedupe => {
            p.grid(1.5, 2.0, 10.0, 12.0, 1, 3, i);
            p.fill(2.1, 2.6, 8.8, 2.8, b.gamma_multiply(0.5));
            p.fill(2.1, 6.6, 8.8, 2.8, b.gamma_multiply(0.5));
            p.thick(&[(10.5, 9.0), (15.0, 13.5)], red, 1.7);
            p.thick(&[(15.0, 9.0), (10.5, 13.5)], red, 1.7);
        }
        Icon::TextColumns => {
            p.sheet(1.5, 2.0, 5.0, 12.0, i);
            p.sheet(9.5, 2.0, 5.0, 12.0, i);
            p.line(&[(2.8, 5.0), (5.2, 5.0)], b);
            p.line(&[(10.8, 5.0), (13.2, 5.0)], b);
            p.line(&[(2.8, 8.0), (5.2, 8.0)], b);
            p.line(&[(10.8, 8.0), (13.2, 8.0)], b);
            p.thick(&[(8.0, 1.0), (8.0, 15.0)], g, 1.4);
        }
        Icon::FlashFill => {
            p.poly(&[(9.5, 0.8), (3.0, 9.0), (8.0, 9.0)], am);
            p.poly(&[(8.0, 7.0), (13.0, 7.0), (6.5, 15.2)], am);
            p.closed(&[(9.5, 0.8), (3.0, 9.0), (7.5, 9.0), (6.5, 15.2), (13.0, 7.0), (8.5, 7.0)], fg);
        }
        Icon::Validation => {
            p.sheet(1.5, 3.0, 13.0, 10.0, i);
            p.thick(&[(4.5, 8.0), (7.0, 10.5), (12.0, 5.0)], g, 1.8);
            p.disc(13.5, 12.5, 2.5, red);
            p.line(&[(13.5, 11.2), (13.5, 12.6)], i.paper);
        }
        Icon::CondFormat => {
            p.grid(1.5, 1.5, 13.0, 13.0, 2, 4, i);
            let h = 13.0 / 4.0;
            p.fill(2.1, 1.5 + 0.6, 5.9, h - 1.0, red.gamma_multiply(0.75));
            p.fill(2.1, 1.5 + h + 0.4, 5.9, h - 0.8, am.gamma_multiply(0.8));
            p.fill(2.1, 1.5 + 2.0 * h + 0.4, 5.9, h - 0.8, g.gamma_multiply(0.7));
            p.fill(8.6, 1.5 + 0.6, 4.5, h - 1.0, b.gamma_multiply(0.7));
            p.fill(8.6, 1.5 + h + 0.4, 2.8, h - 0.8, b.gamma_multiply(0.7));
            p.fill(8.6, 1.5 + 2.0 * h + 0.4, 5.3, h - 0.8, b.gamma_multiply(0.7));
        }
        Icon::Table => {
            p.grid(1.5, 2.0, 13.0, 12.0, 3, 4, i);
            p.fill(1.5, 2.0, 13.0, 3.0, g);
            p.fill(2.0, 8.0, 12.0, 3.0, g.gamma_multiply(0.25));
        }
        Icon::Pivot => {
            p.grid(1.5, 1.5, 13.0, 13.0, 3, 3, i);
            p.fill(1.5, 1.5, 13.0, 13.0 / 3.0, b.gamma_multiply(0.45));
            p.fill(1.5, 1.5, 13.0 / 3.0, 13.0, g.gamma_multiply(0.45));
            p.frame(1.5, 1.5, 13.0, 13.0, fg);
        }
        Icon::Goal => {
            p.circle(8.0, 8.0, 6.5, red);
            p.circle(8.0, 8.0, 4.0, red);
            p.disc(8.0, 8.0, 1.6, red);
            p.arrow(15.5, 0.5, 8.8, 7.2, fg);
        }
        Icon::Note | Icon::NoteDelete => {
            p.note(2.0, 2.5, i);
            if icon == Icon::NoteDelete {
                p.thick(&[(10.0, 10.0), (15.0, 15.0)], red, 1.7);
                p.thick(&[(15.0, 10.0), (10.0, 15.0)], red, 1.7);
            } else {
                p.thick(&[(12.5, 10.0), (12.5, 15.5)], g, 1.6);
                p.thick(&[(9.75, 12.75), (15.25, 12.75)], g, 1.6);
            }
        }
        Icon::Prev | Icon::ChevronLeft => {
            p.thick(&[(10.0, 3.0), (5.0, 8.0), (10.0, 13.0)], fg, 1.6);
        }
        Icon::Next | Icon::ChevronRight => {
            p.thick(&[(6.0, 3.0), (11.0, 8.0), (6.0, 13.0)], fg, 1.6);
        }
        Icon::ChevronDown => {
            p.thick(&[(3.0, 6.0), (8.0, 11.0), (13.0, 6.0)], fg, 1.6);
        }
        Icon::Collapse => {
            p.thick(&[(3.0, 10.5), (8.0, 5.5), (13.0, 10.5)], fg, 1.6);
        }
        Icon::TracePrecedents => {
            p.sheet(10.0, 9.5, 5.0, 5.0, i);
            p.disc(3.0, 3.5, 1.6, b);
            p.arrow(3.0, 3.5, 11.5, 11.0, b);
        }
        Icon::TraceDependents => {
            p.sheet(1.0, 1.5, 5.0, 5.0, i);
            p.disc(3.5, 4.0, 1.6, b);
            p.arrow(3.5, 4.0, 13.5, 13.0, b);
        }
        Icon::RemoveArrows => {
            p.disc(2.5, 3.0, 1.4, b);
            p.arrow(2.5, 3.0, 10.0, 10.0, b);
            p.thick(&[(9.5, 11.0), (15.0, 15.5)], red, 1.6);
            p.thick(&[(15.0, 11.0), (9.5, 15.5)], red, 1.6);
        }
        Icon::ErrorCheck => {
            p.poly(&[(8.0, 1.5), (15.0, 14.0), (1.0, 14.0)], am);
            p.closed(&[(8.0, 1.5), (15.0, 14.0), (1.0, 14.0)], fg);
            p.thick(&[(8.0, 5.5), (8.0, 10.0)], fg, 1.7);
            p.disc(8.0, 12.0, 0.95, fg);
        }
        Icon::Evaluate => {
            p.text(6.0, 7.0, "fx", 9.5, fg);
            p.poly(&[(10.0, 9.0), (15.5, 12.5), (10.0, 16.0)], g);
        }
        Icon::Circular => {
            p.cycle(8.0, 8.0, 5.5, red);
            p.disc(8.0, 8.0, 1.4, red);
        }
        Icon::Lock => p.lock(4.0, 1.5, false, i),
        Icon::Unlock => p.lock(4.0, 1.5, true, i),
        Icon::Shield => {
            p.poly(&[(8.0, 1.5), (14.0, 3.5), (14.0, 8.0), (8.0, 15.0), (2.0, 8.0), (2.0, 3.5)], b.gamma_multiply(0.35));
            p.closed(&[(8.0, 1.5), (14.0, 3.5), (14.0, 8.0), (8.0, 15.0), (2.0, 8.0), (2.0, 3.5)], b);
            p.thick(&[(5.0, 8.0), (7.3, 10.3), (11.0, 5.8)], g, 1.7);
        }
        Icon::Compare => {
            p.page(1.0, 1.5, 7.5, 10.0, i);
            p.page(7.5, 4.5, 7.5, 10.0, i);
            p.fill(9.0, 8.0, 4.5, 1.6, am.gamma_multiply(0.85));
            p.fill(9.0, 10.8, 4.5, 1.6, g.gamma_multiply(0.75));
        }
        Icon::Report => {
            p.page(2.5, 1.0, 11.0, 14.0, i);
            for (k, c) in [(5.0, g), (8.0, am), (11.0, red)] {
                p.disc(5.0, k, 0.9, c);
                p.line(&[(7.0, k), (11.5, k)], fg);
            }
        }
        Icon::Gridlines => p.grid(1.5, 1.5, 13.0, 13.0, 3, 3, i),
        Icon::Headings => {
            p.sheet(1.5, 1.5, 13.0, 13.0, i);
            p.fill(1.5, 1.5, 13.0, 3.5, g.gamma_multiply(0.35));
            p.fill(1.5, 1.5, 3.5, 13.0, g.gamma_multiply(0.35));
            p.frame(1.5, 1.5, 13.0, 13.0, fg);
        }
        Icon::FormulaBar => {
            p.sheet(1.0, 4.0, 14.0, 8.0, i);
            p.text(4.6, 8.0, "fx", 6.5, fg);
            p.line(&[(8.0, 5.5), (8.0, 10.5)], fg.gamma_multiply(0.6));
            p.line(&[(9.5, 8.0), (13.5, 8.0)], b);
        }
        Icon::ShowFormulas => {
            p.sheet(1.5, 1.5, 13.0, 13.0, i);
            p.text(8.0, 8.0, "=f", 8.0, b);
        }
        Icon::ZoomIn | Icon::ZoomOut => {
            p.magnifier(6.5, 6.5, 4.8, fg);
            p.line(&[(4.3, 6.5), (8.7, 6.5)], b);
            if icon == Icon::ZoomIn {
                p.line(&[(6.5, 4.3), (6.5, 8.7)], b);
            }
        }
        Icon::Zoom => {
            p.magnifier(6.5, 6.5, 4.8, fg);
            p.text(6.5, 6.5, "%", 6.0, b);
        }
        Icon::Zoom100 => {
            p.sheet(1.0, 3.0, 14.0, 10.0, i);
            p.text(8.0, 8.0, "100", 6.2, b);
        }
        Icon::ZoomSelection => {
            p.grid(1.0, 1.0, 10.0, 10.0, 2, 2, i);
            p.fill(1.6, 1.6, 4.4, 4.4, g.gamma_multiply(0.5));
            p.magnifier(9.0, 9.0, 3.5, fg);
        }
        Icon::FitColumn => {
            p.line(&[(3.0, 2.0), (3.0, 14.0)], fg);
            p.line(&[(13.0, 2.0), (13.0, 14.0)], fg);
            p.arrow(8.0, 8.0, 4.5, 8.0, b);
            p.arrow(8.0, 8.0, 11.5, 8.0, b);
        }
        Icon::ResetWidths => {
            p.grid(1.5, 3.0, 13.0, 9.0, 3, 2, i);
            p.cycle(12.0, 12.0, 2.8, g);
        }
        Icon::HideRows | Icon::UnhideRows => {
            p.eye(8.0, 8.0, i);
            if icon == Icon::HideRows {
                p.thick(&[(2.5, 13.5), (13.5, 2.5)], red, 1.6);
            }
        }
        Icon::Theme => {
            p.circle(8.0, 8.0, 6.5, fg);
            p.disc(5.0, 6.0, 1.5, red);
            p.disc(8.5, 4.5, 1.5, am);
            p.disc(11.5, 7.0, 1.5, g);
            p.disc(10.0, 11.0, 1.5, b);
        }
        Icon::Sun => {
            p.disc(8.0, 8.0, 3.0, fg);
            for k in 0..8 {
                let a = (k as f32 * 45.0).to_radians();
                p.line(&[(8.0 + 4.8 * a.cos(), 8.0 + 4.8 * a.sin()), (8.0 + 6.6 * a.cos(), 8.0 + 6.6 * a.sin())], fg);
            }
        }
        Icon::Moon => {
            p.disc(8.0, 8.5, 5.8, fg);
            p.disc(11.0, 5.5, 4.8, i.paper);
        }
        Icon::Fullscreen => {
            for (x, y, dx, dy) in [(2.0, 2.0, 1.0, 1.0), (14.0, 2.0, -1.0, 1.0), (2.0, 14.0, 1.0, -1.0), (14.0, 14.0, -1.0, -1.0)] {
                p.line(&[(x + 4.0 * dx, y), (x, y), (x, y + 4.0 * dy)], fg);
            }
        }
        Icon::Function => {
            p.text(8.0, 7.5, "fx", 12.0, fg);
            p.line(&[(2.0, 14.5), (14.0, 14.5)], g);
        }
        Icon::Names | Icon::DefineName => {
            p.poly(&[(2.0, 4.0), (10.0, 4.0), (14.5, 8.0), (10.0, 12.0), (2.0, 12.0)], b.gamma_multiply(0.3));
            p.closed(&[(2.0, 4.0), (10.0, 4.0), (14.5, 8.0), (10.0, 12.0), (2.0, 12.0)], fg);
            p.disc(10.3, 8.0, 1.1, fg);
            if icon == Icon::DefineName {
                p.thick(&[(5.5, 5.8), (5.5, 10.2)], g, 1.5);
                p.thick(&[(3.3, 8.0), (7.7, 8.0)], g, 1.5);
            }
        }
        Icon::Sheet | Icon::Insert => {
            p.grid(1.5, 1.5, 11.0, 11.0, 2, 3, i);
            p.disc(12.0, 12.0, 3.6, g);
            p.thick(&[(12.0, 10.0), (12.0, 14.0)], i.paper, 1.4);
            p.thick(&[(10.0, 12.0), (14.0, 12.0)], i.paper, 1.4);
        }
        Icon::SheetDuplicate => {
            p.grid(1.0, 1.0, 9.5, 9.5, 2, 2, i);
            p.grid(5.5, 5.5, 9.5, 9.5, 2, 2, i);
        }
        Icon::Rename => {
            p.sheet(1.0, 5.0, 11.0, 6.0, i);
            p.line(&[(3.0, 8.0), (7.0, 8.0)], fg);
            p.thick(&[(8.0, 14.0), (15.0, 7.0)], am, 2.2);
            p.poly(&[(7.0, 15.2), (7.6, 13.0), (9.1, 14.5)], fg);
        }
        Icon::Delete => {
            p.line(&[(2.5, 4.0), (13.5, 4.0)], fg);
            p.line(&[(6.0, 4.0), (6.5, 2.0), (9.5, 2.0), (10.0, 4.0)], fg);
            p.closed(&[(3.8, 4.0), (12.2, 4.0), (11.3, 14.5), (4.7, 14.5)], fg);
            p.line(&[(6.7, 6.5), (6.9, 12.5)], red);
            p.line(&[(9.3, 6.5), (9.1, 12.5)], red);
        }
        Icon::Format => {
            p.grid(1.5, 1.5, 9.0, 9.0, 2, 2, i);
            p.rfill(8.0, 7.5, 7.0, 4.0, 1.0, b);
            p.thick(&[(11.5, 11.5), (11.5, 15.0)], fg, 1.6);
        }
        Icon::TabColor => {
            p.poly(&[(1.0, 4.0), (15.0, 4.0), (15.0, 9.0), (1.0, 9.0)], i.paper);
            p.closed(&[(1.0, 4.0), (15.0, 4.0), (15.0, 9.0), (13.0, 12.0), (3.0, 12.0), (1.0, 9.0)], fg);
            p.fill(3.5, 10.0, 9.0, 2.0, red);
        }
        Icon::Financial => p.bold(8.0, 8.0, "$", 13.0, g),
        Icon::Logical => {
            p.text(8.0, 8.0, "?", 13.0, b);
        }
        Icon::Text => {
            p.bold(6.0, 8.0, "A", 13.0, fg);
            p.line(&[(11.5, 4.0), (11.5, 13.0)], b);
        }
        Icon::Lookup => {
            p.grid(1.0, 1.0, 10.0, 10.0, 2, 2, i);
            p.magnifier(10.0, 10.0, 3.0, b);
        }
        Icon::MathTrig => {
            p.thick(&[(1.5, 9.0), (3.5, 8.0), (5.5, 14.0), (8.5, 2.5), (15.0, 2.5)], fg, 1.4);
            p.text(11.5, 9.5, "θ", 8.0, b);
        }
        Icon::Statistical => {
            p.fill(2.0, 9.0, 3.0, 5.0, b);
            p.fill(6.5, 5.0, 3.0, 9.0, g);
            p.fill(11.0, 2.0, 3.0, 12.0, am);
            p.line(&[(1.0, 14.5), (15.0, 14.5)], fg);
        }
        Icon::Keyboard => {
            p.rframe(1.0, 4.0, 14.0, 9.0, 1.5, fg);
            for row in 0..2 {
                for k in 0..5 {
                    p.fill(2.8 + k as f32 * 2.3, 5.6 + row as f32 * 2.3, 1.3, 1.3, fg);
                }
            }
            p.fill(4.5, 10.3, 7.0, 1.3, b);
        }
        Icon::Help => {
            p.circle(8.0, 8.0, 6.5, b);
            p.text(8.0, 8.0, "?", 9.5, b);
        }
        Icon::Check => p.thick(&[(3.0, 8.5), (6.5, 12.0), (13.0, 4.0)], g, 1.8),
        Icon::Cross => {
            p.thick(&[(4.0, 4.0), (12.0, 12.0)], red, 1.6);
            p.thick(&[(12.0, 4.0), (4.0, 12.0)], red, 1.6);
        }
        Icon::Minimize => p.line(&[(3.5, 8.0), (12.5, 8.0)], fg),
        Icon::Maximize => p.frame(3.5, 3.5, 9.0, 9.0, fg),
        Icon::Restore => {
            p.frame(3.0, 5.5, 7.5, 7.5, fg);
            p.line(&[(5.5, 5.5), (5.5, 3.0), (13.0, 3.0), (13.0, 10.5), (10.5, 10.5)], fg);
        }
        Icon::WinClose => {
            p.line(&[(3.5, 3.5), (12.5, 12.5)], fg);
            p.line(&[(12.5, 3.5), (3.5, 12.5)], fg);
        }
        Icon::Plus => {
            p.thick(&[(8.0, 3.0), (8.0, 13.0)], fg, 1.5);
            p.thick(&[(3.0, 8.0), (13.0, 8.0)], fg, 1.5);
        }
        Icon::Bold => p.bold(8.0, 8.0, "B", 13.0, fg),
        Icon::Italic => {
            p.thick(&[(9.5, 3.0), (6.5, 13.0)], fg, 1.6);
            p.line(&[(7.5, 3.0), (11.5, 3.0)], fg);
            p.line(&[(4.5, 13.0), (8.5, 13.0)], fg);
        }
        Icon::Underline => {
            p.text(8.0, 7.0, "U", 11.0, fg);
            p.thick(&[(3.5, 14.0), (12.5, 14.0)], fg, 1.4);
        }
        Icon::Strike => {
            p.text(8.0, 8.0, "ab", 10.0, fg);
            p.thick(&[(2.5, 8.5), (13.5, 8.5)], red, 1.3);
        }
        Icon::AlignLeft | Icon::AlignCenter | Icon::AlignRight => {
            for (k, w) in [(0, 12.0), (1, 8.0), (2, 12.0), (3, 7.0)] {
                let y = 3.5 + k as f32 * 3.0;
                let x = match icon {
                    Icon::AlignLeft => 2.0,
                    Icon::AlignCenter => 8.0 - w / 2.0,
                    _ => 14.0 - w,
                };
                p.line(&[(x, y), (x + w, y)], fg);
            }
        }
        Icon::AlignTop | Icon::AlignMiddle | Icon::AlignBottom => {
            let y = match icon {
                Icon::AlignTop => 2.0,
                Icon::AlignMiddle => 8.0,
                _ => 14.0,
            };
            p.line(&[(1.5, y), (14.5, y)], fg);
            let (from, to) = match icon {
                Icon::AlignTop => (11.0, 4.0),
                Icon::AlignBottom => (5.0, 12.0),
                _ => (2.5, 6.0),
            };
            p.arrow(8.0, from, 8.0, to, b);
            if icon == Icon::AlignMiddle {
                p.arrow(8.0, 13.5, 8.0, 10.0, b);
            }
        }
        Icon::Wrap => {
            p.line(&[(2.0, 4.0), (14.0, 4.0)], fg);
            p.line(&[(2.0, 8.0), (12.0, 8.0)], fg);
            p.arc(12.0, 10.0, 2.0, 270.0, 450.0, b);
            p.head(10.0, 12.0, 8.0, 12.0, b);
            p.line(&[(2.0, 12.0), (6.0, 12.0)], fg);
        }
        Icon::Merge => {
            p.frame(1.5, 4.0, 13.0, 8.0, fg);
            p.arrow(2.5, 8.0, 7.0, 8.0, b);
            p.arrow(13.5, 8.0, 9.0, 8.0, b);
        }
        Icon::IndentMore | Icon::IndentLess => {
            for k in 0..4 {
                let y = 3.0 + k as f32 * 3.3;
                p.line(&[(7.0, y), (14.0, y)], fg);
            }
            if icon == Icon::IndentMore {
                p.arrow(1.5, 8.0, 5.5, 8.0, b);
            } else {
                p.arrow(5.5, 8.0, 1.5, 8.0, b);
            }
        }
        Icon::FontColor => {
            p.text(8.0, 6.5, "A", 11.0, fg);
            p.fill(2.0, 12.0, 12.0, 3.0, red);
        }
        Icon::FillColor => {
            p.poly(&[(3.0, 7.0), (8.0, 2.0), (13.0, 7.0), (8.0, 12.0)], i.paper);
            p.closed(&[(3.0, 7.0), (8.0, 2.0), (13.0, 7.0), (8.0, 12.0)], fg);
            p.fill(2.0, 13.0, 12.0, 2.5, am);
        }
        Icon::Borders => {
            p.frame(2.0, 2.0, 12.0, 12.0, fg.gamma_multiply(0.5));
            p.line(&[(8.0, 2.0), (8.0, 14.0)], fg.gamma_multiply(0.5));
            p.line(&[(2.0, 8.0), (14.0, 8.0)], fg.gamma_multiply(0.5));
            p.thick(&[(2.0, 14.0), (14.0, 14.0)], fg, 1.8);
        }
        Icon::Percent => p.bold(8.0, 8.0, "%", 12.0, fg),
        Icon::Comma => p.bold(8.0, 7.0, ",", 14.0, fg),
        Icon::Currency => p.bold(8.0, 8.0, "$", 12.0, g),
        Icon::DecimalMore => {
            p.text(8.0, 5.0, ".00", 7.5, fg);
            p.arrow(3.0, 12.0, 9.0, 12.0, b);
            p.text(12.5, 12.0, "0", 7.0, fg);
        }
        Icon::DecimalLess => {
            p.text(8.0, 5.0, ".00", 7.5, fg);
            p.arrow(9.0, 12.0, 3.0, 12.0, b);
            p.text(12.5, 12.0, "0", 7.0, fg);
        }
        Icon::FontBigger | Icon::FontSmaller => {
            p.text(6.0, 9.0, "A", if icon == Icon::FontBigger { 12.0 } else { 9.0 }, fg);
            if icon == Icon::FontBigger {
                p.poly(&[(11.0, 6.0), (15.0, 6.0), (13.0, 3.0)], b);
            } else {
                p.poly(&[(11.0, 3.0), (15.0, 3.0), (13.0, 6.0)], b);
            }
        }
        Icon::Brush => {
            p.rfill(3.0, 2.0, 10.0, 4.5, 1.0, am);
            p.rframe(3.0, 2.0, 10.0, 4.5, 1.0, fg);
            p.line(&[(13.0, 4.2), (14.5, 4.2), (14.5, 8.0), (8.0, 8.0), (8.0, 10.0)], fg);
            p.thick(&[(8.0, 10.0), (8.0, 15.0)], fg, 2.2);
        }
        Icon::Picture => {
            p.rfill(1.5, 2.5, 13.0, 11.0, 1.0, i.paper);
            p.rframe(1.5, 2.5, 13.0, 11.0, 1.0, fg);
            p.poly(&[(2.5, 12.5), (6.5, 7.0), (9.0, 10.0), (10.5, 8.5), (13.5, 12.5)], g);
            p.disc(10.8, 5.6, 1.3, am);
        }
        Icon::Chart => {
            p.fill(3.0, 8.0, 2.6, 6.0, b);
            p.fill(7.0, 4.0, 2.6, 10.0, g);
            p.fill(11.0, 6.5, 2.6, 7.5, am);
            p.thick(&[(1.5, 1.5), (1.5, 14.5), (14.5, 14.5)], fg, 1.2);
        }
        Icon::Script => {
            p.thick(&[(5.0, 3.5), (1.5, 8.0), (5.0, 12.5)], fg, 1.4);
            p.thick(&[(11.0, 3.5), (14.5, 8.0), (11.0, 12.5)], fg, 1.4);
            p.thick(&[(9.2, 2.5), (6.8, 13.5)], b, 1.4);
        }
        Icon::Freeze => {
            p.grid(1.5, 1.5, 13.0, 13.0, 3, 3, i);
            p.fill(1.5, 1.5, 13.0, 4.3, b.gamma_multiply(0.35));
            p.fill(1.5, 1.5, 4.3, 13.0, b.gamma_multiply(0.35));
            p.thick(&[(1.5, 5.8), (14.5, 5.8)], b, 1.5);
            p.thick(&[(5.8, 1.5), (5.8, 14.5)], b, 1.5);
        }
        Icon::InsertRows | Icon::DeleteRows => {
            p.grid(1.5, 2.0, 10.0, 12.0, 2, 3, i);
            p.fill(1.5, 6.0, 10.0, 4.0, if icon == Icon::InsertRows { g.gamma_multiply(0.5) } else { red.gamma_multiply(0.5) });
            if icon == Icon::InsertRows {
                p.thick(&[(13.5, 5.5), (13.5, 10.5)], g, 1.5);
                p.thick(&[(11.0, 8.0), (16.0, 8.0)], g, 1.5);
            } else {
                p.thick(&[(11.0, 8.0), (16.0, 8.0)], red, 1.5);
            }
        }
        Icon::InsertCols | Icon::DeleteCols => {
            p.grid(2.0, 1.5, 12.0, 10.0, 3, 2, i);
            p.fill(6.0, 1.5, 4.0, 10.0, if icon == Icon::InsertCols { g.gamma_multiply(0.5) } else { red.gamma_multiply(0.5) });
            if icon == Icon::InsertCols {
                p.thick(&[(8.0, 11.0), (8.0, 16.0)], g, 1.5);
                p.thick(&[(5.5, 13.5), (10.5, 13.5)], g, 1.5);
            } else {
                p.thick(&[(5.5, 13.5), (10.5, 13.5)], red, 1.5);
            }
        }
    }
}

/// An egui widget that is just an icon (for labels in dialogs).
pub fn icon_label(ui: &mut egui::Ui, icon: Icon, size: f32, ink: Ink) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    paint(ui.painter(), rect, icon, ink);
    resp
}
