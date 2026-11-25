//! What the debugger reads about the program from its DWARF and CFI.

use crate::elf::Executable;
use crate::frame::FrameInfo;
use crate::line_table::LineTable;
use crate::subprograms::Subprograms;
use crate::types::Types;

#[derive(Clone, Debug, Default)]
pub struct DebugInfo {
    pub lines: LineTable,
    pub subprograms: Subprograms,
    pub types: Types,
    /// The `.eh_frame` unwind rules, if the executable has them.
    pub(crate) frames: Option<FrameInfo>,
}

impl DebugInfo {
    pub fn read(executable: &Executable) -> gimli::Result<Self> {
        let dwarf = &executable.dwarf;
        Ok(Self {
            lines: LineTable::read(dwarf)?,
            subprograms: Subprograms::read(dwarf)?,
            types: Types::read(dwarf)?,
            frames: executable.frames.clone(),
        })
    }
}
