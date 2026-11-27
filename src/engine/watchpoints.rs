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
    /// Prepare without publishing a logical watch. Installation must succeed first.
    pub fn prepare(
        &self,
        process: &mut impl Process,
        number: u32,
        expression: String,
        location: ScalarLocation,
    ) -> Result<Watch> {
        if !location.address.is_multiple_of(location.width() as u64) {
            return Err(Error::Alignment(location.width()));
        }
        let slot = (0..4)
            .find(|slot| !self.records.iter().any(|w| w.slot == *slot))
            .ok_or(Error::Capacity)?;
        let value = location.read(process)?;
        Ok(Watch {
            number,
            expression,
            location,
            value,
            slot,
        })
    }
}
