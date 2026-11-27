//! The x86-64 facts the debugger depends on.

use crate::process::Regs;

pub const TRAP: u8 = 0xcc;

/// The address of the trap that stopped the debuggee.
pub fn trap_address(rip: u64) -> u64 {
    rip - 1
}

/// The longest an x86-64 instruction can be.
pub const MAX_INSTRUCTION_LEN: u64 = 15;

/// The return address a single step just pushed, if the instruction it
/// executed was a call.
pub fn pushed_return(old_rip: u64, old_rsp: u64, rip: u64, rsp: u64, top: u64) -> Option<u64> {
    let call = rsp == old_rsp.wrapping_sub(8)
        && top > old_rip
        && top - old_rip <= MAX_INSTRUCTION_LEN
        && rip != top;
    call.then_some(top)
}

// Register numbers in the x86-64 DWARF ABI, through the instruction pointer.
fn dwarf_registers(regs: &Regs) -> [u64; 17] {
    [
        regs.rax, regs.rdx, regs.rcx, regs.rbx, regs.rsi, regs.rdi, regs.rbp, regs.rsp, regs.r8,
        regs.r9, regs.r10, regs.r11, regs.r12, regs.r13, regs.r14, regs.r15, regs.rip,
    ]
}

pub(crate) fn dwarf_register(regs: &Regs, register: gimli::Register) -> Option<u64> {
    dwarf_registers(regs).get(usize::from(register.0)).copied()
}

pub(crate) fn named_register(regs: &Regs, name: &str) -> Option<u64> {
    const NAMES: [&str; 17] = [
        "rax", "rdx", "rcx", "rbx", "rsi", "rdi", "rbp", "rsp", "r8", "r9", "r10", "r11", "r12",
        "r13", "r14", "r15", "rip",
    ];
    if matches!(name, "eflags" | "rflags") {
        return Some(regs.eflags);
    }
    NAMES
        .iter()
        .zip(dwarf_registers(regs))
        .find_map(|(key, value)| (*key == name).then_some(value))
}

/// The writable counterpart of `named_register`; aliases name the same slot.
pub(crate) fn named_register_mut<'a>(regs: &'a mut Regs, name: &str) -> Option<&'a mut u64> {
    Some(match name {
        "rax" => &mut regs.rax,
        "rdx" => &mut regs.rdx,
        "rcx" => &mut regs.rcx,
        "rbx" => &mut regs.rbx,
        "rsi" => &mut regs.rsi,
        "rdi" => &mut regs.rdi,
        "rbp" => &mut regs.rbp,
        "rsp" => &mut regs.rsp,
        "r8" => &mut regs.r8,
        "r9" => &mut regs.r9,
        "r10" => &mut regs.r10,
        "r11" => &mut regs.r11,
        "r12" => &mut regs.r12,
        "r13" => &mut regs.r13,
        "r14" => &mut regs.r14,
        "r15" => &mut regs.r15,
        "rip" => &mut regs.rip,
        "eflags" | "rflags" => &mut regs.eflags,
        _ => return None,
    })
}
