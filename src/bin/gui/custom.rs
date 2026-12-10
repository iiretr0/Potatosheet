//! What the settings file customises in the desktop app: colours over the
//! theme's, how the window starts, performance knobs, and the user's own
//! keyboard shortcuts.

use eframe::egui::{Color32, Key, Modifiers};
use potatosheet::settings::{AppSettings, ColorSettings};

use super::commands::Cmd;
use super::{palette, Palette, PotatoApp, ZOOM_RANGE};

// ================================================================ colours

/// Black or white, whichever reads better on `bg`.
fn readable_on(bg: Color32) -> Color32 {
    let l = 0.299 * f32::from(bg.r()) + 0.587 * f32::from(bg.g()) + 0.114 * f32::from(bg.b());
    if l > 150.0 { Color32::from_rgb(20, 20, 20) } else { Color32::WHITE }
}

fn darker(c: Color32) -> Color32 {
    Color32::from_rgb((f32::from(c.r()) * 0.8) as u8, (f32::from(c.g()) * 0.8) as u8, (f32::from(c.b()) * 0.8) as u8)
}

/// The theme's palette with the user's colours drawn over it.
pub fn palette_for(settings: &AppSettings) -> Palette {
    let mut p = palette(settings.display.theme);
    let colors = &settings.colors;
    let get = |name: &str| colors.get(name).map(|[r, g, b]| Color32::from_rgb(r, g, b));
    if let Some(c) = get("accent") {
        p.accent = c;
        p.accent_strong = darker(c);
        p.on_accent = readable_on(c);
        p.tab_text_active = c;
        p.header_active_text = c;
    }
    if let Some(c) = get("title_bar") {
        p.brand = c;
        p.brand_strong = darker(c);
        p.on_brand = readable_on(c);
        p.on_brand_subtle = readable_on(c).gamma_multiply(0.8);
    }
    if let Some(c) = get("window_background") {
        p.chrome_bg = c;
        p.toolbar_bg = c;
        p.tab_bar_bg = c;
    }
    if let Some(c) = get("ribbon_background") {
        p.ribbon_bg = c;
    }
    if let Some(c) = get("text") {
        p.chrome_text = c;
        p.chrome_subtle = c.gamma_multiply(0.75);
    }
    if let Some(c) = get("cell_background") {
        p.cell_bg = c;
    }
    if let Some(c) = get("cell_text") {
        p.cell_text = c;
    }
    if let Some(c) = get("grid_lines") {
        p.grid_line = c;
    }
    if let Some(c) = get("headings_background") {
        p.header_bg = c;
    }
    if let Some(c) = get("headings_text") {
        p.header_text = c;
    }
    if let Some(c) = get("selection") {
        // A tint, so the cells under it still show.
        p.selection_fill = Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 60);
    }
    p
}

/// What the look depends on: when it changes, the style is applied again.
#[derive(Clone, PartialEq)]
pub struct LookKey {
    theme: potatosheet::settings::Theme,
    colors: ColorSettings,
    animations: bool,
}

impl LookKey {
    pub fn of(s: &AppSettings) -> Self {
        LookKey { theme: s.display.theme, colors: s.colors.clone(), animations: s.performance.animations }
    }
}

// ============================================================== shortcuts

/// A user's shortcut, ready to match key presses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shortcut {
    pub mods: Modifiers,
    pub key: Key,
    pub cmd: Cmd,
}

impl Shortcut {
    /// Safe to take while text is being typed: it needs Ctrl/Cmd, or is a
    /// function key, so it never eats a typed letter.
    pub fn works_while_typing(&self) -> bool {
        self.mods.command || self.mods.ctrl || self.mods.mac_cmd || is_function_key(self.key)
    }
}

fn is_function_key(key: Key) -> bool {
    key.name().len() >= 2 && key.name().starts_with('F') && key.name()[1..].chars().all(|c| c.is_ascii_digit())
}

/// Letters, digits and spaces only, lower case: "Merge & Center" → "merge center".
fn simplify(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { ' ' }).collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The command a name in the settings file means.
pub fn command_named(name: &str) -> Option<Cmd> {
    let wanted = simplify(name);
    Cmd::searchable().into_iter().find(|c| simplify(&c.label()) == wanted)
}

