//! Commands that run without a window, for scripts, CI and git:
//!
//! ```text
//! potatosheet calc book.xlsx --set B2=120 --get B5        # what-if from a script
//! potatosheet convert book.xlsx book.csv --values         # change format
//! potatosheet diff old.xlsx new.xlsx                      # what changed, cell by cell
//! potatosheet cat book.xlsx                               # text view (for git diff)
//! potatosheet check book.xlsx                             # will it open and save cleanly?
//! ```
//!
//! Each command writes to `out` and returns the process exit code.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::audit::diff::diff;
use crate::formula::ast::Bounds;
use crate::io::{load, package_problems, save, ExportMode, FileFormat};
use crate::model::address::cell_name;
use crate::model::chart::parse_area;
use crate::model::{CellInput, ParseRules, Workbook};

/// The command names, so the terminal app can tell them from file names.
pub const NAMES: [&str; 6] = ["calc", "convert", "diff", "cat", "check", "run"];

pub const HELP: &str = "\
Commands (no window opens):
  calc <file> [--sheet S] [--set REF=VALUE]... [--get REF]... [--save OUT]
      Set cells (typed as in a cell: 12, text, =A1*2), recalculate, and
      print the cells asked for (a cell, or a range as tab-separated rows).
      With no --get, prints the first sheet.
  convert <in> <out> [--values] [--sheet S]
      Save in the format the out name ends with (.xlsx .ods .csv .tsv .json).
      --values writes results instead of formulas.
  diff <old> <new>
      List the cells, rows, sheets and names that changed. Exit code 1 when
      the workbooks differ, as diff does.
  cat <file>
      Every cell as text, one per line (formulas with their results). To
      see spreadsheet changes in git diff, add to .gitattributes:
          *.xlsx diff=potatosheet
      and run once:
          git config diff.potatosheet.textconv \"potatosheet cat\"
  run <file> <script.rhai> [--sheet S] [--save OUT]
      Run a script on the workbook and print what it prints. Scripts read
      and change cells only: no files, network or programs. Without --save
      nothing is written.
  check <file>...
      Open each file, save it to memory, and report anything that would be
      lost or that makes the file unsound. Exit code 1 when something is.
";

fn open(path: &Path) -> Result<Workbook, String> {
    load(path, &ParseRules::default()).map(|l| l.workbook)
}

/// `A1`, `Sheet!A1:B3` or `'My sheet'!B2` → (sheet, area).
fn reference(wb: &Workbook, default_sheet: &str, text: &str) -> Result<(String, Bounds), String> {
    let (sheet, area) = match text.rsplit_once('!') {
        Some((s, a)) => (s.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).map_or(s.to_string(), |s| s.replace("''", "'")), a),
        None => (default_sheet.to_string(), text),
    };
    if !wb.has_sheet(&sheet) {
        return Err(format!("There is no sheet named '{}'", sheet));
    }
    let b = parse_area(area).ok_or_else(|| format!("'{}' is not a cell or range (such as B5 or A1:C9)", text))?;
    Ok((sheet, b))
}

/// The cells of an area as tab-separated rows.
fn area_text(wb: &Workbook, sheet: &str, b: Bounds) -> String {
    let mut out = String::new();
    for r in b.r0..=b.r1 {
        let row: Vec<String> = (b.c0..=b.c1).map(|c| wb.value(sheet, c, r).display()).collect();
        out.push_str(&row.join("\t"));
        out.push('\n');
    }
    out
}

fn used_area(wb: &Workbook, sheet: &str) -> Option<Bounds> {
    wb.used_extent(sheet).map(|(c, r)| Bounds { c0: 0, r0: 0, c1: c, r1: r })
}

