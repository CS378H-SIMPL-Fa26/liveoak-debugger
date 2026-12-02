//! Inspect and assign values against one stop in the debuggee.

use gimli::RegisterRule;
use nix::errno::Errno;

use crate::arch;
use crate::command::{BinOp, Expr, Literal};
use crate::debug_info::DebugInfo;
use crate::debug_info::subprograms::{Subprogram, Variable, VariableLocation};
use crate::debug_info::types::{Field, Type, TypeId};
use crate::process::{Process, Regs};
use crate::transcript::{Frame, Value};

// LiveOak's native x86-64 object and class-descriptor ABI.
const CLASS_NAME_LEN: u64 = 8;
const STRING_LEN: u64 = 16;
const STRING_DATA: u64 = 20;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("no LiveOak frame at the current instruction")]
    NoFrame,
    #[error("cannot find the frame base: {0}")]
    Unwind(gimli::Error),
    #[error("no source line for frame \"{0}\"")]
    NoFrameLine(String),
    #[error("unsupported rule for a saved frame register")]
    SavedRegister,
    #[error("no variable named \"{0}\" in the current frame")]
    UnknownVariable(String),
    #[error("no register named \"{0}\"")]
    UnknownRegister(String),
    #[error("no field named \"{field}\" in class \"{class}\"")]
    UnknownField { class: String, field: String },
    #[error("no DWARF type for class \"{0}\"")]
    UnknownClass(String),
    #[error("unsupported LiveOak type")]
    UnsupportedType,
    #[error("expected an assignable name, field, register or int address")]
    NotAssignable,
    #[error("reference assignment is not supported")]
    ReferenceAssignment,
    #[error("expected an object reference")]
    NotReference,
    #[error("watch requires integer, boolean or reference memory")]
    NotWatchMemory,
    #[error("expected an address")]
    NotAddress,
    #[error("expected an integer")]
    NotInteger,
    #[error("can only take the address of a name or field")]
    NotLvalue,
    #[error("pointer arithmetic needs a (char*) cast")]
    PointerArithmetic,
    #[error("address is out of range")]
    AddressOverflow,
    #[error("cannot access memory at address {0:#x}")]
    Memory(u64),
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

/// A resolved memory home, independent of the currently selected frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MemoryLocation {
    pub address: u64,
    pub kind: MemoryKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MemoryKind {
    Int,
    Bool,
    Reference,
}

/// Comparison identity is independent of the printable snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Comparison {
    Scalar(Value),
    Pointer(u64),
}

#[derive(Clone, Debug)]
pub(crate) struct Snapshot {
    pub comparison: Comparison,
    pub value: Value,
}

impl MemoryLocation {
    pub fn width(self) -> usize {
        match self.kind {
            MemoryKind::Int => 4,
            MemoryKind::Bool => 1,
            MemoryKind::Reference => 8,
        }
    }

    pub fn read(self, process: &mut impl Process, debug: &DebugInfo) -> Result<Snapshot> {
        add(self.address, self.width() as u64)?;
        let mut bytes = [0; 8];
        process
            .read_mem(self.address, &mut bytes[..self.width()])
            .map_err(|_| Error::Memory(self.address))?;
        let value = match self.kind {
            MemoryKind::Int => Value::Int(i64::from(i32::from_le_bytes(
                bytes[..4].try_into().unwrap(),
            ))),
            MemoryKind::Bool => Value::Bool(bytes[0] != 0),
            MemoryKind::Reference => {
                let pointer = u64::from_le_bytes(bytes);
                let value = ValueReader { process, debug }
                    .read_reference(pointer)
                    .unwrap_or_else(|_| Value::Unavailable("reference cannot be rendered".into()));
                return Ok(Snapshot {
                    comparison: Comparison::Pointer(pointer),
                    value,
                });
            }
        };
        Ok(Snapshot {
            comparison: Comparison::Scalar(value.clone()),
            value,
        })
    }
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

