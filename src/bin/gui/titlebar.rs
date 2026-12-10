//! The title bar: Quick Access Toolbar, AutoSave switch, the file name,
//! command search and (where the app draws its own frame) the window
//! buttons and resize edges.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Key, Modifiers, Order, Pos2, Rect, Response, Sense, Stroke,
    StrokeKind, Ui, Vec2, ViewportCommand,
};
use eframe::egui::viewport::ResizeDirection;
use potatosheet::formula::functions;
use potatosheet::model::address::parse_a1;
use potatosheet::settings::Theme;

use super::commands::{keys_text, matches, Cmd};
use super::icons::{self, Icon, Ink};
use super::ribbon::menu_row;
use super::{FileMode, Palette, PotatoApp};

pub const TITLE_H: f32 = 38.0;

/// Width kept free on macOS for the window's own traffic-light buttons.
const MAC_BUTTONS_W: f32 = 76.0;

/// How the window is framed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frame {
    /// macOS: our title bar under the native buttons.
    MacUnified,
    /// Windows and Linux: no system frame; we draw the buttons and edges.
    Custom,
    /// The system's own title bar and frame (POTATOSHEET_NATIVE_FRAME=1).
    Native,
}

impl Frame {
    pub fn pick() -> Frame {
        if std::env::var_os("POTATOSHEET_NATIVE_FRAME").is_some_and(|v| !v.is_empty() && v != "0") {
            Frame::Native
        } else if cfg!(target_os = "macos") {
            Frame::MacUnified
        } else {
            Frame::Custom
        }
    }
}

/// The command search box.
#[derive(Default)]
pub struct Search {
    pub text: String,
    /// Ask for keyboard focus next frame (Alt+Q).
    pub focus: bool,
    pub selected: usize,
    pub open: bool,
    /// Where the results were drawn last frame.
    results_rect: Option<Rect>,
}

#[derive(Debug, Clone, PartialEq)]
enum Hit {
    Cmd(Cmd),
    GoTo(String),
    Function(&'static str),
}

fn search_id() -> Id {
    Id::unique("potato_command_search")
}

impl PotatoApp {
    fn search_hits(&self, query: &str) -> Vec<Hit> {
        let q = query.trim();
        if q.is_empty() {
            return [Cmd::Find, Cmd::InsertFunction, Cmd::Filter, Cmd::PivotTable, Cmd::CreateTable, Cmd::Snapshots, Cmd::Shortcuts]
                .into_iter()
                .map(Hit::Cmd)
                .collect();
        }
        let mut hits = Vec::new();
        let upper = q.to_ascii_uppercase();
        let is_ref = !q.contains(' ')
            && upper.split(':').count() <= 2
            && upper.split(':').all(|part| parse_a1(part.trim_start_matches('$')).is_some());
        if is_ref || self.state.workbook.name_target(q, &self.state.sheet_name).is_some() {
            hits.push(Hit::GoTo(q.to_string()));
        }
        hits.extend(Cmd::searchable().into_iter().filter(|&c| matches(c, q)).take(8).map(Hit::Cmd));
        if q.len() >= 2 && !q.contains(' ') {
            let mut fns: Vec<&'static str> = functions::all_names().filter(|n| n.starts_with(&upper)).collect();
            fns.sort_by_key(|n| (n.len(), *n));
            hits.extend(fns.into_iter().take(4).map(Hit::Function));
        }
        hits
    }

    fn run_hit(&mut self, hit: Hit, ctx: &egui::Context) {
        match hit {
            Hit::Cmd(cmd) => {
                if self.cmd_enabled(cmd) {
                    self.run(cmd, ctx);
                }
            }
            Hit::GoTo(target) => {
                if self.state.commit_edit() {
                    match self.state.goto(&target) {
                        Ok(()) => self.scroll_to_cursor = true,
                        Err(e) => self.state.status_message = e,
                    }
                }
            }
            Hit::Function(name) => self.insert_function_call(name),
        }
    }