fn calc(args: &[String], out: &mut dyn Write) -> Result<i32, String> {
    let mut file = None;
    let mut sheet = None;
    let mut sets = Vec::new();
    let mut gets = Vec::new();
    let mut save_to = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |what: &str| it.next().cloned().ok_or(format!("{} needs a value", what));
        match a.as_str() {
            "--sheet" => sheet = Some(value("--sheet")?),
            "--set" => sets.push(value("--set (REF=VALUE)")?),
            "--get" => gets.push(value("--get (a cell or range)")?),
            "--save" => save_to = Some(PathBuf::from(value("--save")?)),
            s if s.starts_with("--") => return Err(format!("calc does not know '{}'", s)),
            f if file.is_none() => file = Some(PathBuf::from(f)),
            f => return Err(format!("calc takes one file (got '{}' too)", f)),
        }
    }
    let file = file.ok_or("calc needs a file: potatosheet calc book.xlsx --get B5")?;
    let mut wb = open(&file)?;
    let sheet = match sheet {
        Some(s) if wb.has_sheet(&s) => s,
        Some(s) => return Err(format!("There is no sheet named '{}'", s)),
        None => wb.sheet_names()[0].clone(),
    };
    for s in &sets {
        let (target, value) = s.split_once('=').ok_or_else(|| format!("--set needs REF=VALUE (got '{}')", s))?;
        let (on, b) = reference(&wb, &sheet, target.trim())?;
        let input = CellInput::parse(value);
        let cells: Vec<(u32, u32, CellInput)> = (b.r0..=b.r1).flat_map(|r| (b.c0..=b.c1).map(move |c| (c, r))).map(|(c, r)| (c, r, input.clone())).collect();
        wb.set_cells(&on, cells)?;
    }
    if gets.is_empty()
        && let Some(b) = used_area(&wb, &sheet)
    {
        write!(out, "{}", area_text(&wb, &sheet, b)).map_err(|e| e.to_string())?;
    }
    for g in &gets {
        let (on, b) = reference(&wb, &sheet, g.trim())?;
        write!(out, "{}", area_text(&wb, &on, b)).map_err(|e| e.to_string())?;
    }
    if let Some(path) = save_to {
        let saved = save(&wb, &sheet, &path, ExportMode::Raw)?;
        for n in saved.notes {
            eprintln!("{}", n);
        }
    }
    Ok(0)
}

fn convert(args: &[String]) -> Result<i32, String> {
    let mut files = Vec::new();
    let mut values = false;
    let mut sheet = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--values" => values = true,
            "--sheet" => sheet = Some(it.next().cloned().ok_or("--sheet needs a name")?),
            s if s.starts_with("--") => return Err(format!("convert does not know '{}'", s)),
            f => files.push(PathBuf::from(f)),
        }
    }
    let [from, to] = files.as_slice() else {
        return Err("convert needs two files: potatosheet convert book.xlsx book.csv".into());
    };
    if FileFormat::from_path(to).is_none() {
        return Err(format!("'{}' should end with .xlsx, .ods, .csv, .tsv or .json", to.display()));
    }
    let wb = open(from)?;
    let sheet = match sheet {
        Some(s) if wb.has_sheet(&s) => s,
        Some(s) => return Err(format!("There is no sheet named '{}'", s)),
        None => wb.sheet_names()[0].clone(),
    };
    let saved = save(&wb, &sheet, to, if values { ExportMode::Evaluated } else { ExportMode::Raw })?;
    for n in saved.notes {
        eprintln!("{}", n);
    }
    Ok(0)
}

fn diff_cmd(args: &[String], out: &mut dyn Write) -> Result<i32, String> {
    let [old, new] = args else {
        return Err("diff needs two files: potatosheet diff old.xlsx new.xlsx".into());
    };
    let d = diff(&open(Path::new(old))?, &open(Path::new(new))?);
    if d.is_empty() {
        writeln!(out, "No differences").map_err(|e| e.to_string())?;
        return Ok(0);
    }
    for row in d.report_rows().into_iter().skip(1) {
        let [sheet, cell, change, before, after, was] = row;
        let mut line = format!("{}!{}: {}", sheet, cell, change);
        if cell.is_empty() {
            line = format!("{}: {}", sheet, change);
        }
        if !before.is_empty() || !after.is_empty() {
            line.push_str(&format!(": {} -> {}", if before.is_empty() { "(empty)" } else { &before }, if after.is_empty() { "(empty)" } else { &after }));
        }
        if !was.is_empty() {
            line.push_str(&format!(" (was {})", was));
        }
        writeln!(out, "{}", line).map_err(|e| e.to_string())?;
    }
    for n in &d.names {
        writeln!(out, "name: {}", n).map_err(|e| e.to_string())?;
    }
    if d.truncated {
        writeln!(out, "(more changes not listed)").map_err(|e| e.to_string())?;
    }
    writeln!(out, "{}", d.summary()).map_err(|e| e.to_string())?;
    Ok(1)
}

