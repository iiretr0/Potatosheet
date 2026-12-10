//! The system's own Open and Save windows (Finder, Explorer, GTK or KDE),
//! opened through tools every system already has: AppleScript on macOS,
//! PowerShell on Windows, `zenity` or `kdialog` elsewhere. No extra library
//! is needed. The window runs in another process, watched from a thread, so
//! the app keeps drawing while it is open and can close it on request.
//!
//! Paths and titles are passed as arguments or environment variables, never
//! pasted into a script, so no file name can change what the script does.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Open,
    Save,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Chosen(PathBuf),
    Cancelled,
    /// No tool for a system window here: use the built-in browser.
    Unavailable,
    Failed(String),
}

/// Extensions the Open window offers.
pub const OPEN_EXTENSIONS: [&str; 9] = ["xlsx", "xlsm", "xls", "xlsb", "ods", "csv", "tsv", "txt", "json"];
/// Pictures that can be put on a sheet.
pub const PICTURE_EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "gif", "bmp", "jfif"];

/// Which files the window offers: a name for them and their extensions.
pub type Filter = (&'static str, &'static [&'static str]);
pub const SPREADSHEETS: Filter = ("Spreadsheets", &OPEN_EXTENSIONS);
pub const PICTURES: Filter = ("Pictures", &PICTURE_EXTENSIONS);

/// A system file window that is open.
pub struct Picker {
    rx: Receiver<Outcome>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Picker {
    /// Open the window. `dir` is where it starts; `name` the suggested file
    /// name when saving.
    pub fn start(kind: Kind, title: &str, dir: &Path, name: &str, filter: Filter) -> Picker {
        let (tx, rx) = mpsc::channel();
        let child = Arc::new(Mutex::new(None));
        let shared = Arc::clone(&child);
        let commands = commands(kind, title, dir, name, filter);
        thread::spawn(move || {
            let _ = tx.send(run(commands, &shared));
        });
        Picker { rx, child }
    }

    /// The answer, once the window has closed.
    pub fn poll(&self) -> Option<Outcome> {
        match self.rx.try_recv() {
            Ok(o) => Some(o),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Outcome::Failed("The file window stopped unexpectedly".into())),
        }
    }

    /// Close the window without a choice.
    pub fn cancel(&self) {
        if let Ok(mut guard) = self.child.lock()
            && let Some(c) = guard.as_mut()
        {
            let _ = c.kill();
        }
    }
}

/// One way of showing the window, and how to read its answer.
struct Tool {
    command: Command,
    /// Exit codes that mean the user cancelled.
    cancel_codes: &'static [i32],
    /// Text in the error output that means the user cancelled.
    cancel_text: Option<&'static str>,
}

fn tool(command: Command, cancel_codes: &'static [i32], cancel_text: Option<&'static str>) -> Tool {
    Tool { command, cancel_codes, cancel_text }
}

/// The tools to try, best first.
fn commands(kind: Kind, title: &str, dir: &Path, name: &str, filter: Filter) -> Vec<Tool> {
    let dir = dir.to_string_lossy().into_owned();
    if cfg!(target_os = "macos") {
        vec![mac(kind, title, &dir, name)]
    } else if cfg!(windows) {
        vec![windows(kind, title, &dir, name, filter)]
    } else {
        unix(kind, title, &dir, name, filter)
    }
}

fn mac(kind: Kind, title: &str, dir: &str, name: &str) -> Tool {
    let choose = match kind {
        Kind::Open => "set p to choose file with prompt (item 1 of argv) default location (POSIX file (item 2 of argv))",
        // Finder asks before replacing a file.
        Kind::Save => {
            "set p to choose file name with prompt (item 1 of argv) default name (item 3 of argv) default location (POSIX file (item 2 of argv))"
        }
    };
    let mut c = Command::new("osascript");
    for line in ["on run argv", "activate", choose, "return POSIX path of p", "end run"] {
        c.arg("-e").arg(line);
    }
    c.arg(title).arg(dir).arg(name);
    // -128 is AppleScript's "User canceled".
    tool(c, &[], Some("(-128)"))
}

fn windows(kind: Kind, title: &str, dir: &str, name: &str, (label, exts): Filter) -> Tool {
    let (class, extra) = match kind {
        Kind::Open => ("OpenFileDialog", ""),
        Kind::Save => ("SaveFileDialog", "$d.FileName = $env:POTATO_NAME; $d.OverwritePrompt = $true;"),
    };
    let filter = exts.iter().map(|e| format!("*.{}", e)).collect::<Vec<_>>().join(";");
    let script = format!(
        "[Console]::OutputEncoding = [Text.Encoding]::UTF8; Add-Type -AssemblyName System.Windows.Forms; \
         $d = New-Object System.Windows.Forms.{class}; $d.Title = $env:POTATO_TITLE; \
         $d.InitialDirectory = $env:POTATO_DIR; $d.Filter = '{label}|{filter}|All files|*.*'; {extra} \
         $owner = New-Object System.Windows.Forms.Form -Property @{{TopMost = $true}}; \
         if ($d.ShowDialog($owner) -eq [System.Windows.Forms.DialogResult]::OK) {{ [Console]::Out.Write($d.FileName) }}"
    );
    let mut c = Command::new("powershell");
    c.args(["-NoProfile", "-NonInteractive", "-STA", "-Command", &script])
        .env("POTATO_TITLE", title)
        .env("POTATO_DIR", dir)
        .env("POTATO_NAME", name);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window flashing up behind the file window.
        c.creation_flags(0x0800_0000);
    }
    // Cancelling prints nothing; see `run`.
    tool(c, &[], None)
}

fn unix(kind: Kind, title: &str, dir: &str, name: &str, (label, exts): Filter) -> Vec<Tool> {
    let start = Path::new(dir).join(if kind == Kind::Save { name } else { "" });
    // A trailing separator makes zenity open the folder rather than select it.
    let mut start = start.to_string_lossy().into_owned();
    if kind == Kind::Open && !start.ends_with('/') {
        start.push('/');
    }
    let patterns = exts.iter().map(|e| format!("*.{}", e)).collect::<Vec<_>>().join(" ");

    let mut zenity = Command::new("zenity");
    zenity.arg("--file-selection").arg(format!("--title={}", title)).arg(format!("--filename={}", start));
    match kind {
        Kind::Open => {
            zenity.arg(format!("--file-filter={} | {}", label, patterns)).arg("--file-filter=All files | *");
        }
        Kind::Save => {
            zenity.arg("--save").arg("--confirm-overwrite");
        }
    }

    let mut kdialog = Command::new("kdialog");
    match kind {
        Kind::Open => kdialog.arg("--getopenfilename").arg(&start).arg(format!("{} ({})", label, patterns)),
        Kind::Save => kdialog.arg("--getsavefilename").arg(&start),
    };
    kdialog.arg("--title").arg(title);

    vec![tool(zenity, &[1], None), tool(kdialog, &[1], None)]
}

/// Try each tool until one starts, then wait for its answer.
fn run(tools: Vec<Tool>, shared: &Mutex<Option<Child>>) -> Outcome {
    for mut t in tools {
        let spawned = t.command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        let child = match spawned {
            Ok(c) => c,
            // Not installed: try the next one.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Outcome::Failed(format!("Could not open the file window: {}", e)),
        };
        if let Ok(mut guard) = shared.lock() {
            *guard = Some(child);
        }
        return wait(&t, shared);
    }
    Outcome::Unavailable
}

fn wait(t: &Tool, shared: &Mutex<Option<Child>>) -> Outcome {
    // Polled, so `Picker::cancel` can take the lock and close the window.
    let status = loop {
        let Ok(mut guard) = shared.lock() else { return Outcome::Failed("The file window stopped unexpectedly".into()) };
        let Some(child) = guard.as_mut() else { return Outcome::Cancelled };
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => return Outcome::Failed(format!("The file window stopped: {}", e)),
        }
        drop(guard);
        thread::sleep(Duration::from_millis(40));
    };
    let Some(mut child) = shared.lock().ok().and_then(|mut g| g.take()) else { return Outcome::Cancelled };
    let mut out = String::new();
    let mut err = String::new();
    if let Some(mut s) = child.stdout.take() {
        let _ = s.read_to_string(&mut out);
    }
    if let Some(mut s) = child.stderr.take() {
        let _ = s.read_to_string(&mut err);
    }
    interpret(t.cancel_codes, t.cancel_text, status.success(), status.code(), &out, &err)
}

