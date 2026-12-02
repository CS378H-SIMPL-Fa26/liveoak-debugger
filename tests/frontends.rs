use std::collections::VecDeque;
use std::io::{self, Cursor};

use liveoak_debugger::command::{BinOp, Command, Expr, Literal, Location};
use liveoak_debugger::frontend::parser::{parse_command, parse_expression, parse_value};
use liveoak_debugger::frontend::{Executor, LineReader, PROMPT, run_batch, run_repl};
use liveoak_debugger::transcript::{Event, Frame, SourceLoc, Value, write_event};
use rustyline::error::ReadlineError;

fn loc(line: u32) -> SourceLoc {
    SourceLoc {
        file: "test_18.lo".into(),
        line,
    }
}

#[test]
fn parses_every_graded_command_form() {
    let fixtures = [
        ("run", Command::Run),
        ("continue", Command::Continue),
        (
            "break main",
            Command::Break(Location::Function("main".into())),
        ),
        (
            "break /tmp/a.lo:19",
            Command::Break(Location::Line {
                file: "/tmp/a.lo".into(),
                line: 19,
            }),
        ),
        (
            "break *0x401000",
            Command::Break(Location::Address(0x401000)),
        ),
        ("break *4096", Command::Break(Location::Address(4096))),
        ("delete 1", Command::Delete(1)),
        ("stepi", Command::StepInstruction),
        ("step", Command::Step),
        ("next", Command::Next),
        ("backtrace", Command::Backtrace),
        ("info locals", Command::InfoLocals),
        ("print c", Command::Print(parse_expression("c").unwrap())),
        (
            "x/1dw $rax",
            Command::Examine(parse_expression("$rax").unwrap()),
        ),
        (
            "watch this.radius",
            Command::Watch(parse_expression("this.radius").unwrap()),
        ),
        (
            "set var c.radius = -4",
            Command::SetVar {
                lvalue: parse_expression("c.radius").unwrap(),
                value: Literal::Int(-4),
            },
        ),
    ];
    for (input, expected) in fixtures {
        assert_eq!(parse_command(input).unwrap(), expected, "{input}");
    }
}

#[test]
fn expressions_preserve_spelling_and_parse_address_forms() {
    fn name(name: &str) -> Box<Expr> {
        Box::new(Expr::Name(name.into()))
    }
    fn int_at_offset(base: Expr, offset: i64) -> Expr {
        Expr::IntAt(Box::new(Expr::Binary(
            BinOp::Add,
            Box::new(Expr::BytePointer(Box::new(base))),
            Box::new(Expr::Int(offset)),
        )))
    }
    let expression = parse_expression("  *(int*)((char*)c + 16)  ").unwrap();
    assert_eq!(expression.text, "*(int*)((char*)c + 16)");
    assert_eq!(expression.expr, int_at_offset(Expr::Name("c".into()), 16));
    assert_eq!(
        parse_expression("* ( int * ) ( ( char * ) this.data + 8 )")
            .unwrap()
            .expr,
        int_at_offset(Expr::Field(name("this"), "data".into()), 8)
    );
    assert_eq!(
        parse_expression("*(int*)((char*)$rbp + 0x10)")
            .unwrap()
            .expr,
        int_at_offset(Expr::Register("rbp".into()), 16)
    );
    assert_eq!(
        parse_expression("*(int*)0x1000").unwrap().expr,
        Expr::IntAt(Box::new(Expr::Int(4096)))
    );
    assert_eq!(
        parse_expression("a.b.c").unwrap().expr,
        Expr::Field(Box::new(Expr::Field(name("a"), "b".into())), "c".into())
    );
    assert_eq!(
        parse_expression("(pos + neg)").unwrap().expr,
        Expr::Binary(BinOp::Add, name("pos"), name("neg"))
    );
    assert_eq!(
        parse_expression("a - b + 1").unwrap().expr,
        Expr::Binary(
            BinOp::Add,
            Box::new(Expr::Binary(BinOp::Sub, name("a"), name("b"))),
            Box::new(Expr::Int(1))
        )
    );
    assert_eq!(
        parse_expression("&s").unwrap().expr,
        Expr::AddressOf(name("s"))
    );
    assert_eq!(
        parse_expression("((char*)p + 24)").unwrap().expr,
        Expr::Binary(
            BinOp::Add,
            Box::new(Expr::BytePointer(name("p"))),
            Box::new(Expr::Int(24))
        )
    );
}