/// Every cell as `A1 <tab> content [<tab>= result]`, by sheet.
pub fn cat_text(wb: &Workbook) -> String {
    let mut out = String::new();
    for name in wb.sheet_names() {
        out.push_str(&format!("== {} ==\n", name));
        let Some(b) = used_area(wb, &name) else { continue };
        for (c, r) in wb.filled_cells(&name, b) {
            let input = wb.input(&name, c, r);
            let source = input.source_text().replace('\n', "\\n");
            if input.is_formula() {
                out.push_str(&format!("{}\t{}\t= {}\n", cell_name(c, r), source, wb.value(&name, c, r).display().replace('\n', "\\n")));
            } else {
                out.push_str(&format!("{}\t{}\n", cell_name(c, r), source));
            }
        }
        if let Some(layout) = wb.layout(&name) {
            for p in &layout.pictures {
                match &p.chart {
                    Some(spec) => out.push_str(&format!(
                        "[chart] {}: {} {}\n",
                        p.name,
                        spec.kind.label(),
                        spec.source_range().unwrap_or_default()
                    )),
                    None => out.push_str(&format!("[picture] {} at {}\n", p.name, cell_name(p.anchor.0, p.anchor.1))),
                }
            }
        }
    }
    let names = wb.names();
    if !names.is_empty() {
        out.push_str("== names ==\n");
        for n in names {
            out.push_str(&format!("{}\t{}\n", n.name, n.refers_to));
        }
    }
    out
}

fn check(args: &[String], out: &mut dyn Write) -> Result<i32, String> {
    if args.is_empty() {
        return Err("check needs a file: potatosheet check book.xlsx".into());
    }
    let mut code = 0;
    for f in args {
        let path = Path::new(f);
        let mut lines = Vec::new();
        let is_zip = matches!(FileFormat::from_path(path), Some(FileFormat::Xlsx | FileFormat::Xlsm));
        if is_zip && let Ok(bytes) = std::fs::read(path) {
            for p in package_problems(&bytes) {
                lines.push(format!("the file itself: {}", p));
            }
        }
        match load(path, &ParseRules::default()) {
            Err(e) => {
                lines.push(format!("does not open: {}", e));
            }
            Ok(loaded) => {
                for n in &loaded.notes {
                    lines.push(format!("note: {}", n));
                }
                if is_zip {
                    let wb = &loaded.workbook;
                    let tmp = std::env::temp_dir().join(format!("potatosheet-check-{}.{}", std::process::id(), if wb.macros_kept() { "xlsm" } else { "xlsx" }));
                    let sheet = wb.sheet_names()[0].clone();
                    match save(wb, &sheet, &tmp, ExportMode::Raw).and_then(|_| std::fs::read(&tmp).map_err(|e| e.to_string())) {
                        Ok(bytes) => {
                            for p in package_problems(&bytes) {
                                lines.push(format!("after saving: {}", p));
                            }
                        }
                        Err(e) => lines.push(format!("does not save: {}", e)),
                    }
                    let _ = std::fs::remove_file(&tmp);
                }
            }
        }
        let bad = lines.iter().any(|l| !l.starts_with("note: "));
        if bad {
            code = 1;
        }
        writeln!(out, "{}: {}", f, if bad { "PROBLEMS" } else { "OK" }).map_err(|e| e.to_string())?;
        for l in lines {
            writeln!(out, "  {}", l).map_err(|e| e.to_string())?;
        }
    }
    Ok(code)
}

#[cfg(feature = "scripting")]
fn run_script(args: &[String], out: &mut dyn Write) -> Result<i32, String> {
    let mut files = Vec::new();
    let mut sheet = None;
    let mut save_to = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sheet" => sheet = Some(it.next().cloned().ok_or("--sheet needs a name")?),
            "--save" => save_to = Some(PathBuf::from(it.next().ok_or("--save needs a file")?)),
            s if s.starts_with("--") => return Err(format!("run does not know '{}'", s)),
            f => files.push(PathBuf::from(f)),
        }
    }
    let [book, script] = files.as_slice() else {
        return Err("run needs a workbook and a script: potatosheet run book.xlsx tidy.rhai".into());
    };
    let source = std::fs::read_to_string(script).map_err(|e| format!("Cannot read {}: {}", script.display(), e))?;
    let mut wb = open(book)?;
    let sheet = match sheet {
        Some(s) if wb.has_sheet(&s) => s,
        Some(s) => return Err(format!("There is no sheet named '{}'", s)),
        None => wb.sheet_names()[0].clone(),
    };
    let done = crate::script::run(&mut wb, &sheet, &source)?;
    for line in &done.printed {
        writeln!(out, "{}", line).map_err(|e| e.to_string())?;
    }
    if let Some(path) = save_to {
        for n in save(&wb, &sheet, &path, ExportMode::Raw)?.notes {
            eprintln!("{}", n);
        }
    }
    Ok(0)
}

#[cfg(not(feature = "scripting"))]
fn run_script(_: &[String], _: &mut dyn Write) -> Result<i32, String> {
    Err("This copy of PotatoSheet was built without scripts (the scripting feature)".into())
}

