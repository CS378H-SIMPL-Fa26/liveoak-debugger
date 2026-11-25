//! What the debugger reads about the program from its DWARF and CFI.

use crate::elf::Executable;
use crate::frame::FrameInfo;
use crate::globals::Globals;
use crate::line_table::LineTable;
use crate::subprograms::Subprograms;
use crate::types::Types;
use crate::unit;

/// Why the debug information cannot be read.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no LiveOak debug information (was it compiled with -g?)")]
    NoUnit,
    #[error("malformed debug information: {0}")]
    Dwarf(#[from] gimli::Error),
}

#[derive(Clone, Debug, Default)]
pub struct DebugInfo {
    pub lines: LineTable,
    pub subprograms: Subprograms,
    pub types: Types,
    pub globals: Globals,
    /// The `.eh_frame` unwind rules, if the executable has them.
    pub(crate) frames: Option<FrameInfo>,
}

impl DebugInfo {
    pub fn read(executable: &Executable) -> Result<Self, Error> {
        let dwarf = &executable.dwarf;
        let unit = unit::liveoak(dwarf)?.ok_or(Error::NoUnit)?;
        let unit = unit.unit_ref(dwarf);
        Ok(Self {
            lines: LineTable::read(&unit)?,
            subprograms: Subprograms::read(&unit)?,
            types: Types::read(&unit)?,
            globals: Globals::read(&unit)?,
            frames: executable.frames.clone(),
        })
    }
}
