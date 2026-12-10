//! Recently opened and saved files, kept in `recent-files.txt` beside the
//! settings file (one path per line, newest first).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

const MAX: usize = 25;

#[derive(Default)]
pub struct Recent {
    list: Vec<PathBuf>,
    file: Option<PathBuf>,
}

impl Recent {
    /// Load the list kept beside `settings` (the settings file's path).
    pub fn load(settings: Option<&Path>) -> Recent {
        let file = settings.and_then(Path::parent).map(|dir| dir.join("recent-files.txt"));
        let list = file
            .as_deref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|text| text.lines().map(str::trim).filter(|l| !l.is_empty()).map(PathBuf::from).take(MAX).collect())
            .unwrap_or_default();
        Recent { list, file }
    }

    pub fn list(&self) -> &[PathBuf] {
        &self.list
    }

    /// Put `path` at the top of the list.
    pub fn add(&mut self, path: &Path) {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.list.retain(|p| *p != path);
        self.list.insert(0, path);
        self.list.truncate(MAX);
        self.store();
    }

    pub fn remove(&mut self, path: &Path) {
        self.list.retain(|p| p != path);
        self.store();
    }

    fn store(&self) {
        let Some(file) = &self.file else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text: String = self.list.iter().map(|p| format!("{}\n", p.display())).collect();
        // Losing the list is harmless, so a failed write is ignored.
        let _ = std::fs::write(file, text);
    }
}

/// "just now", "5 minutes ago", "yesterday", "3 days ago" or a date.
pub fn ago(when: SystemTime) -> String {
    let Ok(secs) = SystemTime::now().duration_since(when).map(|d| d.as_secs()) else {
        return "just now".to_string();
    };
    match secs {
        0..=59 => "just now".to_string(),
        60..=119 => "1 minute ago".to_string(),
        120..=3599 => format!("{} minutes ago", secs / 60),
        3600..=7199 => "1 hour ago".to_string(),
        7200..=86_399 => format!("{} hours ago", secs / 3600),
        86_400..=172_799 => "yesterday".to_string(),
        _ if secs < 30 * 86_400 => format!("{} days ago", secs / 86_400),
        _ => date(when),
    }
}

/// The date (UTC) as YYYY-MM-DD.
pub fn date(when: SystemTime) -> String {
    let days = when.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs() / 86_400).unwrap_or(0) as i64;
    // Howard Hinnant's days-to-civil algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{:04}-{:02}-{:02}", y, m, d)
}

/// A file size the way people read it.
pub fn size(bytes: u64) -> String {
    match bytes {
        0..=1023 => format!("{} bytes", bytes),
        1024..=1_048_575 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn dates_and_ages() {
        assert_eq!(date(SystemTime::UNIX_EPOCH), "1970-01-01");
        assert_eq!(date(SystemTime::UNIX_EPOCH + Duration::from_secs(951_782_400)), "2000-02-29");
        assert_eq!(date(SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_675_200)), "2026-12-31");
        let now = SystemTime::now();
        assert_eq!(ago(now), "just now");
        assert_eq!(ago(now - Duration::from_secs(300)), "5 minutes ago");
        assert_eq!(ago(now - Duration::from_secs(90_000)), "yesterday");
        assert_eq!(ago(now - Duration::from_secs(5 * 86_400)), "5 days ago");
        assert_eq!(size(2048), "2.0 KB");
    }

    #[test]
    fn list_keeps_newest_first_without_repeats() {
        let dir = std::env::temp_dir().join(format!("potatosheet_recent_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.toml");
        let mut r = Recent::load(Some(&settings));
        r.add(Path::new("/tmp/a.xlsx"));
        r.add(Path::new("/tmp/b.csv"));
        r.add(Path::new("/tmp/a.xlsx"));
        let again = Recent::load(Some(&settings));
        let names: Vec<String> = again.list().iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["a.xlsx", "b.csv"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