#[test]
fn set_var_values_are_signed_integers_or_booleans() {
    assert_eq!(parse_value("true").unwrap(), Literal::Bool(true));
    assert_eq!(parse_value("false").unwrap(), Literal::Bool(false));
    assert_eq!(parse_value("0x10").unwrap(), Literal::Int(16));
    assert_eq!(
        parse_value("-9223372036854775808").unwrap(),
        Literal::Int(i64::MIN)
    );
}

#[test]
fn rejects_malformed_commands_and_expressions_without_panicking() {
    for input in [
        "",
        "run extra",
        "delete",
        "delete 0",
        "delete -1",
        "delete 4294967296",
        "break",
        "break :2",
        "break a.lo:0",
        "break a.lo:-1",
        "break a.lo:abc",
        "break *0x10000000000000000",
        "info",
        "print",
        "set var x",
        "set var x =",
        "set var x == 1",
        "print a b",
        "print $",
        "print a.",
        "print *(long*)x",
        "print *(int*)((char*)c +)",
        "set var x = 9223372036854775808",
        "set var x = -9223372036854775809",
        "set var x = +1",
        "set var x = y",
        "set var x = $rax",
        "print -1",
        "print true",
        "print null",
        "print (a.b).c",
        "print $rax.f",
        "print *(int*)((char*)c + -8)",
        "print *(int*)((char*)c + 16).f",
        "print (char)c",
        "print (c",
        "print c +",
        "print &",
        "print c & d",
        "print *(int*)",
        "print 0xg",
        "continue now",
    ] {
        assert!(parse_command(input).is_err(), "accepted {input:?}");
    }
    let deeply_nested = format!("{}c{}", "(".repeat(100), ")".repeat(100));
    assert!(parse_expression(&deeply_nested).is_err());
}

struct FakeExecutor {
    responses: VecDeque<Result<Vec<Event>, &'static str>>,
    commands: Vec<Command>,
}
impl FakeExecutor {
    fn new(responses: impl IntoIterator<Item = Result<Vec<Event>, &'static str>>) -> Self {
        Self {
            responses: responses.into_iter().collect(),
            commands: Vec::new(),
        }
    }
}
impl Executor for FakeExecutor {
    type Error = &'static str;
    fn execute(&mut self, command: &Command) -> Result<Vec<Event>, Self::Error> {
        self.commands.push(command.clone());
        self.responses.pop_front().expect("unexpected backend call")
    }
}

#[test]
fn batch_reproduces_the_spec_example_byte_for_byte() {
    let mut engine = FakeExecutor::new([
        Ok(vec![Event::BreakpointSet {
            n: 1,
            loc: loc(19),
            function: "main".into(),
        }]),
        Ok(vec![Event::BreakpointHit { n: 1, loc: loc(19) }]),
        Ok(vec![Event::Backtrace(vec![Frame {
            index: 0,
            function: "main".into(),
            args: vec![],
            loc: loc(19),
        }])]),
        Ok(vec![Event::Value {
            expr: "c".into(),
            value: Value::Null,
        }]),
        Ok(vec![Event::Stopped(loc(20))]),
        Ok(vec![Event::Value {
            expr: "c".into(),
            value: Value::Object {
                class: "circle".into(),
                fields: vec![("radius".into(), Value::Int(4))],
            },
        }]),
        Ok(vec![Event::Exited(48)]),
    ]);
    let mut out = Vec::new();
    run_batch(Cursor::new("# example\n\nbreak test_18.lo:19\r\nrun\nbacktrace\nprint c\nnext\nprint c\ncontinue\n"), &mut engine, &mut out).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        concat!(
            "Breakpoint 1 at test_18.lo:19 (main)\n",
            "Hit breakpoint 1: test_18.lo:19\n",
            "#0  main () at test_18.lo:19\n",
            "c = null\n",
            "Stopped: test_18.lo:20\n",
            "c = circle@<heap> (radius = 4)\n",
            "Debuggee exited with code 48\n"
        )
    );
    assert!(engine.responses.is_empty());
}

