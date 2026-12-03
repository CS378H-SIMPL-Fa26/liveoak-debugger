//! The engine against a scripted debuggee.

use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::rc::Rc;

use gimli::{EndianRcSlice, RunTimeEndian, UnitOffset};
use nix::sys::signal::Signal;

use super::*;
use crate::debug_info::frame::FrameInfo;
use crate::debug_info::subprograms::{Subprogram, Variable, VariableLocation};
use crate::debug_info::types::{Field, Type, TypeId};
use crate::frontend::parser::parse_expression;
use crate::frontend::run_batch;
use crate::process::{self, Regs};
use crate::transcript::{SourceLoc, Value};

type StopEffects = (u64, Vec<(u64, Vec<u8>)>);

/// A debuggee that reaches the next scripted stop on every resume, with
/// the instruction pointer given alongside it. Its code is all `nop`s
/// until something writes over them, and its first page is unmapped.
#[derive(Default)]
struct Scripted {
    stops: VecDeque<(Stop, u64)>,
    regs: Regs,
    memory: HashMap<u64, u8>,
    debug_regs: [u64; 8],
    fail_debug_write: Option<usize>,
    fail_read: Option<u64>,
    effects: VecDeque<StopEffects>,
    resumes: usize,
    stack_at_wait: VecDeque<u64>,
    /// The addresses holding a trap at each `cont`.
    traps_at_cont: Vec<Vec<u64>>,
}

impl Scripted {
    fn traps(&self) -> Vec<u64> {
        let mut traps: Vec<u64> = self
            .memory
            .iter()
            .filter(|&(_, &byte)| byte == arch::TRAP)
            .map(|(&address, _)| address)
            .collect();
        traps.sort_unstable();
        traps
    }
}

impl Process for Scripted {
    fn read_mem(&mut self, addr: u64, buf: &mut [u8]) -> process::Result<()> {
        if addr < 0x1000 || self.fail_read == Some(addr) {
            return Err(Errno::EIO);
        }
        for (offset, byte) in buf.iter_mut().enumerate() {
            *byte = *self.memory.get(&(addr + offset as u64)).unwrap_or(&0x90);
        }
        Ok(())
    }

    fn write_mem(&mut self, addr: u64, data: &[u8]) -> process::Result<()> {
        if addr < 0x1000 {
            return Err(Errno::EIO);
        }
        for (offset, &byte) in data.iter().enumerate() {
            self.memory.insert(addr + offset as u64, byte);
        }
        Ok(())
    }

    fn regs(&mut self) -> process::Result<Regs> {
        Ok(self.regs)
    }

    fn set_regs(&mut self, regs: &Regs) -> process::Result<()> {
        self.regs = *regs;
        Ok(())
    }

    fn debug_reg(&mut self, index: usize) -> process::Result<u64> {
        Ok(self.debug_regs[index])
    }

    fn set_debug_reg(&mut self, index: usize, value: u64) -> process::Result<()> {
        if self.fail_debug_write == Some(index) {
            return Err(Errno::EIO);
        }
        self.debug_regs[index] = value;
        Ok(())
    }

    fn cont(&mut self) -> process::Result<()> {
        self.resumes += 1;
        let traps = self.traps();
        self.traps_at_cont.push(traps);
        Ok(())
    }

    fn step(&mut self) -> process::Result<()> {
        self.resumes += 1;
        Ok(())
    }

    fn wait(&mut self) -> process::Result<Stop> {
        let (stop, rip) = self.stops.pop_front().expect("resumed past the script");
        self.regs.rip = rip;
        if let Some(rsp) = self.stack_at_wait.pop_front() {
            self.regs.rsp = rsp;
        }
        if let Some((status, writes)) = self.effects.pop_front() {
            self.debug_regs[6] = status;
            for (address, bytes) in writes {
                self.write_mem(address, &bytes)?;
            }
        }
        Ok(stop)
    }
}

fn loc(line: u32) -> SourceLoc {
    SourceLoc {
        file: "a.lo".into(),
        line,
    }
}

fn subprogram(name: &str, range: std::ops::Range<u64>, external: bool) -> Subprogram {
    Subprogram {
        name: name.into(),
        range,
        external,
        variables: Vec::new(),
    }
}

/// `main` covers lines 2 and 3, `bump` line 6, and the C entry point,
/// also named `main`, has no lines.
fn program() -> DebugInfo {
    DebugInfo {
        lines: [
            (0x1000..0x1004, loc(2)),
            (0x1004..0x1010, loc(3)),
            (0x1010..0x1020, loc(6)),
        ]
        .into_iter()
        .collect(),
        subprograms: [
            subprogram("main", 0x1000..0x1010, false),
            subprogram("bump", 0x1010..0x1020, false),
            subprogram("main", 0x2000..0x2010, true),
        ]
        .into_iter()
        .collect(),
        ..DebugInfo::default()
    }
}

/// An engine whose debuggee is being run, stopped at line 2.
fn running(stops: impl IntoIterator<Item = (Stop, u64)>) -> Engine<Scripted> {
    let process = Scripted {
        stops: stops.into_iter().collect(),
        regs: Regs {
            rip: 0x1000,
            ..Regs::default()
        },
        ..Scripted::default()
    };
    Engine {
        state: State::Running,
        ..Engine::new(process, program())
    }
}

fn transcript(engine: &mut Engine<Scripted>, script: &str) -> String {
    let mut output = Vec::new();
    run_batch(Cursor::new(script), engine, &mut output).unwrap();
    String::from_utf8(output).unwrap()
}

const INT: TypeId = UnitOffset(1);
const BOOL: TypeId = UnitOffset(2);
const REF: TypeId = UnitOffset(3);
const BASE: TypeId = UnitOffset(4);
const CHILD: TypeId = UnitOffset(5);
const STRING: TypeId = UnitOffset(6);
const OUTPUT: TypeId = UnitOffset(7);

/// The frame base of `main` when `rbp` is 0x7000.
const CFA: u64 = 0x7010;

/// The unwind rules for `main`, `bump` and a helper without a subprogram
/// at 0x1020..0x1030, each past its prologue: the CFA is `rbp + 16`, the
/// return address is at CFA - 8 and the caller's `rbp` at CFA - 16.
fn frames() -> FrameInfo {
    let mut eh_frame = Vec::new();
    // A CIE: version 1, augmentation "zR", code alignment 1, data
    // alignment -8, return address register 16, absolute 4-byte FDE
    // addresses, DW_CFA_def_cfa rbp, 16, DW_CFA_offset r16, 1 and
    // DW_CFA_offset rbp, 2.
    eh_frame.extend(20_u32.to_le_bytes());
    eh_frame.extend(0_u32.to_le_bytes());
    eh_frame.extend([1, b'z', b'R', 0, 1, 0x78, 16, 1, 0x03, 0x0c, 6, 16]);
    eh_frame.extend([0x90, 1, 0x86, 2]);
    // Its FDE, whose CIE pointer is its own offset from the CIE.
    eh_frame.extend(16_u32.to_le_bytes());
    eh_frame.extend(28_u32.to_le_bytes());
    eh_frame.extend(0x1000_u32.to_le_bytes());
    eh_frame.extend(0x30_u32.to_le_bytes());
    // No augmentation data, then DW_CFA_nop padding.
    eh_frame.extend([0, 0, 0, 0]);
    eh_frame.extend(0_u32.to_le_bytes());
    let reader = EndianRcSlice::new(Rc::from(eh_frame), RunTimeEndian::Little);
    FrameInfo::new(reader, 0x3000, 0, 0)
}

