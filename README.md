<p align="center">
  <img src="assets/potatosheet.png" alt="PotatoSheet logo" width="160">
</p>

<h1 align="center">PotatoSheet</h1>

<p align="center">
  <strong>An open source, lightweight spreadsheet app built fully in Rust.</strong><br>
  Opens and saves Excel files, with a desktop app and a terminal UI on one engine.
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
  <img alt="Rust 2024" src="https://img.shields.io/badge/rust-2024%20edition-orange.svg">
</p>

---

## About

PotatoSheet is an open source, lightweight spreadsheet app written entirely in Rust. It is one small native program with no runtime, browser engine or account to sign in to. It opens and saves the same `.xlsx` files as Microsoft Excel, keeps their formatting, and works out Excel-style formulas (dynamic arrays and `LAMBDA` included). On a machine with no window system at all, or over SSH, the same spreadsheet runs in a terminal.

### Lightweight by design

- **Small and native.** A single Rust binary, built with full link-time optimisation. There is no Electron and no web view.
- **Light on the graphics card.** The desktop app draws with plain OpenGL (`glow`) instead of newer graphics APIs, so it runs on integrated graphics too.
- **Only draws what you see.** The grid lays out and paints only the visible cells, so a sheet with 100,000 rows scrolls as smoothly as one with 10.
- **Calm when idle.** Nothing is redrawn while nothing changes, so the CPU and battery are left alone.
- **Incremental recalculation.** Editing a cell only recalculates the formulas that depend on it.
- **Pictures are decoded once** and kept at screen size, not at full camera resolution.
- **Compressed files.** Saved `.xlsx` and `.ods` files are deflated like Excel's own, so they stay small.

## Highlights

