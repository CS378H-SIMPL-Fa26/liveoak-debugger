//! The x86-64 facts the debugger depends on.

pub const TRAP: u8 = 0xcc;

/// The address of the trap that stopped the debuggee.
pub fn trap_address(rip: u64) -> u64 {
    rip - 1
}
