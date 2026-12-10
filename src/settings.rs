//! User settings: comfort, safety, regional and editing preferences.
//!
//! Settings live in a commented TOML file in the standard per-user config
//! folder (see [`default_config_path`]). Loading never fails:
//!
//! * a missing file gives the defaults;
//! * each setting in the file is applied on its own, so one bad line (wrong
//!   type, unknown option) only resets that setting, with a warning;
//! * out-of-range numbers are clamped into range;
//! * a file that is not valid TOML at all is set aside as
//!   `settings.toml.broken` so the user's text is never lost.
//!
//! The file is written with a comment above every setting saying what it
//! does and which values it takes (see [`file`]), so it doubles as the
//! documentation. Several config files can be kept side by side and picked
//! with `--config <file>` or `$POTATOSHEET_CONFIG`.

mod file;

use std::collections::BTreeMap;

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use crate::formula::value::{format_general, round_half_away};
use crate::model::ParseRules;

// ------------------------------------------------------------------ options

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    #[default]
    Light,
    Dark,
    /// Pure black and white with a bright accent, for low vision.
    HighContrast,
    /// Soft cream background with low blue light, for long sessions.
    Warm,
}

impl Theme {
    pub const ALL: [Theme; 4] = [Theme::Light, Theme::Dark, Theme::HighContrast, Theme::Warm];

