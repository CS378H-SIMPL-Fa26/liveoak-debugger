//! A live debuggee traced with ptrace.

use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use nix::errno::Errno;
use nix::sys::personality::{self, Persona};
use nix::sys::ptrace;
use nix::sys::signal::{Signal, kill};
use nix::sys::wait::{WaitStatus, waitpid};
use nix::unistd::Pid;

use super::{Process, Regs, Result, Stop};

/// A child process launched under `PTRACE_TRACEME`, with address-space
/// randomization disabled.
pub struct PtraceProcess {
    /// `None` once the child has been reaped.
    pid: Option<Pid>,
    /// The signal that last stopped the child, delivered when it resumes.
    pending: Option<Signal>,
}

impl PtraceProcess {
    /// Forks and execs `program`, returning once the child is stopped before
    /// its first instruction.
    pub fn launch(program: &Path) -> io::Result<Self> {
        // A bare name would otherwise be looked up on PATH.
        let mut command = Command::new(std::fs::canonicalize(program)?);
        // SAFETY: between fork and exec the hook only makes system calls.
        unsafe {
            command.pre_exec(|| {
                personality::set(personality::get()? | Persona::ADDR_NO_RANDOMIZE)?;
                ptrace::traceme()?;
                Ok(())
            });
        }
        let child = command.spawn()?;
        let pid = Pid::from_raw(child.id().cast_signed());
        let mut process = Self {
            pid: Some(pid),
            pending: None,
        };
        if process.wait()? != Stop::Trapped {
            return Err(io::Error::other("the debuggee did not stop at exec"));
        }
        // Never leave a debuggee running if the debugger dies.
        ptrace::setoptions(pid, ptrace::Options::PTRACE_O_EXITKILL)?;
        Ok(process)
    }

    fn pid(&self) -> Result<Pid> {
        self.pid.ok_or(Errno::ESRCH)
    }
}

impl Process for PtraceProcess {
    fn read_mem(&mut self, _addr: u64, _buf: &mut [u8]) -> Result<()> {
        todo!()
    }

    fn write_mem(&mut self, _addr: u64, _data: &[u8]) -> Result<()> {
        todo!()
    }

    fn regs(&mut self) -> Result<Regs> {
        let regs = ptrace::getregs(self.pid()?)?;
        Ok(Regs {
            rax: regs.rax,
            rbx: regs.rbx,
            rcx: regs.rcx,
            rdx: regs.rdx,
            rsi: regs.rsi,
            rdi: regs.rdi,
            rbp: regs.rbp,
            rsp: regs.rsp,
            r8: regs.r8,
            r9: regs.r9,
            r10: regs.r10,
            r11: regs.r11,
            r12: regs.r12,
            r13: regs.r13,
            r14: regs.r14,
            r15: regs.r15,
            rip: regs.rip,
            eflags: regs.eflags,
        })
    }

    fn set_regs(&mut self, _regs: &Regs) -> Result<()> {
        todo!()
    }

    fn debug_reg(&mut self, _index: usize) -> Result<u64> {
        todo!()
    }

    fn set_debug_reg(&mut self, _index: usize, _value: u64) -> Result<()> {
        todo!()
    }

    fn cont(&mut self) -> Result<()> {
        ptrace::cont(self.pid()?, self.pending)?;
        self.pending = None;
        Ok(())
    }

    fn step(&mut self) -> Result<()> {
        ptrace::step(self.pid()?, self.pending)?;
        self.pending = None;
        Ok(())
    }

    fn wait(&mut self) -> Result<Stop> {
        let pid = self.pid()?;
        loop {
            match waitpid(pid, None) {
                Err(Errno::EINTR) => {}
                Err(error) => return Err(error),
                Ok(WaitStatus::Stopped(_, Signal::SIGTRAP)) => return Ok(Stop::Trapped),
                Ok(WaitStatus::Stopped(_, signal)) => {
                    self.pending = Some(signal);
                    return Ok(Stop::Signaled(signal));
                }
                Ok(WaitStatus::Exited(_, code)) => {
                    self.pid = None;
                    return Ok(Stop::Exited(code));
                }
                Ok(WaitStatus::Signaled(_, signal, _)) => {
                    self.pid = None;
                    return Ok(Stop::Killed(signal));
                }
                Ok(_) => {}
            }
        }
    }
}

impl Drop for PtraceProcess {
    fn drop(&mut self) {
        if let Some(pid) = self.pid {
            let _ = kill(pid, Signal::SIGKILL);
            while let Ok(status) = waitpid(pid, None) {
                if matches!(status, WaitStatus::Exited(..) | WaitStatus::Signaled(..)) {
                    break;
                }
            }
        }
    }
}
