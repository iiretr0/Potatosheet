//! Parts of a file that PotatoSheet does not edit but carries through a
//! save unchanged: charts, shapes, text boxes, macros (VBA), document
//! properties and custom XML. Their bytes are shared (`Rc`), so the copies
//! of the workbook made for undo cost next to nothing.

use std::rc::Rc;

/// Where a relationship points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeptTarget {
    /// Another part of the same [`PartSet`], by index.
    Part(usize),
    /// A link outside the file (a web address or another file), as written.
    External(String),
}

/// One relationship from a kept part (or from a drawing) to another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptRel {
    pub id: String,
    pub rel_type: String,
    pub target: KeptTarget,
}

/// One part of the archive, exactly as it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptPart {
    /// Its path in the original file, such as `xl/charts/chart1.xml`. Used
    /// again when free, so files look the same after a save.
    pub path: String,
    pub content_type: String,
    pub data: Rc<[u8]>,
    pub rels: Vec<KeptRel>,
}

/// A closed group of parts: every internal relationship of every part in
/// it points at another part in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartSet {
    pub parts: Vec<KeptPart>,
}

impl PartSet {
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }
}

/// How another program's chart looks, for drawing it on the grid (the
/// chart itself is kept unchanged). Corners are (col, col offset, row, row
/// offset) in pixels at 100%.
#[derive(Debug, Clone, PartialEq)]
pub struct ChartPreview {
    pub spec: crate::model::chart::ChartSpec,
    pub from: (u32, f32, u32, f32),
    pub to: Option<(u32, f32, u32, f32)>,
    pub size: Option<(f32, f32)>,
}

/// Drawing objects of one sheet that are not pictures: charts, shapes,
/// text boxes, connectors, groups and anything newer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeptObjects {
    /// Each top-level element of the drawing part (usually an anchor), as XML.
    pub anchors: Vec<String>,
    /// Namespace declarations of the drawing's root element (`prefix`,
    /// uri; an empty prefix is the default namespace), and its
    /// `mc:Ignorable` value.
    pub namespaces: Vec<(String, String)>,
    pub ignorable: Option<String>,
    /// Relationships of the drawing that the anchors use.
    pub rels: Vec<KeptRel>,
    /// The parts those relationships lead to (charts and what they use).
    pub parts: PartSet,
    /// The largest shape id in the anchors, so pictures get other ids.
    pub max_shape_id: u32,
    /// The charts among them that PotatoSheet can draw.
    pub previews: Vec<ChartPreview>,
}

impl KeptObjects {
    /// Rename sheet `old` to `new` in the cell ranges charts plot.
    pub fn rename_sheet(&mut self, old: &str, new: &str) {
        for p in &mut self.previews {
            p.spec.rename_sheet(old, new);
        }
        for part in &mut self.parts.parts {
            if !part.content_type.contains("drawingml.chart") {
                continue;
            }
            let text = String::from_utf8_lossy(&part.data);
            if let Some(changed) = rename_in_chart(&text, old, new) {
                part.data = changed.into_bytes().into();
            }
        }
    }
}

/// Things kept for the whole workbook.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeptPackage {
    /// The VBA project (`vbaProject.bin` and what it relates to), with the
    /// workbook's relationship type for it. Written only to `.xlsm` files.
    pub vba: Option<(String, PartSet)>,
    /// The workbook's code name (`ThisWorkbook`), which macros refer to.
    pub code_name: Option<String>,
    /// Other parts the workbook relates to that PotatoSheet does not
    /// write itself, such as custom XML: (relationship type, parts).
    pub workbook_parts: Vec<(String, PartSet)>,
    /// Document properties (title, author, custom properties) related from
    /// the package root: (relationship type, parts).
    pub package_parts: Vec<(String, PartSet)>,
}

impl KeptPackage {
    pub fn is_empty(&self) -> bool {
        *self == KeptPackage::default()
    }
}

/// `name` as it appears before `!` in a formula.
fn quoted_sheet(name: &str) -> String {
    let plain = !name.is_empty()
        && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
        && !name.starts_with(|c: char| c.is_ascii_digit());
    if plain { name.to_string() } else { format!("'{}'", name.replace('\'', "''")) }
}

