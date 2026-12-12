//! Compatibility suite: every workbook in `tests/fixtures` (and, when it
//! exists, in `tests/corpus`, a folder for your own real-world files that is
//! not checked in) must open, save, and open again with the same cells, in
//! a file whose structure is sound, with no part of the original that
//! PotatoSheet does not edit (charts, macros, properties…) lost on the way.
//!
//! Drop any `.xlsx` or `.xlsm` into `tests/corpus/` and run
//! `cargo test --test compat` to check it.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use potatosheet::formula::ast::Bounds;
use potatosheet::formula::value::Value;
use potatosheet::io::zip::ZipReader;
use potatosheet::io::{load, package_problems, save, ExportMode};
use potatosheet::model::{ParseRules, Workbook};

fn manifest() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("potatosheet-compat-{}-{}", std::process::id(), name));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn workbooks_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("xlsx") || e.eq_ignore_ascii_case("xlsm")))
        .collect();
    out.sort();
    out
}

/// Every cell's value, by sheet.
fn snapshot(wb: &Workbook) -> BTreeMap<String, BTreeMap<(u32, u32), Value>> {
    let mut out = BTreeMap::new();
    for name in wb.sheet_names() {
        let mut cells = BTreeMap::new();
        if let Some((c, r)) = wb.used_extent(&name) {
            for (col, row) in wb.filled_cells(&name, Bounds { c0: 0, r0: 0, c1: c, r1: r }) {
                cells.insert((col, row), wb.value(&name, col, row));
            }
        }
        out.insert(name, cells);
    }
    out
}

fn part<'a>(zip: &ZipReader<'a>, name: &str) -> Option<Vec<u8>> {
    zip.read(name).unwrap()
}

/// Parts of `original` that PotatoSheet does not write itself, by content:
/// each must be somewhere in the saved file, byte for byte.
fn foreign_parts(zip: &ZipReader) -> Vec<(String, Vec<u8>)> {
    let ours = |n: &str| {
        let n = n.to_ascii_lowercase();
        n.ends_with(".rels")
            || n == "[content_types].xml"
            || n == "xl/workbook.xml"
            || n.starts_with("xl/worksheets/")
            || n == "xl/styles.xml"
            || n == "xl/sharedstrings.xml"
            || n == "xl/calcchain.xml"
            || n == "xl/metadata.xml"
            || n.starts_with("xl/tables/")
            || n.starts_with("xl/comments")
            || n.starts_with("xl/media/")
            || n.ends_with(".vml")
            || n == "docprops/app.xml"
            || n.ends_with('/')
    };
    zip.names().filter(|n| !ours(n)).map(|n| (n.to_string(), zip.read(n).unwrap().unwrap())).collect()
}

fn round_trip(path: &Path, out_dir: &Path) {
    let first = load(path, &ParseRules::default()).unwrap_or_else(|e| panic!("{}: does not open: {}", path.display(), e));
    let wb = first.workbook;
    let macros = wb.macros_kept();
    let ext = if macros { "xlsm" } else { "xlsx" };
    let file = path.file_stem().unwrap().to_string_lossy().into_owned();
    let saved_path = out_dir.join(format!("{}.{}", file, ext));
    let active = wb.sheet_names()[0].clone();
    save(&wb, &active, &saved_path, ExportMode::Raw).unwrap_or_else(|e| panic!("{}: does not save: {}", path.display(), e));
    let bytes = fs::read(&saved_path).unwrap();
    let problems = package_problems(&bytes);
    assert!(problems.is_empty(), "{}: saved file is unsound: {:#?}", path.display(), problems);

    // Nothing PotatoSheet does not edit went missing.
    let original_bytes = fs::read(path).unwrap();
    let original = ZipReader::new(&original_bytes).unwrap();
    let saved = ZipReader::new(&bytes).unwrap();
    let saved_parts: Vec<Vec<u8>> = saved.names().map(|n| saved.read(n).unwrap().unwrap()).collect();
    for (name, data) in foreign_parts(&original) {
        let lower = name.to_ascii_lowercase();
        let dropped_on_purpose = lower.starts_with("xl/pivot")
            || lower.starts_with("xl/externallinks/")
            || lower.starts_with("xl/slicer")
            || lower.starts_with("xl/timeline")
            || lower.starts_with("xl/chartsheets/")
            || lower.starts_with("xl/ctrlprops/")
            || lower.starts_with("xl/activex/")
            || lower.starts_with("xl/threadedcomments/")
            || lower.starts_with("xl/persons/")
            || lower.starts_with("docprops/thumbnail")
            // Drawings are rewritten (their pictures are PotatoSheet's own);
            // what they hold is checked in `kept_parts_survive`.
            || (lower.starts_with("xl/drawings/") && data.windows(4).any(|w| w == b"wsDr"));
        if dropped_on_purpose {
            continue;
        }
        assert!(saved_parts.contains(&data), "{}: '{}' was lost on save", path.display(), name);
    }

    // The cells come back the same.
    let again = load(&saved_path, &ParseRules::default()).unwrap_or_else(|e| panic!("{}: saved file does not open: {}", path.display(), e));
    assert_eq!(snapshot(&wb), snapshot(&again.workbook), "{}: cells changed on the way through", path.display());
    assert_eq!(again.workbook.macros_kept(), macros, "{}: macros", path.display());

    // A second save writes the same parts: nothing piles up.
    let second_path = out_dir.join(format!("{}-again.{}", file, ext));
    save(&again.workbook, &active, &second_path, ExportMode::Raw).unwrap();
    let second_bytes = fs::read(&second_path).unwrap();
    let second = ZipReader::new(&second_bytes).unwrap();
    let mut a: Vec<&str> = saved.names().collect();
    let mut b: Vec<&str> = second.names().collect();
    a.sort_unstable();
    b.sort_unstable();
    assert_eq!(a, b, "{}: a second save changed the file's parts", path.display());
}

