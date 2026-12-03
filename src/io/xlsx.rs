//! Writing Office Open XML workbooks (`.xlsx`, `.xlsm`).
//!
//! Kept: every sheet in order, hidden state, tab colours, values, formulas
//! (with their last results, so other programs show numbers straight away),
//! defined names with their scope, tables, AutoFilters, hidden rows, data
//! validation, conditional formatting, notes, protection and locked or
//! hidden cells. Not kept yet: cell formatting,
//! column widths, charts and macros.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::formula::ast::{Bounds, Expr};
use crate::formula::dialect::excel_file_function;
use crate::formula::parser::parse_formula;
use crate::formula::value::{ErrorKind, Value};
use crate::io::xml;
use crate::io::xlsx_review;
use crate::io::xlsx_rules::{self, Dxfs};
use crate::io::zip::ZipWriter;
use crate::io::ExportMode;
use crate::model::address::cell_name;
use crate::model::cell::number_text;
use crate::model::{CellInput, Visibility, Workbook};

pub(super) const MAIN_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG_REL_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const XML_DECL: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

/// Formula text as Excel stores it: newer functions get their `_xlfn.`
/// prefix, and `[@Qty]` becomes `Table1[[#This Row],[Qty]]`.
pub fn file_formula(wb: &Workbook, sheet: &str, col: u32, row: u32, expr: &Expr) -> String {
    let mut e = expr.clone();
    mark_parameters(&mut e, &mut Vec::new());
    e.walk_mut(&mut |node| match node {
        Expr::Call(name, _) => *name = excel_file_function(name),
        Expr::Structured(r) => {
            let Some(table) = r.table.clone().or_else(|| wb.table_for_reference(sheet, col, row, r)) else {
                *node = Expr::Error(ErrorKind::Ref);
                return;
            };
            if let Some(rest) = r.spec.trim().strip_prefix('@') {
                let rest = rest.trim();
                r.spec = if rest.is_empty() {
                    "#This Row".to_string()
                } else if rest.starts_with('[') {
                    format!("[#This Row],{}", rest)
                } else {
                    format!("[#This Row],[{}]", rest)
                };
            }
            r.table = Some(table);
        }
        _ => {}
    });
    e.to_string()
}

/// LET variables and LAMBDA parameters are stored as `_xlpm.name`.
fn mark_parameters(e: &mut Expr, scope: &mut Vec<String>) {
    match e {
        Expr::Name(n) if scope.iter().any(|s| s.eq_ignore_ascii_case(n)) => *n = format!("_xlpm.{}", n),
        Expr::Call(name, args) if name == "LET" || name == "LAMBDA" => {
            let before = scope.len();
            let last = args.len().saturating_sub(1);
            let lambda = name == "LAMBDA";
            for (i, a) in args.iter_mut().enumerate() {
                match a {
                    Expr::Name(p) if i < last && (lambda || i % 2 == 0) => {
                        scope.push(p.clone());
                        *p = format!("_xlpm.{}", p);
                    }
                    _ => mark_parameters(a, scope),
                }
            }
            scope.truncate(before);
        }
        Expr::Paren(x) | Expr::Unary(_, x) | Expr::Percent(x) => mark_parameters(x, scope),
        Expr::Binary(_, a, b) => {
            mark_parameters(a, scope);
            mark_parameters(b, scope);
        }
        Expr::Call(_, args) => args.iter_mut().for_each(|a| mark_parameters(a, scope)),
        Expr::Array(rows) => rows.iter_mut().flatten().for_each(|a| mark_parameters(a, scope)),
        Expr::Invoke(callee, args) => {
            mark_parameters(callee, scope);
            args.iter_mut().for_each(|a| mark_parameters(a, scope));
        }
        _ => {}
    }
}

