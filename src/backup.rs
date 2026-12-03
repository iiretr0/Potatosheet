//! Safety copies: backups of a file before it is overwritten, and recovery
//! copies of unsaved work.
//!
//! * A **backup** is the previous version of a file, copied into the backup
//!   folder as `name.20261202-153045.csv` before the file is first
//!   overwritten in a session. Only the newest `keep` backups per file stay.
//! * A **recovery copy** is unsaved work, written by auto-save when the
//!   workbook cannot be saved over its own file (an xlsx file, a new
//!   workbook, or several sheets in a CSV). Each sheet becomes a CSV with
//!   formulas kept, in `recovery/<workbook name>/`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::io::{export_sheet_csv, ExportMode};
use crate::model::Workbook;
use crate::settings::civil_from_days;

/// Local-independent timestamp for file names: `20261202-153045` (UTC).
pub fn timestamp(now: SystemTime) -> String {
    let secs = now.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let t = secs.rem_euclid(86_400);
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", y, m, d, t / 3600, t / 60 % 60, t % 60)
}

/// Make text safe as a file name on every system.
pub fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').to_string();
    if cleaned.is_empty() { "Untitled".to_string() } else { cleaned }
}

fn split_name(file: &Path) -> (String, String) {
    let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let ext = file.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    (stem, ext)
}

/// Backups of `file` in `dir`, oldest first.
pub fn list_backups(file: &Path, dir: &Path) -> Vec<PathBuf> {
    let (stem, ext) = split_name(file);
    let prefix = format!("{}.", stem);
    let suffix = if ext.is_empty() { String::new() } else { format!(".{}", ext) };
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                return false;
            };
            let Some(middle) = name.strip_prefix(&prefix).and_then(|r| r.strip_suffix(&suffix)) else {
                return false;
            };
            // `20261202-153045` with an optional `-2` for same-second copies.
            middle.len() >= 15
                && middle.as_bytes()[8] == b'-'
                && middle.chars().enumerate().all(|(i, c)| c.is_ascii_digit() || (c == '-' && (i == 8 || i == 15)))
        })
        .collect();
    found.sort();
    found
}

/// Copy `file` into `dir` with a timestamp, then delete all but the newest
/// `keep` backups of it. Returns the new backup's path; `Ok(None)` if `file`
/// does not exist yet (nothing to back up).
pub fn backup_file(file: &Path, dir: &Path, keep: u32, now: SystemTime) -> Result<Option<PathBuf>, String> {
    if !file.is_file() {
        return Ok(None);
    }
    fs::create_dir_all(dir).map_err(|e| format!("Could not create backup folder {}: {}", dir.display(), e))?;
    let (stem, ext) = split_name(file);
    let stamp = timestamp(now);
    let dot_ext = if ext.is_empty() { String::new() } else { format!(".{}", ext) };
    let mut target = dir.join(format!("{}.{}{}", stem, stamp, dot_ext));
    let mut n = 2;
    while target.exists() {
        target = dir.join(format!("{}.{}-{}{}", stem, stamp, n, dot_ext));
        n += 1;
    }
    fs::copy(file, &target).map_err(|e| format!("Could not back up {}: {}", file.display(), e))?;
    let backups = list_backups(file, dir);
    let excess = backups.len().saturating_sub(keep.max(1) as usize);
    for old in backups.into_iter().take(excess) {
        let _ = fs::remove_file(old);
    }
    Ok(Some(target))
}

/// The recovery folder for one workbook.
pub fn recovery_folder(recovery_dir: &Path, workbook_label: &str) -> PathBuf {
    recovery_dir.join(safe_file_name(workbook_label))
}

