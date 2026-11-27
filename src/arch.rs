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
    let mut regs = *regs;
    named_register_mut(&mut regs, name).copied()
}

/// The register a `$name` names; `eflags` and `rflags` are the same one.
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

/// The hardware watch slots: DR0–DR3 hold their addresses.
pub const WATCH_SLOTS: usize = 4;
/// DR6, which says what caused a debug trap.
pub const DR_STATUS: usize = 6;
/// DR7, which enables and configures the watch slots.
pub const DR_CONTROL: usize = 7;

/// Whether DR6 `status` says `slot` caused the trap (its B0–B3 bit).
pub fn slot_hit(status: u64, slot: usize) -> bool {
    status & (1 << slot) != 0
}

/// `control` with `slot` disabled and its condition cleared.
pub fn disable_slot(control: u64, slot: usize) -> u64 {
    // Each slot has a local and a global enable bit, L<n>G<n> from bit 0,
    // and a 4-bit RW/LEN condition from bit 16.
    control & !((0b11 << (2 * slot)) | (0b1111 << (16 + 4 * slot)))
}

/// `control` with `slot` locally enabled to trap on writes to its `width`
/// bytes, 1, 2, 4 or 8.
pub fn watch_writes(control: u64, slot: usize, width: usize) -> u64 {
    const LOCAL_ENABLE: u64 = 0b01;
    const RW_WRITE: u64 = 0b01;
    let len = match width {
        1 => 0b00,
        2 => 0b01,
        4 => 0b11,
        8 => 0b10,
        _ => panic!("x86-64 cannot watch {width} bytes"),
    };
    disable_slot(control, slot)
        | (LOCAL_ENABLE << (2 * slot))
        | ((RW_WRITE | (len << 2)) << (16 + 4 * slot))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_writes_encodes_lengths_and_keeps_other_slots() {
        for slot in 0..WATCH_SLOTS {
            for (width, condition) in [(1, 0b0001), (2, 0b0101), (4, 0b1101), (8, 0b1001)] {
                let old = 0xffff_ffff;
                let new = watch_writes(old, slot, width);
                assert_eq!(disable_slot(new, slot), disable_slot(old, slot));
                assert_eq!((new >> (16 + 4 * slot)) & 0b1111, condition);
                assert_eq!((new >> (2 * slot)) & 0b11, 0b01);
            }
        }
    }
}
