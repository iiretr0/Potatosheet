//! Notes (Excel's comments), sheet and workbook protection, and locked or
//! hidden cells in xlsx files.
//!
//! Notes are written the way Excel writes them: a `commentsN.xml` part with
//! the text and a legacy VML drawing that places the yellow boxes. Locked
//! and hidden cells use cell formats (`<protection locked="0" hidden="1">`);
//! unlocked ranges are also written as unprotected `protectedRanges`, so
//! empty unlocked cells stay editable in Excel.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use super::xlsx_rules::{flag, parse_sqref, sqref};
use super::xml::{self, get, Event, Reader};
use crate::formula::ast::Bounds;
use crate::model::address::{cell_name, parse_a1, MAX_COL, MAX_ROW};
use crate::model::protection::{base64_decode, base64_encode, Allow, PasswordHash, SheetProtection, WorkbookProtection};
use crate::model::rules::{Note, SheetRules};

/// Name given to the unlocked ranges in `protectedRanges`.
const UNLOCKED_RANGE: &str = "PotatoSheetUnlocked";

// =================================================================== writing

/// The cell format (`s`) for a cell: 0 normal, 1 unlocked, 2 hidden
/// formula, 3 both. See [`CELL_XFS`].
pub(crate) fn cell_xf(rules: &SheetRules, col: u32, row: u32) -> u8 {
    if rules.unlocked.is_empty() && rules.hidden_formulas.is_empty() {
        return 0;
    }
    u8::from(!rules.is_locked(col, row)) | (u8::from(rules.formula_hidden(col, row)) << 1)
}

/// The `<cellXfs>` matching [`cell_xf`].
pub(crate) const CELL_XFS: &str = "<cellXfs count=\"4\">\
    <xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>\
    <xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyProtection=\"1\"><protection locked=\"0\"/></xf>\
    <xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyProtection=\"1\"><protection hidden=\"1\"/></xf>\
    <xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyProtection=\"1\"><protection locked=\"0\" hidden=\"1\"/></xf>\
    </cellXfs>";

/// Password attributes, with `prefix` (`workbook` for workbook protection).
fn password_attrs(out: &mut String, hash: &PasswordHash, prefix: &str) {
    match hash {
        PasswordHash::Legacy(h) => {
            let key = if prefix.is_empty() { "password".to_string() } else { format!("{}Password", prefix) };
            let _ = write!(out, " {}=\"{:04X}\"", key, h);
        }
        PasswordHash::Salted { algorithm, salt, hash, spin } => {
            let key = |k: &str| if prefix.is_empty() { k.to_string() } else { format!("{}{}{}", prefix, k[..1].to_ascii_uppercase(), &k[1..]) };
            let _ = write!(
                out,
                " {}=\"{}\" {}=\"{}\" {}=\"{}\" {}=\"{}\"",
                key("algorithmName"),
                xml::attr(algorithm),
                key("hashValue"),
                base64_encode(hash),
                key("saltValue"),
                base64_encode(salt),
                key("spinCount"),
                spin
            );
        }
    }
}

/// `<sheetProtection>` and `<protectedRanges>`, which follow `</sheetData>`.
pub(crate) fn sheet_protection_xml(protection: Option<&SheetProtection>, rules: &SheetRules) -> String {
    let mut out = String::new();
    if let Some(p) = protection {
        out.push_str("<sheetProtection");
        if let Some(h) = &p.password {
            password_attrs(&mut out, h, "");
        }
        out.push_str(" sheet=\"1\"");
        // "1" means the action is protected.
        if !p.allow.edit_objects {
            out.push_str(" objects=\"1\"");
        }
        out.push_str(" scenarios=\"1\"");
        for (allowed, key) in [
            (p.allow.format_cells, "formatCells"),
            (p.allow.format_rows, "formatRows"),
            (p.allow.sort, "sort"),
            (p.allow.auto_filter, "autoFilter"),
        ] {
            if allowed {
                let _ = write!(out, " {}=\"0\"", key);
            }
        }
        out.push_str("/>");
    }
    if !rules.unlocked.is_empty() {
        let _ = write!(
            out,
            "<protectedRanges><protectedRange name=\"{}\" sqref=\"{}\"/></protectedRanges>",
            UNLOCKED_RANGE,
            sqref(&rules.unlocked)
        );
    }
    out
}

/// `<workbookProtection>`, which goes before `<bookViews>`.
pub(crate) fn workbook_protection_xml(p: Option<&WorkbookProtection>) -> String {
    let Some(p) = p else { return String::new() };
    let mut out = String::from("<workbookProtection");
    if let Some(h) = &p.password {
        password_attrs(&mut out, h, "workbook");
    }
    out.push_str(" lockStructure=\"1\"/>");
    out
}

