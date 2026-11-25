//! Source-level debugger for native LiveOak binaries built with `-g`.
//!
//! The library holds the debugger engine; the `liveoak_debugger` binary is a
//! thin front end that drives it either interactively or from a command script.

pub mod arch;
pub mod breakpoints;
pub mod command;
pub mod debug_info;
pub mod elf;
pub mod engine;
mod frame;
pub mod frontend;
pub mod globals;
mod inspection;
pub mod line_table;
pub mod parser;
pub mod process;
pub mod subprograms;
pub mod transcript;
pub mod types;
pub mod unit;
