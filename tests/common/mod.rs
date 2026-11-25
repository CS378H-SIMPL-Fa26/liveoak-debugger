//! Running batch scripts against live `-g` builds of the fixtures.

use std::io::Cursor;
use std::path::Path;

use liveoak_debugger::debug_info::DebugInfo;
use liveoak_debugger::debug_info::elf::Executable;
use liveoak_debugger::engine::Engine;
use liveoak_debugger::frontend::run_batch;
use liveoak_debugger::process::ptrace::PtraceProcess;

/// The batch transcript of `script` against the binary that the environment
/// variable `binary` names, a `-g` build of `tests/fixtures/<fixture>`.
pub fn transcript(binary: &str, fixture: &str, script: &str) -> String {
    let path = std::env::var_os(binary)
        .unwrap_or_else(|| panic!("set {binary} to a -g build of tests/fixtures/{fixture}"));
    let path = Path::new(&path);
    let executable = Executable::load(path).unwrap();
    let debug = DebugInfo::read(&executable).unwrap();
    let mut engine = Engine::new(PtraceProcess::launch(path).unwrap(), debug);
    let mut transcript = Vec::new();
    run_batch(Cursor::new(script), &mut engine, &mut transcript).unwrap();
    String::from_utf8(transcript).unwrap()
}
