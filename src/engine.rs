//! The debugger engine that both front ends drive.

use nix::errno::Errno;

use crate::command::Command;
use crate::line_table::LineTable;
use crate::process::{Process, Stop};
use crate::transcript::{Event, SourceLoc};

/// Why a command failed.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("the program is not being run")]
    NotRunning,
    #[error("no line information for address {0:#x}")]
    NoLineInfo(u64),
    #[error("this debugger has already started the program")]
    AlreadyStarted,
    #[error("not implemented yet")]
    Unimplemented,
    #[error(transparent)]
    Process(#[from] Errno),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Where the debuggee is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Launched and stopped before its first instruction.
    Loaded,
    /// Started by `run` and stopped since.
    Running,
    /// Exited or killed.
    Exited,
}

/// Whether a source step enters calls (`step`) or runs them to completion
/// (`next`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepKind {
    Into,
    Over,
}

/// Where a source step began.
struct Origin {
    /// The line it was on; `None` outside the program's source.
    line: Option<SourceLoc>,
    /// Its frame's base pointer. LiveOak debug builds keep `rbp` as the frame
    /// pointer and begin statements only once it is set up, so at a statement
    /// it identifies the frame.
    frame: u64,
}

impl Origin {
    /// Whether a step that has reached the statement `here`, in the frame
    /// whose base pointer is `frame`, ends there: on another line or in
    /// another frame, except that `next` runs deeper frames to completion.
    fn stops_at(&self, kind: StepKind, here: &SourceLoc, frame: u64) -> bool {
        // The stack grows toward lower addresses.
        let deeper = frame < self.frame;
        if kind == StepKind::Over && self.line.is_some() && deeper {
            return false;
        }
        self.line.as_ref() != Some(here) || frame != self.frame
    }
}

/// Executes commands against one debuggee.
pub struct Engine<P: Process> {
    process: P,
    lines: LineTable,
    state: State,
}

impl<P: Process> Engine<P> {
    /// Takes a debuggee that has been launched and is stopped before its
    /// first instruction, so breakpoints can be set before `run`, and the
    /// line table of its executable.
    pub fn new(process: P, lines: LineTable) -> Self {
        Self {
            process,
            lines,
            state: State::Loaded,
        }
    }

    /// Executes one command and returns what it reports, in order.
    pub fn execute(&mut self, command: &Command) -> Result<Vec<Event>> {
        match command {
            Command::StepInstruction => Ok(vec![self.step_instruction()?]),
            Command::Step => Ok(vec![self.step_source(StepKind::Into)?]),
            Command::Next => Ok(vec![self.step_source(StepKind::Over)?]),
            Command::Run => {
                self.require_loaded()?;
                Ok(vec![self.resume()?])
            }
            Command::Continue => {
                self.require_running()?;
                Ok(vec![self.resume()?])
            }
            _ => Err(Error::Unimplemented),
        }
    }

    /// Lets the debuggee run until its next stop.
    fn resume(&mut self) -> Result<Event> {
        self.process.cont()?;
        self.state = State::Running;
        let stop = self.process.wait()?;
        self.report(stop)
    }

    /// `run` starts the debuggee once.
    fn require_loaded(&self) -> Result<()> {
        match self.state {
            State::Loaded => Ok(()),
            State::Running | State::Exited => Err(Error::AlreadyStarted),
        }
    }

    /// Every other resume needs a debuggee that `run` started and that has
    /// not ended.
    fn require_running(&self) -> Result<()> {
        match self.state {
            State::Running => Ok(()),
            State::Loaded | State::Exited => Err(Error::NotRunning),
        }
    }

    fn step_instruction(&mut self) -> Result<Event> {
        self.require_running()?;
        self.process.step()?;
        let stop = self.process.wait()?;
        self.report(stop)
    }

    fn step_source(&mut self, kind: StepKind) -> Result<Event> {
        self.require_running()?;
        let start = self.process.regs()?;
        let origin = Origin {
            line: self
                .lines
                .find(start.rip)
                .filter(|loc| loc.file.ends_with(".lo")),
            frame: start.rbp,
        };
        loop {
            self.process.step()?;
            let stop = self.process.wait()?;
            if stop != Stop::Trapped {
                return self.report(stop);
            }
            let current = self.process.regs()?;
            if let Some(here) = self.lines.statement_at(current.rip)
                && origin.stops_at(kind, &here, current.rbp)
            {
                return Ok(Event::Stopped(here));
            }
        }
    }