/// Write every sheet of `workbook` as a CSV (formulas kept) into its
/// recovery folder, replacing an older recovery copy.
pub fn write_recovery(workbook: &Workbook, recovery_dir: &Path, workbook_label: &str) -> Result<PathBuf, String> {
    let folder = recovery_folder(recovery_dir, workbook_label);
    let staging = folder.with_extension("writing");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| format!("Could not create {}: {}", staging.display(), e))?;
    for (i, name) in workbook.sheet_names().iter().enumerate() {
        let csv = export_sheet_csv(workbook, name, ExportMode::Raw)?;
        let file = staging.join(format!("{:02} {}.csv", i + 1, safe_file_name(name)));
        fs::write(&file, csv).map_err(|e| format!("Could not write {}: {}", file.display(), e))?;
    }
    // Swap in the finished copy so a crash mid-write keeps the previous one.
    let _ = fs::remove_dir_all(&folder);
    fs::rename(&staging, &folder).map_err(|e| format!("Could not save recovery copy: {}", e))?;
    Ok(folder)
}

/// Delete a workbook's recovery copy (after it was saved or deliberately discarded).
pub fn clear_recovery(recovery_dir: &Path, workbook_label: &str) {
    let _ = fs::remove_dir_all(recovery_folder(recovery_dir, workbook_label));
}

/// Recovery copies left over, e.g. after a crash.
pub fn list_recovery(recovery_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(recovery_dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir() && p.extension().is_none_or(|e| e != "writing"))
        .collect();
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("potatosheet_backup_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn timestamps() {
        let t = UNIX_EPOCH + Duration::from_secs(1_710_513_045); // 2024-03-15 14:30:45 UTC
        assert_eq!(timestamp(t), "20240315-143045");
    }

    #[test]
    fn safe_names() {
        assert_eq!(safe_file_name("Q1/Q2: totals?"), "Q1_Q2_ totals_");
        assert_eq!(safe_file_name("  ..  "), "Untitled");
    }

    #[test]
    fn backups_are_kept_and_pruned() {
        let dir = temp_dir("prune");
        let file = dir.join("budget.csv");
        let backups = dir.join("backups");
        assert_eq!(backup_file(&file, &backups, 3, SystemTime::now()).unwrap(), None);

        let base = UNIX_EPOCH + Duration::from_secs(1_710_513_045);
        for i in 0..5u64 {
            fs::write(&file, format!("version {}", i)).unwrap();
            backup_file(&file, &backups, 3, base + Duration::from_secs(i)).unwrap().unwrap();
        }
        let kept = list_backups(&file, &backups);
        assert_eq!(kept.len(), 3);
        assert_eq!(fs::read_to_string(&kept[0]).unwrap(), "version 2");
        assert_eq!(fs::read_to_string(&kept[2]).unwrap(), "version 4");

        // Same second: a numbered copy, not an overwrite.
        let again = backup_file(&file, &backups, 10, base + Duration::from_secs(4)).unwrap().unwrap();
        assert!(again.to_string_lossy().ends_with("-143049-2.csv"), "{}", again.display());
        assert_eq!(list_backups(&file, &backups).len(), 4);

        // Other files' backups are left alone.
        fs::write(backups.join("other.20240101-000000.csv"), "x").unwrap();
        assert_eq!(list_backups(&file, &backups).len(), 4);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovery_copies() {
        let dir = temp_dir("recovery");
        let mut wb = Workbook::new();
        wb.set_cell_text("Sheet1", 0, 0, "007").unwrap();
        wb.set_cell_text("Sheet1", 1, 0, "=A1&\"x\"").unwrap();
        wb.add_sheet("Q1|Q2").unwrap();
        wb.set_cell_text("Q1|Q2", 0, 0, "5").unwrap();

        let folder = write_recovery(&wb, &dir, "My budget").unwrap();
        assert_eq!(fs::read_to_string(folder.join("01 Sheet1.csv")).unwrap().trim_end(), "007,\"=A1&\"\"x\"\"\"");
        assert!(folder.join("02 Q1_Q2.csv").exists());
        assert_eq!(list_recovery(&dir), vec![folder.clone()]);

        // A second write replaces the first.
        wb.remove_sheet("Q1|Q2").unwrap();
        write_recovery(&wb, &dir, "My budget").unwrap();
        assert!(!folder.join("02 Q1_Q2.csv").exists());

        clear_recovery(&dir, "My budget");
        assert!(list_recovery(&dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
