//! Input and output only: shared dispatch, fail-fast batch mode, and the REPL.

pub mod parser;

use std::fmt::Display;
use std::io::{self, BufRead, Write};

use rustyline::{DefaultEditor, error::ReadlineError};

use crate::command::Command;
use crate::engine::{self, Engine};
use crate::process::Process;
use crate::transcript::{Event, write_event};
use parser::parse_command;

pub const PROMPT: &str = "liveoak> ";
pub const HELP: &str = "Commands:
  run                         Begin execution
  continue                    Resume execution
  break <function|file:line|*address>
                              Set a breakpoint
  delete <n>                  Remove a breakpoint or watchpoint
  stepi | step | next         Step an instruction, into a line, or over a line
  backtrace                   Show LO frames
  info locals                 Show local values
  print <expr>                Print a typed value
  x/1dw <expr>                Examine a signed 32-bit integer
  set var <lvalue> = <value>  Write a value
  watch <expr>                Set a hardware watchpoint
  help                        Show this help
  quit | exit                 Leave the debugger
Expressions: name, obj.field, $register,
             *(int*)address, *(int*)((char*)base + offset)
Values (set var): integer, true, false
Blank lines and full-line # comments are ignored.
";

/// The only debugger operation the frontends need. An engine or test double
/// can implement this without exposing memory, ptrace, or execution policy.
pub trait Executor {
    type Error: Display;
    fn execute(&mut self, command: &Command) -> Result<Vec<Event>, Self::Error>;
}

impl<P: Process> Executor for Engine<P> {
    type Error = engine::Error;
    fn execute(&mut self, command: &Command) -> Result<Vec<Event>, Self::Error> {
        Engine::execute(self, command)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Input(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Continue,
    Quit,
}

/// Parse and execute one line, emitting only engine events (or explicit help).
/// Syntax/engine errors are data returned to the mode-specific error policy.
pub fn execute_line(
    line: &str,
    executor: &mut impl Executor,
    out: &mut impl Write,
) -> Result<Action, Error> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return Ok(Action::Continue);
    }
    match line {
        "quit" | "exit" => return Ok(Action::Quit),
        "help" => {
            out.write_all(HELP.as_bytes())?;
            return Ok(Action::Continue);
        }
        _ => {}
    }
    let command = parse_command(line).map_err(|e| Error::Input(e.to_string()))?;
    let events = executor
        .execute(&command)
        .map_err(|e| Error::Input(e.to_string()))?;
    for event in &events {
        write_event(out, event)?;
    }
    Ok(Action::Continue)
}

#[derive(Debug, thiserror::Error)]
#[error("line {line}: {source}")]
pub struct BatchError {
    pub line: usize,
    #[source]
    pub source: Error,
}

/// Run a script without prompts, banners, or command echo. Stop at the first
/// error. The caller reports it to stderr, optionally prefixing the script path.
pub fn run_batch(
    input: impl BufRead,
    executor: &mut impl Executor,
    out: &mut impl Write,
) -> Result<(), BatchError> {
    let mut last_line = 1;
    for (index, line) in input.lines().enumerate() {
        last_line = index + 1;
        let result = line
            .map_err(Error::Io)
            .and_then(|line| execute_line(&line, executor, out));
        match result {
            Ok(Action::Quit) => break,
            Ok(Action::Continue) => {}
            Err(source) => {
                return Err(BatchError {
                    line: index + 1,
                    source,
                });
            }
        }
    }
    out.flush().map_err(|source| BatchError {
        line: last_line,
        source: Error::Io(source),
    })
}

/// Input abstraction makes the actual REPL loop testable without a live tty.
pub trait LineReader {
    fn read_line(&mut self, prompt: &str) -> Result<String, ReadlineError>;
}

impl LineReader for DefaultEditor {
    fn read_line(&mut self, prompt: &str) -> Result<String, ReadlineError> {
        let line = self.readline(prompt)?;
        if !line.trim().is_empty() {
            self.add_history_entry(line.as_str())?;
        }
        Ok(line)
    }
}

/// REPL errors return to the prompt; EOF/quit exits; Ctrl-C cancels input.
/// Ctrl-C during backend execution is the backend's responsibility.
pub fn run_repl(
    reader: &mut impl LineReader,
    executor: &mut impl Executor,
    out: &mut impl Write,
    diagnostics: &mut impl Write,
) -> io::Result<()> {
    loop {
        out.flush()?;
        diagnostics.flush()?;
        match reader.read_line(PROMPT) {
            Ok(line) => match execute_line(&line, executor, out) {
                Ok(Action::Quit) => return Ok(()),
                Ok(Action::Continue) => {}
                Err(Error::Input(message)) => writeln!(diagnostics, "error: {message}")?,
                Err(Error::Io(error)) => return Err(error),
            },
            Err(ReadlineError::Interrupted) => writeln!(out)?,
            Err(ReadlineError::Eof) => return Ok(()),
            Err(error) => return Err(io::Error::other(error)),
        }
    }
}