/// Turn a tool's exit status and output into an outcome.
fn interpret(cancel_codes: &[i32], cancel_text: Option<&str>, success: bool, code: Option<i32>, out: &str, err: &str) -> Outcome {
    // Only the line break the tool adds is removed: a name may end in spaces.
    let path = out.strip_suffix('\n').unwrap_or(out);
    let path = path.strip_suffix('\r').unwrap_or(path);
    if success {
        return if path.is_empty() { Outcome::Cancelled } else { Outcome::Chosen(PathBuf::from(path)) };
    }
    // Killed by `Picker::cancel` (no exit code), or the user's own cancel.
    if code.is_none() || code.is_some_and(|c| cancel_codes.contains(&c)) || cancel_text.is_some_and(|t| err.contains(t)) {
        return Outcome::Cancelled;
    }
    let reason = err.trim();
    Outcome::Failed(if reason.is_empty() { "The file window could not be shown".into() } else { format!("The file window could not be shown: {}", reason) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        assert_eq!(interpret(&[], None, true, Some(0), "/a b/c.xlsx\n", ""), Outcome::Chosen(PathBuf::from("/a b/c.xlsx")));
        assert_eq!(interpret(&[], None, true, Some(0), "", ""), Outcome::Cancelled);
        assert_eq!(interpret(&[], Some("(-128)"), false, Some(1), "", "execution error: User canceled. (-128)"), Outcome::Cancelled);
        assert_eq!(interpret(&[1], None, false, Some(1), "", ""), Outcome::Cancelled);
        assert_eq!(interpret(&[1], None, false, None, "", ""), Outcome::Cancelled);
        assert!(matches!(interpret(&[1], None, false, Some(5), "", "no display"), Outcome::Failed(m) if m.contains("no display")));
    }

    #[test]
    fn missing_tools_fall_back() {
        let tools = vec![tool(Command::new("potatosheet-no-such-tool"), &[], None)];
        assert_eq!(run(tools, &Mutex::new(None)), Outcome::Unavailable);
    }
}
