//! Grid/storage engine: sheets, cell inputs, the dependency graph and the
//! recalculating workbook. All edits go through [`Workbook`].

pub mod address;
pub mod cell;
pub mod columns;
pub mod chart;
pub mod deps;
pub mod fasthash;
pub mod kept;
pub mod layout;
pub mod names;
pub mod protection;
pub mod rules;
pub mod sheet;
pub mod workbook;

pub use address::{cell_name, col_label, MAX_COL, MAX_ROW};
pub use cell::{CellInput, Formula, ParseRules};
pub use layout::{CellFormat, FmtKey, Picture, SheetLayout};
pub use names::{validate_name, NameInfo, TableInfo};
pub use sheet::{Sheet, Visibility};
pub use workbook::Workbook;
