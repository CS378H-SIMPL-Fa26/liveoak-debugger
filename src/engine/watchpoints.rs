//! Fixed-address scalar watches, one hardware slot per user-visible record.
use super::inspection::{self, ScalarLocation};
use crate::process::Process;
use crate::transcript::Value;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("all four hardware watchpoint slots are in use")]
    Capacity,
    #[error("watch address must be aligned to its {0}-byte width")]
    Alignment(usize),
    #[error(
        "watch installation failed ({install}); restoring the disabled slot failed ({rollback})"
    )]
    Rollback {
        install: nix::errno::Errno,
        rollback: nix::errno::Errno,
    },
    #[error(transparent)]
    Inspection(#[from] inspection::Error),
    #[error(transparent)]
    Process(#[from] nix::errno::Errno),
}

type Result<T> = std::result::Result<T, Error>;

/// Validated scalar data that does not yet own hardware coverage.
#[derive(Debug)]
pub(super) struct PreparedWatch {
    number: u32,
    expression: String,
    location: ScalarLocation,
    value: Value,
}

#[derive(Debug)]
pub(super) struct Watch {
    pub number: u32,
    pub expression: String,
    pub location: ScalarLocation,
    pub value: Value,
    pub slot: usize,
}

#[derive(Default)]
pub(super) struct Watchpoints {
    // In creation (and hence increasing user ID) order, not slot order.
    pub records: Vec<Watch>,
}

impl Watchpoints {
    /// Prepare without publishing a logical watch. Installation must succeed first.
    pub fn prepare(
        process: &mut impl Process,
        number: u32,
        expression: String,
        location: ScalarLocation,
    ) -> Result<PreparedWatch> {
        if !location.address.is_multiple_of(location.width() as u64) {
            return Err(Error::Alignment(location.width()));
        }
        let value = location.read(process)?;
        Ok(PreparedWatch {
            number,
            expression,
            location,
            value,
        })
    }
}

impl Watchpoints {
    pub fn install(&mut self, process: &mut impl Process, watch: PreparedWatch) -> Result<()> {
        let control = process.debug_reg(7)?;
        // Do not overwrite slots owned by another debug facility.
        let slot = (0..4)
            .find(|&slot| {
                control & (3 << (2 * slot)) == 0 && !self.records.iter().any(|w| w.slot == slot)
            })
            .ok_or(Error::Capacity)?;
        let old_address = process.debug_reg(slot)?;
        let configured = configure(control, slot, watch.location.width())?;
        // Clear stale status before enabling the new slot.
        let status = process.debug_reg(6)?;
        process.set_debug_reg(6, status & !(1 << slot))?;
        process.set_debug_reg(slot, watch.location.address)?;
        if let Err(install) = process.set_debug_reg(7, configured) {
            // POKEUSER validates before committing DR7. The slot stays disabled.
            if let Err(rollback) = process.set_debug_reg(slot, old_address) {
                return Err(Error::Rollback { install, rollback });
            }
            return Err(install.into());
        }
        let PreparedWatch {
            number,
            expression,
            location,
            value,
        } = watch;
        self.records.push(Watch {
            number,
            expression,
            location,
            value,
            slot,
        });
        Ok(())
    }

    pub fn delete(
        &mut self,
        process: &mut impl Process,
        number: u32,
        exited: bool,
    ) -> Result<bool> {
        let Some(index) = self.records.iter().position(|w| w.number == number) else {
            return Ok(false);
        };
        if !exited {
            let slot = self.records[index].slot;
            let control = process.debug_reg(7)?;
            process.set_debug_reg(7, control & !slot_mask(slot))?;
        }
        self.records.remove(index);
        Ok(true)
    }
}

fn slot_mask(slot: usize) -> u64 {
    (3 << (2 * slot)) | (15 << (16 + 4 * slot))
}

fn configure(
    control: u64,
    slot: usize,
    width: usize,
) -> std::result::Result<u64, nix::errno::Errno> {
    if slot >= 4 {
        return Err(nix::errno::Errno::EINVAL);
    }
    let length = match width {
        1 => 0,
        2 => 1,
        4 => 3,
        8 => 2,
        _ => return Err(nix::errno::Errno::EINVAL),
    };
    Ok((control & !slot_mask(slot)) | (1 << (2 * slot)) | ((1 | (length << 2)) << (16 + 4 * slot)))
}

/// A typed change, captured before clearing status or resuming again.
pub(super) struct Change {
    pub number: u32,
    pub expression: String,
    pub old: Value,
    pub new: Value,
}

impl Watchpoints {
    pub fn owned_mask(&self) -> u64 {
        self.records.iter().fold(0, |mask, w| mask | (1 << w.slot))
    }

    /// Read every baseline before changing any, and before executing instructions.
    pub fn refresh(&mut self, process: &mut impl Process) -> Result<()> {
        let values = self
            .records
            .iter()
            .map(|w| w.location.read(process))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for (watch, value) in self.records.iter_mut().zip(values) {
            watch.value = value;
        }
        Ok(())
    }

    pub fn hits(&mut self, process: &mut impl Process, status: u64) -> Result<(u64, Vec<Change>)> {
        let control = process.debug_reg(7)?;
        let handled = self
            .records
            .iter()
            .filter(|w| control & (3 << (2 * w.slot)) != 0)
            .fold(0, |mask, w| mask | (1 << w.slot))
            & status;
        let values = self
            .records
            .iter()
            .filter(|w| handled & (1 << w.slot) != 0)
            .map(|w| Ok((w.number, w.location.read(process)?)))
            .collect::<Result<Vec<_>>>()?;
        process.set_debug_reg(6, status & !handled)?;
        let mut changes = Vec::new();
        for (number, value) in values {
            let watch = self
                .records
                .iter_mut()
                .find(|w| w.number == number)
                .unwrap();
            if value != watch.value {
                changes.push(Change {
                    number,
                    expression: watch.expression.clone(),
                    old: std::mem::replace(&mut watch.value, value.clone()),
                    new: value,
                });
            }
        }
        changes.sort_by_key(|change| change.number);
        Ok((handled, changes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encodes_write_lengths_and_preserves_other_fields() {
        for slot in 0..4 {
            for (width, bits) in [(1, 1), (2, 5), (4, 13), (8, 9)] {
                let old = 0xffff_ffff;
                let new = configure(old, slot, width).unwrap();
                assert_eq!(new & !slot_mask(slot), old & !slot_mask(slot));
                assert_eq!((new >> (16 + 4 * slot)) & 15, bits);
                assert_eq!((new >> (2 * slot)) & 3, 1);
            }
        }
        assert!(configure(0, 4, 4).is_err());
        assert!(configure(0, 0, 3).is_err());
    }
}
