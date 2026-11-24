//! What the debugger reads about the program from its DWARF.

use gimli::Dwarf;

use crate::elf::Reader;
use crate::line_table::LineTable;
use crate::subprograms::Subprograms;

#[derive(Clone, Debug, Default)]
pub struct DebugInfo {
    pub lines: LineTable,
    pub subprograms: Subprograms,
}

impl DebugInfo {
    pub fn read(dwarf: &Dwarf<Reader>) -> gimli::Result<Self> {
        Ok(Self {
            lines: LineTable::read(dwarf)?,
            subprograms: Subprograms::read(dwarf)?,
        })
    }
}