/// `commentsN.xml` for a sheet's notes.
pub(crate) fn comments_xml(notes: &BTreeMap<(u32, u32), Note>) -> String {
    let mut authors: Vec<&str> = notes.values().map(|n| n.author.as_str()).collect();
    authors.sort_unstable();
    authors.dedup();
    let mut out = format!("<comments xmlns=\"{}\"><authors>", super::xlsx::MAIN_NS);
    for a in &authors {
        let _ = write!(out, "<author>{}</author>", xml::text(a, true));
    }
    out.push_str("</authors><commentList>");
    let mut ordered: Vec<(&(u32, u32), &Note)> = notes.iter().collect();
    ordered.sort_by_key(|((c, r), _)| (*r, *c));
    for ((c, r), n) in ordered {
        let author = authors.iter().position(|a| *a == n.author).unwrap_or(0);
        let _ = write!(
            out,
            "<comment ref=\"{}\" authorId=\"{}\"><text><r><t xml:space=\"preserve\">{}</t></r></text></comment>",
            cell_name(*c, *r),
            author,
            xml::text(&n.text, true)
        );
    }
    out.push_str("</commentList></comments>");
    out
}

/// The VML drawing that places the note boxes of sheet number `sheet_no`
/// (1-based; shape ids must not clash between sheets).
pub(crate) fn vml_xml(notes: &BTreeMap<(u32, u32), Note>, sheet_no: usize) -> String {
    let mut out = format!(
        "<xml xmlns:v=\"urn:schemas-microsoft-com:vml\" xmlns:o=\"urn:schemas-microsoft-com:office:office\" \
         xmlns:x=\"urn:schemas-microsoft-com:office:excel\">\
         <o:shapelayout v:ext=\"edit\"><o:idmap v:ext=\"edit\" data=\"{}\"/></o:shapelayout>\
         <v:shapetype id=\"_x0000_t202\" coordsize=\"21600,21600\" o:spt=\"202\" path=\"m,l,21600r21600,l21600,xe\">\
         <v:stroke joinstyle=\"miter\"/><v:path gradientshapeok=\"t\" o:connecttype=\"rect\"/></v:shapetype>",
        sheet_no
    );
    for (k, (c, r)) in notes.keys().enumerate() {
        let _ = write!(
            out,
            "<v:shape id=\"_x0000_s{}\" type=\"#_x0000_t202\" \
             style=\"position:absolute;margin-left:60pt;margin-top:2pt;width:110pt;height:60pt;z-index:{};visibility:hidden\" \
             fillcolor=\"#ffffe1\" o:insetmode=\"auto\"><v:fill color2=\"#ffffe1\"/>\
             <v:shadow on=\"t\" color=\"black\" obscured=\"t\"/><v:path o:connecttype=\"none\"/>\
             <v:textbox style=\"mso-direction-alt:auto\"><div style=\"text-align:left\"></div></v:textbox>\
             <x:ClientData ObjectType=\"Note\"><x:MoveWithCells/><x:SizeWithCells/>\
             <x:Anchor>{}, 15, {}, 10, {}, 15, {}, 4</x:Anchor><x:AutoFill>False</x:AutoFill>\
             <x:Row>{}</x:Row><x:Column>{}</x:Column></x:ClientData></v:shape>",
            1024 * sheet_no + k + 1,
            k + 1,
            (c + 1).min(MAX_COL),
            r,
            (c + 3).min(MAX_COL),
            r + 4,
            r,
            c
        );
    }
    out.push_str("</xml>");
    out
}

// =================================================================== reading

/// Protection of each `<cellXfs>` entry in styles.xml: (locked, hidden).
pub(crate) fn read_cell_xfs(styles: &str) -> Vec<(bool, bool)> {
    let mut out = Vec::new();
    let mut inside = false;
    for ev in Reader::new(styles) {
        match ev {
            Event::Start { name, attrs } => match name.as_str() {
                "cellXfs" => inside = true,
                "xf" if inside => out.push((true, false)),
                "protection" if inside => {
                    if let Some(last) = out.last_mut() {
                        *last = (flag(&attrs, "locked", true), flag(&attrs, "hidden", false));
                    }
                }
                _ => {}
            },
            Event::End { name } if name == "cellXfs" => break,
            _ => {}
        }
    }
    out
}