- **Two ways to work.** A desktop app with a full ribbon, File view and command search (egui) and a fast terminal UI with vim-style keys and `:` commands. Both use the same engine, undo history and settings.
- **Real files.** Opens `.xlsx`, `.xlsm`, `.xls`, `.xlsb`, `.ods`, `.csv`, `.tsv`, `.txt` and `.json`. Saves `.xlsx`, `.ods`, `.csv`, `.tsv` and `.json`. Excel files keep their formulas, cell formatting, column widths and row heights, merged cells, frozen panes, pictures, charts, names, tables, filters, validation, conditional formats, notes and protection, both when they are opened and when they are saved.
- **Formatting like Excel.** Fonts (bold, italic, underline, strikethrough, size, colour), fill colours with Excel's theme palette, borders, alignment, indent, wrapped text, merge & center, number formats (currency, percent, dates, custom codes) and the Format Painter. `Ctrl+1` opens Format Cells.
- **Pictures.** Insert PNG, JPEG, GIF and BMP pictures, then move, resize, layer and delete them. Pictures in Excel files are shown and saved back.
- **Charts.** Column, bar, line, area, pie and scatter charts, made from the selection in one step. They update as the data changes and are saved as real Excel charts. Charts made in Excel are shown and kept unchanged.
- **Rows and columns.** Insert and delete rows and columns (formulas, names, tables, rules, merges and pictures move with them), resize them by dragging or by typing a size, AutoFit, hide and unhide. Freeze panes keeps headings in view.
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
| Scripts | Automate a workbook with short [Rhai](https://rhai.rs) scripts (**Formulas → Run Script**, or `potatosheet run`). Unlike VBA, a script can only touch the workbook: no files, network or programs, and a script that runs too long is stopped. |
| Command line and git | `calc`, `convert`, `diff`, `check` and `cat` run without a window, and `git diff` can show spreadsheet changes cell by cell. |
| Terminal UI | A full spreadsheet in your terminal, over SSH included. |

## Getting started

**Download:** ready-made builds for Linux, macOS and Windows are attached to each [release](https://github.com/iiretr0/Potatosheet/releases). Unpack one and run `potatosheet-gui` (the desktop app) or `potatosheet` (terminal and command line). The builds are not code-signed yet, so macOS and Windows will ask you to confirm the first launch.

**Or build it yourself.** You need a recent stable [Rust toolchain](https://rustup.rs) (2024 edition).

```bash
# clone this repository, then:
cd potatosheet

# desktop app
cargo run --release --bin gui

# terminal UI (optionally open a file straight away)
cargo run --release -- path/to/book.xlsx
```

The first release build takes a few minutes, because it optimises the whole program at once; later builds are quick. Build in `--release` mode for everyday use.

The result is a single file, `target/release/gui` (`gui.exe` on Windows), that can be copied to any computer with the same operating system.

**Linux:** **Open** and **Save As** use the desktop's own file window through `zenity` (GNOME/GTK) or `kdialog` (KDE). Without either, PotatoSheet shows its own folder browser.

## Using it

### Desktop app

- Click a cell and start typing, or press `Enter` / `F2` / double-click to edit. `Tab` and `Enter` commit and move.
- Shift+click, Shift+arrows or dragging select a range. The status bar shows its sum, average and count.
- `Ctrl+C` / `Ctrl+X` / `Ctrl+V` copy and paste as tab-separated text, so data moves to and from Excel or Google Sheets.
- `Ctrl+Z` / `Ctrl+Y` undo and redo. `Ctrl+O`, `Ctrl+S` and `Ctrl+Shift+S` open and save through your system's file window.
- The window has a spreadsheet-style layout:
  - **Title bar:** AutoSave switch, quick Save/Undo/Redo buttons, the file name with its saved state, and a command search (`Alt+Q`, or `Option+Q` on macOS). The search runs commands, jumps to cells or names (`B12`, `Sales`) and inserts functions.
  - **File view:** start page with templates (budget, to-do list, loan calculator, sales tracker, grade book) and recent files, plus Open, Info (properties and protection), Save As in any format, and Export.
  - **Ribbon tabs:** **Home**, **Insert**, **Formulas** (function library by category, names, auditing), **Data** (sort, filter, validation, Flash Fill, What-If, pivots…), **Review** (notes, protection, snapshots and comparison), **View** (gridlines, headings, zoom, themes) and **Help**. Double-click a tab, or press `Ctrl+F1`, to collapse the ribbon.
  - **Formula bar:** name box with a list of names and tables, Cancel/Enter/Insert Function buttons, and an expand toggle for long formulas.
  - **Bottom bar:** sheet tabs you can drag to reorder, colour and rename; the status bar shows the selection's figures (right-click to choose them) and a zoom slider. `Ctrl` + mouse wheel zooms too.
- **Formatting:** the **Home** tab has the Font, Alignment and Number groups: `Ctrl+B` / `Ctrl+I` / `Ctrl+U` bold, italic and underline, `Ctrl+5` strikethrough, `Ctrl+Shift+4` currency, `Ctrl+Shift+5` percent, `Ctrl+Shift+1` thousands separators, and `Ctrl+1` for every option. **Format Painter** copies a cell's look to the cells you select next.
- **Rows and columns:** `Ctrl+Shift+=` inserts rows (or columns, when whole columns are selected) and `Ctrl+-` deletes them. Drag a heading's edge to resize it, double-click the edge to fit the contents, and right-click a heading to insert, delete, hide, unhide or type a size. **View ▸ Freeze Panes** keeps the rows above and the columns left of the active cell in view.
- **Charts:** select your data, including its header row and label column, and choose **Insert ▸ Chart** (`Alt+F1`). Pick a type, title and legend while watching a live preview. Move and resize a chart like a picture. Double-click it, or right-click it and choose **Edit Chart**, to change it.
- **Pictures:** **Insert ▸ Pictures** puts a picture at the active cell. Drag it to move it, drag its corner to resize it (hold `Shift` to change its shape), and right-click it to bring it to the front, send it to the back, reset its size or delete it. `Delete` removes the selected picture.
- Drag the **fill handle**, the small square at the corner of the selection, to copy cells or continue a series (1, 2 → 3, 4…). `Ctrl+D` / `Ctrl+R` fill down and right.
- More keys: `Ctrl+F` find, `Ctrl+H` replace, `Ctrl+G` / `F5` go to, `Ctrl+T` table, `Ctrl+Shift+L` filter, `Alt+=` AutoSum, `Ctrl+E` Flash Fill, `Shift+F3` insert function, `Ctrl+F3` name manager, `Shift+F11` new sheet, ``Ctrl+` `` show formulas, `F1` all shortcuts. On macOS `Cmd` replaces `Ctrl`, except for `Ctrl+H`, ``Ctrl+` `` and `Ctrl+F1`, which use the Control key.
- Right-click a cell, a row header or a sheet tab for more actions. `Shift+F2` adds a note.
- On Windows and Linux the app draws its own title bar and window buttons. Set `POTATOSHEET_NATIVE_FRAME=1` to use the system's window frame instead.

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
├── io/          xlsx / ods / csv / json readers and writers (own ZIP and XML code)
├── app/         AppState: selection, editing, undo, commands (shared by both front-ends)
├── ui.rs        terminal UI
├── settings.rs  user settings (TOML), written with a comment on every option
├── cli.rs       command-line options shared by both apps
├── backup.rs    auto-save, recovery and backups
└── bin/gui.rs   desktop app (egui) and its dialogs in bin/gui/
```

[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) explains the design and how features plug in, and lists the known limits.

## Settings and custom configs

Everything PotatoSheet lets you choose lives in one plain-text TOML file. **Every setting in it is explained by a comment right above it**, so you can customise the app with any text editor. Change settings in the app (**File ▸ Options**), or press **Edit settings file…** there to open the file, then **Reload** to apply your edits without restarting.

The standard file is:

- macOS: `~/Library/Application Support/potatosheet/settings.toml`
- Windows: `%APPDATA%\potatosheet\settings.toml`
- Linux: `$XDG_CONFIG_HOME/potatosheet/settings.toml` (or `~/.config/potatosheet/`)

### What you can customise

| Section | What it covers |
| --- | --- |
| `[display]` | Size of everything, cell font and size, gridlines, theme (light, dark, high contrast, warm), status-bar figures |
| `[view]` | How a window starts: zoom, default column width and row height, formula bar, headings, folded ribbon |
| `[saving]` | Auto-save and its interval, backups and how many to keep, the backup folder |
| `[regional]` | Currency symbol and position, decimals, date format, decimal mark, thousands separators |
| `[editing]` | Where Enter and Tab move, keeping leading zeros and long numbers as text, TRUE/FALSE |
| `[performance]` | Animations, vsync and how big pictures are kept in memory |
| `[colors]` | Your own colours over the theme: accent, title bar, backgrounds, text, cells, gridlines, headings, selection |
| `[shortcuts]` | Your own keyboard shortcuts for any command, e.g. `"Wrap Text" = "Ctrl+Alt+W"` |

A file only needs the settings you want to change: anything left out keeps its default, and a mistake only resets that one setting (the app tells you which).

### Several configs

Keep as many config files as you like and choose one when starting:

```bash
gui --config ~/work.toml              # desktop app
potatosheet --config ~/work.toml      # terminal app
POTATOSHEET_CONFIG=~/work.toml gui    # or with an environment variable
```

A file that does not exist yet is created the first time settings are saved. To start from a complete, commented file:

```bash
gui --print-default-config > my-settings.toml
```

### Ready-made configs

The [`configs/`](configs) folder has files to use as they are or to copy and change:

| File | For |
| --- | --- |
| [`default.toml`](configs/default.toml) | Every setting with its default value and an explanation |
| [`low-resource.toml`](configs/low-resource.toml) | Lowest resource use: no animations, no vsync, small pictures, fewer disk writes |
| [`big-text.toml`](configs/big-text.toml) | Large text and high contrast |
| [`europe.toml`](configs/europe.toml) | `1.234,50 €` and `31/12/2026` |
| [`night-purple.toml`](configs/night-purple.toml) | An example of your own colours |
| [`my-shortcuts.toml`](configs/my-shortcuts.toml) | An example set of your own keyboard shortcuts |

Shortcut names are the command names the app shows (in the ribbon, menus and title-bar search). `Ctrl` means `Cmd` on macOS, and `Control` is the real Control key. Your shortcuts win over the built-in ones, and **F1** lists them.

## Scripts

**Formulas → Run Script** opens a script window. A run is one step, so Undo reverts all of it, and if the script stops with an error the workbook is left as it was.

```rust
// Flag big orders and total them.
let total = 0.0;
for row in 2..=last_row() {
    let amount = cell_at(row, 3);         // row 2, column C (both count from 1)
    if amount > 1000 {
        set_at(row, 4, "big");
        total += amount;
    }
}
set("F1", total);
set("F2", "=SUM(C:C)");                    // text starting with = is a formula
print(`Big orders: ${total}`);
```

| Function | Does |
| --- | --- |
| `cell("B2")`, `cell("Data!B2")`, `cell_at(row, col)` | read a value (numbers, text, `true`/`false`, `()` when empty) |
| `formula("B2")` | what is typed in a cell |
| `set("B2", v)`, `set("A1:A9", v)`, `set_at(row, col, v)`, `clear("A1:C9")` | write cells |
| `range("A1:C9")`, `set_range("A1", [[1, 2], [3, 4]])` | read or write a block as rows |
| `last_row()`, `last_col()`, `address(row, col)` | the used area, and `B2`-style names |
| `sheet()`, `sheets()`, `use_sheet(name)`, `add_sheet(name)`, `rename_sheet(old, new)` | sheets |

Writes are batched and recalculated once before the next read, so loops over thousands of cells stay fast. From a shell, `potatosheet run book.xlsx tidy.rhai --save tidy.xlsx` does the same thing. To build without scripts, which saves about 1.7 MB, use `cargo build --release --no-default-features`.

## Command line

The terminal app can also run single commands with no window, for scripts, CI and git:

```bash
potatosheet calc budget.xlsx --set B2=1200 --get B10      # what-if: change inputs, read results
potatosheet calc budget.xlsx --get 'Summary!A1:D5'        # a range, as tab-separated rows
potatosheet convert budget.xlsx budget.csv --values       # any supported format to any other
potatosheet diff last-month.xlsx this-month.xlsx          # changed cells, rows, sheets and names
potatosheet check budget.xlsx                             # opens, saves and checks the file's structure
potatosheet cat budget.xlsx                               # every cell as text
potatosheet run budget.xlsx tidy.rhai --save tidy.xlsx    # run a script
```

`diff` and `check` exit with code 1 when they find something, so they work in scripts and CI.

**Spreadsheets in git.** To have `git diff` show cell changes instead of "binary files differ", add this to `.gitattributes`:

```
*.xlsx diff=potatosheet
*.xlsm diff=potatosheet
*.ods  diff=potatosheet
```

Then run this once:

```bash
git config --global diff.potatosheet.textconv "potatosheet cat"
```

## Development

```bash
cargo test                    # unit and integration tests
cargo clippy --all-targets    # lints (kept warning-free)
```

### Benchmark

`cargo run --release --example bench [rows]` builds a sheet with an id, a label, two numbers and three formulas per row, plus column totals, SUMIFS, COUNTIF and VLOOKUP. It then times filling the sheet, editing one cell, saving and opening. `cargo run --release --example memprobe [rows]` reports heap use.

On an Apple M-series laptop:

| Rows | Edit one cell | Save | Open | Memory once open |
| --- | --- | --- | --- | --- |
| 100,000 | 18 ms | 0.4 s | 0.7 s | about 110 MB |
| 1,000,000 | 0.3 s | 4.4 s | 8.2 s | about 1.1 GB |

A formula filled down a column is stored once and shared by all its cells, as it is in Excel files.

### Compatibility suite

`cargo test --test compat` opens every workbook in `tests/fixtures`, saves it, and checks that:

- the saved file is structurally sound (no missing parts or broken links inside it)
- every cell comes back with the same value
- nothing PotatoSheet does not edit was lost, such as charts, macros or document properties
- saving a second time gives the same file layout

To test your own real-world files, put `.xlsx` or `.xlsm` files in `tests/corpus/` (ignored by git) and run the same command.

## Known limits

PotatoSheet covers the everyday work most people do in Excel, but not all of Excel yet. Being honest about the gaps:

- **Charts from other programs** are drawn as a preview (column, bar, line, area, pie and scatter) and kept exactly as they were when the file is saved again, but cannot be edited here. **Shapes and text boxes** are kept but not drawn.
- **Macros and VBA** are never run. They are kept when you save as `.xlsm`, and dropped (with a warning) when you save as `.xlsx`.
- **Pivot tables from Excel** are kept as they are and shown as their cells, but cannot be edited or refreshed here (Excel refreshes them). If rows or columns are inserted or deleted on a sheet they use, they are dropped when saving, with a note.
- **Links to other workbooks** (`[1]Prices!B2`) are calculated from the values Excel saved for them and kept, but not refreshed from the other file.
- **Slicers, timelines, form controls and 3D references** (`Jan:Dec!B2`): slicers, timelines and controls are dropped when saving, with a note. 3D-reference formulas show `#ERROR!` here but are saved back unchanged for Excel.
- **Printing** and page setup are not available yet: export to CSV or open the saved `.xlsx` elsewhere to print.
- **`.ods` files** keep their data, formulas and rules, but not their cell formatting yet. Use `.xlsx` to keep formatting.
- **Fonts:** the font name is kept in the file, but cells are drawn with PotatoSheet's own font (or its monospace font for Courier and Consolas).
- Columns cannot be inserted or deleted inside a table.
- Sheet protection prevents accidental changes, as in Excel. It is not encryption.

## License

[MIT](LICENSE)