/// Run command `name` with its arguments.
pub fn run(name: &str, args: &[String], out: &mut dyn Write) -> Result<i32, String> {
    match name {
        "calc" => calc(args, out),
        "convert" => convert(args),
        "diff" => diff_cmd(args, out),
        "cat" => {
            let [file] = args else { return Err("cat needs one file: potatosheet cat book.xlsx".into()) };
            write!(out, "{}", cat_text(&open(Path::new(file))?)).map_err(|e| e.to_string())?;
            Ok(0)
        }
        "check" => check(args, out),
        "run" => run_script(args, out),
        other => Err(format!("Unknown command '{}'", other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("potatosheet-cmd-{}-{}", std::process::id(), name));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn book(dir: &Path) -> PathBuf {
        let mut wb = Workbook::new();
        for (r, (a, b)) in [("Price", "10"), ("Qty", "3"), ("Total", "=B1*B2")].iter().enumerate() {
            wb.set_cell("Sheet1", 0, r as u32, CellInput::parse(a)).unwrap();
            wb.set_cell("Sheet1", 1, r as u32, CellInput::parse(b)).unwrap();
        }
        let path = dir.join("book.xlsx");
        save(&wb, "Sheet1", &path, ExportMode::Raw).unwrap();
        path
    }

    fn run_to_string(name: &str, args: &[String]) -> (i32, String) {
        let mut out = Vec::new();
        let code = run(name, args, &mut out).unwrap();
        (code, String::from_utf8(out).unwrap())
    }

    #[test]
    fn calc_sets_and_gets() {
        let dir = scratch("calc");
        let path = book(&dir);
        let p = path.to_string_lossy().to_string();
        assert_eq!(run_to_string("calc", &s(&[&p, "--get", "B3"])).1, "30\n");
        let (_, text) = run_to_string("calc", &s(&[&p, "--set", "B2=5", "--get", "B3", "--get", "Sheet1!A1:B2"]));
        assert_eq!(text, "50\nPrice\t10\nQty\t5\n");
        let saved = dir.join("what-if.xlsx");
        run_to_string("calc", &s(&[&p, "--set", "B1==2*4", "--save", &saved.to_string_lossy()]));
        assert_eq!(open(&saved).unwrap().value("Sheet1", 1, 2).display(), "24");
        assert!(run("calc", &s(&[&p, "--get", "Nope!A1"]), &mut Vec::new()).unwrap_err().contains("no sheet"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn convert_cat_diff_and_check() {
        let dir = scratch("convert");
        let path = book(&dir);
        let p = path.to_string_lossy().to_string();
        let csv = dir.join("book.csv");
        run_to_string("convert", &s(&[&p, &csv.to_string_lossy(), "--values"]));
        assert_eq!(std::fs::read_to_string(&csv).unwrap().trim_start_matches('\u{feff}').replace("\r\n", "\n"), "Price,10\nQty,3\nTotal,30");

        let (_, cat) = run_to_string("cat", &s(&[&p]));
        assert_eq!(cat, "== Sheet1 ==\nA1\tPrice\nB1\t10\nA2\tQty\nB2\t3\nA3\tTotal\nB3\t=B1*B2\t= 30\n");

        let changed = dir.join("changed.xlsx");
        run_to_string("calc", &s(&[&p, "--set", "B2=4", "--save", &changed.to_string_lossy()]));
        let (code, text) = run_to_string("diff", &s(&[&p, &changed.to_string_lossy()]));
        assert_eq!(code, 1);
        assert!(text.contains("Sheet1!B2: changed: 3 -> 4"), "{}", text);
        assert_eq!(run_to_string("diff", &s(&[&p, &p])), (0, "No differences\n".to_string()));

        let (code, text) = run_to_string("check", &s(&[&p]));
        assert_eq!((code, text.lines().next().unwrap()), (0, format!("{}: OK", p).as_str()));
        let bad = dir.join("bad.xlsx");
        std::fs::write(&bad, b"not a spreadsheet").unwrap();
        assert_eq!(run_to_string("check", &s(&[&bad.to_string_lossy()])).0, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(feature = "scripting")]
    #[test]
    fn run_runs_scripts() {
        let dir = scratch("run");
        let path = book(&dir);
        let script = dir.join("double.rhai");
        std::fs::write(&script, "set(\"B1\", cell(\"B1\") * 2); print(cell(\"B3\"));").unwrap();
        let out = dir.join("out.xlsx");
        let (_, text) = run_to_string("run", &s(&[&path.to_string_lossy(), &script.to_string_lossy(), "--save", &out.to_string_lossy()]));
        assert_eq!(text, "60\n");
        assert_eq!(open(&out).unwrap().value("Sheet1", 1, 0).display(), "20");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
