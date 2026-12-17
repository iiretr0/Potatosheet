//! Writing Office Open XML workbooks (`.xlsx`, `.xlsm`).
//!
//! Kept: every sheet in order, hidden state, tab colours, values, formulas
//! (with their last results, so other programs show numbers straight away),
//! defined names with their scope, tables, AutoFilters, hidden rows, data
//! validation, conditional formatting, notes, protection and locked or
//! hidden cells, cell formatting (number formats, fonts, fills, borders,
//! alignment), column widths, row heights, merged cells, frozen panes and
//! pictures. Charts, shapes, the theme, custom XML, document properties and
//! (in `.xlsm` files) macros from the file that was opened are written back
//! unchanged (see `xlsx_keep`).

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::formula::ast::{Bounds, Expr};
use crate::formula::dialect::excel_file_function;
use crate::formula::parser::parse_formula;
use crate::formula::value::{ErrorKind, Value};
use crate::io::xml;
use crate::io::xlsx_chart;
use crate::io::xlsx_keep::{rel_xml, relative, KeptWriter};
use crate::io::xlsx_layout::{self, XfTable};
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
    /// The first cell of a run of one formula filled down `ref`, as Excel
    /// writes them: the text once, then each cell points back to it.
    SharedFirst(&'a str, usize, Bounds),
    Shared(usize),
}

/// How a formula cell is written as part of a shared run.
#[derive(Clone, Copy)]
enum Run {
    First(usize, Bounds),
    Rest(usize),
}

