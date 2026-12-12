//! Writing OpenDocument spreadsheets (`.ods`, as used by LibreOffice).
//!
//! Kept: sheets in order, hidden state, tab colours, values, formulas (as
//! OpenFormula, with cached results), and defined names with their scope.
//! OpenDocument has no Excel tables, so table references are written as the
//! plain ranges they stand for: results stay the same.

use std::fmt::Write as _;

use crate::formula::ast::{Bounds, Expr};
use crate::formula::dialect::{excel_to_openformula, ods_range_address};
use crate::formula::parser::parse_formula;
use crate::formula::value::Value;
use crate::io::xml;
use crate::io::zip::ZipWriter;
use crate::io::ExportMode;
use crate::model::cell::number_text;
use crate::model::{CellInput, NameInfo, Visibility, Workbook};

const MIME: &str = "application/vnd.oasis.opendocument.spreadsheet";
const NAMESPACES: &str = "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" \
    xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" \
    xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" \
    xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" \
    xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\" \
    xmlns:of=\"urn:oasis:names:tc:opendocument:xmlns:of:1.2\" \
    xmlns:calcext=\"urn:org:documentfoundation:names:experimental:calc:xmlns:calcext:1.0\" \
    xmlns:tableooo=\"http://openoffice.org/2009/table\"";

/// Text as one `<text:p>` per line.
fn paragraphs(s: &str) -> String {
    s.split('\n').map(|line| format!("<text:p>{}</text:p>", xml::text(line, false))).collect()
}

/// Attributes and content describing a value (constant or cached result).
fn value_parts(value: &Value) -> (String, String) {
    match value {
        Value::Empty => (String::new(), String::new()),
        Value::Number(n) => (
            format!(" office:value-type=\"float\" calcext:value-type=\"float\" office:value=\"{}\"", number_text(*n)),
            paragraphs(&crate::formula::value::format_general(*n)),
        ),
        Value::Text(s) => (
            // The exact text goes in the attribute: paragraph text would
            // lose repeated spaces.
            format!(" office:value-type=\"string\" calcext:value-type=\"string\" office:string-value=\"{}\"", xml::attr(s)),
            paragraphs(s),
        ),
        Value::Bool(b) => (
            format!(" office:value-type=\"boolean\" calcext:value-type=\"boolean\" office:boolean-value=\"{}\"", b),
            paragraphs(if *b { "TRUE" } else { "FALSE" }),
        ),
        Value::Error(e) => (
            " office:value-type=\"string\" calcext:value-type=\"error\" office:string-value=\"\"".to_string(),
            paragraphs(e.code()),
        ),
    }
}

fn formula_attr(expr: &Expr) -> String {
    format!(" table:formula=\"of:={}\"", xml::attr(&excel_to_openformula(expr)))
}

/// `<table:named-range>` for plain references, `<table:named-expression>` otherwise.
fn named(n: &NameInfo, base_sheet: &str) -> String {
    let base = ods_range_address(base_sheet, 0, 0, 0, 0);
    let expr = parse_formula(&n.refers_to).ok();
    let simple = match &expr {
        Some(Expr::Ref(r)) => r.sheet.clone().map(|s| (s, Bounds::cell(r.col, r.row))),
        Some(Expr::Range(r)) if !r.whole_columns => r.sheet.clone().map(|s| (s, r.bounds())),
        _ => None,
    };
    match (simple, expr) {
        (Some((sheet, b)), _) => format!(
            "<table:named-range table:name=\"{}\" table:base-cell-address=\"{}\" table:cell-range-address=\"{}\"/>",
            xml::attr(&n.name),
            xml::attr(&base),
            xml::attr(&ods_range_address(&sheet, b.c0, b.r0, b.c1, b.r1))
        ),
        (None, Some(e)) => format!(
            "<table:named-expression table:name=\"{}\" table:base-cell-address=\"{}\" table:expression=\"of:={}\"/>",
            xml::attr(&n.name),
            xml::attr(&base),
            xml::attr(&excel_to_openformula(&e))
        ),
        (None, None) => String::new(),
    }
}

