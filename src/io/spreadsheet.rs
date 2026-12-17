//! Reading spreadsheet files through calamine: xlsx, xlsm, xlsb, xls, ods.
//!
//! Imports never reinterpret data: text cells stay text even when they look
//! like numbers, numbers arrive as exact doubles, formulas keep their text
//! (OpenDocument formulas are translated to Excel syntax), and OpenDocument
//! dates become date numbers rather than text.

use std::path::Path;

use calamine::{open_workbook_auto, Data, Range, Reader, SheetType, SheetVisible, Sheets};

use crate::formula::ast::Bounds;
use crate::formula::dialect::{excel_from_file, ods_name_to_excel, openformula_to_excel};
use crate::formula::value::ErrorKind;
use crate::model::{CellInput, Visibility, Workbook};

/// Days from 1970-01-01 to a civil date (inverse of `civil_from_days`).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = i64::from((m + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `2024-03-15` or `2024-03-15T13:30:00.5` → Excel date serial.
pub fn iso_date_to_serial(s: &str) -> Option<f64> {
    let (date, time) = match s.split_once('T') {
        Some((d, t)) => (d, Some(t)),
        None => (s, None),
    };
    let mut parts = date.splitn(3, '-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let mut serial = (days_from_civil(y, m, d) + 25_569) as f64;
    if let Some(t) = time {
        let t = t.trim_end_matches('Z');
        let mut hms = t.splitn(3, ':');
        let h: f64 = hms.next()?.parse().ok()?;
        let min: f64 = hms.next().unwrap_or("0").parse().ok()?;
        let sec: f64 = hms.next().unwrap_or("0").parse().ok()?;
        serial += (h * 3600.0 + min * 60.0 + sec) / 86_400.0;
    }
    Some(serial)
}

/// `PT12H30M00S` (or `-PT…`, `P1DT2H`) → fraction of days.
pub fn iso_duration_to_days(s: &str) -> Option<f64> {
    let (sign, s) = match s.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, s),
    };
    let s = s.strip_prefix('P')?;
    let (day_part, time_part) = s.split_once('T').unwrap_or((s, ""));
    let mut days = 0.0;
    if let Some(d) = day_part.strip_suffix('D') {
        days += d.parse::<f64>().ok()?;
    } else if !day_part.is_empty() {
        return None;
    }
    let mut number = String::new();
    for c in time_part.chars() {
        match c {
            'H' | 'M' | 'S' => {
                let v: f64 = number.parse().ok()?;
                number.clear();
                days += v / match c {
                    'H' => 24.0,
                    'M' => 1440.0,
                    _ => 86_400.0,
                };
            }
            c => number.push(c),
        }
    }
    number.is_empty().then_some(sign * days)
}

/// One cell from calamine as cell input, without changing its type.
pub(crate) fn data_to_input(cell: &Data) -> Option<CellInput> {
    Some(match cell {
        Data::Empty => return None,
        Data::String(s) if s.is_empty() => return None,
        Data::String(s) => CellInput::Text(s.clone()),
        Data::Float(f) => CellInput::Number(*f),
        Data::Int(i) => CellInput::Number(*i as f64),
        Data::Bool(b) => CellInput::Bool(*b),
        Data::Error(e) => match ErrorKind::from_code(&e.to_string()) {
            Some(kind) => CellInput::from_error(kind),
            None => CellInput::Text(e.to_string()),
        },
        // Dates are serial numbers, as Excel stores them.
        Data::DateTime(dt) => CellInput::Number(dt.as_f64()),
        Data::DateTimeIso(s) => iso_date_to_serial(s).map(CellInput::Number).unwrap_or_else(|| CellInput::Text(s.clone())),
        Data::DurationIso(s) => iso_duration_to_days(s).map(CellInput::Number).unwrap_or_else(|| CellInput::Text(s.clone())),
    })
}

/// Cells of one sheet: values, with formulas taking precedence where present.
/// Also returns the formulas whose saved result was not `#SPILL!`: if one of
/// them spills now, the values in its way are the saved copy of its spill.
type SheetCells = (Vec<(u32, u32, CellInput)>, Vec<(u32, u32)>);

