#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::fs::{self, OpenOptions};
use std::io::{Cursor, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::Mutex;

use liveoak_debugger::engine::Engine;
use liveoak_debugger::frontend::run_batch;
use liveoak_debugger::process::ptrace::PtraceProcess;

const LOAD_ADDRESS: u64 = 0x400000;
const CODE_OFFSET: usize = 0x100;

struct Fixture(PathBuf);

impl Fixture {
    fn new(code: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!("liveoak-stepi-{}", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&path)
            .unwrap();
        let fixture = Self(path);
        file.write_all(&executable(code)).unwrap();
        fixture
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn launch_fixture(code: &[u8]) -> Engine<PtraceProcess> {
    // Serialize fixture creation and exec so a concurrent fork cannot inherit
    // a writable fixture descriptor and prevent the kernel from executing it.
    static LAUNCH: Mutex<()> = Mutex::new(());
    let _guard = LAUNCH.lock().unwrap();
    let fixture = Fixture::new(code);
    Engine::new(PtraceProcess::launch(&fixture.0).unwrap())
}

// A static ELF64 executable with one RX segment and no runtime startup code.
fn executable(code: &[u8]) -> Vec<u8> {
    let size = (CODE_OFFSET + code.len()) as u64;
    let mut elf = vec![0; CODE_OFFSET];
    elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    elf[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
    elf[18..20].copy_from_slice(&62u16.to_le_bytes()); // EM_X86_64
    elf[20..24].copy_from_slice(&1u32.to_le_bytes()); // ELF version
    elf[24..32].copy_from_slice(&(LOAD_ADDRESS + CODE_OFFSET as u64).to_le_bytes());
    elf[32..40].copy_from_slice(&64u64.to_le_bytes()); // Program header offset
    elf[52..54].copy_from_slice(&64u16.to_le_bytes()); // ELF header size
    elf[54..56].copy_from_slice(&56u16.to_le_bytes()); // Program header size
    elf[56..58].copy_from_slice(&1u16.to_le_bytes()); // Program header count
    elf[64..68].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
    elf[68..72].copy_from_slice(&5u32.to_le_bytes()); // PF_R | PF_X
    elf[80..88].copy_from_slice(&LOAD_ADDRESS.to_le_bytes()); // Virtual address
    elf[88..96].copy_from_slice(&LOAD_ADDRESS.to_le_bytes()); // Physical address
    elf[96..104].copy_from_slice(&size.to_le_bytes()); // File size
    elf[104..112].copy_from_slice(&size.to_le_bytes()); // Memory size
    elf[112..120].copy_from_slice(&4096u64.to_le_bytes()); // Alignment
    elf.extend_from_slice(code);
    elf
}

#[test]
fn stepi_advances_one_instruction_through_a_taken_jump_and_exit() {
    let mut engine = launch_fixture(&[
        0x90, // nop
        0xb8, 0x3c, 0, 0, 0, // mov eax, 60 (exit)
        0xeb, 0x02, // jmp over ud2
        0x0f, 0x0b, // ud2
        0xbf, 42, 0, 0, 0, // mov edi, 42
        0x0f, 0x05, // syscall
    ]);
    let mut output = Vec::new();
    run_batch(Cursor::new("stepi\n".repeat(5)), &mut engine, &mut output).unwrap();
    assert_eq!(
        output,
        b"Stopped: 0x400101\nStopped: 0x400106\nStopped: 0x40010a\nStopped: 0x40010f\nDebuggee exited with code 42\n"
    );
}

#[test]
fn stepi_reports_a_fault_then_delivers_the_signal_on_resume() {
    let mut engine = launch_fixture(&[0x0f, 0x0b]); // ud2
    let mut output = Vec::new();
    let error = run_batch(
        Cursor::new("stepi\nstepi\nstepi\n"),
        &mut engine,
        &mut output,
    )
    .unwrap_err();
    assert_eq!(
        output,
        b"Stopped by signal SIGILL\nDebuggee terminated by signal SIGILL\n"
    );
    assert_eq!(error.line, 3);
    assert_eq!(
        error.source.to_string(),
        nix::errno::Errno::ESRCH.to_string()
    );
}
