//! Reading a debuggee executable: its DWARF sections and unwind rules.

use std::borrow::Cow;
use std::path::Path;
use std::rc::Rc;

use gimli::{Dwarf, EndianRcSlice, RunTimeEndian, SectionId};
use object::{Architecture, Object, ObjectSection};

use super::frame::FrameInfo;

/// The reader the DWARF parsers work over: shared, owned section bytes.
pub type Reader = EndianRcSlice<RunTimeEndian>;

/// Why an executable could not be loaded.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot read executable: {0}")]
    Io(#[from] std::io::Error),
    #[error("malformed executable: {0}")]
    Object(#[from] object::Error),
    #[error("not an ELF executable")]
    NotElf,
    #[error("expected an x86-64 executable, found {0:?}")]
    NotX86_64(Architecture),
}

/// A parsed x86-64 ELF executable.
pub struct Executable {
    pub(crate) dwarf: Dwarf<Reader>,
    pub(crate) frames: FrameInfo,
}

impl Executable {
    pub fn load(path: &Path) -> Result<Self, Error> {
        Self::parse(&std::fs::read(path)?)
    }

    fn parse(data: &[u8]) -> Result<Self, Error> {
        let file = object::File::parse(data)?;
        if file.format() != object::BinaryFormat::Elf {
            return Err(Error::NotElf);
        }
        if file.architecture() != Architecture::X86_64 {
            return Err(Error::NotX86_64(file.architecture()));
        }
        Ok(Self {
            dwarf: load_dwarf(&file)?,
            frames: load_frames(&file)?,
        })
    }
}

fn load_frames(file: &object::File) -> Result<FrameInfo, Error> {
    let Some(section) = file.section_by_name(".eh_frame") else {
        return Ok(FrameInfo::default());
    };
    let address_of = |name| {
        file.section_by_name(name)
            .map_or(0, |section| section.address())
    };
    Ok(FrameInfo::new(
        EndianRcSlice::new(Rc::from(section.uncompressed_data()?), endian(file)),
        section.address(),
        address_of(".text"),
        address_of(".got"),
    ))
}

fn endian(file: &object::File) -> RunTimeEndian {
    if file.is_little_endian() {
        RunTimeEndian::Little
    } else {
        RunTimeEndian::Big
    }
}

/// Loads every DWARF section present; absent sections read as empty.
fn load_dwarf(file: &object::File) -> Result<Dwarf<Reader>, Error> {
    let endian = endian(file);
    Dwarf::load(|id: SectionId| -> Result<Reader, Error> {
        let data = match file.section_by_name(id.name()) {
            Some(section) => section.uncompressed_data()?,
            None => Cow::Borrowed(&[][..]),
        };
        Ok(EndianRcSlice::new(Rc::from(data), endian))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // The debugger accepts x86-64 ELF, while laptop test binaries may be Mach-O.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn reads_this_test_binary() {
        let exe = Executable::load(&std::env::current_exe().unwrap()).unwrap();
        assert!(
            exe.dwarf.units().next().unwrap().is_some(),
            "debug info present"
        );
    }

    #[test]
    fn rejects_non_elf_input() {
        assert!(matches!(
            Executable::parse(b"not an executable"),
            Err(Error::Object(_))
        ));
    }
}
