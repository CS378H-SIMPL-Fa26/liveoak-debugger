#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

mod common;

#[test]
#[ignore = "requires a -g build of tests/fixtures/watchpoints.lo on genuine x86-64 Linux"]
fn watchpoint_conformance_transcript() {
    assert_eq!(
        common::transcript(
            "LIVEOAK_WATCHPOINTS_BINARY",
            "watchpoints.lo",
            include_str!("fixtures/watchpoints.commands")
        ),
        include_str!("fixtures/watchpoints.expected")
    );
}

#[test]
#[ignore = "requires a -g build of tests/fixtures/watchpoints.lo on genuine x86-64 Linux"]
fn next_stops_on_the_watched_write_inside_the_callee() {
    assert_eq!(
        common::transcript(
            "LIVEOAK_WATCHPOINTS_BINARY",
            "watchpoints.lo",
            "break watchpoints.lo:21\nrun\nwatch c.n\nnext\ndelete 2\ncontinue\n"
        ),
        concat!(
            "Breakpoint 1 at watchpoints.lo:21 (main)\n",
            "Hit breakpoint 1: watchpoints.lo:21\n",
            "Hardware watchpoint 2: c.n\n",
            "Hit watchpoint 2: c.n at watchpoints.lo:8\nOld value = 0\nNew value = 1\n",
            "Debuggee exited with code 2\n"
        )
    );
}

#[test]
#[ignore = "requires a -g build of tests/fixtures/watchpoints.lo on genuine x86-64 Linux"]
fn a_watch_hit_at_a_breakpoint_reports_both() {
    assert_eq!(
        common::transcript(
            "LIVEOAK_WATCHPOINTS_BINARY",
            "watchpoints.lo",
            concat!(
                "break watchpoints.lo:21\nrun\nwatch c.n\nbreak watchpoints.lo:9\n",
                "continue\ncontinue\ndelete 2\ndelete 3\ncontinue\n"
            )
        ),
        concat!(
            "Breakpoint 1 at watchpoints.lo:21 (main)\n",
            "Hit breakpoint 1: watchpoints.lo:21\n",
            "Hardware watchpoint 2: c.n\n",
            "Breakpoint 3 at watchpoints.lo:9 (bump)\n",
            "Hit watchpoint 2: c.n at watchpoints.lo:8\nOld value = 0\nNew value = 1\n",
            "Hit breakpoint 3: watchpoints.lo:9\n",
            "Hit breakpoint 3: watchpoints.lo:9\n",
            "Debuggee exited with code 2\n"
        )
    );
}
