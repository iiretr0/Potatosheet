# PotatoSheet architecture and roadmap

PotatoSheet is a layered system. Each layer only talks to the one below it,
and the UI never touches the engine directly.

```
 ┌──────────────────────────────────────────────────────────────────────┐
 │ UI            src/bin/gui.rs (egui) · src/ui.rs (terminal)           │  draws, maps keys
 ├──────────────────────────────────────────────────────────────────────┤
 │ Controller    src/app/    AppState · data.rs · review.rs (phase 4)   │  selection, editing,
 │               commands (:name, :sort, …) · undo · clipboard · save   │  undo, file actions
 ├──────────────────────────────────────────────────────────────────────┤
 │ Services      src/io/      file formats (load/save dispatch)         │
 │               src/settings.rs · src/backup.rs                        │
 │               src/tools/   sort, filter, pivot, goal seek, …         │
 │               src/audit/   trace, evaluate steps, snapshots, diff    │
 ├──────────────────────────────────────────────────────────────────────┤
 │ Model         src/model/   Workbook · Sheet · names · tables ·       │  sparse storage,
 │                            rules (filter, validation, cond. format) │  incremental recalc
 │                            dependency graph · recalculation          │
 ├──────────────────────────────────────────────────────────────────────┤
 │ Formula       src/formula/ lexer → parser → AST → evaluator          │  pure: reads cells
 │                            functions · arrays · LET/LAMBDA ·         │  through EvalContext
 │                            regex · fuzzy · SQL                       │
 └──────────────────────────────────────────────────────────────────────┘
```

## How a new feature plugs in

| Feature kind | Lands in | UI touch |
|---|---|---|
| New worksheet function | `formula/functions/<category>.rs`: add to `NAMES` and `call` | none |
| New reference syntax (names, `Table1[Col]`) | lexer/parser → AST node → **binding** in `model/workbook.rs` | none |
| New file format | `io/<format>.rs`, registered in `io/mod.rs` | none (extension picks the format) |
| Workbook structure (hide, move, names) | `model/workbook.rs` + an `AppState` method + a `:command` | sheet-tab menu entry only |
| Data tool (sort, pivot, goal seek) | `tools/<tool>.rs` working on `Workbook`; results applied through `AppState::apply` so they are undoable | ribbon/menu hook |
| Cell metadata (formats, validation, comments, protection) | `model/` metadata maps beside cell storage; saved by `io` | rendering reads it |

## Binding: names and tables

A formula keeps exactly what the user typed (`=SUM(Sales[Amount])*Rate`).
When it is stored, the workbook builds a **bound** copy where every defined
name and structured reference is replaced by the cells it means
(`=SUM(Data!$C$2:$C$40)*(Settings!$B$1)`). The dependency graph and the
evaluator work only on the bound copy, so they need no knowledge of names or
tables. Changing a name or table rebinds every formula.

`Table1[@Amount]` (this row) is resolved at binding time, because the
formula's own cell is known then.

## Phases

1. **File I/O, workbook model, names, safe import** (done).
2. **Done.** Formula catalogue, dynamic arrays and spilling, `LET`/`LAMBDA`, regex,
   fuzzy matching, SQL over sheets and files.
3. **Done.** Sort/filter, remove duplicates, validation, conditional
   formatting, text to columns, flash fill, goal seek, pivot tables.
4. **Done.** Auditing (trace arrows, error origin, step-by-step
   evaluation, circular references), notes, protection, snapshots and
   cell-level diffs.

## File formats (phase 1)

| Format | Read | Write | Notes |
|---|---|---|---|
| `.csv` `.tsv` `.txt` | ✓ | ✓ | encoding (UTF-8, BOM, UTF-16, Windows-1252), delimiter and `sep=` detection, any line endings |
| `.xlsx` | ✓ | ✓ | values, formulas (with cached results), hidden sheets, tab colours, defined names, tables |
| `.xlsm` | ✓ | ✓ without macros | saving over a workbook that has macros is refused rather than silently deleting them |
| `.xls` `.xlsb` | ✓ | — | no maintained writer exists; save as `.xlsx` |
| `.ods` | ✓ | ✓ | OpenFormula translated both ways; dates kept as numbers |
| `.json` | ✓ | ✓ (export) | records or rows; strings never coerced; long integers kept exact |
| `.sqlite` | needs `rusqlite` | needs `rusqlite` | waiting for dependency approval |

Files are written as uncompressed ZIP (STORED). Every spreadsheet program
reads them; they are larger than files compressed by Excel. Compression
comes for free once the `zip` crate (already compiled as part of calamine)
may be declared as a direct dependency.

What reading cannot bring in yet (calamine does not expose it): tab colours,
the sheet a name is scoped to (scoped names load as workbook names; a
duplicate is reported), table totals rows, and cell formatting. Saving
over a spreadsheet made elsewhere therefore drops its formatting: the first
overwrite in a session backs up the old file and says so.

