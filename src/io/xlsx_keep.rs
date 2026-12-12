//! Carrying parts of an xlsx file that PotatoSheet does not edit through a
//! save unchanged: charts, shapes and text boxes in sheet drawings, the
//! VBA project, the theme, custom XML, ribbon customisations and document
//! properties.
//!
//! Reading collects each such part with every part it relates to, as a
//! closed [`PartSet`]. Writing gives the parts fresh, non-clashing names
//! (their old ones when free) and rewrites the relationships between them.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use crate::io::xml::{self, get, Event, Reader};
use crate::io::zip::{ZipReader, ZipWriter};
use crate::model::kept::{KeptObjects, KeptPart, KeptRel, KeptTarget, PartSet};

const PKG_REL_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const XML_DECL: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

// =================================================================== reading

/// `[Content_Types].xml`: the type of every part.
#[derive(Default)]
pub(crate) struct ContentTypes {
    defaults: HashMap<String, String>,
    overrides: HashMap<String, String>,
}

impl ContentTypes {
    pub(crate) fn read(zip: &ZipReader) -> Result<Self, String> {
        let mut out = ContentTypes::default();
        let Some(src) = zip.read_text("[Content_Types].xml")? else { return Ok(out) };
        for ev in Reader::new(&src) {
            let Event::Start { name, attrs } = ev else { continue };
            match (name.as_str(), get(&attrs, "ContentType")) {
                ("Default", Some(t)) => {
                    if let Some(ext) = get(&attrs, "Extension") {
                        out.defaults.insert(ext.to_ascii_lowercase(), t.to_string());
                    }
                }
                ("Override", Some(t)) => {
                    if let Some(part) = get(&attrs, "PartName") {
                        out.overrides.insert(part.trim_start_matches('/').to_ascii_lowercase(), t.to_string());
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }

    fn find(&self, path: &str) -> Option<&str> {
        let lower = path.to_ascii_lowercase();
        if let Some(t) = self.overrides.get(&lower) {
            return Some(t);
        }
        let ext = lower.rsplit_once('.').map_or("", |(_, e)| e);
        self.defaults.get(ext).map(String::as_str)
    }

    fn of(&self, path: &str) -> String {
        self.find(path).unwrap_or("application/octet-stream").to_string()
    }
}

/// One relationship as written in a `.rels` part.
pub(crate) struct RawRel {
    pub id: String,
    pub rel_type: String,
    /// The resolved part path, or the target as written when external.
    pub target: String,
    pub external: bool,
}

/// Resolve a relationship target against the folder of its source part.
pub(crate) fn resolve(base: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        return abs.to_string();
    }
    let mut parts: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    for seg in target.split('/') {
        match seg {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// The relationships part of `part` (`""` is the package root).
fn rels_path(part: &str) -> String {
    match part.rsplit_once('/') {
        Some((dir, file)) => format!("{}/_rels/{}.rels", dir, file),
        None if part.is_empty() => "_rels/.rels".to_string(),
        None => format!("_rels/{}.rels", part),
    }
}

fn dir_of(part: &str) -> &str {
    part.rsplit_once('/').map_or("", |(d, _)| d)
}

/// Every relationship of `part` (`""` for the package root).
pub(crate) fn raw_rels(zip: &ZipReader, part: &str) -> Result<Vec<RawRel>, String> {
    let Some(src) = zip.read_text(&rels_path(part))? else { return Ok(Vec::new()) };
    let mut out = Vec::new();
    for ev in Reader::new(&src) {
        if let Event::Start { name, attrs } = ev
            && name == "Relationship"
            && let (Some(id), Some(target)) = (get(&attrs, "Id"), get(&attrs, "Target"))
        {
            let external = get(&attrs, "TargetMode") == Some("External");
            out.push(RawRel {
                id: id.to_string(),
                rel_type: get(&attrs, "Type").unwrap_or("").to_string(),
                target: if external { target.to_string() } else { resolve(dir_of(part), target) },
                external,
            });
        }
    }
    Ok(out)
}

/// Parts PotatoSheet writes itself: a kept part never points at them.
fn is_own_part(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    p == "xl/workbook.xml"
        || p.starts_with("xl/worksheets/")
        || p == "xl/styles.xml"
        || p == "xl/sharedstrings.xml"
        || p == "xl/calcchain.xml"
}

/// Collect `path` and everything it relates to into `set`; the index of
/// `path` in it, or `None` if the archive does not hold it.
pub(crate) fn collect(
    zip: &ZipReader,
    types: &ContentTypes,
    path: &str,
    set: &mut PartSet,
    seen: &mut HashMap<String, usize>,
) -> Result<Option<usize>, String> {
    let key = path.to_ascii_lowercase();
    if let Some(&i) = seen.get(&key) {
        return Ok(Some(i));
    }
    if is_own_part(path) {
        return Ok(None);
    }
    let Some(data) = zip.read(path)? else { return Ok(None) };
    let index = set.parts.len();
    seen.insert(key, index);
    set.parts.push(KeptPart { path: path.to_string(), content_type: types.of(path), data: data.into(), rels: Vec::new() });
    let mut rels = Vec::new();
    for r in raw_rels(zip, path)? {
        let target = if r.external {
            KeptTarget::External(r.target)
        } else {
            match collect(zip, types, &r.target, set, seen)? {
                Some(i) => KeptTarget::Part(i),
                None => continue,
            }
        };
        rels.push(KeptRel { id: r.id, rel_type: r.rel_type, target });
    }
    set.parts[index].rels = rels;
    Ok(Some(index))
}

/// A part and what it relates to, as its own set (the part is first).
pub(crate) fn collect_set(zip: &ZipReader, types: &ContentTypes, path: &str) -> Result<Option<PartSet>, String> {
    let mut set = PartSet::default();
    Ok(collect(zip, types, path, &mut set, &mut HashMap::new())?.map(|_| set))
}

/// The root element's start tag and each of its child elements, as text.
pub(crate) fn split_top_level(src: &str) -> Option<(&str, Vec<&str>)> {
    let mut pos = 0;
    let mut depth = 0usize;
    let mut root: Option<&str> = None;
    let mut child_start = None;
    let mut children = Vec::new();
    while let Some(off) = src[pos..].find('<') {
        let at = pos + off;
        let rest = &src[at..];
        if rest.starts_with("<!--") {
            pos = at + rest.find("-->").map_or(rest.len(), |e| e + 3);
            continue;
        }
        if rest.starts_with("<![CDATA[") {
            pos = at + rest.find("]]>").map_or(rest.len(), |e| e + 3);
            continue;
        }
        if rest.starts_with("<?") || rest.starts_with("<!") {
            pos = at + rest.find('>').map_or(rest.len(), |e| e + 1);
            continue;
        }
        // The end of the tag, outside quoted attribute values.
        let mut quote = None;
        let mut end = None;
        for (i, b) in rest.bytes().enumerate().skip(1) {
            match (quote, b) {
                (None, b'"' | b'\'') => quote = Some(b),
                (Some(q), b) if b == q => quote = None,
                (None, b'>') => {
                    end = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let end = at + end? + 1;
        let tag = &src[at..end];
        pos = end;
        if tag.starts_with("</") {
            depth = depth.checked_sub(1)?;
            if depth == 1
                && let Some(s) = child_start.take()
            {
                children.push(&src[s..end]);
            }
            if depth == 0 {
                return Some((root?, children));
            }
            continue;
        }
        let closed = tag.ends_with("/>");
        match depth {
            0 => {
                root = Some(tag);
                if closed {
                    return Some((tag, children));
                }
            }
            1 if closed => children.push(tag),
            1 => child_start = Some(at),
            _ => {}
        }
        if !closed {
            depth += 1;
        }
    }
    None
}

/// Namespace declarations (`xmlns`, `xmlns:p`) and `mc:Ignorable` of a start tag.
fn namespaces(tag: &str) -> (Vec<(String, String)>, Option<String>) {
    let mut out = Vec::new();
    let mut ignorable = None;
    let inner = tag.trim_start_matches('<').trim_end_matches('>').trim_end_matches('/');
    let mut a = inner.find(char::is_whitespace).map_or("", |i| &inner[i..]).trim_start();
    while let Some(eq) = a.find('=') {
        let key = a[..eq].trim();
        let after = a[eq + 1..].trim_start();
        let Some(q) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else { break };
        let close = after[1..].find(q).map_or(after.len(), |i| i + 1);
        let value = xml::unescape(&after[1..close.min(after.len())]);
        if key == "xmlns" {
            out.push((String::new(), value));
        } else if let Some(prefix) = key.strip_prefix("xmlns:") {
            out.push((prefix.to_string(), value));
        } else if key.ends_with(":Ignorable") {
            ignorable = Some(value);
        }
        a = after.get(close + 1..).unwrap_or("").trim_start();
    }
    (out, ignorable)
}

/// Every attribute value in `xml`.
fn attribute_values(xml: &str) -> HashSet<&str> {
    let mut out = HashSet::new();
    let mut rest = xml;
    while let Some(i) = rest.find("=\"") {
        let after = &rest[i + 2..];
        let Some(end) = after.find('"') else { break };
        out.insert(&after[..end]);
        rest = &after[end + 1..];
    }
    out
}

/// Replace attribute values found in `map`, in one pass.
fn rename_attribute_values(xml: &str, map: &HashMap<&str, String>) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(i) = rest.find("=\"") {
        let after = &rest[i + 2..];
        let Some(end) = after.find('"') else { break };
        out.push_str(&rest[..i + 2]);
        let value = &after[..end];
        out.push_str(map.get(value).map_or(value, String::as_str));
        out.push('"');
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// The drawing objects of the drawing part at `path` (source `src`) that
/// are not pictures, with the parts they use.
pub(crate) fn read_objects(
    zip: &ZipReader,
    types: &ContentTypes,
    path: &str,
    src: &str,
    is_picture: &mut dyn FnMut(&str) -> bool,
) -> Result<Option<KeptObjects>, String> {
    let Some((root, children)) = split_top_level(src) else { return Ok(None) };
    let anchors: Vec<String> = children.into_iter().filter(|c| !is_picture(c)).map(str::to_string).collect();
    if anchors.is_empty() {
        return Ok(None);
    }
    let (namespaces, ignorable) = namespaces(root);
    let mut used: HashSet<&str> = HashSet::new();
    let mut max_shape_id = 0;
    for a in &anchors {
        used.extend(attribute_values(a));
        for ev in Reader::new(a) {
            if let Event::Start { name, attrs } = ev
                && name == "cNvPr"
                && let Some(id) = get(&attrs, "id").and_then(|v| v.parse::<u32>().ok())
            {
                max_shape_id = max_shape_id.max(id);
            }
        }
    }
    let mut parts = PartSet::default();
    let mut seen = HashMap::new();
    let mut rels = Vec::new();
    for r in raw_rels(zip, path)? {
        if !used.contains(r.id.as_str()) {
            continue;
        }
        let target = if r.external {
            KeptTarget::External(r.target)
        } else {
            match collect(zip, types, &r.target, &mut parts, &mut seen)? {
                Some(i) => KeptTarget::Part(i),
                None => continue,
            }
        };
        rels.push(KeptRel { id: r.id, rel_type: r.rel_type, target });
    }
    Ok(Some(KeptObjects { anchors, namespaces, ignorable, rels, parts, max_shape_id, previews: Vec::new() }))
}

/// What is wrong with an Office archive's structure: duplicate entries,
/// parts without a content type, relationships to missing parts, content
/// types for missing parts, and XML parts that do not close. Empty when
/// it is sound. Spreadsheet programs refuse or "repair" files with these.
pub fn package_problems(bytes: &[u8]) -> Vec<String> {
    let zip = match ZipReader::new(bytes) {
        Ok(z) => z,
        Err(e) => return vec![e],
    };
    let mut problems = Vec::new();
    let mut names = HashSet::new();
    for n in zip.names() {
        if !names.insert(n.to_ascii_lowercase()) {
            problems.push(format!("'{}' is in the archive twice", n));
        }
    }
    let types = match ContentTypes::read(&zip) {
        Ok(t) if names.contains("[content_types].xml") => t,
        _ => return vec!["The archive has no [Content_Types].xml".to_string()],
    };
    for part in types.overrides.keys() {
        if !names.contains(part) {
            problems.push(format!("A content type is given for '{}', which is missing", part));
        }
    }
    for n in zip.names() {
        let lower = n.to_ascii_lowercase();
        if lower == "[content_types].xml" || n.ends_with('/') {
            continue;
        }
        if types.find(n).is_none() {
            problems.push(format!("'{}' has no content type", n));
        }
        let is_xml = [".xml", ".rels", ".vml"].iter().any(|e| lower.ends_with(e));
        if is_xml {
            match zip.read_text(n) {
                Ok(Some(text)) if split_top_level(&text).is_some() => {}
                _ => problems.push(format!("'{}' is not complete XML", n)),
            }
        }
        if let Some(source) = lower.strip_suffix(".rels") {
            let source = match source.rsplit_once("_rels/") {
                Some((dir, file)) => format!("{}{}", dir, file),
                None => continue,
            };
            let source = source.trim_end_matches('/');
            if !source.is_empty() && !names.contains(source) {
                problems.push(format!("'{}' belongs to '{}', which is missing", n, source));
            }
            match raw_rels(&zip, source) {
                Ok(rels) => {
                    for r in rels.iter().filter(|r| !r.external) {
                        if !names.contains(&r.target.to_ascii_lowercase()) {
                            problems.push(format!("'{}' points at '{}', which is missing", n, r.target));
                        }
                    }
                }
                Err(e) => problems.push(e),
            }
        }
    }
    problems
}

// =================================================================== writing

/// Names and content types of the kept parts written into one file.
#[derive(Default)]
pub(crate) struct KeptWriter {
    used: HashSet<String>,
    /// (part path, content type) for `[Content_Types].xml`.
    pub types: Vec<(String, String)>,
}

/// Folders and files PotatoSheet fills with numbered parts of its own.
fn clashes_with_own(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    is_own_part(&p)
        || p.starts_with("xl/drawings/")
        || p.starts_with("xl/media/")
        || p.starts_with("xl/tables/")
        || p.starts_with("xl/comments")
        || p.starts_with("xl/metadata")
        || p.starts_with("xl/_rels/")
        || p.starts_with("_rels/")
        || p.starts_with("[content_types]")
}

/// `to` as a relationship target from a part in folder `from_dir`.
pub(crate) fn relative(from_dir: &str, to: &str) -> String {
    let from: Vec<&str> = from_dir.split('/').filter(|s| !s.is_empty()).collect();
    let to_parts: Vec<&str> = to.split('/').collect();
    let common = from.iter().zip(&to_parts).take_while(|(a, b)| a == b).count();
    let mut out: Vec<&str> = vec![".."; from.len() - common];
    out.extend(&to_parts[common..]);
    out.join("/")
}

/// One `<Relationship>` element.
pub(crate) fn rel_xml(out: &mut String, id: &str, rel_type: &str, target: &str, external: bool) {
    let mode = if external { " TargetMode=\"External\"" } else { "" };
    let _ = write!(out, "<Relationship Id=\"{}\" Type=\"{}\" Target=\"{}\"{}/>", xml::attr(id), xml::attr(rel_type), xml::attr(target), mode);
}

impl KeptWriter {
    /// The first free `{prefix}{n}{suffix}` (`xl/charts/chart`, `.xml`).
    pub(crate) fn numbered(&mut self, prefix: &str, suffix: &str) -> String {
        (1..)
            .map(|n| format!("{}{}{}", prefix, n, suffix))
            .find(|p| self.used.insert(p.to_ascii_lowercase()))
            .expect("a free name exists")
    }

    /// Pick a free name for a part first stored at `original`.
    fn name_for(&mut self, original: &str) -> String {
        if !clashes_with_own(original) && self.used.insert(original.to_ascii_lowercase()) {
            return original.to_string();
        }
        let (dir, file) = original.rsplit_once('/').unwrap_or(("xl", original));
        let (stem, ext) = file.rsplit_once('.').map_or((file, ""), |(s, e)| (s, e));
        let stem = stem.trim_end_matches(|c: char| c.is_ascii_digit());
        let stem = stem.strip_prefix("kept").unwrap_or(stem);
        let dot = if ext.is_empty() { "" } else { "." };
        (1..)
            .map(|n| format!("{}/kept{}{}{}{}", dir, stem, n, dot, ext))
            .find(|p| self.used.insert(p.to_ascii_lowercase()))
            .expect("a free name exists")
    }

    /// Write a set's parts and their relationships; the new path of each.
    pub(crate) fn write_set(&mut self, zip: &mut ZipWriter, set: &PartSet) -> Result<Vec<String>, String> {
        let paths: Vec<String> = set.parts.iter().map(|p| self.name_for(&p.path)).collect();
        for (part, path) in set.parts.iter().zip(&paths) {
            zip.add(path, &part.data)?;
            self.types.push((path.clone(), part.content_type.clone()));
            if part.rels.is_empty() {
                continue;
            }
            let mut rels = format!("{}<Relationships xmlns=\"{}\">", XML_DECL, PKG_REL_NS);
            for r in &part.rels {
                match &r.target {
                    KeptTarget::Part(i) => rel_xml(&mut rels, &r.id, &r.rel_type, &relative(dir_of(path), &paths[*i]), false),
                    KeptTarget::External(t) => rel_xml(&mut rels, &r.id, &r.rel_type, t, true),
                }
            }
            rels.push_str("</Relationships>");
            zip.add(&rels_path(path), rels.as_bytes())?;
        }
        Ok(paths)
    }

    /// `<Override>` entries for the parts written.
    pub(crate) fn content_types_xml(&self) -> String {
        let mut out = String::new();
        for (path, t) in &self.types {
            let _ = write!(out, "<Override PartName=\"/{}\" ContentType=\"{}\"/>", xml::attr(path), xml::attr(t));
        }
        out
    }

    /// Add the kept objects to a drawing part written for the sheet's
    /// pictures (`drawing`, `rels`; both complete documents) stored at
    /// `drawing_path`.
    pub(crate) fn merge_drawing(
        &mut self,
        zip: &mut ZipWriter,
        objects: &KeptObjects,
        drawing_path: &str,
        drawing: &mut String,
        rels: &mut String,
    ) -> Result<(), String> {
        let paths = self.write_set(zip, &objects.parts)?;
        // Fresh ids that cannot clash with the pictures' `rIdN`.
        let mut ids: HashMap<&str, String> = HashMap::new();
        let mut extra = String::new();
        for (k, r) in objects.rels.iter().enumerate() {
            let id = format!("rIdK{}", k + 1);
            match &r.target {
                KeptTarget::Part(i) => rel_xml(&mut extra, &id, &r.rel_type, &relative(dir_of(drawing_path), &paths[*i]), false),
                KeptTarget::External(t) => rel_xml(&mut extra, &id, &r.rel_type, t, true),
            }
            ids.insert(r.id.as_str(), id);
        }
        if let Some(at) = rels.rfind("</Relationships>") {
            rels.insert_str(at, &extra);
        }
        // Namespaces the anchors need that the root does not declare yet.
        if let Some(root_end) = drawing.find("<xdr:wsDr").and_then(|s| drawing[s..].find('>').map(|e| s + e)) {
            let (declared, _) = namespaces(&drawing[..=root_end]);
            let mut decl = String::new();
            for (prefix, uri) in &objects.namespaces {
                if declared.iter().any(|(p, _)| p == prefix) {
                    continue;
                }
                let key = if prefix.is_empty() { "xmlns".to_string() } else { format!("xmlns:{}", prefix) };
                let _ = write!(decl, " {}=\"{}\"", key, xml::attr(uri));
            }
            if let Some(ign) = &objects.ignorable
                && objects.namespaces.iter().any(|(p, _)| p == "mc")
            {
                let _ = write!(decl, " mc:Ignorable=\"{}\"", xml::attr(ign));
            }
            drawing.insert_str(root_end, &decl);
        }
        // The objects go under the pictures, as most were drawn first.
        let mut anchors = String::new();
        for a in &objects.anchors {
            anchors.push_str(&rename_attribute_values(a, &ids));
        }
        if let Some(at) = drawing.find("<xdr:wsDr").and_then(|s| drawing[s..].find('>').map(|e| s + e + 1)) {
            drawing.insert_str(at, &anchors);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_children_of_the_root() {
        let src = "<?xml version=\"1.0\"?>\n<!-- c --><r:root xmlns:r=\"u\" a='x>y'><a><b/><a>t</a></a><c x=\"1\"/>  <d>&lt;</d></r:root>";
        let (root, kids) = split_top_level(src).unwrap();
        assert_eq!(root, "<r:root xmlns:r=\"u\" a='x>y'>");
        assert_eq!(kids, vec!["<a><b/><a>t</a></a>", "<c x=\"1\"/>", "<d>&lt;</d>"]);
        assert_eq!(namespaces(root).0, vec![("r".to_string(), "u".to_string())]);
        assert_eq!(split_top_level("<e/>").unwrap(), ("<e/>", vec![]));
    }

    #[test]
    fn renames_ids_in_one_pass() {
        let map: HashMap<&str, String> = [("rIdK2", "rIdK1".to_string()), ("rIdK1", "rIdK2".to_string())].into();
        assert_eq!(rename_attribute_values("<c r:id=\"rIdK1\"/><c r:id=\"rIdK2\" n=\"rIdK10\"/>", &map), "<c r:id=\"rIdK2\"/><c r:id=\"rIdK1\" n=\"rIdK10\"/>");
    }

    #[test]
    fn names_and_targets() {
        assert_eq!(relative("xl/drawings", "xl/charts/chart1.xml"), "../charts/chart1.xml");
        assert_eq!(relative("xl", "xl/vbaProject.bin"), "vbaProject.bin");
        assert_eq!(relative("", "docProps/core.xml"), "docProps/core.xml");
        assert_eq!(rels_path("xl/charts/chart1.xml"), "xl/charts/_rels/chart1.xml.rels");
        assert_eq!(rels_path(""), "_rels/.rels");
        let mut w = KeptWriter::default();
        assert_eq!(w.name_for("xl/charts/chart1.xml"), "xl/charts/chart1.xml");
        assert_eq!(w.name_for("xl/charts/chart1.xml"), "xl/charts/keptchart1.xml");
        assert_eq!(w.name_for("xl/drawings/drawing3.xml"), "xl/drawings/keptdrawing1.xml");
        assert_eq!(w.name_for("xl/media/image1.png"), "xl/media/keptimage1.png");
    }
}