fn read_password(attrs: &[(String, String)], prefix: &str) -> Option<PasswordHash> {
    let key = |k: &str| if prefix.is_empty() { k.to_string() } else { format!("{}{}{}", prefix, k[..1].to_ascii_uppercase(), &k[1..]) };
    if let (Some(alg), Some(hash), Some(salt)) = (get(attrs, &key("algorithmName")), get(attrs, &key("hashValue")), get(attrs, &key("saltValue"))) {
        let spin = get(attrs, &key("spinCount")).and_then(|v| v.parse().ok()).unwrap_or(0);
        return Some(PasswordHash::Salted {
            algorithm: alg.to_string(),
            salt: base64_decode(salt)?,
            hash: base64_decode(hash)?,
            spin,
        });
    }
    let legacy = if prefix.is_empty() { "password".to_string() } else { format!("{}Password", prefix) };
    get(attrs, &legacy).and_then(|h| u16::from_str_radix(h, 16).ok()).filter(|h| *h != 0).map(PasswordHash::Legacy)
}

/// `<sheetProtection>`; `None` when it does not protect the sheet.
pub(crate) fn read_sheet_protection(attrs: &[(String, String)]) -> Option<SheetProtection> {
    if !flag(attrs, "sheet", false) {
        return None;
    }
    Some(SheetProtection {
        password: read_password(attrs, ""),
        allow: Allow {
            sort: !flag(attrs, "sort", true),
            auto_filter: !flag(attrs, "autoFilter", true),
            format_cells: !flag(attrs, "formatCells", true),
            format_rows: !flag(attrs, "formatRows", true),
            edit_objects: !flag(attrs, "objects", false),
        },
    })
}

/// `<workbookProtection>`; `None` when the structure is not locked.
pub(crate) fn read_workbook_protection(attrs: &[(String, String)]) -> Option<WorkbookProtection> {
    flag(attrs, "lockStructure", false).then(|| WorkbookProtection { password: read_password(attrs, "workbook") })
}

/// Lock and hidden-formula state gathered while reading a worksheet.
#[derive(Default)]
pub(crate) struct CellLocks {
    /// Unlocked areas: unprotected `protectedRanges`, and columns and rows
    /// whose format unlocks them.
    pub areas: Vec<Bounds>,
    /// Single unlocked cells (from their format).
    pub unlocked: BTreeSet<(u32, u32)>,
    pub hidden: BTreeSet<(u32, u32)>,
    /// Ranges that need their own password were kept locked.
    pub password_ranges: bool,
}

impl CellLocks {
    /// A `<c>`, `<col>` or `<row>` element with a format.
    pub(crate) fn element(&mut self, name: &str, attrs: &[(String, String)], xfs: &[(bool, bool)], row: Option<u32>) {
        let xf = |key: &str| get(attrs, key).and_then(|v| v.parse::<usize>().ok()).and_then(|i| xfs.get(i)).copied();
        match name {
            "c" => {
                let Some((locked, hidden)) = xf("s") else { return };
                let Some(at) = get(attrs, "r").and_then(parse_a1) else { return };
                if !locked {
                    self.unlocked.insert((at.col, at.row));
                }
                if hidden {
                    self.hidden.insert((at.col, at.row));
                }
            }
            "col" => {
                let (Some((false, _)), Some(min), Some(max)) = (
                    xf("style"),
                    get(attrs, "min").and_then(|v| v.parse::<u32>().ok()),
                    get(attrs, "max").and_then(|v| v.parse::<u32>().ok()),
                ) else {
                    return;
                };
                if min >= 1 && max >= min {
                    self.areas.push(Bounds { c0: min - 1, r0: 0, c1: (max - 1).min(MAX_COL), r1: MAX_ROW });
                }
            }
            "row" => {
                if let (Some((false, _)), Some(r), true) = (xf("s"), row, flag(attrs, "customFormat", false)) {
                    self.areas.push(Bounds { c0: 0, r0: r, c1: MAX_COL, r1: r });
                }
            }
            _ => {}
        }
    }

    pub(crate) fn protected_range(&mut self, attrs: &[(String, String)]) {
        if get(attrs, "password").is_some() || get(attrs, "hashValue").is_some() {
            self.password_ranges = true;
            return;
        }
        if let Some(s) = get(attrs, "sqref") {
            self.areas.extend(parse_sqref(s));
        }
    }

    /// Put the result into `rules`.
    pub(crate) fn finish(self, rules: &mut SheetRules) {
        let areas = self.areas;
        let loose: BTreeSet<(u32, u32)> = self.unlocked.into_iter().filter(|&(c, r)| !areas.iter().any(|b| b.contains(c, r))).collect();
        rules.unlocked = areas;
        rules.unlocked.extend(cells_to_ranges(&loose));
        rules.hidden_formulas = cells_to_ranges(&self.hidden);
    }
}

