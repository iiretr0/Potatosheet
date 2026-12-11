//! Every action the ribbon, menus, title bar and command search offer, in one
//! place: its label, icon, shortcut and help text, whether it can run now,
//! and what it does.

use eframe::egui::{self, ViewportCommand};
use potatosheet::app::{FillDir, MAX_COL, MAX_ROW};
use potatosheet::model::layout::{CellFormat, HAlign, VAlign};
use potatosheet::settings::Theme;

use super::backstage::BackPage;
use super::data_dialogs::{
    DataDialog, DedupeDialog, FormatDialog, GoalDialog, PivotDialog, SortDialog, SplitDialog, ValidationDialog,
};
use super::extra_dialogs::{CellsDialog, Extra, FindDialog, FunctionDialog, GoToDialog, NameDialog, SizeDialog, TableDialog};
use super::icons::Icon;
use super::review_dialogs::{NoteDialog, PasswordAction, PasswordDialog, ProtectDialog, ReviewDialog, SnapshotDialog};
use super::{EditKind, FileMode, Pending, PotatoApp, Rename};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    // File
    FileMenu,
    New,
    Open,
    Save,
    SaveAs,
    ExportValues,
    CloseBook,
    Options,
    // Clipboard and editing
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    ClearContents,
    SelectAll,
    FillDown,
    FillRight,
    AutoSum,
    Average,
    CountNumbers,
    Max,
    Min,
    Find,
    Replace,
    GoTo,
    // Sort and filter
    SortAsc,
    SortDesc,
    CustomSort,
    Filter,
    ClearFilter,
    Reapply,
    // Data tools
    RemoveDuplicates,
    TextToColumns,
    FlashFill,
    DataValidation,
    ClearValidation,
    CircleInvalid,
    NextInvalid,
    CondFormat(&'static str),
    ManageRules,
    ClearRules,
    GoalSeek,
    PivotTable,
    RefreshAll,
    // Cell formats
    Bold,
    Italic,
    Underline,
    Strike,
    FontBigger,
    FontSmaller,
    AlignLeft,
    AlignCenter,
    AlignRight,
    AlignTop,
    AlignMiddle,
    AlignBottom,
    WrapText,
    MergeCenter,
    MergeCells,
    Unmerge,
    IndentMore,
    IndentLess,
    Currency,
    Percent,
    Comma,
    MoreDecimals,
    FewerDecimals,
    ClearFormats,
    ClearAll,
    FormatPainter,
    FormatCells,
    // Rows and columns
    InsertRows,
    InsertCols,
    DeleteRows,
    DeleteCols,
    ColumnWidth,
    RowHeight,
    AutoFitRow,
    HideCols,
    UnhideCols,
    // Panes and pictures
    FreezePanes,
    FreezeTopRow,
    FreezeFirstCol,
    InsertPicture,
    DeletePicture,
    BringToFront,
    SendToBack,
    ResetPictureSize,
    InsertChart,
    EditChart,
    RunScript,
    // Insert
    InsertSheet,
    DuplicateSheet,
    DeleteSheet,
    RenameSheet,
    HideSheet,
    CreateTable,
    InsertFunction,
    // Formulas
    NameManager,
    DefineName,
    TracePrecedents,
    TraceDependents,
    RemoveArrows,
    ShowFormulas,
    ErrorOrigin,
    EvaluateFormula,
    CircularRefs,
    // Review
    NewNote,
    DeleteNote,
    PrevNote,
    NextNote,
    ProtectSheet,
    ProtectWorkbook,
    LockCells,
    UnlockCells,
    HideFormulaCells,
    ShowFormulaCells,
    Snapshots,
    CompareLast,
    PrevChange,
    NextChange,
    ChangeReport,
    CloseCompare,
    // View
    Gridlines,
    Headings,
    FormulaBarShown,
    ZoomIn,
    ZoomOut,
    Zoom100,
    ZoomSelection,
    FitColumn,
    ResetWidths,
    HideRows,
    UnhideRows,
    ToggleRibbon,
    Fullscreen,
    Theme(Theme),
    // Help
    Shortcuts,
    About,
    Search,
}

pub struct CmdInfo {
    pub label: &'static str,
    pub icon: Icon,
    pub tip: &'static str,
    /// Written with Ctrl; shown with Cmd on macOS (see [`keys_text`]).
    pub keys: &'static str,
    /// Extra words the command search matches.
    pub words: &'static str,
}

/// Conditional formatting rule kinds, as `FormatDialog::with_kind` names them.
pub const COND_KINDS: [(&str, &str); 10] = [
    ("value", "Highlight Cells: Value Is…"),
    ("text", "Highlight Cells: Text That…"),
    ("duplicates", "Duplicate Values…"),
    ("top", "Top/Bottom Rules…"),
    ("average", "Above/Below Average…"),
    ("blanks", "Blanks…"),
    ("errors", "Errors…"),
    ("formula", "Use a Formula…"),
    ("bar", "Data Bars…"),
    ("scale", "Color Scales…"),
];

const fn i(label: &'static str, icon: Icon, tip: &'static str, keys: &'static str, words: &'static str) -> CmdInfo {
    CmdInfo { label, icon, tip, keys, words }
}