Removing a table works like Excel's "Convert to Range": formulas that used
it are rewritten with plain references, so no result changes.

## Formulas (phase 2)

### Evaluator

`formula/eval.rs` evaluates an AST to a `Val`: a scalar, an array, a
reference (`Area`) or a `LAMBDA`. References stay references until a value is
needed, so `INDEX`, `XLOOKUP`, `OFFSET` and `ISREF` work like Excel's.
Arithmetic broadcasts arrays as Excel does (a single row or column is
stretched; mismatched sizes give `#N/A` in the extra cells). Arrays are
capped at 5,000,000 cells (`#NUM!` above that). `LET` and `LAMBDA` keep their
variables in a linked list of scopes; a `LAMBDA` may be stored in a defined
name and called like a built-in (`=DOUBLE(A1)`), or passed to
`MAP`/`REDUCE`/`SCAN`/`BYROW`/`BYCOL`/`MAKEARRAY`.

Functions live in `formula/functions/` by category: math, stats, text,
datetime, lookup, logical, info, financial, engineering, pattern (regex,
fuzzy, SQL). Each module has a `NAMES` list and a `call` function; a test
checks every listed name is dispatched. Statistical distributions use the
special functions in `formula/special.rs` (gamma, beta, erf, their inverses).

Number formats for `TEXT()` are in `formula/format.rs` (sections and
conditions, thousands scaling with trailing commas, fractions, dates and
times, elapsed `[h]`).

### Dynamic arrays and spilling

A formula that returns an array **spills**: its anchor cell holds the top-left
value and the rest are stored beside the sheet (`Workbook::spills`), not as
cells. Reading any cell checks the sheet first, then the spill that covers
it. If anything is in the way (data, or another spill), or the array would
run off the sheet, the anchor shows `#SPILL!` and remembers the area it
needs; typing in or clearing that area recalculates it.

When a spill appears, moves, changes or disappears, every formula reading
cells in its old or new area is recalculated (a reference to a spilled cell
is a reference to an empty cell in the dependency graph, so this is done
explicitly). This repeats, at most 16 passes, so chains of spills settle.
`A1#` is a dependency on the anchor and resolves to its current area.

Files: xlsx stores a spilling formula as `<f t="array" ref="A1:B3">` with
dynamic-array metadata (`cm="1"`, `xl/metadata.xml`), so Excel reopens it as
a spill; the spilled values are stored too, for other programs. ods uses a
matrix formula. `A1#` is written as the range it covers at save time. On
load, plain values found in the way of a formula whose saved result was not
`#SPILL!` are taken to be the saved copy of its spill and removed. Text
exports (CSV, JSON) include spilled values. LET/LAMBDA variables are written
`_xlpm.name`, as Excel expects.

### Regular expressions

`REGEXTEST`, `REGEXEXTRACT` and `REGEXREPLACE` use PotatoSheet's own engine
(`formula/regex.rs`, a backtracking matcher with PCRE-style syntax: classes,
anchors, `\b`, greedy and lazy quantifiers, lookaround, named and
numbered groups, back-references, `(?i)`). Each match may take at most
5,000,000 steps; a pattern that would run away gives `#NUM!` instead of
hanging. Invalid patterns give `#VALUE!`. The last 32 compiled patterns are
cached.

### Fuzzy matching (PotatoSheet only)

`FUZZYSCORE(a, b)` returns 0–1: text is normalised (case, accents,
punctuation, spacing), then the better of Jaro-Winkler and a token-sorted
Levenshtein ratio is taken, so "Smith, John" matches "john smith".
`FUZZYMATCH(lookup, lookup_array, [return_array], [min_score=0.6])` returns
the best match at or above the threshold, else `#N/A`.

### SQL (PotatoSheet only)

`SQL(query, [data1], …)` runs a query and spills the result with a header
row. Tables are found by name in this order: `arg1`, `arg2`… (the extra
arguments), tables, defined names, sheets (their used area), a range in
brackets (`[Sheet1!A1:C20]`), and finally a file (`'orders.csv'`, any format
PotatoSheet can open; relative paths are read from the workbook's folder;
files are cached until they change). The first row of each source is its
column names.

Supported: `SELECT [DISTINCT]`, expressions and aliases, `*` and `t.*`;
`INNER`/`LEFT`/`RIGHT`/`FULL`/`CROSS JOIN` (equality joins use a hash
join); `WHERE`, `GROUP BY` (expression, alias or position), `HAVING`,
`ORDER BY … ASC|DESC`, `LIMIT`/`OFFSET`, `UNION [ALL]`; uncorrelated
subqueries in `FROM`, `IN`, `EXISTS` and as values; `CASE`, `CAST`, `LIKE`,
`IN`, `BETWEEN`, `IS [NOT] NULL`; `COUNT`/`SUM`/`AVG`/`MIN`/`MAX` (with
`DISTINCT`), `GROUP_CONCAT`, and common scalar functions. Blank cells are
`NULL`, shown as empty text in the result.