    /// The locals in source order. One that cannot be read, such as a
    /// reference whose slot is not yet set at function entry, shows the
    /// error in its place, as gdb does.
    pub fn locals(&mut self) -> Result<Vec<(String, Value)>> {
        let subprogram = self.subprogram()?;
        let mut locals = subprogram
            .variables
            .iter()
            .filter(|variable| !variable.parameter)
            .peekable();
        if locals.peek().is_none() {
            return Ok(Vec::new());
        }
        let cfa = self.frame_base()?;
        locals
            .map(|variable| {
                let value = Self::variable_place(variable, || Ok(cfa))
                    .and_then(|place| self.values().read_value(place))
                    .unwrap_or_else(|error| Value::Unavailable(format!("error: {error}")));
                Ok((variable.name.clone(), value))
            })
            .collect()
    }

    pub fn backtrace(&mut self) -> Result<Vec<Frame>> {
        let mut frames = Vec::new();
        // In a caller, `rip` is the byte before the return address. That
        // byte is inside the call instruction, while the return address
        // can already be on the following source line.
        let mut regs = self.regs;
        loop {
            let subprogram = self.debug.subprograms.at(regs.rip);
            if subprogram.is_some_and(|subprogram| subprogram.external) {
                // The C entry point is the bottom of the LiveOak call stack.
                break;
            }
            let rules = match self.debug.frames.caller_rules(&regs) {
                Ok(rules) => rules,
                Err(gimli::Error::NoUnwindInfoForAddress) if subprogram.is_none() => break,
                Err(error) => return Err(Error::Unwind(error)),
            };
            if let Some(subprogram) = subprogram {
                let loc = self
                    .debug
                    .lines
                    .line_of(regs.rip)
                    .ok_or_else(|| Error::NoFrameLine(subprogram.name.clone()))?;
                frames.push(Frame {
                    index: frames.len() as u32,
                    function: subprogram.name.clone(),
                    args: self.arguments(subprogram, rules.cfa),
                    loc,
                });
            }
            // Every caller must be higher on the stack. A malformed chain
            // cannot make the walk cycle or move into younger frames.
            if rules.cfa <= regs.rsp {
                break;
            }
            let Some(return_pc) = self.saved_register(&rules.rip, rules.cfa, regs.rip)? else {
                break;
            };
            let Some(call_pc) = return_pc.checked_sub(1) else {
                break;
            };
            regs.rbp = self
                .saved_register(&rules.rbp, rules.cfa, regs.rbp)?
                .unwrap_or_default();
            regs.rsp = rules.cfa;
            regs.rip = call_pc;
        }
        Ok(frames)
    }

    /// Where LiveOak code goes on from this stop: the pc itself inside a
    /// method or constructor, otherwise the return address into the
    /// youngest LiveOak frame, as when the runtime's GC write barrier has
    /// made a field store.
    pub fn resume_pc(&mut self) -> Result<u64> {
        let mut regs = self.regs;
        let mut resume = regs.rip;
        while self.debug.subprograms.containing(regs.rip).is_none() {
            if self.debug.subprograms.at(regs.rip).is_some() {
                // The C entry point: no LiveOak code is left to return to.
                return Err(Error::NoFrame);
            }
            let rules = self
                .debug
                .frames
                .caller_rules(&regs)
                .map_err(Error::Unwind)?;
            if rules.cfa <= regs.rsp {
                return Err(Error::NoFrame);
            }
            resume = self
                .saved_register(&rules.rip, rules.cfa, regs.rip)?
                .ok_or(Error::NoFrame)?;
            regs.rbp = self
                .saved_register(&rules.rbp, rules.cfa, regs.rbp)?
                .unwrap_or_default();
            regs.rsp = rules.cfa;
            // The call instruction, which a return address may lie past.
            regs.rip = resume.checked_sub(1).ok_or(Error::NoFrame)?;
        }
        Ok(resume)
    }