pub fn write(wb: &Workbook, mode: ExportMode) -> Result<Vec<u8>, String> {
    let sheets = wb.sheet_names();
    let names = wb.names();
    let mut styles = String::new();
    let mut body = String::new();

    for (i, name) in sheets.iter().enumerate() {
        let sheet = wb.get_sheet(name).expect("listed sheet exists");
        let display = if sheet.visibility() == Visibility::Visible { "true" } else { "false" };
        let color = sheet
            .tab_color()
            .map(|[r, g, b]| format!(" tableooo:tab-color=\"#{:02X}{:02X}{:02X}\"", r, g, b))
            .unwrap_or_default();
        let _ = write!(
            styles,
            "<style:style style:name=\"ta{}\" style:family=\"table\"><style:table-properties table:display=\"{}\"{}/></style:style>",
            i + 1,
            display,
            color
        );

        let _ = write!(body, "<table:table table:name=\"{}\" table:style-name=\"ta{}\">", xml::attr(name), i + 1);
        let extent = wb.used_extent(name);
        let cols = extent.map_or(1, |(c, _)| c + 1);
        let _ = write!(body, "<table:table-column table:number-columns-repeated=\"{}\"/>", cols);
        match extent {
            None => body.push_str("<table:table-row><table:table-cell/></table:table-row>"),
            Some((max_c, max_r)) => {
                let filled = wb.filled_cells(name, Bounds { c0: 0, r0: 0, c1: max_c, r1: max_r });
                let mut idx = 0;
                let mut row = 0;
                while row <= max_r {
                    // Runs of empty rows are written once, repeated.
                    let next_filled = filled.get(idx).map_or(max_r + 1, |&(_, r)| r);
                    if next_filled > row {
                        let gap = next_filled.min(max_r + 1) - row;
                        if gap > 0 {
                            let _ = write!(
                                body,
                                "<table:table-row table:number-rows-repeated=\"{}\"><table:table-cell/></table:table-row>",
                                gap
                            );
                            row += gap;
                            continue;
                        }
                    }
                    body.push_str("<table:table-row>");
                    let mut col = 0;
                    while idx < filled.len() && filled[idx].1 == row {
                        let c = filled[idx].0;
                        if c > col {
                            let _ = write!(body, "<table:table-cell table:number-columns-repeated=\"{}\"/>", c - col);
                        }
                        let value = wb.value(name, c, row);
                        let formula = match sheet.get_input(c, row) {
                            CellInput::Formula(f) if mode == ExportMode::Raw => Some(f),
                            _ => None,
                        };
                        let (attrs, content) = match formula {
                            Some(f) => match f.expr() {
                                Some(expr) => {
                                    let resolved = wb.resolve_spill_refs(name, &wb.resolve_tables(name, c, row, &expr));
                                    let (a, p) = value_parts(&value);
                                    // A dynamic array is written as a matrix formula over its spill area.
                                    let matrix = wb
                                        .spill_range(name, c, row)
                                        .map(|b| {
                                            format!(
                                                " table:number-matrix-columns-spanned=\"{}\" table:number-matrix-rows-spanned=\"{}\"",
                                                b.width(),
                                                b.height()
                                            )
                                        })
                                        .unwrap_or_default();
                                    (format!("{}{}{}", formula_attr(&resolved), matrix, a), p)
                                }
                                None => value_parts(&Value::Text(format!("={}", f.source()))),
                            },
                            None => value_parts(&value),
                        };
                        let _ = write!(body, "<table:table-cell{}>{}</table:table-cell>", attrs, content);
                        col = c + 1;
                        idx += 1;
                    }
                    body.push_str("</table:table-row>");
                    row += 1;
                }
            }
        }
        let local: Vec<&NameInfo> = names.iter().filter(|n| n.scope.as_deref() == Some(name.as_str())).collect();
        if !local.is_empty() {
            body.push_str("<table:named-expressions>");
            for n in local {
                body.push_str(&named(n, name));
            }
            body.push_str("</table:named-expressions>");
        }
        body.push_str("</table:table>");
    }
    let global: Vec<&NameInfo> = names.iter().filter(|n| n.scope.is_none()).collect();
    if !global.is_empty() {
        body.push_str("<table:named-expressions>");
        for n in global {
            body.push_str(&named(n, &sheets[0]));
        }
        body.push_str("</table:named-expressions>");
    }

    let content = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-content {} office:version=\"1.2\">\
         <office:automatic-styles>{}</office:automatic-styles>\
         <office:body><office:spreadsheet>{}</office:spreadsheet></office:body></office:document-content>",
        NAMESPACES, styles, body
    );
    let styles_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-styles {} office:version=\"1.2\"/>",
        NAMESPACES
    );
    let manifest = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.2\">\
         <manifest:file-entry manifest:full-path=\"/\" manifest:version=\"1.2\" manifest:media-type=\"{}\"/>\
         <manifest:file-entry manifest:full-path=\"content.xml\" manifest:media-type=\"text/xml\"/>\
         <manifest:file-entry manifest:full-path=\"styles.xml\" manifest:media-type=\"text/xml\"/>\
         </manifest:manifest>",
        MIME
    );

    let mut zip = ZipWriter::new();
    // The mime type must come first, uncompressed.
    zip.add("mimetype", MIME.as_bytes())?;
    zip.add("META-INF/manifest.xml", manifest.as_bytes())?;
    zip.add("styles.xml", styles_xml.as_bytes())?;
    zip.add("content.xml", content.as_bytes())?;
    zip.finish()
}
