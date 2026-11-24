//! Breakpoints.

use std::collections::BTreeMap;

use crate::arch;
use crate::process::{self, Process};

/// A breakpoint the user set, at one or more addresses (a function name
/// can name several overrides).
#[derive(Clone, Debug, PartialEq, Eq)]
struct UserBreakpoint {
    number: u32,
    addresses: Vec<u64>,
}

#[derive(Clone, Debug, Default)]
struct Site {
    /// How many user breakpoints, and how many of the debugger's own, need
    /// the trap here.
    users: u32,
    internal: u32,
    /// The byte the trap replaced, while it is planted.
    original: Option<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct Breakpoints {
    user: Vec<UserBreakpoint>,
    sites: BTreeMap<u64, Site>,
}

impl Breakpoints {
    /// Sets user breakpoint `number` at each of `addresses`.
    pub fn add(&mut self, number: u32, addresses: Vec<u64>) {
        for &address in &addresses {
            self.site(address).users += 1;
        }
        self.user.push(UserBreakpoint { number, addresses });
    }

    /// Removes user breakpoint `number`, reporting whether there was one.
    pub fn delete(&mut self, number: u32) -> bool {
        let Some(index) = self.user.iter().position(|b| b.number == number) else {
            return false;
        };
        for address in self.user.remove(index).addresses {
            let site = self.site(address);
            site.users -= 1;
            if site.users == 0 && site.internal == 0 {
                self.sites.remove(&address);
            }
        }
        true
    }

    /// Sets one of the debugger's own breakpoints.
    pub fn add_internal(&mut self, address: u64) {
        self.site(address).internal += 1;
    }

    pub fn clear_internal(&mut self) {
        for site in self.sites.values_mut() {
            assert!(site.original.is_none(), "changed a planted breakpoint");
            site.internal = 0;
        }
        self.sites.retain(|_, site| site.users > 0);
    }

    /// The lowest-numbered user breakpoint at `address`.
    pub fn user_at(&self, address: u64) -> Option<u32> {
        self.user
            .iter()
            .filter(|b| b.addresses.contains(&address))
            .map(|b| b.number)
            .min()
    }

    /// Whether any breakpoint, the user's or the debugger's, traps at
    /// `address`.
    pub fn has_site(&self, address: u64) -> bool {
        self.sites.contains_key(&address)
    }

    /// Writes a trap at every site, saving the bytes they replace.
    pub fn plant(&mut self, process: &mut impl Process) -> process::Result<()> {
        for (&address, site) in &mut self.sites {
            let mut original = [0];
            process.read_mem(address, &mut original)?;
            process.write_mem(address, &[arch::TRAP])?;
            site.original = Some(original[0]);
        }
        Ok(())
    }

    /// Puts back the bytes that [`Breakpoints::plant`] replaced.
    pub fn unplant(&mut self, process: &mut impl Process) -> process::Result<()> {
        for (&address, site) in &mut self.sites {
            if let Some(original) = site.original.take() {
                process.write_mem(address, &[original])?;
            }
        }
        Ok(())
    }

    /// Forgets the planted traps without touching memory.
    pub fn forget_planted(&mut self) {
        for site in self.sites.values_mut() {
            site.original = None;
        }
    }

    fn site(&mut self, address: u64) -> &mut Site {
        let site = self.sites.entry(address).or_default();
        assert!(site.original.is_none(), "changed a planted breakpoint");
        site
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::process::{Regs, Stop};

    /// Debuggee memory, filled with `nop`s, that counts writes.
    #[derive(Default)]
    struct Memory {
        bytes: HashMap<u64, u8>,
        writes: usize,
    }

    impl Memory {
        fn at(&self, address: u64) -> u8 {
            self.bytes.get(&address).copied().unwrap_or(0x90)
        }
    }

    impl Process for Memory {
        fn read_mem(&mut self, addr: u64, buf: &mut [u8]) -> process::Result<()> {
            for (offset, byte) in buf.iter_mut().enumerate() {
                *byte = self.at(addr + offset as u64);
            }
            Ok(())
        }

        fn write_mem(&mut self, addr: u64, data: &[u8]) -> process::Result<()> {
            for (offset, &byte) in data.iter().enumerate() {
                self.bytes.insert(addr + offset as u64, byte);
            }
            self.writes += 1;
            Ok(())
        }

        fn regs(&mut self) -> process::Result<Regs> {
            unreachable!()
        }

        fn set_regs(&mut self, _: &Regs) -> process::Result<()> {
            unreachable!()
        }

        fn debug_reg(&mut self, _: usize) -> process::Result<u64> {
            unreachable!()
        }

        fn set_debug_reg(&mut self, _: usize, _: u64) -> process::Result<()> {
            unreachable!()
        }

        fn cont(&mut self) -> process::Result<()> {
            unreachable!()
        }

        fn step(&mut self) -> process::Result<()> {
            unreachable!()
        }

        fn wait(&mut self) -> process::Result<Stop> {
            unreachable!()
        }
    }

    #[test]
    fn breakpoints_at_one_address_share_a_trap_until_the_last_is_deleted() {
        let mut breakpoints = Breakpoints::default();
        let mut memory = Memory::default();
        memory.bytes.insert(0x10, 0x55);
        breakpoints.add(1, vec![0x10]);
        breakpoints.add(2, vec![0x10, 0x20]);

        breakpoints.plant(&mut memory).unwrap();
        assert_eq!((memory.at(0x10), memory.at(0x20)), (arch::TRAP, arch::TRAP));
        assert_eq!(memory.writes, 2);
        breakpoints.unplant(&mut memory).unwrap();
        assert_eq!((memory.at(0x10), memory.at(0x20)), (0x55, 0x90));

        assert_eq!(breakpoints.user_at(0x10), Some(1));
        assert!(breakpoints.delete(1));
        assert_eq!(breakpoints.user_at(0x10), Some(2));
        assert!(breakpoints.has_site(0x10));
        assert!(breakpoints.delete(2));
        assert!(!breakpoints.delete(2));
        assert!(!breakpoints.has_site(0x10) && !breakpoints.has_site(0x20));
    }

    #[test]
    fn internal_breakpoints_trap_without_a_number_and_clear_together() {
        let mut breakpoints = Breakpoints::default();
        breakpoints.add(1, vec![0x10]);
        breakpoints.add_internal(0x10);
        breakpoints.add_internal(0x30);
        breakpoints.add_internal(0x30);
        assert_eq!(breakpoints.user_at(0x30), None);
        assert!(breakpoints.has_site(0x30));

        breakpoints.clear_internal();
        assert!(!breakpoints.has_site(0x30));
        assert_eq!(breakpoints.user_at(0x10), Some(1));
    }

    #[test]
    fn an_exited_debuggee_leaves_nothing_to_restore() {
        let mut breakpoints = Breakpoints::default();
        let mut memory = Memory::default();
        breakpoints.add(1, vec![0x10]);
        breakpoints.plant(&mut memory).unwrap();
        breakpoints.forget_planted();
        let writes = memory.writes;
        breakpoints.unplant(&mut memory).unwrap();
        assert_eq!(memory.writes, writes);
        assert!(breakpoints.delete(1));
    }
}
