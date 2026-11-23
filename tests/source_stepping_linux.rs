#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::io::Cursor;

fn stops(command: &str, expected: &[u32]) {
    let binary = std::env::var_os("LIVEOAK_STEPPING_BINARY")
        .expect("set LIVEOAK_STEPPING_BINARY to a -g build of tests/fixtures/stepping.lo");
    let executable =
        liveoak_debugger::elf::Executable::load(std::path::Path::new(&binary)).unwrap();
    let debug = liveoak_debugger::debug_info::DebugInfo::read(&executable.dwarf).unwrap();
    let process =
        liveoak_debugger::process::ptrace::PtraceProcess::launch(std::path::Path::new(&binary))
            .unwrap();
    let mut engine = liveoak_debugger::engine::Engine::new(process, debug);
    let commands = format!(
        "{}continue\n",
        format!("{command}\n").repeat(expected.len())
    );
    let mut transcript = Vec::new();
    liveoak_debugger::frontend::run_batch(Cursor::new(commands), &mut engine, &mut transcript)
        .unwrap();

    let mut expected_output = String::new();
    for line in expected {
        expected_output.push_str(&format!("Stopped: stepping.lo:{line}\n"));
    }
    expected_output.push_str("Debuggee exited with code 4\n");
    assert_eq!(String::from_utf8(transcript).unwrap(), expected_output);
}

#[test]
#[ignore = "requires the LiveOak stepping fixture"]
fn step_enters_the_callee_then_follows_the_loop_lines() {
    stops("step", &[1, 10, 11, 4, 5, 12, 13, 12, 13, 12, 15]);
}

#[test]
#[ignore = "requires the LiveOak stepping fixture"]
fn next_skips_the_callee_then_follows_the_loop_lines() {
    stops("next", &[1, 10, 11, 12, 13, 12, 13, 12, 15]);
}
