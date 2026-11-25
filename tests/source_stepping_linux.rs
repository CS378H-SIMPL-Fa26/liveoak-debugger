#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

mod common;

/// The batch transcript of `script` against a `-g` build of
/// `tests/fixtures/stepping.lo`.
fn transcript(script: &str) -> String {
    common::transcript("LIVEOAK_STEPPING_BINARY", "stepping.lo", script)
}

/// Steps with `command` from the start of `main`, expecting a stop on each of
/// `lines`, then continues to the end.
fn stops(command: &str, lines: &[u32]) {
    let script = format!(
        "break stepping.lo:10\nrun\n{}continue\n",
        format!("{command}\n").repeat(lines.len())
    );
    let mut expected =
        "Breakpoint 1 at stepping.lo:10 (main)\nHit breakpoint 1: stepping.lo:10\n".to_owned();
    for line in lines {
        expected.push_str(&format!("Stopped: stepping.lo:{line}\n"));
    }
    expected.push_str("Debuggee exited with code 4\n");
    assert_eq!(transcript(&script), expected);
}

#[test]
#[ignore = "requires the LiveOak stepping fixture"]
fn step_enters_the_callee_then_follows_the_loop_lines() {
    stops("step", &[11, 4, 5, 12, 13, 12, 13, 12, 15]);
}

#[test]
#[ignore = "requires the LiveOak stepping fixture"]
fn next_skips_the_callee_then_follows_the_loop_lines() {
    stops("next", &[11, 12, 13, 12, 13, 12, 15]);
}

#[test]
#[ignore = "requires the LiveOak stepping fixture"]
fn breakpoints_hit_on_every_pass_and_next_stops_at_one_inside_the_callee() {
    assert_eq!(
        transcript("break stepping.lo:13\nbreak bump\nrun\ncontinue\ncontinue\ncontinue\n"),
        "Breakpoint 1 at stepping.lo:13 (main)\n\
         Breakpoint 2 at stepping.lo:4 (bump)\n\
         Hit breakpoint 2: stepping.lo:4\n\
         Hit breakpoint 1: stepping.lo:13\n\
         Hit breakpoint 1: stepping.lo:13\n\
         Debuggee exited with code 4\n"
    );
    assert_eq!(
        transcript("break stepping.lo:11\nbreak stepping.lo:5\nrun\nnext\ndelete 2\ncontinue\n"),
        "Breakpoint 1 at stepping.lo:11 (main)\n\
         Breakpoint 2 at stepping.lo:5 (bump)\n\
         Hit breakpoint 1: stepping.lo:11\n\
         Hit breakpoint 2: stepping.lo:5\n\
         Debuggee exited with code 4\n"
    );
}

#[test]
#[ignore = "requires the LiveOak stepping fixture"]
fn reads_a_parameter_and_a_local_in_the_current_frame() {
    assert_eq!(
        transcript(
            "break stepping.lo:11\nrun\ninfo locals\nstep\nprint n\nnext\ninfo locals\ncontinue\n"
        ),
        concat!(
            "Breakpoint 1 at stepping.lo:11 (main)\n",
            "Hit breakpoint 1: stepping.lo:11\n",
            "value = 1\n",
            "Stopped: stepping.lo:4\n",
            "n = 1\n",
            "Stopped: stepping.lo:5\n",
            "result = 2\n",
            "Debuggee exited with code 4\n",
        ),
    );
}