fn variable(name: &str, parameter: bool, ty: TypeId, frame_offset: i64) -> Variable {
    Variable {
        name: name.into(),
        parameter,
        ty,
        location: VariableLocation::FrameOffset(frame_offset),
    }
}

fn field(name: &str, ty: TypeId, offset: u64) -> Field {
    Field {
        name: name.into(),
        ty,
        offset,
    }
}

/// [`program`] with variables in `main` and `bump`, the global `out`, the classes
/// `Base`, `Child`, `String` and `Output`, and unwind rules.
fn inspected() -> DebugInfo {
    let mut main = subprogram("main", 0x1000..0x1010, false);
    main.variables = vec![
        variable("this", true, REF, -24),
        variable("n", true, INT, -28),
        variable("count", false, INT, -32),
        variable("flag", false, BOOL, -33),
        variable("text", false, REF, -48),
        variable("object", false, REF, -56),
        variable("none", false, REF, -64),
    ];
    let mut bump = subprogram("bump", 0x1010..0x1020, false);
    bump.variables = vec![
        variable("this", true, REF, -24),
        variable("k", true, INT, -28),
        variable("text", true, REF, -40),
        variable("none", true, REF, -48),
        variable("ok", true, BOOL, -49),
    ];
    let mut debug = program();
    debug.subprograms = [main, bump, subprogram("main", 0x2000..0x2010, true)]
        .into_iter()
        .collect();
    for (id, ty) in [
        (INT, Type::Int),
        (BOOL, Type::Bool),
        (REF, Type::Reference),
        (
            BASE,
            Type::Class {
                name: "Base".into(),
                parent: None,
                fields: vec![field("score", INT, 16), field("label", REF, 24)],
            },
        ),
        (
            CHILD,
            Type::Class {
                name: "Child".into(),
                parent: Some(BASE),
                fields: vec![field("ready", BOOL, 32), field("peer", REF, 40)],
            },
        ),
        (
            STRING,
            Type::Class {
                name: "String".into(),
                parent: None,
                fields: vec![],
            },
        ),
        (
            OUTPUT,
            Type::Class {
                name: "Output".into(),
                parent: None,
                fields: vec![],
            },
        ),
    ] {
        debug.types.insert(id, ty);
    }
    debug.globals = [Variable {
        name: "out".into(),
        parameter: false,
        ty: REF,
        location: VariableLocation::Address(0x5300),
    }]
    .into_iter()
    .collect();
    debug.frames = frames();
    debug
}

/// An engine stopped in `main` of [`inspected`], whose frame and heap
/// hold `main(n = 3)` with a `Child` whose `peer` is a `Base`, and whose
/// `out` is an `Output`.
fn inspecting() -> Engine<Scripted> {
    let process = Scripted {
        regs: Regs {
            rip: 0x1004,
            rbp: 0x7000,
            ..Regs::default()
        },
        ..Scripted::default()
    };
    let mut engine = Engine {
        state: State::Running,
        ..Engine::new(process, inspected())
    };
    let memory = &mut engine.process;
    let mut write = |address: u64, bytes: &[u8]| memory.write_mem(address, bytes).unwrap();
    // The class descriptors: a name pointer, then its length.
    for (descriptor, name, address) in [
        (0x6000, "String", 0x6800),
        (0x6100, "Child", 0x6810),
        (0x6200, "Base", 0x6820),
        (0x6300, "Output", 0x6830),
    ] {
        write(descriptor, &u64::to_le_bytes(address));
        write(descriptor + 8, &(name.len() as u32).to_le_bytes());
        write(address, name.as_bytes());
    }
    // "hi\n" at 0x5000, then a Child at 0x5100 and a Base at 0x5200.
    write(0x5000, &0x6000_u64.to_le_bytes());
    write(0x5010, &3_u32.to_le_bytes());
    write(0x5014, b"hi\n");
    write(0x5100, &0x6100_u64.to_le_bytes());
    write(0x5110, &(-7_i32).to_le_bytes());
    write(0x5118, &0x5000_u64.to_le_bytes());
    write(0x5120, &[1]);
    write(0x5128, &0x5200_u64.to_le_bytes());
    write(0x5200, &0x6200_u64.to_le_bytes());
    write(0x5210, &2_i32.to_le_bytes());
    write(0x5218, &0_u64.to_le_bytes());
    // The cell `out` names, and the object it points at.
    write(0x5300, &0x5400_u64.to_le_bytes());
    write(0x5400, &0x6300_u64.to_le_bytes());
    // The frame.
    write(CFA - 24, &0x5100_u64.to_le_bytes());
    write(CFA - 28, &3_i32.to_le_bytes());
    write(CFA - 32, &5_i32.to_le_bytes());
    write(CFA - 33, &[1]);
    write(CFA - 48, &0x5000_u64.to_le_bytes());
    write(CFA - 56, &0x5100_u64.to_le_bytes());
    write(CFA - 64, &0_u64.to_le_bytes());
    engine
}

#[test]
fn info_locals_renders_each_type_and_skips_the_parameters() {
    assert_eq!(
        transcript(&mut inspecting(), "info locals\n"),
        concat!(
            "count = 5\n",
            "flag = true\n",
            "text = \"hi\n\"\n",
            "object = Child@<heap> (score = -7, label = \"hi\n\", ready = true, peer = Base@<heap>)\n",
            "none = null\n",
        ),
    );
}

#[test]
fn info_locals_without_locals_says_so() {
    let mut engine = inspecting();
    engine.process.regs.rip = 0x1010;
    assert_eq!(transcript(&mut engine, "info locals\n"), "No locals.\n");
}

/// [`inspecting`], stopped in `bump`, which `main` called from line 3,
/// which the helper called, which the C entry point called. Each frame
/// saves its caller's `rbp` at `rbp` and the return address above it.
fn unwinding() -> Engine<Scripted> {
    let mut engine = inspecting();
    engine.process.regs = Regs {
        rip: 0x1014,
        rbp: 0x6e00,
        rsp: 0x6dc0,
        ..Regs::default()
    };
    let bump = 0x6e10;
    let memory = &mut engine.process;
    let mut write = |address: u64, bytes: &[u8]| memory.write_mem(address, bytes).unwrap();
    for (rbp, caller_rbp, return_address) in [
        (0x6e00, 0x7000, 0x1009),
        (0x7000, 0x7100, 0x1025),
        (0x7100, 0, 0x2008),
    ] {
        write(rbp, &u64::to_le_bytes(caller_rbp));
        write(rbp + 8, &u64::to_le_bytes(return_address));
    }
    write(bump - 24, &0x5100_u64.to_le_bytes());
    write(bump - 28, &(-4_i32).to_le_bytes());
    write(bump - 40, &0x5000_u64.to_le_bytes());
    write(bump - 48, &0_u64.to_le_bytes());
    write(bump - 49, &[0]);
    engine
}

