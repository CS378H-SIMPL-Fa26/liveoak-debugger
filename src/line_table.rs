//! The `.debug_line` map from code addresses to source lines.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

use gimli::{Dwarf, Reader as _};

use crate::elf::Reader;
use crate::transcript::SourceLoc;

/// The line rows of the LiveOak compilation unit, in one address-sorted
/// array. The runtime library's units, linked into the same executable, are
/// left out, so every row is a line of the program's source.
///
/// A row covers the addresses up to the next row. Line 0 marks addresses with
/// no source line, both gaps within a sequence and each sequence's end, so
/// every row's extent is bounded.
#[derive(Clone, Debug, Default)]
pub struct LineTable {
    /// File base names, each stored once.
    files: Vec<String>,
    rows: Vec<Row>,
}

#[derive(Clone, Copy, Debug)]
struct Row {
    address: u64,
    /// An index into `files`; meaningless on line 0.
    file: u32,
    line: u32,
    statement: bool,
}

impl Row {
    fn gap(address: u64) -> Self {
        Self {
            address,
            file: 0,
            line: 0,
            statement: false,
        }
    }
}

impl LineTable {
    pub fn read(dwarf: &Dwarf<Reader>) -> gimli::Result<Self> {
        let mut table = Builder::default();
        let mut units = dwarf.units();
        while let Some(header) = units.next()? {
            let unit = dwarf.unit(header)?;
            let unit = unit.unit_ref(dwarf);
            if !is_liveoak(&unit)? {
                continue;
            }
            let Some(program) = unit.line_program.clone() else {
                continue;
            };
            // This program's file indices, resolved to indices into `files`.
            let mut files = HashMap::new();
            let mut program = program.rows();
            while let Some((header, row)) = program.next_row()? {
                if row.end_sequence() {
                    table.end_sequence(row.address());
                    continue;
                }
                let line = row.line().and_then(|line| u32::try_from(line.get()).ok());
                let next = match (row.file(header), line) {
                    (Some(file), Some(line)) => {
                        let file = match files.get(&row.file_index()) {
                            Some(&index) => index,
                            None => {
                                let path = unit.attr_string(file.path_name())?;
                                let index = table.file(base_name(&path.to_string_lossy()?));
                                files.insert(row.file_index(), index);
                                index
                            }
                        };
                        Row {
                            address: row.address(),
                            file,
                            line,
                            statement: row.is_stmt(),
                        }
                    }
                    _ => Row::gap(row.address()),
                };
                table.row(next);
            }
        }
        Ok(table.finish())
    }

    /// The row covering `address`: the nearest at or below it, unless that
    /// row marks a gap.
    fn row_at(&self, address: u64) -> Option<&Row> {
        let after = self.rows.partition_point(|row| row.address <= address);
        self.rows
            .get(after.checked_sub(1)?)
            .filter(|row| row.line != 0)
    }

    fn location(&self, row: &Row) -> SourceLoc {
        SourceLoc {
            file: self.files[row.file as usize].clone(),
            line: row.line,
        }
    }

    /// The source line `address` is on, anywhere within that line's code:
    /// where the debuggee is, not where a step may stop.
    pub fn line_of(&self, address: u64) -> Option<SourceLoc> {
        self.row_at(address).map(|row| self.location(row))
    }

    /// The statement that begins exactly at `address`: a row that starts
    /// there and is marked `is_stmt`. Steps stop only at these. A lookup by
    /// nearest row would take every instruction of a statement for its start.
    pub fn statement_at(&self, address: u64) -> Option<SourceLoc> {
        let row = self.row_at(address)?;
        (row.address == address && row.statement).then(|| self.location(row))
    }
}

/// Builds a table from rows that each cover one range, as separate sequences.
impl FromIterator<(Range<u64>, SourceLoc)> for LineTable {
    fn from_iter<I: IntoIterator<Item = (Range<u64>, SourceLoc)>>(rows: I) -> Self {
        let mut table = Builder::default();
        for (range, loc) in rows {
            let file = table.file(&loc.file);
            table.row(Row {
                address: range.start,
                file,
                line: loc.line,
                statement: true,
            });
            table.end_sequence(range.end);
        }
        table.finish()
    }
}

/// What the LiveOak compiler names itself in its unit's `DW_AT_producer`.
const PRODUCER: &str = "liveoakc";

/// Whether the LiveOak compiler produced this unit.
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

fn base_name(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
}

/// Collects sequences of rows in address order, one sequence at a time.
#[derive(Default)]
struct Builder {
    files: HashMap<String, u32>,
    rows: Vec<Row>,
    /// The current sequence's latest row, kept once a later row shows that it
    /// covers some code.
    open: Option<Row>,
}

impl Builder {
    fn file(&mut self, name: &str) -> u32 {
        if let Some(&index) = self.files.get(name) {
            return index;
        }
        let index = u32::try_from(self.files.len()).expect("fewer than 2^32 files");
        self.files.insert(name.to_owned(), index);
        index
    }

    fn row(&mut self, row: Row) {
        if let Some(open) = self.open.replace(row)
            && open.address < row.address
        {
            self.rows.push(open);
        }
    }

    fn end_sequence(&mut self, address: u64) {
        self.row(Row::gap(address));
        self.rows.extend(self.open.take());
    }

    fn finish(mut self) -> LineTable {
        // Where one sequence ends and the next begins, the end sorts first so
        // the new sequence's row covers the address.
        self.rows.sort_by_key(|row| (row.address, row.line != 0));
        let mut files = vec![String::new(); self.files.len()];
        for (name, index) in self.files {
            files[index as usize] = name;
        }
        LineTable {
            files,
            rows: self.rows,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loc(line: u32) -> SourceLoc {
        SourceLoc {
            file: "a.lo".into(),
            line,
        }
    }

    #[test]
    fn finds_the_row_covering_an_address_and_nothing_in_gaps() {
        let table: LineTable = [(0x20..0x30, loc(5)), (0x10..0x18, loc(2))]
            .into_iter()
            .collect();
        assert_eq!(table.line_of(0x0f), None);
        assert_eq!(table.line_of(0x10), Some(loc(2)));
        assert_eq!(table.line_of(0x17), Some(loc(2)));
        assert_eq!(table.line_of(0x18), None);
        assert_eq!(table.line_of(0x20), Some(loc(5)));
        assert_eq!(table.line_of(0x30), None);
    }

    #[test]
    fn a_sequence_starting_where_another_ends_covers_the_shared_address() {
        let table: LineTable = [(0x20..0x30, loc(3)), (0x10..0x20, loc(2))]
            .into_iter()
            .collect();
        assert_eq!(table.line_of(0x1f), Some(loc(2)));
        assert_eq!(table.line_of(0x20), Some(loc(3)));
    }

    #[test]
    fn an_empty_row_covers_nothing() {
        let table: LineTable = [(0x10..0x10, loc(2))].into_iter().collect();
        assert_eq!(table.line_of(0x10), None);
    }
}
