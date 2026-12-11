//! The ribbon: tab row, labelled groups of large and small buttons, split
//! buttons and drop-down menus, laid out like Excel's.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Id, Popup, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use potatosheet::app::TAB_COLORS;
use potatosheet::formula::functions;
use potatosheet::settings::Theme;

use super::commands::{keys_text, Cmd};
use super::icons::{self, Icon};
use super::{ink, Palette, PotatoApp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RibbonTab {
    Home,
    Insert,
    Formulas,
    Data,
    Review,
    View,
    Help,
}

const TABS: [(RibbonTab, &str); 7] = [
    (RibbonTab::Home, "Home"),
    (RibbonTab::Insert, "Insert"),
    (RibbonTab::Formulas, "Formulas"),
    (RibbonTab::Data, "Data"),
    (RibbonTab::Review, "Review"),
    (RibbonTab::View, "View"),
    (RibbonTab::Help, "Help"),
];

const CONTENT_H: f32 = 70.0;
const LABEL_H: f32 = 16.0;
const SMALL_H: f32 = 22.0;
const BIG_ICON: f32 = 30.0;
const SMALL_ICON: f32 = 16.0;

// ------------------------------------------------------------------ widgets

/// How a button looks: off, on (a toggle that is on), or greyed out.
#[derive(Clone, Copy)]
struct Look {
    enabled: bool,
    checked: bool,
    menu: bool,
}

fn button_frame(ui: &Ui, pal: &Palette, rect: Rect, resp: &Response, look: Look) {
    let p = ui.painter();
    let hot = look.enabled && resp.hovered();
    let down = look.enabled && resp.is_pointer_button_down_on();
    let radius = CornerRadius::same(4);
    if look.checked {
        p.rect_filled(rect, radius, pal.accent.gamma_multiply(if hot { 0.28 } else { 0.18 }));
        p.rect_stroke(rect, radius, Stroke::new(1.0, pal.accent.gamma_multiply(0.7)), StrokeKind::Inside);
    } else if down {
        p.rect_filled(rect, radius, pal.button_pressed);
    } else if hot {
        p.rect_filled(rect, radius, pal.button_hover);
    }
}

fn caret(p: &egui::Painter, at: Pos2, color: Color32) {
    let w = 3.0;
    p.add(egui::Shape::convex_polygon(
        vec![Pos2::new(at.x - w, at.y - w * 0.5), Pos2::new(at.x + w, at.y - w * 0.5), Pos2::new(at.x, at.y + w * 0.6)],
        color,
        Stroke::NONE,
    ));
}

/// Break a label over two lines at the space nearest its middle.
fn two_lines(label: &str) -> (String, Option<String>) {
    let mid = label.len() / 2;
    let split = label.match_indices(' ').map(|(i, _)| i).min_by_key(|&i| i.abs_diff(mid));
    match split {
        Some(i) if label.len() > 7 => (label[..i].to_string(), Some(label[i + 1..].to_string())),
        _ => (label.to_string(), None),
    }
}

fn big_button(ui: &mut Ui, pal: &Palette, icon: Icon, label: &str, look: Look) -> Response {
    let font = FontId::proportional(12.0);
    let (l1, l2) = two_lines(label);
    let text = |s: &str| ui.painter().layout_no_wrap(s.to_string(), font.clone(), pal.chrome_text).size().x;
    let w1 = text(&l1);
    let w2 = l2.as_deref().map_or(0.0, text);
    let w = w1.max(w2).max(BIG_ICON) + 14.0 + if look.menu && l2.is_some() { 8.0 } else { 0.0 };
    let sense = if look.enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w.max(46.0), CONTENT_H), sense);
    button_frame(ui, pal, rect, &resp, look);
    let ink = if look.enabled { ink(pal) } else { ink(pal).faded(0.4) };
    let color = if look.enabled { pal.chrome_text } else { pal.chrome_text.gamma_multiply(0.45) };
    let icon_rect = Rect::from_center_size(Pos2::new(rect.center().x, rect.top() + 4.0 + BIG_ICON / 2.0), Vec2::splat(BIG_ICON));
    icons::paint(ui.painter(), icon_rect, icon, ink);
    let y1 = rect.top() + 44.0;
    ui.painter().text(Pos2::new(rect.center().x, y1), Align2::CENTER_CENTER, &l1, font.clone(), color);
    match (&l2, look.menu) {
        (Some(l2), true) => {
            let x = rect.center().x - 4.0;
            ui.painter().text(Pos2::new(x, y1 + 14.0), Align2::CENTER_CENTER, l2, font, color);
            caret(ui.painter(), Pos2::new(x + w2 / 2.0 + 7.0, y1 + 14.0), color);
        }
        (Some(l2), false) => {
            ui.painter().text(Pos2::new(rect.center().x, y1 + 14.0), Align2::CENTER_CENTER, l2, font, color);
        }
        (None, true) => caret(ui.painter(), Pos2::new(rect.center().x, y1 + 14.0), color),
        (None, false) => {}
    }
    resp
}

fn small_button(ui: &mut Ui, pal: &Palette, icon: Icon, label: &str, look: Look, split: bool) -> Response {
    let font = FontId::proportional(12.0);
    let tw = ui.painter().layout_no_wrap(label.to_string(), font.clone(), pal.chrome_text).size().x;
    let extra = if look.menu { if split { 18.0 } else { 14.0 } } else { 0.0 };
    let w = 6.0 + SMALL_ICON + 6.0 + tw + 8.0 + extra;
    let sense = if look.enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, SMALL_H), sense);
    button_frame(ui, pal, rect, &resp, look);
    if split && look.enabled && resp.hovered() {
        let x = rect.right() - 16.0;
        ui.painter().line_segment([Pos2::new(x, rect.top() + 4.0), Pos2::new(x, rect.bottom() - 4.0)], Stroke::new(1.0, pal.border));
    }
    let ink = if look.enabled { ink(pal) } else { ink(pal).faded(0.4) };
    let color = if look.enabled { pal.chrome_text } else { pal.chrome_text.gamma_multiply(0.45) };
    let icon_rect = Rect::from_min_size(Pos2::new(rect.left() + 6.0, rect.center().y - SMALL_ICON / 2.0), Vec2::splat(SMALL_ICON));
    icons::paint(ui.painter(), icon_rect, icon, ink);
    ui.painter().text(Pos2::new(icon_rect.right() + 6.0, rect.center().y), Align2::LEFT_CENTER, label, font, color);
    if look.menu {
        caret(ui.painter(), Pos2::new(rect.right() - 8.0, rect.center().y), color);
    }
    resp
}

/// Excel-style tooltip: bold title, shortcut, then the description.
fn super_tip(resp: Response, title: &str, keys: &str, tip: &str) -> Response {
    let (title, keys, tip) = (title.to_string(), keys_text(keys), tip.to_string());
    resp.on_hover_ui(move |ui| {
        ui.set_max_width(280.0);
        if keys.is_empty() {
            ui.label(RichText::new(&title).strong());
        } else {
            ui.label(RichText::new(format!("{} ({})", title, keys)).strong());
        }
        if !tip.is_empty() {
            ui.label(tip.as_str());
        }
    })
}