#[test]
fn backtrace_lists_liveoak_frames_down_to_the_c_entry_point() {
    assert_eq!(
        transcript(&mut unwinding(), "backtrace\n"),
        concat!(
            "#0  bump (k=-4, text=<heap>, none=null, ok=false) at a.lo:6\n",
            "#1  main (n=3) at a.lo:3\n",
        ),
    );
}

#[test]
fn backtrace_stops_at_a_caller_below_its_callee() {
    let mut engine = unwinding();
    // main's saved rbp now names bump's frame, which would return into
    // main again and cycle.
    engine
        .process
        .write_mem(0x7000, &0x6e00_u64.to_le_bytes())
        .unwrap();
    assert_eq!(
        transcript(&mut engine, "backtrace\n"),
        concat!(
            "#0  bump (k=-4, text=<heap>, none=null, ok=false) at a.lo:6\n",
            "#1  main (n=3) at a.lo:3\n",
        ),
    );
}

#[test]
fn print_follows_fields_through_this_and_locals() {
    assert_eq!(
        transcript(
            &mut inspecting(),
            "print n\nprint this.score\nprint object.peer\nprint object.peer.score\nprint object.label\n",
        ),
        concat!(
            "n = 3\n",
            "this.score = -7\n",
            "object.peer = Base@<heap> (score = 2, label = null)\n",
            "object.peer.score = 2\n",
            "object.label = \"hi\n\"\n",
        ),
    );
}

#[test]
fn print_finds_a_global_in_and_out_of_liveoak_code() {
    let mut engine = inspecting();
    assert_eq!(
        transcript(&mut engine, "print out\n"),
        "out = Output@<heap>\n"
    );
    engine.process.regs.rip = 0x2004;
    assert_eq!(
        transcript(&mut engine, "print out\n"),
        "out = Output@<heap>\n"
    );
    assert_eq!(
        engine.execute(&Command::Print(parse_expression("count").unwrap())),
        Err(Error::Inspection(inspection::Error::UnknownVariable(
            "count".into()
        ))),
    );
}

#[test]
fn print_refuses_fields_it_cannot_reach() {
    let mut engine = inspecting();
    let mut print = |text: &str| {
        let error = engine
            .execute(&Command::Print(parse_expression(text).unwrap()))
            .unwrap_err();
        match error {
            Error::Inspection(error) => error,
            error => panic!("{error}"),
        }
    };
    assert_eq!(print("none.score"), inspection::Error::Memory(0));
    assert_eq!(print("count.score"), inspection::Error::NotReference);
    assert_eq!(
        print("object.missing"),
        inspection::Error::UnknownField {
            class: "Child".into(),
            field: "missing".into(),
        },
    );
    assert_eq!(
        print("nobody"),
        inspection::Error::UnknownVariable("nobody".into())
    );
}

#[test]
fn examine_reads_the_int_at_the_value_of_its_operand() {
    let mut engine = inspecting();
    engine
        .process
        .write_mem(0x7000, &0x5110_u64.to_le_bytes())
        .unwrap();
    assert_eq!(
        transcript(&mut engine, "x/1dw $rbp\nx/1dw *(int*)$rbp\nx/1dw object\n"),
        concat!("$rbp = 20752\n", "*(int*)$rbp = -7\n", "object = 24832\n",),
    );
    let error = engine
        .execute(&Command::Examine(parse_expression("none").unwrap()))
        .unwrap_err();
    assert_eq!(error, Error::Inspection(inspection::Error::Memory(0)));
}

#[test]
fn expressions_add_ints_and_offset_byte_addresses() {
    let mut engine = inspecting();
    assert_eq!(
        transcript(
            &mut engine,
            concat!(
                "print (count + 1)\n",
                "print (count - 7)\n",
                "x/1dw &count\n",
                "x/1dw ((char*)object + 16)\n",
                "x/1dw ((char*)object + 20 - 4)\n",
                "print *(int*)((char*)this + 16)\n",
            )
        ),
        concat!(
            "(count + 1) = 6\n",
            "(count - 7) = -2\n",
            "&count = 5\n",
            "((char*)object + 16) = -7\n",
            "((char*)object + 20 - 4) = -7\n",
            "*(int*)((char*)this + 16) = -7\n",
        ),
    );
    for (command, expected) in [
        ("print (object + 1)", inspection::Error::PointerArithmetic),
        ("x/1dw (&count + 1)", inspection::Error::PointerArithmetic),
        ("x/1dw &5", inspection::Error::NotLvalue),
        ("print (none + 1)", inspection::Error::NotInteger),
    ] {
        assert_eq!(
            set(&mut engine, command),
            Err(Error::Inspection(expected)),
            "{command}"
        );
    }
}

#[test]
fn prints_registers_and_signed_memory_values() {
    let mut engine = running([]);
    engine
        .process
        .write_mem(0x1010, &(-7_i32).to_le_bytes())
        .unwrap();
    assert_eq!(
        transcript(&mut engine, "print $rip\nprint *(int*)((char*)$rip + 16)\n"),
        "$rip = 4096\n*(int*)((char*)$rip + 16) = -7\n",
    );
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
        (Stop::SingleStep, 0x1002),
        (Stop::SingleStep, 0x1004),
        (Stop::SingleStep, 0x100c),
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
    let mut engine = running([(Stop::SingleStep, 0x2000)]);
    assert_eq!(
        engine.execute(&Command::StepInstruction),
        Err(Error::NoLineInfo(0x2000))
    );
}

#[test]
fn break_reports_where_each_location_resolves_and_numbers_them_in_order() {
    let mut engine = running([]);
    assert_eq!(
        transcript(
            &mut engine,
            "break a.lo:3\nbreak bump\nbreak *0x1004\nbreak main\nbreak a.lo:4\n"
        ),
        "Breakpoint 1 at a.lo:3 (main)\n\
         Breakpoint 2 at a.lo:6 (bump)\n\
         Breakpoint 3 at a.lo:3 (main)\n\
         Breakpoint 4 at a.lo:2 (main)\n\
         Breakpoint 5 at a.lo:6 (bump)\n"
    );
}

#[test]
fn break_refuses_locations_outside_the_program() {
    let mut engine = running([]);
    let mut set = |location| engine.execute(&Command::Break(location));
    assert_eq!(
        set(Location::Function("missing".into())),
        Err(Error::NoFunction("missing".into()))
    );
    assert_eq!(
        set(Location::Line {
            file: "a.lo".into(),
            line: 7
        }),
        Err(Error::NoLine {
            file: "a.lo".into(),
            line: 7
        })
    );
    // The C entry point's code has no source lines.
    assert_eq!(
        set(Location::Address(0x2004)),
        Err(Error::NotInProgram(0x2004))
    );
}

