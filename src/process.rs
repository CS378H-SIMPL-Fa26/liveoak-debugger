//! The boundary between the debugger engine and the traced process.
//!
//! The engine only ever talks to a debuggee through [`Process`], so it runs
//! unchanged against a live ptrace-backed child or a scripted mock.

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub mod ptrace;
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
#[path = "process/unsupported.rs"]
pub mod ptrace;

use nix::sys::signal::Signal;

pub use nix::Result;

/// Why the debuggee stopped running after a resume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// Unclassified trap for scripted/legacy processes. Live Linux backends
    /// return the specific causes below; this variant permits int3 RIP repair.
    Trapped,
    /// Linux TRAP_BRKPT or SI_KERNEL (the x86 int3 trap).
    SoftwareBreakpoint,
    /// Linux TRAP_TRACE. DR6 may also indicate a data watch.
    SingleStep,
    /// Linux TRAP_HWBKPT; DR6 identifies all hit slots and concurrent causes.
    HardwareTrap,
    /// Another SIGTRAP cause, retained rather than silently resumed.
    OtherTrap(i32),
    /// Stopped by some other signal, which is delivered on the next resume.
    Signaled(Signal),
    /// Exited normally with this status.
    Exited(i32),
    /// Terminated by this signal.
    Killed(Signal),
}

impl Stop {
    pub fn is_trap(self) -> bool {
        matches!(
            self,
            Self::Trapped
                | Self::SoftwareBreakpoint
                | Self::SingleStep
                | Self::HardwareTrap
                | Self::OtherTrap(_)
        )
    }
}

/// The x86-64 general-purpose registers the debugger reads and writes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Regs {
    pub rax: u64,
    pub rbx: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub rbp: u64,
    pub rsp: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rip: u64,
    pub eflags: u64,
}

/// A stopped debuggee that can be inspected and resumed.
///
/// Every method except [`Process::wait`] requires the debuggee to be stopped;
/// [`Process::cont`] and [`Process::step`] resume it, and [`Process::wait`]
/// blocks until it stops again.
pub trait Process {
    /// Fills `buf` with debuggee memory starting at `addr`.
    fn read_mem(&mut self, addr: u64, buf: &mut [u8]) -> Result<()>;

    /// Writes `data` into debuggee memory starting at `addr`.
    fn write_mem(&mut self, addr: u64, data: &[u8]) -> Result<()>;

    fn regs(&mut self) -> Result<Regs>;

    fn set_regs(&mut self, regs: &Regs) -> Result<()>;

    /// Reads debug register `dr<index>` (0–3, 6, or 7; 4/5 are reserved).
    fn debug_reg(&mut self, index: usize) -> Result<u64>;

    /// Writes debug register `dr<index>` (0–3, 6, or 7; 4/5 are reserved).
    fn set_debug_reg(&mut self, index: usize, value: u64) -> Result<()>;

    /// Resumes until the next stop.
    fn cont(&mut self) -> Result<()>;

    /// Executes a single instruction.
    fn step(&mut self) -> Result<()>;

    /// Blocks until the debuggee stops or exits.
    fn wait(&mut self) -> Result<Stop>;
}