/// A labelled group with a separator after it.
fn group<R>(ui: &mut Ui, pal: &Palette, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let label_font = FontId::proportional(11.0);
    let label_w = ui.painter().layout_no_wrap(label.to_string(), label_font.clone(), pal.chrome_subtle).size().x;
    let inner = ui.vertical(|ui| {
        let content = ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.set_min_height(CONTENT_H);
            ui.set_min_width(label_w + 10.0);
            add(ui)
        });
        let w = content.response.rect.width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, LABEL_H), Sense::hover());
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, label_font, pal.chrome_subtle);
        content.inner
    });
    let r = inner.response.rect;
    ui.add_space(5.0);
    let x = ui.cursor().min.x;
    ui.painter().line_segment([Pos2::new(x, r.top() + 4.0), Pos2::new(x, r.bottom() - 4.0)], Stroke::new(1.0, pal.border));
    ui.add_space(6.0);
    inner.inner
}

/// Small buttons stacked in a column of up to three.
fn stack<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        add(ui)
    })
    .inner
}

/// A heading inside a drop-down menu.
pub fn menu_header(ui: &mut Ui, pal: &Palette, text: &str) {
    ui.add_space(2.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width().max(200.0), 22.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, pal.header_bg);
    ui.painter().text(Pos2::new(rect.left() + 8.0, rect.center().y), Align2::LEFT_CENTER, text, FontId::proportional(11.5), pal.chrome_subtle);
}

/// A menu row: icon (or tick), label and shortcut. Returns the response.
pub fn menu_row(ui: &mut Ui, pal: &Palette, icon: Icon, label: &str, keys: &str, enabled: bool, checked: Option<bool>) -> Response {
    let font = FontId::proportional(12.5);
    let keys = keys_text(keys);
    let tw = ui.painter().layout_no_wrap(label.to_string(), font.clone(), pal.chrome_text).size().x;
    let kw = ui.painter().layout_no_wrap(keys.clone(), FontId::proportional(11.5), pal.chrome_subtle).size().x;
    let w = (36.0 + tw + 24.0 + kw + 12.0).max(ui.available_width()).max(220.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 26.0), sense);
    if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(3), pal.button_hover);
    }
    let color = if enabled { pal.chrome_text } else { pal.chrome_text.gamma_multiply(0.45) };
    let icon_rect = Rect::from_center_size(Pos2::new(rect.left() + 16.0, rect.center().y), Vec2::splat(16.0));
    if checked == Some(true) {
        ui.painter().rect_filled(icon_rect.expand(3.0), CornerRadius::same(3), pal.accent.gamma_multiply(0.2));
        ui.painter().rect_stroke(icon_rect.expand(3.0), CornerRadius::same(3), Stroke::new(1.0, pal.accent), StrokeKind::Inside);
    }
    let ink = if enabled { ink(pal) } else { ink(pal).faded(0.4) };
    if checked == Some(true) && icon == Icon::Blank {
        icons::paint(ui.painter(), icon_rect, Icon::Check, ink);
    } else {
        icons::paint(ui.painter(), icon_rect, icon, ink);
    }
    ui.painter().text(Pos2::new(rect.left() + 34.0, rect.center().y), Align2::LEFT_CENTER, label, font, color);
    if !keys.is_empty() {
        ui.painter().text(Pos2::new(rect.right() - 10.0, rect.center().y), Align2::RIGHT_CENTER, keys, FontId::proportional(11.5), pal.chrome_subtle);
    }
    resp
}

/// A small square button showing only an icon (Bold, Align Left…).
fn icon_button(ui: &mut Ui, pal: &Palette, icon: Icon, look: Look, color_bar: Option<Color32>) -> Response {
    let w = if look.menu { 34.0 } else { 24.0 };
    let sense = if look.enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, SMALL_H), sense);
    button_frame(ui, pal, rect, &resp, look);
    let ink = if look.enabled { ink(pal) } else { ink(pal).faded(0.4) };
    let icon_rect = Rect::from_min_size(Pos2::new(rect.left() + 4.0, rect.center().y - SMALL_ICON / 2.0), Vec2::splat(SMALL_ICON));
    icons::paint(ui.painter(), icon_rect, icon, ink);
    if let Some(c) = color_bar {
        // The colour the button applies, under its icon (as in Excel).
        ui.painter().rect_filled(Rect::from_min_size(Pos2::new(icon_rect.left(), icon_rect.bottom() - 3.0), Vec2::new(SMALL_ICON, 3.5)), 0.0, c);
    }
    if look.menu {
        let color = if look.enabled { pal.chrome_text } else { pal.chrome_text.gamma_multiply(0.45) };
        if look.enabled && resp.hovered() {
            let x = rect.right() - 12.0;
            ui.painter().line_segment([Pos2::new(x, rect.top() + 4.0), Pos2::new(x, rect.bottom() - 4.0)], Stroke::new(1.0, pal.border));
        }
        caret(ui.painter(), Pos2::new(rect.right() - 6.0, rect.center().y), color);
    }
    resp
}

/// Excel's colour picker: theme colours with lighter and darker shades,
/// standard colours, and a "none" choice. `Some(None)` is the none choice.
pub fn color_grid(ui: &mut Ui, pal: &Palette, none_label: &str) -> Option<Option<[u8; 3]>> {
    const THEME: [[u8; 3]; 10] = [
        [255, 255, 255],
        [0, 0, 0],
        [231, 230, 230],
        [68, 84, 106],
        [68, 114, 196],
        [237, 125, 49],
        [165, 165, 165],
        [255, 192, 0],
        [91, 155, 213],
        [112, 173, 71],
    ];
    const STANDARD: [[u8; 3]; 10] = [
        [192, 0, 0],
        [255, 0, 0],
        [255, 192, 0],
        [255, 255, 0],
        [146, 208, 80],
        [0, 176, 80],
        [0, 176, 240],
        [0, 112, 192],
        [0, 32, 96],
        [112, 48, 160],
    ];
    let shade = |c: [u8; 3], k: f32| -> [u8; 3] {
        // k > 0 lightens towards white, k < 0 darkens towards black.
        c.map(|v| {
            let v = f32::from(v);
            (if k >= 0.0 { v + (255.0 - v) * k } else { v * (1.0 + k) }).round() as u8
        })
    };
    let out = std::cell::Cell::new(None);
    let swatch = |ui: &mut Ui, c: [u8; 3]| {
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
        ui.painter().rect_filled(rect, 0.0, Color32::from_rgb(c[0], c[1], c[2]));
        let edge = if resp.hovered() { Stroke::new(2.0, pal.accent) } else { Stroke::new(1.0, pal.border) };
        ui.painter().rect_stroke(rect, 0.0, edge, StrokeKind::Inside);
        if resp.on_hover_text(format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])).clicked() {
            out.set(Some(Some(c)));
        }
    };
    if menu_row(ui, pal, Icon::Blank, none_label, "", true, None).clicked() {
        out.set(Some(None));
    }
    menu_header(ui, pal, "Theme Colors");
    ui.spacing_mut().item_spacing = Vec2::new(3.0, 2.0);
    for (row, k) in [0.0, 0.8, 0.6, 0.4, -0.25, -0.5].into_iter().enumerate() {
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            for c in THEME {
                // White gets darker shades only; black lighter ones.
                let k = if c == [255, 255, 255] && k > 0.0 { -k / 2.0 } else { k };
                swatch(ui, if row == 0 { c } else { shade(c, k) });
            }
        });
        if row == 0 {
            ui.add_space(3.0);
        }
    }
    menu_header(ui, pal, "Standard Colors");
    ui.horizontal(|ui| {
        ui.add_space(6.0);
        for c in STANDARD {
            swatch(ui, c);
        }
    });
    ui.add_space(4.0);
    out.get()
}