    fn saved_register(
        &mut self,
        rule: &RegisterRule<usize>,
        cfa: u64,
        current: u64,
    ) -> Result<Option<u64>> {
        match *rule {
            RegisterRule::Offset(offset) => {
                let address = cfa
                    .checked_add_signed(offset)
                    .ok_or(Error::AddressOverflow)?;
                self.values().read_pointer(address).map(Some)
            }
            RegisterRule::SameValue => Ok(Some(current)),
            RegisterRule::Undefined => Ok(None),
            _ => Err(Error::SavedRegister),
        }
    }

    fn arguments(&mut self, subprogram: &Subprogram, cfa: u64) -> Vec<(String, Value)> {
        subprogram
            .variables
            .iter()
            .filter(|variable| variable.parameter && variable.name != "this")
            .map(|variable| {
                let value = Self::variable_place(variable, || Ok(cfa))
                    .and_then(|place| match self.values().ty(place)? {
                        Type::Reference => Ok(match self.values().read_pointer(place.address)? {
                            0 => Value::Null,
                            _ => Value::HeapRef,
                        }),
                        _ => self.values().read_field(place),
                    })
                    .unwrap_or_else(|error| Value::Unavailable(format!("error: {error}")));
                (variable.name.clone(), value)
            })
            .collect()
    }

    pub fn evaluate(&mut self, expr: &Expr) -> Result<Value> {
        match expr {
            Expr::Name(_) | Expr::Field(..) => {
                let place = self.resolve(expr)?;
                self.values().read_value(place)
            }
            Expr::Register(name) => Ok(Value::Int(self.register(name)? as i64)),
            Expr::Int(value) => Ok(Value::Int(*value)),
            Expr::IntAt(address) => {
                let address = self.address(address)?;
                self.values().read_int(address)
            }
            // gdb shows a pointer; its address is the stable part of that.
            Expr::AddressOf(_) | Expr::BytePointer(_) => Ok(Value::Int(self.address(expr)? as i64)),
            Expr::Binary(_, left, _) if Self::byte_pointer(left) => {
                Ok(Value::Int(self.address(expr)? as i64))
            }
            Expr::Binary(op, left, right) => {
                let (left, right) = (self.integer(left)?, self.integer(right)?);
                Ok(Value::Int(match op {
                    BinOp::Add => left.wrapping_add(right),
                    BinOp::Sub => left.wrapping_sub(right),
                }))
            }
        }
    }

    /// Whether `expr` is a `(char*)` address, which `+` and `-` move by bytes.
    fn byte_pointer(expr: &Expr) -> bool {
        match expr {
            Expr::BytePointer(_) => true,
            Expr::Binary(_, left, _) => Self::byte_pointer(left),
            _ => false,
        }
    }

    /// `expr` as an operand of integer arithmetic. gdb would scale an
    /// object or `int*` pointer by its target's size, so those are refused.
    fn integer(&mut self, expr: &Expr) -> Result<i64> {
        if matches!(expr, Expr::AddressOf(_)) {
            return Err(Error::PointerArithmetic);
        }
        match self.evaluate(expr)? {
            Value::Int(value) => Ok(value),
            Value::Bool(value) => Ok(i64::from(value)),
            Value::Object { .. } | Value::Str(_) => Err(Error::PointerArithmetic),
            _ => Err(Error::NotInteger),
        }
    }

    pub fn memory_location(&mut self, expr: &Expr) -> Result<MemoryLocation> {
        let (address, ty) = self.memory(expr)?.ok_or(Error::NotWatchMemory)?;
        let kind = match ty {
            Type::Int => MemoryKind::Int,
            Type::Bool => MemoryKind::Bool,
            Type::Reference => MemoryKind::Reference,
            Type::Class { .. } => return Err(Error::NotWatchMemory),
        };
        Ok(MemoryLocation { address, kind })
    }

    /// `x/1dw`: the int at the address that `expr`'s value is, as gdb takes
    /// it. A reference gives its pointer, so `x/1dw c` reads the object's
    /// first word, and an `*(int*)` form gives the int it reads.
    pub fn examine(&mut self, expr: &Expr) -> Result<Value> {
        let address = self.address(expr)?;
        self.values().read_int(address)
    }

