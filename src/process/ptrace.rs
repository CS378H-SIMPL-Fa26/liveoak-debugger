//! A live debuggee traced with ptrace.

use std::path::Path;

use nix::unistd::Pid;

use super::{Process, Regs, Result, Stop};

/// A child process launched under `PTRACE_TRACEME`, with address-space
/// randomization disabled.
pub struct PtraceProcess {
    #[expect(dead_code, reason = "ptrace calls are not implemented yet")]
    pid: Pid,
}

impl PtraceProcess {
    /// Forks and execs `program`, returning once the child is stopped before
    /// its first instruction.
    pub fn launch(_program: &Path) -> Result<Self> {
        // Keep the frontend usable while this backend operation is unimplemented.
        Err(nix::errno::Errno::ENOSYS)
    }
}

#[expect(unused_variables, reason = "ptrace calls are not implemented yet")]
impl Process for PtraceProcess {
    fn read_mem(&mut self, addr: u64, buf: &mut [u8]) -> Result<()> {
        todo!()
    }

    fn write_mem(&mut self, addr: u64, data: &[u8]) -> Result<()> {
        todo!()
    }

    fn regs(&mut self) -> Result<Regs> {
        todo!()
    }

    fn set_regs(&mut self, regs: &Regs) -> Result<()> {
        todo!()
    }

    fn debug_reg(&mut self, index: usize) -> Result<u64> {
        todo!()
    }

    fn set_debug_reg(&mut self, index: usize, value: u64) -> Result<()> {
        todo!()
    }

    fn cont(&mut self) -> Result<()> {
        todo!()
    }

    fn step(&mut self) -> Result<()> {
        todo!()
    }

    fn wait(&mut self) -> Result<Stop> {
        todo!()
    }
}
