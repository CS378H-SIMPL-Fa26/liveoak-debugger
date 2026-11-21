//! The debugger engine that both front ends drive.

use crate::command::Command;
use crate::process::{Process, Result, Stop};
use crate::transcript::Event;
use nix::errno::Errno;

/// Executes commands against one debuggee.
pub struct Engine<P: Process> {
    process: P,
    exited: bool,
}

impl<P: Process> Engine<P> {
    /// Takes a debuggee that has been launched and is stopped before its
    /// first instruction, so breakpoints can be set before `run`.
    pub fn new(process: P) -> Self {
        Self {
            process,
            exited: false,
        }
    }

    /// Executes one command and returns what it reports, in order.
    pub fn execute(&mut self, command: &Command) -> Result<Vec<Event>> {
        match command {
            Command::StepInstruction => self.step_instruction(),
            _ => Err(Errno::ENOSYS),
        }
    }

    fn step_instruction(&mut self) -> Result<Vec<Event>> {
        if self.exited {
            return Err(Errno::ESRCH);
        }

        self.process.step()?;
        let event = match self.process.wait()? {
            Stop::Trapped => Event::StoppedAtInstruction(self.process.regs()?.rip),
            Stop::Signaled(signal) => Event::StoppedBySignal(signal),
            Stop::Exited(code) => {
                self.exited = true;
                Event::Exited(code)
            }
            Stop::Killed(signal) => {
                self.exited = true;
                Event::Killed(signal)
            }
        };
        Ok(vec![event])
    }
}