    pub fn label(self) -> &'static str {
        match self {
            Theme::Light => "Light",
            Theme::Dark => "Dark",
            Theme::HighContrast => "High contrast",
            Theme::Warm => "Warm (easy on the eyes)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum GridFont {
    #[default]
    Proportional,
    /// Every digit the same width, so columns of numbers line up.
    Monospace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CurrencyPosition {
    #[default]
    Before,
    After,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DateFormat {
    #[default]
    #[serde(rename = "YYYY-MM-DD")]
    YearMonthDay,
    #[serde(rename = "DD/MM/YYYY")]
    DayMonthYear,
    #[serde(rename = "MM/DD/YYYY")]
    MonthDayYear,
}

impl DateFormat {
    pub const ALL: [DateFormat; 3] = [DateFormat::YearMonthDay, DateFormat::DayMonthYear, DateFormat::MonthDayYear];

    pub fn label(self) -> &'static str {
        match self {
            DateFormat::YearMonthDay => "YYYY-MM-DD",
            DateFormat::DayMonthYear => "DD/MM/YYYY",
            DateFormat::MonthDayYear => "MM/DD/YYYY",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DecimalSeparator {
    #[default]
    #[serde(rename = ".")]
    Dot,
    #[serde(rename = ",")]
    Comma,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum EnterMove {
    #[default]
    Down,
    Right,
    Stay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum TabMove {
    #[default]
    Right,
    Down,
}

// --------------------------------------------------------------- categories

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplaySettings {
    /// Size of the whole window's contents (1.0 = normal).
    pub ui_scale: f32,
    pub grid_font: GridFont,
    /// Text size in cells, in points.
    pub grid_font_size: f32,
    pub show_gridlines: bool,
    pub theme: Theme,
    pub status_sum: bool,
    pub status_average: bool,
    pub status_count: bool,
    pub status_min_max: bool,
}

impl Default for DisplaySettings {
    fn default() -> Self {
        DisplaySettings {
            ui_scale: 1.0,
            grid_font: GridFont::Proportional,
            grid_font_size: 13.0,
            show_gridlines: true,
            theme: Theme::Light,
            status_sum: true,
            status_average: true,
            status_count: true,
            status_min_max: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavingSettings {
    /// Save unsaved work automatically every `autosave_interval_secs`.
    pub autosave: bool,
    pub autosave_interval_secs: u32,
    /// Before a file is first overwritten in a session, copy the old version
    /// to the backup folder.
    pub keep_backups: bool,
    /// Backups kept per file; older ones are deleted.
    pub backups_to_keep: u32,
    /// Where backups and recovery copies go. Empty = the default folder.
    pub backup_folder: String,
}

impl Default for SavingSettings {
    fn default() -> Self {
        SavingSettings {
            autosave: true,
            autosave_interval_secs: 60,
            keep_backups: true,
            backups_to_keep: 10,
            backup_folder: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RegionalSettings {
    pub currency_symbol: String,
    pub currency_position: CurrencyPosition,
    pub currency_decimals: u8,
    pub date_format: DateFormat,
    pub decimal_separator: DecimalSeparator,
    /// Group digits in thousands when showing numbers: 1,234,567.
    pub thousands_separator: bool,
}

impl Default for RegionalSettings {
    fn default() -> Self {
        RegionalSettings {
            currency_symbol: "$".to_string(),
            currency_position: CurrencyPosition::Before,
            currency_decimals: 2,
            date_format: DateFormat::YearMonthDay,
            decimal_separator: DecimalSeparator::Dot,
            thousands_separator: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditingSettings {
    /// Where the cursor goes after Enter (Shift+Enter goes the other way).
    pub enter_moves: EnterMove,
    /// Where the cursor goes after Tab (Shift+Tab goes the other way).
    pub tab_moves: TabMove,
    /// Keep `007`, `0612 345 678` and similar as text.
    pub keep_leading_zeros: bool,
    /// Keep whole numbers longer than 15 digits (card and account numbers) as text.
    pub keep_long_numbers_as_text: bool,
    /// Turn typed TRUE / FALSE into logical values.
    pub recognize_true_false: bool,
}

impl Default for EditingSettings {
    fn default() -> Self {
        EditingSettings {
            enter_moves: EnterMove::Down,
            tab_moves: TabMove::Right,
            keep_leading_zeros: true,
            keep_long_numbers_as_text: true,
            recognize_true_false: true,
        }
    }
}

/// How a new desktop window starts. (Zoom and sizes can still be changed
/// while working; these are the starting values.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewSettings {
    /// Grid zoom, in percent.
    pub zoom_percent: u32,
    /// Width of columns that have no width of their own, in pixels at 100%.
    pub column_width: f32,
    /// Height of rows that have no height of their own, in pixels at 100%.
    pub row_height: f32,
    pub show_formula_bar: bool,
    pub show_headings: bool,
    pub ribbon_collapsed: bool,
}

impl Default for ViewSettings {
    fn default() -> Self {
        ViewSettings {
            zoom_percent: 100,
            column_width: 64.0,
            row_height: 20.0,
            show_formula_bar: true,
            show_headings: true,
            ribbon_collapsed: false,
        }
    }
}

/// Knobs for slow computers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PerformanceSettings {
    /// Animate menus, scrolling and panels. Off is snappier on weak machines.
    pub animations: bool,
    /// Wait for the screen's refresh before drawing (no tearing). Off can
    /// feel faster on some old graphics drivers.
    pub vsync: bool,
    /// Largest side, in pixels, a picture is kept at in memory.
    pub picture_max_size: u32,
}

impl Default for PerformanceSettings {
    fn default() -> Self {
        PerformanceSettings { animations: true, vsync: true, picture_max_size: 1600 }
    }
}

/// Colours drawn over the theme's own. Each is `"#RRGGBB"`, or empty for
/// the theme's colour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ColorSettings {
    pub accent: String,
    pub title_bar: String,
    pub window_background: String,
    pub ribbon_background: String,
    pub text: String,
    pub cell_background: String,
    pub cell_text: String,
    pub grid_lines: String,
    pub headings_background: String,
    pub headings_text: String,
    pub selection: String,
}

impl ColorSettings {
    /// Every colour by its name in the file, for checking and applying.
    pub fn entries(&self) -> [(&'static str, &str); 11] {
        [
            ("accent", &self.accent),
            ("title_bar", &self.title_bar),
            ("window_background", &self.window_background),
            ("ribbon_background", &self.ribbon_background),
            ("text", &self.text),
            ("cell_background", &self.cell_background),
            ("cell_text", &self.cell_text),
            ("grid_lines", &self.grid_lines),
            ("headings_background", &self.headings_background),
            ("headings_text", &self.headings_text),
            ("selection", &self.selection),
        ]
    }

    fn entries_mut(&mut self) -> [(&'static str, &mut String); 11] {
        [
            ("accent", &mut self.accent),
            ("title_bar", &mut self.title_bar),
            ("window_background", &mut self.window_background),
            ("ribbon_background", &mut self.ribbon_background),
            ("text", &mut self.text),
            ("cell_background", &mut self.cell_background),
            ("cell_text", &mut self.cell_text),
            ("grid_lines", &mut self.grid_lines),
            ("headings_background", &mut self.headings_background),
            ("headings_text", &mut self.headings_text),
            ("selection", &mut self.selection),
        ]
    }

    /// A colour set in the file, if any.
    pub fn get(&self, name: &str) -> Option<[u8; 3]> {
        self.entries().into_iter().find(|(n, _)| *n == name).and_then(|(_, v)| parse_hex_color(v))
    }
}

/// `#RRGGBB`, `RRGGBB` or `#RGB` as red, green and blue.
pub fn parse_hex_color(text: &str) -> Option<[u8; 3]> {
    let hex = text.trim().trim_start_matches('#');
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    match hex.len() {
        6 => Some([byte(0)?, byte(2)?, byte(4)?]),
        3 => {
            let d: Vec<u8> = hex.chars().map(|c| c.to_digit(16).unwrap_or(0) as u8 * 17).collect();
            Some([d[0], d[1], d[2]])
        }
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppSettings {
    pub display: DisplaySettings,
    pub view: ViewSettings,
    pub saving: SavingSettings,
    pub regional: RegionalSettings,
    pub editing: EditingSettings,
    pub performance: PerformanceSettings,
    pub colors: ColorSettings,
    /// Your own keyboard shortcuts in the desktop app: command name → keys,
    /// as in `"Bold" = "Ctrl+B"`. They win over the built-in ones.
    pub shortcuts: BTreeMap<String, String>,
}

// --------------------------------------------------------------- validation

/// Allowed ranges. Values outside are clamped when loading or setting.
pub const UI_SCALE_RANGE: (f32, f32) = (0.75, 2.5);
pub const GRID_FONT_RANGE: (f32, f32) = (8.0, 36.0);
pub const AUTOSAVE_RANGE: (u32, u32) = (15, 3600);
pub const BACKUPS_RANGE: (u32, u32) = (1, 100);
pub const CURRENCY_DECIMALS_MAX: u8 = 6;
pub const CURRENCY_SYMBOL_MAX_CHARS: usize = 8;
pub const ZOOM_PERCENT_RANGE: (u32, u32) = (25, 400);
pub const COLUMN_WIDTH_RANGE: (f32, f32) = (24.0, 240.0);
pub const ROW_HEIGHT_RANGE: (f32, f32) = (14.0, 48.0);
pub const PICTURE_SIZE_RANGE: (u32, u32) = (256, 4096);
/// The sections of the file, in the order they are written.
pub const SECTIONS: [&str; 8] = ["display", "view", "saving", "regional", "editing", "performance", "colors", "shortcuts"];

fn clamp_f32(name: &str, v: &mut f32, (lo, hi): (f32, f32), default: f32, warnings: &mut Vec<String>) {
    if !v.is_finite() {
        warnings.push(format!("{} was not a number; reset to {}", name, default));
        *v = default;
    } else if *v < lo || *v > hi {
        let clamped = v.clamp(lo, hi);
        warnings.push(format!("{} = {} is out of range {}–{}; using {}", name, v, lo, hi, clamped));
        *v = clamped;
    }
}

fn clamp_u32(name: &str, v: &mut u32, (lo, hi): (u32, u32), warnings: &mut Vec<String>) {
    if *v < lo || *v > hi {
        let clamped = (*v).clamp(lo, hi);
        warnings.push(format!("{} = {} is out of range {}–{}; using {}", name, v, lo, hi, clamped));
        *v = clamped;
    }
}

impl AppSettings {
    /// Bring every value into its allowed range. Returns what was changed.
    pub fn sanitize(&mut self) -> Vec<String> {
        let mut w = Vec::new();
        let d = DisplaySettings::default();
        clamp_f32("display.ui_scale", &mut self.display.ui_scale, UI_SCALE_RANGE, d.ui_scale, &mut w);
        clamp_f32("display.grid_font_size", &mut self.display.grid_font_size, GRID_FONT_RANGE, d.grid_font_size, &mut w);
        // Keep sizes to tidy steps so sliders and the file agree.
        self.display.ui_scale = (self.display.ui_scale * 20.0).round() / 20.0;
        self.display.grid_font_size = self.display.grid_font_size.round();

        clamp_u32("saving.autosave_interval_secs", &mut self.saving.autosave_interval_secs, AUTOSAVE_RANGE, &mut w);
        clamp_u32("saving.backups_to_keep", &mut self.saving.backups_to_keep, BACKUPS_RANGE, &mut w);
        let folder = self.saving.backup_folder.trim().to_string();
        if folder != self.saving.backup_folder {
            self.saving.backup_folder = folder;
        }

        let r = &mut self.regional;
        if r.currency_decimals > CURRENCY_DECIMALS_MAX {
            w.push(format!(
                "regional.currency_decimals = {} is more than {}; using {}",
                r.currency_decimals, CURRENCY_DECIMALS_MAX, CURRENCY_DECIMALS_MAX
            ));
            r.currency_decimals = CURRENCY_DECIMALS_MAX;
        }
        let symbol: String = r.currency_symbol.trim().chars().filter(|c| !c.is_control()).collect();
        let symbol = if symbol.is_empty() {
            w.push("regional.currency_symbol was empty; using $".to_string());
            "$".to_string()
        } else if symbol.chars().count() > CURRENCY_SYMBOL_MAX_CHARS {
            w.push(format!("regional.currency_symbol is longer than {} characters; shortened", CURRENCY_SYMBOL_MAX_CHARS));
            symbol.chars().take(CURRENCY_SYMBOL_MAX_CHARS).collect()
        } else {
            symbol
        };
        r.currency_symbol = symbol;

        let v = ViewSettings::default();
        clamp_u32("view.zoom_percent", &mut self.view.zoom_percent, ZOOM_PERCENT_RANGE, &mut w);
        clamp_f32("view.column_width", &mut self.view.column_width, COLUMN_WIDTH_RANGE, v.column_width, &mut w);
        clamp_f32("view.row_height", &mut self.view.row_height, ROW_HEIGHT_RANGE, v.row_height, &mut w);
        self.view.column_width = self.view.column_width.round();
        self.view.row_height = self.view.row_height.round();
        clamp_u32("performance.picture_max_size", &mut self.performance.picture_max_size, PICTURE_SIZE_RANGE, &mut w);

        for (name, value) in self.colors.entries_mut() {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                value.clear();
            } else if let Some([r, g, b]) = parse_hex_color(trimmed) {
                // One spelling in the file: #RRGGBB.
                *value = format!("#{:02X}{:02X}{:02X}", r, g, b);
            } else {
                w.push(format!("colors.{} = \"{}\" is not a colour like \"#1E7145\"; using the theme's", name, trimmed));
                value.clear();
            }
        }
        let shortcuts = std::mem::take(&mut self.shortcuts);
        for (command, keys) in shortcuts {
            let (command, keys) = (command.trim().to_string(), keys.trim().to_string());
            if command.is_empty() || keys.is_empty() {
                w.push(format!("shortcuts: \"{}\" = \"{}\" needs both a command and keys; ignored", command, keys));
            } else {
                self.shortcuts.insert(command, keys);
            }
        }
        w
    }

    /// How typed text becomes numbers, from the editing and regional settings.
    pub fn parse_rules(&self) -> ParseRules {
        ParseRules {
            leading_zeros_as_text: self.editing.keep_leading_zeros,
            long_digits_as_text: self.editing.keep_long_numbers_as_text,
            booleans: self.editing.recognize_true_false,
            decimal_comma: self.regional.decimal_separator == DecimalSeparator::Comma,
        }
    }

    /// Rules for reading text files (CSV/TSV): the same as typing. A
    /// decimal comma only applies when commas do not separate the columns
    /// (semicolon- or tab-separated files, as European Excel writes them);
    /// the importer enforces that.
    pub fn file_parse_rules(&self) -> ParseRules {
        self.parse_rules()
    }

    /// Cursor movement (columns, rows) after Enter; reversed with Shift.
    pub fn enter_step(&self, reverse: bool) -> (i32, i32) {
        let step = match self.editing.enter_moves {
            EnterMove::Down => (0, 1),
            EnterMove::Right => (1, 0),
            EnterMove::Stay => (0, 0),
        };
        if reverse { (-step.0, -step.1) } else { step }
    }

    /// Cursor movement (columns, rows) after Tab; reversed with Shift.
    pub fn tab_step(&self, reverse: bool) -> (i32, i32) {
        let step = match self.editing.tab_moves {
            TabMove::Right => (1, 0),
            TabMove::Down => (0, 1),
        };
        if reverse { (-step.0, -step.1) } else { step }
    }
}

// ------------------------------------------------------- regional formatting

impl RegionalSettings {
    fn separators(&self) -> (char, char) {
        match self.decimal_separator {
            DecimalSeparator::Dot => ('.', ','),
            DecimalSeparator::Comma => (',', '.'),
        }
    }

    /// Show a number in the General format with the chosen separators:
    /// `1234567.5` → `1234567.5`, `1,234,567.5` or `1.234.567,5`.
    pub fn format_number(&self, n: f64) -> String {
        let general = format_general(n);
        if general.contains('E') {
            let (dec, _) = self.separators();
            return general.replace('.', &dec.to_string());
        }
        self.localize(&general, self.thousands_separator)
    }

    /// `n` as money: `$1,234.50`, `-€3.00`, `1,234 IQD`. Always grouped.
    pub fn format_currency(&self, n: f64) -> String {
        let decimals = usize::from(self.currency_decimals);
        let rounded = round_half_away(n, i32::from(self.currency_decimals));
        let digits = self.localize(&format!("{:.*}", decimals, rounded.abs()), true);
        let sign = if rounded < 0.0 { "-" } else { "" };
        let symbol = &self.currency_symbol;
        match self.currency_position {
            CurrencyPosition::Before => {
                let space = if symbol.chars().all(|c| c.is_alphabetic()) { " " } else { "" };
                format!("{}{}{}{}", sign, symbol, space, digits)
            }
            CurrencyPosition::After => format!("{}{} {}", sign, digits, symbol),
        }
    }

    /// An Excel date serial (days since 1899-12-30) in the chosen format.
    /// `None` for values before 1900-03-01 or absurdly far in the future.
    pub fn format_date(&self, serial: f64) -> Option<String> {
        if !serial.is_finite() || !(61.0..2_958_466.0).contains(&serial) {
            return None;
        }
        let (y, m, d) = civil_from_days(serial.floor() as i64 - 25_569);
        Some(match self.date_format {
            DateFormat::YearMonthDay => format!("{:04}-{:02}-{:02}", y, m, d),
            DateFormat::DayMonthYear => format!("{:02}/{:02}/{:04}", d, m, y),
            DateFormat::MonthDayYear => format!("{:02}/{:02}/{:04}", m, d, y),
        })
    }

    /// Apply separators to plain `-1234.5`-style text.
    fn localize(&self, plain: &str, group: bool) -> String {
        let (dec, sep) = self.separators();
        let (sign, rest) = match plain.strip_prefix('-') {
            Some(r) => ("-", r),
            None => ("", plain),
        };
        let (int, frac) = match rest.split_once('.') {
            Some((i, f)) => (i, Some(f)),
            None => (rest, None),
        };
        let mut out = String::from(sign);
        if group {
            for (i, ch) in int.chars().enumerate() {
                if i > 0 && (int.len() - i) % 3 == 0 {
                    out.push(sep);
                }
                out.push(ch);
            }
        } else {
            out.push_str(int);
        }
        if let Some(f) = frac {
            out.push(dec);
            out.push_str(f);
        }
        out
    }
}

/// Days since 1970-01-01 → (year, month, day). Howard Hinnant's algorithm.
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

// -------------------------------------------------------------- persistence

/// The settings file to use: `explicit` (from `--config`) if given, else
/// [`default_config_path`].
pub fn config_path(explicit: Option<&Path>) -> Option<PathBuf> {
    explicit.map(Path::to_path_buf).or_else(default_config_path)
}

/// Where the settings file goes: `$POTATOSHEET_CONFIG` if set, otherwise
/// * macOS: `~/Library/Application Support/potatosheet/settings.toml`
/// * Windows: `%APPDATA%\potatosheet\settings.toml`
/// * Linux and others: `$XDG_CONFIG_HOME/potatosheet/settings.toml` (or `~/.config/…`)
pub fn default_config_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("POTATOSHEET_CONFIG").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    config_dir().map(|d| d.join("settings.toml"))
}

/// The per-user PotatoSheet folder (settings, backups, recovery copies).
pub fn config_dir() -> Option<PathBuf> {
    let env_dir = |key: &str| std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(target_os = "macos") {
        env_dir("HOME").map(|h| h.join("Library").join("Application Support"))
    } else if cfg!(windows) {
        env_dir("APPDATA")
    } else {
        env_dir("XDG_CONFIG_HOME").or_else(|| env_dir("HOME").map(|h| h.join(".config")))
    }?;
    Some(base.join("potatosheet"))
}

impl SavingSettings {
    /// The backup folder: the configured one, or `<config dir>/backups`.
    pub fn backup_dir(&self) -> Option<PathBuf> {
        if self.backup_folder.is_empty() {
            config_dir().map(|d| d.join("backups"))
        } else {
            Some(PathBuf::from(&self.backup_folder))
        }
    }

    /// Recovery copies of unsaved work live in `recovery` inside the backup folder.
    pub fn recovery_dir(&self) -> Option<PathBuf> {
        self.backup_dir().map(|d| d.join("recovery"))
    }

    /// Snapshots live in `snapshots` inside the backup folder.
    pub fn snapshot_dir(&self) -> Option<PathBuf> {
        self.backup_dir().map(|d| d.join("snapshots"))
    }
}

/// Where loaded settings came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSource {
    /// No file yet: defaults.
    Defaults,
    File,
    /// The file could not be read at all: defaults.
    Unreadable,
}

#[derive(Debug, Clone)]
pub struct LoadOutcome {
    pub settings: AppSettings,
    pub source: SettingsSource,
    /// Settings that were reset or adjusted, in plain language.
    pub warnings: Vec<String>,
}

/// Does one section's table form a valid section?
fn section_is_valid(section: &str, table: &Table) -> bool {
    let t = table.clone();
    match section {
        "display" => t.try_into::<DisplaySettings>().is_ok(),
        "saving" => t.try_into::<SavingSettings>().is_ok(),
        "regional" => t.try_into::<RegionalSettings>().is_ok(),
        "editing" => t.try_into::<EditingSettings>().is_ok(),
        "view" => t.try_into::<ViewSettings>().is_ok(),
        "performance" => t.try_into::<PerformanceSettings>().is_ok(),
        "colors" => t.try_into::<ColorSettings>().is_ok(),
        "shortcuts" => t.values().all(Value::is_str),
        _ => false,
    }
}

fn describe(v: &Value) -> String {
    match v {
        Value::String(s) => format!("\"{}\"", s),
        other => other.to_string(),
    }
}

impl AppSettings {
    /// Read settings from TOML text. Never fails; see the module docs.
    pub fn from_toml_str(text: &str) -> (AppSettings, Vec<String>) {
        let mut warnings = Vec::new();
        let user: Table = match text.parse() {
            Ok(t) => t,
            Err(e) => {
                let first_line = e.to_string().lines().next().unwrap_or("").to_string();
                warnings.push(format!("The settings file could not be read ({}); using defaults", first_line));
                return (AppSettings::default(), warnings);
            }
        };
        let mut merged = Table::try_from(AppSettings::default()).expect("defaults serialize");
        for (section, value) in user {
            let Some(Value::Table(target)) = merged.get_mut(&section) else {
                warnings.push(format!("Unknown settings section [{}] ignored", section));
                continue;
            };
            let Value::Table(entries) = value else {
                warnings.push(format!("[{}] should be a section; ignored", section));
                continue;
            };
            for (key, v) in entries {
                // Shortcuts are free-form: any command name may be a key.
                if !target.contains_key(&key) && section != "shortcuts" {
                    warnings.push(format!("Unknown setting {}.{} ignored", section, key));
                    continue;
                }
                let shown = describe(&v);
                let previous = target.insert(key.clone(), v);
                if !section_is_valid(&section, target) {
                    if let Some(prev) = previous {
                        target.insert(key.clone(), prev);
                    }
                    warnings.push(format!("{}.{} = {} is not valid; using the default", section, key, shown));
                }
            }
        }
        let mut settings: AppSettings = merged.try_into().expect("every section was validated");
        warnings.extend(settings.sanitize());
        (settings, warnings)
    }

    /// The settings as TOML, with a comment above every setting.
    pub fn to_toml_string(&self) -> String {
        file::write(self)
    }

    /// Load from `path`. A missing file gives defaults; see the module docs.
    pub fn load_from(path: &Path) -> LoadOutcome {
        match fs::read_to_string(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                LoadOutcome { settings: AppSettings::default(), source: SettingsSource::Defaults, warnings: Vec::new() }
            }
            Err(e) => LoadOutcome {
                settings: AppSettings::default(),
                source: SettingsSource::Unreadable,
                warnings: vec![format!("Could not open {} ({}); using defaults", path.display(), e)],
            },
            Ok(text) => {
                let (settings, mut warnings) = AppSettings::from_toml_str(&text);
                let unreadable = text.parse::<Table>().is_err();
                if unreadable {
                    let broken = path.with_extension("toml.broken");
                    if fs::write(&broken, &text).is_ok() {
                        warnings.push(format!("Your old settings file was kept as {}", broken.display()));
                    }
                }
                let source = if unreadable { SettingsSource::Unreadable } else { SettingsSource::File };
                LoadOutcome { settings, source, warnings }
            }
        }
    }

    /// Load from the default location, or defaults if there is none.
    pub fn load() -> LoadOutcome {
        match default_config_path() {
            Some(path) => Self::load_from(&path),
            None => LoadOutcome { settings: AppSettings::default(), source: SettingsSource::Defaults, warnings: Vec::new() },
        }
    }

    /// Write to `path` safely: to a temporary file first, then renamed over
    /// the old one, so a crash never leaves a half-written settings file.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {}", dir.display(), e))?;
        }
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, self.to_toml_string()).map_err(|e| format!("Could not write {}: {}", tmp.display(), e))?;
        fs::rename(&tmp, path).map_err(|e| format!("Could not save {}: {}", path.display(), e))
    }

    /// Change one setting from text, as in `set("editing.enter_moves", "right")`.
    /// The value is read as TOML (`60`, `true`, `"€"`), or as plain text if
    /// that fails, so `right` and `"right"` both work. Range limits apply.
    pub fn set(&mut self, key: &str, value: &str) -> Result<Vec<String>, String> {
        let (section, field) = key
            .trim()
            .split_once('.')
            .ok_or_else(|| format!("Use section.setting, e.g. editing.enter_moves (got '{}')", key))?;
        let parsed: Value = format!("v = {}", value.trim())
            .parse::<Table>()
            .ok()
            .and_then(|mut t| t.remove("v"))
            .unwrap_or_else(|| Value::String(value.trim().to_string()));

        let mut all = Table::try_from(&*self).expect("settings serialize");
        let Some(Value::Table(target)) = all.get_mut(section) else {
            return Err(format!("Unknown settings section '{}'", section));
        };
        if !target.contains_key(field) && section != "shortcuts" {
            return Err(format!("Unknown setting '{}'", key));
        }
        target.insert(field.to_string(), parsed);
        if !section_is_valid(section, target) {
            return Err(format!("'{}' is not a valid value for {}", value.trim(), key));
        }
        let mut updated: AppSettings = all.try_into().map_err(|e| e.to_string())?;
        let notes = updated.sanitize();
        *self = updated;
        Ok(notes)
    }

    /// One setting's current value as text, e.g. `get("saving.autosave")` → `true`.
    pub fn get(&self, key: &str) -> Option<String> {
        let (section, field) = key.trim().split_once('.')?;
        let all = Table::try_from(self).ok()?;
        all.get(section)?.as_table()?.get(field).map(describe)
    }

    /// Every setting name, for help and completion.
    pub fn keys() -> Vec<String> {
        let all = Table::try_from(AppSettings::default()).expect("defaults serialize");
        let mut keys = Vec::new();
        for (section, v) in &all {
            if let Some(t) = v.as_table() {
                keys.extend(t.keys().map(|k| format!("{}.{}", section, k)));
            }
        }
        keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("potatosheet_settings_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir.join("settings.toml")
    }

    #[test]
    fn defaults_are_safe_and_comfortable() {
        let s = AppSettings::default();
        assert_eq!(s.display.ui_scale, 1.0);
        assert_eq!(s.display.grid_font_size, 13.0);
        assert!(s.display.show_gridlines);
        assert_eq!(s.display.theme, Theme::Light);
        assert!(s.display.status_sum && s.display.status_average && s.display.status_count);
        assert!(s.saving.autosave);
        assert_eq!(s.saving.autosave_interval_secs, 60);
        assert!(s.saving.keep_backups);
        assert_eq!(s.regional.currency_symbol, "$");
        assert_eq!(s.regional.date_format, DateFormat::YearMonthDay);
        assert_eq!(s.regional.decimal_separator, DecimalSeparator::Dot);
        assert_eq!(s.editing.enter_moves, EnterMove::Down);
        assert_eq!(s.editing.tab_moves, TabMove::Right);
        assert_eq!(s.parse_rules(), ParseRules::default());
        // Defaults need no adjusting.
        assert!(s.clone().sanitize().is_empty());
    }

    #[test]
    fn round_trip_through_toml() {
        let mut s = AppSettings::default();
        s.display.theme = Theme::HighContrast;
        s.display.ui_scale = 1.5;
        s.display.grid_font = GridFont::Monospace;
        s.saving.autosave_interval_secs = 300;
        s.saving.backup_folder = "/tmp/potato backups".into();
        s.regional.currency_symbol = "IQD".into();
        s.regional.currency_position = CurrencyPosition::After;
        s.regional.date_format = DateFormat::DayMonthYear;
        s.regional.decimal_separator = DecimalSeparator::Comma;
        s.editing.enter_moves = EnterMove::Stay;
        s.editing.tab_moves = TabMove::Down;
        s.editing.keep_leading_zeros = false;

        let text = s.to_toml_string();
        assert!(text.starts_with("# PotatoSheet settings\n"));
        assert!(text.contains("theme = \"high-contrast\""));
        assert!(text.contains("date_format = \"DD/MM/YYYY\""));
        assert!(text.contains("decimal_separator = \",\""));
        let (back, warnings) = AppSettings::from_toml_str(&text);
        assert!(warnings.is_empty(), "{:?}", warnings);
        assert_eq!(back, s);
    }

    #[test]
    fn save_and_load_file() {
        let path = temp_path("roundtrip");
        let mut s = AppSettings::default();
        s.regional.currency_symbol = "€".into();
        s.save_to(&path).unwrap();
        let loaded = AppSettings::load_from(&path);
        assert_eq!(loaded.source, SettingsSource::File);
        assert!(loaded.warnings.is_empty());
        assert_eq!(loaded.settings, s);
        assert!(!path.with_extension("toml.tmp").exists());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn missing_file_gives_defaults_without_warnings() {
        let path = temp_path("missing");
        let loaded = AppSettings::load_from(&path);
        assert_eq!(loaded.source, SettingsSource::Defaults);
        assert!(loaded.warnings.is_empty());
        assert_eq!(loaded.settings, AppSettings::default());
    }

    #[test]
    fn partial_file_keeps_other_defaults() {
        let (s, warnings) = AppSettings::from_toml_str("[editing]\nenter_moves = \"right\"\n");
        assert!(warnings.is_empty());
        assert_eq!(s.editing.enter_moves, EnterMove::Right);
        assert_eq!(s.editing.tab_moves, TabMove::Right);
        assert_eq!(s.display, DisplaySettings::default());
    }

    #[test]
    fn bad_values_only_reset_themselves() {
        let text = r#"
            [display]
            theme = "neon"
            grid_font_size = "big"
            show_gridlines = false
            ui_scale = 2

            [saving]
            autosave_interval_secs = -5
            backups_to_keep = 500

            [regional]
            currency_symbol = "   "
            currency_decimals = 9

            [editing]
            tab_moves = "up"
            keep_leading_zeros = false
            frobnicate = true

            [extras]
            x = 1
        "#;
        let (s, warnings) = AppSettings::from_toml_str(text);
        // Good values survive next to bad ones.
        assert!(!s.display.show_gridlines);
        assert_eq!(s.display.ui_scale, 2.0); // an integer is accepted for a size
        assert!(!s.editing.keep_leading_zeros);
        // Bad values fall back to defaults.
        assert_eq!(s.display.theme, Theme::Light);
        assert_eq!(s.display.grid_font_size, 13.0);
        assert_eq!(s.saving.autosave_interval_secs, 60);
        assert_eq!(s.editing.tab_moves, TabMove::Right);
        // Out-of-range values are clamped.
        assert_eq!(s.saving.backups_to_keep, 100);
        assert_eq!(s.regional.currency_decimals, CURRENCY_DECIMALS_MAX);
        assert_eq!(s.regional.currency_symbol, "$");

        let all = warnings.join("\n");
        for expected in [
            "display.theme",
            "display.grid_font_size",
            "saving.autosave_interval_secs",
            "saving.backups_to_keep",
            "regional.currency_decimals",
            "regional.currency_symbol",
            "editing.tab_moves",
            "editing.frobnicate",
            "[extras]",
        ] {
            assert!(all.contains(expected), "missing warning for {}:\n{}", expected, all);
        }
    }

    #[test]
    fn clamping() {
        let mut s = AppSettings::default();
        s.display.ui_scale = 9.0;
        s.display.grid_font_size = 2.0;
        s.saving.autosave_interval_secs = 1;
        s.saving.backups_to_keep = 0;
        s.regional.currency_symbol = "VERYLONGSYMBOL".into();
        let warnings = s.sanitize();
        assert_eq!(warnings.len(), 5);
        assert_eq!(s.display.ui_scale, UI_SCALE_RANGE.1);
        assert_eq!(s.display.grid_font_size, GRID_FONT_RANGE.0);
        assert_eq!(s.saving.autosave_interval_secs, AUTOSAVE_RANGE.0);
        assert_eq!(s.saving.backups_to_keep, BACKUPS_RANGE.0);
        assert_eq!(s.regional.currency_symbol, "VERYLONG");

        s.display.ui_scale = f32::NAN;
        assert_eq!(s.sanitize().len(), 1);
        assert_eq!(s.display.ui_scale, 1.0);
    }

    #[test]
    fn unreadable_file_is_kept_and_defaults_used() {
        let path = temp_path("broken");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "[display\nui_scale = ").unwrap();
        let loaded = AppSettings::load_from(&path);
        assert_eq!(loaded.source, SettingsSource::Unreadable);
        assert_eq!(loaded.settings, AppSettings::default());
        assert!(loaded.warnings.iter().any(|w| w.contains("could not be read")));
        let kept = path.with_extension("toml.broken");
        assert_eq!(fs::read_to_string(&kept).unwrap(), "[display\nui_scale = ");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn set_and_get_by_name() {
        let mut s = AppSettings::default();
        s.set("editing.enter_moves", "right").unwrap();
        assert_eq!(s.editing.enter_moves, EnterMove::Right);
        s.set("regional.currency_symbol", "\"€\"").unwrap();
        assert_eq!(s.regional.currency_symbol, "€");
        s.set("regional.date_format", "DD/MM/YYYY").unwrap();
        assert_eq!(s.regional.date_format, DateFormat::DayMonthYear);
        s.set("saving.autosave", "false").unwrap();
        assert!(!s.saving.autosave);
        let notes = s.set("saving.autosave_interval_secs", "5").unwrap();
        assert_eq!(s.saving.autosave_interval_secs, 15);
        assert_eq!(notes.len(), 1);

        assert!(s.set("editing.enter_moves", "diagonal").is_err());
        assert!(s.set("editing.nope", "1").is_err());
        assert!(s.set("nope", "1").is_err());
        // A failed set changes nothing.
        assert_eq!(s.editing.enter_moves, EnterMove::Right);

        assert_eq!(s.get("editing.enter_moves").as_deref(), Some("\"right\""));
        assert_eq!(s.get("saving.autosave").as_deref(), Some("false"));
        assert!(AppSettings::keys().contains(&"display.theme".to_string()));
    }

    #[test]
    fn movement_steps() {
        let mut s = AppSettings::default();
        assert_eq!(s.enter_step(false), (0, 1));
        assert_eq!(s.enter_step(true), (0, -1));
        assert_eq!(s.tab_step(true), (-1, 0));
        s.editing.enter_moves = EnterMove::Stay;
        assert_eq!(s.enter_step(false), (0, 0));
        s.editing.tab_moves = TabMove::Down;
        assert_eq!(s.tab_step(false), (0, 1));
    }

    #[test]
    fn regional_number_formats() {
        let mut r = RegionalSettings::default();
        assert_eq!(r.format_number(1234567.5), "1234567.5");
        r.thousands_separator = true;
        assert_eq!(r.format_number(1234567.5), "1,234,567.5");
        assert_eq!(r.format_number(-1234.0), "-1,234");
        assert_eq!(r.format_number(999.0), "999");
        r.decimal_separator = DecimalSeparator::Comma;
        assert_eq!(r.format_number(1234567.5), "1.234.567,5");
        assert_eq!(r.format_number(0.1 + 0.2), "0,3");
        assert_eq!(r.format_number(1.5e20), "1,5E+20");
    }

    #[test]
    fn currency_formats() {
        let mut r = RegionalSettings::default();
        assert_eq!(r.format_currency(1234.5), "$1,234.50");
        assert_eq!(r.format_currency(-3.0), "-$3.00");
        assert_eq!(r.format_currency(2.675), "$2.68");
        r.currency_symbol = "IQD".into();
        r.currency_decimals = 0;
        assert_eq!(r.format_currency(1250000.0), "IQD 1,250,000");
        r.currency_position = CurrencyPosition::After;
        assert_eq!(r.format_currency(1250000.0), "1,250,000 IQD");
        r.currency_symbol = "€".into();
        r.currency_decimals = 2;
        r.decimal_separator = DecimalSeparator::Comma;
        assert_eq!(r.format_currency(1234.5), "1.234,50 €");
    }

    #[test]
    fn date_formats() {
        let mut r = RegionalSettings::default();
        // 45366 is 2024-03-15 in Excel.
        assert_eq!(r.format_date(45366.0).as_deref(), Some("2024-03-15"));
        r.date_format = DateFormat::DayMonthYear;
        assert_eq!(r.format_date(45366.75).as_deref(), Some("15/03/2024"));
        r.date_format = DateFormat::MonthDayYear;
        assert_eq!(r.format_date(45366.0).as_deref(), Some("03/15/2024"));
        assert_eq!(r.format_date(61.0).as_deref(), Some("03/01/1900"));
        assert_eq!(r.format_date(10.0), None);
        assert_eq!(r.format_date(f64::NAN), None);
    }

    #[test]
    fn file_rules_follow_regional_settings() {
        let mut s = AppSettings::default();
        s.regional.decimal_separator = DecimalSeparator::Comma;
        s.editing.keep_leading_zeros = false;
        assert!(s.parse_rules().decimal_comma);
        // Applied by the importer only to files that are not comma-separated.
        assert!(s.file_parse_rules().decimal_comma);
        assert!(!s.file_parse_rules().leading_zeros_as_text);
    }
}
