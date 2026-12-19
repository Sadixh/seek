//! Seek's search engine: text folding, matching, query language, ranking,
//! calculator, settings, history, and the file index.
//!
//! Platform-specific parts (directory scanning and change notification) are
//! Windows-only; everything else is portable and unit-tested.

#![forbid(unsafe_op_in_unsafe_fn)]

pub mod art;
pub mod calc;
pub mod content;
pub mod crc;
pub mod engine;
pub mod fold;
pub mod hotkey;
pub mod i18n;
pub mod index;
pub mod matcher;
pub mod protect;
pub mod query;
pub mod results;
#[cfg(windows)]
pub mod scan;
pub mod settings;
pub mod time;
pub mod trace;
pub mod usage;
#[cfg(windows)]
pub mod watch;
pub mod websearch;
pub mod winsettings;
