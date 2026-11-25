//! Evaluate inspection commands against one stop in the debuggee.

use nix::errno::Errno;

use crate::arch;
use crate::command::Expr;
use crate::debug_info::DebugInfo;
use crate::process::{Process, Regs};
use crate::subprograms::Subprogram;
use crate::transcript::Value;
use crate::variables::{FunctionVariables, Type, TypeId, Variable};

// LiveOak's native x86-64 object and class-descriptor ABI.
const CLASS_NAME_LEN: u64 = 8;
const STRING_LEN: u64 = 16;
const STRING_DATA: u64 = 20;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("no LiveOak frame at the current instruction")]
    NoFrame,
    #[error("frame variables are unavailable before the function prologue ends")]
    InPrologue,
    #[error("no frame base at the current instruction")]
    NoFrameBase,
    #[error("no variable named \"{0}\" in the current frame")]
    UnknownVariable(String),
    #[error("no register named \"{0}\"")]
    UnknownRegister(String),
    #[error("no field named \"{field}\" in class \"{class}\"")]
    UnknownField { class: String, field: String },
    #[error("no DWARF type for class \"{0}\"")]
    UnknownClass(String),
    #[error("no supported location or type for variable \"{0}\"")]
    UnavailableVariable(String),
    #[error("unsupported LiveOak type")]
    UnsupportedType,
    #[error("expected an object reference")]
    NotReference,
    #[error("expected an address")]
    NotAddress,
    #[error("cannot dereference null")]
    Null,
    #[error("address is out of range")]
    AddressOverflow,
    #[error("invalid LiveOak string or class name")]
    InvalidText,
    #[error(transparent)]
    Process(#[from] Errno),
}

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy)]
struct Place {
    address: u64,
    ty: TypeId,
}

pub(crate) struct Inspection<'a, P> {
    process: &'a mut P,
    debug: &'a DebugInfo,
    regs: Regs,
}

impl<'a, P: Process> Inspection<'a, P> {
    pub fn new(process: &'a mut P, debug: &'a DebugInfo) -> Result<Self> {
        let regs = process.regs()?;
        Ok(Self {
            process,
            debug,
            regs,
        })
    }

    pub fn locals(&mut self) -> Result<Vec<(String, Value)>> {
        let (subprogram, function) = self.function()?;
        let mut locals = function
            .variables
            .iter()
            .filter(|v| !v.parameter && !v.artificial)
            .peekable();
        if locals.peek().is_none() {
            return Ok(Vec::new());
        }
        let cfa = self.frame_base(subprogram, function)?;
        locals
            .map(|variable| {
                let place = Self::variable_place(cfa, variable)?;
                Ok((variable.name.clone(), self.read_value(place, true)?))
            })
            .collect()
    }

    pub fn evaluate(&mut self, expr: &Expr) -> Result<Value> {
        match expr {
            Expr::Name(_) | Expr::Field(..) => {
                let place = self.resolve(expr)?;
                self.read_value(place, true)
            }
            Expr::Register(name) => Ok(Value::Int(self.register(name)? as i64)),
            Expr::Int(value) => Ok(Value::Int(*value)),
            Expr::Bool(value) => Ok(Value::Bool(*value)),
            Expr::IntAt { base, offset } => {
                let address = self
                    .address(base)?
                    .checked_add_signed(*offset)
                    .ok_or(Error::AddressOverflow)?;
                self.read_int(address)
            }
        }
    }

    fn function(&self) -> Result<(&'a Subprogram, &'a FunctionVariables)> {
        let subprogram = self
            .debug
            .subprograms
            .containing(self.regs.rip)
            .filter(|subprogram| !subprogram.external)
            .ok_or(Error::NoFrame)?;
        let function = self
            .debug
            .variables
            .function(subprogram.range.start)
            .ok_or(Error::NoFrame)?;
        Ok((subprogram, function))
    }

    fn frame_base(&self, subprogram: &Subprogram, function: &FunctionVariables) -> Result<u64> {
        if self
            .debug
            .lines
            .function_entry(subprogram.range.clone())
            .is_some_and(|first| self.regs.rip < first)
        {
            return Err(Error::InPrologue);
        }
        self.debug
            .frames
            .as_ref()
            .filter(|_| function.frame_base_is_cfa)
            .and_then(|frames| frames.cfa(&self.regs).ok())
            .ok_or(Error::NoFrameBase)
    }

    fn variable_place(frame: u64, variable: &Variable) -> Result<Place> {
        let (Some(ty), Some(offset)) = (variable.ty, variable.frame_offset) else {
            return Err(Error::UnavailableVariable(variable.name.clone()));
        };
        let address = frame
            .checked_add_signed(offset)
            .ok_or(Error::AddressOverflow)?;
        Ok(Place { address, ty })
    }

