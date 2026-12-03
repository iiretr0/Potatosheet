//! Snapshots: named copies of a workbook taken while working, to compare
//! against or go back to. Each is an xlsx file (so it keeps formulas,
//! rules, notes and protection) in a folder per workbook inside the backup
//! folder, named `20261203-153045 Before cleanup.xlsx`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::backup::{safe_file_name, timestamp};
use crate::io::{self, ExportMode};
use crate::model::protection::sha512;
use crate::model::{ParseRules, Workbook};

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub name: String,
    /// `2026-12-03 15:30:45 UTC`.
    pub taken: String,
    pub path: PathBuf,
}

/// The folder for one workbook's snapshots. Workbooks with the same file
/// name in different folders get different folders.
pub fn folder(base: &Path, workbook: Option<&Path>) -> PathBuf {
    match workbook {
        None => base.join("Untitled"),
        Some(path) => {
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let full = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
            let h = sha512(full.to_string_lossy().as_bytes());
            base.join(format!("{}-{:02x}{:02x}{:02x}", safe_file_name(&stem), h[0], h[1], h[2]))
        }
    }
}

fn parse(path: &Path) -> Option<Snapshot> {
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("xlsx")) {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    let (stamp, name) = stem.split_at_checked(15)?;
    let b = stamp.as_bytes();
    if b[8] != b'-' || !stamp.chars().enumerate().all(|(i, c)| i == 8 || c.is_ascii_digit()) {
        return None;
    }
    let taken = format!("{}-{}-{} {}:{}:{} UTC", &stamp[..4], &stamp[4..6], &stamp[6..8], &stamp[9..11], &stamp[11..13], &stamp[13..15]);
    Some(Snapshot { name: name.trim().to_string(), taken, path: path.to_path_buf() })
}

/// Snapshots in `dir`, oldest first.
pub fn list(dir: &Path) -> Vec<Snapshot> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    // By time taken; snapshots from the same second by when the file was written.
    let mut found: Vec<(String, SystemTime, Snapshot)> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let s = parse(&e.path())?;
            let stamp = e.file_name().to_string_lossy().chars().take(15).collect();
            let written = e.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            Some((stamp, written, s))
        })
        .collect();
    found.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    found.into_iter().map(|(_, _, s)| s).collect()
}

/// Save a snapshot of `wb` named `name` (a default name when empty).
pub fn take(wb: &Workbook, active: &str, dir: &Path, name: &str, now: SystemTime) -> Result<Snapshot, String> {
    fs::create_dir_all(dir).map_err(|e| format!("Could not create the snapshot folder {}: {}", dir.display(), e))?;
    let stamp = timestamp(now);
    let name = if name.trim().is_empty() { format!("Snapshot {}", list(dir).len() + 1) } else { safe_file_name(name) };
    let mut path = dir.join(format!("{} {}.xlsx", stamp, name));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{} {} ({}).xlsx", stamp, name, n));
        n += 1;
    }
    io::save(wb, active, &path, ExportMode::Raw)?;
    parse(&path).ok_or_else(|| "The snapshot name could not be read back".to_string())
}

pub fn open(s: &Snapshot) -> Result<Workbook, String> {
    Ok(io::load(&s.path, &ParseRules::default())?.workbook)
}

pub fn delete(s: &Snapshot) -> Result<(), String> {
    fs::remove_file(&s.path).map_err(|e| format!("Could not delete snapshot '{}': {}", s.name, e))
}

/// A snapshot by number (1 = oldest), `last`, or name (newest match first).
pub fn find<'a>(all: &'a [Snapshot], query: &str) -> Option<&'a Snapshot> {
    let q = query.trim();
    if q.is_empty() || q.eq_ignore_ascii_case("last") {
        return all.last();
    }
    if let Ok(n) = q.parse::<usize>() {
        return n.checked_sub(1).and_then(|i| all.get(i));
    }
    all.iter().rev().find(|s| s.name.eq_ignore_ascii_case(q))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn take_list_find_open() {
        let dir = std::env::temp_dir().join(format!("potatosheet_snap_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let base = folder(&dir, Some(Path::new("/some/where/Budget.xlsx")));
        assert!(base.file_name().unwrap().to_string_lossy().starts_with("Budget-"));
        assert_ne!(base, folder(&dir, Some(Path::new("/elsewhere/Budget.xlsx"))));
        let mut wb = Workbook::new();
        wb.set_cell_text("Sheet1", 0, 0, "=1+1").unwrap();
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_764_775_845);
        let a = take(&wb, "Sheet1", &base, "Before: cleanup", t0).unwrap();
        assert_eq!(a.name, "Before_ cleanup");
        assert_eq!(a.taken, "2025-12-03 15:30:45 UTC");
        wb.set_cell_text("Sheet1", 0, 0, "3").unwrap();
        let b = take(&wb, "Sheet1", &base, "", t0 + Duration::from_secs(60)).unwrap();
        assert_eq!(b.name, "Snapshot 2");
        let all = list(&base);
        assert_eq!(all.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["Before_ cleanup", "Snapshot 2"]);
        assert_eq!(find(&all, "1").unwrap().name, "Before_ cleanup");
        assert_eq!(find(&all, "last").unwrap().name, "Snapshot 2");
        assert_eq!(find(&all, "before_ CLEANUP").unwrap(), &all[0]);
        assert!(find(&all, "9").is_none());
        let old = open(&all[0]).unwrap();
        assert_eq!(old.input("Sheet1", 0, 0).source_text(), "=1+1");
        delete(&all[0]).unwrap();
        assert_eq!(list(&base).len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