#[test]
fn delete_removes_a_breakpoint_once_and_numbers_are_not_reused() {
    let mut engine = running([]);
    assert_eq!(
        transcript(&mut engine, "break a.lo:2\ndelete 1\nbreak a.lo:3\n"),
        "Breakpoint 1 at a.lo:2 (main)\nBreakpoint 2 at a.lo:3 (main)\n"
    );
    assert_eq!(
        engine.execute(&Command::Delete(1)),
        Err(Error::NoBreakpoint(1))
    );
}

#[test]
fn continue_plants_traps_reports_the_hit_and_steps_off_it_to_resume() {
    let mut engine = running([
        // The trap at 0x1004 fires, leaving `rip` past it.
        (Stop::SoftwareBreakpoint, 0x1005),
        // Stepping off the breakpoint, then running to the end.
        (Stop::SingleStep, 0x1008),
        (Stop::Exited(0), 0),
    ]);
    assert_eq!(
        transcript(&mut engine, "break a.lo:3\ncontinue\ncontinue\n"),
        "Breakpoint 1 at a.lo:3 (main)\n\
         Hit breakpoint 1: a.lo:3\n\
         Debuggee exited with code 0\n"
    );
    assert_eq!(engine.process.traps_at_cont, [vec![0x1004], vec![0x1004]]);
}

#[test]
fn the_hit_leaves_the_debuggee_at_the_trap_with_its_code_restored() {
    let mut engine = running([(Stop::SoftwareBreakpoint, 0x1005)]);
    engine.process.memory.insert(0x1004, 0x55);
    transcript(&mut engine, "break a.lo:3\ncontinue\n");
    assert_eq!(engine.process.regs.rip, 0x1004);
    assert_eq!(engine.process.memory[&0x1004], 0x55);
}

#[test]
fn a_step_that_reaches_a_breakpoint_reports_the_hit() {
    let mut engine = running([
        (Stop::SingleStep, 0x1004),
        (Stop::SingleStep, 0x1002),
        (Stop::SingleStep, 0x1004),
    ]);
    assert_eq!(
        transcript(&mut engine, "break a.lo:3\nstepi\n"),
        "Breakpoint 1 at a.lo:3 (main)\nHit breakpoint 1: a.lo:3\n"
    );
    engine.process.regs.rip = 0x1000;
    assert_eq!(
        transcript(&mut engine, "next\n"),
        "Hit breakpoint 1: a.lo:3\n"
    );
}

fn set(engine: &mut Engine<Scripted>, command: &str) -> Result<Vec<Event>> {
    engine.execute(&crate::frontend::parser::parse_command(command).unwrap())
}

#[test]
fn assignments_write_only_the_destination_bytes_and_produce_no_output() {
    for (destination, value, address, bytes) in [
        (
            "count",
            "-2147483648",
            CFA - 32,
            i32::MIN.to_le_bytes().to_vec(),
        ),
        ("n", "2147483647", CFA - 28, i32::MAX.to_le_bytes().to_vec()),
        (
            "count",
            "2147483648",
            CFA - 32,
            i32::MIN.to_le_bytes().to_vec(),
        ),
        (
            "n",
            "-2147483649",
            CFA - 28,
            i32::MAX.to_le_bytes().to_vec(),
        ),
        (
            "*(int*)0x5506",
            "0x100000005",
            0x5506,
            5_i32.to_le_bytes().to_vec(),
        ),
        ("flag", "false", CFA - 33, vec![0]),
        ("flag", "-12", CFA - 33, vec![1]),
        ("this.ready", "true", 0x5120, vec![1]),
        (
            "object.score",
            "-4",
            0x5110,
            (-4_i32).to_le_bytes().to_vec(),
        ),
        (
            "object.peer.score",
            "true",
            0x5210,
            1_i32.to_le_bytes().to_vec(),
        ),
        (
            "*(int*)((char*)object + 16)",
            "-9",
            0x5110,
            (-9_i32).to_le_bytes().to_vec(),
        ),
        (
            "*(int*)0x5506",
            "-1",
            0x5506,
            (-1_i32).to_le_bytes().to_vec(),
        ),
        ("*(int*)$rbp", "17", 0x7000, 17_i32.to_le_bytes().to_vec()),
    ] {
        let mut engine = inspecting();
        let mut expected = engine.process.memory.clone();
        for (offset, byte) in bytes.into_iter().enumerate() {
            expected.insert(address + offset as u64, byte);
        }
        let registers = engine.process.regs().unwrap();
        assert_eq!(
            transcript(&mut engine, &format!("set var {destination} = {value}\n")),
            ""
        );
        assert_eq!(engine.process.memory, expected, "{destination}");
        assert_eq!(engine.process.regs().unwrap(), registers);
    }
}

#[test]
fn assignment_uses_global_locations_and_local_shadowing() {
    let mut engine = inspecting();
    engine.debug.globals = [
        Variable {
            name: "global".into(),
            parameter: false,
            ty: INT,
            location: VariableLocation::Address(0x5600),
        },
        Variable {
            name: "count".into(),
            parameter: false,
            ty: INT,
            location: VariableLocation::Address(0x5610),
        },
    ]
    .into_iter()
    .collect();
    assert!(set(&mut engine, "set var global = -42").unwrap().is_empty());
    assert!(set(&mut engine, "set var count = 7").unwrap().is_empty());
    assert_eq!(
        transcript(&mut engine, "print global\nprint count\n"),
        "global = -42\ncount = 7\n"
    );
    assert!(!engine.process.memory.contains_key(&0x5610));
}

#[test]
fn assignment_updates_each_register_without_changing_other_state() {
    for name in [
        "rax", "rbx", "rcx", "rdx", "rsi", "rdi", "rbp", "rsp", "r8", "r9", "r10", "r11", "r12",
        "r13", "r14", "r15", "rip", "eflags", "rflags",
    ] {
        let mut engine = inspecting();
        let memory = engine.process.memory.clone();
        let before = engine.process.regs().unwrap();
        assert!(
            set(
                &mut engine,
                &format!("set var ${name} = -9223372036854775808")
            )
            .unwrap()
            .is_empty()
        );
        let mut after = engine.process.regs().unwrap();
        assert_eq!(arch::named_register(&after, name), Some(1_u64 << 63));
        *arch::named_register_mut(&mut after, name).unwrap() =
            arch::named_register(&before, name).unwrap();
        assert_eq!(after, before);
        assert_eq!(engine.process.memory, memory);
    }
}

#[test]
fn invalid_assignments_leave_memory_and_registers_unchanged() {
    use inspection::Error as I;
    for (command, expected) in [
        ("set var object = 0", I::ReferenceAssignment),
        ("set var missing = 1", I::UnknownVariable("missing".into())),
        ("set var $eax = 1", I::UnknownRegister("eax".into())),
        ("set var none.score = 1", I::Memory(0)),
        ("set var count.score = 1", I::NotReference),
        (
            "set var object.missing = 1",
            I::UnknownField {
                class: "Child".into(),
                field: "missing".into(),
            },
        ),
        ("set var *(int*)0 = 1", I::Memory(0)),
    ] {
        let mut engine = inspecting();
        let memory = engine.process.memory.clone();
        let registers = engine.process.regs().unwrap();
        assert_eq!(
            set(&mut engine, command),
            Err(Error::Inspection(expected)),
            "{command}"
        );
        assert_eq!(engine.process.memory, memory);
        assert_eq!(engine.process.regs().unwrap(), registers);
    }
}

