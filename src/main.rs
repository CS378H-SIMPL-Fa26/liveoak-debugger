use std::fs::File;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use liveoak_debugger::debug_info::DebugInfo;
use liveoak_debugger::elf::Executable;
use liveoak_debugger::engine::Engine;
use liveoak_debugger::frontend::{run_batch, run_repl};
use liveoak_debugger::process::ptrace::PtraceProcess;

/// Source-level debugger for LiveOak binaries.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Executable to debug.
    binary: PathBuf,

    /// Read a command script instead of starting the interactive prompt.
    #[arg(long, value_name = "SCRIPT")]
    batch: Option<PathBuf>,
}

/// Reads the executable's debug information, then launches it stopped before its
/// first instruction, as the engine expects, so breakpoints can be set before
/// `run`.
fn launch(binary: &Path) -> Result<Engine<PtraceProcess>, String> {
    let executable =
        Executable::load(binary).map_err(|error| format!("{}: {error}", binary.display()))?;
    let debug = DebugInfo::from_executable(&executable)
        .map_err(|error| format!("{}: malformed debug information: {error}", binary.display()))?;
    let process = PtraceProcess::launch(binary)
        .map_err(|error| format!("cannot launch {}: {error}", binary.display()))?;
    Ok(Engine::new(process, debug))
}

fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let mut out = io::stdout();
    if let Some(script) = args.batch {
        let input =
            File::open(&script).map_err(|error| format!("{}: {error}", script.display()))?;
        let mut engine = launch(&args.binary)?;
        run_batch(BufReader::new(input), &mut engine, &mut out)
            .map_err(|error| format!("{}:{error}", script.display()))?;
    } else {
        let mut editor = rustyline::DefaultEditor::new()?;
        let mut engine = launch(&args.binary)?;
        run_repl(&mut editor, &mut engine, &mut out, &mut io::stderr())?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