impl Cmd {
    pub fn info(self) -> CmdInfo {
        use Cmd::*;
        match self {
            FileMenu => i("File", Icon::Home, "Open, save, export, recent files and options.", "", "backstage menu"),
            New => i("New", Icon::New, "Start a new, blank workbook or one from a template.", "Ctrl+N", "blank create template"),
            Open => i("Open", Icon::Open, "Open an Excel, OpenDocument, CSV, TSV or JSON file.", "Ctrl+O", "file load browse"),
            Save => i("Save", Icon::Save, "Save the workbook.", "Ctrl+S", "write"),
            SaveAs => i("Save As", Icon::SaveAs, "Save a copy under a new name or in another format.", "Ctrl+Shift+S", "copy format xlsx ods csv"),
            ExportValues => i("Export Values", Icon::Export, "Save results instead of formulas.", "", "csv values evaluated"),
            CloseBook => i("Close", Icon::Close, "Close this workbook and start a blank one.", "", "workbook"),
            Options => i("Options", Icon::Options, "Settings: display, saving, regional and editing.", "Ctrl+,", "settings preferences"),
            Undo => i("Undo", Icon::Undo, "Undo the last change.", "Ctrl+Z", "back revert"),
            Redo => i("Redo", Icon::Redo, "Redo what was undone.", "Ctrl+Y", "again"),
            Cut => i("Cut", Icon::Cut, "Move the selection to the clipboard.", "Ctrl+X", "clipboard"),
            Copy => i("Copy", Icon::Copy, "Copy the selection to the clipboard.", "Ctrl+C", "clipboard duplicate"),
            Paste => i("Paste", Icon::Paste, "Paste from the clipboard at the active cell.", "Ctrl+V", "clipboard insert"),
            ClearContents => i("Clear Contents", Icon::Clear, "Empty the selected cells.", "Delete", "erase remove"),
            SelectAll => i("Select All", Icon::SelectAll, "Select every cell on the sheet.", "Ctrl+A", "everything"),
            FillDown => i("Fill Down", Icon::FillDown, "Copy the top row of the selection down (or the row above into it).", "Ctrl+D", "copy series"),
            FillRight => i("Fill Right", Icon::FillRight, "Copy the left column of the selection right.", "Ctrl+R", "copy series"),
            AutoSum => i("AutoSum", Icon::AutoSum, "Add up the selection, or the numbers above.", "Alt+=", "sum total add"),
            Average => i("Average", Icon::Statistical, "The average of the selection.", "", "mean"),
            CountNumbers => i("Count Numbers", Icon::Statistical, "How many numbers the selection holds.", "", "count"),
            Max => i("Max", Icon::Statistical, "The largest number in the selection.", "", "maximum largest"),
            Min => i("Min", Icon::Statistical, "The smallest number in the selection.", "", "minimum smallest"),
            Find => i("Find", Icon::Find, "Find text or numbers on this sheet.", "Ctrl+F", "search look"),
            Replace => i("Replace", Icon::Replace, "Find and replace on this sheet.", "Control+H", "substitute change"),
            GoTo => i("Go To", Icon::GoTo, "Go to a cell, range, name or table.", "Ctrl+G", "jump navigate reference"),
            SortAsc => i("Sort A to Z", Icon::SortAsc, "Sort by the active column, smallest first.", "", "ascending order"),
            SortDesc => i("Sort Z to A", Icon::SortDesc, "Sort by the active column, largest first.", "", "descending order"),
            CustomSort => i("Custom Sort", Icon::Sort, "Sort by several columns.", "", "order multi levels"),
            Filter => i("Filter", Icon::Filter, "Filter buttons on the header row.", "Ctrl+Shift+L", "autofilter"),
            ClearFilter => i("Clear", Icon::FilterClear, "Show all rows again.", "", "filter unfilter"),
            Reapply => i("Reapply", Icon::Reapply, "Filter again after the data changed.", "", "filter refresh"),
            RemoveDuplicates => i("Remove Duplicates", Icon::Dedupe, "Delete repeated rows.", "", "dedupe unique"),
            TextToColumns => i("Text to Columns", Icon::TextColumns, "Split one column of text into several.", "", "split delimiter"),
            FlashFill => i("Flash Fill", Icon::FlashFill, "Fill the active column from the examples typed in it.", "Ctrl+E", "pattern auto"),
            DataValidation => i("Data Validation", Icon::Validation, "Rules for what may be typed, and drop-down lists.", "", "rule list dropdown"),
            ClearValidation => i("Clear Validation", Icon::Validation, "Remove validation rules from the selection.", "", "rule remove"),
            CircleInvalid => i("Circle Invalid Data", Icon::Validation, "Red circles around data that breaks its rule.", "", "validation mark"),
            NextInvalid => i("Next Invalid Cell", Icon::Validation, "Go to the next cell that breaks its rule.", "", "validation"),
            CondFormat(_) => i("Conditional Formatting", Icon::CondFormat, "Colour cells by their values.", "", "highlight color scale data bar rule"),
            ManageRules => i("Manage Rules", Icon::CondFormat, "See and remove the formatting rules here.", "", "conditional formatting"),
            ClearRules => i("Clear Rules", Icon::Clear, "Remove formatting rules from the selection.", "", "conditional formatting"),
            GoalSeek => i("Goal Seek", Icon::Goal, "Find the input that gives the result you want.", "", "what-if solve target"),
            PivotTable => i("PivotTable", Icon::Pivot, "Summarize data in a pivot table.", "", "summarize group aggregate"),
            RefreshAll => i("Refresh All", Icon::Refresh, "Recalculate every pivot table.", "", "pivot update"),
            Bold => i("Bold", Icon::Bold, "Make the text bold.", "Ctrl+B", "font strong heavy"),
            Italic => i("Italic", Icon::Italic, "Slant the text.", "Ctrl+I", "font"),
            Underline => i("Underline", Icon::Underline, "Underline the text.", "Ctrl+U", "font"),
            Strike => i("Strikethrough", Icon::Strike, "Draw a line through the text.", "Ctrl+5", "font strike"),
            FontBigger => i("Increase Font Size", Icon::FontBigger, "Make the text bigger.", "", "font grow larger"),
            FontSmaller => i("Decrease Font Size", Icon::FontSmaller, "Make the text smaller.", "", "font shrink"),
            AlignLeft => i("Align Left", Icon::AlignLeft, "Line the text up on the left.", "", "alignment"),
            AlignCenter => i("Center", Icon::AlignCenter, "Center the text.", "", "alignment middle"),
            AlignRight => i("Align Right", Icon::AlignRight, "Line the text up on the right.", "", "alignment"),
            AlignTop => i("Top Align", Icon::AlignTop, "Put the text at the top of the cell.", "", "alignment vertical"),
            AlignMiddle => i("Middle Align", Icon::AlignMiddle, "Put the text halfway down the cell.", "", "alignment vertical center"),
            AlignBottom => i("Bottom Align", Icon::AlignBottom, "Put the text at the bottom of the cell.", "", "alignment vertical"),
            WrapText => i("Wrap Text", Icon::Wrap, "Show long text on several lines.", "", "lines multiline"),
            MergeCenter => i("Merge & Center", Icon::Merge, "Join the selected cells into one and center its text (again: split them).", "", "combine join unmerge"),
            MergeCells => i("Merge Cells", Icon::Merge, "Join the selected cells into one.", "", "combine join"),
            Unmerge => i("Unmerge Cells", Icon::Merge, "Split merged cells again.", "", "split"),
            IndentMore => i("Increase Indent", Icon::IndentMore, "Move the text away from the cell's edge.", "", "alignment"),
            IndentLess => i("Decrease Indent", Icon::IndentLess, "Move the text back towards the edge.", "", "alignment"),
            Currency => i("Currency", Icon::Currency, "Show numbers as money.", "Ctrl+Shift+4", "money accounting number format dollar"),
            Percent => i("Percent Style", Icon::Percent, "Show numbers as percentages.", "Ctrl+Shift+5", "number format %"),
            Comma => i("Comma Style", Icon::Comma, "Thousands separators and two decimals.", "Ctrl+Shift+1", "number format thousands"),
            MoreDecimals => i("Increase Decimal", Icon::DecimalMore, "Show one more decimal place.", "", "number format precision"),
            FewerDecimals => i("Decrease Decimal", Icon::DecimalLess, "Show one decimal place fewer.", "", "number format precision round"),
            ClearFormats => i("Clear Formats", Icon::Clear, "Remove fonts, colours, borders and number formats (and merges) from the selection.", "", "formatting reset"),
            ClearAll => i("Clear All", Icon::Clear, "Remove contents and formats.", "", "erase everything"),
            FormatPainter => i("Format Painter", Icon::Brush, "Copy the active cell's format, then select where it goes.", "", "copy formatting brush"),
            FormatCells => i("Format Cells", Icon::Format, "Number format, alignment, font, border and fill.", "Ctrl+1", "number date font border fill protection"),
            InsertRows => i("Insert Sheet Rows", Icon::InsertRows, "Insert as many rows as are selected, above them.", "", "add row"),
            InsertCols => i("Insert Sheet Columns", Icon::InsertCols, "Insert as many columns as are selected, left of them.", "", "add column"),
            DeleteRows => i("Delete Sheet Rows", Icon::DeleteRows, "Delete the selected rows.", "", "remove row"),
            DeleteCols => i("Delete Sheet Columns", Icon::DeleteCols, "Delete the selected columns.", "", "remove column"),
            ColumnWidth => i("Column Width", Icon::FitColumn, "Type a width for the selected columns.", "", "size"),
            RowHeight => i("Row Height", Icon::FitColumn, "Type a height for the selected rows.", "", "size"),
            AutoFitRow => i("AutoFit Row Height", Icon::FitColumn, "Size the selected rows to their text.", "", "row height size"),
            HideCols => i("Hide Columns", Icon::HideRows, "Hide the selected columns.", "", "columns visibility"),
            UnhideCols => i("Unhide Columns", Icon::UnhideRows, "Show hidden columns in (or beside) the selection.", "", "columns visibility show"),
            FreezePanes => i("Freeze Panes", Icon::Freeze, "Keep the rows above and the columns left of the active cell in view (again: unfreeze).", "", "pin lock header scroll"),
            FreezeTopRow => i("Freeze Top Row", Icon::Freeze, "Keep the first row in view.", "", "pin header"),
            FreezeFirstCol => i("Freeze First Column", Icon::Freeze, "Keep the first column in view.", "", "pin"),
            InsertPicture => i("Pictures", Icon::Picture, "Put a picture (png, jpg, gif, bmp) on the sheet.", "", "image photo logo insert"),
            DeletePicture => i("Delete Picture", Icon::Delete, "Remove the selected picture.", "Delete", "image remove"),
            BringToFront => i("Bring to Front", Icon::Picture, "Put the picture over the others.", "", "image order"),
            SendToBack => i("Send to Back", Icon::Picture, "Put the picture under the others.", "", "image order"),
            ResetPictureSize => i("Reset Size", Icon::Picture, "The picture's own size again.", "", "image original"),
            InsertChart => i("Chart", Icon::Chart, "Chart the selected data: column, bar, line, area, pie or scatter.", "Alt+F1", "graph plot visualize insert"),
            EditChart => i("Edit Chart", Icon::Chart, "Change the selected chart's type, data, title or legend.", "", "graph plot"),
            RunScript => i("Run Script", Icon::Script, "Automate the workbook with a short script. Scripts change cells only: no files, network or programs.", "", "macro automate code rhai program vba"),
            InsertSheet => i("New Sheet", Icon::Sheet, "Add a worksheet.", "Shift+F11", "worksheet tab add insert"),
            DuplicateSheet => i("Duplicate Sheet", Icon::SheetDuplicate, "Copy this sheet.", "", "worksheet copy"),
            DeleteSheet => i("Delete Sheet", Icon::Delete, "Delete this sheet.", "", "worksheet remove"),
            RenameSheet => i("Rename Sheet", Icon::Rename, "Give this sheet a new name.", "", "worksheet tab"),
            HideSheet => i("Hide Sheet", Icon::HideRows, "Hide this sheet's tab.", "", "worksheet"),
            CreateTable => i("Table", Icon::Table, "Turn the selection into a table with named columns.", "Ctrl+T", "format as table structured"),
            InsertFunction => i("Insert Function", Icon::Function, "Pick from about 400 functions.", "Shift+F3", "fx formula"),
            NameManager => i("Name Manager", Icon::Names, "See, add and remove defined names.", "Ctrl+F3", "defined names range"),
            DefineName => i("Define Name", Icon::DefineName, "Name the selection or a formula.", "", "named range"),
            TracePrecedents => i("Trace Precedents", Icon::TracePrecedents, "Arrows from the cells this formula reads (again: one level further).", "", "audit arrows"),
            TraceDependents => i("Trace Dependents", Icon::TraceDependents, "Arrows to the formulas that read this cell.", "", "audit arrows"),
            RemoveArrows => i("Remove Arrows", Icon::RemoveArrows, "Hide the tracing arrows.", "", "audit clear"),
            ShowFormulas => i("Show Formulas", Icon::ShowFormulas, "Show formulas in the cells instead of their results.", "Control+`", "audit view"),
            ErrorOrigin => i("Error Checking", Icon::ErrorCheck, "Find the cell an error starts in, and go there.", "", "error origin why audit"),
            EvaluateFormula => i("Evaluate Formula", Icon::Evaluate, "Work through the active cell's formula step by step.", "", "audit step debug"),
            CircularRefs => i("Circular References", Icon::Circular, "Go to the next cell on a circular reference.", "", "loop cycle audit"),
            NewNote => i("New Note", Icon::Note, "A note on the active cell.", "Shift+F2", "comment"),
            DeleteNote => i("Delete Note", Icon::NoteDelete, "Remove the active cell's note.", "", "comment remove"),
            PrevNote => i("Previous Note", Icon::Prev, "Go to the previous note.", "", "comment"),
            NextNote => i("Next Note", Icon::Next, "Go to the next note.", "", "comment"),
            ProtectSheet => i("Protect Sheet", Icon::Lock, "Stop accidental changes to this sheet.", "", "lock password unprotect"),
            ProtectWorkbook => i("Protect Workbook", Icon::Shield, "Stop sheets being added, removed or renamed.", "", "lock structure password unprotect"),
            LockCells => i("Lock Cells", Icon::Lock, "The selection is locked when the sheet is protected.", "", "protect"),
            UnlockCells => i("Unlock Cells", Icon::Unlock, "The selection stays editable when the sheet is protected.", "", "protect editable"),
            HideFormulaCells => i("Hide Formulas", Icon::HideRows, "Hide the selection's formulas while the sheet is protected.", "", "protect conceal"),
            ShowFormulaCells => i("Unhide Formulas", Icon::UnhideRows, "Show the selection's formulas again.", "", "protect"),
            Snapshots => i("Snapshots", Icon::Snapshot, "Take, compare with and restore copies of the workbook.", "", "version history backup"),
            CompareLast => i("Compare", Icon::Compare, "Show every change since the newest snapshot.", "", "diff changes snapshot"),
            PrevChange => i("Previous Change", Icon::Prev, "Go to the previous change.", "", "diff compare"),
            NextChange => i("Next Change", Icon::Next, "Go to the next change.", "", "diff compare"),
            ChangeReport => i("Change Report", Icon::Report, "List every change on a new sheet.", "", "diff compare"),
            CloseCompare => i("Close Compare", Icon::Cross, "Stop showing the comparison.", "", "diff"),
            Gridlines => i("Gridlines", Icon::Gridlines, "Lines between cells.", "", "grid lines show"),
            Headings => i("Headings", Icon::Headings, "Column letters and row numbers.", "", "headers show"),
            FormulaBarShown => i("Formula Bar", Icon::FormulaBar, "The bar above the grid.", "", "show"),
            ZoomIn => i("Zoom In", Icon::ZoomIn, "Make the cells bigger.", "Ctrl+Wheel", "magnify larger"),
            ZoomOut => i("Zoom Out", Icon::ZoomOut, "Make the cells smaller.", "Ctrl+Wheel", "smaller"),
            Zoom100 => i("100%", Icon::Zoom100, "Back to normal size.", "", "zoom reset actual"),
            ZoomSelection => i("Zoom to Selection", Icon::ZoomSelection, "Fit the selection in the window.", "", "zoom fit"),
            FitColumn => i("AutoFit Column Width", Icon::FitColumn, "Size the active column to its contents (or double-click its border).", "", "column width size"),
            ResetWidths => i("Default Widths", Icon::ResetWidths, "Every column back to the default width.", "", "column width reset"),
            HideRows => i("Hide Rows", Icon::HideRows, "Hide the selected rows.", "", "rows visibility"),
            UnhideRows => i("Unhide Rows", Icon::UnhideRows, "Show hidden rows in the selection.", "", "rows visibility show"),
            ToggleRibbon => i("Collapse the Ribbon", Icon::Collapse, "Show only the tab names (double-click a tab, too).", "Control+F1", "hide ribbon toolbar"),
            Fullscreen => i("Full Screen", Icon::Fullscreen, "Fill the whole screen.", "", "window"),
            Theme(_) => i("Theme", Icon::Theme, "The colours of the app.", "", "dark light colors appearance"),
            Shortcuts => i("Keyboard Shortcuts", Icon::Keyboard, "Every key and what it does.", "F1", "keys help"),
            About => i("About PotatoSheet", Icon::Help, "Version and licence.", "", "version help"),
            Search => i("Search", Icon::Search, "Find any command by name.", "Alt+Q", "tell me help"),
        }
    }