#[test]
fn assignment_validates_direct_ast_input_and_address_overflow() {
    use crate::command::{BinOp, Expr, Expression, Literal};
    for (destination, expected) in [
        (Expr::Int(5), inspection::Error::NotAssignable),
        (
            Expr::IntAt(Box::new(Expr::Int(-1))),
            inspection::Error::AddressOverflow,
        ),
        (
            Expr::IntAt(Box::new(Expr::Binary(
                BinOp::Add,
                Box::new(Expr::BytePointer(Box::new(Expr::Int(-1)))),
                Box::new(Expr::Int(1)),
            ))),
            inspection::Error::AddressOverflow,
        ),
    ] {
        let mut engine = inspecting();
        let memory = engine.process.memory.clone();
        assert_eq!(
            engine.execute(&Command::SetVar {
                lvalue: Expression {
                    expr: destination,
                    text: String::new()
                },
                value: Literal::Int(1),
            }),
            Err(Error::Inspection(expected))
        );
        assert_eq!(engine.process.memory, memory);
    }
}

#[test]
fn assignment_requires_a_running_debuggee() {
    for state in [State::Loaded, State::Exited] {
        let mut engine = inspecting();
        engine.state = state;
        assert_eq!(
            set(&mut engine, "set var count = 1"),
            Err(Error::NotRunning)
        );
    }
}

#[test]
fn memory_locations_retain_addresses_and_types_across_frames() {
    let mut engine = inspecting();
    for (expr, address, value) in [
        ("count", CFA - 32, Value::Int(5)),
        ("n", CFA - 28, Value::Int(3)),
        ("flag", CFA - 33, Value::Bool(true)),
        ("object.score", 0x5110, Value::Int(-7)),
        ("this.ready", 0x5120, Value::Bool(true)),
        ("*(int*)0x5110", 0x5110, Value::Int(-7)),
    ] {
        let location = engine
            .inspect()
            .unwrap()
            .memory_location(&parse_expression(expr).unwrap().expr)
            .unwrap();
        assert_eq!(location.address, address);
        engine.process.regs.rip = 0x2000;
        assert_eq!(
            location
                .read(&mut engine.process, &engine.debug)
                .unwrap()
                .value,
            value
        );
        engine.process.regs.rip = 0x1004;
    }
    for expr in ["$rax", "$rbx"] {
        assert_eq!(
            engine
                .inspect()
                .unwrap()
                .memory_location(&parse_expression(expr).unwrap().expr),
            Err(inspection::Error::NotWatchMemory)
        );
    }
}

#[test]
fn watches_validate_alignment_and_reuse_freed_slots() {
    let mut engine = inspecting();
    let mut watches = watchpoints::Watchpoints::default();
    let location = inspection::MemoryLocation {
        address: 0x5110,
        kind: inspection::MemoryKind::Int,
    };
    for id in 1..=4 {
        watches
            .add(
                &mut engine.process,
                &engine.debug,
                id,
                "watch".into(),
                location,
            )
            .unwrap();
    }
    assert!(matches!(
        watches.add(
            &mut engine.process,
            &engine.debug,
            5,
            "full".into(),
            location
        ),
        Err(watchpoints::Error::Capacity)
    ));
    watches.delete(&mut engine.process, 1, false).unwrap();
    watches
        .add(
            &mut engine.process,
            &engine.debug,
            5,
            "reuse".into(),
            location,
        )
        .unwrap();
    assert_eq!(watches.records.last().unwrap().slot, 0);
    let unaligned = inspection::MemoryLocation {
        address: 0x5111,
        ..location
    };
    watches.delete(&mut engine.process, 5, false).unwrap();
    assert!(matches!(
        watches.add(
            &mut engine.process,
            &engine.debug,
            6,
            "bad".into(),
            unaligned
        ),
        Err(watchpoints::Error::Alignment(4))
    ));
    assert_eq!(watches.records.len(), 3);
}

#[test]
fn hardware_install_delete_and_failure_preserve_watches_and_ids() {
    let mut engine = inspecting();
    assert_eq!(
        transcript(
            &mut engine,
            "break main\nwatch count\nwatch flag\nwatch this.score\nwatch this.ready\n"
        ),
        "Breakpoint 1 at a.lo:2 (main)\nHardware watchpoint 2: count\nHardware watchpoint 3: flag\nHardware watchpoint 4: this.score\nHardware watchpoint 5: this.ready\n"
    );
    let full = engine.process.debug_regs;
    assert!(matches!(
        set(&mut engine, "watch n"),
        Err(Error::Watch(watchpoints::Error::Capacity))
    ));
    assert_eq!(engine.process.debug_regs, full);
    set(&mut engine, "delete 3").unwrap();
    let before = engine.process.debug_regs;
    engine.process.fail_debug_write = Some(7);
    assert!(set(&mut engine, "watch n").is_err());
    assert_eq!(engine.next_number, 6);
    assert_eq!(engine.watches.records.len(), 3);
    assert_eq!(engine.process.debug_regs[7], before[7]);
    assert!(set(&mut engine, "delete 2").is_err());
    assert_eq!(engine.watches.records.len(), 3);
    engine.process.fail_debug_write = None;
    assert_eq!(
        transcript(&mut engine, "watch n\n"),
        "Hardware watchpoint 6: n\n"
    );
    assert_eq!(engine.watches.records.last().unwrap().slot, 1);
    assert_eq!(engine.process.debug_regs[0], before[0]);
    assert_eq!(engine.process.debug_regs[2], before[2]);
    engine.state = State::Exited;
    engine.process.fail_debug_write = Some(7);
    set(&mut engine, "delete 2").unwrap();
}

#[test]
fn unchanged_watch_continues_but_completes_requested_steps() {
    for command in [Command::StepInstruction, Command::Step, Command::Next] {
        let mut engine = inspecting();
        set(&mut engine, "watch count").unwrap();
        engine.process.regs.rip = 0x1000;
        engine.process.stops.push_back((Stop::SingleStep, 0x1004));
        engine.process.effects.push_back((1, vec![]));
        assert_eq!(
            engine.execute(&command).unwrap(),
            vec![Event::Stopped(loc(3))]
        );
        assert_eq!(engine.process.resumes, 1);
    }
    let mut engine = inspecting();
    set(&mut engine, "watch count").unwrap();
    engine
        .process
        .stops
        .extend([(Stop::HardwareTrap, 0x1008), (Stop::Exited(0), 0)]);
    engine.process.effects.push_back((1, vec![]));
    assert_eq!(
        engine.execute(&Command::Continue).unwrap(),
        vec![Event::Exited(0)]
    );
    assert_eq!(engine.process.resumes, 2);
}

