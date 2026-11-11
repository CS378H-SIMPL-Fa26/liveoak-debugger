use std::path::PathBuf;

use clap::Parser;

/// Source-level debugger for LiveOak binaries.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Executable to debug.
    binary: PathBuf,

    /// Run the commands in this script and print a transcript instead of
    /// starting the interactive prompt.
    #[arg(long, value_name = "SCRIPT")]
    batch: Option<PathBuf>,
}

fn main() {
    let _args = Args::parse();
}
