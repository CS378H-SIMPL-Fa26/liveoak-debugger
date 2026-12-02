//! A live debuggee traced with ptrace.

use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use nix::errno::Errno;
use nix::libc::{self, c_long};
use nix::sys::personality::{self, Persona};
use nix::sys::ptrace;
use nix::sys::signal::{Signal, kill};
use nix::sys::wait::{WaitStatus, waitpid};
use nix::unistd::Pid;

use super::{Process, Regs, Result, Stop};

/// A child process launched under `PTRACE_TRACEME`, with address-space
/// randomization disabled where the system allows it.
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
        // The transcript owns stdout; the debuggee's output goes to stderr.
        command.stdout(io::stderr());
        // SAFETY: between fork and exec the hook only makes system calls.
        unsafe {
            command.pre_exec(|| {
                // A sandbox may forbid this. The program still runs, with its
                // stack at a different address each time; the transcript never
                // shows addresses, so only a warning goes to stderr.
                let persona = personality::get()
                    .and_then(|persona| personality::set(persona | Persona::ADDR_NO_RANDOMIZE));
                if persona.is_err() {
                    const WARNING: &[u8] = b"warning: cannot disable address-space randomization\n";
                    libc::write(libc::STDERR_FILENO, WARNING.as_ptr().cast(), WARNING.len());
                }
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
        if !process.wait()?.is_trap() {
            return Err(io::Error::other("the debuggee did not stop at exec"));
        }
        // The synthetic exec trap is consumed, even on kernels reporting SI_USER.
        process.pending = None;
        // Never leave a debuggee running if the debugger dies.
        ptrace::setoptions(pid, ptrace::Options::PTRACE_O_EXITKILL)?;
        Ok(process)
    }

    fn pid(&self) -> Result<Pid> {
        self.pid.ok_or(Errno::ESRCH)
    }

    /// The aligned word of debuggee memory at `addr`.
    fn peek(&self, addr: u64) -> Result<[u8; WORD]> {
        let word = ptrace::read(self.pid()?, addr as ptrace::AddressType)?;
        Ok(word.to_ne_bytes())
    }

    fn poke(&self, addr: u64, word: [u8; WORD]) -> Result<()> {
        ptrace::write(
            self.pid()?,
            addr as ptrace::AddressType,
            c_long::from_ne_bytes(word),
        )
    }
}

/// ptrace moves debuggee memory one machine word at a time.
const WORD: usize = size_of::<c_long>();

/// The aligned words that cover `len` bytes from `addr`, each with the range
/// of those bytes it holds.
fn words(addr: u64, len: usize) -> impl Iterator<Item = (u64, usize, usize, usize)> {
    let mut done = 0;
    std::iter::from_fn(move || {
        if done == len {
            return None;
        }
        let at = addr + done as u64;
        let within = (at % WORD as u64) as usize;
        let count = (WORD - within).min(len - done);
        let item = (at - within as u64, within, done, count);
        done += count;
        Some(item)
    })
}

impl Process for PtraceProcess {
    fn read_mem(&mut self, addr: u64, buf: &mut [u8]) -> Result<()> {
        for (word, within, at, count) in words(addr, buf.len()) {
            buf[at..at + count].copy_from_slice(&self.peek(word)?[within..within + count]);
        }
        Ok(())
    }

    /// A partial word keeps the debuggee's other bytes in it.
    fn write_mem(&mut self, addr: u64, data: &[u8]) -> Result<()> {
        for (word, within, at, count) in words(addr, data.len()) {
            let mut bytes = if count == WORD {
                [0; WORD]
            } else {
                self.peek(word)?
            };
            bytes[within..within + count].copy_from_slice(&data[at..at + count]);
            self.poke(word, bytes)?;
        }
        Ok(())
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

    /// Registers outside [`Regs`] keep their values.
    fn set_regs(&mut self, regs: &Regs) -> Result<()> {
        let pid = self.pid()?;
        let mut all = ptrace::getregs(pid)?;
        all.rax = regs.rax;
        all.rbx = regs.rbx;
        all.rcx = regs.rcx;
        all.rdx = regs.rdx;
        all.rsi = regs.rsi;
        all.rdi = regs.rdi;
        all.rbp = regs.rbp;
        all.rsp = regs.rsp;
        all.r8 = regs.r8;
        all.r9 = regs.r9;
        all.r10 = regs.r10;
        all.r11 = regs.r11;
        all.r12 = regs.r12;
        all.r13 = regs.r13;
        all.r14 = regs.r14;
        all.r15 = regs.r15;
        all.rip = regs.rip;
        all.eflags = regs.eflags;
        ptrace::setregs(pid, all)
    }

    fn debug_reg(&mut self, index: usize) -> Result<u64> {
        Ok(ptrace::read_user(self.pid()?, debug_offset(index)?)? as u64)
    }

    fn set_debug_reg(&mut self, index: usize, value: u64) -> Result<()> {
        ptrace::write_user(self.pid()?, debug_offset(index)?, value as c_long)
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
                Ok(WaitStatus::Stopped(_, Signal::SIGTRAP)) => {
                    let info = ptrace::getsiginfo(pid)?;
                    return Ok(match info.si_code {
                        nix::libc::TRAP_BRKPT | nix::libc::SI_KERNEL => Stop::SoftwareBreakpoint,
                        nix::libc::TRAP_TRACE => Stop::SingleStep,
                        nix::libc::TRAP_HWBKPT => Stop::HardwareTrap,
                        code => {
                            if code <= 0 {
                                self.pending = Some(Signal::SIGTRAP);
                            }
                            Stop::OtherTrap(code)
                        }
                    });
                }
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

// DR4/DR5 are reserved, not usable aliases on modern x86-64 Linux.
fn debug_offset(index: usize) -> Result<ptrace::AddressType> {
    if !matches!(index, 0..=3 | 6 | 7) {
        return Err(Errno::EINVAL);
    }
    Ok(
        (std::mem::offset_of!(nix::libc::user, u_debugreg) + index * size_of::<u64>())
            as ptrace::AddressType,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn debug_register_offsets_validate_indices() {
        assert_eq!(debug_offset(0).unwrap() as usize, 848);
        assert_eq!(debug_offset(7).unwrap() as usize, 904);
        for index in [4, 5, 8, usize::MAX] {
            assert_eq!(debug_offset(index), Err(Errno::EINVAL));
        }
    }
}
