//! The canonical frame address of the stopped x86-64 frame.

use std::rc::Rc;

use gimli::{
    BaseAddresses, CfaRule, EhFrame, EndianRcSlice, RunTimeEndian, UnwindContext, UnwindSection,
};

use crate::arch;
use crate::elf::Reader;
use crate::process::Regs;

/// The `.eh_frame` unwind rules. An executable without that section has
/// none, and finds no frame anywhere, as one does outside every rule's range.
#[derive(Clone, Debug)]
pub(crate) struct FrameInfo {
    section: EhFrame<Reader>,
    bases: BaseAddresses,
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
        let row = self.section.unwind_info_for_address(
            &self.bases,
            &mut context,
            regs.rip,
            EhFrame::cie_from_offset,
        )?;
        match *row.cfa() {
            CfaRule::RegisterAndOffset { register, offset } => arch::dwarf_register(regs, register)
                .ok_or(gimli::Error::NoUnwindInfoForAddress)?
                .checked_add_signed(offset)
                .ok_or(gimli::Error::NoUnwindInfoForAddress),
            CfaRule::Expression(_) => Err(gimli::Error::NoUnwindInfoForAddress),
        }
    }
}
