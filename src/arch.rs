//! The x86-64 facts the debugger depends on.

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
