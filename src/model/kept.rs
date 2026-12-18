//! Parts of a file that PotatoSheet does not edit but carries through a
//! save unchanged: charts, shapes, text boxes, macros (VBA), document
//! properties and custom XML. Their bytes are shared (`Arc`), so the copies
//! of the workbook made for undo cost next to nothing.

use std::sync::Arc;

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
    pub data: Arc<[u8]>,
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
#[derive(Debug, Clone, Default, PartialEq)]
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
    /// Pivot tables and their caches.
    pub pivots: KeptPivots,
    /// Other workbooks that formulas refer to (`[1]Prices!B2`), in order:
    /// the first is `[1]`.
    pub links: Vec<KeptLink>,
}

/// A link to another workbook: its part (kept as it is) and the values
/// Excel last read from it, which formulas here show.
#[derive(Debug, Clone, PartialEq)]
pub struct KeptLink {
    pub rel_type: String,
    pub parts: PartSet,
    /// Each sheet's cached cells, by (row, col).
    pub sheets: Vec<(String, LinkedCells)>,
}

/// Cached cells of a sheet in a linked workbook, by (row, col).
pub type LinkedCells = std::collections::BTreeMap<(u32, u32), crate::formula::value::Value>;

impl KeptPackage {
    /// The cached cells of `[n]Sheet` (a sheet in linked workbook `n`).
    pub fn linked_sheet(&self, name: &str) -> Option<&LinkedCells> {
        let (n, sheet) = name.strip_prefix('[')?.split_once(']')?;
        let link = self.links.get(n.parse::<usize>().ok()?.checked_sub(1)?)?;
        link.sheets.iter().find(|(s, _)| s.eq_ignore_ascii_case(sheet)).map(|(_, cells)| cells)
    }
}

impl KeptPackage {
    pub fn is_empty(&self) -> bool {
        *self == KeptPackage::default()
    }
}

/// Pivot tables, kept as they are. Their caches and tables relate to each
/// other, so they form one set: each table points at its cache part.
/// Excel refreshes them from the sheet when asked; the cells they show are
/// ordinary cells here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeptPivots {
    pub parts: PartSet,
    /// The workbook's `<pivotCache>` entries: cache id, relationship type,
    /// and the cache definition's part.
    pub caches: Vec<(u32, String, usize)>,
    /// Pivot tables: the sheet showing each, relationship type, and part.
    pub tables: Vec<(String, String, usize)>,
    /// Why pivot tables were let go since the file was opened, for the
    /// notes when it is saved.
    pub dropped: Vec<String>,
}

const CACHE_TYPE: &str = "pivotCacheDefinition";

impl KeptPivots {
    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    /// The sheet a cache reads its data from (`<worksheetSource sheet=…>`).
    fn source_sheet(&self, part: usize) -> Option<String> {
        let xml = std::str::from_utf8(&self.parts.parts.get(part)?.data).ok()?;
        let tag = &xml[xml.find("<worksheetSource")?..];
        let tag = &tag[..tag.find('>')?];
        let at = tag.find(" sheet=\"")? + 8;
        Some(xml_unescape(&tag[at..at + tag[at..].find('"')?]))
    }

    /// Follow a sheet rename: tables shown on it and caches reading it.
    pub fn rename_sheet(&mut self, old: &str, new: &str) {
        for (sheet, ..) in &mut self.tables {
            if sheet.eq_ignore_ascii_case(old) {
                *sheet = new.to_string();
            }
        }
        for i in 0..self.parts.parts.len() {
            if !self.parts.parts[i].content_type.contains(CACHE_TYPE) || !self.source_sheet(i).is_some_and(|s| s.eq_ignore_ascii_case(old)) {
                continue;
            }
            let part = &mut self.parts.parts[i];
            if let Ok(xml) = std::str::from_utf8(&part.data) {
                let from = format!(" sheet=\"{}\"", xml_escape(old));
                if let Some(at) = xml.find("<worksheetSource").and_then(|w| xml[w..].find(&from).map(|f| w + f)) {
                    let changed = format!("{} sheet=\"{}\"{}", &xml[..at], xml_escape(new), &xml[at + from.len()..]);
                    part.data = changed.into_bytes().into();
                }
            }
        }
    }

    /// Let go of the pivot tables shown on `sheet` or reading from it (it
    /// was deleted, or rows or columns moved: their saved layout would no
    /// longer match). `why` goes into the notes.
    pub fn drop_sheet(&mut self, sheet: &str, why: &str) {
        let cache_of = |pivots: &KeptPivots, table: usize| {
            pivots.parts.parts[table].rels.iter().find(|r| r.rel_type.ends_with(CACHE_TYPE)).and_then(|r| match r.target {
                KeptTarget::Part(i) => Some(i),
                KeptTarget::External(_) => None,
            })
        };
        let before = self.tables.len();
        let tables = std::mem::take(&mut self.tables);
        let keep: Vec<_> = tables
            .into_iter()
            .filter(|(on, _, part)| !on.eq_ignore_ascii_case(sheet) && !cache_of(self, *part).and_then(|c| self.source_sheet(c)).is_some_and(|s| s.eq_ignore_ascii_case(sheet)))
            .collect();
        self.tables = keep;
        if self.tables.len() == before {
            return;
        }
        self.dropped.push(format!("Pivot tables using '{}' were not kept: {}", sheet, why));
        // Keep only the parts the remaining tables and their caches reach.
        let used: Vec<usize> = self.tables.iter().filter_map(|t| cache_of(self, t.2)).collect();
        self.caches.retain(|c| used.contains(&c.2));
        let roots: Vec<usize> = self.caches.iter().map(|c| c.2).chain(self.tables.iter().map(|t| t.2)).collect();
        let (parts, map) = self.parts.subset(&roots);
        self.parts = parts;
        for c in &mut self.caches {
            c.2 = map[c.2].expect("root kept");
        }
        for t in &mut self.tables {
            t.2 = map[t.2].expect("root kept");
        }
    }
}

impl PartSet {
    /// The parts reachable from `roots`, and where each old index went.
    pub fn subset(&self, roots: &[usize]) -> (PartSet, Vec<Option<usize>>) {
        let mut map = vec![None; self.parts.len()];
        let mut order = Vec::new();
        let mut stack: Vec<usize> = roots.to_vec();
        while let Some(i) = stack.pop() {
            if map[i].is_some() {
                continue;
            }
            map[i] = Some(order.len());
            order.push(i);
            for r in &self.parts[i].rels {
                if let KeptTarget::Part(j) = r.target {
                    stack.push(j);
                }
            }
        }
        let parts = order
            .iter()
            .map(|&i| {
                let mut p = self.parts[i].clone();
                for r in &mut p.rels {
                    if let KeptTarget::Part(j) = &mut r.target {
                        *j = map[*j].expect("reached");
                    }
                }
                p
            })
            .collect();
        (PartSet { parts }, map)
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

fn xml_unescape(s: &str) -> String {
    s.replace("&quot;", "\"").replace("&apos;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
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