fn sheet_cells(values: &Range<Data>, formulas: Option<&Range<String>>, ods: bool) -> SheetCells {
    // Both ranges are read row by row, so a merge gives the cells in row
    // order, which lets a formula share with the one above it as it is read
    // (big sheets would otherwise hold every formula separately first).
    let mut out: Vec<(u32, u32, CellInput)> = Vec::new();
    let mut anchors = Vec::new();
    // Per column: the row and index in `out` of the last formula.
    let mut last_formula: crate::model::fasthash::FastMap<u32, (u32, usize)> = Default::default();
    let (vr0, vc0) = values.start().unwrap_or((0, 0));
    let mut vals = values.cells().filter_map(|(dr, dc, d)| data_to_input(d).map(|i| (vr0 + dr as u32, vc0 + dc as u32, i))).peekable();
    let mut forms = formulas
        .into_iter()
        .flat_map(|f| {
            let (fr0, fc0) = f.start().unwrap_or((0, 0));
            f.cells().filter(|(_, _, t)| !t.trim().is_empty()).map(move |(dr, dc, t)| (fr0 + dr as u32, fc0 + dc as u32, t))
        })
        .peekable();
    loop {
        let next_val = vals.peek().map(|&(r, c, _)| (r, c));
        let next_form = forms.peek().map(|&(r, c, _)| (r, c));
        let (row, col, input) = match (next_val, next_form) {
            (None, None) => break,
            (Some(v), Some(f)) if v < f => vals.next().expect("peeked"),
            (Some(_), None) => vals.next().expect("peeked"),
            (v, Some(f)) => {
                let (r, c, text) = forms.next().expect("peeked");
                // The saved value under a formula is only its last result.
                let saved = if v == Some(f) { vals.next().map(|(_, _, i)| i) } else { None };
                if !matches!(&saved, Some(i) if i.constant_value() == Some(crate::formula::value::Value::Error(ErrorKind::Spill))) {
                    anchors.push((c, r));
                }
                let text = if ods { openformula_to_excel(text) } else { excel_from_file(text) };
                let mut input = CellInput::Formula(crate::model::Formula::from_file(&text));
                if let CellInput::Formula(f) = &mut input {
                    if let Some(&(prow, idx)) = last_formula.get(&c)
                        && prow + 1 == r
                        && let CellInput::Formula(prev) = &mut out[idx].2
                    {
                        f.share_with(prev, 0, 1);
                    }
                    last_formula.insert(c, (r, out.len()));
                }
                (r, c, input)
            }
        };
        out.push((col, row, input));
    }
    (out, anchors)
}

/// Dynamic arrays come back from files as a formula plus plain copies of
/// the values it spilled. Remove those copies so the formula spills again.
fn release_saved_spills(wb: &mut Workbook, sheet: &str, anchors: &[(u32, u32)]) -> Result<(), String> {
    // Each round may unblock arrays that were sitting behind another one.
    for _ in 0..4 {
        let mut clear = Vec::new();
        for &(c, r) in anchors {
            let Some(b) = wb.blocked_spill(sheet, c, r) else { continue };
            let in_way = wb.filled_cells(sheet, b);
            let only_values = in_way.iter().all(|&(x, y)| (x, y) == (c, r) || !wb.input(sheet, x, y).is_formula());
            if only_values {
                clear.extend(in_way.into_iter().filter(|&p| p != (c, r)).map(|(x, y)| (x, y, CellInput::Empty)));
            }
        }
        if clear.is_empty() {
            return Ok(());
        }
        wb.set_cells(sheet, clear)?;
    }
    Ok(())
}

/// Load a spreadsheet file. Returns the workbook and notes about anything
/// that could not be brought in.
/// Reads every worksheet with `read` on another thread, in sheet order, and
/// hands the results over one sheet at a time (so one at most waits in memory).
type Book = calamine::Xlsx<std::io::BufReader<std::fs::File>>;
fn sheet_feed<T: Send + 'static>(
    path: &Path,
    excel: &Sheets<std::io::BufReader<std::fs::File>>,
    read: fn(&mut Book, &str) -> Result<T, String>,
) -> Option<std::sync::mpsc::Receiver<Result<T, String>>> {
    let names: Vec<String> = excel.sheets_metadata().iter().filter(|m| m.typ == SheetType::WorkSheet).map(|m| m.name.clone()).collect();
    let path = path.to_path_buf();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .spawn(move || {
            let Ok(mut book) = calamine::open_workbook::<Book, _>(&path) else {
                return;
            };
            for name in names {
                if tx.send(read(&mut book, &name)).is_err() {
                    return;
                }
            }
        })
        .ok()?;
    Some(rx)
}

