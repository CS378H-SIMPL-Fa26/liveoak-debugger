//! The canonical frame address and saved registers described by `.eh_frame`.

use std::rc::Rc;

use gimli::{
    BaseAddresses, CfaRule, EhFrame, EndianRcSlice, RegisterRule, RunTimeEndian, UnwindContext,
    UnwindSection, UnwindTableRow, X86_64,
};

use super::elf::Reader;
use crate::arch;
use crate::process::Regs;

/// The `.eh_frame` unwind rules. An executable without that section has
/// none, and finds no frame anywhere, as one does outside every rule's range.
#[derive(Clone, Debug)]
pub(crate) struct FrameInfo {
    section: EhFrame<Reader>,
    bases: BaseAddresses,
}

pub(crate) struct CallerRules {
    pub cfa: u64,
    pub rip: RegisterRule<usize>,
    pub rbp: RegisterRule<usize>,
}

impl Default for FrameInfo {
    fn default() -> Self {
        let empty = EndianRcSlice::new(Rc::from([]), RunTimeEndian::Little);
        Self::new(empty, 0, 0, 0)
    }
}

impl FrameInfo {
    pub fn new(reader: Reader, address: u64, text: u64, got: u64) -> Self {
        let mut section = EhFrame::from(reader);
        section.set_address_size(8);
        let bases = BaseAddresses::default()
            .set_eh_frame(address)
            .set_text(text)
            .set_got(got);
        Self { section, bases }
    }

    pub fn cfa(&self, regs: &Regs) -> gimli::Result<u64> {
        let mut context = UnwindContext::new();
        cfa(self.row(regs.rip, &mut context)?.cfa(), regs)
    }

    pub fn caller_rules(&self, pc: u64, regs: &Regs) -> gimli::Result<CallerRules> {
        let mut context = UnwindContext::new();
        let row = self.row(pc, &mut context)?;
        Ok(CallerRules {
            cfa: cfa(row.cfa(), regs)?,
            rip: row.register(X86_64::RA).unwrap_or(RegisterRule::Undefined),
            // The compiler leaves callee-preserved rbp intact until its
            // prologue saves it and sets an explicit offset rule.
            rbp: row.register(X86_64::RBP).unwrap_or(RegisterRule::SameValue),
        })
    }

    fn row<'a>(
        &self,
        pc: u64,
        context: &'a mut UnwindContext<usize>,
    ) -> gimli::Result<&'a UnwindTableRow<usize>> {
        self.section
            .unwind_info_for_address(&self.bases, context, pc, EhFrame::cie_from_offset)
    }
}

fn cfa(rule: &CfaRule<usize>, regs: &Regs) -> gimli::Result<u64> {
    match *rule {
        CfaRule::RegisterAndOffset { register, offset } => arch::dwarf_register(regs, register)
            .and_then(|value| value.checked_add_signed(offset))
            .ok_or(gimli::Error::NoUnwindInfoForAddress),
        CfaRule::Expression(_) => Err(gimli::Error::NoUnwindInfoForAddress),
    }
}
