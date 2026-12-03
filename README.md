<p align="center">
  <img src="assets/potatosheet.png" alt="PotatoSheet logo" width="160">
</p>

<h1 align="center">PotatoSheet</h1>

<p align="center">
  A spreadsheet app written in Rust, with a desktop window <em>and</em> a keyboard-driven terminal UI,
  both running on the same workbook and formula engine.
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
  <img alt="Rust 2024" src="https://img.shields.io/badge/rust-2024%20edition-orange.svg">
</p>

---

PotatoSheet opens and saves real Excel and OpenDocument files, works out Excel-style formulas (dynamic arrays and `LAMBDA` included), and adds tools Excel doesn't have, such as SQL queries over your sheets, fuzzy matching and cell-by-cell comparisons with earlier versions.

## Highlights

- **Two ways to work.** A desktop app with a ribbon (egui) and a fast terminal UI with vim-style keys and `:` commands. Both use the same engine, undo history and settings.
- **Real files.** Opens `.xlsx`, `.xlsm`, `.xls`, `.xlsb`, `.ods`, `.csv`, `.tsv`, `.txt` and `.json`. Saves `.xlsx`, `.ods`, `.csv`, `.tsv` and `.json`. The xlsx output keeps formulas, names, tables, filters, validation, conditional formats, notes and protection.
- **A serious formula engine.** Around 400 functions, dynamic arrays that spill, `LET` and `LAMBDA`, structured table references, regular expressions and incremental recalculation with cycle detection.
- **Data tools.** Sort, AutoFilter, remove duplicates, data validation with drop-down lists, conditional formatting (including colour scales and data bars), text to columns, Flash Fill, Goal Seek and pivot tables.
- **Review and audit.** Trace precedents and dependents, find where an error starts, step through a formula like Excel's *Evaluate Formula*, list circular references, add cell notes, and protect sheets and workbooks with Excel-compatible passwords.
- **Snapshots and diffs.** Save named snapshots of a workbook and compare any two versions cell by cell. Inserted rows don't make everything below look changed, and recalculated results are shown apart from real edits.
- **Safe by default.** Auto-save, a recovery copy after a crash, and a backup before any file is overwritten.

## Beyond Excel

| Feature | What it does |
| --- | --- |
| `SQL("SELECT … FROM …")` | Query sheets, tables and ranges with SQL: joins, `GROUP BY`, `UNION`, subqueries. The result spills like any dynamic array. |
| `FUZZYMATCH` / `FUZZYSCORE` | Find the closest text match despite typos and different spellings. |
| `:why` / **Error Origin** | Follows an error back to the cell it starts in and explains the chain, e.g. `#DIV/0! comes from B1: =10/A1 gives #DIV/0! (via D1 ← C1 ← B1)`. |
| Snapshot diff | Compare the workbook with any earlier snapshot or file, step through the changes, and write a report sheet. |
| Terminal UI | A full spreadsheet in your terminal, over SSH included. |

## Getting started

You need a recent stable [Rust toolchain](https://rustup.rs) (2024 edition).

```bash
# clone this repository, then:
cd potatosheet

# desktop app
cargo run --release --bin gui

# terminal UI (optionally open a file straight away)
cargo run --release -- path/to/book.xlsx
```

The first build compiles `eframe`/`wgpu` and takes a few minutes; later builds are quick.

**Linux:** **Open** and **Save As** use the desktop's own file window through `zenity` (GNOME/GTK) or `kdialog` (KDE). Without either, PotatoSheet shows its own folder browser.

## Using it

### Desktop app

- Click a cell and start typing, or press `Enter` / `F2` / double-click to edit. `Tab` and `Enter` commit and move.
- Shift+click, Shift+arrows or dragging select a range. The status bar shows its sum, average and count.
- `Ctrl+C` / `Ctrl+X` / `Ctrl+V` copy and paste as tab-separated text, so data moves to and from Excel or Google Sheets.
- `Ctrl+Z` / `Ctrl+Y` undo and redo. `Ctrl+O`, `Ctrl+S` and `Ctrl+Shift+S` open and save through your system's file window.
- The ribbon tabs are **Home**, **Formulas**, **Data** (sort, filter, validation, conditional formatting, pivots…), **Review** (notes, tracing, Evaluate Formula, protection, snapshots) and **View**.
- Right-click a cell, a row header or a sheet tab for more actions. `Shift+F2` adds a note.

### Terminal UI

| Keys | Action |
| --- | --- |
| `h j k l` / arrows | move |
| `H J K L` / Shift+arrows | select |
| `i`, `Enter`, `F2` | edit the cell (`=`, digits or `-` start typing straight away) |
| `x` / `Del` | clear the selection |
| `y` `d` `p` | copy, cut, paste |
| `u` / `Ctrl+R` | undo / redo |
| `[` `]` | previous / next sheet |
| `?` | every key and command |

Some commands:

```text
:w book.xlsx          save (format from the extension)     :o file      open
:sheet Name           switch to or create a sheet          :q / :wq     quit
:sort B desc, A       sort                                 :filter B >100
:validate list a,b    drop-down list                       :cf >100 red conditional format
:pivot rows=A values=sum:D                                 :goal B5 1000 B1
:note Check this      add a note                           :trace       trace arrows
:why                  where does this error start?         :eval        step through a formula
:protect [password]   protect the sheet                    :snap before take a snapshot
:diff                 compare with the last snapshot       :set         settings
```

## Project layout

```text
src/
├── model/       workbook, sheets, cells, names, tables, rules, protection, dependency graph
├── formula/     lexer, parser, evaluator, ~400 functions, regex, SQL, dialects
├── tools/       sort, filter, dedupe, validation, conditional formats, pivots, goal seek, …
├── audit/       tracing, step-by-step evaluation, snapshots, workbook diff
├── io/          xlsx / ods / csv / json readers and writers (own ZIP, DEFLATE and XML code)
├── app/         AppState: selection, editing, undo, commands (shared by both front-ends)
├── ui.rs        terminal UI
├── settings.rs  user settings (TOML)
├── backup.rs    auto-save, recovery and backups
└── bin/gui.rs   desktop app (egui) and its dialogs in bin/gui/
```

[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) explains the design and how features plug in, and lists the known limits.

## Settings

Settings are stored as TOML and can be changed in the app (**Settings** in the desktop app, `:set` in the terminal):

- macOS: `~/Library/Application Support/potatosheet/settings.toml`
- Windows: `%APPDATA%\potatosheet\settings.toml`
- Linux: `$XDG_CONFIG_HOME/potatosheet/settings.toml` (or `~/.config/potatosheet/`)

## Development

```bash
cargo test                    # unit and integration tests
cargo clippy --all-targets    # lints (kept warning-free)
```

## Known limits

- Cell formatting (fonts, number formats, borders), column widths and charts are not saved to files yet.
- Rows and columns cannot be inserted or deleted yet.
- Macros are never run, and are not kept when saving.
- Sheet protection prevents accidental changes, as in Excel. It is not encryption.

## License

[MIT](LICENSE)
