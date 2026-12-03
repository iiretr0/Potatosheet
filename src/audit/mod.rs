//! Auditing and review: tracing what a formula reads and what reads it,
//! finding where an error comes from, evaluating a formula step by step,
//! and comparing workbooks (snapshots and diffs).
//!
//! Like `crate::tools`, everything here reads a `Workbook` and returns
//! results; nothing changes the workbook.

pub mod diff;
pub mod snapshot;
pub mod step;
pub mod trace;