    /// The label shown, where it depends on more than the command.
    pub fn label(self) -> String {
        match self {
            Cmd::CondFormat(kind) => {
                COND_KINDS.iter().find(|(k, _)| *k == kind).map_or("Conditional Formatting", |(_, l)| l).trim_end_matches('…').to_string()
            }
            Cmd::Theme(t) => format!("{} Theme", t.label().split(" (").next().unwrap_or("")),
            c => c.info().label.to_string(),
        }
    }

    /// Commands the title bar search offers.
    pub fn searchable() -> Vec<Cmd> {
        use Cmd::*;
        let mut all = vec![
            New, Open, Save, SaveAs, ExportValues, CloseBook, Options, Undo, Redo, Cut, Copy, Paste, ClearContents, SelectAll,
            FillDown, FillRight, AutoSum, Average, CountNumbers, Max, Min, Find, Replace, GoTo, SortAsc, SortDesc, CustomSort,
            Filter, ClearFilter, Reapply, RemoveDuplicates, TextToColumns, FlashFill, DataValidation, ClearValidation,
            CircleInvalid, NextInvalid, ManageRules, ClearRules, GoalSeek, PivotTable, RefreshAll, InsertSheet,
            DuplicateSheet, DeleteSheet, RenameSheet, HideSheet, CreateTable, InsertFunction, NameManager, DefineName,
            TracePrecedents, TraceDependents, RemoveArrows, ShowFormulas, ErrorOrigin, EvaluateFormula, CircularRefs,
            NewNote, DeleteNote, PrevNote, NextNote, ProtectSheet, ProtectWorkbook, LockCells, UnlockCells,
            HideFormulaCells, ShowFormulaCells, Snapshots, CompareLast, PrevChange, NextChange, ChangeReport, CloseCompare,
            Bold, Italic, Underline, Strike, FontBigger, FontSmaller, AlignLeft, AlignCenter, AlignRight, AlignTop,
            AlignMiddle, AlignBottom, WrapText, MergeCenter, MergeCells, Unmerge, IndentMore, IndentLess, Currency, Percent,
            Comma, MoreDecimals, FewerDecimals, ClearFormats, ClearAll, FormatPainter, FormatCells, InsertRows, InsertCols,
            DeleteRows, DeleteCols, ColumnWidth, RowHeight, AutoFitRow, HideCols, UnhideCols, FreezePanes, FreezeTopRow,
            FreezeFirstCol, InsertPicture, DeletePicture, BringToFront, SendToBack, ResetPictureSize, InsertChart, EditChart, RunScript,
            Gridlines, Headings, FormulaBarShown, ZoomIn, ZoomOut, Zoom100, ZoomSelection, FitColumn, ResetWidths, HideRows,
            UnhideRows, ToggleRibbon, Fullscreen, Shortcuts, About,
        ];
        all.extend(COND_KINDS.iter().map(|(k, _)| CondFormat(k)));
        all.extend(potatosheet::settings::Theme::ALL.iter().map(|&t| Cmd::Theme(t)));
        all
    }
}

