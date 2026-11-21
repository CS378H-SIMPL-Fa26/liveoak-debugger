//! The ptrace backend against live debuggees: static programs assembled by
//! `cc`, so the exec stop is at their own first instruction.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use liveoak_debugger::process::Process;
use liveoak_debugger::process::ptrace::PtraceProcess;

/// An executable assembled from `_start` code into a scratch directory,
/// removed when dropped.
struct Program {
    directory: PathBuf,
    path: PathBuf,
}

impl Program {
    fn assemble(name: &str, start: &str) -> Self {
        let directory =
            std::env::temp_dir().join(format!("liveoak-ptrace-{}-{name}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let source = directory.join(format!("{name}.s"));
        let path = directory.join(name);
        fs::write(
            &source,
            format!("  .intel_syntax noprefix\n  .text\n  .globl _start\n_start:\n{start}"),
        )
        .unwrap();
        let status = Command::new("cc")
            .args(["-nostdlib", "-static", "-no-pie", "-o"])
            .arg(&path)
            .arg(&source)
            .status()
            .expect("cannot run cc");
        assert!(status.success(), "cc failed on {}", source.display());
        Self { directory, path }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

#[test]
fn launch_disables_address_space_randomization() {
    let program = Program::assemble("aslr", "  ud2\n");
    let stack = || {
        PtraceProcess::launch(&program.path)
            .unwrap()
            .regs()
            .unwrap()
            .rsp
    };
    assert_eq!(stack(), stack());
}
