//! A live debuggee traced with ptrace.

use std::path::Path;

use nix::errno::Errno;

use super::{Process, Regs, Result, Stop};

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
use {
    nix::{
        sys::{
            ptrace,
            signal::{Signal, kill},
            wait::{WaitStatus, waitpid},
        },
        unistd::Pid,
    },
    std::os::unix::process::CommandExt,
    std::process::Command,
};

/// A child process launched under `PTRACE_TRACEME` on Linux x86-64.
pub struct PtraceProcess {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pid: Option<Pid>,
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pending_signal: Option<Signal>,
}

impl PtraceProcess {
    /// Execs `program` and waits for the initial ptrace stop.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub fn launch(program: &Path) -> Result<Self> {
        let program = std::fs::canonicalize(program)
            .map_err(|error| error.raw_os_error().map_or(Errno::EIO, Errno::from_raw))?;
        let mut command = Command::new(program);
        // This runs between fork and exec, so the hook only makes a syscall.
        unsafe {
            command.pre_exec(|| ptrace::traceme().map_err(Into::into));
        }
        let child = command
            .spawn()
            .map_err(|error| error.raw_os_error().map_or(Errno::EIO, Errno::from_raw))?;
        let pid = Pid::from_raw(child.id() as i32);
        let mut process = Self {
            pid: Some(pid),
            pending_signal: None,
        };
        if process.wait()? != Stop::Trapped {
            return Err(Errno::EIO);
        }
        ptrace::setoptions(pid, ptrace::Options::PTRACE_O_EXITKILL)?;
        Ok(process)
    }

    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    pub fn launch(_program: &Path) -> Result<Self> {
        Err(Errno::ENOSYS)
    }
}

impl Process for PtraceProcess {
    fn read_mem(&mut self, _addr: u64, _buf: &mut [u8]) -> Result<()> {
        Err(Errno::ENOSYS)
    }

    fn write_mem(&mut self, _addr: u64, _data: &[u8]) -> Result<()> {
        Err(Errno::ENOSYS)
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn regs(&mut self) -> Result<Regs> {
        let regs = ptrace::getregs(self.pid.ok_or(Errno::ESRCH)?)?;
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

    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    fn regs(&mut self) -> Result<Regs> {
        Err(Errno::ENOSYS)
    }

    fn set_regs(&mut self, _regs: &Regs) -> Result<()> {
        Err(Errno::ENOSYS)
    }

    fn debug_reg(&mut self, _index: usize) -> Result<u64> {
        Err(Errno::ENOSYS)
    }

    fn set_debug_reg(&mut self, _index: usize, _value: u64) -> Result<()> {
        Err(Errno::ENOSYS)
    }

    fn cont(&mut self) -> Result<()> {
        Err(Errno::ENOSYS)
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn step(&mut self) -> Result<()> {
        ptrace::step(self.pid.ok_or(Errno::ESRCH)?, self.pending_signal)?;
        self.pending_signal = None;
        Ok(())
    }

    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    fn step(&mut self) -> Result<()> {
        Err(Errno::ENOSYS)
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn wait(&mut self) -> Result<Stop> {
        let pid = self.pid.ok_or(Errno::ESRCH)?;
        loop {
            match waitpid(pid, None) {
                Err(Errno::EINTR) => continue,
                Err(Errno::ECHILD) => {
                    self.pid = None;
                    return Err(Errno::ECHILD);
                }
                Err(error) => return Err(error),
                Ok(WaitStatus::Stopped(_, Signal::SIGTRAP)) => return Ok(Stop::Trapped),
                Ok(WaitStatus::Stopped(_, signal)) => {
                    self.pending_signal = Some(signal);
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
                Ok(_) => continue,
            }
        }
    }

    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    fn wait(&mut self) -> Result<Stop> {
        Err(Errno::ENOSYS)
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
impl Drop for PtraceProcess {
    fn drop(&mut self) {
        if let Some(pid) = self.pid {
            let _ = kill(pid, Signal::SIGKILL);
            while self.pid.is_some() && self.wait().is_ok() {}
        }
    }
}