/// A shortcut as this platform writes it. `Ctrl` is the command key
/// (Cmd on macOS); `Control` is the Control key everywhere.
pub fn keys_text(keys: &str) -> String {
    let keys = if cfg!(target_os = "macos") { keys.replace("Ctrl+", "Cmd+").replace("Alt+", "Option+") } else { keys.to_string() };
    keys.replace("Control+", "Ctrl+")
}

pub const ZOOM_RANGE: (f32, f32) = (0.25, 4.0);

impl PotatoApp {
    /// Can the command run now? (Disabled buttons are greyed out.)
    pub fn cmd_enabled(&self, cmd: Cmd) -> bool {
        let s = &self.state;
        match cmd {
            Cmd::Undo => s.can_undo(),
            Cmd::Redo => s.can_redo(),
            Cmd::ClearFilter | Cmd::Reapply => s.filter().is_some(),
            Cmd::RefreshAll => !s.pivots.is_empty(),
            Cmd::RemoveArrows => s.trace.is_some(),
            Cmd::DeleteNote => {
                let (c, r) = s.cursor();
                s.has_note(c, r)
            }
            Cmd::PrevChange | Cmd::NextChange | Cmd::ChangeReport | Cmd::CloseCompare => s.diff_view.is_some(),
            Cmd::DeleteSheet | Cmd::HideSheet => s.workbook.visible_sheet_names().len() > 1,
            Cmd::DeletePicture | Cmd::BringToFront | Cmd::SendToBack | Cmd::ResetPictureSize => self.picture_sel.is_some(),
            Cmd::EditChart => self.selected_chart().is_some(),
            Cmd::RunScript => cfg!(feature = "scripting"),
            Cmd::Unmerge => {
                let (c, r) = s.cursor();
                s.merge_at(c, r).is_some()
            }
            Cmd::ZoomIn => self.zoom < ZOOM_RANGE.1,
            Cmd::ZoomOut => self.zoom > ZOOM_RANGE.0,
            _ => true,
        }
    }

