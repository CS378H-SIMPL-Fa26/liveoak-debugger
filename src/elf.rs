//! Reading a debuggee executable: its function symbols and DWARF sections.

use std::borrow::Cow;
use std::path::Path;
use std::rc::Rc;

use gimli::{Dwarf, EndianRcSlice, RunTimeEndian, SectionId};
use object::{Architecture, Object, ObjectSection, ObjectSymbol, SymbolKind};

use crate::frame::FrameInfo;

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

/// A function symbol from `.symtab`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Function {
    pub name: String,
    pub address: u64,
    pub size: u64,
}

impl Function {
    fn contains(&self, address: u64) -> bool {
        address == self.address || (self.address..self.address + self.size).contains(&address)
    }
}

/// The function symbols of an executable, sorted by address.
#[derive(Clone, Debug, Default)]
pub struct Symbols {
    functions: Vec<Function>,
}

impl Symbols {
    fn read(file: &object::File) -> Result<Self, Error> {
        let mut functions = file
            .symbols()
            .filter(|symbol| symbol.kind() == SymbolKind::Text && symbol.is_definition())
            .map(|symbol| {
                Ok(Function {
                    name: symbol.name()?.to_owned(),
                    address: symbol.address(),
                    size: symbol.size(),
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        functions.sort_by_key(|function| function.address);
        Ok(Self { functions })
    }

    pub fn functions(&self) -> &[Function] {
        &self.functions
    }

    /// The function with this exact symbol name.
    pub fn by_name(&self, name: &str) -> Option<&Function> {
        self.functions.iter().find(|function| function.name == name)
    }

    /// The function whose code covers `address`.
    pub fn containing(&self, address: u64) -> Option<&Function> {
        let after = self
            .functions
            .partition_point(|function| function.address <= address);
        self.functions[..after]
            .iter()
            .rev()
            .take_while(|function| function.address == self.functions[after - 1].address)
            .find(|function| function.contains(address))
    }
}

/// A parsed x86-64 ELF executable.
pub struct Executable {
    pub symbols: Symbols,
    pub dwarf: Dwarf<Reader>,
    pub(crate) frames: Option<FrameInfo>,
}

impl Executable {
    pub fn load(path: &Path) -> Result<Self, Error> {
        Self::parse(&std::fs::read(path)?)
    }

    pub fn parse(data: &[u8]) -> Result<Self, Error> {
        let file = object::File::parse(data)?;
        if file.format() != object::BinaryFormat::Elf {
            return Err(Error::NotElf);
        }
        if file.architecture() != Architecture::X86_64 {
            return Err(Error::NotX86_64(file.architecture()));
        }
        Ok(Self {
            symbols: Symbols::read(&file)?,
            dwarf: load_dwarf(&file)?,
            frames: load_frames(&file)?,
        })
    }
}

fn load_frames(file: &object::File) -> Result<Option<FrameInfo>, Error> {
    let Some(section) = file.section_by_name(".eh_frame") else {
        return Ok(None);
    };
    let address_of = |name| {
        file.section_by_name(name)
            .map_or(0, |section| section.address())
    };
    Ok(Some(FrameInfo::new(
        EndianRcSlice::new(Rc::from(section.uncompressed_data()?), endian(file)),
        section.address(),
        address_of(".text"),
        address_of(".got"),
    )))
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

    fn function(name: &str, address: u64, size: u64) -> Function {
        Function {
            name: name.to_owned(),
            address,
            size,
        }
    }

    fn symbols(functions: Vec<Function>) -> Symbols {
        Symbols { functions }
    }

    #[test]
    fn containing_finds_the_covering_function() {
        let symbols = symbols(vec![function("a", 0x100, 0x10), function("b", 0x110, 0x20)]);
        assert_eq!(symbols.containing(0x100).unwrap().name, "a");
        assert_eq!(symbols.containing(0x10f).unwrap().name, "a");
        assert_eq!(symbols.containing(0x110).unwrap().name, "b");
        assert_eq!(symbols.containing(0x12f).unwrap().name, "b");
    }

    #[test]
    fn containing_rejects_gaps_and_out_of_range() {
        let symbols = symbols(vec![function("a", 0x100, 0x10), function("b", 0x200, 0x10)]);
        assert!(symbols.containing(0xff).is_none());
        assert!(symbols.containing(0x110).is_none());
        assert!(symbols.containing(0x210).is_none());
    }

    #[test]
    fn containing_matches_a_sizeless_symbol_only_at_its_address() {
        let symbols = symbols(vec![function("start", 0x100, 0)]);
        assert_eq!(symbols.containing(0x100).unwrap().name, "start");
        assert!(symbols.containing(0x101).is_none());
    }

    // The debugger accepts x86-64 ELF, while laptop test binaries may be Mach-O.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn reads_this_test_binary() {
        let exe = Executable::load(&std::env::current_exe().unwrap()).unwrap();
        let main = exe.symbols.by_name("main").expect("a main symbol");
        assert_eq!(exe.symbols.containing(main.address).unwrap().name, "main");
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
