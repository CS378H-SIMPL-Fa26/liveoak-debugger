//! The debugger engine that both front ends drive.

mod breakpoints;
mod inspection;
mod watchpoints;

use nix::errno::Errno;

use crate::arch;
use crate::command::{Command, Location};
use crate::debug_info::DebugInfo;
use crate::process::{Process, Regs, Stop};
use crate::transcript::{Event, SourceLoc};
use breakpoints::Breakpoints;
use inspection::Inspection;

/// Why a command failed.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("the program is not being run")]
    NotRunning,
    #[error("no line information for address {0:#x}")]
    NoLineInfo(u64),
    #[error("this debugger has already started the program")]
    AlreadyStarted,
    #[error("function \"{0}\" not defined")]
    NoFunction(String),
    #[error("no line {line} in file \"{file}\"")]
    NoLine { file: String, line: u32 },
    #[error("no LiveOak code at address {0:#x}")]
    NotInProgram(u64),
    #[error("no breakpoint or watchpoint number {0}")]
    NoBreakpoint(u32),
    #[error(transparent)]
    Inspection(#[from] inspection::Error),
    #[error(transparent)]
    Watch(#[from] watchpoints::Error),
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
    /// The line it was on.
    line: Option<SourceLoc>,
    /// Its frame's base pointer.
    frame: u64,
}

impl Origin {
    /// Whether a step that has reached the statement `here`, in the frame
    /// whose base pointer is `frame`, ends there.
    fn stops_at(&self, kind: StepKind, here: &SourceLoc, frame: u64) -> bool {
        // The stack grows toward lower addresses.
        let deeper = frame < self.frame;
        if kind == StepKind::Over && self.line.is_some() && deeper {
            return false;
        }
        self.line.as_ref() != Some(here) || frame != self.frame
    }
}

/// The complete outcome of one resume, carried through internal execution loops.
struct AdvanceResult {
    stop: Stop,
    changes: Vec<watchpoints::Change>,
    unchanged_watch: bool,
    other_hardware_cause: bool,
}

impl AdvanceResult {
    fn new(stop: Stop) -> Self {
        Self {
            stop,
            changes: Vec::new(),
            unchanged_watch: false,
            other_hardware_cause: false,
        }
    }

    /// Whether an internal step or run-to-return must yield to the user.
    fn interrupts(&self) -> bool {
        !self.stop.is_trap()
            || matches!(self.stop, Stop::OtherTrap(_))
            || self.other_hardware_cause
            || !self.changes.is_empty()
    }
}

/// Executes commands against one debuggee.
pub struct Engine<P: Process> {
    process: P,
    debug: DebugInfo,
    state: State,
    breakpoints: Breakpoints,
    watches: watchpoints::Watchpoints,
    /// The number the next breakpoint or watchpoint gets.
    next_number: u32,
}

impl<P: Process> Engine<P> {
    /// Takes a debuggee that has been launched and is stopped before its
    /// first instruction.
    pub fn new(process: P, debug: DebugInfo) -> Self {
        Self {
            process,
            debug,
            state: State::Loaded,
            breakpoints: Breakpoints::default(),
            watches: watchpoints::Watchpoints::default(),
            next_number: 1,
        }
    }

    /// Executes one command and returns what it reports, in order.
    pub fn execute(&mut self, command: &Command) -> Result<Vec<Event>> {
        if matches!(
            command,
            Command::Run
                | Command::Continue
                | Command::StepInstruction
                | Command::Step
                | Command::Next
        ) {
            if matches!(command, Command::Run) {
                self.require_loaded()?;
            } else {
                self.require_running()?;
            }
            self.watches.refresh(&mut self.process)?;
        }
        match command {
            Command::StepInstruction => self.step_instruction(),
            Command::Step => self.step_source(StepKind::Into),
            Command::Next => self.step_source(StepKind::Over),
            Command::Run => {
                self.require_loaded()?;
                self.resume()
            }
            Command::Continue => {
                self.require_running()?;
                self.resume()
            }
            Command::Break(location) => Ok(vec![self.set_breakpoint(location)?]),
            Command::Delete(number) => {
                if !self.breakpoints.delete(*number)
                    && !self.watches.delete(
                        &mut self.process,
                        *number,
                        self.state == State::Exited,
                    )?
                {
                    return Err(Error::NoBreakpoint(*number));
                }
                Ok(vec![])
            }
            Command::Watch(expression) => {
                let location = self.inspect()?.scalar_location(&expression.expr)?;
                let number = self.next_number;
                let watch = watchpoints::Watchpoints::prepare(
                    &mut self.process,
                    number,
                    expression.text.clone(),
                    location,
                )?;
                self.watches.install(&mut self.process, watch)?;
                self.next_number += 1;
                Ok(vec![Event::WatchpointSet {
                    n: number,
                    expr: expression.text.clone(),
                }])
            }
            Command::InfoLocals => Ok(vec![Event::Locals(self.inspect()?.locals()?)]),
            Command::Print(expression) => Ok(vec![Event::Value {
                expr: expression.text.clone(),
                value: self.inspect()?.evaluate(&expression.expr)?,
            }]),
            Command::Examine(expression) => Ok(vec![Event::Value {
                expr: expression.text.clone(),
                value: self.inspect()?.examine(&expression.expr)?,
            }]),
            Command::SetVar { lvalue, value } => {
                self.inspect()?.assign(&lvalue.expr, *value)?;
                Ok(vec![])
            }
            _ => Err(Error::Unimplemented),
        }
    }

    /// Resolves `location` to the addresses a breakpoint traps at and the
    /// line the first of them is on.
    fn set_breakpoint(&mut self, location: &Location) -> Result<Event> {
        let DebugInfo {
            lines, subprograms, ..
        } = &self.debug;
        let (addresses, loc) = match location {
            Location::Function(name) => {
                let addresses: Vec<u64> = subprograms
                    .named(name)
                    .filter_map(|subprogram| lines.function_entry(subprogram.range.clone()))
                    .collect();
                let first = *addresses
                    .first()
                    .ok_or_else(|| Error::NoFunction(name.clone()))?;
                (
                    addresses,
                    lines.line_of(first).ok_or(Error::NoLineInfo(first))?,
                )
            }
            Location::Line { file, line } => {
                let (address, loc) =
                    lines.line_start(file, *line).ok_or_else(|| Error::NoLine {
                        file: file.clone(),
                        line: *line,
                    })?;
                (vec![address], loc)
            }
            Location::Address(address) => (
                vec![*address],
                lines
                    .line_of(*address)
                    .ok_or(Error::NotInProgram(*address))?,
            ),
        };
        let function = subprograms
            .containing(addresses[0])
            .ok_or(Error::NotInProgram(addresses[0]))?
            .name
            .clone();
        let number = self.next_number;
        self.next_number += 1;
        self.breakpoints.add(number, addresses);
        Ok(Event::BreakpointSet {
            n: number,
            loc,
            function,
        })
    }

    /// Lets the debuggee run until its next stop.
    fn resume(&mut self) -> Result<Vec<Event>> {
        self.state = State::Running;
        let outcome = self.cont()?;
        self.report(outcome)
    }

    /// Runs the debuggee to its next stop with every breakpoint's trap
    /// planted.
    fn cont(&mut self) -> Result<AdvanceResult> {
        loop {
            if self.breakpoints.has_site(self.process.regs()?.rip) {
                let outcome = self.advance(true)?;
                if outcome.interrupts() || self.breakpoints.has_site(self.process.regs()?.rip) {
                    return Ok(outcome);
                }
            }
            self.breakpoints.plant(&mut self.process)?;
            let result = self.advance(false);
            // Restore software traps even if reading a hardware hit fails.
            if matches!(
                &result,
                Ok(AdvanceResult {
                    stop: Stop::Exited(_) | Stop::Killed(_),
                    ..
                })
            ) {
                self.breakpoints.forget_planted();
            } else {
                self.breakpoints.unplant(&mut self.process)?;
            }
            let outcome = result?;
            if matches!(outcome.stop, Stop::Trapped | Stop::SoftwareBreakpoint) {
                let mut regs = self.process.regs()?;
                let trap = arch::trap_address(regs.rip);
                if self.breakpoints.has_site(trap) {
                    regs.rip = trap;
                    self.process.set_regs(&regs)?;
                }
            }
            if !outcome.unchanged_watch || self.breakpoints.has_site(self.process.regs()?.rip) {
                return Ok(outcome);
            }
        }
    }

    /// All resumes process hardware status before any internal loop can run again.
    fn advance(&mut self, single_step: bool) -> Result<AdvanceResult> {
        if self.watches.owned_mask() != 0 {
            let status = self.process.debug_reg(6)?;
            // BS is sticky too; consume the prior step's status before resuming.
            self.process.set_debug_reg(6, status & !(1 << 14))?;
        }
        if single_step {
            self.process.step()?;
        } else {
            self.process.cont()?;
        }
        let stop = self.process.wait()?;
        let mut result = AdvanceResult::new(stop);
        if matches!(stop, Stop::HardwareTrap | Stop::SingleStep) && self.watches.owned_mask() != 0 {
            let status = self.process.debug_reg(6)?;
            let (handled, changes) = self.watches.hits(&mut self.process, status)?;
            // Suppress only a pure, owned, unchanged hardware write. Preserve BS,
            // unowned slot hits, and BD/BT, as well as the requested step completion.
            result.unchanged_watch = stop == Stop::HardwareTrap
                && handled != 0
                && status & (0xf | (7 << 13)) & !handled == 0
                && changes.is_empty();
            result.other_hardware_cause = (stop == Stop::HardwareTrap && handled == 0)
                || status & (0xf | (1 << 13) | (1 << 15)) & !handled != 0;
            result.changes = changes;
        }
        Ok(result)
    }

    /// Reads the stopped debuggee's variables and memory.
    fn inspect(&mut self) -> Result<Inspection<'_, P>> {
        self.require_running()?;
        Ok(Inspection::new(&mut self.process, &self.debug)?)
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

    fn step_instruction(&mut self) -> Result<Vec<Event>> {
        self.require_running()?;
        let outcome = self.advance(true)?;
        self.report(outcome)
    }

    fn step_source(&mut self, kind: StepKind) -> Result<Vec<Event>> {
        self.require_running()?;
        let start = self.process.regs()?;
        let origin = Origin {
            line: self.debug.lines.line_of(start.rip),
            frame: start.rbp,
        };
        let mut previous = start;
        loop {
            let outcome = self.advance(true)?;
            if outcome.interrupts() {
                return self.report(outcome);
            }
            let mut current = self.process.regs()?;
            // As in gdb, a step that reaches a breakpoint stops there.
            if self.breakpoints.user_at(current.rip).is_some() {
                return self.report(outcome);
            }
            if let Some(ret) = self.entered_call(&previous, &current)?
                && self.finishes(kind, &origin, current.rip)
            {
                if let Some(outcome) = self.finish_call(ret, current.rsp)? {
                    return self.report(outcome);
                }
                current = self.process.regs()?;
                if self.breakpoints.user_at(current.rip).is_some() {
                    return self.report(AdvanceResult::new(Stop::Trapped));
                }
            }
            if let Some(here) = self.debug.lines.statement_at(current.rip)
                && origin.stops_at(kind, &here, current.rbp)
            {
                return Ok(vec![Event::Stopped(here)]);
            }
            previous = current;
        }
    }

    /// The return address, if the step from `previous` to `current` executed
    /// a call.
    fn entered_call(&mut self, previous: &Regs, current: &Regs) -> Result<Option<u64>> {
        // Most instructions leave the stack alone; read it only after one
        // pushed a word.
        if current.rsp != previous.rsp.wrapping_sub(8) {
            return Ok(None);
        }
        let mut top = [0; 8];
        self.process.read_mem(current.rsp, &mut top)?;
        Ok(arch::pushed_return(
            previous.rip,
            previous.rsp,
            current.rip,
            current.rsp,
            u64::from_le_bytes(top),
        ))
    }

    /// Whether a step runs the call it just entered, at `callee`, to its
    /// return rather than stepping through it.
    fn finishes(&self, kind: StepKind, origin: &Origin, callee: u64) -> bool {
        let program = self.debug.subprograms.containing(callee).is_some();
        match kind {
            StepKind::Over if origin.line.is_some() => true,
            StepKind::Over | StepKind::Into => !program,
        }
    }

    /// Runs a call that a step has just entered, with its stack pointer at
    /// `entry_rsp`, until it returns to `ret`.
    fn finish_call(&mut self, ret: u64, entry_rsp: u64) -> Result<Option<AdvanceResult>> {
        self.breakpoints.add_internal(ret);
        let outcome = self.run_to_return(ret, entry_rsp);
        self.breakpoints.clear_internal();
        outcome
    }

    fn run_to_return(&mut self, ret: u64, entry_rsp: u64) -> Result<Option<AdvanceResult>> {
        loop {
            let outcome = self.cont()?;
            if outcome.interrupts() {
                return Ok(Some(outcome));
            }
            let regs = self.process.regs()?;
            // A recursive call returns to the same address while its caller's
            // frame is still on the stack, below the one this call returns to.
            if regs.rip == ret && regs.rsp > entry_rsp {
                return Ok(None);
            }
            if self.breakpoints.user_at(regs.rip).is_some() {
                return Ok(Some(outcome));
            }
        }
    }

    /// The transcript event for where the debuggee stopped.
    fn report(&mut self, result: AdvanceResult) -> Result<Vec<Event>> {
        if !result.changes.is_empty() {
            // Data traps follow the store: RIP - 1 locates its source, but the
            // actual resume PC must remain untouched.
            let site = self.process.regs()?.rip.saturating_sub(1);
            let loc = self
                .debug
                .lines
                .line_of(site)
                .ok_or(Error::NoLineInfo(site))?;
            return Ok(result
                .changes
                .into_iter()
                .map(|change| Event::WatchpointHit {
                    n: change.number,
                    expr: change.expression,
                    loc: loc.clone(),
                    old: change.old,
                    new: change.new,
                })
                .collect());
        }
        Ok(vec![match result.stop {
            // A step or a trap; either way, a user breakpoint here is hit.
            Stop::Trapped | Stop::SoftwareBreakpoint | Stop::SingleStep | Stop::HardwareTrap => {
                let pc = self.process.regs()?.rip;
                let loc = self.debug.lines.line_of(pc).ok_or(Error::NoLineInfo(pc))?;
                match self.breakpoints.user_at(pc) {
                    Some(n) => Event::BreakpointHit { n, loc },
                    None => Event::Stopped(loc),
                }
            }
            Stop::OtherTrap(_) => Event::StoppedBySignal(nix::sys::signal::Signal::SIGTRAP),
            Stop::Signaled(signal) => Event::StoppedBySignal(signal),
            Stop::Exited(code) => {
                self.state = State::Exited;
                Event::Exited(code)
            }
            Stop::Killed(signal) => {
                self.state = State::Exited;
                Event::Killed(signal)
            }
        }])
    }
}

#[cfg(test)]
mod tests;