    /// On/off state of a toggle command; `None` for plain commands.
    pub fn cmd_checked(&self, cmd: Cmd) -> Option<bool> {
        let d = &self.state.settings.display;
        Some(match cmd {
            Cmd::Filter => self.state.filter().is_some(),
            Cmd::CircleInvalid => self.circle_invalid,
            Cmd::ShowFormulas => self.show_formulas,
            Cmd::Gridlines => d.show_gridlines,
            Cmd::Headings => self.show_headings,
            Cmd::FormulaBarShown => self.show_formula_bar,
            Cmd::ToggleRibbon => self.ribbon_collapsed,
            Cmd::ProtectSheet => self.state.sheet_protection().is_some(),
            Cmd::ProtectWorkbook => self.state.workbook_protected(),
            Cmd::Theme(t) => d.theme == t,
            Cmd::Bold => self.state.format_here().bold,
            Cmd::Italic => self.state.format_here().italic,
            Cmd::Underline => self.state.format_here().underline,
            Cmd::Strike => self.state.format_here().strike,
            Cmd::AlignLeft => self.state.format_here().h_align == HAlign::Left,
            Cmd::AlignCenter => self.state.format_here().h_align == HAlign::Center,
            Cmd::AlignRight => self.state.format_here().h_align == HAlign::Right,
            Cmd::AlignTop => self.state.format_here().v_align == VAlign::Top,
            Cmd::AlignMiddle => self.state.format_here().v_align == VAlign::Center,
            Cmd::AlignBottom => self.state.format_here().v_align == VAlign::Bottom,
            Cmd::WrapText => self.state.format_here().wrap,
            Cmd::MergeCenter => {
                let (c, r) = self.state.cursor();
                self.state.merge_at(c, r).is_some()
            }
            Cmd::FormatPainter => self.format_painter.is_some(),
            Cmd::FreezePanes => self.state.layout_here().freeze.is_some(),
            _ => return None,
        })
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        let z = (zoom * 100.0).round() / 100.0;
        self.zoom = z.clamp(ZOOM_RANGE.0, ZOOM_RANGE.1);
        self.scroll_to_cursor = true;
    }

    /// Insert a function into the formula being typed, or start one.
    pub fn insert_function_call(&mut self, name: &str) {
        if self.state.editing && self.state.edit_buffer.starts_with('=') {
            self.state.edit_buffer.push_str(name);
            self.state.edit_buffer.push('(');
            self.focus_inline = self.edit_kind != EditKind::Bar;
            self.focus_bar = self.edit_kind == EditKind::Bar;
            self.caret_to_end = true;
        } else {
            self.insert_template(&format!("={}(", name));
        }
    }