#[test]
fn silent_commands_and_multiple_events_use_only_engine_output() {
    let mut engine = FakeExecutor::new([
        Ok(vec![]),
        Ok(vec![]),
        Ok(vec![Event::Stopped(loc(2)), Event::Exited(0)]),
    ]);
    let mut out = Vec::new();
    run_batch(
        Cursor::new("delete 1\nset var x = 3\ncontinue\n"),
        &mut engine,
        &mut out,
    )
    .unwrap();
    assert_eq!(out, b"Stopped: test_18.lo:2\nDebuggee exited with code 0\n");
}

#[test]
fn batch_stops_on_parse_or_engine_errors_with_original_line_numbers() {
    let mut engine = FakeExecutor::new([]);
    let mut out = Vec::new();
    let err = run_batch(
        Cursor::new("# comment\n\nnot-a-command\nrun\n"),
        &mut engine,
        &mut out,
    )
    .unwrap_err();
    assert_eq!(err.line, 3);
    assert!(engine.commands.is_empty());
    assert!(out.is_empty());
    let mut engine = FakeExecutor::new([Err("unknown variable")]);
    let err = run_batch(Cursor::new("print c\ncontinue\n"), &mut engine, &mut out).unwrap_err();
    assert_eq!(err.to_string(), "line 1: unknown variable");
    assert_eq!(engine.commands.len(), 1);
    assert!(out.is_empty());
}

struct ScriptedReader {
    lines: VecDeque<Result<String, ReadlineError>>,
    prompts: Vec<String>,
}
impl LineReader for ScriptedReader {
    fn read_line(&mut self, prompt: &str) -> Result<String, ReadlineError> {
        self.prompts.push(prompt.to_owned());
        self.lines.pop_front().unwrap_or(Err(ReadlineError::Eof))
    }
}

#[test]
fn repl_recovers_from_syntax_and_backend_errors_and_handles_help_interrupt_and_quit() {
    let mut reader = ScriptedReader {
        lines: [
            Ok("help".into()),
            Ok("bad".into()),
            Ok("print c".into()),
            Err(ReadlineError::Interrupted),
            Ok("next".into()),
            Ok("quit".into()),
            Ok("run".into()),
        ]
        .into(),
        prompts: vec![],
    };
    let mut engine =
        FakeExecutor::new([Err("unknown variable"), Ok(vec![Event::Stopped(loc(20))])]);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    run_repl(&mut reader, &mut engine, &mut out, &mut err).unwrap();
    let output = String::from_utf8(out).unwrap();
    assert!(output.starts_with("Commands:\n"));
    assert!(output.ends_with("\nStopped: test_18.lo:20\n"));
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "error: unknown command; use help for supported commands\nerror: unknown variable\n"
    );
    assert_eq!(reader.prompts, vec![PROMPT; 6]);
    assert_eq!(engine.commands.len(), 2);
    assert_eq!(reader.lines.len(), 1);
}

