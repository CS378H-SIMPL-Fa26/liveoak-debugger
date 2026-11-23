//! The LiveOak compilation unit among an executable's units.

use gimli::{Dwarf, Reader as _, Unit};

use crate::elf::Reader;

/// What the LiveOak compiler names itself in its unit's `DW_AT_producer`.
const PRODUCER: &str = "liveoakc";

/// The unit the LiveOak compiler produced, if the executable has one.
pub fn liveoak(dwarf: &Dwarf<Reader>) -> gimli::Result<Option<Unit<Reader>>> {
    let mut units = dwarf.units();
    while let Some(header) = units.next()? {
        let unit = dwarf.unit(header)?;
        if is_liveoak(&unit.unit_ref(dwarf))? {
            return Ok(Some(unit));
        }
    }
    Ok(None)
}

fn is_liveoak(unit: &gimli::UnitRef<Reader>) -> gimli::Result<bool> {
    let mut entries = unit.entries();
    let Some(root) = entries.next_dfs()? else {
        return Ok(false);
    };
    match root.attr_value(gimli::DW_AT_producer) {
        Some(producer) => Ok(unit.attr_string(producer)?.to_string_lossy()? == PRODUCER),
        None => Ok(false),
    }
}
