//! The debugger engine that both front ends drive.

use crate::command::Command;
use crate::process::{Process, Result};
use crate::transcript::Event;

/// Executes commands against one debuggee.
pub struct Engine<P: Process> {
    #[expect(dead_code, reason = "commands are not implemented yet")]
    process: P,
}

impl<P: Process> Engine<P> {
    /// Takes a debuggee that has been launched and is stopped before its
    /// first instruction, so breakpoints can be set before `run`.
    pub fn new(process: P) -> Self {
        Self { process }
    }

    /// Executes one command and returns what it reports, in order.
    pub fn execute(&mut self, _command: &Command) -> Result<Vec<Event>> {
        // Keep the frontend usable while this backend operation is unimplemented.
        Err(nix::errno::Errno::ENOSYS)
    }
}