/// `Ctrl+Shift+B` as modifiers and a key. Ctrl is Cmd on macOS; Control is
/// the real Control key everywhere.
pub fn parse_keys(text: &str) -> Result<(Modifiers, Key), String> {
    let text = text.trim();
    // "Ctrl++" ends with the + key itself.
    let (rest, plus) = match text.strip_suffix("++") {
        Some(r) => (r, true),
        None => (text, false),
    };
    let mut parts: Vec<&str> = rest.split('+').map(str::trim).collect();
    let key_name = if plus { "Plus" } else { parts.pop().unwrap_or("") };
    let mut mods = Modifiers::NONE;
    for m in parts {
        match m.to_ascii_lowercase().as_str() {
            "ctrl" | "cmd" | "command" | "primary" => mods |= Modifiers::COMMAND,
            "control" => mods |= Modifiers::CTRL,
            "shift" => mods |= Modifiers::SHIFT,
            "alt" | "option" | "opt" => mods |= Modifiers::ALT,
            "" => return Err(format!("'{}' has an empty part", text)),
            other => return Err(format!("'{}' is not a modifier (use Ctrl, Control, Shift or Alt)", other)),
        }
    }
    let alias = match key_name.to_ascii_lowercase().as_str() {
        "esc" => "Escape",
        "del" => "Delete",
        "ins" => "Insert",
        "return" => "Enter",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        "pgup" => "PageUp",
        "pgdn" | "pgdown" => "PageDown",
        "=" => "Equals",
        "-" => "Minus",
        "," => "Comma",
        "." => "Period",
        "/" => "Slash",
        ";" => "Semicolon",
        _ => key_name,
    };
    // egui's names are case-sensitive ("A", "F5", "PageUp").
    let key = Key::from_name(alias)
        .or_else(|| Key::from_name(&alias.to_ascii_uppercase()))
        .or_else(|| Key::ALL.iter().copied().find(|k| k.name().eq_ignore_ascii_case(alias)))
        .ok_or_else(|| format!("'{}' is not a key name", key_name))?;
    Ok((mods, key))
}

/// The file's shortcuts, checked. Problems come back as plain sentences.
pub fn compile_shortcuts(settings: &AppSettings) -> (Vec<Shortcut>, Vec<String>) {
    let mut out: Vec<Shortcut> = Vec::new();
    let mut problems = Vec::new();
    for (name, keys) in &settings.shortcuts {
        let Some(cmd) = command_named(name) else {
            problems.push(format!("Shortcut for \"{}\": no command has that name", name));
            continue;
        };
        match parse_keys(keys) {
            Ok((mods, key)) => {
                if let Some(other) = out.iter().find(|s| s.mods == mods && s.key == key) {
                    problems.push(format!("\"{}\" is used for both {} and {}; the first wins", keys, other.cmd.label(), cmd.label()));
                    continue;
                }
                out.push(Shortcut { mods, key, cmd });
            }
            Err(e) => problems.push(format!("Shortcut for \"{}\": {}", name, e)),
        }
    }
    (out, problems)
}

// ================================================================== apply

impl PotatoApp {
    /// Apply the `[view]` section: zoom, sizes and what is shown.
    pub(super) fn apply_view_settings(&mut self) {
        let v = &self.state.settings.view;
        self.zoom = (v.zoom_percent as f32 / 100.0).clamp(ZOOM_RANGE.0, ZOOM_RANGE.1);
        self.default_col_width = v.column_width;
        self.row_height = v.row_height;
        self.show_formula_bar = v.show_formula_bar;
        self.show_headings = v.show_headings;
        self.ribbon_collapsed = v.ribbon_collapsed;
    }

    /// Read the shortcuts again, reporting any mistakes in the status bar.
    pub(super) fn load_shortcuts(&mut self) {
        let (shortcuts, problems) = compile_shortcuts(&self.state.settings);
        self.shortcuts = shortcuts;
        if let Some(first) = problems.first() {
            let more = if problems.len() > 1 { format!(" (and {} more)", problems.len() - 1) } else { String::new() };
            self.state.status_message = format!("{}{}", first, more);
        }
    }

    /// Read the settings file again after it was edited by hand.
    pub(super) fn reload_settings(&mut self) {
        let path = self.state.settings_path().map(std::path::Path::to_path_buf);
        let warnings = self.state.load_settings(path);
        self.apply_view_settings();
        self.textures.clear();
        self.applied_look = None;
        self.applied_scale = None;
        self.state.status_message = match warnings.first() {
            Some(w) => format!("Settings reloaded, but: {}", w),
            None => "Settings reloaded".to_string(),
        };
        // Shortcut mistakes are worth seeing too.
        self.load_shortcuts();
    }

