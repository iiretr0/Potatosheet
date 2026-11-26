# PotatoSheet

A dual-interface spreadsheet application written in Rust, designed with an Excel-inspired desktop GUI (`eframe`/`egui`) alongside a native terminal UI (TUI).

## Features

* **Dual Interface (GUI & TUI):** Switch between a graphical Excel-style workspace and a keyboard-driven terminal interface sharing the same core workbook and formula engine.
* **Excel-Inspired GUI:**
  * Signature green header and status bar with **Light Mode** and **Dark Mode** switching.
  * **Home**, **Formulas**, and **View** ribbon tabs with quick formula templates, **AutoSum (`Σ`)**, gridline toggle, column width slider, and visible row/column controls.
  * Formula bar with active cell coordinate (`A1`, `B2`, ...), `fx` indicator, commit (`✓`) / cancel (`✕`) controls, and double-click or `Enter`/`F2` inline cell editing.
  * Mouse click-and-drag range selection with visual range highlighting, fill handle, multi-cell `Delete`/`Backspace` clearing, and live status-bar metrics.
  * Multi-sheet tabs with sheet switching and new sheet creation.
* **Formula Evaluation:** Supports numeric, string, boolean, and formula cells (`=SUM(...)`, `=AVERAGE(...)`, `=COUNT(...)`, `=MIN(...)`, `=MAX(...)`, `=IF(...)`, `=ROUND(...)`, `=CONCATENATE(...)`, and cell arithmetic).
* **File I/O:**
  * Auto-detects file formats on load (`.csv` and Excel/spreadsheet workbooks via `calamine`).
  * Exports sheets to `.csv` in either **Raw** (preserves formulas like `=A1+B1`) or **Evaluated** mode.

## Project Structure

```text
potatosheet/
├── assets/
│   └── potatosheet2.png   # App & window logo
├── src/
│   ├── lib.rs             # Core library modules
│   ├── sheet.rs           # Workbook, sheets, and cell storage
│   ├── formula/           # Formula parser and evaluator
│   ├── io.rs              # CSV & spreadsheet import/export (calamine)
│   ├── ui.rs              # Shared application state & helpers
│   └── bin/
│       ├── gui.rs         # Desktop GUI binary (eframe / egui)
│       └── tui.rs         # Terminal UI binary
└── Cargo.toml
```

## Getting Started

### Prerequisites

* Rust toolchain (`cargo` and `rustc`)

### Run the GUI

```bash
cargo run --bin gui
```

### Run the TUI

```bash
cargo run --bin tui
```

### Run Tests & Checks

```bash
cargo test
cargo check --all-targets
```

## Keyboard & Mouse Shortcuts (GUI)

* **Click / Drag:** Select a single cell or drag across a range of cells.
* **Double-Click / `Enter` / `F2`:** Edit the active cell inline.
* **`Esc`:** Cancel active edit.
* **Arrow Keys / `Tab`:** Move cell selection.
* **`Delete` / `Backspace`:** Clear selected cell or range.