    pub fn render_title_bar(&mut self, ui: &mut Ui, pal: &Palette) {
        let ctx = ui.ctx().clone();
        let frame = self.frame;
        let (bar, bar_resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), TITLE_H), Sense::click_and_drag());
        ui.painter().rect_filled(bar, 0.0, pal.brand);
        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));

        // Drag the window by its title bar; double-click to maximize.
        if frame != Frame::Native {
            if bar_resp.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            if bar_resp.double_clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
            }
        }

        let mono = Ink::mono(pal.on_brand, pal.brand);
        let mut x = bar.left() + if frame == Frame::MacUnified && !fullscreen { MAC_BUTTONS_W } else { 10.0 };
        let cy = bar.center().y;

        // Logo.
        let logo = Rect::from_center_size(Pos2::new(x + 11.0, cy), Vec2::splat(22.0));
        self.paint_logo(ui, logo);
        x = logo.right() + 10.0;

        // AutoSave switch.
        let font = FontId::proportional(12.0);
        let label_w = ui.painter().layout_no_wrap("AutoSave".into(), font.clone(), pal.on_brand).size().x;
        let auto_rect = Rect::from_min_size(Pos2::new(x, cy - 12.0), Vec2::new(label_w + 48.0, 24.0));
        let auto = ui.interact(auto_rect, Id::unique("title_autosave"), Sense::click());
        let on = self.state.settings.saving.autosave;
        if auto.hovered() {
            ui.painter().rect_filled(auto_rect, CornerRadius::same(4), pal.on_brand.gamma_multiply(0.12));
        }
        ui.painter().text(Pos2::new(x + 6.0, cy), Align2::LEFT_CENTER, "AutoSave", font.clone(), pal.on_brand);
        let track = Rect::from_min_size(Pos2::new(x + label_w + 12.0, cy - 8.0), Vec2::new(30.0, 16.0));
        if on {
            ui.painter().rect_filled(track, CornerRadius::same(8), pal.on_brand);
        } else {
            ui.painter().rect_stroke(track, CornerRadius::same(8), Stroke::new(1.2, pal.on_brand), StrokeKind::Inside);
        }
        let knob_x = if on { track.right() - 8.0 } else { track.left() + 8.0 };
        ui.painter().circle_filled(Pos2::new(knob_x, cy), 5.0, if on { pal.brand } else { pal.on_brand });
        let interval = self.state.settings.saving.autosave_interval_secs;
        let tip = if on {
            format!("AutoSave is on: a recovery copy is kept every {} seconds. Click to turn off.", interval)
        } else {
            "AutoSave is off. Click to keep a recovery copy as you work.".to_string()
        };
        if auto.on_hover_text(tip).clicked() {
            self.update_settings(|s| s.saving.autosave = !on);
        }
        x = auto_rect.right() + 6.0;

        // Quick Access Toolbar.
        for cmd in [Cmd::Save, Cmd::Undo, Cmd::Redo] {
            let r = Rect::from_center_size(Pos2::new(x + 15.0, cy), Vec2::new(30.0, 28.0));
            let enabled = self.cmd_enabled(cmd);
            let resp = chrome_button(ui, pal, r, Id::unique(("qat", cmd.info().label)), cmd.info().icon, enabled, None);
            let info = cmd.info();
            let tip = if info.keys.is_empty() { info.label.to_string() } else { format!("{} ({})", info.label, keys_text(info.keys)) };
            if resp.on_hover_text(tip).clicked() && enabled {
                self.run(cmd, &ctx);
            }
            x = r.right();
        }
        let qat_end = x + 10.0;

        // Right side: theme, options and the window buttons.
        let mut right = bar.right();
        if frame == Frame::Custom {
            let w = 46.0;
            let close = Rect::from_min_max(Pos2::new(right - w, bar.top()), Pos2::new(right, bar.bottom()));
            let max = close.translate(Vec2::new(-w, 0.0));
            let min = max.translate(Vec2::new(-w, 0.0));
            if chrome_button(ui, pal, min, Id::unique("win_min"), Icon::Minimize, true, Some(0.0)).on_hover_text("Minimize").clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
            let (icon, tip) = if maximized { (Icon::Restore, "Restore Down") } else { (Icon::Maximize, "Maximize") };
            if chrome_button(ui, pal, max, Id::unique("win_max"), icon, true, Some(0.0)).on_hover_text(tip).clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
            }
            let close_resp = ui.interact(close, Id::unique("win_close"), Sense::click());
            let hot = close_resp.hovered();
            if hot {
                ui.painter().rect_filled(close, 0.0, Color32::from_rgb(196, 43, 28));
            }
            let ink = Ink::mono(if hot { Color32::WHITE } else { pal.on_brand }, pal.brand);
            icons::paint(ui.painter(), Rect::from_center_size(close.center(), Vec2::splat(14.0)), Icon::WinClose, ink);
            if close_resp.on_hover_text("Close").clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            right = min.left() - 4.0;
        } else {
            right -= 8.0;
        }
        let theme = self.state.settings.display.theme;
        let opts = Rect::from_center_size(Pos2::new(right - 16.0, cy), Vec2::new(32.0, 28.0));
        if chrome_button(ui, pal, opts, Id::unique("title_options"), Icon::Options, true, None)
            .on_hover_text(format!("Options ({})", keys_text("Ctrl+,")))
            .clicked()
        {
            self.open_settings();
        }
        let themes = opts.translate(Vec2::new(-34.0, 0.0));
        let dark = theme == Theme::Dark;
        let theme_resp = chrome_button(ui, pal, themes, Id::unique("title_theme"), if dark { Icon::Sun } else { Icon::Moon }, true, None);
        if theme_resp.on_hover_text(if dark { "Switch to the light theme" } else { "Switch to the dark theme" }).clicked() {
            let next = if dark { Theme::Light } else { Theme::Dark };
            self.update_settings(|s| s.display.theme = next);
        }
        let right_end = themes.left() - 10.0;

        // Search: centred on the window when there is room.
        let avail = (right_end - qat_end).max(0.0);
        let name_room = 190.0;
        let search_w = (avail - name_room).clamp(0.0, 420.0);
        let mut search_left = bar.center().x - search_w / 2.0;
        search_left = search_left.max(qat_end + name_room).min(right_end - search_w);
        let search_rect = Rect::from_min_size(Pos2::new(search_left, cy - 13.0), Vec2::new(search_w, 26.0));

        // File name and save state, between the toolbar and the search box.
        let name_rect = Rect::from_min_max(Pos2::new(qat_end, bar.top() + 5.0), Pos2::new(search_left - 12.0, bar.bottom() - 5.0));
        if name_rect.width() > 60.0 {
            self.title_name(ui, pal, name_rect);
        }
        if search_w >= 140.0 {
            self.search_box(ui, pal, search_rect, mono);
        }
    }

    fn paint_logo(&mut self, ui: &mut Ui, rect: Rect) {
        self.load_logo(ui.ctx());
        ui.painter().rect_filled(rect, CornerRadius::same(5), Color32::from_rgb(252, 249, 242));
        if let Some(tex) = &self.logo {
            ui.painter().image(tex.id(), rect.shrink(1.0), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
    }

    /// "Book.xlsx • Saved", with a menu of file actions.
    fn title_name(&mut self, ui: &mut Ui, pal: &Palette, room: Rect) {
        let name = self.state.file_label();
        let status = if self.state.dirty { "Not saved" } else if self.state.file_path.is_some() { "Saved" } else { "Not saved yet" };
        let font = FontId::proportional(13.0);
        let small = FontId::proportional(12.0);
        let galley = ui.painter().layout_no_wrap(name.clone(), font.clone(), pal.on_brand);
        let status_text = format!("  •  {}", status);
        let sw = ui.painter().layout_no_wrap(status_text.clone(), small.clone(), pal.on_brand_subtle).size().x;
        let want = galley.size().x + sw + 30.0;
        let w = want.min(room.width());
        let rect = Rect::from_center_size(Pos2::new(room.left() + w / 2.0 + (room.width() - w).min(40.0), room.center().y), Vec2::new(w, room.height()));
        let resp = ui.interact(rect, Id::unique("title_name"), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(4), pal.on_brand.gamma_multiply(0.12));
        }
        let clip = ui.painter().with_clip_rect(rect.shrink(4.0));
        let mut x = rect.left() + 8.0;
        clip.galley(Pos2::new(x, rect.center().y - galley.size().y / 2.0), galley.clone(), pal.on_brand);
        x += galley.size().x;
        clip.text(Pos2::new(x, rect.center().y), Align2::LEFT_CENTER, &status_text, small, pal.on_brand_subtle);
        let tip = self.state.file_path.as_ref().map_or("Not saved yet".to_string(), |p| p.display().to_string());
        let resp = resp.on_hover_text(tip);
        egui::Popup::menu(&resp).show(|ui| {
            ui.set_min_width(300.0);
            ui.label(egui::RichText::new(&name).strong().size(14.0));
            let location = self.state.file_path.as_ref().and_then(|p| p.parent()).map_or("Not saved yet".into(), |p| p.display().to_string());
            ui.label(egui::RichText::new(location).small().color(pal.chrome_subtle));
            ui.separator();
            if menu_row(ui, pal, Icon::Save, "Save", "Ctrl+S", true, None).clicked() {
                ui.close();
                self.save();
            }
            if menu_row(ui, pal, Icon::SaveAs, "Save a Copy…", "Ctrl+Shift+S", true, None).clicked() {
                ui.close();
                self.state.commit_edit();
                self.open_file_dialog(FileMode::SaveAs);
            }
            let has_file = self.state.file_path.as_ref().is_some_and(|p| p.exists());
            if menu_row(ui, pal, Icon::Location, "Open File Location", "", has_file, None).clicked() {
                ui.close();
                if let Some(p) = self.state.file_path.clone() {
                    super::backstage::reveal(&p, &mut self.state.status_message);
                }
            }
            if menu_row(ui, pal, Icon::Snapshot, "Version History (Snapshots)…", "", true, None).clicked() {
                ui.close();
                self.run(Cmd::Snapshots, &ui.ctx().clone());
            }
        });
    }

    fn search_box(&mut self, ui: &mut Ui, pal: &Palette, rect: Rect, mono: Ink) {
        let ctx = ui.ctx().clone();
        let focused = ctx.memory(|m| m.has_focus(search_id()));
        let hits = if focused || self.search.open { self.search_hits(&self.search.text) } else { Vec::new() };
        if self.search.selected >= hits.len() {
            self.search.selected = 0;
        }

        // Keys the text field would otherwise use.
        let mut escape = false;
        if focused {
            ctx.input_mut(|i| {
                if i.consume_key(Modifiers::NONE, Key::ArrowDown) && !hits.is_empty() {
                    self.search.selected = (self.search.selected + 1) % hits.len();
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowUp) && !hits.is_empty() {
                    self.search.selected = (self.search.selected + hits.len() - 1) % hits.len();
                }
                escape = i.consume_key(Modifiers::NONE, Key::Escape);
            });
        }

        let fill = if focused { pal.ribbon_bg } else { pal.brand_strong };
        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
        if !focused {
            ui.painter().rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0, pal.on_brand.gamma_multiply(0.25)), StrokeKind::Inside);
        }
        let icon_ink = if focused { super::ink(pal) } else { mono };
        icons::paint(ui.painter(), Rect::from_center_size(Pos2::new(rect.left() + 16.0, rect.center().y), Vec2::splat(15.0)), Icon::Search, icon_ink);
        let text_rect = Rect::from_min_max(Pos2::new(rect.left() + 30.0, rect.top() + 3.0), Pos2::new(rect.right() - 8.0, rect.bottom() - 3.0));
        // The hint is painted here: egui draws hint text in its own colour,
        // which is unreadable on the green bar.
        if self.search.text.is_empty() {
            ui.painter().text(
                Pos2::new(text_rect.left() + 2.0, rect.center().y),
                Align2::LEFT_CENTER,
                format!("Search ({})", keys_text("Alt+Q")),
                egui::FontId::proportional(13.0),
                if focused { pal.chrome_subtle } else { pal.on_brand_subtle },
            );
        }
        let text_color = if focused { pal.chrome_text } else { pal.on_brand };
        let edit = egui::TextEdit::singleline(&mut self.search.text)
            .id(search_id())
            .frame(egui::Frame::NONE)
            .text_color(text_color)
            .align(Align2::LEFT_CENTER)
            .desired_width(text_rect.width());
        let resp = ui.put(text_rect, edit);
        if self.search.focus {
            resp.request_focus();
            self.search.focus = false;
            self.search.open = true;
        }
        if resp.changed() {
            self.search.selected = 0;
        }
        if resp.has_focus() {
            self.search.open = true;
        }
        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        // The text field may take Esc itself and give up focus.
        let escape = escape || (resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape)));
        if escape {
            self.close_search(&ctx);
            return;
        }
        if enter {
            let chosen = hits.get(self.search.selected).cloned();
            self.close_search(&ctx);
            if let Some(hit) = chosen {
                self.run_hit(hit, &ctx);
            }
            return;
        }
        if resp.lost_focus() {
            // Keep the list while a click on it is being made.
            let over = ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| self.search.results_rect.is_some_and(|r| r.contains(p)));
            if !over {
                self.close_search(&ctx);
                return;
            }
        }
        if !self.search.open {
            self.search.results_rect = None;
            return;
        }

        // The results, under the box.
        let width = rect.width().max(380.0);
        let mut clicked = None;
        let area = egui::Area::new(Id::unique("search_results"))
            .order(Order::Foreground)
            .fixed_pos(Pos2::new(rect.left(), rect.bottom() + 4.0))
            .show(&ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .fill(pal.ribbon_bg)
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(6)
                    .show(ui, |ui| {
                        ui.set_width(width - 12.0);
                        let title = if self.search.text.trim().is_empty() { "Suggested" } else { "Best matches" };
                        ui.label(egui::RichText::new(title).small().color(pal.chrome_subtle));
                        if hits.is_empty() {
                            ui.add_space(4.0);
                            ui.label(egui::RichText::new(format!("No commands match \"{}\"", self.search.text.trim())).color(pal.chrome_text));
                            ui.label(egui::RichText::new("Try a cell like B12, a name, or a function like VLOOKUP.").small().color(pal.chrome_subtle));
                            ui.add_space(4.0);
                        }
                        for (k, hit) in hits.iter().enumerate() {
                            let (icon, label, keys, enabled) = match hit {
                                Hit::Cmd(c) => (c.info().icon, c.label(), c.info().keys, self.cmd_enabled(*c)),
                                Hit::GoTo(t) => (Icon::GoTo, format!("Go to {}", t), "", true),
                                Hit::Function(f) => (Icon::Function, format!("Insert function {}", f), "", true),
                            };
                            let resp = menu_row(ui, pal, icon, &label, keys, enabled, None);
                            if k == self.search.selected {
                                ui.painter().rect_stroke(resp.rect, CornerRadius::same(3), Stroke::new(1.5, pal.accent), StrokeKind::Inside);
                            }
                            if resp.hovered() {
                                self.search.selected = k;
                            }
                            if resp.clicked() {
                                clicked = Some(hit.clone());
                            }
                        }
                        ui.add_space(2.0);
                        ui.label(egui::RichText::new("↑ ↓ to choose · Enter to run · Esc to close").small().color(pal.chrome_subtle));
                    });
            });
        self.search.results_rect = Some(area.response.rect);
        if let Some(hit) = clicked {
            self.close_search(&ctx);
            self.run_hit(hit, &ctx);
        } else if !focused && !resp.has_focus() && ui.input(|i| i.pointer.any_pressed()) {
            let over = ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| area.response.rect.contains(p));
            if !over {
                self.search.open = false;
            }
        }
    }

    fn close_search(&mut self, ctx: &egui::Context) {
        self.search.text.clear();
        self.search.open = false;
        self.search.selected = 0;
        self.search.results_rect = None;
        ctx.memory_mut(|m| m.surrender_focus(search_id()));
    }

    /// Invisible handles on the window's edges and corners for resizing a
    /// window without a system frame, and a thin border around it.
    pub fn window_edges(&self, ctx: &egui::Context, pal: &Palette) {
        if self.frame != Frame::Custom {
            return;
        }
        let (maximized, fullscreen) = ctx.input(|i| (i.viewport().maximized.unwrap_or(false), i.viewport().fullscreen.unwrap_or(false)));
        if maximized || fullscreen {
            return;
        }
        let r = ctx.content_rect();
        ctx.layer_painter(egui::LayerId::new(Order::Foreground, Id::unique("window_border")))
            .rect_stroke(r, 0.0, Stroke::new(1.0, pal.brand_strong), StrokeKind::Inside);
        let t = 5.0;
        let c = 12.0;
        let zones = [
            (Rect::from_min_size(r.left_top(), Vec2::splat(c)), ResizeDirection::NorthWest, CursorIcon::ResizeNorthWest),
            (Rect::from_min_size(Pos2::new(r.right() - c, r.top()), Vec2::splat(c)), ResizeDirection::NorthEast, CursorIcon::ResizeNorthEast),
            (Rect::from_min_size(Pos2::new(r.left(), r.bottom() - c), Vec2::splat(c)), ResizeDirection::SouthWest, CursorIcon::ResizeSouthWest),
            (Rect::from_min_size(r.right_bottom() - Vec2::splat(c), Vec2::splat(c)), ResizeDirection::SouthEast, CursorIcon::ResizeSouthEast),
            (Rect::from_min_size(Pos2::new(r.left() + c, r.top()), Vec2::new(r.width() - 2.0 * c, t)), ResizeDirection::North, CursorIcon::ResizeNorth),
            (Rect::from_min_size(Pos2::new(r.left() + c, r.bottom() - t), Vec2::new(r.width() - 2.0 * c, t)), ResizeDirection::South, CursorIcon::ResizeSouth),
            (Rect::from_min_size(Pos2::new(r.left(), r.top() + c), Vec2::new(t, r.height() - 2.0 * c)), ResizeDirection::West, CursorIcon::ResizeWest),
            (Rect::from_min_size(Pos2::new(r.right() - t, r.top() + c), Vec2::new(t, r.height() - 2.0 * c)), ResizeDirection::East, CursorIcon::ResizeEast),
        ];
        for (k, (rect, dir, cursor)) in zones.into_iter().enumerate() {
            egui::Area::new(Id::unique(("resize_edge", k))).order(Order::Foreground).fixed_pos(rect.min).show(ctx, |ui| {
                let (_, resp) = ui.allocate_exact_size(rect.size(), Sense::drag());
                if resp.hovered() || resp.dragged() {
                    ctx.set_cursor_icon(cursor);
                }
                if resp.drag_started() {
                    ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
                }
            });
        }
    }
}

/// An icon button on the title bar. `square` gives the window buttons'
/// flat hover (no rounding).
fn chrome_button(ui: &mut Ui, pal: &Palette, rect: Rect, id: Id, icon: Icon, enabled: bool, square: Option<f32>) -> Response {
    let resp = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
    if enabled && resp.hovered() {
        let round = square.map_or(CornerRadius::same(4), |_| CornerRadius::ZERO);
        let fill = if resp.is_pointer_button_down_on() { pal.on_brand.gamma_multiply(0.24) } else { pal.on_brand.gamma_multiply(0.14) };
        ui.painter().rect_filled(rect, round, fill);
    }
    let ink = Ink::mono(if enabled { pal.on_brand } else { pal.on_brand.gamma_multiply(0.4) }, pal.brand);
    let size = if square.is_some() { 12.0 } else { 16.0 };
    icons::paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(size)), icon, ink);
    resp
}
