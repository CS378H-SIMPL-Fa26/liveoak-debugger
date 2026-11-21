use std::collections::VecDeque;
use std::io::Cursor;

use liveoak_debugger::command::Command;
use liveoak_debugger::engine::Engine;
use liveoak_debugger::frontend::run_batch;
use liveoak_debugger::process::{Process, Regs, Result, Stop};
use nix::errno::Errno;
use nix::sys::signal::Signal;

enum Call {
    Step(Result<()>),
    Wait(Result<Stop>),
    Regs(Result<u64>),
}

struct ScriptedProcess(VecDeque<Call>);

impl Process for ScriptedProcess {
    fn read_mem(&mut self, _: u64, _: &mut [u8]) -> Result<()> {
        unreachable!()
    }

    fn write_mem(&mut self, _: u64, _: &[u8]) -> Result<()> {
        unreachable!()
    }

    fn regs(&mut self) -> Result<Regs> {
        let Some(Call::Regs(rip)) = self.0.pop_front() else {
            panic!("unexpected register read");
        };
        Ok(Regs {
            rip: rip?,
            ..Regs::default()
        })
    }

    fn set_regs(&mut self, _: &Regs) -> Result<()> {
        unreachable!()
    }

    fn debug_reg(&mut self, _: usize) -> Result<u64> {
        unreachable!()
    }

    fn set_debug_reg(&mut self, _: usize, _: u64) -> Result<()> {
        unreachable!()
    }

    fn cont(&mut self) -> Result<()> {
        unreachable!()
    }

    fn step(&mut self) -> Result<()> {
        let Some(Call::Step(result)) = self.0.pop_front() else {
            panic!("unexpected step");
        };
        result
    }

    fn wait(&mut self) -> Result<Stop> {
        let Some(Call::Wait(stop)) = self.0.pop_front() else {
            panic!("unexpected wait");
        };
        stop
    }
}

#[test]
fn stepi_reports_each_stop_and_does_not_resume_after_termination() {
    for (terminal, last_line) in [
        (Stop::Exited(42), "Debuggee exited with code 42"),
        (
            Stop::Killed(Signal::SIGILL),
            "Debuggee terminated by signal SIGILL",
        ),
    ] {
        let mut engine = Engine::new(ScriptedProcess(
            [
                Call::Step(Ok(())),
                Call::Wait(Ok(Stop::Trapped)),
                Call::Regs(Ok(0x401001)),
                Call::Step(Ok(())),
                Call::Wait(Ok(Stop::Signaled(Signal::SIGILL))),
                Call::Step(Ok(())),
                Call::Wait(Ok(terminal)),
            ]
            .into(),
        ));
        let mut output = Vec::new();

        run_batch(
            Cursor::new("stepi\nstepi\nstepi\n"),
            &mut engine,
            &mut output,
        )
        .unwrap();

        assert_eq!(
            String::from_utf8(output).unwrap(),
            format!("Stopped: 0x401001\nStopped by signal SIGILL\n{last_line}\n")
        );
        assert_eq!(engine.execute(&Command::StepInstruction), Err(Errno::ESRCH));
    }
}

#[test]
fn stepi_propagates_backend_errors_without_reporting_a_stop() {
    let error = Errno::EIO;
    for calls in [
        vec![Call::Step(Err(error))],
        vec![Call::Step(Ok(())), Call::Wait(Err(error))],
        vec![
            Call::Step(Ok(())),
            Call::Wait(Ok(Stop::Trapped)),
            Call::Regs(Err(error)),
        ],
    ] {
        let mut engine = Engine::new(ScriptedProcess(calls.into()));
        assert_eq!(engine.execute(&Command::StepInstruction), Err(error));
    }
}
