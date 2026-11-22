//! The ptrace backend against live debuggees: static programs assembled by
//! `cc`, so the exec stop is at their own first instruction.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use liveoak_debugger::process::ptrace::PtraceProcess;
use liveoak_debugger::process::{Process, Stop};
use nix::sys::signal::Signal;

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

#[test]
fn memory_and_registers_can_be_rewritten() {
    // Nine bytes of code before the `ud2`, so a write can straddle two words.
    let program = Program::assemble("poke", &format!("{}  ud2\n", "  nop\n".repeat(9)));
    let mut process = PtraceProcess::launch(&program.path).unwrap();
    let start = process.regs().unwrap().rip;
    let mut code = [0; 11];
    process.read_mem(start, &mut code).unwrap();
    assert_eq!(
        code,
        [
            0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x0f, 0x0b
        ]
    );

    process.write_mem(start + 6, &[0xcc; 3]).unwrap();
    process.read_mem(start, &mut code).unwrap();
    assert_eq!(
        code,
        [
            0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0xcc, 0xcc, 0xcc, 0x0f, 0x0b
        ]
    );

    // Skip straight to the `ud2`, past the traps.
    let mut regs = process.regs().unwrap();
    regs.rip = start + 9;
    process.set_regs(&regs).unwrap();
    process.cont().unwrap();
    assert_eq!(process.wait().unwrap(), Stop::Signaled(Signal::SIGILL));
    assert_eq!(process.regs().unwrap().rip, start + 9);
}