    /// Run a command from any button, menu or the search box.
    pub fn run(&mut self, cmd: Cmd, ctx: &egui::Context) {
        let (c, r) = self.state.cursor();
        match cmd {
            Cmd::FileMenu => {
                self.state.commit_edit();
                self.backstage = Some(BackPage::Home);
            }
            Cmd::New => self.request(Pending::New, ctx),
            Cmd::Open => self.request(Pending::Open, ctx),
            Cmd::Save => self.save(),
            Cmd::SaveAs => {
                self.state.commit_edit();
                self.open_file_dialog(FileMode::SaveAs);
            }
            Cmd::ExportValues => {
                self.state.commit_edit();
                self.open_file_dialog(FileMode::ExportValues);
            }
            Cmd::CloseBook => self.request(Pending::New, ctx),
            Cmd::Options => self.open_settings(),
            Cmd::Undo => self.state.undo(),
            Cmd::Redo => self.state.redo(),
            Cmd::Cut => self.cut(ctx),
            Cmd::Copy => self.copy(ctx),
            Cmd::Paste => self.paste(ctx),
            Cmd::ClearContents => self.state.clear_selection(),
            Cmd::SelectAll => self.state.select_all(),
            Cmd::FillDown => self.run_data(|s| s.fill_selection(FillDir::Down)),
            Cmd::FillRight => self.run_data(|s| s.fill_selection(FillDir::Right)),
            Cmd::AutoSum => self.insert_function("SUM"),
            Cmd::Average => self.insert_function("AVERAGE"),
            Cmd::CountNumbers => self.insert_function("COUNT"),
            Cmd::Max => self.insert_function("MAX"),
            Cmd::Min => self.insert_function("MIN"),
            Cmd::Find | Cmd::Replace => {
                self.state.commit_edit();
                let replace = cmd == Cmd::Replace;
                match self.extra.as_mut() {
                    Some(Extra::Find(f)) => {
                        f.replace_mode = replace;
                        f.focus = true;
                    }
                    _ => self.extra = Some(Extra::Find(FindDialog::new(&self.state, replace))),
                }
            }
            Cmd::GoTo => {
                if self.state.commit_edit() {
                    self.extra = Some(Extra::GoTo(GoToDialog::new(&self.state)));
                }
            }
            Cmd::SortAsc => self.run_data(|s| s.sort_by_cursor_column(false)),
            Cmd::SortDesc => self.run_data(|s| s.sort_by_cursor_column(true)),
            Cmd::CustomSort => self.open_data_dialog(|s| DataDialog::Sort(SortDialog::new(s))),
            Cmd::Filter => self.run_data(|s| s.toggle_filter()),
            Cmd::ClearFilter => self.run_data(|s| {
                s.clear_filters();
                Ok(())
            }),
            Cmd::Reapply => self.run_data(|s| {
                s.reapply_filter();
                Ok(())
            }),
            Cmd::RemoveDuplicates => self.open_data_dialog(|s| DataDialog::Dedupe(DedupeDialog::new(s))),
            Cmd::TextToColumns => self.open_data_dialog(|_| DataDialog::Split(SplitDialog::new())),
            Cmd::FlashFill => self.run_data(|s| s.flash_fill()),
            Cmd::DataValidation => self.open_data_dialog(|s| DataDialog::Validation(ValidationDialog::new(s))),
            Cmd::ClearValidation => self.run_data(|s| {
                s.clear_validation();
                Ok(())
            }),
            Cmd::CircleInvalid => {
                self.circle_invalid = !self.circle_invalid;
                self.invalid_cache = None;
            }
            Cmd::NextInvalid => {
                let cells = self.state.invalid_cells();
                let next = cells.iter().find(|&&(cc, rr)| (rr, cc) > (r, c)).or(cells.first()).copied();
                match next {
                    Some((cc, rr)) => {
                        self.state.select_cell(cc, rr);
                        self.scroll_to_cursor = true;
                    }
                    None => self.state.status_message = "No invalid data".into(),
                }
            }
            Cmd::CondFormat(kind) => self.open_data_dialog(|_| DataDialog::Format(FormatDialog::with_kind(kind))),
            Cmd::ManageRules => self.open_data_dialog(|_| DataDialog::Format(FormatDialog::new(true))),
            Cmd::ClearRules => self.run_data(|s| {
                s.clear_cond_formats();
                Ok(())
            }),
            Cmd::GoalSeek => self.open_data_dialog(|s| DataDialog::Goal(GoalDialog::new(s))),
            Cmd::PivotTable => self.open_data_dialog(|s| DataDialog::Pivot(PivotDialog::new(s))),
            Cmd::RefreshAll => {
                self.run_data(|s| s.refresh_pivots().map(|n| s.status_message = format!("Refreshed {} pivot table(s)", n)))
            }
            Cmd::Bold => self.toggle_format("Bold", |f| f.bold, |f, on| f.bold = on),
            Cmd::Italic => self.toggle_format("Italic", |f| f.italic, |f, on| f.italic = on),
            Cmd::Underline => self.toggle_format("Underline", |f| f.underline, |f, on| f.underline = on),
            Cmd::Strike => self.toggle_format("Strikethrough", |f| f.strike, |f, on| f.strike = on),
            Cmd::FontBigger | Cmd::FontSmaller => {
                let now = self.state.format_here().points();
                let size = if cmd == Cmd::FontBigger {
                    FONT_SIZES.iter().copied().find(|&s| s > now + 0.01).unwrap_or(409.0)
                } else {
                    FONT_SIZES.iter().rev().copied().find(|&s| s < now - 0.01).unwrap_or(1.0)
                };
                self.set_font_size(size, ctx);
            }
            Cmd::AlignLeft => self.toggle_align(HAlign::Left),
            Cmd::AlignCenter => self.toggle_align(HAlign::Center),
            Cmd::AlignRight => self.toggle_align(HAlign::Right),
            Cmd::AlignTop => self.format("Top align", |f| f.v_align = VAlign::Top),
            Cmd::AlignMiddle => self.format("Middle align", |f| f.v_align = VAlign::Center),
            Cmd::AlignBottom => self.format("Bottom align", |f| f.v_align = VAlign::Bottom),
            Cmd::WrapText => {
                let on = !self.state.format_here().wrap;
                self.format("Wrap text", move |f| f.wrap = on);
                self.fit_selected_rows(ctx);
            }
            Cmd::MergeCenter => {
                if self.state.merge_at(c, r).is_some() {
                    self.run_data(|s| s.unmerge_selection());
                } else {
                    self.run_data(|s| s.merge_selection(true));
                }
            }
            Cmd::MergeCells => self.run_data(|s| s.merge_selection(false)),
            Cmd::Unmerge => self.run_data(|s| s.unmerge_selection()),
            Cmd::IndentMore | Cmd::IndentLess => {
                let more = cmd == Cmd::IndentMore;
                self.format("Indent", move |f| {
                    f.indent = if more { (f.indent + 1).min(15) } else { f.indent.saturating_sub(1) };
                    if f.h_align != HAlign::Right {
                        f.h_align = if f.indent > 0 { HAlign::Left } else { f.h_align };
                    }
                });
            }
            Cmd::Currency => {
                let code = self.state.currency_format();
                self.run_data(|s| s.set_number_format(&code));
            }
            Cmd::Percent => self.run_data(|s| s.set_number_format("0%")),
            Cmd::Comma => self.run_data(|s| s.set_number_format("#,##0.00")),
            Cmd::MoreDecimals => self.run_data(|s| s.step_decimals(true)),
            Cmd::FewerDecimals => self.run_data(|s| s.step_decimals(false)),
            Cmd::ClearFormats => self.run_data(|s| s.clear_formats()),
            Cmd::ClearAll => self.run_data(|s| {
                s.clear_selection();
                s.clear_formats()
            }),
            Cmd::FormatPainter => {
                if self.format_painter.take().is_none() && self.state.commit_edit() {
                    self.format_painter = Some(self.state.style_here());
                    self.state.status_message = "Format Painter: select the cells to paint (Esc cancels)".into();
                }
            }
            Cmd::FormatCells => {
                if self.state.commit_edit() {
                    self.extra = Some(Extra::Cells(CellsDialog::new(&self.state)));
                }
            }
            Cmd::InsertRows => self.run_data(|s| s.insert_rows()),
            Cmd::InsertCols => self.run_data(|s| s.insert_cols()),
            Cmd::DeleteRows => self.run_data(|s| s.delete_rows()),
            Cmd::DeleteCols => self.run_data(|s| s.delete_cols()),
            Cmd::ColumnWidth => {
                if self.state.commit_edit() {
                    let w = self.col_width_at_100(c);
                    self.extra = Some(Extra::Size(SizeDialog::new(true, w)));
                }
            }
            Cmd::RowHeight => {
                if self.state.commit_edit() {
                    let h = self.state.layout_here().row_heights.get(&r).copied().unwrap_or(self.row_h_at_100());
                    self.extra = Some(Extra::Size(SizeDialog::new(false, h)));
                }
            }
            Cmd::AutoFitRow => {
                if self.state.commit_edit() {
                    let rows: Vec<u32> = self.state.selected_rows().collect();
                    let painter = ctx.layer_painter(egui::LayerId::background());
                    self.autofit_rows(rows, &painter);
                }
            }
            Cmd::HideCols => self.run_data(|s| s.hide_cols(true)),
            Cmd::UnhideCols => self.run_data(|s| s.hide_cols(false)),
            Cmd::FreezePanes => {
                if self.state.layout_here().freeze.is_some() {
                    self.run_data(|s| s.freeze_panes(None));
                } else if (c, r) == (0, 0) {
                    self.state.status_message = "Select the cell just below and right of what should stay in view".into();
                } else {
                    self.run_data(|s| s.freeze_panes(Some((c, r))));
                }
            }
            Cmd::FreezeTopRow => self.run_data(|s| s.freeze_panes(Some((0, 1)))),
            Cmd::FreezeFirstCol => self.run_data(|s| s.freeze_panes(Some((1, 0)))),
            Cmd::InsertPicture => {
                if self.state.commit_edit() {
                    let dir = pictures_dir();
                    self.start_picker(FileMode::Picture, None, dir, String::new());
                }
            }
            Cmd::DeletePicture => {
                if let Some(i) = self.picture_sel.take() {
                    self.run_data(|s| s.delete_picture(i));
                }
            }
            Cmd::BringToFront | Cmd::SendToBack => {
                if let Some(i) = self.picture_sel {
                    match self.state.reorder_picture(i, cmd == Cmd::BringToFront) {
                        Ok(n) => self.picture_sel = Some(n),
                        Err(e) => self.state.status_message = e,
                    }
                }
            }
            Cmd::ResetPictureSize => {
                if let Some(i) = self.picture_sel
                    && let Some(mut pic) = self.state.layout_here().pictures.get(i).cloned()
                {
                    let size = if pic.is_chart() {
                        Some(potatosheet::model::Picture::chart("", Default::default(), (0, 0)).size)
                    } else {
                        pic.kind.dimensions(&pic.data).map(|(w, h)| (w as f32, h as f32))
                    };
                    if let Some(size) = size {
                        pic.size = size;
                        self.run_data(|s| s.update_picture(i, pic));
                    }
                }
            }
            Cmd::InsertChart => self.open_data_dialog(|s| DataDialog::Chart(super::charts::ChartDialog::insert(s))),
            Cmd::RunScript => self.open_data_dialog(|_| DataDialog::Script(super::script_dialog::ScriptDialog::new())),
            Cmd::EditChart => {
                if let Some(i) = self.selected_chart()
                    && let Some(d) = super::charts::ChartDialog::edit(&self.state, i)
                {
                    self.open_data_dialog(|_| DataDialog::Chart(d));
                }
            }
            Cmd::InsertSheet => {
                self.state.commit_edit();
                self.state.add_sheet();
            }
            Cmd::DuplicateSheet => {
                let name = self.state.sheet_name.clone();
                self.run_data(|s| s.duplicate_sheet(&name, None).map(|_| ()));
            }
            Cmd::DeleteSheet => {
                self.state.commit_edit();
                self.confirm_delete = Some(self.state.sheet_name.clone());
            }
            Cmd::RenameSheet => {
                self.state.commit_edit();
                let name = self.state.sheet_name.clone();
                self.rename = Some(Rename { sheet: name.clone(), text: name, focus: true });
            }
            Cmd::HideSheet => {
                let name = self.state.sheet_name.clone();
                self.run_data(|s| s.hide_sheet(&name));
            }
            Cmd::CreateTable => {
                if self.state.commit_edit() {
                    // One cell selected: take the data around it, as Excel does.
                    self.state.select_current_region();
                    self.extra = Some(Extra::Table(TableDialog::new(&self.state)));
                }
            }
            Cmd::InsertFunction => self.extra = Some(Extra::Function(FunctionDialog::new())),
            Cmd::NameManager => {
                if self.state.commit_edit() {
                    self.extra = Some(Extra::Names(NameDialog::new(&self.state, false)));
                }
            }
            Cmd::DefineName => {
                if self.state.commit_edit() {
                    self.extra = Some(Extra::Names(NameDialog::new(&self.state, true)));
                }
            }
            Cmd::TracePrecedents => self.run_data(|s| s.trace_precedents()),
            Cmd::TraceDependents => self.run_data(|s| s.trace_dependents()),
            Cmd::RemoveArrows => self.state.clear_trace(),
            Cmd::ShowFormulas => self.show_formulas = !self.show_formulas,
            Cmd::ErrorOrigin => self.run_data(|s| s.explain_error(true)),
            Cmd::EvaluateFormula => {
                if self.state.commit_edit() {
                    match self.state.start_evaluation() {
                        Ok(()) => self.review_dialog = Some(ReviewDialog::Evaluate),
                        Err(e) => self.state.status_message = e,
                    }
                }
            }
            Cmd::CircularRefs => self.run_data(|s| s.next_circular()),
            Cmd::NewNote => self.open_review_dialog(|s| ReviewDialog::Note(NoteDialog::new(s))),
            Cmd::DeleteNote => self.run_data(|s| s.set_note(c, r, "")),
            Cmd::PrevNote => self.run_data(|s| s.next_note(true)),
            Cmd::NextNote => self.run_data(|s| s.next_note(false)),
            Cmd::ProtectSheet => {
                if self.state.sheet_protection().is_none() {
                    self.open_review_dialog(|_| ReviewDialog::Protect(ProtectDialog::new()));
                } else if self.state.sheet_needs_password() {
                    self.open_review_dialog(|_| ReviewDialog::Password(PasswordDialog::new(PasswordAction::UnprotectSheet)));
                } else {
                    self.run_data(|s| s.unprotect_sheet(""));
                }
            }
            Cmd::ProtectWorkbook => {
                if !self.state.workbook_protected() {
                    self.open_review_dialog(|_| ReviewDialog::Password(PasswordDialog::new(PasswordAction::ProtectBook)));
                } else if self.state.workbook_needs_password() {
                    self.open_review_dialog(|_| ReviewDialog::Password(PasswordDialog::new(PasswordAction::UnprotectBook)));
                } else {
                    self.run_data(|s| s.unprotect_workbook(""));
                }
            }
            Cmd::LockCells => self.run_data(|s| s.set_locked(true)),
            Cmd::UnlockCells => self.run_data(|s| s.set_locked(false)),
            Cmd::HideFormulaCells => self.run_data(|s| s.set_formulas_hidden(true)),
            Cmd::ShowFormulaCells => self.run_data(|s| s.set_formulas_hidden(false)),
            Cmd::Snapshots => self.open_review_dialog(|_| ReviewDialog::Snapshots(SnapshotDialog::new())),
            Cmd::CompareLast => self.run_data(|s| s.compare_with_snapshot("")),
            Cmd::PrevChange => self.run_data(|s| s.diff_step(-1)),
            Cmd::NextChange => self.run_data(|s| s.diff_step(1)),
            Cmd::ChangeReport => self.run_data(|s| s.diff_report()),
            Cmd::CloseCompare => self.state.close_diff(),
            Cmd::Gridlines => {
                let on = !self.state.settings.display.show_gridlines;
                self.update_settings(|s| s.display.show_gridlines = on);
            }
            Cmd::Headings => self.show_headings = !self.show_headings,
            Cmd::FormulaBarShown => self.show_formula_bar = !self.show_formula_bar,
            Cmd::ZoomIn => self.set_zoom(zoom_step(self.zoom, true)),
            Cmd::ZoomOut => self.set_zoom(zoom_step(self.zoom, false)),
            Cmd::Zoom100 => self.set_zoom(1.0),
            Cmd::ZoomSelection => self.zoom_to_selection(),
            Cmd::FitColumn => {
                let painter = ctx.layer_painter(egui::LayerId::background());
                self.autofit(c, &painter);
            }
            Cmd::ResetWidths => self.run_data(|s| {
                let mut layout = s.layout_here();
                layout.col_widths.clear();
                layout.default_col_width = None;
                s.set_layout(layout)
            }),
            Cmd::HideRows => self.state.set_rows_hidden(true),
            Cmd::UnhideRows => self.state.set_rows_hidden(false),
            Cmd::ToggleRibbon => self.ribbon_collapsed = !self.ribbon_collapsed,
            Cmd::Fullscreen => {
                let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!full));
            }
            Cmd::Theme(t) => self.update_settings(|s| s.display.theme = t),
            Cmd::Shortcuts => self.extra = Some(Extra::Shortcuts),
            Cmd::About => self.extra = Some(Extra::About),
            Cmd::Search => self.search.focus = true,
        }
        self.scroll_to_cursor = true;
    }

    /// Change the selection's format as one undo step.
    pub fn format(&mut self, what: &str, change: impl Fn(&mut CellFormat)) {
        if self.state.commit_edit()
            && let Err(e) = self.state.update_format(what, change)
        {
            self.state.status_message = e;
        }
    }

    /// Turn a font setting on (or off, when the active cell has it).
    fn toggle_format(&mut self, what: &str, get: fn(&CellFormat) -> bool, set: fn(&mut CellFormat, bool)) {
        let on = !get(self.state.format_here());
        self.format(what, move |f| set(f, on));
    }

    fn toggle_align(&mut self, h: HAlign) {
        let to = if self.state.format_here().h_align == h { HAlign::General } else { h };
        self.format("Alignment", move |f| f.h_align = to);
    }

    /// Set the font size (points) and make rows tall enough for it.
    pub fn set_font_size(&mut self, points: f32, ctx: &egui::Context) {
        let tenths = (points * 10.0).round().clamp(10.0, 4090.0) as u16;
        self.format("Font size", move |f| f.font_size = (tenths != 110).then_some(tenths));
        self.fit_selected_rows(ctx);
    }

    /// Rows of the selection sized to their text (not for whole columns).
    pub fn fit_selected_rows(&mut self, ctx: &egui::Context) {
        let ((_, r0), (_, r1)) = self.state.selection();
        if r1 - r0 < 2000 {
            let painter = ctx.layer_painter(egui::LayerId::background());
            self.autofit_rows(r0..=r1, &painter);
        }
    }

    /// Fit the selection in the grid, as Excel's Zoom to Selection does.
    fn zoom_to_selection(&mut self) {
        let ((c0, r0), (c1, r1)) = self.state.selection();
        if c1 == MAX_COL || r1 == MAX_ROW {
            self.state.status_message = "Select a block of cells to zoom to".into();
            return;
        }
        let width: f32 = (c0..=c1).map(|c| self.col_width_at_100(c)).sum();
        let rows = (r0..=r1).filter(|&r| !self.state.row_hidden(r)).count().max(1) as f32;
        let height = rows * self.row_h_at_100();
        let avail = self.grid_size;
        if avail.x <= 0.0 || avail.y <= 0.0 {
            return;
        }
        self.set_zoom((avail.x / width).min(avail.y / height).min(ZOOM_RANGE.1));
    }
}