fn menu_frame(pal: &Palette) -> egui::Frame {
    egui::Frame::popup(&egui::Style::default())
        .fill(pal.ribbon_bg)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(4)
}

// ------------------------------------------------------------- the ribbon

impl PotatoApp {
    fn look(&self, cmd: Cmd, menu: bool) -> Look {
        Look { enabled: self.cmd_enabled(cmd), checked: self.cmd_checked(cmd) == Some(true) && !menu, menu }
    }

    /// A large button that runs `cmd`, with its own label.
    fn big_as(&mut self, ui: &mut Ui, pal: &Palette, cmd: Cmd, label: &str, ctx: &egui::Context) {
        let info = cmd.info();
        let resp = big_button(ui, pal, info.icon, label, self.look(cmd, false));
        if super_tip(resp, label, info.keys, info.tip).clicked() {
            self.run(cmd, ctx);
        }
    }

    fn big(&mut self, ui: &mut Ui, pal: &Palette, cmd: Cmd, ctx: &egui::Context) {
        self.big_as(ui, pal, cmd, &cmd.label(), ctx);
    }

    fn small_as(&mut self, ui: &mut Ui, pal: &Palette, cmd: Cmd, label: &str, ctx: &egui::Context) {
        let info = cmd.info();
        let resp = small_button(ui, pal, info.icon, label, self.look(cmd, false), false);
        if super_tip(resp, label, info.keys, info.tip).clicked() {
            self.run(cmd, ctx);
        }
    }

    fn small(&mut self, ui: &mut Ui, pal: &Palette, cmd: Cmd, ctx: &egui::Context) {
        self.small_as(ui, pal, cmd, &cmd.label(), ctx);
    }

    /// A large button that opens a menu.
    fn big_menu(&mut self, ui: &mut Ui, pal: &Palette, icon: Icon, label: &str, tip: &str, menu: impl FnOnce(&mut Self, &mut Ui)) {
        let resp = big_button(ui, pal, icon, label, Look { enabled: true, checked: false, menu: true });
        let resp = super_tip(resp, label, "", tip);
        Popup::menu(&resp).frame(menu_frame(pal)).show(|ui| menu(self, ui));
    }

    /// A small button that opens a menu.
    fn small_menu(&mut self, ui: &mut Ui, pal: &Palette, icon: Icon, label: &str, tip: &str, menu: impl FnOnce(&mut Self, &mut Ui)) {
        let resp = small_button(ui, pal, icon, label, Look { enabled: true, checked: false, menu: true }, false);
        let resp = super_tip(resp, label, "", tip);
        Popup::menu(&resp).frame(menu_frame(pal)).show(|ui| menu(self, ui));
    }

    /// A split button: the left part runs `cmd`, the arrow opens the menu.
    fn split(&mut self, ui: &mut Ui, pal: &Palette, cmd: Cmd, ctx: &egui::Context, menu: impl FnOnce(&mut Self, &mut Ui)) {
        let info = cmd.info();
        let resp = small_button(ui, pal, info.icon, &cmd.label(), self.look(cmd, true), true);
        let on_arrow = resp.interact_pointer_pos().is_some_and(|p| p.x > resp.rect.right() - 16.0);
        let id = Id::unique(("split_menu", info.label));
        if resp.clicked() {
            if on_arrow {
                Popup::toggle_id(ui.ctx(), id);
            } else {
                self.run(cmd, ctx);
            }
        }
        let resp = super_tip(resp, info.label, info.keys, info.tip);
        Popup::from_response(&resp)
            .id(id)
            .open_memory(None)
            .kind(egui::PopupKind::Menu)
            .layout(egui::Layout::top_down_justified(egui::Align::Min))
            .frame(menu_frame(pal))
            .gap(0.0)
            .show(|ui| menu(self, ui));
    }

    /// An icon-only button that runs `cmd`, lit when the setting is on.
    fn icon_cmd(&mut self, ui: &mut Ui, pal: &Palette, cmd: Cmd, ctx: &egui::Context) {
        let info = cmd.info();
        let resp = icon_button(ui, pal, info.icon, self.look(cmd, false), None);
        if super_tip(resp, &cmd.label(), info.keys, info.tip).clicked() {
            self.run(cmd, ctx);
        }
    }

    /// An icon button with a colour bar: the left part applies the last
    /// colour, the arrow opens the colour picker.
    fn color_split(&mut self, ui: &mut Ui, pal: &Palette, fill: bool) {
        let (icon, title, tip, none) = if fill {
            (Icon::FillColor, "Fill Color", "Colour the background of the selected cells.", "No Fill")
        } else {
            (Icon::FontColor, "Font Color", "Colour the text.", "Automatic")
        };
        let last = if fill { self.fill_pick } else { self.font_color_pick };
        let look = Look { enabled: true, checked: false, menu: true };
        let resp = icon_button(ui, pal, icon, look, Some(Color32::from_rgb(last[0], last[1], last[2])));
        let on_arrow = resp.interact_pointer_pos().is_some_and(|p| p.x > resp.rect.right() - 12.0);
        let id = Id::unique(("color_menu", fill));
        let mut pick: Option<Option<[u8; 3]>> = None;
        if resp.clicked() {
            if on_arrow {
                Popup::toggle_id(ui.ctx(), id);
            } else {
                pick = Some(Some(last));
            }
        }
        let resp = super_tip(resp, title, "", tip);
        Popup::from_response(&resp)
            .id(id)
            .open_memory(None)
            .kind(egui::PopupKind::Menu)
            .frame(menu_frame(pal))
            .gap(0.0)
            .show(|ui| {
                ui.set_width(220.0);
                if let Some(p) = color_grid(ui, pal, none) {
                    pick = Some(p);
                    ui.close();
                }
            });
        if let Some(p) = pick {
            if let Some(c) = p {
                if fill {
                    self.fill_pick = c;
                } else {
                    self.font_color_pick = c;
                }
            }
            if fill {
                self.format("Fill color", move |f| f.fill = p);
            } else {
                self.format("Font color", move |f| f.color = p);
            }
        }
    }

