use liveoak_debugger::command::{Command, Expr, Location};
use liveoak_debugger::parser::{parse_command, parse_expression};
use liveoak_debugger::transcript::{Event, Frame, SourceLoc, Value, write_event};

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
                value: parse_expression("-4").unwrap(),
            },
        ),
    ];
    for (input, expected) in fixtures {
        assert_eq!(parse_command(input).unwrap(), expected, "{input}");
    }
}

#[test]
fn expressions_preserve_spelling_and_parse_casts_fields_and_literals() {
    let expression = parse_expression("  *(int*)((char*)c + 16)  ").unwrap();
    assert_eq!(expression.text, "*(int*)((char*)c + 16)");
    assert_eq!(
        expression.expr,
        Expr::IntAt {
            base: Box::new(Expr::Name("c".into())),
            offset: 16
        }
    );
    assert_eq!(
        parse_expression("* ( int * ) ( ( char * ) this.data - 8 )")
            .unwrap()
            .expr,
        Expr::IntAt {
            base: Box::new(Expr::Field(
                Box::new(Expr::Name("this".into())),
                "data".into()
            )),
            offset: -8
        }
    );
    assert_eq!(
        parse_expression("*(int*)0x1000").unwrap().expr,
        Expr::IntAt {
            base: Box::new(Expr::Int(4096)),
            offset: 0
        }
    );
    assert_eq!(parse_expression("false").unwrap().expr, Expr::Bool(false));
    assert_eq!(
        parse_expression("-9223372036854775808").unwrap().expr,
        Expr::Int(i64::MIN)
    );
    assert_eq!(
        parse_expression("(a.b).c").unwrap().expr,
        Expr::Field(
            Box::new(Expr::Field(Box::new(Expr::Name("a".into())), "b".into())),
            "c".into()
        )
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
        "print 9223372036854775808",
        "print -9223372036854775809",
        "print *(int*)",
        "print 0xg",
        "print c + 1",
        "continue now",
    ] {
        assert!(parse_command(input).is_err(), "accepted {input:?}");
    }
    let deeply_nested = format!("{}c{}", "(".repeat(100), ")".repeat(100));
    assert!(parse_expression(&deeply_nested).is_err());
}

#[test]
fn printer_covers_watchpoints_locals_values_and_reference_contexts() {
    let object = Value::Object {
        class: "Node".into(),
        fields: vec![
            ("flag".into(), Value::Bool(true)),
            (
                "child".into(),
                Value::Object {
                    class: "Leaf".into(),
                    fields: vec![("hidden".into(), Value::Int(2))],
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
            ("n".into(), object.clone()),
            ("s".into(), Value::Str("a\"b\n\\".into())),
        ]),
        Event::Backtrace(vec![Frame {
            index: 0,
            function: "f".into(),
            args: vec![
                ("x".into(), Value::Int(-2)),
                ("n".into(), object),
                ("s".into(), Value::Str("hi".into())),
                ("z".into(), Value::Null),
            ],
            loc: SourceLoc {
                file: "/tmp/a.lo".into(),
                line: 3,
            },
        }]),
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
            "s = \"a\\\"b\\n\\\\\"\n",
            "#0   f (x=-2, n=<heap>, s=<heap>, z=null) at a.lo:3\n",
            "$rax = -1\n"
        )
    );
}
