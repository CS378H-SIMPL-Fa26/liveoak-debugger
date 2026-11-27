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

#[test]
fn hardware_write_traps_preserve_pc_and_report_all_slots() {
    let program = Program::assemble(
        "hardware",
        concat!(
            "  mov dword ptr [rsp-8], 0\n",
            "  inc dword ptr [rsp-8]\n",
            "  inc dword ptr [rsp-8]\n",
            "  mov byte ptr [rsp-16], 1\n",
            "  mov edi, dword ptr [rsp-8]\n",
            "  mov eax, 60\n  syscall\n"
        ),
    );
    let mut process = PtraceProcess::launch(&program.path).unwrap();
    let regs = process.regs().unwrap();
    let address = regs.rsp - 8;
    process.write_mem(address, &0_i32.to_le_bytes()).unwrap();
    process.write_mem(regs.rsp - 16, &[0]).unwrap();
    for index in [4, 5, 8, usize::MAX] {
        assert!(process.debug_reg(index).is_err());
        assert!(process.set_debug_reg(index, 0).is_err());
    }
    process.set_debug_reg(0, address).unwrap();
    process.set_debug_reg(1, address).unwrap();
    process.set_debug_reg(2, regs.rsp - 16).unwrap();
    let control = process.debug_reg(7).unwrap();
    process.set_debug_reg(7, control | 0x01dd_0015).unwrap();
    let mut previous_pc = regs.rip;
    for (value, slots) in [(0, 3), (1, 3), (2, 3), (2, 4)] {
        process.cont().unwrap();
        assert_eq!(process.wait().unwrap(), Stop::HardwareTrap);
        let pc = process.regs().unwrap().rip;
        assert!(pc > previous_pc, "a watched store was executed twice");
        previous_pc = pc;
        let status = process.debug_reg(6).unwrap();
        assert_eq!(status & 15, slots);
        let mut bytes = [0; 4];
        process.read_mem(address, &mut bytes).unwrap();
        assert_eq!(i32::from_le_bytes(bytes), value);
        process.set_debug_reg(6, status & !slots).unwrap();
    }
    process.set_debug_reg(7, control).unwrap();
    process.cont().unwrap();
    assert_eq!(process.wait().unwrap(), Stop::Exited(2));
}