/// Runs of cells down a column sharing one formula (two or more cells),
/// numbered for the file. Formulas whose file text depends on the cell
/// (table references, spill references) or that spill are left out.
fn shared_runs(wb: &Workbook, name: &str, sheet: &crate::model::Sheet) -> std::collections::HashMap<(u32, u32), Run> {
    let mut cells: Vec<(u32, u32, usize)> = sheet
        .iter_cells()
        .filter_map(|((c, r), input)| {
            let f = input.as_formula()?;
            let id = f.shared_id()?;
            let (template, ..) = f.parts()?;
            let mut plain = true;
            template.walk(&mut |e| plain &= !matches!(e, Expr::Structured(_) | Expr::Spill(_)));
            (plain && wb.spill_range(name, c, r).is_none() && wb.blocked_spill(name, c, r).is_none()).then_some((c, r, id))
        })
        .collect();
    cells.sort_unstable();
    let mut out = std::collections::HashMap::new();
    let mut i = 0;
    let mut si = 0;
    while i < cells.len() {
        let (c, r0, id) = cells[i];
        let mut j = i + 1;
        while j < cells.len() && cells[j].0 == c && cells[j].1 == cells[j - 1].1 + 1 && cells[j].2 == id {
            j += 1;
        }
        if j - i >= 2 {
            let r1 = cells[j - 1].1;
            out.insert((c, r0), Run::First(si, Bounds { c0: c, r0, c1: c, r1 }));
            for &(c, r, _) in &cells[i + 1..j] {
                out.insert((c, r), Run::Rest(si));
            }
            si += 1;
        }
        i = j;
    }
    out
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
    let spill_cell;
    let (f, r): (String, &str) = match formula {
        None => (String::new(), cell),
        Some(FormulaXml::Plain(f)) => (format!("<f>{}</f>", xml::text(f, true)), cell),
        Some(FormulaXml::Spill(f, b)) => {
            spill_cell = format!("{}\" cm=\"1", cell);
            (format!("<f t=\"array\" ref=\"{}\">{}</f>", range_ref(&b), xml::text(f, true)), &spill_cell)
        }
        Some(FormulaXml::SharedFirst(f, si, b)) => (format!("<f t=\"shared\" ref=\"{}\" si=\"{}\">{}</f>", range_ref(&b), si, xml::text(f, true)), cell),
        Some(FormulaXml::Shared(si)) => (format!("<f t=\"shared\" si=\"{}\"/>", si), cell),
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
    let mut sheet_parts: Vec<(String, Part)> = Vec::new();
    let mut table_no = 0usize;
    let mut any_spill = false;
    let mut dxfs = Dxfs::default();
    let mut filter_names = Vec::new();
    let mut comment_parts = Vec::new();
    let mut xfs = XfTable::new();
    let mut col_names: Vec<String> = Vec::new();
    let mut drawing_parts: Vec<usize> = Vec::new();
    let mut image_kinds: Vec<&'static str> = Vec::new();
    let mut image_no = 1usize;
    let mut kept = KeptWriter::default();
    // Pivot tables kept from the opened file (caches and tables, one set).
    let pivots = wb.kept_package().map(|k| &k.pivots).filter(|p| !p.is_empty());
    let pivot_paths = match pivots {
        Some(p) => kept.write_set(&mut zip, &p.parts)?,
        None => Vec::new(),
    };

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
        let code_name = sheet.layout().code_name.as_deref().map(|c| format!(" codeName=\"{}\"", xml::attr(c))).unwrap_or_default();
        match sheet.tab_color() {
            Some([r, g, b]) => {
                let _ = write!(out, "<sheetPr{}><tabColor rgb=\"FF{:02X}{:02X}{:02X}\"/></sheetPr>", code_name, r, g, b);
            }
            None if !code_name.is_empty() => {
                let _ = write!(out, "<sheetPr{}/>", code_name);
            }
            None => {}
        }
        let extent = wb.used_extent(name);
        let dim = extent.map(|(c, r)| range_ref(&Bounds { c0: 0, r0: 0, c1: c, r1: r })).unwrap_or_else(|| "A1".into());
        let _ = write!(out, "<dimension ref=\"{}\"/>", dim);
        let selected = name.eq_ignore_ascii_case(active);
        let layout = sheet.layout();
        let formats = sheet.formats();
        out.push_str(&xlsx_layout::sheet_views_xml(layout, selected));
        out.push_str(&xlsx_layout::cols_xml(layout, formats, &mut |style| xfs.id(style, 0)));
        out.push_str("<sheetData>");
        let rules = sheet.rules();
        let hidden = rules.all_hidden_rows();
        // Every row that needs a <row>: cells with data or a format, hidden
        // rows, and rows with their own height or format.
        let filled = match extent {
            Some((max_c, max_r)) => wb.filled_cells(name, Bounds { c0: 0, r0: 0, c1: max_c, r1: max_r }),
            None => Vec::new(),
        };
        let styled = xlsx_layout::formatted_cells_sorted(formats);
        let mut cells: Vec<(u32, u32)> = Vec::with_capacity(filled.len() + styled.len());
        {
            // Merge two row-major lists without repeats.
            let (mut a, mut b) = (filled.iter().peekable(), styled.iter().peekable());
            loop {
                let next = match (a.peek(), b.peek()) {
                    (Some(&&x), Some(&&y)) => {
                        let (kx, ky) = ((x.1, x.0), (y.1, y.0));
                        if kx < ky {
                            a.next();
                            x
                        } else if ky < kx {
                            b.next();
                            y
                        } else {
                            a.next();
                            b.next();
                            x
                        }
                    }
                    (Some(&&x), None) => {
                        a.next();
                        x
                    }
                    (None, Some(&&y)) => {
                        b.next();
                        y
                    }
                    (None, None) => break,
                };
                cells.push(next);
            }
        }
        let mut rows: std::collections::BTreeSet<u32> = cells.iter().map(|&(_, r)| r).collect();
        rows.extend(hidden.iter().copied());
        rows.extend(xlsx_layout::rows_with_layout(layout, formats).into_keys());
        let runs = if mode == ExportMode::Raw { shared_runs(wb, name, sheet) } else { Default::default() };
        let mut next_cell = 0usize;
        let sid = wb.sheet_id(name);
        let mut r_buf = String::new();
        let mut packer = super::zip::PartPacker::default();
        for row in rows {
            let mut attrs = xlsx_layout::row_attrs(layout, formats, row, &mut |style| xfs.id(style, 0));
            if hidden.contains(&row) {
                attrs.push_str(" hidden=\"1\"");
            }
            let start = next_cell;
            while next_cell < cells.len() && cells[next_cell].1 == row {
                next_cell += 1;
            }
            if start == next_cell {
                let _ = write!(out, "<row r=\"{}\"{}/>", row + 1, attrs);
                continue;
            }
            let _ = write!(out, "<row r=\"{}\"{}>", row + 1, attrs);
            for &(col, row) in &cells[start..next_cell] {
                while col_names.len() <= col as usize {
                    col_names.push(crate::model::address::col_label(col_names.len() as u32));
                }
                r_buf.clear();
                let _ = write!(r_buf, "{}{}", col_names[col as usize], row + 1);
                match xfs.id(formats.at(col, row), xlsx_review::cell_xf(rules, col, row)) {
                    0 => {}
                    xf => {
                        let _ = write!(r_buf, "\" s=\"{}", xf);
                    }
                }
                let r: &str = &r_buf;
                if let Some(header) = headers.get(&(col, row)) {
                    let _ = write!(out, "<c r=\"{}\" t=\"s\"><v>{}</v></c>", r, strings.id(header));
                    continue;
                }
                let value = match sid {
                    Some(id) => wb.value_at(crate::model::deps::CellKey::new(id, col, row)),
                    None => Value::Error(ErrorKind::Ref),
                };
                let run = if mode == ExportMode::Raw { runs.get(&(col, row)).copied() } else { None };
                if let Some(Run::Rest(si)) = run {
                    value_cell(&mut out, r, Some(FormulaXml::Shared(si)), &value, &mut strings);
                    continue;
                }
                match sheet.get_input(col, row) {
                    CellInput::Formula(f) if mode == ExportMode::Raw => match f.expr() {
                        Some(expr) => {
                            let expr = wb.resolve_spill_refs(name, &expr);
                            let text = file_formula(wb, name, col, row, &expr);
                            let xml = match (wb.spill_range(name, col, row), run) {
                                (Some(b), _) => {
                                    any_spill = true;
                                    FormulaXml::Spill(&text, b)
                                }
                                (None, Some(Run::First(si, b))) => FormulaXml::SharedFirst(&text, si, b),
                                (None, _) => FormulaXml::Plain(&text),
                            };
                            value_cell(&mut out, r, Some(xml), &value, &mut strings);
                        }
                        // A formula from a file that PotatoSheet cannot read is
                        // written back as it came (Excel recalculates it on
                        // opening); one typed with a mistake is kept as text.
                        None if f.is_from_file() => value_cell(&mut out, r, Some(FormulaXml::Plain(&f.source())), &Value::Error(ErrorKind::Name), &mut strings),
                        None => value_cell(&mut out, r, None, &Value::Text(format!("={}", f.source())), &mut strings),
                    },
                    // A formatted cell without data is written empty.
                    _ if value == Value::Empty => {
                        let _ = write!(out, "<c r=\"{}\"/>", r);
                    }
                    _ => value_cell(&mut out, r, None, &value, &mut strings),
                }
            }
            out.push_str("</row>");
            packer.spill(&mut out);
        }
        out.push_str("</sheetData>");
        out.push_str(&xlsx_review::sheet_protection_xml(sheet.protection(), rules));
        out.push_str(&xlsx_rules::auto_filter_xml(rules));
        out.push_str(&xlsx_layout::merges_xml(layout));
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
        if !layout.pictures.is_empty() || layout.objects.is_some() {
            let rid = format!("rId{}", sheet_tables.len() + 3);
            let _ = write!(rels, "<Relationship Id=\"{}\" Type=\"{}/drawing\" Target=\"../drawings/drawing{}.xml\"/>", rid, REL_NS, i + 1);
            // <drawing> comes before <legacyDrawing> and <tableParts>.
            let drawing = format!("<drawing r:id=\"{}\"/>", rid);
            match out.find("<legacyDrawing").or_else(|| out.find("<tableParts")) {
                Some(at) => out.insert_str(at, &drawing),
                None => out.push_str(&drawing),
            }
            let first_id = layout.objects.as_ref().map_or(0, |o| o.max_shape_id) + 2;
            let mut targets = Vec::with_capacity(layout.pictures.len());
            for p in &layout.pictures {
                if let Some(spec) = &p.chart {
                    let path = kept.numbered("xl/charts/chart", ".xml");
                    zip.add(&path, xlsx_chart::chart_xml(spec, wb).as_bytes())?;
                    kept.types.push((path.clone(), xlsx_chart::CHART_TYPE.to_string()));
                    targets.push(format!("../charts/{}", path.rsplit('/').next().unwrap_or_default()));
                } else {
                    zip.add(&format!("xl/media/image{}.{}", image_no, p.kind.extension()), &p.data)?;
                    targets.push(format!("../media/image{}.{}", image_no, p.kind.extension()));
                    image_no += 1;
                    if !image_kinds.contains(&p.kind.extension()) {
                        image_kinds.push(p.kind.extension());
                    }
                }
            }
            let (mut xml, mut drels) = xlsx_layout::drawing_xml(&layout.pictures, &targets, first_id);
            if let Some(objects) = &layout.objects {
                let path = format!("xl/drawings/drawing{}.xml", i + 1);
                kept.merge_drawing(&mut zip, objects, &path, &mut xml, &mut drels)?;
            }
            zip_later(&mut sheet_parts, format!("xl/drawings/drawing{}.xml", i + 1), xml);
            zip_later(&mut sheet_parts, format!("xl/drawings/_rels/drawing{}.xml.rels", i + 1), drels);
            drawing_parts.push(i + 1);
        }
        if let Some(p) = pivots {
            for (k, (_, rel_type, part)) in p.tables.iter().filter(|t| t.0 == *name).enumerate() {
                rel_xml(&mut rels, &format!("rIdP{}", k + 1), rel_type, &relative("xl/worksheets", &pivot_paths[*part]), false);
            }
        }
        out.push_str("</worksheet>");
        sheet_parts.push((format!("xl/worksheets/sheet{}.xml", i + 1), Part::Packed(packer.finish(out.into_bytes()))));
        if !rels.is_empty() {
            zip_later(
                &mut sheet_parts,
                format!("xl/worksheets/_rels/sheet{}.xml.rels", i + 1),
                format!("{}<Relationships xmlns=\"{}\">{}</Relationships>", XML_DECL, PKG_REL_NS, rels),
            );
        }
    }

    // Parts kept from the opened file: document properties from the
    // package root; theme, custom XML and (in .xlsm) macros from the workbook.
    let mut root_rels = String::new();
    let mut book_rels = String::new();
    let mut code_name = None;
    let mut link_refs = String::new();
    if let Some(k) = wb.kept_package() {
        for (n, (rel_type, set)) in k.package_parts.iter().enumerate() {
            let paths = kept.write_set(&mut zip, set)?;
            rel_xml(&mut root_rels, &format!("rIdK{}", n + 1), rel_type, &paths[0], false);
        }
        let vba = k.vba.iter().filter(|_| macro_enabled);
        for (n, (rel_type, set)) in k.workbook_parts.iter().chain(vba).enumerate() {
            let paths = kept.write_set(&mut zip, set)?;
            let target = paths[0].strip_prefix("xl/").map_or_else(|| format!("/{}", paths[0]), str::to_string);
            rel_xml(&mut book_rels, &format!("rIdK{}", n + 1), rel_type, &target, false);
        }
        code_name = k.code_name.as_deref();
        // Linked workbooks, in order: formulas call the first one [1].
        for (n, link) in k.links.iter().enumerate() {
            let rid = format!("rIdE{}", n + 1);
            let paths = kept.write_set(&mut zip, &link.parts)?;
            let _ = write!(link_refs, "<externalReference r:id=\"{}\"/>", rid);
            rel_xml(&mut book_rels, &rid, &link.rel_type, &relative("xl", &paths[0]), false);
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
    for ext in &image_kinds {
        let mime = match *ext {
            "png" => "image/png",
            "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            _ => "image/bmp",
        };
        let _ = write!(types, "<Default Extension=\"{}\" ContentType=\"{}\"/>", ext, mime);
    }
    for i in &drawing_parts {
        let _ = write!(
            types,
            "<Override PartName=\"/xl/drawings/drawing{}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.drawing+xml\"/>",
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
    types.push_str(&kept.content_types_xml());
    types.push_str("</Types>");
    zip.add("[Content_Types].xml", types.as_bytes())?;
    zip.add(
        "_rels/.rels",
        format!(
            "{}<Relationships xmlns=\"{}\"><Relationship Id=\"rId1\" Type=\"{}/officeDocument\" Target=\"xl/workbook.xml\"/>{}</Relationships>",
            XML_DECL, PKG_REL_NS, REL_NS, root_rels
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
        "{}<workbook xmlns=\"{}\" xmlns:r=\"{}\">{}{}<bookViews><workbookView activeTab=\"{}\"/></bookViews><sheets>",
        XML_DECL,
        MAIN_NS,
        REL_NS,
        code_name.map(|c| format!("<workbookPr codeName=\"{}\"/>", xml::attr(c))).unwrap_or_default(),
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
    if !link_refs.is_empty() {
        let _ = write!(book, "<externalReferences>{}</externalReferences>", link_refs);
    }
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
    book.push_str("<calcPr calcId=\"191029\" fullCalcOnLoad=\"1\"/>");
    if let Some(p) = pivots {
        book.push_str("<pivotCaches>");
        for (k, (cache_id, rel_type, part)) in p.caches.iter().enumerate() {
            let rid = format!("rIdP{}", k + 1);
            let _ = write!(book, "<pivotCache cacheId=\"{}\" r:id=\"{}\"/>", cache_id, rid);
            rel_xml(&mut book_rels, &rid, rel_type, &relative("xl", &pivot_paths[*part]), false);
        }
        book.push_str("</pivotCaches>");
    }
    book.push_str("</workbook>");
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
    wb_rels.push_str(&book_rels);
    wb_rels.push_str("</Relationships>");
    zip.add("xl/_rels/workbook.xml.rels", wb_rels.as_bytes())?;

    let styles = xfs.xml(wb.styles(), &dxfs.xml());
    zip.add("xl/styles.xml", styles.as_bytes())?;
    for (path, content) in sheet_parts {
        match content {
            Part::Text(t) => zip.add(&path, t.as_bytes())?,
            Part::Packed(p) => zip.add_packed(&path, &p)?,
        }
    }
    zip.add("xl/sharedStrings.xml", strings.xml().as_bytes())?;
    zip.finish()
}

/// A part kept until the styles are known: text, or a worksheet already compressed.
enum Part {
    Text(String),
    Packed(super::zip::PackedPart),
}

fn zip_later(parts: &mut Vec<(String, Part)>, path: String, content: String) {
    parts.push((path, Part::Text(content)));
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
