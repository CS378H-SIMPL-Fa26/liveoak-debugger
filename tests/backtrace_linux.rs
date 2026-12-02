#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

mod common;

#[test]
#[ignore = "requires a -g build of tests/fixtures/backtrace.lo"]
fn backtrace_walks_recursion_from_a_constructor() {
    assert_eq!(
        common::transcript(
            "LIVEOAK_BACKTRACE_BINARY",
            "backtrace.lo",
            "break backtrace.lo:3\nrun\nbacktrace\ncontinue\nbacktrace\ncontinue\n",
        ),
        concat!(
            "Breakpoint 1 at backtrace.lo:3 (Box)\n",
            "Hit breakpoint 1: backtrace.lo:3\n",
            "#0   Box (n=0, s=<heap>, other=null, f=false) at backtrace.lo:3\n",
            "#1   main () at backtrace.lo:21\n",
            "Hit breakpoint 1: backtrace.lo:3\n",
            "#0   Box (n=1, s=<heap>, other=null, f=true) at backtrace.lo:3\n",
            "#1   fact (n=1, b=<heap>) at backtrace.lo:12\n",
            "#2   fact (n=2, b=<heap>) at backtrace.lo:15\n",
            "#3   fact (n=3, b=<heap>) at backtrace.lo:15\n",
            "#4   main () at backtrace.lo:22\n",
            "Debuggee exited with code 6\n",
        )
    );
}