    fn resolve(&mut self, expr: &Expr) -> Result<Place> {
        match expr {
            Expr::Name(name) => {
                let (subprogram, function) = self.function()?;
                let variable = function
                    .variables
                    .iter()
                    .find(|variable| variable.name == *name)
                    .ok_or_else(|| Error::UnknownVariable(name.clone()))?;
                Self::variable_place(self.frame_base(subprogram, function)?, variable)
            }
            Expr::Field(base, field) => {
                let place = self.resolve(base)?;
                if !matches!(self.ty(place)?, Type::Reference) {
                    return Err(Error::NotReference);
                }
                let object = self.read_pointer(place.address)?;
                let class = self.class_name(object)?;
                let member = self
                    .fields(&class)?
                    .into_iter()
                    .find(|member| member.name == *field)
                    .ok_or_else(|| Error::UnknownField {
                        class,
                        field: field.clone(),
                    })?;
                Ok(Place {
                    address: add(object, member.offset)?,
                    ty: member.ty,
                })
            }
            _ => Err(Error::NotReference),
        }
    }

    fn register(&self, name: &str) -> Result<u64> {
        arch::named_register(&self.regs, name)
            .ok_or_else(|| Error::UnknownRegister(name.to_owned()))
    }

    fn address(&mut self, expr: &Expr) -> Result<u64> {
        match expr {
            Expr::Register(name) => self.register(name),
            Expr::Int(value) => Ok(*value as u64),
            Expr::Name(_) | Expr::Field(..) => {
                let place = self.resolve(expr)?;
                match self.ty(place)? {
                    Type::Reference => self.read_pointer(place.address),
                    Type::Int => Ok(i32::from_le_bytes(self.read(place.address)?) as u64),
                    _ => Err(Error::NotAddress),
                }
            }
            _ => Err(Error::NotAddress),
        }
    }

    fn ty(&self, place: Place) -> Result<&'a Type> {
        self.debug
            .variables
            .ty(place.ty)
            .ok_or(Error::UnsupportedType)
    }

    fn fields(&self, class: &str) -> Result<Vec<&'a crate::variables::Field>> {
        self.debug
            .variables
            .fields(class)
            .ok_or_else(|| Error::UnknownClass(class.to_owned()))
    }

    fn read_value(&mut self, place: Place, expand_fields: bool) -> Result<Value> {
        match self.ty(place)? {
            Type::Int => self.read_int(place.address),
            Type::Bool => Ok(Value::Bool(self.read::<1>(place.address)?[0] != 0)),
            Type::Reference => {
                let object = self.read_pointer(place.address)?;
                if object == 0 {
                    return Ok(Value::Null);
                }
                let class = self.class_name(object)?;
                if !expand_fields {
                    return Ok(Value::Ref { class });
                }
                if class == "String" {
                    let len = self.read_len_at(object, STRING_LEN)?;
                    return Ok(Value::Str(self.read_text(add(object, STRING_DATA)?, len)?));
                }
                let fields = self
                    .fields(&class)?
                    .into_iter()
                    .map(|field| {
                        let place = Place {
                            address: add(object, field.offset)?,
                            ty: field.ty,
                        };
                        Ok((field.name.clone(), self.read_value(place, false)?))
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(Value::Object { class, fields })
            }
            Type::Class { .. } => Err(Error::UnsupportedType),
        }
    }

    fn class_name(&mut self, object: u64) -> Result<String> {
        let descriptor = self.read_pointer(object)?;
        let name = self.read_pointer(descriptor)?;
        let len = self.read_len_at(descriptor, CLASS_NAME_LEN)?;
        self.read_text(name, len)
    }

    fn read_len_at(&mut self, address: u64, offset: u64) -> Result<usize> {
        Ok(u32::from_le_bytes(self.read(add(address, offset)?)?) as usize)
    }

    fn read_int(&mut self, address: u64) -> Result<Value> {
        Ok(Value::Int(i64::from(i32::from_le_bytes(
            self.read(address)?,
        ))))
    }

    fn read_pointer(&mut self, address: u64) -> Result<u64> {
        Ok(u64::from_le_bytes(self.read(address)?))
    }

    fn read<const N: usize>(&mut self, address: u64) -> Result<[u8; N]> {
        let mut bytes = [0; N];
        self.read_mem(address, &mut bytes)?;
        Ok(bytes)
    }

    fn read_mem(&mut self, address: u64, bytes: &mut [u8]) -> Result<()> {
        if address == 0 {
            return Err(Error::Null);
        }
        add(address, bytes.len() as u64)?;
        Ok(self.process.read_mem(address, bytes)?)
    }

    fn read_text(&mut self, address: u64, len: usize) -> Result<String> {
        // Read before allocating for each chunk. A bad pointer or length in
        // the debuggee must not trigger an unchecked allocation.
        let mut text = Vec::new();
        let mut chunk = [0; 4096];
        while text.len() < len {
            let count = chunk.len().min(len - text.len());
            self.read_mem(add(address, text.len() as u64)?, &mut chunk[..count])?;
            text.try_reserve(count).map_err(|_| Error::InvalidText)?;
            text.extend_from_slice(&chunk[..count]);
        }
        String::from_utf8(text).map_err(|_| Error::InvalidText)
    }
}

fn add(address: u64, offset: u64) -> Result<u64> {
    address.checked_add(offset).ok_or(Error::AddressOverflow)
}