#[test]
fn set_var_refreshes_watched_values() {
    let mut engine = inspecting();
    set(&mut engine, "watch count").unwrap();
    set(&mut engine, "set var count = 9").unwrap();
    assert_eq!(engine.watches.records[0].value, Value::Int(9));
    assert!(transcript(&mut engine, "set var count = 9\n").is_empty());
}

#[test]
fn repair_step_processes_watch_without_rewinding_or_running_again() {
    let mut engine = inspecting();
    set(&mut engine, "watch count").unwrap();
    set(&mut engine, "break *0x1004").unwrap();
    engine.process.stops.push_back((Stop::HardwareTrap, 0x1005));
    engine
        .process
        .effects
        .push_back((1, vec![(CFA - 32, 6_i32.to_le_bytes().to_vec())]));
    assert!(matches!(
        engine.execute(&Command::Continue).unwrap().as_slice(),
        [Event::WatchpointHit { n: 1, .. }]
    ));
    assert_eq!(engine.watches.records[0].value, Value::Int(6));
    assert_eq!(engine.process.regs.rip, 0x1005);
    assert_eq!(engine.process.resumes, 1);
    assert!(engine.process.traps().is_empty());
}

#[test]
fn unknown_traps_are_not_swallowed() {
    let mut engine = inspecting();
    set(&mut engine, "watch count").unwrap();
    engine
        .process
        .stops
        .push_back((Stop::OtherTrap(-6), 0x1008));
    assert_eq!(
        engine.execute(&Command::Continue).unwrap(),
        vec![Event::StoppedBySignal(Signal::SIGTRAP)]
    );
    assert_eq!(engine.process.resumes, 1);
}

#[test]
fn simultaneous_changes_report_in_id_order_after_slot_reuse() {
    let mut engine = inspecting();
    transcript(
        &mut engine,
        "watch count\nwatch this.score\ndelete 1\nwatch *(int*)0x5110\n",
    );
    engine.process.regs.rip = 0x1000;
    engine.process.stops.push_back((Stop::HardwareTrap, 0x1004));
    engine
        .process
        .effects
        .push_back((3, vec![(0x5110, 8_i32.to_le_bytes().to_vec())]));
    assert_eq!(
        transcript(&mut engine, "continue\n"),
        concat!(
            "Hit watchpoint 2: this.score at a.lo:3\nOld value = -7\nNew value = 8\n",
            "Hit watchpoint 3: *(int*)0x5110 at a.lo:3\nOld value = -7\nNew value = 8\n"
        )
    );
    assert_eq!(engine.process.regs.rip, 0x1004);
    engine.process.stops.push_back((Stop::HardwareTrap, 0x1008));
    engine
        .process
        .effects
        .push_back((3, vec![(0x5110, 9_i32.to_le_bytes().to_vec())]));
    let events = engine.execute(&Command::Continue).unwrap();
    assert!(matches!(
        &events[0],
        Event::WatchpointHit {
            old: Value::Int(8),
            new: Value::Int(9),
            ..
        }
    ));
}

#[test]
fn a_store_by_the_runtime_reports_where_liveoak_code_resumes() {
    let mut engine = inspecting();
    set(&mut engine, "watch object.peer").unwrap();
    // The write barrier, a helper without a subprogram, called from line 2
    // of `main` with a return address on that line.
    engine.process.regs.rbp = 0x6e00;
    pointer(&mut engine, 0x6e00, 0x7000);
    pointer(&mut engine, 0x6e08, 0x1002);
    engine.process.stops.push_back((Stop::HardwareTrap, 0x1028));
    engine
        .process
        .effects
        .push_back((1, vec![(0x5128, 0_u64.to_le_bytes().to_vec())]));
    assert_eq!(
        transcript(&mut engine, "continue\n"),
        concat!(
            "Hit watchpoint 1: object.peer at a.lo:2\n",
            "Old value = Base@<heap> (score = 2, label = null)\nNew value = null\n",
        )
    );
}

#[test]
fn a_watch_that_stops_at_a_breakpoint_reports_both() {
    let mut engine = inspecting();
    set(&mut engine, "watch count").unwrap();
    set(&mut engine, "break *0x1004").unwrap();
    engine.process.regs.rip = 0x1000;
    engine
        .process
        .stops
        .extend([(Stop::HardwareTrap, 0x1004), (Stop::SingleStep, 0x1008)]);
    engine
        .process
        .effects
        .push_back((1, vec![(CFA - 32, 6_i32.to_le_bytes().to_vec())]));
    assert_eq!(
        transcript(&mut engine, "continue\nstepi\n"),
        concat!(
            "Hit watchpoint 1: count at a.lo:3\nOld value = 5\nNew value = 6\n",
            "Hit breakpoint 2: a.lo:3\n",
            "Stopped: a.lo:3\n"
        )
    );
}

#[test]
fn a_breakpoint_set_before_the_watch_is_reported_first() {
    let mut engine = inspecting();
    set(&mut engine, "break *0x1004").unwrap();
    set(&mut engine, "watch count").unwrap();
    engine.process.regs.rip = 0x1000;
    engine.process.stops.push_back((Stop::HardwareTrap, 0x1004));
    engine
        .process
        .effects
        .push_back((1, vec![(CFA - 32, 6_i32.to_le_bytes().to_vec())]));
    assert_eq!(
        transcript(&mut engine, "continue\n"),
        concat!(
            "Hit breakpoint 1: a.lo:3\n",
            "Hit watchpoint 2: count at a.lo:3\nOld value = 5\nNew value = 6\n",
        )
    );
}

#[test]
fn changed_watches_interrupt_all_steps_and_use_debugger_edits_as_baseline() {
    for command in [
        Command::Continue,
        Command::StepInstruction,
        Command::Step,
        Command::Next,
    ] {
        let mut engine = inspecting();
        set(&mut engine, "watch flag").unwrap();
        set(&mut engine, "set var flag = false").unwrap();
        engine.process.stops.push_back((Stop::HardwareTrap, 0x1008));
        engine
            .process
            .effects
            .push_back((1, vec![(CFA - 33, vec![1])]));
        assert_eq!(
            engine.execute(&command).unwrap(),
            vec![Event::WatchpointHit {
                n: 1,
                expr: "flag".into(),
                loc: loc(3),
                old: Value::Bool(false),
                new: Value::Bool(true),
            }]
        );
        assert_eq!(engine.process.resumes, 1);
    }
}

#[test]
fn next_reports_a_watch_inside_its_temporary_return_breakpoint_path() {
    let mut engine = inspecting();
    set(&mut engine, "watch this.score").unwrap();
    // A five-byte call from 0x1004 pushes 0x1009, entering bump.
    engine.process.regs.rsp = 0x7008;
    engine
        .process
        .write_mem(0x7000, &0x1009_u64.to_le_bytes())
        .unwrap();
    engine.process.stack_at_wait.extend([0x7000, 0x7000]);
    engine
        .process
        .stops
        .extend([(Stop::SingleStep, 0x1010), (Stop::HardwareTrap, 0x1018)]);
    engine.process.effects.extend([
        (0, vec![]),
        (1, vec![(0x5110, 4_i32.to_le_bytes().to_vec())]),
    ]);
    assert_eq!(
        engine.execute(&Command::Next).unwrap(),
        vec![Event::WatchpointHit {
            n: 1,
            expr: "this.score".into(),
            loc: loc(6),
            old: Value::Int(-7),
            new: Value::Int(4),
        }]
    );
    assert!(!engine.breakpoints.has_site(0x1009));
    assert!(engine.process.traps().is_empty());
    assert_eq!(engine.process.regs.rip, 0x1018);
}