    pub fn assign(&mut self, destination: &Expr, value: Literal) -> Result<()> {
        let value = match value {
            Literal::Int(value) => value,
            Literal::Bool(value) => i64::from(value),
        };
        if let Expr::Register(name) = destination {
            let register = arch::named_register_mut(&mut self.regs, name)
                .ok_or_else(|| Error::UnknownRegister(name.clone()))?;
            *register = value as u64;
            return Ok(self.process.set_regs(&self.regs)?);
        }
        let (address, ty) = self.memory(destination)?.ok_or(Error::NotAssignable)?;
        match ty {
            // Like gdb, an int destination keeps the literal's low 32 bits.
            Type::Int => self.write_mem(address, &(value as i32).to_le_bytes()),
            Type::Bool => self.write_mem(address, &[u8::from(value != 0)]),
            Type::Reference => Err(Error::ReferenceAssignment),
            Type::Class { .. } => Err(Error::UnsupportedType),
        }
    }

    /// The address and type of the memory that `expr` names, if it names
    /// memory: a variable, a field, or an `*(int*)` form.
    fn memory(&mut self, expr: &Expr) -> Result<Option<(u64, &'a Type)>> {
        Ok(Some(match expr {
            Expr::Name(_) | Expr::Field(..) => {
                let place = self.resolve(expr)?;
                (place.address, self.values().ty(place)?)
            }
            Expr::IntAt(address) => (self.address(address)?, &Type::Int),
            Expr::Register(_)
            | Expr::Int(_)
            | Expr::AddressOf(_)
            | Expr::BytePointer(_)
            | Expr::Binary(..) => return Ok(None),
        }))
    }

    fn write_mem(&mut self, address: u64, bytes: &[u8]) -> Result<()> {
        add(address, bytes.len() as u64)?;
        self.process
            .write_mem(address, bytes)
            .map_err(|_| Error::Memory(address))
    }

    fn subprogram(&self) -> Result<&'a Subprogram> {
        self.debug
            .subprograms
            .containing(self.regs.rip)
            .ok_or(Error::NoFrame)
    }

    /// The frame's CFA. The unwind rules give it at every instruction, so
    /// before the prologue ends this reads the slots as they are, like gdb.
    fn frame_base(&self) -> Result<u64> {
        self.debug
            .frames
            .caller_rules(&self.regs)
            .map(|rules| rules.cfa)
            .map_err(Error::Unwind)
    }

    /// Where `variable` is; `frame` gives the frame base, for a home slot.
    fn variable_place(variable: &Variable, frame: impl FnOnce() -> Result<u64>) -> Result<Place> {
        let address = match variable.location {
            VariableLocation::FrameOffset(offset) => frame()?
                .checked_add_signed(offset)
                .ok_or(Error::AddressOverflow)?,
            VariableLocation::Address(address) => address,
        };
        Ok(Place {
            address,
            ty: variable.ty,
        })
    }

    fn resolve(&mut self, expr: &Expr) -> Result<Place> {
        match expr {
            // A local or parameter of the current frame hides a global, and
            // the globals are there outside LiveOak code too.
            Expr::Name(name) => {
                let local = self.subprogram().ok().and_then(|subprogram| {
                    subprogram
                        .variables
                        .iter()
                        .find(|variable| variable.name == *name)
                });
                if let Some(variable) = local {
                    return Self::variable_place(variable, || self.frame_base());
                }
                let global = self
                    .debug
                    .globals
                    .named(name)
                    .ok_or_else(|| Error::UnknownVariable(name.clone()))?;
                Self::variable_place(global, || Err(Error::NoFrame))
            }
            Expr::Field(base, field) => {
                let place = self.resolve(base)?;
                if !matches!(self.values().ty(place)?, Type::Reference) {
                    return Err(Error::NotReference);
                }
                let object = self.values().read_pointer(place.address)?;
                let class = self.values().class_name(object)?;
                let member = self
                    .values()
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
                match self.values().ty(place)? {
                    Type::Reference => self.values().read_pointer(place.address),
                    Type::Int => Ok(i32::from_le_bytes(self.values().read(place.address)?) as u64),
                    Type::Bool => Ok(u64::from(self.values().read::<1>(place.address)?[0])),
                    Type::Class { .. } => Err(Error::NotAddress),
                }
            }
            Expr::IntAt(address) => {
                let address = self.address(address)?;
                Ok(i32::from_le_bytes(self.values().read(address)?) as u64)
            }
            Expr::AddressOf(place) => Ok(self.memory(place)?.ok_or(Error::NotLvalue)?.0),
            Expr::BytePointer(address) => self.address(address),
            Expr::Binary(op, left, right) if Self::byte_pointer(left) => {
                let base = self.address(left)?;
                let offset = self.integer(right)?;
                match op {
                    BinOp::Add => base.checked_add_signed(offset),
                    BinOp::Sub => offset
                        .checked_neg()
                        .and_then(|n| base.checked_add_signed(n)),
                }
                .ok_or(Error::AddressOverflow)
            }
            Expr::Binary(..) => match self.evaluate(expr)? {
                Value::Int(value) => Ok(value as u64),
                _ => Err(Error::NotAddress),
            },
        }
    }

    fn values(&mut self) -> ValueReader<'_, 'a, P> {
        ValueReader {
            process: self.process,
            debug: self.debug,
        }
    }
}