#[test]
fn repl_and_batch_produce_identical_transcripts_for_identical_commands() {
    let responses = [Ok(vec![Event::Stopped(loc(2))]), Ok(vec![Event::Exited(7)])];
    let mut batch_engine = FakeExecutor::new(responses.clone());
    let mut repl_engine = FakeExecutor::new(responses);
    let mut reader = ScriptedReader {
        lines: [Ok("step".into()), Ok("continue".into())].into(),
        prompts: vec![],
    };
    let (mut batch, mut repl, mut diagnostics) = (Vec::new(), Vec::new(), Vec::new());
    run_batch(
        Cursor::new("step\ncontinue\n"),
        &mut batch_engine,
        &mut batch,
    )
    .unwrap();
    run_repl(&mut reader, &mut repl_engine, &mut repl, &mut diagnostics).unwrap();
    assert_eq!(batch, repl);
    assert_eq!(batch_engine.commands, repl_engine.commands);
    assert!(diagnostics.is_empty());
}

#[test]
fn printer_covers_watchpoints_locals_values_and_reference_contexts() {
    let object = Value::Object {
        class: "Node".into(),
        fields: vec![
            ("flag".into(), Value::Bool(true)),
            (
                "child".into(),
                Value::Ref {
                    class: "Leaf".into(),
                },
            ),
        ],
    };
    let events = [
        Event::WatchpointSet {
            n: 2,
            expr: "this.flag".into(),
        },
        Event::WatchpointHit {
            n: 2,
            expr: "this.flag".into(),
            loc: loc(9),
            old: Value::Bool(false),
            new: Value::Bool(true),
        },
        Event::Locals(vec![]),
        Event::Locals(vec![
            ("n".into(), object),
            ("s".into(), Value::Str("a\"b\n\\".into())),
        ]),
        Event::Backtrace(vec![
            Frame {
                index: 0,
                function: "f".into(),
                args: vec![
                    ("x".into(), Value::Int(-2)),
                    ("n".into(), Value::HeapRef),
                    ("s".into(), Value::HeapRef),
                    ("z".into(), Value::Null),
                ],
                loc: SourceLoc {
                    file: "a.lo".into(),
                    line: 3,
                },
            },
            Frame {
                index: 10,
                function: "main".into(),
                args: vec![],
                loc: loc(9),
            },
        ]),
        Event::Value {
            expr: "$rax".into(),
            value: Value::Int(-1),
        },
    ];
    let mut out = Vec::new();
    for event in events {
        write_event(&mut out, &event).unwrap();
    }
    assert_eq!(
        String::from_utf8(out).unwrap(),
        concat!(
            "Hardware watchpoint 2: this.flag\n",
            "Hit watchpoint 2: this.flag at test_18.lo:9\nOld value = false\nNew value = true\n",
            "No locals.\n",
            "n = Node@<heap> (flag = true, child = Leaf@<heap>)\n",
            "s = \"a\"b\n\\\"\n",
            "#0  f (x=-2, n=<heap>, s=<heap>, z=null) at a.lo:3\n",
            "#10  main () at test_18.lo:9\n",
            "$rax = -1\n"
        )
    );
}

#[test]
fn output_errors_are_not_mistaken_for_recoverable_command_errors() {
    struct BrokenWriter;
    impl io::Write for BrokenWriter {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut engine = FakeExecutor::new([Ok(vec![Event::Exited(0)])]);
    let error = run_batch(Cursor::new("continue\n"), &mut engine, &mut BrokenWriter).unwrap_err();
    assert_eq!(error.line, 1);
    let mut reader = ScriptedReader {
        lines: [Ok("help".into())].into(),
        prompts: vec![],
    };
    assert_eq!(
        run_repl(&mut reader, &mut engine, &mut BrokenWriter, &mut Vec::new())
            .unwrap_err()
            .kind(),
        io::ErrorKind::BrokenPipe
    );
}

#[test]
fn batch_reports_final_flush_errors_at_the_last_script_line() {
    struct FailingFlush;
    impl io::Write for FailingFlush {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }
    let mut engine = FakeExecutor::new([]);
    let err = run_batch(
        Cursor::new("# comment\nquit\n"),
        &mut engine,
        &mut FailingFlush,
    )
    .unwrap_err();
    assert_eq!(err.line, 2);
}
