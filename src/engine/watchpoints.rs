//! Fixed-address scalar watches, one hardware slot per user-visible record.
use super::inspection::{self, ScalarLocation};
use crate::arch;
use crate::process::Process;
use crate::transcript::Value;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("all four hardware watchpoint slots are in use")]
    Capacity,
    #[error("watch address must be aligned to its {0}-byte width")]
    Alignment(usize),
    #[error(transparent)]
    Inspection(#[from] inspection::Error),
    #[error(transparent)]
    Process(#[from] nix::errno::Errno),
}

type Result<T> = std::result::Result<T, Error>;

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
    /// Watches the scalar at `location` in a free slot. A watch that fails
    /// takes no slot and leaves the records as they were.
    pub fn add(
        &mut self,
        process: &mut impl Process,
        number: u32,
        expression: String,
        location: ScalarLocation,
    ) -> Result<()> {
        if !location.address.is_multiple_of(location.width() as u64) {
            return Err(Error::Alignment(location.width()));
        }
        let value = location.read(process)?;
        let slot = (0..arch::WATCH_SLOTS)
            .find(|&slot| !self.records.iter().any(|w| w.slot == slot))
            .ok_or(Error::Capacity)?;
        // The address goes in first: a slot is ignored until DR7 enables it,
        // so a failure to enable leaves nothing to undo.
        let control = process.debug_reg(arch::DR_CONTROL)?;
        process.set_debug_reg(slot, location.address)?;
        process.set_debug_reg(
            arch::DR_CONTROL,
            arch::watch_writes(control, slot, location.width()),
        )?;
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
            let control = process.debug_reg(arch::DR_CONTROL)?;
            process.set_debug_reg(arch::DR_CONTROL, arch::disable_slot(control, slot))?;
        }
        self.records.remove(index);
        Ok(true)
    }
}

/// A watched value that a write changed.
pub(super) struct Change {
    pub number: u32,
    pub expression: String,
    pub old: Value,
    pub new: Value,
}

impl Watchpoints {
    /// Re-reads every watched value, all of them before updating any.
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

    /// The changes among the watches whose slots DR6 `status` reports hit,
    /// in number order. Reads every value before updating any.
    pub fn hits(&mut self, process: &mut impl Process, status: u64) -> Result<Vec<Change>> {
        let hit = |watch: &Watch| arch::slot_hit(status, watch.slot);
        let values = self
            .records
            .iter()
            .filter(|watch| hit(watch))
            .map(|watch| watch.location.read(process))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(self
            .records
            .iter_mut()
            .filter(|watch| hit(watch))
            .zip(values)
            .filter(|(watch, value)| watch.value != *value)
            .map(|(watch, value)| Change {
                number: watch.number,
                expression: watch.expression.clone(),
                old: std::mem::replace(&mut watch.value, value.clone()),
                new: value,
            })
            .collect())
    }
}
