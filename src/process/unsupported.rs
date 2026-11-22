//! Stands in for the ptrace backend off Linux x86-64.

use std::io;
use std::path::Path;

use super::{Process, Regs, Result, Stop};

pub enum PtraceProcess {}

impl PtraceProcess {
    pub fn launch(_program: &Path) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "live debugging needs Linux on x86-64",
        ))
    }
}

impl Process for PtraceProcess {
    fn read_mem(&mut self, _addr: u64, _buf: &mut [u8]) -> Result<()> {
        match *self {}
    }

    fn write_mem(&mut self, _addr: u64, _data: &[u8]) -> Result<()> {
        match *self {}
    }

    fn regs(&mut self) -> Result<Regs> {
        match *self {}
    }

    fn set_regs(&mut self, _regs: &Regs) -> Result<()> {
        match *self {}
    }

    fn debug_reg(&mut self, _index: usize) -> Result<u64> {
        match *self {}
    }

    fn set_debug_reg(&mut self, _index: usize, _value: u64) -> Result<()> {
        match *self {}
    }

    fn cont(&mut self) -> Result<()> {
        match *self {}
    }

    fn step(&mut self) -> Result<()> {
        match *self {}
    }

    fn wait(&mut self) -> Result<Stop> {
        match *self {}
    }
}