    /// Open the settings file in the system's text editor, writing it first
    /// if it does not exist yet.
    pub(super) fn open_settings_file(&mut self) {
        let Some(path) = self.state.settings_path().map(std::path::Path::to_path_buf) else {
            self.state.status_message = "There is no settings folder on this system".into();
            return;
        };
        if !path.exists()
            && let Err(e) = self.state.settings.save_to(&path)
        {
            self.state.status_message = e;
            return;
        }
        let result = if cfg!(target_os = "macos") {
            // -t: the default text editor, whatever opens .toml files.
            std::process::Command::new("open").arg("-t").arg(&path).spawn()
        } else if cfg!(target_os = "windows") {
            std::process::Command::new("notepad").arg(&path).spawn()
        } else {
            std::process::Command::new("xdg-open").arg(&path).spawn()
        };
        self.state.status_message = match result {
            Ok(_) => format!("Opened {}: save it, then press Reload in Options", path.display()),
            Err(e) => format!("Could not open {}: {}", path.display(), e),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names() {
        assert_eq!(parse_keys("Ctrl+Shift+B").unwrap(), (Modifiers::COMMAND | Modifiers::SHIFT, Key::B));
        assert_eq!(parse_keys("ctrl + b").unwrap(), (Modifiers::COMMAND, Key::B));
        assert_eq!(parse_keys("F9").unwrap(), (Modifiers::NONE, Key::F9));
        assert_eq!(parse_keys("Alt+PageDown").unwrap(), (Modifiers::ALT, Key::PageDown));
        assert_eq!(parse_keys("Ctrl++").unwrap(), (Modifiers::COMMAND, Key::Plus));
        assert_eq!(parse_keys("Control+Esc").unwrap(), (Modifiers::CTRL, Key::Escape));
        assert_eq!(parse_keys("Ctrl+=").unwrap(), (Modifiers::COMMAND, Key::Equals));
        assert!(parse_keys("Hyper+B").unwrap_err().contains("modifier"));
        assert!(parse_keys("Ctrl+Banana").unwrap_err().contains("key name"));
    }

    #[test]
    fn command_names_are_forgiving() {
        assert_eq!(command_named("Bold"), Some(Cmd::Bold));
        assert_eq!(command_named("merge & center"), Some(Cmd::MergeCenter));
        assert_eq!(command_named("  Insert Sheet Rows "), Some(Cmd::InsertRows));
        assert_eq!(command_named("Make Coffee"), None);
    }

    #[test]
    fn shortcut_mistakes_are_reported() {
        let mut s = AppSettings::default();
        s.shortcuts.insert("Bold".into(), "Ctrl+Shift+B".into());
        s.shortcuts.insert("Italic".into(), "Ctrl+Shift+B".into());
        s.shortcuts.insert("Fly".into(), "F2".into());
        s.shortcuts.insert("Wrap Text".into(), "Ctrl+Nope".into());
        let (ok, problems) = compile_shortcuts(&s);
        assert_eq!(ok, vec![Shortcut { mods: Modifiers::COMMAND | Modifiers::SHIFT, key: Key::B, cmd: Cmd::Bold }]);
        assert_eq!(problems.len(), 3, "{:?}", problems);
        assert!(ok[0].works_while_typing());
        assert!(Shortcut { mods: Modifiers::NONE, key: Key::F9, cmd: Cmd::Bold }.works_while_typing());
        assert!(!Shortcut { mods: Modifiers::ALT, key: Key::W, cmd: Cmd::Bold }.works_while_typing());
    }

    #[test]
    fn example_shortcuts_all_work() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("configs/my-shortcuts.toml");
        let (s, warnings) = AppSettings::from_toml_str(&std::fs::read_to_string(path).unwrap());
        assert!(warnings.is_empty(), "{:?}", warnings);
        let (ok, problems) = compile_shortcuts(&s);
        assert!(problems.is_empty(), "{:?}", problems);
        assert_eq!(ok.len(), s.shortcuts.len());
    }

    #[test]
    fn colours_over_the_theme() {
        let mut s = AppSettings::default();
        s.colors.accent = "#7030A0".into();
        s.colors.cell_background = "#FFFDE7".into();
        let p = palette_for(&s);
        assert_eq!(p.accent, Color32::from_rgb(0x70, 0x30, 0xA0));
        assert_eq!(p.on_accent, Color32::WHITE);
        assert_eq!(p.cell_bg, Color32::from_rgb(0xFF, 0xFD, 0xE7));
        assert_eq!(p.grid_line, palette(s.display.theme).grid_line, "unset colours keep the theme's");
    }
}
