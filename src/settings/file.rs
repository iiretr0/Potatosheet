//! Writing the settings file: every section and setting gets a comment
//! saying what it does and which values it takes, so the file explains
//! itself to someone editing it by hand.

use std::fmt::Write as _;

use toml::{Table, Value};

use super::{AppSettings, SECTIONS};

const HEADER: &str = "\
# PotatoSheet settings
# ====================
#
# Change these in the app (File > Options), or edit this file with any text
# editor and use Reload in the Options window (or restart PotatoSheet).
#
# * Lines starting with # are comments.
# * Leave out any setting to use its default; a setting with a mistake falls
#   back to its default, and the app tells you which one.
# * Keep several files for different setups and pick one when starting:
#     gui --config path/to/my-settings.toml           (desktop app)
#     potatosheet --config path/to/my-settings.toml   (terminal app)
#   or set the POTATOSHEET_CONFIG environment variable to the file's path.
#   A file that does not exist yet is created when settings are saved.
# * `gui --print-default-config` prints this file with every default value.
";

/// What a section is for, written above it.
fn section_doc(section: &str) -> &'static str {
    match section {
        "display" => "How things look.",
        "view" => "How a new desktop window starts (the View tab changes these while you work).",
        "saving" => "Auto-save, backups and recovery copies.",
        "regional" => "How numbers, money and dates are shown and typed.",
        "editing" => "What happens while you type.",
        "performance" => "Settings for slow or old computers (desktop app).",
        "colors" => "\
Your own colours, drawn over the theme's (desktop app).
Write a colour as \"#RRGGBB\", e.g. \"#1E7145\". Leave it \"\" for the theme's own.",
        "shortcuts" => "\
Your own keyboard shortcuts in the desktop app. They win over the built-in ones.
Write the command's name as the app shows it (in the ribbon, menus or
title-bar search), then the keys. Ctrl means Cmd on macOS; use Control for
the real Control key there. Keys: A-Z, 0-9, F1-F20, Enter, Tab, Space,
Escape, Delete, Backspace, Insert, Home, End, PageUp, PageDown, arrows
(ArrowUp…), and symbols such as Plus, Minus, Equals, Comma, Period, Slash.
Examples:
  \"Bold\" = \"Ctrl+Shift+B\"
  \"Insert Sheet Rows\" = \"Ctrl+Alt+R\"
  \"Freeze Panes\" = \"F9\"
  \"Wrap Text\" = \"Alt+W\"",
        _ => "",
    }
}

/// Every setting, in the order it is written, with what it does and
/// which values it takes.
const DOCS: &[(&str, &str, &str)] = &[
    ("display", "ui_scale", "Size of the whole window's contents: 0.75 to 2.5 (1.0 = normal)."),
    ("display", "grid_font", "Font in cells: \"proportional\" or \"monospace\" (every digit the same width)."),
    ("display", "grid_font_size", "Size of cell text at 100% zoom, in points: 8 to 36."),
    ("display", "show_gridlines", "Draw the lines between cells: true or false."),
    ("display", "theme", "Colours: \"light\", \"dark\", \"high-contrast\" or \"warm\" (easy on the eyes)."),
    ("display", "status_sum", "The status bar shows the selection's sum."),
    ("display", "status_average", "The status bar shows the selection's average."),
    ("display", "status_count", "The status bar shows how many cells have something in them."),
    ("display", "status_min_max", "The status bar shows the smallest and largest number."),
    ("view", "zoom_percent", "Grid zoom when a window opens, in percent: 25 to 400."),
    ("view", "column_width", "Width of columns without their own width, in pixels at 100%: 24 to 240 (Excel: 64)."),
    ("view", "row_height", "Height of rows without their own height, in pixels at 100%: 14 to 48 (Excel: 20)."),
    ("view", "show_formula_bar", "Show the formula bar."),
    ("view", "show_headings", "Show the column letters and row numbers."),
    ("view", "ribbon_collapsed", "Start with the ribbon folded away (only the tab names show)."),
    ("saving", "autosave", "Save your work automatically (files that have a name only)."),
    ("saving", "autosave_interval_secs", "Seconds between auto-saves: 15 to 3600."),
    ("saving", "keep_backups", "Copy a file's old version to the backup folder before it is first overwritten."),
    ("saving", "backups_to_keep", "Backups kept per file (older ones are deleted): 1 to 100."),
    ("saving", "backup_folder", "Folder for backups, recovery copies and snapshots. \"\" = the standard folder."),
    ("regional", "currency_symbol", "Money symbol, up to 8 characters: \"$\", \"€\", \"£\", \"IQD\"…"),
    ("regional", "currency_position", "Where the symbol goes: \"before\" ($5) or \"after\" (5 €)."),
    ("regional", "currency_decimals", "Decimal places for money: 0 to 6."),
    ("regional", "date_format", "How dates are shown and typed: \"YYYY-MM-DD\", \"DD/MM/YYYY\" or \"MM/DD/YYYY\"."),
    ("regional", "decimal_separator", "Decimal mark: \".\" (1.5) or \",\" (1,5)."),
    ("regional", "thousands_separator", "Group digits in thousands when showing numbers: 1,234,567."),
    ("editing", "enter_moves", "Where Enter moves after typing: \"down\", \"right\" or \"stay\" (Shift+Enter goes back)."),
    ("editing", "tab_moves", "Where Tab moves: \"right\" or \"down\" (Shift+Tab goes back)."),
    ("editing", "keep_leading_zeros", "Keep 007 and 0612 345 678 as typed (text), instead of turning them into numbers."),
    ("editing", "keep_long_numbers_as_text", "Keep whole numbers over 15 digits (card and account numbers) as text, so no digit is lost."),
    ("editing", "recognize_true_false", "Turn typed TRUE and FALSE into logical values."),
    ("performance", "animations", "Animate menus, panels and scrolling. false is snappier on weak machines."),
    ("performance", "vsync", "Wait for the screen before drawing (no tearing). false can help with some old graphics drivers. Needs a restart."),
    ("performance", "picture_max_size", "Largest side, in pixels, a picture is kept at in memory: 256 to 4096. Lower saves memory."),
    ("colors", "accent", "Selection outline, active tab and highlighted buttons."),
    ("colors", "title_bar", "The title bar and the File button."),
    ("colors", "window_background", "Behind the ribbon, formula bar and sheet tabs."),
    ("colors", "ribbon_background", "The ribbon's card."),
    ("colors", "text", "Text in the ribbon, menus and bars."),
    ("colors", "cell_background", "Cells with no fill of their own."),
    ("colors", "cell_text", "Text in cells with no colour of their own."),
    ("colors", "grid_lines", "Lines between cells."),
    ("colors", "headings_background", "Behind the column letters and row numbers."),
    ("colors", "headings_text", "The column letters and row numbers."),
    ("colors", "selection", "Tint over selected cells (a light colour works best)."),
];