/// Font sizes offered, in points (Excel's list).
pub const FONT_SIZES: [f32; 16] = [8.0, 9.0, 10.0, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0, 28.0, 36.0, 48.0, 72.0];

/// Where Insert ▸ Pictures starts: the Pictures folder if there is one.
fn pictures_dir() -> std::path::PathBuf {
    let home = super::home_dir();
    let pics = home.join("Pictures");
    if pics.is_dir() { pics } else { home }
}

/// The next zoom level up or down, on Excel's steps.
pub fn zoom_step(zoom: f32, up: bool) -> f32 {
    const STEPS: [f32; 12] = [0.25, 0.33, 0.5, 0.67, 0.75, 0.85, 1.0, 1.15, 1.25, 1.5, 2.0, 4.0];
    if up {
        STEPS.iter().copied().find(|&s| s > zoom + 0.001).unwrap_or(ZOOM_RANGE.1)
    } else {
        STEPS.iter().rev().copied().find(|&s| s < zoom - 0.001).unwrap_or(ZOOM_RANGE.0)
    }
}

/// Does `cmd` match every word of the search text?
pub fn matches(cmd: Cmd, query: &str) -> bool {
    let info = cmd.info();
    let hay = format!("{} {} {}", cmd.label(), info.words, info.tip).to_lowercase();
    query.split_whitespace().all(|w| hay.contains(&w.to_lowercase()))
}