    fn borders_menu(&mut self, ui: &mut Ui, pal: &Palette) {
        use potatosheet::app::BorderKind as K;
        use potatosheet::model::layout::{Edge, LineStyle};
        let rows: [(K, LineStyle, &str); 10] = [
            (K::Bottom, LineStyle::Thin, "Bottom Border"),
            (K::Top, LineStyle::Thin, "Top Border"),
            (K::Left, LineStyle::Thin, "Left Border"),
            (K::Right, LineStyle::Thin, "Right Border"),
            (K::None, LineStyle::Thin, "No Border"),
            (K::All, LineStyle::Thin, "All Borders"),
            (K::Outside, LineStyle::Thin, "Outside Borders"),
            (K::Outside, LineStyle::Thick, "Thick Outside Borders"),
            (K::Bottom, LineStyle::Double, "Bottom Double Border"),
            (K::Bottom, LineStyle::Thick, "Thick Bottom Border"),
        ];
        for (kind, style, label) in rows {
            if menu_row(ui, pal, Icon::Borders, label, "", true, None).clicked() {
                ui.close();
                self.run_data(|s| s.set_borders(kind, Edge { style, color: None }));
            }
        }
        ui.separator();
        if menu_row(ui, pal, Icon::Format, "More Borders…", "Ctrl+1", true, None).clicked() {
            ui.close();
            let ctx = ui.ctx().clone();
            self.run(Cmd::FormatCells, &ctx);
        }
    }

    fn font_size_box(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let now = self.state.format_here().points();
        let mut pick = None;
        egui::ComboBox::from_id_salt("ribbon_font_size")
            .width(46.0)
            .selected_text(format!("{}", now))
            .show_ui(ui, |ui| {
                for s in super::commands::FONT_SIZES {
                    if ui.selectable_label((s - now).abs() < 0.01, format!("{}", s)).clicked() {
                        pick = Some(s);
                    }
                }
            })
            .response
            .on_hover_text("Font size");
        if let Some(s) = pick {
            self.set_font_size(s, ctx);
        }
    }

    fn number_format_box(&mut self, ui: &mut Ui) {
        use potatosheet::model::layout::NUMBER_FORMATS;
        let code = self.state.format_here().code().to_string();
        let name = NUMBER_FORMATS.iter().find(|(_, c)| *c == code).map_or("Custom", |(n, _)| n);
        let mut pick = None;
        egui::ComboBox::from_id_salt("ribbon_number_format")
            .width(112.0)
            .selected_text(name)
            .show_ui(ui, |ui| {
                for (n, c) in NUMBER_FORMATS {
                    if ui.selectable_label(*c == code, *n).clicked() {
                        pick = Some(*c);
                    }
                }
            })
            .response
            .on_hover_text("Number format: how numbers, dates and times look");
        if let Some(c) = pick {
            self.run_data(|s| s.set_number_format(c));
        }
    }

    /// A menu row that runs `cmd`, then closes the menu.
    pub fn item(&mut self, ui: &mut Ui, pal: &Palette, cmd: Cmd, ctx: &egui::Context) {
        let label = cmd.label();
        self.item_as(ui, pal, cmd, &label, ctx);
    }

    pub fn item_as(&mut self, ui: &mut Ui, pal: &Palette, cmd: Cmd, label: &str, ctx: &egui::Context) {
        let info = cmd.info();
        let checked = self.cmd_checked(cmd);
        let icon = if matches!(cmd, Cmd::Theme(_)) { Icon::Blank } else { info.icon };
        if menu_row(ui, pal, icon, label, info.keys, self.cmd_enabled(cmd), checked).on_hover_text(info.tip).clicked() {
            ui.close();
            self.run(cmd, ctx);
        }
    }