#[test]
fn command_rejections_and_address_install_failure_leave_no_logical_watch() {
    let mut engine = inspecting();
    for expr in ["$rax", "*(int*)0x5111", "*(int*)0"] {
        assert!(set(&mut engine, &format!("watch {expr}")).is_err());
        assert!(engine.watches.records.is_empty());
        assert_eq!(engine.next_number, 1);
    }
    engine.process.fail_debug_write = Some(0);
    assert!(set(&mut engine, "watch count").is_err());
    assert!(engine.watches.records.is_empty());
    assert_eq!(engine.process.debug_regs[7], 0);
    assert_eq!(engine.next_number, 1);
}

#[test]
fn unchanged_internal_hits_do_not_refresh_or_hide_the_next_change() {
    let mut engine = inspecting();
    set(&mut engine, "watch count").unwrap();
    set(&mut engine, "set var count = 9").unwrap();
    engine
        .process
        .stops
        .extend([(Stop::HardwareTrap, 0x1008), (Stop::HardwareTrap, 0x100c)]);
    engine.process.effects.extend([
        (1, vec![]),
        (1, vec![(CFA - 32, 10_i32.to_le_bytes().to_vec())]),
    ]);
    assert_eq!(
        engine.execute(&Command::Continue).unwrap(),
        vec![Event::WatchpointHit {
            n: 1,
            expr: "count".into(),
            loc: loc(3),
            old: Value::Int(9),
            new: Value::Int(10),
        }]
    );
    assert_eq!(engine.process.resumes, 2);
}

