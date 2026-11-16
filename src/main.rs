use std::fs::File;
use std::io::{self, BufReader};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use liveoak_debugger::command::Command;
use liveoak_debugger::engine::Engine;
use liveoak_debugger::frontend::{Executor, run_batch, run_repl};
use liveoak_debugger::process::ptrace::PtraceProcess;
use liveoak_debugger::transcript::Event;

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

/// Delay launch until the first engine command, so frontend help and input
/// validation remain usable even when live debugging is unavailable.
struct Session {
    program: PathBuf,
    engine: Option<Engine<PtraceProcess>>,
}

impl Executor for Session {
    type Error = String;

    fn execute(&mut self, command: &Command) -> Result<Vec<Event>, Self::Error> {
        if self.engine.is_none() {
            let process = PtraceProcess::launch(&self.program).map_err(|error| {
                if error == nix::errno::Errno::ENOSYS {
                    "live process backend is not implemented yet".to_owned()
                } else {
                    format!("cannot launch {}: {error}", self.program.display())
                }
            })?;
            self.engine = Some(Engine::new(process));
        }
        self.engine
            .as_mut()
            .unwrap()
            .execute(command)
            .map_err(|error| {
                if error == nix::errno::Errno::ENOSYS {
                    "debugger engine execution is not implemented yet".to_owned()
                } else {
                    error.to_string()
                }
            })
    }
}

fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let mut session = Session {
        program: args.binary,
        engine: None,
    };
    let mut out = io::stdout();
    if let Some(script) = args.batch {
        let input =
            File::open(&script).map_err(|error| format!("{}: {error}", script.display()))?;
        run_batch(BufReader::new(input), &mut session, &mut out)
            .map_err(|error| format!("{}:{error}", script.display()))?;
    } else {
        let mut editor = rustyline::DefaultEditor::new()?;
        run_repl(&mut editor, &mut session, &mut out, &mut io::stderr())?;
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