/// XML-escape text for element content.
fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Rename a sheet inside one formula: `Old!A1` and `'Old'!A1` (case
/// ignored) become references to `new`.
pub fn rename_in_formula(f: &str, old: &str, new: &str) -> String {
    let new_ref = format!("{}!", quoted_sheet(new));
    let quoted = format!("'{}'!", old.replace('\'', "''")).to_lowercase();
    let plain = format!("{}!", old).to_lowercase();
    let lower = f.to_lowercase();
    // Lowercasing can change byte lengths outside ASCII; then only exact
    // matches are safe.
    let (hay, quoted, plain) = if lower.len() == f.len() { (lower, quoted, plain) } else {
        (f.to_string(), format!("'{}'!", old.replace('\'', "''")), format!("{}!", old))
    };
    let mut out = String::with_capacity(f.len());
    let mut i = 0;
    let mut in_quote = false;
    while i < f.len() {
        let rest = &hay[i..];
        let at_start = !in_quote && (i == 0 || f[..i].ends_with(|c: char| "(,;=+-*/&^<> :".contains(c)));
        if at_start && rest.starts_with(&quoted) {
            out.push_str(&new_ref);
            i += quoted.len();
            continue;
        }
        if at_start && rest.starts_with(&plain) {
            out.push_str(&new_ref);
            i += plain.len();
            continue;
        }
        let c = f[i..].chars().next().expect("inside the string");
        if c == '"' {
            in_quote = !in_quote;
        }
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// Rename sheet references in the formulas (`<c:f>`) of a chart part.
/// `None` when nothing changed.
fn rename_in_chart(xml: &str, old: &str, new: &str) -> Option<String> {
    let old_esc = escape(old);
    let new_esc = escape(new);
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    let mut changed = false;
    while let Some(open) = rest.find("f>") {
        let tag_end = open + 2;
        let Some(lt) = rest[..tag_end].rfind('<') else {
            out.push_str(&rest[..tag_end]);
            rest = &rest[tag_end..];
            continue;
        };
        let name = &rest[lt + 1..tag_end - 1];
        let is_f = name == "f"
            || name.strip_suffix(":f").is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '_'));
        if !is_f {
            out.push_str(&rest[..tag_end]);
            rest = &rest[tag_end..];
            continue;
        }
        let Some(close) = rest[tag_end..].find('<') else { break };
        let formula = &rest[tag_end..tag_end + close];
        let renamed = rename_in_formula(formula, &old_esc, &new_esc);
        changed |= renamed != formula;
        out.push_str(&rest[..tag_end]);
        out.push_str(&renamed);
        rest = &rest[tag_end + close..];
    }
    out.push_str(rest);
    changed.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_sheets_in_chart_formulas() {
        assert_eq!(rename_in_formula("Sheet1!$A$1:$A$5", "Sheet1", "Sales"), "Sales!$A$1:$A$5");
        assert_eq!(rename_in_formula("'My Data'!$B$2", "my data", "Q1"), "Q1!$B$2");
        assert_eq!(rename_in_formula("(Sheet1!$A$1,Sheet1!$C$1)", "sheet1", "Q 1"), "('Q 1'!$A$1,'Q 1'!$C$1)");
        assert_eq!(rename_in_formula("XSheet1!$A$1", "Sheet1", "Sales"), "XSheet1!$A$1");
        assert_eq!(rename_in_formula("\"Sheet1!x\"", "Sheet1", "Sales"), "\"Sheet1!x\"");
        let chart = "<c:tx><c:strRef><c:f>Sheet1!$B$1</c:f></c:strRef></c:tx><c:val><c:numRef><c:f>Sheet1!$B$2:$B$5</c:f><c:numCache/></c:numRef></c:val>";
        assert_eq!(
            rename_in_chart(chart, "Sheet1", "R&D").unwrap(),
            "<c:tx><c:strRef><c:f>'R&amp;D'!$B$1</c:f></c:strRef></c:tx><c:val><c:numRef><c:f>'R&amp;D'!$B$2:$B$5</c:f><c:numCache/></c:numRef></c:val>"
        );
        assert_eq!(rename_in_chart(chart, "Other", "X"), None);
        assert_eq!(rename_in_chart("<c:formatCode>0</c:formatCode>", "Sheet1", "X"), None);
    }
}