#[test]
fn boolean_watches_compare_values() {
    let mut engine = inspecting();
    set(&mut engine, "watch flag").unwrap();
    // Any nonzero byte is still true.
    engine.process.write_mem(CFA - 33, &[2]).unwrap();
    assert!(
        engine
            .watches
            .hits(&mut engine.process, &engine.debug, 1)
            .unwrap()
            .is_empty()
    );
    engine.process.write_mem(CFA - 33, &[0]).unwrap();
    assert_eq!(
        engine
            .watches
            .hits(&mut engine.process, &engine.debug, 1)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn refresh_is_atomic_across_all_active_baselines() {
    let mut engine = inspecting();
    set(&mut engine, "watch count").unwrap();
    set(&mut engine, "watch flag").unwrap();
    engine.process.fail_read = Some(CFA - 33);
    assert!(set(&mut engine, "set var count = 12").is_err());
    assert_eq!(engine.watches.records[0].value, Value::Int(5));
    assert_eq!(engine.watches.records[1].value, Value::Bool(true));
}

fn pointer(engine: &mut Engine<Scripted>, address: u64, value: u64) {
    engine
        .process
        .write_mem(address, &value.to_le_bytes())
        .unwrap();
}

fn watch_hits(engine: &mut Engine<Scripted>, status: u64) -> Vec<watchpoints::Change> {
    engine
        .watches
        .hits(&mut engine.process, &engine.debug, status)
        .unwrap()
}

#[test]
fn reference_locations_cover_locals_parameters_globals_and_nested_fields() {
    let mut engine = inspecting();
    for (expr, address) in [
        ("object", CFA - 56),
        ("text", CFA - 48),
        ("this", CFA - 24),
        ("out", 0x5300),
        ("object.peer", 0x5128),
        ("object.peer.label", 0x5218),
    ] {
        let location = engine
            .inspect()
            .unwrap()
            .memory_location(&parse_expression(expr).unwrap().expr)
            .unwrap();
        assert_eq!(location.address, address);
        assert_eq!(location.kind, inspection::MemoryKind::Reference);
        assert_eq!(location.width(), 8);
        let expected = engine
            .inspect()
            .unwrap()
            .evaluate(&parse_expression(expr).unwrap().expr)
            .unwrap();
        engine.process.regs.rip = 0x2000;
        assert_eq!(
            location
                .read(&mut engine.process, &engine.debug)
                .unwrap()
                .value,
            expected
        );
        engine.process.regs.rip = 0x1004;
    }
    // A String parameter uses the same location and full expression rendering.
    let mut engine = unwinding();
    set(&mut engine, "watch text").unwrap();
    assert_eq!(engine.watches.records[0].value, Value::Str("hi\n".into()));
}

#[test]
fn references_compare_identity_and_keep_old_rendered_snapshots() {
    let mut engine = inspecting();
    set(&mut engine, "watch none").unwrap();
    pointer(&mut engine, CFA - 64, 0x5200);
    let first = watch_hits(&mut engine, 1).remove(0);
    assert_eq!(first.old, Value::Null);
    assert_eq!(
        first.new,
        Value::Object {
            class: "Base".into(),
            fields: vec![
                ("score".into(), Value::Int(2)),
                ("label".into(), Value::Null),
            ]
        }
    );
    // A distinct Base with identical fields must still report.
    pointer(&mut engine, 0x5500, 0x6200);
    engine
        .process
        .write_mem(0x5510, &2_i32.to_le_bytes())
        .unwrap();
    pointer(&mut engine, 0x5518, 0);
    pointer(&mut engine, CFA - 64, 0x5500);
    let identical = watch_hits(&mut engine, 1).remove(0);
    assert_eq!(identical.old, identical.new);
    assert_eq!(identical.old, first.new);
    // Pointee mutation and rewriting the same pointer are not changes.
    engine
        .process
        .write_mem(0x5510, &99_i32.to_le_bytes())
        .unwrap();
    assert!(watch_hits(&mut engine, 0).is_empty());
    pointer(&mut engine, CFA - 64, 0x5500);
    assert!(watch_hits(&mut engine, 1).is_empty());
    // Old rendering is retained even when the old object becomes unreadable.
    engine.process.fail_read = Some(0x5500);
    pointer(&mut engine, CFA - 64, 0);
    let last = watch_hits(&mut engine, 1).remove(0);
    assert_eq!(last.old, first.new);
    assert_eq!(last.new, Value::Null);
}

#[test]
fn strings_compare_pointers_even_when_text_matches() {
    let mut engine = inspecting();
    set(&mut engine, "watch text").unwrap();
    pointer(&mut engine, 0x5500, 0x6000);
    engine
        .process
        .write_mem(0x5510, &3_u32.to_le_bytes())
        .unwrap();
    engine.process.write_mem(0x5514, b"hi\n").unwrap();
    pointer(&mut engine, CFA - 48, 0x5500);
    let change = watch_hits(&mut engine, 1).remove(0);
    assert_eq!(change.old, Value::Str("hi\n".into()));
    assert_eq!(change.new, change.old);
    engine.process.write_mem(0x5514, b"bye").unwrap();
    assert!(watch_hits(&mut engine, 1).is_empty());
    pointer(&mut engine, CFA - 48, 0);
    let change = watch_hits(&mut engine, 1).remove(0);
    assert_eq!(change.old, Value::Str("hi\n".into()));
    assert_eq!(change.new, Value::Null);
}

#[test]
fn nested_reference_watch_keeps_its_original_slot() {
    let mut engine = inspecting();
    set(&mut engine, "watch object.peer.label").unwrap();
    pointer(&mut engine, 0x5128, 0); // Break the intermediate chain.
    pointer(&mut engine, CFA - 56, 0);
    assert_eq!(engine.watches.records[0].location.address, 0x5218);
    pointer(&mut engine, 0x5218, 0x5000);
    let change = watch_hits(&mut engine, 1).remove(0);
    assert_eq!(change.old, Value::Null);
    assert_eq!(change.new, Value::Str("hi\n".into()));
}

#[test]
fn reference_slots_use_eight_bytes_and_share_capacity_and_id_order() {
    let mut engine = inspecting();
    transcript(
        &mut engine,
        "watch count\nwatch object\nwatch object.peer\nwatch text\n",
    );
    for slot in 1..4 {
        assert_eq!(
            (engine.process.debug_regs[7] >> (16 + slot * 4)) & 15,
            0b1001
        );
    }
    assert!(matches!(
        set(&mut engine, "watch none"),
        Err(Error::Watch(watchpoints::Error::Capacity))
    ));
    set(&mut engine, "delete 1").unwrap();
    set(&mut engine, "watch object").unwrap();
    assert_eq!(engine.watches.records[3].slot, 0);
    pointer(&mut engine, CFA - 56, 0);
    let changes = watch_hits(&mut engine, 0b11);
    assert_eq!(changes.iter().map(|c| c.number).collect::<Vec<_>>(), [2, 5]);
    set(&mut engine, "delete 5").unwrap();
    let bad = inspection::MemoryLocation {
        address: 0x5214,
        kind: inspection::MemoryKind::Reference,
    };
    assert_eq!(
        engine
            .watches
            .add(&mut engine.process, &engine.debug, 6, "bad".into(), bad),
        Err(watchpoints::Error::Alignment(8))
    );
    assert_eq!(engine.watches.records.len(), 3);
}

#[test]
fn unreadable_pointees_report_changes_but_unreadable_slots_are_atomic_errors() {
    let mut engine = inspecting();
    pointer(&mut engine, CFA - 64, 1);
    set(&mut engine, "watch none").unwrap();
    let unavailable = Value::Unavailable("reference cannot be rendered".into());
    assert_eq!(engine.watches.records[0].value, unavailable);
    pointer(&mut engine, CFA - 64, 2);
    let change = watch_hits(&mut engine, 1).remove(0);
    assert_eq!(change.old, unavailable);
    assert_eq!(change.new, unavailable);
    pointer(&mut engine, CFA - 64, 0);
    assert_eq!(watch_hits(&mut engine, 1)[0].new, Value::Null);
    set(&mut engine, "watch count").unwrap();
    pointer(&mut engine, CFA - 64, 0x5200);
    engine.process.fail_read = Some(CFA - 32);
    assert!(
        engine
            .watches
            .hits(&mut engine.process, &engine.debug, 3)
            .is_err()
    );
    assert_eq!(engine.watches.records[0].value, Value::Null);
    assert_eq!(engine.watches.records[0].bits, 0);
    assert!(set(&mut engine, "set var count = 1").is_err());
    assert_eq!(engine.watches.records[0].value, Value::Null);
    engine.process.fail_read = Some(CFA - 64);
    set(&mut engine, "delete 1").unwrap();
    assert!(set(&mut engine, "watch none").is_err());
    assert_eq!(engine.next_number, 3);
}

#[test]
fn reference_snapshot_is_not_refreshed_in_internal_resume_loops() {
    let mut engine = inspecting();
    set(&mut engine, "watch object.peer").unwrap();
    // A debugger edit to the pointee refreshes its snapshot.
    set(&mut engine, "set var object.peer.score = 7").unwrap();
    engine
        .process
        .stops
        .extend([(Stop::HardwareTrap, 0x1002), (Stop::HardwareTrap, 0x1004)]);
    engine.process.effects.extend([
        (1, vec![(0x5210, 99_i32.to_le_bytes().to_vec())]),
        (1, vec![(0x5128, 0_u64.to_le_bytes().to_vec())]),
    ]);
    set(&mut engine, "break a.lo:3").unwrap();
    assert_eq!(
        transcript(&mut engine, "continue\n"),
        concat!(
            "Hit watchpoint 1: object.peer at a.lo:3\n",
            "Old value = Base@<heap> (score = 7, label = null)\nNew value = null\n",
            "Hit breakpoint 2: a.lo:3\n",
        )
    );
    assert_eq!(engine.process.resumes, 2);
    assert_eq!(engine.process.regs.rip, 0x1004);
}

#[test]
fn a_reference_snapshot_survives_stops_until_the_pointer_changes() {
    let mut engine = inspecting();
    set(&mut engine, "watch object.peer").unwrap();
    set(&mut engine, "break a.lo:3").unwrap();
    engine.process.regs.rip = 0x1000;
    // The pointee changes before the breakpoint, then the pointer after
    // the step over it.
    engine.process.stops.extend([
        (Stop::SoftwareBreakpoint, 0x1005),
        (Stop::SingleStep, 0x1006),
        (Stop::HardwareTrap, 0x1008),
    ]);
    engine.process.effects.extend([
        (0, vec![(0x5210, 99_i32.to_le_bytes().to_vec())]),
        (0, vec![]),
        (1, vec![(0x5128, 0_u64.to_le_bytes().to_vec())]),
    ]);
    assert_eq!(
        transcript(&mut engine, "continue\ncontinue\n"),
        concat!(
            "Hit breakpoint 2: a.lo:3\n",
            "Hit watchpoint 1: object.peer at a.lo:3\n",
            "Old value = Base@<heap> (score = 2, label = null)\nNew value = null\n",
        )
    );
}

#[test]
fn mixed_scalar_and_reference_hits_keep_order_and_snapshots() {
    let mut engine = inspecting();
    transcript(&mut engine, "watch count\nwatch none\n");
    engine.process.stops.push_back((Stop::HardwareTrap, 0x1008));
    engine.process.effects.push_back((
        3,
        vec![
            (CFA - 32, 6_i32.to_le_bytes().to_vec()),
            (CFA - 64, 0x5200_u64.to_le_bytes().to_vec()),
        ],
    ));
    assert_eq!(
        transcript(&mut engine, "continue\n"),
        concat!(
            "Hit watchpoint 1: count at a.lo:3\nOld value = 5\nNew value = 6\n",
            "Hit watchpoint 2: none at a.lo:3\nOld value = null\n",
            "New value = Base@<heap> (score = 2, label = null)\n",
        )
    );
}