fn key_doc(section: &str, key: &str) -> Option<&'static str> {
    DOCS.iter().find(|(s, k, _)| *s == section && *k == key).map(|(_, _, d)| *d)
}

fn comment(out: &mut String, text: &str) {
    for line in text.lines() {
        if line.is_empty() {
            out.push_str("#\n");
        } else {
            let _ = writeln!(out, "# {}", line);
        }
    }
}

/// A key as TOML writes it: bare when it can be, quoted otherwise.
fn toml_key(key: &str) -> String {
    if !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        key.to_string()
    } else {
        Value::String(key.to_string()).to_string()
    }
}

pub(super) fn write(settings: &AppSettings) -> String {
    let all = Table::try_from(settings).expect("settings serialize");
    let mut out = String::from(HEADER);
    for section in SECTIONS {
        let Some(Value::Table(entries)) = all.get(section) else { continue };
        out.push('\n');
        comment(&mut out, section_doc(section));
        let _ = writeln!(out, "[{}]", section);
        // Documented settings in their order, then the free-form ones (shortcuts).
        let ordered = DOCS.iter().filter(|(s, _, _)| *s == section).map(|(_, k, _)| *k);
        let rest = entries.keys().map(String::as_str).filter(|k| key_doc(section, k).is_none());
        for key in ordered.chain(rest) {
            let Some(value) = entries.get(key) else { continue };
            if let Some(doc) = key_doc(section, key) {
                comment(&mut out, doc);
            }
            let _ = writeln!(out, "{} = {}", toml_key(key), value);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_and_section_is_explained() {
        let all = Table::try_from(AppSettings::default()).unwrap();
        for (section, entries) in &all {
            assert!(SECTIONS.contains(&section.as_str()), "{} is not written", section);
            assert!(!section_doc(section).is_empty(), "[{}] has no comment", section);
            for key in entries.as_table().unwrap().keys() {
                assert!(key_doc(section, key).is_some(), "{}.{} has no comment", section, key);
            }
        }
    }

    fn example_configs() -> Vec<(String, String)> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("configs");
        let mut files: Vec<(String, String)> = std::fs::read_dir(&dir)
            .expect("configs folder")
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "toml"))
            .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&p).unwrap().replace("\r\n", "\n")))
            .collect();
        files.sort();
        files
    }

    #[test]
    fn example_configs_load_cleanly() {
        let files = example_configs();
        assert!(files.len() >= 5);
        for (name, text) in files {
            let (settings, warnings) = AppSettings::from_toml_str(&text);
            assert!(warnings.is_empty(), "{}: {:?}", name, warnings);
            if name != "default.toml" {
                assert_ne!(settings, AppSettings::default(), "{} changes nothing", name);
            }
        }
    }

    #[test]
    fn default_config_is_up_to_date() {
        let (_, text) = example_configs().into_iter().find(|(n, _)| n == "default.toml").expect("configs/default.toml");
        assert_eq!(
            text,
            write(&AppSettings::default()),
            "configs/default.toml is out of date: run `cargo run --bin potatosheet -- --print-default-config > configs/default.toml`"
        );
    }

    #[test]
    fn shortcuts_with_spaces_round_trip() {
        let mut s = AppSettings::default();
        s.shortcuts.insert("Insert Sheet Rows".into(), "Ctrl+Alt+R".into());
        s.shortcuts.insert("Bold".into(), "Ctrl+Shift+B".into());
        let text = write(&s);
        assert!(text.contains("\"Insert Sheet Rows\" = \"Ctrl+Alt+R\""));
        assert!(text.contains("Bold = \"Ctrl+Shift+B\""));
        let (back, warnings) = AppSettings::from_toml_str(&text);
        assert!(warnings.is_empty(), "{:?}", warnings);
        assert_eq!(back, s);
    }
}
