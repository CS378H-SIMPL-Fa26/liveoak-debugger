//! What the debugger reads about the program from its DWARF.

use gimli::Dwarf;

use crate::elf::{Executable, Reader};
use crate::frame::FrameInfo;
use crate::line_table::LineTable;
use crate::subprograms::Subprograms;
use crate::variables::Variables;

#[derive(Clone, Debug, Default)]
pub struct DebugInfo {
    pub lines: LineTable,
    pub subprograms: Subprograms,
    pub(crate) variables: Variables,
    pub(crate) frames: Option<FrameInfo>,
}

impl DebugInfo {
    pub fn from_executable(executable: &Executable) -> gimli::Result<Self> {
        let mut debug = Self::read(&executable.dwarf)?;
        debug.frames = executable.frames.clone();
        Ok(debug)
    }

    pub fn read(dwarf: &Dwarf<Reader>) -> gimli::Result<Self> {
        Ok(Self {
            lines: LineTable::read(dwarf)?,
            subprograms: Subprograms::read(dwarf)?,
            variables: Variables::read(dwarf)?,
            frames: None,
        })
    }
}