    pub fn render_ribbon(&mut self, ui: &mut Ui, pal: &Palette) {
        let ctx = ui.ctx().clone();
        // ---- tab row
        egui::Frame::new().fill(pal.chrome_bg).inner_margin(egui::Margin { left: 8, right: 8, top: 4, bottom: 2 }).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                // File: opens the backstage view.
                let font = FontId::proportional(13.0);
                let fw = ui.painter().layout_no_wrap("File".into(), font.clone(), pal.on_brand).size().x + 24.0;
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(fw, 26.0), Sense::click());
                let fill = if resp.hovered() { pal.brand_strong } else { pal.brand };
                ui.painter().rect_filled(rect, CornerRadius::same(4), fill);
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, "File", font.clone(), pal.on_brand);
                if super_tip(resp, "File", "", "New, open, save, export, recent files and options.").clicked() {
                    self.run(Cmd::FileMenu, &ctx);
                }
                ui.add_space(4.0);
                for (tab, label) in TABS {
                    let active = self.ribbon_tab == tab;
                    let tw = ui.painter().layout_no_wrap(label.into(), font.clone(), pal.chrome_text).size().x;
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(tw + 20.0, 26.0), Sense::click());
                    if resp.hovered() && !active {
                        ui.painter().rect_filled(rect, CornerRadius::same(4), pal.button_hover);
                    }
                    let color = if active { pal.tab_text_active } else { pal.chrome_text };
                    ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, font.clone(), color);
                    if active {
                        // A second pass makes the active name read bolder.
                        ui.painter().text(rect.center() + Vec2::new(0.4, 0.0), Align2::CENTER_CENTER, label, font.clone(), color);
                        if !self.ribbon_collapsed {
                            let bar = Rect::from_center_size(Pos2::new(rect.center().x, rect.bottom() - 1.5), Vec2::new(tw, 3.0));
                            ui.painter().rect_filled(bar, CornerRadius::same(2), pal.accent);
                        }
                    }
                    if resp.double_clicked() {
                        self.ribbon_collapsed = !self.ribbon_collapsed;
                    } else if resp.clicked() {
                        self.ribbon_tab = tab;
                        self.ribbon_collapsed = false;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let icon = if self.ribbon_collapsed { Icon::ChevronDown } else { Icon::Collapse };
                    let tip = if self.ribbon_collapsed { "Show the ribbon" } else { "Collapse the ribbon" };
                    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(rect, CornerRadius::same(4), pal.button_hover);
                    }
                    icons::paint(ui.painter(), rect.shrink(6.0), icon, ink(pal));
                    if super_tip(resp, tip, Cmd::ToggleRibbon.info().keys, "Double-click a tab to do the same.").clicked() {
                        self.ribbon_collapsed = !self.ribbon_collapsed;
                    }
                });
            });
        });
        if self.ribbon_collapsed {
            return;
        }
        // ---- the ribbon itself: a rounded card
        egui::Frame::new().fill(pal.chrome_bg).inner_margin(egui::Margin { left: 8, right: 8, top: 0, bottom: 6 }).show(ui, |ui| {
            egui::Frame::new()
                .fill(pal.ribbon_bg)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin { left: 6, right: 6, top: 4, bottom: 2 })
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    egui::ScrollArea::horizontal()
                        .id_salt("ribbon_scroll")
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                match self.ribbon_tab {
                                    RibbonTab::Home => self.tab_home(ui, pal, &ctx),
                                    RibbonTab::Insert => self.tab_insert(ui, pal, &ctx),
                                    RibbonTab::Formulas => self.tab_formulas(ui, pal, &ctx),
                                    RibbonTab::Data => self.tab_data(ui, pal, &ctx),
                                    RibbonTab::Review => self.tab_review(ui, pal, &ctx),
                                    RibbonTab::View => self.tab_view(ui, pal, &ctx),
                                    RibbonTab::Help => self.tab_help(ui, pal, &ctx),
                                }
                            });
                        });
                });
        });
    }

    // ------------------------------------------------------------- menus

    pub fn autosum_menu(&mut self, ui: &mut Ui, pal: &Palette, ctx: &egui::Context) {
        for (cmd, label) in [(Cmd::AutoSum, "Sum"), (Cmd::Average, "Average"), (Cmd::CountNumbers, "Count Numbers"), (Cmd::Max, "Max"), (Cmd::Min, "Min")] {
            self.item_as(ui, pal, cmd, label, ctx);
        }
        ui.separator();
        self.item_as(ui, pal, Cmd::InsertFunction, "More Functions…", ctx);
    }

    fn cond_format_menu(&mut self, ui: &mut Ui, pal: &Palette, ctx: &egui::Context) {
        menu_header(ui, pal, "Highlight Cells Rules");
        for kind in ["value", "text", "duplicates"] {
            self.item(ui, pal, Cmd::CondFormat(kind), ctx);
        }
        menu_header(ui, pal, "Top/Bottom Rules");
        for kind in ["top", "average"] {
            self.item(ui, pal, Cmd::CondFormat(kind), ctx);
        }
        menu_header(ui, pal, "More Rules");
        for kind in ["blanks", "errors", "formula"] {
            self.item(ui, pal, Cmd::CondFormat(kind), ctx);
        }
        menu_header(ui, pal, "Data Bars and Color Scales");
        for kind in ["bar", "scale"] {
            self.item(ui, pal, Cmd::CondFormat(kind), ctx);
        }
        ui.separator();
        self.item_as(ui, pal, Cmd::ManageRules, "Manage Rules…", ctx);
        self.item_as(ui, pal, Cmd::ClearRules, "Clear Rules from Selected Cells", ctx);
    }

    fn sort_filter_menu(&mut self, ui: &mut Ui, pal: &Palette, ctx: &egui::Context) {
        self.item(ui, pal, Cmd::SortAsc, ctx);
        self.item(ui, pal, Cmd::SortDesc, ctx);
        self.item_as(ui, pal, Cmd::CustomSort, "Custom Sort…", ctx);
        ui.separator();
        self.item(ui, pal, Cmd::Filter, ctx);
        self.item(ui, pal, Cmd::ClearFilter, ctx);
        self.item(ui, pal, Cmd::Reapply, ctx);
    }

    fn find_menu(&mut self, ui: &mut Ui, pal: &Palette, ctx: &egui::Context) {
        self.item_as(ui, pal, Cmd::Find, "Find…", ctx);
        self.item_as(ui, pal, Cmd::Replace, "Replace…", ctx);
        self.item_as(ui, pal, Cmd::GoTo, "Go To…", ctx);
        ui.separator();
        self.item_as(ui, pal, Cmd::NextNote, "Next Note", ctx);
        self.item_as(ui, pal, Cmd::NextInvalid, "Next Invalid Cell", ctx);
        self.item_as(ui, pal, Cmd::CircularRefs, "Next Circular Reference", ctx);
        ui.separator();
        self.item(ui, pal, Cmd::SelectAll, ctx);
    }

    fn tab_color_menu(&mut self, ui: &mut Ui, pal: &Palette) {
        let name = self.state.sheet_name.clone();
        ui.horizontal_wrapped(|ui| {
            ui.set_max_width(200.0);
            for (label, [r, g, b]) in TAB_COLORS {
                let (rect, resp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                let c = Color32::from_rgb(r, g, b);
                ui.painter().rect_filled(rect.shrink(2.0), CornerRadius::same(3), c);
                if resp.hovered() {
                    ui.painter().rect_stroke(rect, CornerRadius::same(3), Stroke::new(1.5, pal.chrome_text), StrokeKind::Inside);
                }
                if resp.on_hover_text(label).clicked() {
                    let _ = self.state.set_tab_color(&name, Some([r, g, b]));
                    ui.close();
                }
            }
        });
        if menu_row(ui, pal, Icon::Cross, "No Color", "", true, None).clicked() {
            let _ = self.state.set_tab_color(&name, None);
            ui.close();
        }
    }

    fn unhide_sheet_menu(&mut self, ui: &mut Ui, pal: &Palette) {
        let hidden = self.state.hidden_sheets();
        if hidden.is_empty() {
            menu_row(ui, pal, Icon::Blank, "No hidden sheets", "", false, None);
        }
        for h in hidden {
            if menu_row(ui, pal, Icon::UnhideRows, &h, "", true, None).clicked() {
                if let Err(e) = self.state.unhide_sheet(&h) {
                    self.state.status_message = e;
                }
                ui.close();
            }
        }
    }

    fn format_menu(&mut self, ui: &mut Ui, pal: &Palette, ctx: &egui::Context) {
        menu_header(ui, pal, "Cell Size");
        self.item_as(ui, pal, Cmd::RowHeight, "Row Height…", ctx);
        self.item(ui, pal, Cmd::AutoFitRow, ctx);
        self.item_as(ui, pal, Cmd::ColumnWidth, "Column Width…", ctx);
        self.item(ui, pal, Cmd::FitColumn, ctx);
        self.item(ui, pal, Cmd::ResetWidths, ctx);
        menu_header(ui, pal, "Visibility");
        self.item(ui, pal, Cmd::HideRows, ctx);
        self.item(ui, pal, Cmd::UnhideRows, ctx);
        self.item(ui, pal, Cmd::HideCols, ctx);
        self.item(ui, pal, Cmd::UnhideCols, ctx);
        self.item(ui, pal, Cmd::HideSheet, ctx);
        ui.menu_button("      Unhide Sheet", |ui| self.unhide_sheet_menu(ui, pal));
        menu_header(ui, pal, "Organize Sheets");
        self.item(ui, pal, Cmd::RenameSheet, ctx);
        self.item(ui, pal, Cmd::DuplicateSheet, ctx);
        ui.menu_button("      Tab Color", |ui| self.tab_color_menu(ui, pal));
        menu_header(ui, pal, "Protection");
        let label = if self.state.sheet_protection().is_some() { "Unprotect Sheet…" } else { "Protect Sheet…" };
        self.item_as(ui, pal, Cmd::ProtectSheet, label, ctx);
        self.item(ui, pal, Cmd::LockCells, ctx);
        self.item(ui, pal, Cmd::UnlockCells, ctx);
        ui.separator();
        self.item_as(ui, pal, Cmd::FormatCells, "Format Cells…", ctx);
    }

    /// The functions of one category; a click puts one in the formula.
    fn function_menu(&mut self, ui: &mut Ui, pal: &Palette, names: &[&str]) {
        egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
            for &name in names {
                if menu_row(ui, pal, Icon::Blank, name, "", true, None).clicked() {
                    self.insert_function_call(name);
                    ui.close();
                }
            }
        });
    }

    fn category_button(&mut self, ui: &mut Ui, pal: &Palette, category: &str, icon: Icon) {
        let names = functions::categories().into_iter().find(|(c, _)| *c == category).map_or(&[][..], |(_, n)| n);
        let tip = format!("{} functions ({})", category, names.len());
        self.small_menu(ui, pal, icon, category, &tip, |app, ui| app.function_menu(ui, pal, names));
    }

    fn names_menu(&mut self, ui: &mut Ui, pal: &Palette) {
        let names = self.state.workbook.names();
        if names.is_empty() {
            menu_row(ui, pal, Icon::Blank, "No names yet", "", false, None);
        }
        for n in names {
            if menu_row(ui, pal, Icon::Names, &n.name, "", true, None).on_hover_text(format!("={}", n.refers_to)).clicked() {
                if self.state.editing && self.state.edit_buffer.starts_with('=') {
                    self.state.edit_buffer.push_str(&n.name);
                    self.focus_inline = self.edit_kind != super::EditKind::Bar;
                    self.focus_bar = self.edit_kind == super::EditKind::Bar;
                    self.caret_to_end = true;
                } else {
                    self.insert_template(&format!("={}", n.name));
                }
                ui.close();
            }
        }
    }

    pub fn zoom_menu(&mut self, ui: &mut Ui, pal: &Palette) {
        for z in [4.0, 2.0, 1.5, 1.25, 1.0, 0.75, 0.5, 0.25] {
            let on = (self.zoom - z).abs() < 0.005;
            if menu_row(ui, pal, Icon::Blank, &format!("{:.0}%", z * 100.0), "", true, Some(on)).clicked() {
                self.set_zoom(z);
                ui.close();
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            let mut pct = self.zoom * 100.0;
            if ui.add(egui::Slider::new(&mut pct, 25.0..=400.0).suffix("%").step_by(5.0)).changed() {
                self.set_zoom(pct / 100.0);
            }
        });
    }

    // -------------------------------------------------------------- tabs

    fn tab_home(&mut self, ui: &mut Ui, pal: &Palette, ctx: &egui::Context) {
        group(ui, pal, "Undo", |ui| {
            stack(ui, |ui| {
                self.small(ui, pal, Cmd::Undo, ctx);
                self.small(ui, pal, Cmd::Redo, ctx);
            });
        });
        group(ui, pal, "Clipboard", |ui| {
            self.big(ui, pal, Cmd::Paste, ctx);
            stack(ui, |ui| {
                self.small(ui, pal, Cmd::Cut, ctx);
                self.small(ui, pal, Cmd::Copy, ctx);
                self.small(ui, pal, Cmd::FormatPainter, ctx);
            });
        });
        group(ui, pal, "Font", |ui| {
            stack(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    self.font_size_box(ui, ctx);
                    self.icon_cmd(ui, pal, Cmd::FontBigger, ctx);
                    self.icon_cmd(ui, pal, Cmd::FontSmaller, ctx);
                });
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 1.0;
                    for cmd in [Cmd::Bold, Cmd::Italic, Cmd::Underline, Cmd::Strike] {
                        self.icon_cmd(ui, pal, cmd, ctx);
                    }
                    let look = Look { enabled: true, checked: false, menu: true };
                    let resp = super_tip(icon_button(ui, pal, Icon::Borders, look, None), "Borders", "", "Lines around and between the selected cells.");
                    Popup::menu(&resp).frame(menu_frame(pal)).show(|ui| self.borders_menu(ui, pal));
                    self.color_split(ui, pal, true);
                    self.color_split(ui, pal, false);
                });
            });
        });
        group(ui, pal, "Alignment", |ui| {
            stack(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 1.0;
                    for cmd in [Cmd::AlignTop, Cmd::AlignMiddle, Cmd::AlignBottom] {
                        self.icon_cmd(ui, pal, cmd, ctx);
                    }
                    ui.add_space(4.0);
                    self.small(ui, pal, Cmd::WrapText, ctx);
                });
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 1.0;
                    for cmd in [Cmd::AlignLeft, Cmd::AlignCenter, Cmd::AlignRight, Cmd::IndentLess, Cmd::IndentMore] {
                        self.icon_cmd(ui, pal, cmd, ctx);
                    }
                    ui.add_space(4.0);
                    self.split(ui, pal, Cmd::MergeCenter, ctx, |app, ui| {
                        app.item(ui, pal, Cmd::MergeCenter, ctx);
                        app.item(ui, pal, Cmd::MergeCells, ctx);
                        app.item(ui, pal, Cmd::Unmerge, ctx);
                    });
                });
            });
        });
        group(ui, pal, "Number", |ui| {
            stack(ui, |ui| {
                self.number_format_box(ui);
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 1.0;
                    for cmd in [Cmd::Currency, Cmd::Percent, Cmd::Comma, Cmd::MoreDecimals, Cmd::FewerDecimals] {
                        self.icon_cmd(ui, pal, cmd, ctx);
                    }
                });
            });
        });
        group(ui, pal, "Styles", |ui| {
            self.big_menu(ui, pal, Icon::CondFormat, "Conditional Formatting", "Colour cells by their values: highlights, data bars, colour scales.", |app, ui| {
                app.cond_format_menu(ui, pal, ctx)
            });
            self.big_as(ui, pal, Cmd::CreateTable, "Format as Table", ctx);
        });
        group(ui, pal, "Cells", |ui| {
            self.big_menu(ui, pal, Icon::Insert, "Insert", "Insert rows, columns, sheets, pictures, functions, tables and notes.", |app, ui| {
                app.item(ui, pal, Cmd::InsertRows, ctx);
                app.item(ui, pal, Cmd::InsertCols, ctx);
                app.item_as(ui, pal, Cmd::InsertSheet, "Insert Sheet", ctx);
                app.item_as(ui, pal, Cmd::InsertPicture, "Insert Picture…", ctx);
                app.item_as(ui, pal, Cmd::InsertChart, "Insert Chart…", ctx);
                app.item_as(ui, pal, Cmd::InsertFunction, "Insert Function…", ctx);
                app.item_as(ui, pal, Cmd::CreateTable, "Insert Table…", ctx);
                app.item_as(ui, pal, Cmd::NewNote, "Insert Note…", ctx);
            });
            self.big_menu(ui, pal, Icon::Delete, "Delete", "Delete rows, columns, sheets, contents, notes and rules.", |app, ui| {
                app.item(ui, pal, Cmd::DeleteRows, ctx);
                app.item(ui, pal, Cmd::DeleteCols, ctx);
                app.item(ui, pal, Cmd::DeleteSheet, ctx);
                app.item(ui, pal, Cmd::ClearContents, ctx);
                app.item(ui, pal, Cmd::DeleteNote, ctx);
                app.item_as(ui, pal, Cmd::ClearRules, "Clear Formatting Rules", ctx);
                app.item(ui, pal, Cmd::ClearValidation, ctx);
            });
            self.big_menu(ui, pal, Icon::Format, "Format", "Column widths, row heights, visibility, sheets and protection.", |app, ui| {
                app.format_menu(ui, pal, ctx)
            });
        });
        group(ui, pal, "Editing", |ui| {
            stack(ui, |ui| {
                self.split(ui, pal, Cmd::AutoSum, ctx, |app, ui| app.autosum_menu(ui, pal, ctx));
                self.small_menu(ui, pal, Icon::Fill, "Fill", "Copy cells down or right (or drag the fill handle).", |app, ui| {
                    app.item_as(ui, pal, Cmd::FillDown, "Down", ctx);
                    app.item_as(ui, pal, Cmd::FillRight, "Right", ctx);
                });
                self.small_menu(ui, pal, Icon::Clear, "Clear", "Clear contents, formats, rules or notes.", |app, ui| {
                    app.item(ui, pal, Cmd::ClearAll, ctx);
                    app.item(ui, pal, Cmd::ClearFormats, ctx);
                    app.item(ui, pal, Cmd::ClearContents, ctx);
                    app.item_as(ui, pal, Cmd::ClearRules, "Clear Formatting Rules", ctx);
                    app.item(ui, pal, Cmd::ClearValidation, ctx);
                    app.item_as(ui, pal, Cmd::DeleteNote, "Clear Note", ctx);
                });
            });
            self.big_menu(ui, pal, Icon::Sort, "Sort & Filter", "Sort and filter the data.", |app, ui| app.sort_filter_menu(ui, pal, ctx));
            self.big_menu(ui, pal, Icon::Find, "Find & Select", "Find, replace and go to cells.", |app, ui| app.find_menu(ui, pal, ctx));
        });
    }

    fn tab_insert(&mut self, ui: &mut Ui, pal: &Palette, ctx: &egui::Context) {
        group(ui, pal, "Tables", |ui| {
            self.big(ui, pal, Cmd::PivotTable, ctx);
            self.big(ui, pal, Cmd::CreateTable, ctx);
        });
        group(ui, pal, "Charts", |ui| {
            self.big(ui, pal, Cmd::InsertChart, ctx);
        });
        group(ui, pal, "Illustrations", |ui| {
            self.big(ui, pal, Cmd::InsertPicture, ctx);
            stack(ui, |ui| {
                self.small(ui, pal, Cmd::BringToFront, ctx);
                self.small(ui, pal, Cmd::SendToBack, ctx);
                self.small(ui, pal, Cmd::DeletePicture, ctx);
            });
        });
        group(ui, pal, "Cells", |ui| {
            stack(ui, |ui| {
                self.small_as(ui, pal, Cmd::InsertRows, "Rows", ctx);
                self.small_as(ui, pal, Cmd::InsertCols, "Columns", ctx);
            });
        });
        group(ui, pal, "Functions", |ui| self.big_as(ui, pal, Cmd::InsertFunction, "Function", ctx));
        group(ui, pal, "Notes", |ui| {
            let (c, r) = self.state.cursor();
            let label = if self.state.has_note(c, r) { "Edit Note" } else { "Note" };
            self.big_as(ui, pal, Cmd::NewNote, label, ctx);
        });
        group(ui, pal, "Sheets", |ui| {
            self.big(ui, pal, Cmd::InsertSheet, ctx);
            stack(ui, |ui| {
                self.small_as(ui, pal, Cmd::DuplicateSheet, "Duplicate", ctx);
                self.small_as(ui, pal, Cmd::RenameSheet, "Rename", ctx);
                self.small_menu(ui, pal, Icon::TabColor, "Tab Color", "Colour this sheet's tab.", |app, ui| app.tab_color_menu(ui, pal));
            });
        });
        group(ui, pal, "Names", |ui| self.big(ui, pal, Cmd::DefineName, ctx));
    }

    fn tab_formulas(&mut self, ui: &mut Ui, pal: &Palette, ctx: &egui::Context) {
        group(ui, pal, "Function Library", |ui| {
            self.big(ui, pal, Cmd::InsertFunction, ctx);
            self.big_menu(ui, pal, Icon::AutoSum, "AutoSum", "Sum, average, count, max or min of the selection.", |app, ui| {
                app.autosum_menu(ui, pal, ctx)
            });
            stack(ui, |ui| {
                self.category_button(ui, pal, "Financial", Icon::Financial);
                self.category_button(ui, pal, "Logical", Icon::Logical);
                self.category_button(ui, pal, "Text", Icon::Text);
            });
            stack(ui, |ui| {
                self.category_button(ui, pal, "Date & Time", Icon::DateTime);
                self.category_button(ui, pal, "Lookup & Reference", Icon::Lookup);
                self.category_button(ui, pal, "Math & Trig", Icon::MathTrig);
            });
            stack(ui, |ui| {
                self.small_menu(ui, pal, Icon::Statistical, "More Functions", "Statistical, engineering, information and pattern functions.", |app, ui| {
                    for cat in ["Statistical", "Engineering", "Information", "Patterns & Regex"] {
                        let names = functions::categories().into_iter().find(|(c, _)| *c == cat).map_or(&[][..], |(_, n)| n);
                        ui.menu_button(format!("{} ({})", cat, names.len()), |ui| app.function_menu(ui, pal, names));
                    }
                });
            });
        });
        group(ui, pal, "Defined Names", |ui| {
            self.big(ui, pal, Cmd::NameManager, ctx);
            stack(ui, |ui| {
                self.small(ui, pal, Cmd::DefineName, ctx);
                self.small_menu(ui, pal, Icon::Names, "Use in Formula", "Put a defined name in the formula.", |app, ui| app.names_menu(ui, pal));
            });
        });
        group(ui, pal, "Formula Auditing", |ui| {
            stack(ui, |ui| {
                self.small(ui, pal, Cmd::TracePrecedents, ctx);
                self.small(ui, pal, Cmd::TraceDependents, ctx);
                self.small(ui, pal, Cmd::RemoveArrows, ctx);
            });
            stack(ui, |ui| {
                self.small(ui, pal, Cmd::ShowFormulas, ctx);
                self.small(ui, pal, Cmd::ErrorOrigin, ctx);
                self.small(ui, pal, Cmd::EvaluateFormula, ctx);
            });
            stack(ui, |ui| self.small(ui, pal, Cmd::CircularRefs, ctx));
        });
        group(ui, pal, "Automate", |ui| {
            self.big(ui, pal, Cmd::RunScript, ctx);
        });
    }

    fn tab_data(&mut self, ui: &mut Ui, pal: &Palette, ctx: &egui::Context) {
        group(ui, pal, "Get & Transform Data", |ui| {
            self.big_as(ui, pal, Cmd::Open, "From File", ctx);
            self.big(ui, pal, Cmd::RefreshAll, ctx);
        });
        group(ui, pal, "Sort & Filter", |ui| {
            stack(ui, |ui| {
                self.small(ui, pal, Cmd::SortAsc, ctx);
                self.small(ui, pal, Cmd::SortDesc, ctx);
            });
            self.big_as(ui, pal, Cmd::CustomSort, "Sort", ctx);
            self.big(ui, pal, Cmd::Filter, ctx);
            stack(ui, |ui| {
                self.small(ui, pal, Cmd::ClearFilter, ctx);
                self.small(ui, pal, Cmd::Reapply, ctx);
            });
        });
        group(ui, pal, "Data Tools", |ui| {
            self.big(ui, pal, Cmd::TextToColumns, ctx);
            stack(ui, |ui| {
                self.small(ui, pal, Cmd::FlashFill, ctx);
                self.small(ui, pal, Cmd::RemoveDuplicates, ctx);
                self.small_menu(ui, pal, Icon::Validation, "Data Validation", "Rules for what may be typed, and drop-down lists.", |app, ui| {
                    app.item_as(ui, pal, Cmd::DataValidation, "Data Validation…", ctx);
                    app.item(ui, pal, Cmd::CircleInvalid, ctx);
                    app.item(ui, pal, Cmd::NextInvalid, ctx);
                    app.item(ui, pal, Cmd::ClearValidation, ctx);
                });
            });
        });
        group(ui, pal, "Forecast", |ui| {
            self.big_menu(ui, pal, Icon::Goal, "What-If Analysis", "Try values to reach a result.", |app, ui| {
                app.item_as(ui, pal, Cmd::GoalSeek, "Goal Seek…", ctx);
            });
        });
        group(ui, pal, "Outline", |ui| {
            stack(ui, |ui| {
                self.small(ui, pal, Cmd::HideRows, ctx);
                self.small(ui, pal, Cmd::UnhideRows, ctx);
            });
        });
    }

    fn tab_review(&mut self, ui: &mut Ui, pal: &Palette, ctx: &egui::Context) {
        group(ui, pal, "Notes", |ui| {
            let (c, r) = self.state.cursor();
            let label = if self.state.has_note(c, r) { "Edit Note" } else { "New Note" };
            self.big_as(ui, pal, Cmd::NewNote, label, ctx);
            stack(ui, |ui| {
                self.small_as(ui, pal, Cmd::DeleteNote, "Delete", ctx);
                self.small_as(ui, pal, Cmd::PrevNote, "Previous", ctx);
                self.small_as(ui, pal, Cmd::NextNote, "Next", ctx);
            });
        });
        group(ui, pal, "Protect", |ui| {
            let sheet = if self.state.sheet_protection().is_some() { "Unprotect Sheet" } else { "Protect Sheet" };
            self.big_as(ui, pal, Cmd::ProtectSheet, sheet, ctx);
            let book = if self.state.workbook_protected() { "Unprotect Workbook" } else { "Protect Workbook" };
            self.big_as(ui, pal, Cmd::ProtectWorkbook, book, ctx);
            stack(ui, |ui| {
                self.small(ui, pal, Cmd::LockCells, ctx);
                self.small(ui, pal, Cmd::UnlockCells, ctx);
                self.small_menu(ui, pal, Icon::HideRows, "Hide Formulas", "Hide the selection's formulas while the sheet is protected.", |app, ui| {
                    app.item(ui, pal, Cmd::HideFormulaCells, ctx);
                    app.item(ui, pal, Cmd::ShowFormulaCells, ctx);
                });
            });
        });
        group(ui, pal, "Compare", |ui| {
            self.big(ui, pal, Cmd::Snapshots, ctx);
            self.big(ui, pal, Cmd::CompareLast, ctx);
            stack(ui, |ui| {
                self.small_as(ui, pal, Cmd::PrevChange, "Previous", ctx);
                self.small_as(ui, pal, Cmd::NextChange, "Next", ctx);
                self.small_as(ui, pal, Cmd::ChangeReport, "Report", ctx);
            });
            stack(ui, |ui| self.small_as(ui, pal, Cmd::CloseCompare, "Close", ctx));
        });
    }

    fn tab_view(&mut self, ui: &mut Ui, pal: &Palette, ctx: &egui::Context) {
        group(ui, pal, "Show", |ui| {
            stack(ui, |ui| {
                self.small(ui, pal, Cmd::Gridlines, ctx);
                self.small(ui, pal, Cmd::Headings, ctx);
                self.small(ui, pal, Cmd::FormulaBarShown, ctx);
            });
        });
        group(ui, pal, "Window", |ui| {
            let label = if self.state.layout_here().freeze.is_some() { "Unfreeze Panes" } else { "Freeze Panes" };
            self.big_menu(ui, pal, Icon::Freeze, label, "Keep rows and columns in view while the rest scrolls.", |app, ui| {
                app.item_as(ui, pal, Cmd::FreezePanes, label, ctx);
                app.item(ui, pal, Cmd::FreezeTopRow, ctx);
                app.item(ui, pal, Cmd::FreezeFirstCol, ctx);
            });
        });
        group(ui, pal, "Zoom", |ui| {
            self.big_menu(ui, pal, Icon::Zoom, "Zoom", "Pick a zoom level.", |app, ui| app.zoom_menu(ui, pal));
            self.big(ui, pal, Cmd::Zoom100, ctx);
            self.big(ui, pal, Cmd::ZoomSelection, ctx);
        });
        group(ui, pal, "Appearance", |ui| {
            self.big_menu(ui, pal, Icon::Theme, "Theme", "Light, dark, high contrast or warm.", |app, ui| {
                for t in Theme::ALL {
                    app.item(ui, pal, Cmd::Theme(t), ctx);
                }
            });
            ui.vertical(|ui| {
                ui.add_space(4.0);
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.horizontal(|ui| {
                    ui.add_sized([78.0, 18.0], egui::Label::new(RichText::new("Row height").size(12.0).color(pal.chrome_text)));
                    ui.add(egui::Slider::new(&mut self.row_height, 14.0..=48.0).step_by(1.0).suffix(" px")).on_hover_text("Height of rows you have not resized, at 100% zoom");
                });
                ui.horizontal(|ui| {
                    ui.add_sized([78.0, 18.0], egui::Label::new(RichText::new("Column width").size(12.0).color(pal.chrome_text)));
                    ui.add(egui::Slider::new(&mut self.default_col_width, 24.0..=240.0).step_by(1.0).suffix(" px")).on_hover_text("Width of columns you have not resized, on sheets without their own default");
                });
            });
        });
        group(ui, pal, "Columns", |ui| {
            stack(ui, |ui| {
                let label = format!("AutoFit Column {}", potatosheet::app::col_label(self.state.cursor_col));
                self.small_as(ui, pal, Cmd::FitColumn, &label, ctx);
                self.small(ui, pal, Cmd::ResetWidths, ctx);
            });
        });
        group(ui, pal, "Screen", |ui| {
            self.big(ui, pal, Cmd::Fullscreen, ctx);
            self.big(ui, pal, Cmd::Options, ctx);
        });
    }

    fn tab_help(&mut self, ui: &mut Ui, pal: &Palette, ctx: &egui::Context) {
        group(ui, pal, "Help", |ui| {
            self.big(ui, pal, Cmd::Shortcuts, ctx);
            self.big_as(ui, pal, Cmd::Search, "Search Commands", ctx);
            self.big_as(ui, pal, Cmd::About, "About", ctx);
        });
        group(ui, pal, "Settings", |ui| self.big(ui, pal, Cmd::Options, ctx));
    }
}
