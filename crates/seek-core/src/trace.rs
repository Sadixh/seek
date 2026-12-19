//! Optional lifecycle trace for diagnosing indexing (`SEEK_TRACE=1`).
//!
//! The engine reports counts, sizes and durations here: never queries, file
//! names or paths. Nothing is formatted unless the application installed a
//! sink.

use std::sync::OnceLock;

static SINK: OnceLock<fn(&str)> = OnceLock::new();

/// Installs the function that receives trace lines (first call wins).
pub fn set_sink(f: fn(&str)) {
    let _ = SINK.set(f);
}

/// Sends one line to the sink, if there is one.
pub fn event(args: std::fmt::Arguments<'_>) {
    if let Some(f) = SINK.get() {
        f(&args.to_string());
    }
}