#[test]
fn every_fixture_and_corpus_file_round_trips() {
    let dir = scratch("all");
    let mut files = workbooks_in(&manifest().join("tests/fixtures"));
    let corpus = workbooks_in(&manifest().join("tests/corpus"));
    files.extend(corpus);
    assert!(files.len() >= 2, "fixtures missing");
    for f in &files {
        round_trip(f, &dir);
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn kept_parts_survive() {
    let src = manifest().join("tests/fixtures/kept_parts.xlsm");
    let original_bytes = fs::read(&src).unwrap();
    let original = ZipReader::new(&original_bytes).unwrap();
    let loaded = load(&src, &ParseRules::default()).unwrap();
    let wb = loaded.workbook;
    assert!(!loaded.notes.iter().any(|n| n.contains("Charts")), "{:?}", loaded.notes);
    assert!(wb.has_macros() && wb.macros_kept());
    let data = wb.get_sheet("Data").unwrap().layout();
    assert_eq!(data.pictures.len(), 1, "the logo is a picture PotatoSheet shows");
    assert_eq!(data.pictures[0].description, "Company logo");
    let objects = data.objects.as_ref().expect("chart and shapes kept");
    assert_eq!(objects.anchors.len(), 3, "chart, text box and arrow");
    assert_eq!(data.code_name.as_deref(), Some("Sheet1"));

    let dir = scratch("kept");
    let path = dir.join("out.xlsm");
    save(&wb, "Data", &path, ExportMode::Raw).unwrap();
    let bytes = fs::read(&path).unwrap();
    assert_eq!(package_problems(&bytes), Vec::<String>::new());
    let saved = ZipReader::new(&bytes).unwrap();
    for name in [
        "xl/charts/chart1.xml",
        "xl/charts/style1.xml",
        "xl/charts/colors1.xml",
        "xl/vbaProject.bin",
        "xl/theme/theme1.xml",
        "customXml/item1.xml",
        "customXml/itemProps1.xml",
        "docProps/core.xml",
        "docProps/custom.xml",
    ] {
        assert_eq!(part(&saved, name), part(&original, name), "{} changed", name);
    }
    // The chart's shapes were stored as drawing2.xml, which PotatoSheet
    // uses for its own drawings: moved aside, linked from the chart.
    let user_shapes = part(&original, "xl/drawings/drawing2.xml").unwrap();
    let moved = saved.names().find(|n| saved.read(n).unwrap().unwrap() == user_shapes).expect("chart shapes kept").to_string();
    assert!(moved.starts_with("xl/drawings/kept"), "{}", moved);
    let chart_rels = String::from_utf8(part(&saved, "xl/charts/_rels/chart1.xml.rels").unwrap()).unwrap();
    assert!(chart_rels.contains(&format!("../drawings/{}", moved.rsplit('/').next().unwrap())), "{}", chart_rels);

    let workbook = String::from_utf8(part(&saved, "xl/workbook.xml").unwrap()).unwrap();
    assert!(workbook.contains("<workbookPr codeName=\"ThisWorkbook\"/>"), "{}", workbook);
    let sheet1 = String::from_utf8(part(&saved, "xl/worksheets/sheet1.xml").unwrap()).unwrap();
    assert!(sheet1.contains("<sheetPr codeName=\"Sheet1\"/>"));
    let sheet2 = String::from_utf8(part(&saved, "xl/worksheets/sheet2.xml").unwrap()).unwrap();
    assert!(sheet2.contains("<sheetPr codeName=\"Sheet2\"><tabColor"), "{}", sheet2);
    let types = String::from_utf8(part(&saved, "[Content_Types].xml").unwrap()).unwrap();
    assert!(types.contains("macroEnabled.main+xml"));
    assert!(types.contains("PartName=\"/xl/vbaProject.bin\" ContentType=\"application/vnd.ms-office.vbaProject\""));

    let drawing = String::from_utf8(part(&saved, "xl/drawings/drawing1.xml").unwrap()).unwrap();
    for needle in ["graphicFrame", "Figures are in thousands", "rightArrow", "<xdr:pic>", "xmlns:mc=", "xmlns:a14="] {
        assert!(drawing.contains(needle), "drawing lacks {}: {}", needle, drawing);
    }
    let drels = String::from_utf8(part(&saved, "xl/drawings/_rels/drawing1.xml.rels").unwrap()).unwrap();
    assert!(drels.contains("Target=\"https://example.com/methodology\" TargetMode=\"External\""), "{}", drels);
    assert!(drels.contains("Target=\"../charts/chart1.xml\""), "{}", drels);
    // The picture's shape id does not clash with the kept shapes (up to 8).
    assert!(drawing.contains("<xdr:cNvPr id=\"10\" name=\"Logo\""), "{}", drawing);

    // Opening the saved file finds the same picture and objects again.
    let again = load(&path, &ParseRules::default()).unwrap().workbook;
    let layout = again.get_sheet("Data").unwrap().layout();
    assert_eq!(layout.pictures.len(), 1);
    assert_eq!(layout.objects.as_ref().unwrap().anchors.len(), 3);
    assert!(again.macros_kept());

    // As .xlsx the macros cannot come along, and the save says so.
    let plain = dir.join("out.xlsx");
    let result = save(&wb, "Data", &plain, ExportMode::Raw).unwrap();
    assert!(result.notes.iter().any(|n| n.contains("Macros")), "{:?}", result.notes);
    let plain_bytes = fs::read(&plain).unwrap();
    assert_eq!(package_problems(&plain_bytes), Vec::<String>::new());
    let plain_zip = ZipReader::new(&plain_bytes).unwrap();
    assert!(part(&plain_zip, "xl/vbaProject.bin").is_none());
    assert!(part(&plain_zip, "xl/charts/chart1.xml").is_some());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn charts_follow_renamed_sheets_and_copies_drop_code_names() {
    let src = manifest().join("tests/fixtures/kept_parts.xlsm");
    let mut wb = load(&src, &ParseRules::default()).unwrap().workbook;
    wb.rename_sheet("Data", "Sales 2026").unwrap();
    let copy = wb.duplicate_sheet("Sales 2026", None).unwrap();
    assert_eq!(wb.get_sheet(&copy).unwrap().layout().code_name, None);
    assert!(wb.get_sheet(&copy).unwrap().layout().objects.is_some(), "the copy has the chart too");

    let dir = scratch("rename");
    let path = dir.join("renamed.xlsm");
    save(&wb, "Sales 2026", &path, ExportMode::Raw).unwrap();
    let bytes = fs::read(&path).unwrap();
    assert_eq!(package_problems(&bytes), Vec::<String>::new());
    let zip = ZipReader::new(&bytes).unwrap();
    let chart = String::from_utf8(part(&zip, "xl/charts/chart1.xml").unwrap()).unwrap();
    assert!(chart.contains("<c:f>'Sales 2026'!$B$2:$B$4</c:f>"), "{}", chart);
    assert!(!chart.contains("Data!"), "{}", chart);
    // Two sheets with charts: two chart parts, no clash.
    assert!(part(&zip, "xl/charts/keptchart1.xml").is_some());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn problems_are_found() {
    let src = manifest().join("tests/fixtures/kept_parts.xlsm");
    assert_eq!(package_problems(&fs::read(&src).unwrap()), Vec::<String>::new());
    assert!(!package_problems(b"not a zip").is_empty());
}

#[test]
fn charts_made_here_open_again_as_charts() {
    use potatosheet::model::chart::{guess_chart, ChartKind};
    use potatosheet::model::{CellInput, Picture};
    let mut wb = Workbook::new();
    for (r, row) in [["Month", "Sales", "Costs"], ["Jan", "10", "4"], ["Feb", "14", "6"], ["Mar", "9", "5"]].iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            wb.set_cell("Sheet1", c as u32, r as u32, CellInput::parse(v)).unwrap();
        }
    }
    let b = Bounds { c0: 0, r0: 0, c1: 2, r1: 3 };
    let mut layout = wb.layout("Sheet1").cloned().unwrap_or_default();
    for (k, kind) in ChartKind::ALL.into_iter().enumerate() {
        let mut spec = guess_chart(&wb, "Sheet1", b, kind).unwrap();
        spec.title = Some(format!("{} chart", kind.label()));
        let mut pic = Picture::chart(&format!("Chart {}", k + 1), spec, (4, (k * 16) as u32));
        pic.size = (400.0, 240.0);
        layout.pictures.push(pic);
    }
    wb.set_layout("Sheet1", layout.clone()).unwrap();

    let dir = scratch("charts");
    let path = dir.join("charts.xlsx");
    save(&wb, "Sheet1", &path, ExportMode::Raw).unwrap();
    let bytes = fs::read(&path).unwrap();
    assert_eq!(package_problems(&bytes), Vec::<String>::new());
    let zip = ZipReader::new(&bytes).unwrap();
    let chart = String::from_utf8(part(&zip, "xl/charts/chart1.xml").unwrap()).unwrap();
    assert!(chart.contains("<c:barChart><c:barDir val=\"col\"/>"), "{}", chart);
    assert!(chart.contains("<c:f>Sheet1!$B$2:$B$4</c:f>"));
    assert!(part(&zip, "xl/charts/chart6.xml").is_some());

    let back = load(&path, &ParseRules::default()).unwrap().workbook;
    let pics = &back.get_sheet("Sheet1").unwrap().layout().pictures;
    assert_eq!(pics.len(), 6);
    for (a, b) in pics.iter().zip(&layout.pictures) {
        assert_eq!(a.chart, b.chart, "{}", b.name);
        assert_eq!((a.name.as_str(), a.anchor, a.size), (b.name.as_str(), b.anchor, b.size));
    }
    assert!(back.get_sheet("Sheet1").unwrap().layout().objects.is_none(), "nothing left over as a kept object");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn charts_from_other_programs_get_a_preview() {
    let src = manifest().join("tests/fixtures/kept_parts.xlsm");
    let wb = load(&src, &ParseRules::default()).unwrap().workbook;
    let objects = wb.get_sheet("Data").unwrap().layout().objects.clone().unwrap();
    assert_eq!(objects.previews.len(), 1);
    let p = &objects.previews[0];
    assert_eq!(p.spec.series[0].values, "Data!$B$2:$B$4");
    assert_eq!(p.spec.title.as_deref(), Some("Sales by quarter"));
    assert_eq!(p.from, (3, 0.0, 1, 0.0));
    assert_eq!(p.to, Some((10, 0.0, 16, 0.0)));
    let data = p.spec.data(&wb);
    assert_eq!(data[0].values, vec![Some(120.0), Some(150.0), Some(90.0)]);
    assert_eq!(data[0].labels, vec!["Q1", "Q2", "Q3"]);
}

#[test]
fn pivot_tables_are_kept_and_follow_their_sheets() {
    let dir = scratch("pivots");
    let src = manifest().join("tests/fixtures/pivot.xlsx");
    let original = fs::read(&src).unwrap();
    let original = ZipReader::new(&original).unwrap();
    let saved_bytes = |wb: &Workbook, name: &str| {
        let out = dir.join(name);
        let saved = save(wb, "Data", &out, ExportMode::Raw).unwrap();
        (fs::read(&out).unwrap(), saved.notes)
    };

    // Unchanged: every pivot part comes back byte for byte, linked from the
    // workbook (by cache id) and from the sheet showing it.
    let wb = load(&src, &ParseRules::default()).unwrap().workbook;
    let (bytes, notes) = saved_bytes(&wb, "same.xlsx");
    assert!(notes.is_empty(), "{:?}", notes);
    assert!(package_problems(&bytes).is_empty(), "{:?}", package_problems(&bytes));
    let zip = ZipReader::new(&bytes).unwrap();
    for name in ["xl/pivotTables/pivotTable1.xml", "xl/pivotCache/pivotCacheDefinition1.xml", "xl/pivotCache/pivotCacheRecords1.xml"] {
        assert_eq!(part(&zip, name), part(&original, name), "{}", name);
    }
    let book = String::from_utf8(part(&zip, "xl/workbook.xml").unwrap()).unwrap();
    assert!(book.contains(r#"<pivotCaches><pivotCache cacheId="7" r:id="rIdP1"/></pivotCaches>"#), "{}", book);
    let sheet_rels = String::from_utf8(part(&zip, "xl/worksheets/_rels/sheet2.xml.rels").unwrap()).unwrap();
    assert!(sheet_rels.contains("../pivotTables/pivotTable1.xml"), "{}", sheet_rels);

    // A renamed source sheet is renamed in the cache too.
    let mut renamed = wb.clone();
    renamed.rename_sheet("Data", "Sales & Costs").unwrap();
    let out = dir.join("renamed.xlsx");
    save(&renamed, "Summary", &out, ExportMode::Raw).unwrap();
    let bytes = fs::read(&out).unwrap();
    let zip = ZipReader::new(&bytes).unwrap();
    let cache = String::from_utf8(part(&zip, "xl/pivotCache/pivotCacheDefinition1.xml").unwrap()).unwrap();
    assert!(cache.contains(r#"<worksheetSource ref="A1:B5" sheet="Sales &amp; Costs"/>"#), "{}", cache);

    // Rows inserted where the table is: its saved layout would no longer
    // match, so it is let go, with a note.
    let mut moved = wb.clone();
    moved.insert_rows("Summary", 0, 1).unwrap();
    let (bytes, notes) = saved_bytes(&moved, "moved.xlsx");
    assert_eq!(notes, vec!["Pivot tables using 'Summary' were not kept: rows were inserted or deleted there".to_string()]);
    assert!(package_problems(&bytes).is_empty());
    let zip = ZipReader::new(&bytes).unwrap();
    let names: Vec<&str> = zip.names().collect();
    assert!(names.iter().all(|n| !n.contains("pivot")), "{:?}", names);
    assert!(!String::from_utf8(part(&zip, "xl/workbook.xml").unwrap()).unwrap().contains("pivotCaches"));

    // Other formats say so.
    let saved = save(&wb, "Data", &dir.join("pivot.ods"), ExportMode::Raw).unwrap();
    assert!(saved.notes.iter().any(|n| n.starts_with("Pivot tables are kept in .xlsx files only")), "{:?}", saved.notes);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn linked_workbooks_are_calculated_from_their_cache_and_kept() {
    let dir = scratch("links");
    let src = manifest().join("tests/fixtures/links.xlsx");
    let original = fs::read(&src).unwrap();
    let original = ZipReader::new(&original).unwrap();
    let mut wb = load(&src, &ParseRules::default()).unwrap().workbook;
    let v = |wb: &Workbook, c, r| wb.value("Orders", c, r);
    assert_eq!(v(&wb, 2, 0), Value::Number(15.0));
    assert_eq!(v(&wb, 2, 2), Value::Number(29.0 * 0.9));
    assert_eq!(v(&wb, 0, 3), Value::Text("Fruit".into()));
    assert_eq!(v(&wb, 1, 3), Value::Number(12.0));
    wb.set_cell("Orders", 1, 0, potatosheet::model::CellInput::Number(10.0)).unwrap();
    assert_eq!(v(&wb, 2, 0), Value::Number(50.0));

    let out = dir.join("links.xlsx");
    let saved = save(&wb, "Orders", &out, ExportMode::Raw).unwrap();
    assert!(saved.notes.is_empty(), "{:?}", saved.notes);
    let bytes = fs::read(&out).unwrap();
    assert!(package_problems(&bytes).is_empty(), "{:?}", package_problems(&bytes));
    let zip = ZipReader::new(&bytes).unwrap();
    assert_eq!(part(&zip, "xl/externalLinks/externalLink1.xml"), part(&original, "xl/externalLinks/externalLink1.xml"));
    let rels = String::from_utf8(part(&zip, "xl/externalLinks/_rels/externalLink1.xml.rels").unwrap()).unwrap();
    assert!(rels.contains(r#"Target="Prices.xlsx" TargetMode="External""#), "{}", rels);
    let book = String::from_utf8(part(&zip, "xl/workbook.xml").unwrap()).unwrap();
    assert!(book.contains(r#"</sheets><externalReferences><externalReference r:id="rIdE1"/></externalReferences><definedNames>"#), "{}", book);
    let sheet = String::from_utf8(part(&zip, "xl/worksheets/sheet1.xml").unwrap()).unwrap();
    assert!(sheet.contains("<f>SUM([1]Prices!B2:B3)</f>"), "{}", sheet);
    // A formula PotatoSheet cannot read (a 3D reference) stays a formula.
    assert!(sheet.contains("<f>SUM(Orders:Orders!B1:B2)</f>"), "{}", sheet);
    let back = load(&out, &ParseRules::default()).unwrap().workbook;
    assert_eq!(v(&back, 2, 0), Value::Number(50.0));
    let _ = fs::remove_dir_all(&dir);
}
