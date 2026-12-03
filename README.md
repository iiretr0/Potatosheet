# PotatoSheet

**PotatoSheet** is a dual-interface spreadsheet application written in Rust that pairs an Excel-inspired desktop GUI (`eframe` / `egui`) with a keyboard-driven terminal UI (TUI) over a shared workbook and formula engine.

## Features

* **Dual Interface (GUI & TUI):** Work in a graphical spreadsheet window or in a fast terminal UI using the same underlying workbook, sheets, and formula evaluator.
* **Excel-Inspired GUI:**
  * Signature green header and status bar with **Light Mode** and **Dark Mode** switching.
  * **Home**, **Formulas**, and **View** ribbon tabs with file open/save actions, **Clear Cell**, **AutoSum (`Σ`)**, formula insertion templates, gridline toggle, column width slider, and visible row/column controls.
  * Formula bar showing the active cell coordinate (`A1`, `B2`, ...), `fx` indicator, cancel (`✕`) and commit (`✓`) buttons, plus inline editing via double-click, `Enter`, `F2`, or typing directly on a cell.
  * Mouse click-and-drag range selection with range highlighting, fill handle, multi-cell `Delete`/`Backspace` clearing, and live status-bar metrics.
  * Multi-sheet tabs at the bottom with sheet switching and new sheet creation.
* **Formula Evaluation:** Evaluates numbers, text strings, booleans, arithmetic expressions, and functions including `SUM`, `AVERAGE`, `COUNT`, `MIN`, `MAX`, `IF`, `ROUND`, and `CONCATENATE`.
* **Import & Export:**
  * Loads `.csv` files as well as Excel/spreadsheet files (`.xlsx`, `.xls`, `.ods`) via `calamine`.
  * Exports sheets to `.csv` in **Raw** mode (preserving formulas like `=A1+B1`) or **Evaluated** mode (writing calculated values).

## Project Structure

```text
potatosheet/
├── assets/
│   └── potatosheet.png   # App icon and top-left brand logo
├── src/
│   ├── lib.rs             # Core library crate exports
│   ├── sheet.rs           # Workbook, worksheet, and cell input/value model
│   ├── formula/           # Formula parser and evaluator
│   ├── io.rs              # CSV and spreadsheet import/export (calamine)
│   ├── ui.rs              # Shared state and cell formatting helpers
│   └── bin/
│       ├── gui.rs         # Desktop GUI binary (eframe / egui)
│       └── tui.rs         # Terminal UI binary
├── Cargo.toml
└── Cargo.lock
```

## Getting Started

### 1. Prerequisites

* **Rust** (`cargo` and `rustc`) installed. Check with:
  ```bash
  rustc --version
  cargo --version
  ```
* Make sure `assets/potatosheet2.png` exists in the project root so `include_bytes!("../../assets/potatosheet2.png")` in `src/bin/gui.rs` compiles cleanly.

### 2. Run the GUI

From the project root directory:

```bash
cargo run --bin gui
```

### 3. Run the TUI

From the project root directory:

```bash
cargo run --bin tui
```

### 4. Test & Lint

```bash
cargo test
cargo check --all-targets
cargo clippy --all-targets
```

## Usage Guide

### GUI Controls

* **Select & Drag:** Click a cell to select it, or click-and-drag across multiple cells to select a range.
* **Edit Cells:** Double-click a cell, press `Enter` or `F2`, or click inside the formula bar next to `fx`. Press `Enter` or click `✓` to commit, or `Esc` / `✕` to cancel.
* **Navigate & Clear:** Use the arrow keys or `Tab` to move around; press `Delete` or `Backspace` to clear the selected cell or range.
* **Open & Save Files:** **Open…**, **Save As…** and **Export values…** on the **Home** tab (or Ctrl+O, Ctrl+Shift+S) open your system's file window (Finder, Explorer, or the GTK/KDE one via `zenity` or `kdialog`) to pick a file or a folder and name. Where no system window is available, PotatoSheet shows its own folder browser. A name typed without an extension is saved as `.xlsx` (`.csv` for value exports).
* **Manage Sheets & Themes:** Click sheet tabs along the bottom to switch sheets, type a name and click `⊕` to add a new sheet, and use **Dark Mode** / **Light Mode** in the top-right corner.

### TUI Controls

* Move with `h`/`j`/`k`/`l` or arrow keys, press `i` or `Enter` to edit a cell, press `x` to clear, and use `:w`, `:we`, `:o`, `:sheet`, and `:q` commands as shown on the bottom status bar.

## Troubleshooting

* **Missing `assets/potatosheet2.png` at compile time:** Confirm the image is saved at `assets/potatosheet2.png` relative to `Cargo.toml` before running `cargo build` or `cargo run`.
* **No system file window on Linux:** install `zenity` (GNOME/GTK) or `kdialog` (KDE) to get the desktop's own file window; without them PotatoSheet's built-in browser is used.
* **First build takes a while:** Compiling `eframe`, `wgpu`, and `calamine` for the first time downloads and builds dependencies; later incremental builds will be much faster.