/// Typed memory decoding shared by inspection and fixed-address watch snapshots.
/// No frame or register context is needed to render a resolved value.
struct ValueReader<'p, 'd, P> {
    process: &'p mut P,
    debug: &'d DebugInfo,
}

impl<'d, P: Process> ValueReader<'_, 'd, P> {
    fn ty(&self, place: Place) -> Result<&'d Type> {
        self.debug.types.get(place.ty).ok_or(Error::UnsupportedType)
    }

    fn fields(&self, class: &str) -> Result<Vec<&'d Field>> {
        self.debug
            .types
            .fields(class)
            .ok_or_else(|| Error::UnknownClass(class.to_owned()))
    }

    /// What `place` holds, as `print` and `info locals` show it: an object
    /// with its fields, and a String by its contents.
    fn read_value(&mut self, place: Place) -> Result<Value> {
        if matches!(self.ty(place)?, Type::Reference) {
            let object = self.read_pointer(place.address)?;
            self.read_reference(object)
        } else {
            self.read_field(place)
        }
    }

    /// Render a captured pointer as an expression result, not as a nested field.
    fn read_reference(&mut self, object: u64) -> Result<Value> {
        if object == 0 {
            return Ok(Value::Null);
        }
        let class = self.class_name(object)?;
        if class == "String" {
            return self.read_string(object);
        }
        let fields = self
            .fields(&class)?
            .into_iter()
            .map(|field| {
                let place = Place {
                    address: add(object, field.offset)?,
                    ty: field.ty,
                };
                Ok((field.name.clone(), self.read_field(place)?))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Value::Object { class, fields })
    }

    /// What `place` holds, as an object's fields show it: an object by its
    /// class alone, and a String by its contents.
    fn read_field(&mut self, place: Place) -> Result<Value> {
        match self.ty(place)? {
            Type::Int => self.read_int(place.address),
            Type::Bool => Ok(Value::Bool(self.read::<1>(place.address)?[0] != 0)),
            Type::Reference => match self.read_pointer(place.address)? {
                0 => Ok(Value::Null),
                object => match self.class_name(object)? {
                    class if class == "String" => self.read_string(object),
                    class => Ok(Value::Ref { class }),
                },
            },
            Type::Class { .. } => Err(Error::UnsupportedType),
        }
    }

    fn read_string(&mut self, object: u64) -> Result<Value> {
        let len = self.read_len_at(object, STRING_LEN)?;
        Ok(Value::Str(self.read_text(add(object, STRING_DATA)?, len)?))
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
        add(address, bytes.len() as u64)?;
        self.process
            .read_mem(address, bytes)
            .map_err(|_| Error::Memory(address))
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