    /// The transcript event for where the debuggee stopped.
    fn report(&mut self, stop: Stop) -> Result<Event> {
        Ok(match stop {
            // No breakpoints or watchpoints exist yet, so a trap is always
            // the end of a single step.
            Stop::Trapped => {
                let pc = self.process.regs()?.rip;
                Event::Stopped(self.lines.find(pc).ok_or(Error::NoLineInfo(pc))?)
            }
            Stop::Signaled(signal) => Event::StoppedBySignal(signal),
            Stop::Exited(code) => {
                self.state = State::Exited;
                Event::Exited(code)
            }
            Stop::Killed(signal) => {
                self.state = State::Exited;
                Event::Killed(signal)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::io::Cursor;

    use nix::sys::signal::Signal;

    use super::*;
    use crate::frontend::run_batch;
    use crate::process::{self, Regs};
    use crate::transcript::SourceLoc;

    /// A debuggee that reaches the next scripted stop on every resume, with
    /// the instruction pointer given alongside it.
    struct Scripted {
        stops: VecDeque<(Stop, u64)>,
        rip: u64,
    }

    impl Process for Scripted {
        fn read_mem(&mut self, _: u64, _: &mut [u8]) -> process::Result<()> {
            unreachable!()
        }

        fn write_mem(&mut self, _: u64, _: &[u8]) -> process::Result<()> {
            unreachable!()
        }

        fn regs(&mut self) -> process::Result<Regs> {
            Ok(Regs {
                rip: self.rip,
                ..Regs::default()
            })
        }

        fn set_regs(&mut self, _: &Regs) -> process::Result<()> {
            unreachable!()
        }

        fn debug_reg(&mut self, _: usize) -> process::Result<u64> {
            unreachable!()
        }

        fn set_debug_reg(&mut self, _: usize, _: u64) -> process::Result<()> {
            unreachable!()
        }

        fn cont(&mut self) -> process::Result<()> {
            unreachable!()
        }

        fn step(&mut self) -> process::Result<()> {
            Ok(())
        }

        fn wait(&mut self) -> process::Result<Stop> {
            let (stop, rip) = self.stops.pop_front().expect("resumed past the script");
            self.rip = rip;
            Ok(stop)
        }
    }

    fn loc(line: u32) -> SourceLoc {
        SourceLoc {
            file: "a.lo".into(),
            line,
        }
    }

    /// An engine whose debuggee is being run, stopped at line 2.
    fn running(stops: impl IntoIterator<Item = (Stop, u64)>) -> Engine<Scripted> {
        let lines = [(0x1000..0x1004, loc(2)), (0x1004..0x1010, loc(3))];
        let process = Scripted {
            stops: stops.into_iter().collect(),
            rip: 0x1000,
        };
        Engine {
            state: State::Running,
            ..Engine::new(process, lines.into_iter().collect())
        }
    }

    fn transcript(engine: &mut Engine<Scripted>, script: &str) -> String {
        let mut output = Vec::new();
        run_batch(Cursor::new(script), engine, &mut output).unwrap();
        String::from_utf8(output).unwrap()
    }

    #[test]
    fn stepi_before_run_is_refused() {
        let mut engine = running([]);
        engine.state = State::Loaded;
        assert_eq!(
            engine.execute(&Command::StepInstruction),
            Err(Error::NotRunning)
        );
    }

    #[test]
    fn stepi_reports_the_line_of_each_new_instruction() {
        let mut engine = running([
            (Stop::Trapped, 0x1002),
            (Stop::Trapped, 0x1004),
            (Stop::Trapped, 0x100c),
        ]);
        assert_eq!(
            transcript(&mut engine, "stepi\nstepi\nstepi\n"),
            "Stopped: a.lo:2\nStopped: a.lo:3\nStopped: a.lo:3\n"
        );
    }

    #[test]
    fn stepi_reports_signals_and_termination_then_refuses_to_resume() {
        for (end, last) in [
            (Stop::Exited(42), "Debuggee exited with code 42\n"),
            (
                Stop::Killed(Signal::SIGILL),
                "Debuggee terminated by signal SIGILL\n",
            ),
        ] {
            let mut engine = running([(Stop::Signaled(Signal::SIGILL), 0x1002), (end, 0)]);
            assert_eq!(
                transcript(&mut engine, "stepi\nstepi\n"),
                format!("Stopped by signal SIGILL\n{last}")
            );
            assert_eq!(
                engine.execute(&Command::StepInstruction),
                Err(Error::NotRunning)
            );
        }
    }

    #[test]
    fn stepi_outside_the_line_table_is_an_error() {
        let mut engine = running([(Stop::Trapped, 0x2000)]);
        assert_eq!(
            engine.execute(&Command::StepInstruction),
            Err(Error::NoLineInfo(0x2000))
        );
    }
}