pub(crate) fn load(path: &Path) -> Result<(Workbook, Vec<String>), String> {
    let ods = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("ods"));
    let mut excel = open_workbook_auto(path).map_err(|e| format!("Could not open '{}': {}", path.display(), e))?;
    // Formatting and rules come from a pass over each sheet's XML text.
    // Done first, while nothing else is in memory: on big sheets the text
    // alone is hundreds of megabytes.
    let is_xlsx = matches!(excel, Sheets::Xlsx(_));
    // The three passes over the file (rules, values, formulas) are independent.
    // Values and formulas are read on helper threads, sheet by sheet, while
    // this thread does the rules pass (which builds non-Send model types).
    let value_feed = if is_xlsx { sheet_feed(path, &excel, |book, name| book.worksheet_range(name).map_err(|e| e.to_string())) } else { None };
    let formula_feed = if is_xlsx { sheet_feed(path, &excel, |book, name| Ok(book.worksheet_formula(name).ok())) } else { None };
    let mut extras = is_xlsx.then(|| super::xlsx_rules::read(path));
    let mut notes = Vec::new();
    let metadata = excel.sheets_metadata().to_vec();
    if metadata.is_empty() {
        return Err(format!("No sheets found in '{}'", path.display()));
    }

    let mut wb = Workbook::empty();
    // Kept parts first: formulas reading linked workbooks need their values.
    if let Some(Ok(e)) = &mut extras {
        wb.set_kept_package(std::mem::take(&mut e.kept));
    }
    let mut contents = Vec::new();
    for meta in &metadata {
        if meta.typ != SheetType::WorkSheet {
            notes.push(format!("'{}' is a chart or macro sheet and was not opened", meta.name));
            continue;
        }
        let values = match value_feed.as_ref().map(|rx| rx.recv()) {
            Some(Ok(sheet)) => sheet,
            _ => excel.worksheet_range(&meta.name).map_err(|e| e.to_string()),
        }
        .map_err(|e| format!("Could not read sheet '{}': {}", meta.name, e))?;
        let formulas = match formula_feed.as_ref().map(|rx| rx.recv()) {
            Some(Ok(Ok(f))) => f,
            _ => excel.worksheet_formula(&meta.name).ok(),
        };
        wb.add_sheet(&meta.name)?;
        let (cells, anchors) = sheet_cells(&values, formulas.as_ref(), ods);
        contents.push((meta.name.clone(), cells, anchors));
    }
    if contents.is_empty() {
        return Err(format!("'{}' has no worksheets", path.display()));
    }

    // Names before formulas are calculated, so formulas using them resolve.
    let mut skipped_builtin = false;
    for (name, formula) in excel.defined_names().to_vec() {
        if name.starts_with("_xlnm.") || name.starts_with("_xlnm_") {
            // The filter range comes back with the sheet's AutoFilter.
            skipped_builtin |= !name.to_ascii_lowercase().contains("filterdatabase");
            continue;
        }
        let text = if ods { ods_name_to_excel(&formula) } else { excel_from_file(&formula) };
        if wb.names().iter().any(|n| n.name.eq_ignore_ascii_case(&name)) {
            notes.push(format!("Name '{}' is defined on several sheets; kept the first", name));
            continue;
        }
        if let Err(e) = wb.define_name(&name, None, &text, None) {
            notes.push(format!("Name '{}' was not kept: {}", name, e));
        }
    }
    if skipped_builtin {
        notes.push("Print areas are not kept".to_string());
    }

    let mut spill_anchors = Vec::new();
    for (name, cells, anchors) in contents {
        wb.set_cells(&name, cells)?;
        spill_anchors.push((name, anchors));
    }
    for (name, anchors) in &spill_anchors {
        release_saved_spills(&mut wb, name, anchors)?;
    }
    for meta in &metadata {
        let visibility = match meta.visible {
            SheetVisible::Visible => Visibility::Visible,
            SheetVisible::Hidden => Visibility::Hidden,
            SheetVisible::VeryHidden => Visibility::VeryHidden,
        };
        if visibility != Visibility::Visible && wb.has_sheet(&meta.name) {
            // Refused only if it would hide every sheet; then it stays visible.
            let _ = wb.set_sheet_visibility(&meta.name, visibility);
        }
    }

    if let Sheets::Xlsx(x) = &mut excel
        && x.load_tables().is_ok()
    {
        let table_names: Vec<String> = x.table_names().into_iter().cloned().collect();
        for name in table_names {
            let Ok(table) = x.table_by_name(&name) else { continue };
            let (Some((r0, c0)), Some((r1, _))) = (table.data().start(), table.data().end()) else {
                notes.push(format!("Table '{}' is empty and was not kept", name));
                continue;
            };
            let columns = table.columns().to_vec();
            let width = columns.len().max(1) as u32;
            let bounds = Bounds { c0, r0: r0.saturating_sub(1), c1: c0 + width - 1, r1 };
            if let Err(e) = wb.add_table_with_columns(&name, table.sheet_name(), bounds, columns, false) {
                notes.push(format!("Table '{}' was not kept: {}", name, e));
            }
        }
    }

    // Filters, hidden rows, validation, conditional formats, notes and protection.
    if let Some(extras) = extras.take() {
        match extras {
            Ok(extras) => {
                for (name, rules, protection) in extras.sheets {
                    if !wb.has_sheet(&name) {
                        continue;
                    }
                    if let Err(e) = wb.set_sheet_rules(&name, rules) {
                        notes.push(format!("Rules on '{}' were not kept: {}", name, e));
                    }
                    if protection.is_some()
                        && let Err(e) = wb.set_sheet_protection(&name, protection)
                    {
                        notes.push(format!("Protection of '{}' was not kept: {}", name, e));
                    }
                }
                wb.set_structure_lock(extras.structure);
                for (name, color) in extras.tab_colors {
                    if wb.has_sheet(&name) {
                        let _ = wb.set_tab_color(&name, Some(color));
                    }
                }
                // Cell formats, widths, heights, merged cells, panes, pictures.
                for (name, mut read) in extras.layouts {
                    if !wb.has_sheet(&name) {
                        continue;
                    }
                    let formats = read.finish(&extras.xf_formats, wb.styles_mut());
                    let layout = std::mem::take(&mut read.layout);
                    if let Err(e) = wb.set_sheet_formats(&name, formats).and_then(|()| wb.set_layout(&name, layout)) {
                        notes.push(format!("Formatting of '{}' was not kept: {}", name, e));
                    }
                }
                notes.extend(extras.notes);
            }
            Err(e) => notes.push(format!("Filters, validation, notes and protection were not read: {}", e)),
        }
    }

    if matches!(excel.vba_project(), Ok(Some(_))) || wb.macros_kept() {
        wb.set_has_macros(true);
        notes.push(if wb.macros_kept() {
            "This file has macros. PotatoSheet never runs them, and keeps them when you save as .xlsm".to_string()
        } else {
            "This file has macros. PotatoSheet does not run or keep them: save as .xlsx to keep your data".to_string()
        });
    }
    Ok((wb, notes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_dates_and_durations() {
        assert_eq!(iso_date_to_serial("2024-03-15"), Some(45366.0));
        assert_eq!(iso_date_to_serial("1970-01-01T12:00:00"), Some(25569.5));
        assert_eq!(iso_date_to_serial("2024-13-01"), None);
        assert_eq!(iso_date_to_serial("not a date"), None);
        assert_eq!(iso_duration_to_days("PT12H00M00S"), Some(0.5));
        assert_eq!(iso_duration_to_days("-PT6H"), Some(-0.25));
        assert_eq!(iso_duration_to_days("P1DT12H"), Some(1.5));
        assert_eq!(iso_duration_to_days("PT1X"), None);
    }
}