`SQL`, `FUZZYSCORE` and `FUZZYMATCH` do not exist in Excel; a file saved
with them shows `#NAME?` there (the cached results are still in the file).

### Known limits

* The range operator works between a reference and any function that
  returns one (`A1:INDEX(…)`, `INDEX(…):B5`, `XLOOKUP(…):B5`). If a side
  is a computed value rather than a reference, the result is `#VALUE!`.
* SQL subqueries cannot refer to the outer query (no correlated subqueries).
* Spilled cells cannot be edited (as in Excel); typing in one blocks the
  array with `#SPILL!`.

## Data tools (phase 3)

### Where things live

* `model/rules.rs` holds what a sheet carries besides cells, as plain data:
  the AutoFilter and its criteria, filtered and hidden rows, validation
  rules, and conditional formats (highest priority first). Rule formulas are
  stored as text without `=`, relative to the top-left cell of the rule's
  first range, the same way xlsx files store them.
* `tools/` works out what rules *do* and runs the data tools. Each tool
  reads a `Workbook` and returns cell writes (or new rules); it never
  changes the workbook itself.
* `app/data.rs` applies those results through `AppState`, so every tool is
  one undo step, cell changes and rule changes together. It also holds the
  `:` commands the terminal uses.
* The GUI's **Data** ribbon tab and `src/bin/gui/data_dialogs.rs` call the
  same `AppState` methods.

### Behaviour

* **Sort** follows Excel's order: numbers, then text (case-insensitive
  unless asked), then FALSE, TRUE, then errors; blanks always last. Whole
  rows move, and formulas move with their rows (relative references shift
  as they would in a cut and paste). A header row is detected unless given.
* **Filter** hides rows when it is applied and stays put while data
  changes, as in Excel; *Reapply* filters again. Criteria: value lists
  (with blanks), two custom conditions with wildcards (`*`, `?`, `~`),
  top/bottom N or N%, above/below average. Each column's value list only
  offers values in rows the other columns' filters let through.
* **Hidden rows** (filtered or hidden by hand) are skipped by the cursor,
  by copy and clear, and by `SUBTOTAL` / `AGGREGATE`: 1–11 skip filtered
  rows, 101–111 skip all hidden rows, as in Excel.
* **Remove duplicates** compares the chosen columns (numbers by value,
  text case-insensitively), keeps the first row of each group and closes
  the gaps.
* **Validation** is checked when an entry is committed. *Stop* refuses it,
  *Warning* asks (keep or go back), *Information* tells and keeps. Custom
  rules see the proposed value: `=COUNTIF($A:$A,A1)=1` checks the new
  entry against the other cells. *Circle invalid data* finds values that
  were there before the rule.
* **Conditional formatting**: cell value, text, blanks, errors, top/bottom,
  above/below average (with standard deviations), duplicates/unique,
  formula, colour scales (2 or 3 stops) and data bars. Lower-priority
  styles are drawn first and higher ones over them; *stop if true* ends the
  list. Statistics (ranks, averages, scales) are cached per rule and
  dropped when the workbook's generation changes.
* **Text to columns** splits by delimiters (quoted text is never split) or
  at fixed widths, and asks nothing: it reports how many cells it
  overwrote, and undo brings them back.
* **Flash Fill** learns a program from the examples typed in a column:
  pieces of the other columns (words, letters, digits, fields between a
  separator; first or last N characters; case changes) joined with fixed
  text. The cheapest program that explains every example wins, so one
  example is often enough; a second settles ambiguous cases.
* **Goal Seek** works on a copy of the workbook: secant steps, then
  bracketing and the Illinois method.
* **Pivot tables** group by row and column fields with sum, count,
  average, min, max, product, count numbers, count distinct, standard
  deviation and variance, with grand totals. The output is ordinary cells (it saves in
  every format); the definition lasts for the session and *Refresh* rebuilds
  every pivot from its source.

### Files

xlsx keeps the AutoFilter (with its criteria), hidden rows, validation and
conditional formats (styles go in `<dxfs>`). The spreadsheet library used
for reading does not expose these parts, so `io/xlsx_rules.rs` reads them
straight from the archive, with a small ZIP reader (`io/zip.rs`), DEFLATE
decoder (`io/inflate.rs`) and XML reader (`io/xml.rs`). Icon sets,
date-period rules, colour filters and grouped date filters are not
supported; opening a file with them says so.

ods, csv, tsv and json keep cell contents only; rules are not saved there.

### Known limits (phase 3)