/// Cover a set of (col, row) cells with few rectangles: runs along each
/// row, joined with identical runs on the rows below.
pub(crate) fn cells_to_ranges(cells: &BTreeSet<(u32, u32)>) -> Vec<Bounds> {
    let mut by_row: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for &(c, r) in cells {
        by_row.entry(r).or_default().push(c);
    }
    // Open rectangles by column span.
    let mut open: BTreeMap<(u32, u32), Bounds> = BTreeMap::new();
    let mut out = Vec::new();
    for (row, mut cols) in by_row {
        cols.sort_unstable();
        let mut runs = Vec::new();
        let mut start = cols[0];
        let mut prev = cols[0];
        for &c in &cols[1..] {
            if c != prev + 1 {
                runs.push((start, prev));
                start = c;
            }
            prev = c;
        }
        runs.push((start, prev));
        let mut next_open = BTreeMap::new();
        for span in runs {
            let b = match open.remove(&span) {
                Some(mut b) if b.r1 + 1 == row => {
                    b.r1 = row;
                    b
                }
                Some(b) => {
                    out.push(b);
                    Bounds { c0: span.0, r0: row, c1: span.1, r1: row }
                }
                None => Bounds { c0: span.0, r0: row, c1: span.1, r1: row },
            };
            next_open.insert(span, b);
        }
        out.extend(open.into_values());
        open = next_open;
    }
    out.extend(open.into_values());
    out.sort_by_key(|b| (b.r0, b.c0));
    out
}

/// Notes from a `commentsN.xml` part.
pub(crate) fn read_comments(src: &str) -> BTreeMap<(u32, u32), Note> {
    let mut authors = Vec::new();
    let mut out = BTreeMap::new();
    let mut current: Option<((u32, u32), String)> = None;
    let mut r = Reader::new(src);
    while let Some(ev) = r.next() {
        let Event::Start { name, attrs } = ev else { continue };
        match name.as_str() {
            "author" => authors.push(r.element_text()),
            "comment" => {
                current = get(&attrs, "ref").and_then(parse_a1).map(|a| {
                    let author = get(&attrs, "authorId").and_then(|v| v.parse::<usize>().ok()).and_then(|i| authors.get(i)).cloned().unwrap_or_default();
                    ((a.col, a.row), author)
                });
            }
            "text" => {
                let text = r.element_text();
                if let Some((at, author)) = current.take() {
                    // Excel starts the text with "Author:" in bold on its own line.
                    let text = match text.strip_prefix(&format!("{}:\n", author)) {
                        Some(rest) if !author.is_empty() => rest.to_string(),
                        _ => text,
                    };
                    out.insert(at, Note { text: text.replace("\r\n", "\n"), author });
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_from_cells() {
        let cells: BTreeSet<(u32, u32)> = [(0, 0), (1, 0), (0, 1), (1, 1), (3, 1), (0, 3)].into_iter().collect();
        let b = |c0, r0, c1, r1| Bounds { c0, r0, c1, r1 };
        assert_eq!(cells_to_ranges(&cells), vec![b(0, 0, 1, 1), b(3, 1, 3, 1), b(0, 3, 0, 3)]);
    }

    #[test]
    fn protection_attributes_round_trip() {
        let p = SheetProtection {
            password: Some(PasswordHash::with_salt("x", vec![1, 2, 3], 10)),
            allow: Allow { sort: true, format_rows: true, ..Allow::default() },
        };
        let xml = sheet_protection_xml(Some(&p), &SheetRules::default());
        let attrs = match Reader::new(&xml).next() {
            Some(Event::Start { attrs, .. }) => attrs,
            other => panic!("{:?}", other),
        };
        assert_eq!(read_sheet_protection(&attrs), Some(p));
        let w = WorkbookProtection { password: Some(PasswordHash::Legacy(0xCBEB)) };
        let xml = workbook_protection_xml(Some(&w));
        assert!(xml.contains("workbookPassword=\"CBEB\""), "{}", xml);
        let attrs = match Reader::new(&xml).next() {
            Some(Event::Start { attrs, .. }) => attrs,
            other => panic!("{:?}", other),
        };
        assert_eq!(read_workbook_protection(&attrs), Some(w));
    }

    #[test]
    fn excel_comment_text() {
        let src = "<comments><authors><author>Ann</author></authors><commentList>\
            <comment ref=\"B2\" authorId=\"0\"><text><r><rPr><b/></rPr><t>Ann:</t></r><r><t xml:space=\"preserve\">\nCheck &amp; fix</t></r></text></comment>\
            </commentList></comments>";
        let notes = read_comments(src);
        assert_eq!(notes[&(1, 1)], Note { text: "Check & fix".into(), author: "Ann".into() });
    }
}
