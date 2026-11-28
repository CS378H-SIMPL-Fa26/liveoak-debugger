//! The program's functions.

use std::ops::Range;

use gimli::{AttributeValue, DebuggingInformationEntry, Operation, Reader as _, UnitRef};

use super::elf::Reader;
use super::types::{self, TypeId};

/// One function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subprogram {
    /// The source name.
    pub name: String,
    pub range: Range<u64>,
    /// Set only on the C entry point.
    pub external: bool,
    /// The parameters, `this` first, then the locals, in source order. Their
    /// locations are relative to the CFA.
    pub variables: Vec<Variable>,
}

/// A parameter, a local, or one of the pre-bound `in`, `out` and `err`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    pub parameter: bool,
    pub ty: TypeId,
    pub location: VariableLocation,
}

/// Where a variable lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VariableLocation {
    /// `DW_OP_fbreg`: its home slot, this many bytes from the frame base.
    FrameOffset(i64),
    /// `DW_OP_addr`: a fixed address.
    Address(u64),
}

/// The subprograms, sorted by address.
#[derive(Clone, Debug, Default)]
pub struct Subprograms {
    subprograms: Vec<Subprogram>,
}

impl Subprograms {
    pub fn read(unit: &UnitRef<'_, Reader>) -> gimli::Result<Self> {
        let mut subprograms = Vec::new();
        let mut tree = unit.entries_tree(None)?;
        let mut children = tree.root()?.children();
        while let Some(child) = children.next()? {
            let entry = child.entry();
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
            let name = unit.attr_string(name)?.to_string_lossy()?.into_owned();
            let external = matches!(
                entry.attr_value(gimli::DW_AT_external),
                Some(AttributeValue::Flag(true))
            );
            // The DWARF subset fixes every frame base as the CFA; variables
            // relative to any other base could not be found.
            let mut variables = Vec::new();
            if matches!(
                single_op(unit, entry, gimli::DW_AT_frame_base)?,
                Some(Operation::CallFrameCFA)
            ) {
                let mut entries = child.children();
                while let Some(variable) = entries.next()? {
                    if let Some(variable) = Variable::read(unit, variable.entry())? {
                        variables.push(variable);
                    }
                }
            }
            subprograms.push(Subprogram {
                name,
                range: low..high,
                external,
                variables,
            });
        }
        Ok(subprograms.into_iter().collect())
    }

    /// The method or constructor whose code covers `address`. The C entry
    /// point is not one of them.
    pub fn containing(&self, address: u64) -> Option<&Subprogram> {
        self.at(address).filter(|subprogram| !subprogram.external)
    }

    /// The subprogram whose code covers `address`, the C entry point
    /// included.
    pub fn at(&self, address: u64) -> Option<&Subprogram> {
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

impl Variable {
    /// The variable `entry` describes, if it is a parameter or variable with
    /// the name, type and single location the DWARF subset gives every one.
    pub(crate) fn read(
        unit: &UnitRef<'_, Reader>,
        entry: &DebuggingInformationEntry<Reader>,
    ) -> gimli::Result<Option<Self>> {
        let parameter = match entry.tag() {
            gimli::DW_TAG_formal_parameter => true,
            gimli::DW_TAG_variable => false,
            _ => return Ok(None),
        };
        let Some(name) = types::name(unit, entry)? else {
            return Ok(None);
        };
        let Some(ty) = types::type_ref(entry) else {
            return Ok(None);
        };
        let location = match single_op(unit, entry, gimli::DW_AT_location)? {
            Some(Operation::FrameOffset { offset }) => VariableLocation::FrameOffset(offset),
            Some(Operation::Address { address }) => VariableLocation::Address(address),
            _ => return Ok(None),
        };
        Ok(Some(Self {
            name,
            parameter,
            ty,
            location,
        }))
    }
}

/// The operation of a one-operation `attr` expression; `None` when it is
/// absent or longer.
fn single_op(
    unit: &UnitRef<'_, Reader>,
    entry: &DebuggingInformationEntry<Reader>,
    attr: gimli::DwAt,
) -> gimli::Result<Option<Operation<Reader>>> {
    let Some(AttributeValue::Exprloc(expr)) = entry.attr_value(attr) else {
        return Ok(None);
    };
    let mut ops = expr.operations(unit.encoding());
    let op = ops.next()?;
    if ops.next()?.is_some() {
        return Ok(None);
    }
    Ok(op)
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
            variables: Vec::new(),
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
    fn containing_finds_the_covering_subprogram_and_nothing_in_gaps_or_the_c_entry() {
        let program = program();
        assert_eq!(program.containing(0x0f), None);
        assert_eq!(program.containing(0x10).unwrap().range, 0x10..0x20);
        assert_eq!(program.containing(0x27).unwrap().range, 0x20..0x28);
        assert_eq!(program.containing(0x28), None);
        assert_eq!(program.containing(0x44), None);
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