* When rows or columns are inserted or deleted, rule ranges and the
  formulas inside rules both move (`model/workbook/shift.rs`). A rule's
  formula is written for its first range's top-left cell, so it is
  adjusted like a formula typed there.
* A validation list can be typed items or any formula giving a range
  (other sheets and names included). Some older Excel files keep
  cross-sheet lists in an `extLst` extension, which is not read.
* Pivot definitions are not saved; their output is.

## Review tools (phase 4)

### Where things live

* `model/protection.rs`: sheet and workbook protection, and Excel's
  password hashes (SHA-512 with salt and spin count, and the old 16-bit
  hash), with SHA-512 and base64 written here (no new crates).
* `model/rules.rs`: notes, unlocked ranges and hidden-formula ranges are
  part of `SheetRules`, so they are undoable like other rules.
  Protection itself lives on the `Sheet` (and the workbook lock on the
  `Workbook`), outside the undo history.
* `audit/`: `trace.rs` (precedents, dependents, arrows, where an error
  starts), `step.rs` (Evaluate Formula), `diff.rs` (compare two
  workbooks), `snapshot.rs` (snapshot files). They only read a workbook.
* `app/review.rs`: the `AppState` side: checks protection before every
  change (`apply_with_rules`, undo and redo, sheet operations), keeps the
  trace, evaluation and comparison being shown, and the `:note`,
  `:protect`, `:trace`, `:why`, `:eval`, `:circ`, `:snap`, `:diff` …
  commands. The TUI and the GUI's Review tab call the same methods.

### Behaviour

* **Notes** are plain text with an author, like Excel's notes (not its
  threaded comments). The GUI shows a red corner and the note on hover;
  the TUI a red ◥ and the note in the hint line.
* **Protection.** On a protected sheet every cell is locked unless it was
  unlocked first; locked cells refuse typing, paste, clear, fill, sort
  writes and undo/redo steps that would change them. Rule changes need
  the matching permission (sort, AutoFilter, conditional formats, hiding
  rows, notes); validation and lock state cannot change. Hidden formulas
  show an empty formula bar, copy as values and cannot be traced or
  evaluated. Workbook protection stops adding, deleting, renaming,
  moving, hiding, showing and colouring sheets, and restoring snapshots.
* **Trace arrows** go one level further on each repeat, both ways, across
  sheets (shown as a sheet icon). Editing removes them.
* **Error origin** (`:why`) follows an error back through the formulas
  that pass it on (and spill anchors) to the first cell that produces it,
  and explains it: `#DIV/0! comes from B1: =10/A1 gives #DIV/0! (via D1 ← C1 ← B1)`.
* **Evaluate Formula** works through the formula in the order the
  evaluator does, skipping the branches `IF`, `IFERROR`, `IFNA` and
  `CHOOSE` do not take. Each value comes from evaluating that piece of the
  original formula in the cell's context, so a step can never disagree
  with the cell. `LET` and `LAMBDA` are evaluated in one step.
* **Snapshots** are xlsx copies of the whole workbook in
  `<backup folder>/snapshots/<file name>-<hash>/`. Restoring first takes a
  snapshot of the current state, so it can be undone that way (the undo
  history is cleared).
* **Compare** (with a snapshot or any file that opens) lines up rows by
  content (longest common subsequence over row signatures), so inserted or
  deleted rows do not make everything below look changed. Formulas are
  compared by meaning (`=A1+1` in B1 and `=A2+1` in B2 are the same
  formula), and results that changed only through recalculation are shown
  apart from edits. Sheets are matched by name, then renamed sheets by
  content. Notes, filters, hidden rows, validation, conditional formats,
  locks and protection changes are listed too. *Report* writes everything
  to a new sheet.

### Files

xlsx keeps notes (a `commentsN.xml` part plus the legacy VML drawing
Excel needs to show them), sheet protection with its permissions and
password hash, workbook structure protection, and locked or hidden cells
(cell formats with `<protection>`, plus an unprotected `protectedRange`
for unlocked areas so empty unlocked cells stay editable in Excel).
Opening reads all of these, including unlocked columns and rows formatted
in Excel. ods, csv, tsv and json do not keep notes or protection; saving
an ods says so.

### Known limits (phase 4)

* Protection guards against accidental changes, as in Excel. It is not
  security: the file is not encrypted, and anyone can read the cells.
* Passwords hashed with an algorithm other than SHA-512 (rare) are kept
  when saving but cannot be checked, so such a sheet cannot be
  unprotected here.
* Ranges in Excel's *Allow Edit Ranges* that have their own password stay
  locked.
* Notes do not move when rows are sorted. They do move when rows or
  columns are inserted or deleted.
* Threaded comments (Excel 365's discussion threads) are not read; their
  plain-note fallback is.
* Pivot definitions and per-session state (trace arrows, comparisons) are
  not part of snapshots.