/// Marks a cell as a dynamic array (Excel's `XLDAPR` cell metadata), so a
/// spilling formula reopens as a spill and not as a legacy `{=…}` array.
const DYNAMIC_ARRAY_METADATA: &str = "<metadata xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" \
     xmlns:xda=\"http://schemas.microsoft.com/office/spreadsheetml/2017/dynamicarray\">\
     <metadataTypes count=\"1\"><metadataType name=\"XLDAPR\" minSupportedVersion=\"120000\" copy=\"1\" pasteAll=\"1\" \
     pasteValues=\"1\" merge=\"1\" splitFirst=\"1\" rowColShift=\"1\" clearFormats=\"1\" clearComments=\"1\" assign=\"1\" \
     coerce=\"1\" cellMeta=\"1\"/></metadataTypes><futureMetadata name=\"XLDAPR\" count=\"1\"><bk><extLst>\
     <ext uri=\"{bdbb8cdc-fa1e-496e-a857-3c3f30c029c3}\"><xda:dynamicArrayProperties fDynamic=\"1\" fCollapsed=\"0\"/>\
     </ext></extLst></bk></futureMetadata><cellMetadata count=\"1\"><bk><rc t=\"1\" v=\"0\"/></bk></cellMetadata></metadata>";

/// How a formula is written into its cell.
enum FormulaXml<'a> {
    Plain(&'a str),
    /// A dynamic array spilling over `ref`.
    Spill(&'a str, Bounds),
}

/// Strings are stored once in a shared table and referenced by index.
#[derive(Default)]
struct SharedStrings {
    list: Vec<String>,
    index: HashMap<String, usize>,
    uses: usize,
}

impl SharedStrings {
    fn id(&mut self, s: &str) -> usize {
        self.uses += 1;
        if let Some(&i) = self.index.get(s) {
            return i;
        }
        self.list.push(s.to_string());
        self.index.insert(s.to_string(), self.list.len() - 1);
        self.list.len() - 1
    }

    fn xml(&self) -> String {
        let mut out = format!("{}<sst xmlns=\"{}\" count=\"{}\" uniqueCount=\"{}\">", XML_DECL, MAIN_NS, self.uses, self.list.len());
        for s in &self.list {
            let _ = write!(out, "<si><t xml:space=\"preserve\">{}</t></si>", xml::text(s, true));
        }
        out.push_str("</sst>");
        out
    }
}

/// One `<c>` element for a value (cached formula result or constant).
fn value_cell(out: &mut String, cell: &str, formula: Option<FormulaXml>, value: &Value, strings: &mut SharedStrings) {
    let (f, r) = match formula {
        None => (String::new(), cell.to_string()),
        Some(FormulaXml::Plain(f)) => (format!("<f>{}</f>", xml::text(f, true)), cell.to_string()),
        Some(FormulaXml::Spill(f, b)) => (
            format!("<f t=\"array\" ref=\"{}\">{}</f>", range_ref(&b), xml::text(f, true)),
            format!("{}\" cm=\"1", cell),
        ),
    };
    let formula = (!f.is_empty()).then_some(());
    let _ = match value {
        Value::Empty if formula.is_none() => Ok(()),
        Value::Empty => write!(out, "<c r=\"{}\">{}<v>0</v></c>", r, f),
        Value::Number(n) => write!(out, "<c r=\"{}\">{}<v>{}</v></c>", r, f, number_text(*n)),
        Value::Bool(b) => write!(out, "<c r=\"{}\" t=\"b\">{}<v>{}</v></c>", r, f, u8::from(*b)),
        // #CIRC! and #ERROR! are PotatoSheet's own; Excel files only hold its standard errors.
        Value::Error(e) if !e.in_excel_files() && formula.is_none() => {
            write!(out, "<c r=\"{}\" t=\"s\"><v>{}</v></c>", r, strings.id(e.code()))
        }
        Value::Error(e) if !e.in_excel_files() => write!(out, "<c r=\"{}\" t=\"e\">{}<v>#VALUE!</v></c>", r, f),
        Value::Error(e) => write!(out, "<c r=\"{}\" t=\"e\">{}<v>{}</v></c>", r, f, e.code()),
        Value::Text(s) if formula.is_some() => {
            write!(out, "<c r=\"{}\" t=\"str\">{}<v>{}</v></c>", r, f, xml::text(s, true))
        }
        Value::Text(s) => write!(out, "<c r=\"{}\" t=\"s\"><v>{}</v></c>", r, strings.id(s)),
    };
}

fn range_ref(b: &Bounds) -> String {
    if b.area() == 1 {
        cell_name(b.c0, b.r0)
    } else {
        format!("{}:{}", cell_name(b.c0, b.r0), cell_name(b.c1, b.r1))
    }
}

/// Build the workbook file. `active` is the sheet shown when it opens.
pub fn write(wb: &Workbook, active: &str, mode: ExportMode, macro_enabled: bool) -> Result<Vec<u8>, String> {
    let sheets = wb.sheet_names();
    let tables = wb.tables();
    let mut strings = SharedStrings::default();
    let mut zip = ZipWriter::new();
    let mut sheet_parts = Vec::new();
    let mut table_no = 0usize;
    let mut any_spill = false;
    let mut dxfs = Dxfs::default();
    let mut filter_names = Vec::new();
    let mut comment_parts = Vec::new();

    for (i, name) in sheets.iter().enumerate() {
        let sheet = wb.get_sheet(name).expect("listed sheet exists");
        let sheet_tables: Vec<_> = tables.iter().filter(|t| t.sheet == *name).collect();
        // Table headers must be text equal to the column names.
        let mut headers: HashMap<(u32, u32), &str> = HashMap::new();
        for t in &sheet_tables {
            for (k, col) in t.columns.iter().enumerate() {
                headers.insert((t.bounds.c0 + k as u32, t.bounds.r0), col);
            }
        }

        let mut out = format!("{}<worksheet xmlns=\"{}\" xmlns:r=\"{}\">", XML_DECL, MAIN_NS, REL_NS);
        if let Some([r, g, b]) = sheet.tab_color() {
            let _ = write!(out, "<sheetPr><tabColor rgb=\"FF{:02X}{:02X}{:02X}\"/></sheetPr>", r, g, b);
        }
        let extent = wb.used_extent(name);
        let dim = extent.map(|(c, r)| range_ref(&Bounds { c0: 0, r0: 0, c1: c, r1: r })).unwrap_or_else(|| "A1".into());
        let _ = write!(out, "<dimension ref=\"{}\"/>", dim);
        let selected = if name.eq_ignore_ascii_case(active) { " tabSelected=\"1\"" } else { "" };
        let _ = write!(out, "<sheetViews><sheetView workbookViewId=\"0\"{}/></sheetViews>", selected);
        out.push_str("<sheetData>");
        let rules = sheet.rules();
        let hidden = rules.all_hidden_rows();
        let mut hidden_left = hidden.iter().copied().peekable();
        // Hidden rows without cells still need a <row> to say so.
        fn empty_hidden_before(out: &mut String, hidden: &mut std::iter::Peekable<impl Iterator<Item = u32>>, limit: u32) {
            while let Some(r) = hidden.next_if(|&r| r < limit) {
                let _ = write!(out, "<row r=\"{}\" hidden=\"1\"/>", r + 1);
            }
        }
        if let Some((max_c, max_r)) = extent {
            let mut current_row = None;
            for (col, row) in wb.filled_cells(name, Bounds { c0: 0, r0: 0, c1: max_c, r1: max_r }) {
                if current_row != Some(row) {
                    if current_row.is_some() {
                        out.push_str("</row>");
                    }
                    empty_hidden_before(&mut out, &mut hidden_left, row);
                    if hidden_left.next_if_eq(&row).is_some() {
                        let _ = write!(out, "<row r=\"{}\" hidden=\"1\">", row + 1);
                    } else {
                        let _ = write!(out, "<row r=\"{}\">", row + 1);
                    }
                    current_row = Some(row);
                }
                let r = match xlsx_review::cell_xf(rules, col, row) {
                    0 => cell_name(col, row),
                    xf => format!("{}\" s=\"{}", cell_name(col, row), xf),
                };
                if let Some(header) = headers.get(&(col, row)) {
                    let _ = write!(out, "<c r=\"{}\" t=\"s\"><v>{}</v></c>", r, strings.id(header));
                    continue;
                }
                let value = wb.value(name, col, row);
                match sheet.get_input(col, row) {
                    CellInput::Formula(f) if mode == ExportMode::Raw => match f.expr() {
                        Some(expr) => {
                            let expr = wb.resolve_spill_refs(name, expr);
                            let text = file_formula(wb, name, col, row, &expr);
                            let xml = match wb.spill_range(name, col, row) {
                                Some(b) => {
                                    any_spill = true;
                                    FormulaXml::Spill(&text, b)
                                }
                                None => FormulaXml::Plain(&text),
                            };
                            value_cell(&mut out, &r, Some(xml), &value, &mut strings);
                        }
                        // A formula that does not parse is kept as its text.
                        None => value_cell(&mut out, &r, None, &Value::Text(format!("={}", f.source())), &mut strings),
                    },
                    _ => value_cell(&mut out, &r, None, &value, &mut strings),
                }
            }
            if current_row.is_some() {
                out.push_str("</row>");
            }
        }
        empty_hidden_before(&mut out, &mut hidden_left, u32::MAX);
        out.push_str("</sheetData>");
        out.push_str(&xlsx_review::sheet_protection_xml(sheet.protection(), rules));
        out.push_str(&xlsx_rules::auto_filter_xml(rules));
        out.push_str(&xlsx_rules::cond_format_xml(wb, name, rules, &mut dxfs));
        out.push_str(&xlsx_rules::validation_xml(wb, name, rules));
        filter_names.extend(xlsx_rules::filter_database_name(name, i, rules));

        let mut rels = String::new();
        if !sheet_tables.is_empty() {
            let _ = write!(out, "<tableParts count=\"{}\">", sheet_tables.len());
            for (k, t) in sheet_tables.iter().enumerate() {
                table_no += 1;
                let rid = format!("rId{}", k + 1);
                let _ = write!(out, "<tablePart r:id=\"{}\"/>", rid);
                let _ = write!(
                    rels,
                    "<Relationship Id=\"{}\" Type=\"{}/table\" Target=\"../tables/table{}.xml\"/>",
                    rid, REL_NS, table_no
                );
                zip_table(&mut zip, table_no, t)?;
            }
            out.push_str("</tableParts>");
        }
        if !rules.notes.is_empty() {
            comment_parts.push(i + 1);
            let k = sheet_tables.len();
            let _ = write!(
                rels,
                "<Relationship Id=\"rId{}\" Type=\"{}/comments\" Target=\"../comments{}.xml\"/>\
                 <Relationship Id=\"rId{}\" Type=\"{}/vmlDrawing\" Target=\"../drawings/vmlDrawing{}.vml\"/>",
                k + 1,
                REL_NS,
                i + 1,
                k + 2,
                REL_NS,
                i + 1
            );
            // <legacyDrawing> comes before <tableParts>.
            let drawing = format!("<legacyDrawing r:id=\"rId{}\"/>", k + 2);
            match out.find("<tableParts") {
                Some(at) => out.insert_str(at, &drawing),
                None => out.push_str(&drawing),
            }
            zip_later(&mut sheet_parts, format!("xl/comments{}.xml", i + 1), format!("{}{}", XML_DECL, xlsx_review::comments_xml(&rules.notes)));
            zip_later(&mut sheet_parts, format!("xl/drawings/vmlDrawing{}.vml", i + 1), xlsx_review::vml_xml(&rules.notes, i + 1));
        }
        out.push_str("</worksheet>");
        zip_later(&mut sheet_parts, format!("xl/worksheets/sheet{}.xml", i + 1), out);
        if !rels.is_empty() {
            zip_later(
                &mut sheet_parts,
                format!("xl/worksheets/_rels/sheet{}.xml.rels", i + 1),
                format!("{}<Relationships xmlns=\"{}\">{}</Relationships>", XML_DECL, PKG_REL_NS, rels),
            );
        }
    }

    // Content types.
    let main_type = if macro_enabled {
        "application/vnd.ms-excel.sheet.macroEnabled.main+xml"
    } else {
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"
    };
    let mut types = format!(
        "{}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Default Extension=\"vml\" ContentType=\"application/vnd.openxmlformats-officedocument.vmlDrawing\"/>\
         <Override PartName=\"/xl/workbook.xml\" ContentType=\"{}\"/>\
         <Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>\
         <Override PartName=\"/xl/sharedStrings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml\"/>",
        XML_DECL, main_type
    );
    for i in 1..=sheets.len() {
        let _ = write!(
            types,
            "<Override PartName=\"/xl/worksheets/sheet{}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>",
            i
        );
    }
    for i in &comment_parts {
        let _ = write!(
            types,
            "<Override PartName=\"/xl/comments{}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml\"/>",
            i
        );
    }
    if any_spill {
        types.push_str(
            "<Override PartName=\"/xl/metadata.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheetMetadata+xml\"/>",
        );
    }
    for i in 1..=table_no {
        let _ = write!(
            types,
            "<Override PartName=\"/xl/tables/table{}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml\"/>",
            i
        );
    }
    types.push_str("</Types>");
    zip.add("[Content_Types].xml", types.as_bytes())?;
    zip.add(
        "_rels/.rels",
        format!(
            "{}<Relationships xmlns=\"{}\"><Relationship Id=\"rId1\" Type=\"{}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>",
            XML_DECL, PKG_REL_NS, REL_NS
        )
        .as_bytes(),
    )?;

    // Workbook: sheets, which one is active, defined names.
    let first_visible = sheets
        .iter()
        .position(|s| wb.get_sheet(s).is_some_and(|s| s.is_visible()))
        .ok_or("A workbook needs at least one visible sheet")?;
    let active_index = sheets
        .iter()
        .position(|s| s.eq_ignore_ascii_case(active) && wb.get_sheet(s).is_some_and(|s| s.is_visible()))
        .unwrap_or(first_visible);
    let mut book = format!(
        "{}<workbook xmlns=\"{}\" xmlns:r=\"{}\">{}<bookViews><workbookView activeTab=\"{}\"/></bookViews><sheets>",
        XML_DECL,
        MAIN_NS,
        REL_NS,
        xlsx_review::workbook_protection_xml(wb.structure_lock()),
        active_index
    );
    for (i, name) in sheets.iter().enumerate() {
        let state = match wb.get_sheet(name).map(|s| s.visibility()) {
            Some(Visibility::Hidden) => " state=\"hidden\"",
            Some(Visibility::VeryHidden) => " state=\"veryHidden\"",
            _ => "",
        };
        let _ = write!(book, "<sheet name=\"{}\" sheetId=\"{}\"{} r:id=\"rId{}\"/>", xml::attr(name), i + 1, state, i + 1);
    }
    book.push_str("</sheets>");
    let names = wb.names();
    if !names.is_empty() || !filter_names.is_empty() {
        book.push_str("<definedNames>");
        for n in &filter_names {
            book.push_str(n);
        }
        for n in &names {
            let local = n
                .scope
                .as_ref()
                .and_then(|s| sheets.iter().position(|x| x == s))
                .map(|i| format!(" localSheetId=\"{}\"", i))
                .unwrap_or_default();
            let text = match parse_formula(&n.refers_to) {
                Ok(expr) => file_formula(wb, n.scope.as_deref().unwrap_or(&sheets[0]), 0, 0, &expr),
                Err(_) => n.refers_to.clone(),
            };
            let _ = write!(book, "<definedName name=\"{}\"{}>{}</definedName>", xml::attr(&n.name), local, xml::text(&text, true));
        }
        book.push_str("</definedNames>");
    }
    // Ask Excel to recalculate on open, so results always match its own engine.
    book.push_str("<calcPr calcId=\"191029\" fullCalcOnLoad=\"1\"/></workbook>");
    zip.add("xl/workbook.xml", book.as_bytes())?;

    let mut wb_rels = format!("{}<Relationships xmlns=\"{}\">", XML_DECL, PKG_REL_NS);
    for i in 1..=sheets.len() {
        let _ = write!(wb_rels, "<Relationship Id=\"rId{}\" Type=\"{}/worksheet\" Target=\"worksheets/sheet{}.xml\"/>", i, REL_NS, i);
    }
    let n = sheets.len();
    let _ = write!(wb_rels, "<Relationship Id=\"rId{}\" Type=\"{}/styles\" Target=\"styles.xml\"/>", n + 1, REL_NS);
    let _ = write!(wb_rels, "<Relationship Id=\"rId{}\" Type=\"{}/sharedStrings\" Target=\"sharedStrings.xml\"/>", n + 2, REL_NS);
    if any_spill {
        let _ = write!(wb_rels, "<Relationship Id=\"rId{}\" Type=\"{}/sheetMetadata\" Target=\"metadata.xml\"/>", n + 3, REL_NS);
        zip.add("xl/metadata.xml", format!("{}{}", XML_DECL, DYNAMIC_ARRAY_METADATA).as_bytes())?;
    }
    wb_rels.push_str("</Relationships>");
    zip.add("xl/_rels/workbook.xml.rels", wb_rels.as_bytes())?;

    let styles = format!(
        "{}<styleSheet xmlns=\"{}\"><fonts count=\"1\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts>\
         <fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills>\
         <borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders>\
         <cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>\
         {}<cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles>{}</styleSheet>",
        XML_DECL,
        MAIN_NS,
        xlsx_review::CELL_XFS,
        dxfs.xml()
    );
    zip.add("xl/styles.xml", styles.as_bytes())?;
    for (path, content) in sheet_parts {
        zip.add(&path, content.as_bytes())?;
    }
    zip.add("xl/sharedStrings.xml", strings.xml().as_bytes())?;
    zip.finish()
}

fn zip_later(parts: &mut Vec<(String, String)>, path: String, content: String) {
    parts.push((path, content));
}

fn zip_table(zip: &mut ZipWriter, id: usize, t: &crate::model::TableInfo) -> Result<(), String> {
    let totals = if t.totals_row { " totalsRowCount=\"1\"" } else { "" };
    let filter_end = if t.totals_row { t.bounds.r1 - 1 } else { t.bounds.r1 };
    let filter = Bounds { r1: filter_end, ..t.bounds };
    let mut out = format!(
        "{}<table xmlns=\"{}\" id=\"{}\" name=\"{}\" displayName=\"{}\" ref=\"{}\"{}><autoFilter ref=\"{}\"/><tableColumns count=\"{}\">",
        XML_DECL,
        MAIN_NS,
        id,
        xml::attr(&t.name),
        xml::attr(&t.name),
        range_ref(&t.bounds),
        totals,
        range_ref(&filter),
        t.columns.len()
    );
    for (i, c) in t.columns.iter().enumerate() {
        let _ = write!(out, "<tableColumn id=\"{}\" name=\"{}\"/>", i + 1, xml::attr(c));
    }
    out.push_str("</tableColumns><tableStyleInfo name=\"TableStyleMedium2\" showFirstColumn=\"0\" showLastColumn=\"0\" showRowStripes=\"1\" showColumnStripes=\"0\"/></table>");
    zip.add(&format!("xl/tables/table{}.xml", id), out.as_bytes())
}
