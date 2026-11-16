use liveoak_debugger::command::{Command, Expr, Location};
use liveoak_debugger::parser::{parse_command, parse_expression};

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
