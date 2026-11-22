//! The program's functions.

use std::ops::Range;

use gimli::{AttributeValue, Dwarf, Reader as _};

use crate::elf::Reader;
use crate::unit;

/// One function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subprogram {
    /// The source name.
    pub name: String,
    pub range: Range<u64>,
    /// Set only on the C entry point.
    pub external: bool,
}

/// The subprograms, sorted by address.
#[derive(Clone, Debug, Default)]
pub struct Subprograms {
    subprograms: Vec<Subprogram>,
}

impl Subprograms {
    pub fn read(dwarf: &Dwarf<Reader>) -> gimli::Result<Self> {
        let Some(unit) = unit::liveoak(dwarf)? else {
            return Ok(Self::default());
        };
        let unit = unit.unit_ref(dwarf);
        let mut subprograms = Vec::new();
        let mut entries = unit.entries();
        while let Some(entry) = entries.next_dfs()? {
            if entry.tag() != gimli::DW_TAG_subprogram {
                continue;
            }
            let (Some(name), Some(low)) = (
                entry.attr_value(gimli::DW_AT_name),
                entry.attr_value(gimli::DW_AT_low_pc),
            ) else {
                continue;
            };
            let Some(low) = unit.attr_address(low)? else {
                continue;
            };
            // DWARF 5 gives `high_pc` as a length unless its form is an address.
            let high = match entry.attr_value(gimli::DW_AT_high_pc) {
                Some(AttributeValue::Addr(high)) => high,
                Some(length) => match length.udata_value() {
                    Some(length) => low + length,
                    None => continue,
                },
                None => continue,
            };
            subprograms.push(Subprogram {
                name: unit.attr_string(name)?.to_string_lossy()?.into_owned(),
                range: low..high,
                external: matches!(
                    entry.attr_value(gimli::DW_AT_external),
                    Some(AttributeValue::Flag(true))
                ),
            });
        }
        Ok(subprograms.into_iter().collect())
    }

    /// The subprogram whose code covers `address`.
    pub fn containing(&self, address: u64) -> Option<&Subprogram> {
        let after = self
            .subprograms
            .partition_point(|subprogram| subprogram.range.start <= address);
        self.subprograms[..after]
            .last()
            .filter(|subprogram| subprogram.range.contains(&address))
    }

    /// The program's methods and constructors with this source name, in
    /// address order. The C entry point, also named `main`, is not one of
    /// them.
    pub fn named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Subprogram> {
        self.subprograms
            .iter()
            .filter(move |subprogram| !subprogram.external && subprogram.name == name)
    }
}

impl FromIterator<Subprogram> for Subprograms {
    fn from_iter<I: IntoIterator<Item = Subprogram>>(subprograms: I) -> Self {
        let mut subprograms: Vec<_> = subprograms.into_iter().collect();
        subprograms.sort_by_key(|subprogram| subprogram.range.start);
        Self { subprograms }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subprogram(name: &str, range: Range<u64>, external: bool) -> Subprogram {
        Subprogram {
            name: name.into(),
            range,
            external,
        }
    }

    fn program() -> Subprograms {
        [
            subprogram("main", 0x40..0x50, true),
            subprogram("area", 0x10..0x20, false),
            subprogram("main", 0x30..0x40, false),
            subprogram("area", 0x20..0x28, false),
        ]
        .into_iter()
        .collect()
    }

    #[test]
    fn containing_finds_the_covering_subprogram_and_nothing_in_gaps() {
        let program = program();
        assert_eq!(program.containing(0x0f), None);
        assert_eq!(program.containing(0x10).unwrap().range, 0x10..0x20);
        assert_eq!(program.containing(0x27).unwrap().range, 0x20..0x28);
        assert_eq!(program.containing(0x28), None);
        assert!(program.containing(0x44).unwrap().external);
        assert_eq!(program.containing(0x50), None);
    }

    #[test]
    fn named_finds_every_override_but_not_the_c_entry() {
        let program = program();
        let starts = |name| {
            program
                .named(name)
                .map(|subprogram| subprogram.range.start)
                .collect::<Vec<_>>()
        };
        assert_eq!(starts("area"), [0x10, 0x20]);
        assert_eq!(starts("main"), [0x30]);
        assert_eq!(starts("bump"), []);
    }
}
